use platenpus_contracts::{
    ActualSettings, Backend, BitDepth, Device, MediaSource, NonBlankText, RequestedSettings,
    Sha256Digest, TransferFunction, Transport,
};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use crate::HardwareScan;
use crate::bitdepth::{self, ImageInspection};
use crate::error::AcquireError;

const TIMEOUT: Duration = Duration::from_secs(10);
const BACKEND_NAME: &str = "platenpus-escl";
const BACKEND_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EsclEndpoint {
    host: String,
    port: u16,
    base_path: String,
}

impl EsclEndpoint {
    pub fn parse(text: &str) -> Result<Self, AcquireError> {
        let rest = text.strip_prefix("http://").ok_or_else(|| {
            AcquireError::InvalidRequest(format!(
                "eSCL endpoint must start with http://, found {text}"
            ))
        })?;
        let (authority, tail) = match rest.split_once('/') {
            Some((authority, path)) => (authority, format!("/{path}")),
            None => (rest, String::new()),
        };
        let authority = authority.rsplit('@').next().ok_or_else(|| {
            AcquireError::InvalidRequest(format!("malformed eSCL authority in {text}"))
        })?;
        let (host, port) = match authority.rsplit_once(':') {
            Some((host, port)) => (
                host.to_owned(),
                port.parse::<u16>().map_err(|_| {
                    AcquireError::InvalidRequest(format!("invalid eSCL port in {text}"))
                })?,
            ),
            None => (authority.to_owned(), 80),
        };
        if host.is_empty() {
            return Err(AcquireError::InvalidRequest(format!(
                "missing eSCL host in {text}"
            )));
        }
        Ok(Self {
            host,
            port,
            base_path: tail.trim_end_matches('/').to_owned(),
        })
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub const fn port(&self) -> u16 {
        self.port
    }

    fn path(&self, suffix: &str) -> String {
        format!("{}{suffix}", self.base_path)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EsclColorMode {
    Rgb24,
    Rgb48,
    Grayscale8,
    Grayscale16,
    BlackAndWhite1,
}

impl EsclColorMode {
    pub const fn token(self) -> &'static str {
        match self {
            Self::Rgb24 => "RGB24",
            Self::Rgb48 => "RGB48",
            Self::Grayscale8 => "Grayscale8",
            Self::Grayscale16 => "Grayscale16",
            Self::BlackAndWhite1 => "BlackAndWhite1",
        }
    }

    fn from_token(token: &str) -> Option<Self> {
        match token {
            "RGB24" => Some(Self::Rgb24),
            "RGB48" => Some(Self::Rgb48),
            "Grayscale8" => Some(Self::Grayscale8),
            "Grayscale16" => Some(Self::Grayscale16),
            "BlackAndWhite1" | "Binary" => Some(Self::BlackAndWhite1),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannerCapabilities {
    pub make_and_model: NonBlankText,
    pub serial_number: Option<NonBlankText>,
    pub resolutions_dpi: Vec<u32>,
    pub color_modes: Vec<EsclColorMode>,
    pub input_sources: Vec<MediaSource>,
    pub max_width_300ths: u32,
    pub max_height_300ths: u32,
}

impl ScannerCapabilities {
    pub fn device(&self) -> Device {
        let (manufacturer, model) = match self.make_and_model.as_str().split_once(' ') {
            Some((manufacturer, model)) => (
                NonBlankText::new(manufacturer).unwrap_or_else(|_| self.make_and_model.clone()),
                NonBlankText::new(model).unwrap_or_else(|_| self.make_and_model.clone()),
            ),
            None => (self.make_and_model.clone(), self.make_and_model.clone()),
        };
        Device {
            manufacturer,
            model,
            transport: Transport::Escl,
            serial_hash: self.serial_number.as_ref().map(|serial| {
                Sha256Digest::from_bytes(Sha256::digest(serial.as_str().as_bytes()).into())
            }),
        }
    }

    pub fn supports(&self, mode: EsclColorMode) -> bool {
        self.color_modes.is_empty() || self.color_modes.contains(&mode)
    }
}

pub fn probe_capabilities(endpoint: &EsclEndpoint) -> Result<ScannerCapabilities, AcquireError> {
    let response = request(
        endpoint,
        "GET",
        &endpoint.path("/eSCL/ScannerCapabilities"),
        None,
    )?;
    if response.status != 200 {
        return Err(AcquireError::Protocol(format!(
            "capabilities request failed with status {}",
            response.status
        )));
    }
    parse_capabilities(&String::from_utf8_lossy(&response.body))
}

pub fn scan_job(
    endpoint: &EsclEndpoint,
    settings: &RequestedSettings,
    require_true_16bit: bool,
) -> Result<HardwareScan, AcquireError> {
    let capabilities = probe_capabilities(endpoint)?;
    let mode = match settings.bit_depth_per_channel {
        BitDepth::Bit1 => {
            return Err(AcquireError::InvalidRequest(
                "eSCL cannot carry one-bit line art; request 8-bit or deeper".to_owned(),
            ));
        }
        BitDepth::Bit16 => EsclColorMode::Rgb48,
        _ => EsclColorMode::Rgb24,
    };
    if !capabilities.supports(mode) {
        return Err(AcquireError::Protocol(format!(
            "scanner does not advertise color mode {}",
            mode.token()
        )));
    }
    let body = scan_settings(settings, mode, &capabilities);
    let created = request(
        endpoint,
        "POST",
        &endpoint.path("/eSCL/ScanJobs"),
        Some(("text/xml", body.as_bytes())),
    )?;
    if !matches!(created.status, 200 | 201) {
        return Err(AcquireError::Protocol(format!(
            "ScanJobs request failed with status {}",
            created.status
        )));
    }
    let location = created
        .header("location")
        .ok_or_else(|| AcquireError::Protocol("ScanJobs response omitted Location".to_owned()))?;
    let job_path = job_path(endpoint, &location);
    let guard = EsclJobGuard::new(endpoint, job_path.clone());
    let document = request(endpoint, "GET", &format!("{job_path}/NextDocument"), None)?;
    if document.status != 200 {
        return Err(AcquireError::Protocol(format!(
            "NextDocument failed with status {}",
            document.status
        )));
    }
    let inspection = bitdepth::inspect_bytes_with(&document.body, require_true_16bit)?;
    drop(guard);
    build_scan(capabilities, settings, inspection, document.body)
}

fn build_scan(
    capabilities: ScannerCapabilities,
    settings: &RequestedSettings,
    inspection: ImageInspection,
    bytes: Vec<u8>,
) -> Result<HardwareScan, AcquireError> {
    Ok(HardwareScan {
        transport: Transport::Escl,
        device: capabilities.device(),
        backend: Backend {
            name: NonBlankText::new(BACKEND_NAME)?,
            version: NonBlankText::new(BACKEND_VERSION)?,
        },
        requested: settings.clone(),
        actual: ActualSettings {
            dpi_x: settings.dpi,
            dpi_y: settings.dpi,
            bit_depth_per_channel: inspection.effective_bit_depth,
            effective_bit_depth_verified: !inspection.padded_bit_depth,
            ir_verified_non_synthetic: false,
        },
        transfer_function: TransferFunction::Srgb,
        inspection,
        bytes,
    })
}

fn job_path(endpoint: &EsclEndpoint, location: &str) -> String {
    match location.starts_with("http://") {
        true => match location
            .split_once("://")
            .and_then(|(_, rest)| rest.split_once('/'))
        {
            Some((_, path)) => format!("/{path}"),
            None => location.to_owned(),
        },
        false => match location.starts_with('/') {
            true => location.to_owned(),
            false => endpoint.path(&format!("/{location}")),
        },
    }
}

struct EsclJobGuard<'a> {
    endpoint: &'a EsclEndpoint,
    location: String,
}

impl<'a> EsclJobGuard<'a> {
    fn new(endpoint: &'a EsclEndpoint, location: String) -> Self {
        Self { endpoint, location }
    }
}

impl Drop for EsclJobGuard<'_> {
    fn drop(&mut self) {
        let _ = request(self.endpoint, "DELETE", &self.location, None);
    }
}

fn scan_settings(
    settings: &RequestedSettings,
    mode: EsclColorMode,
    capabilities: &ScannerCapabilities,
) -> String {
    let dpi = settings.dpi.get().round() as u32;
    format!(
        concat!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>",
            "<scan:ScanSettings xmlns:scan=\"http://schemas.hp.com/imaging/escl/2011/05/03\" ",
            "xmlns:pwg=\"http://www.pwg.org/schemas/2010/12/sm\">",
            "<pwg:Version>2.63</pwg:Version>",
            "<pwg:ScanRegions><pwg:ScanRegion>",
            "<pwg:Width>{width}</pwg:Width><pwg:Height>{height}</pwg:Height>",
            "<pwg:XOffset>0</pwg:XOffset><pwg:YOffset>0</pwg:YOffset>",
            "</pwg:ScanRegion></pwg:ScanRegions>",
            "<scan:Intent>Document</scan:Intent>",
            "<pwg:InputSource>{source}</pwg:InputSource>",
            "<scan:DocumentFormatExt>image/tiff</scan:DocumentFormatExt>",
            "<scan:XResolution>{dpi}</scan:XResolution>",
            "<scan:YResolution>{dpi}</scan:YResolution>",
            "<scan:ColorMode>{mode}</scan:ColorMode>",
            "<scan:CompressionFactor>0</scan:CompressionFactor>",
            "</scan:ScanSettings>"
        ),
        dpi = dpi,
        width = capabilities.max_width_300ths.max(1),
        height = capabilities.max_height_300ths.max(1),
        source = input_source(settings.media_source),
        mode = mode.token(),
    )
}

const fn input_source(source: MediaSource) -> &'static str {
    match source {
        MediaSource::Platen => "Platen",
        MediaSource::AdfSimplex => "Feeder",
        MediaSource::AdfDuplex => "Feeder",
        MediaSource::TpuNegative => "Platen",
        MediaSource::TpuPositive => "Platen",
    }
}

pub fn parse_capabilities(xml: &str) -> Result<ScannerCapabilities, AcquireError> {
    let make_and_model =
        NonBlankText::new(first_text(xml, &["MakeAndModel"]).ok_or_else(|| {
            AcquireError::Protocol("capabilities omitted MakeAndModel".to_owned())
        })?)?;
    let serial_number =
        first_text(xml, &["SerialNumber"]).and_then(|value| NonBlankText::new(value).ok());
    let mut resolutions_dpi = texts(xml, "XResolution")
        .iter()
        .filter_map(|value| value.trim().parse::<u32>().ok())
        .filter(|value| *value > 0)
        .collect::<Vec<_>>();
    resolutions_dpi.sort_unstable();
    resolutions_dpi.dedup();
    let mut color_modes = texts(xml, "ColorMode")
        .iter()
        .filter_map(|value| EsclColorMode::from_token(value.trim()))
        .collect::<Vec<_>>();
    color_modes.dedup();
    let input_sources = texts(xml, "InputSource")
        .iter()
        .filter_map(|value| media_source(value.trim()))
        .collect::<Vec<_>>();
    let max_width_300ths = first_text(xml, &["MaxWidth", "MaxImageWidth"])
        .and_then(|value| value.trim().parse::<u32>().ok())
        .filter(|value| *value > 0)
        .ok_or_else(|| AcquireError::Protocol("capabilities omitted MaxWidth".to_owned()))?;
    let max_height_300ths = first_text(xml, &["MaxHeight", "MaxImageHeight"])
        .and_then(|value| value.trim().parse::<u32>().ok())
        .filter(|value| *value > 0)
        .ok_or_else(|| AcquireError::Protocol("capabilities omitted MaxHeight".to_owned()))?;
    Ok(ScannerCapabilities {
        make_and_model,
        serial_number,
        resolutions_dpi,
        color_modes,
        input_sources,
        max_width_300ths,
        max_height_300ths,
    })
}

fn media_source(token: &str) -> Option<MediaSource> {
    match token {
        "Platen" => Some(MediaSource::Platen),
        "Feeder" | "ADFSimplex" => Some(MediaSource::AdfSimplex),
        "ADFDuplex" => Some(MediaSource::AdfDuplex),
        _ => None,
    }
}

fn texts(xml: &str, tag: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = xml;
    while let Some(open) = find_open_tag(rest, tag) {
        let after = &rest[open..];
        let Some(start) = after.find('>') else {
            break;
        };
        let content = &after[start + 1..];
        let Some(close) = closing_tag(content, tag) else {
            break;
        };
        found.push(strip_tags(&content[..close]));
        rest = &content[close..];
    }
    found
}

fn first_text(xml: &str, tags: &[&str]) -> Option<String> {
    tags.iter()
        .find_map(|tag| texts(xml, tag).into_iter().next())
}

fn find_open_tag(xml: &str, tag: &str) -> Option<usize> {
    let mut offset = 0;
    while let Some(relative) = xml[offset..].find('<') {
        let start = offset + relative;
        let tail = &xml[start + 1..];
        if !tail.starts_with('/') {
            let name = tail
                .split(|character: char| character == '>' || character.is_whitespace())
                .next()
                .unwrap_or("");
            if local_name(name) == tag {
                return Some(start);
            }
        }
        offset = start + 1;
    }
    None
}

fn closing_tag(xml: &str, tag: &str) -> Option<usize> {
    let needle = "</";
    let mut offset = 0;
    while let Some(relative) = xml[offset..].find(needle) {
        let start = offset + relative;
        let tail = &xml[start + needle.len()..];
        let name = tail
            .split(|character: char| character == '>' || character.is_whitespace())
            .next()
            .unwrap_or("");
        if local_name(name) == tag {
            return Some(start);
        }
        offset = start + needle.len();
    }
    None
}

fn local_name(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

fn strip_tags(xml: &str) -> String {
    let mut out = String::with_capacity(xml.len());
    let mut depth = 0;
    for character in xml.chars() {
        match character {
            '<' => depth += 1,
            '>' => depth -= 1,
            other if depth == 0 => out.push(other),
            _ => {}
        }
    }
    out.trim().to_owned()
}

#[derive(Debug)]
struct HttpResponse {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl HttpResponse {
    fn header(&self, name: &str) -> Option<String> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.clone())
    }
}

fn request(
    endpoint: &EsclEndpoint,
    method: &str,
    target: &str,
    body: Option<(&str, &[u8])>,
) -> Result<HttpResponse, AcquireError> {
    let address = (endpoint.host.as_str(), endpoint.port)
        .to_socket_addrs()
        .map_err(|source| AcquireError::io("<escl>", source))?
        .next()
        .ok_or_else(|| AcquireError::Protocol("eSCL endpoint did not resolve".to_owned()))?;
    let mut stream = TcpStream::connect_timeout(&address, TIMEOUT)
        .map_err(|source| AcquireError::io("<escl>", source))?;
    stream
        .set_read_timeout(Some(TIMEOUT))
        .and_then(|()| stream.set_write_timeout(Some(TIMEOUT)))
        .map_err(|source| AcquireError::io("<escl>", source))?;
    let content = body.map(|(_, bytes)| bytes);
    let mut head = format!(
        "{method} {target} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\n",
        host = endpoint.host,
        port = endpoint.port,
    );
    if let Some((content_type, bytes)) = body {
        head.push_str(&format!(
            "Content-Type: {content_type}\r\nContent-Length: {}\r\n",
            bytes.len()
        ));
    }
    head.push_str("\r\n");
    stream
        .write_all(head.as_bytes())
        .and_then(|()| match content {
            Some(bytes) => stream.write_all(bytes),
            None => Ok(()),
        })
        .and_then(|()| stream.flush())
        .map_err(|source| AcquireError::io("<escl>", source))?;
    let mut raw = Vec::new();
    stream
        .read_to_end(&mut raw)
        .map_err(|source| AcquireError::io("<escl>", source))?;
    parse_response(raw)
}

fn parse_response(raw: Vec<u8>) -> Result<HttpResponse, AcquireError> {
    let split = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or_else(|| AcquireError::Protocol("response headers are incomplete".to_owned()))?;
    let header_text = String::from_utf8_lossy(&raw[..split]);
    let body = raw[split + 4..].to_vec();
    let mut lines = header_text.split("\r\n");
    let status_line = lines
        .next()
        .ok_or_else(|| AcquireError::Protocol("response has no status line".to_owned()))?;
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| AcquireError::Protocol(format!("invalid status line: {status_line}")))?;
    let headers = lines
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            Some((name.trim().to_owned(), value.trim().to_owned()))
        })
        .collect::<Vec<_>>();
    let chunked = headers.iter().any(|(name, value)| {
        name.eq_ignore_ascii_case("transfer-encoding")
            && value.to_ascii_lowercase().contains("chunked")
    });
    let body = match chunked {
        true => decode_chunked(&body)?,
        false => body,
    };
    let body = match headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.parse::<usize>().ok())
    {
        Some(expected) if !chunked && body.len() < expected => {
            return Err(AcquireError::Protocol(format!(
                "truncated response body: {} of {expected} bytes",
                body.len()
            )));
        }
        _ => body,
    };
    Ok(HttpResponse {
        status,
        headers,
        body,
    })
}

fn decode_chunked(body: &[u8]) -> Result<Vec<u8>, AcquireError> {
    let mut decoded = Vec::new();
    let mut cursor = 0;
    loop {
        let line_end = body[cursor..]
            .windows(2)
            .position(|window| window == b"\r\n")
            .ok_or_else(|| AcquireError::Protocol("chunk header is unterminated".to_owned()))?;
        let header = std::str::from_utf8(&body[cursor..cursor + line_end])
            .map_err(|_| AcquireError::Protocol("chunk header is not utf-8".to_owned()))?;
        let size = usize::from_str_radix(header.split(';').next().unwrap_or("").trim(), 16)
            .map_err(|_| AcquireError::Protocol(format!("invalid chunk size: {header}")))?;
        cursor += line_end + 2;
        if size == 0 {
            return Ok(decoded);
        }
        let end = cursor + size;
        if end + 2 > body.len() {
            return Err(AcquireError::Protocol("chunk body is truncated".to_owned()));
        }
        decoded.extend_from_slice(&body[cursor..end]);
        cursor = end + 2;
    }
}

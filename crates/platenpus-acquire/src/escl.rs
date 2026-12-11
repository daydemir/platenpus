use platenpus_contracts::{
    BitDepth, Device, MediaSource, NonBlankText, RequestedSettings, Sha256Digest, TransferFunction,
    Transport,
};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use crate::bitdepth;
use crate::error::{AcquireError, EndpointFault, ProtocolFault};
use crate::{CancelToken, HardwareScan, backend, requested_dpi};

const CONTROL_TIMEOUT: Duration = Duration::from_secs(10);
const CANCEL_POLL: Duration = Duration::from_millis(50);
const READ_BUFFER_SIZE: usize = 16 * 1024;
const BACKEND_NAME: &str = "platenpus-escl";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EsclEndpoint {
    host: String,
    port: u16,
    base_path: String,
}

impl EsclEndpoint {
    pub fn parse(text: &str) -> Result<Self, AcquireError> {
        let malformed = |fault| AcquireError::MalformedEndpoint {
            text: text.to_owned(),
            fault,
        };
        let rest = text
            .strip_prefix("http://")
            .ok_or_else(|| malformed(EndpointFault::MissingScheme))?;
        let (authority, tail) = match rest.split_once('/') {
            Some((authority, path)) => (authority, format!("/{path}")),
            None => (rest, String::new()),
        };
        let authority = authority
            .rsplit('@')
            .next()
            .ok_or_else(|| malformed(EndpointFault::MalformedAuthority))?;
        let (host, port) = match authority.strip_prefix('[') {
            Some(bracketed) => {
                let (host, after) = bracketed
                    .split_once(']')
                    .ok_or_else(|| malformed(EndpointFault::MalformedAuthority))?;
                (host, optional_port(after, &malformed)?)
            }
            None => match authority.rsplit_once(':') {
                Some((host, port)) => (
                    host,
                    Some(
                        port.parse::<u16>()
                            .map_err(|_| malformed(EndpointFault::InvalidPort))?,
                    ),
                ),
                None => (authority, None),
            },
        };
        if host.is_empty() {
            return Err(malformed(EndpointFault::MissingHost));
        }
        let path = tail.trim_end_matches('/');
        Ok(Self {
            host: host.to_owned(),
            port: port.unwrap_or(80),
            base_path: path.strip_suffix("/eSCL").unwrap_or(path).to_owned(),
        })
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub const fn port(&self) -> u16 {
        self.port
    }

    fn authority(&self) -> String {
        match self.host.contains(':') {
            true => format!("[{}]:{}", self.host, self.port),
            false => format!("{}:{}", self.host, self.port),
        }
    }

    fn path(&self, suffix: &str) -> String {
        format!("{}{suffix}", self.base_path)
    }
}

fn optional_port(
    text: &str,
    malformed: &impl Fn(EndpointFault) -> AcquireError,
) -> Result<Option<u16>, AcquireError> {
    match text.strip_prefix(':') {
        Some(port) => Ok(Some(
            port.parse::<u16>()
                .map_err(|_| malformed(EndpointFault::InvalidPort))?,
        )),
        None if text.is_empty() => Ok(None),
        None => Err(malformed(EndpointFault::MalformedAuthority)),
    }
}

impl std::str::FromStr for EsclEndpoint {
    type Err = AcquireError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::parse(text)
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

    const fn for_bit_depth(bit_depth: BitDepth) -> Self {
        match bit_depth {
            BitDepth::Bit16 => Self::Rgb48,
            _ => Self::Rgb24,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EsclDocumentFormat {
    Tiff,
    Png,
}

impl EsclDocumentFormat {
    pub const fn token(self) -> &'static str {
        match self {
            Self::Tiff => "image/tiff",
            Self::Png => "image/png",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceCapabilities {
    pub source: MediaSource,
    pub resolutions_dpi: Vec<u32>,
    pub color_modes: Vec<EsclColorMode>,
    pub document_formats: Vec<EsclDocumentFormat>,
    pub max_width_300ths: u32,
    pub max_height_300ths: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScannerCapabilities {
    pub make_and_model: NonBlankText,
    pub serial_number: Option<NonBlankText>,
    pub sources: Vec<SourceCapabilities>,
}

impl ScannerCapabilities {
    pub fn device(&self) -> Result<Device, AcquireError> {
        let (manufacturer, model) =
            self.make_and_model
                .as_str()
                .split_once(' ')
                .ok_or_else(|| AcquireError::MissingModel {
                    value: self.make_and_model.clone(),
                })?;
        Ok(Device {
            manufacturer: NonBlankText::new(manufacturer)?,
            model: NonBlankText::new(model)?,
            transport: Transport::Escl,
            serial_hash: self.serial_number.as_ref().map(|serial| {
                Sha256Digest::from_bytes(Sha256::digest(serial.as_str().as_bytes()).into())
            }),
        })
    }

    pub fn source(&self, source: MediaSource) -> Option<&SourceCapabilities> {
        self.sources.iter().find(|caps| caps.source == source)
    }
}

pub fn probe_capabilities(
    endpoint: &EsclEndpoint,
    cancel: &CancelToken,
) -> Result<ScannerCapabilities, AcquireError> {
    let response = request(
        endpoint,
        "GET",
        &endpoint.path("/eSCL/ScannerCapabilities"),
        None,
        CONTROL_TIMEOUT,
        cancel,
    )?;
    if response.status != 200 {
        return Err(AcquireError::protocol(ProtocolFault::CapabilitiesStatus(
            response.status,
        )));
    }
    parse_capabilities(&String::from_utf8_lossy(&response.body))
}

pub fn scan_job(
    endpoint: &EsclEndpoint,
    settings: &RequestedSettings,
    scan_timeout: Duration,
    cancel: &CancelToken,
) -> Result<Vec<HardwareScan>, AcquireError> {
    cancel.check()?;
    if settings.request_ir {
        return Err(AcquireError::UnsupportedIr);
    }
    if matches!(
        settings.bit_depth_per_channel,
        BitDepth::Bit1 | BitDepth::Bit10 | BitDepth::Bit12 | BitDepth::Bit14
    ) {
        return Err(AcquireError::UnsupportedBitDepth {
            requested: settings.bit_depth_per_channel,
        });
    }
    let capabilities = probe_capabilities(endpoint, cancel)?;
    let source_capabilities =
        capabilities
            .source(settings.media_source)
            .ok_or(AcquireError::UnsupportedMediaSource {
                media_source: settings.media_source,
            })?;
    let dpi = requested_dpi(settings)?;
    let mode = EsclColorMode::for_bit_depth(settings.bit_depth_per_channel);
    if !source_capabilities.color_modes.contains(&mode) {
        return Err(AcquireError::UnsupportedColorMode { mode });
    }
    if !source_capabilities.resolutions_dpi.contains(&dpi) {
        return Err(AcquireError::UnsupportedResolution {
            dpi,
            supported: source_capabilities.resolutions_dpi.clone(),
        });
    }
    let format = source_capabilities
        .document_formats
        .first()
        .copied()
        .ok_or(AcquireError::UnsupportedDocumentFormat)?;
    let body = scan_settings(settings, dpi, mode, format, source_capabilities);
    cancel.check()?;
    let created = request(
        endpoint,
        "POST",
        &endpoint.path("/eSCL/ScanJobs"),
        Some(("text/xml", body.as_bytes())),
        CONTROL_TIMEOUT,
        &CancelToken::default(),
    )?;
    if !matches!(created.status, 200 | 201) {
        return Err(AcquireError::protocol(ProtocolFault::ScanJobsStatus(
            created.status,
        )));
    }
    let location = created
        .header("location")
        .ok_or_else(|| AcquireError::protocol(ProtocolFault::MissingLocation))?;
    let job_path = job_path(endpoint, location);
    let guard = EsclJobGuard::new(endpoint, job_path.clone());
    cancel.check()?;
    let device = capabilities.device()?;
    let backend = backend(BACKEND_NAME)?;
    let mut scans = Vec::new();
    let started = Instant::now();
    let target = format!("{job_path}/NextDocument");
    loop {
        let document = next_document(endpoint, &target, started, scan_timeout, cancel)?;
        if document.status == 404 {
            break;
        }
        if document.status != 200 {
            return Err(AcquireError::protocol(ProtocolFault::NextDocumentStatus(
                document.status,
            )));
        }
        let inspection = bitdepth::inspect_bytes(&document.body)?;
        scans.push(HardwareScan::measured(
            device.clone(),
            backend.clone(),
            settings,
            TransferFunction::Unknown,
            inspection,
            document.body,
        )?);
        if !matches!(
            settings.media_source,
            MediaSource::AdfSimplex | MediaSource::AdfDuplex
        ) {
            break;
        }
    }
    drop(guard);
    cancel.check()?;
    if scans.is_empty() {
        return Err(AcquireError::protocol(ProtocolFault::EmptyScan));
    }
    Ok(scans)
}

fn next_document(
    endpoint: &EsclEndpoint,
    target: &str,
    started: Instant,
    timeout: Duration,
    cancel: &CancelToken,
) -> Result<HttpResponse, AcquireError> {
    let mut busy = false;
    loop {
        cancel.check()?;
        let remaining = timeout.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return Err(if busy {
                AcquireError::protocol(ProtocolFault::ScannerBusy)
            } else {
                timeout_error(timeout)
            });
        }
        let result = request(endpoint, "GET", target, None, remaining, cancel);
        cancel.check()?;
        match result {
            Ok(response) if response.status == 503 => {
                busy = true;
                std::thread::sleep(CANCEL_POLL.min(timeout.saturating_sub(started.elapsed())));
            }
            Err(error)
                if busy
                    && (matches!(error, AcquireError::Timeout { .. })
                        || started.elapsed() >= timeout) =>
            {
                return Err(AcquireError::protocol(ProtocolFault::ScannerBusy));
            }
            result => return result,
        }
    }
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
        let _ = request(
            self.endpoint,
            "DELETE",
            &self.location,
            None,
            CONTROL_TIMEOUT,
            &CancelToken::default(),
        );
    }
}

fn scan_settings(
    settings: &RequestedSettings,
    dpi: u32,
    mode: EsclColorMode,
    format: EsclDocumentFormat,
    capabilities: &SourceCapabilities,
) -> String {
    let duplex = match settings.media_source {
        MediaSource::AdfDuplex => "<scan:Duplex>true</scan:Duplex>",
        _ => "",
    };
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
            "<pwg:DocumentFormat>{format}</pwg:DocumentFormat>",
            "<scan:DocumentFormatExt>{format}</scan:DocumentFormatExt>",
            "<scan:XResolution>{dpi}</scan:XResolution>",
            "<scan:YResolution>{dpi}</scan:YResolution>",
            "<scan:ColorMode>{mode}</scan:ColorMode>",
            "{duplex}",
            "<scan:CompressionFactor>0</scan:CompressionFactor>",
            "</scan:ScanSettings>"
        ),
        dpi = dpi,
        width = capabilities.max_width_300ths,
        height = capabilities.max_height_300ths,
        source = escl_input_source(settings.media_source),
        mode = mode.token(),
        format = format.token(),
        duplex = duplex,
    )
}

const fn escl_input_source(source: MediaSource) -> &'static str {
    match source {
        MediaSource::Platen => "Platen",
        MediaSource::AdfSimplex | MediaSource::AdfDuplex => "Feeder",
        MediaSource::TpuNegative | MediaSource::TpuPositive => "Film",
    }
}

pub fn parse_capabilities(xml: &str) -> Result<ScannerCapabilities, AcquireError> {
    let make_and_model = NonBlankText::new(
        first_text(xml, &["MakeAndModel"])
            .ok_or_else(|| AcquireError::protocol(ProtocolFault::MissingMakeAndModel))?,
    )?;
    let serial_number =
        first_text(xml, &["SerialNumber"]).and_then(|value| NonBlankText::new(value).ok());
    Ok(ScannerCapabilities {
        make_and_model,
        serial_number,
        sources: parse_sources(xml)?,
    })
}

const SOURCE_BLOCKS: [(&str, &[MediaSource]); 4] = [
    ("PlatenInputCaps", &[MediaSource::Platen]),
    ("AdfSimplexInputCaps", &[MediaSource::AdfSimplex]),
    ("AdfDuplexInputCaps", &[MediaSource::AdfDuplex]),
    (
        "FilmInputCaps",
        &[MediaSource::TpuNegative, MediaSource::TpuPositive],
    ),
];

fn parse_sources(xml: &str) -> Result<Vec<SourceCapabilities>, AcquireError> {
    let mut sources = Vec::new();
    for (tag, media_sources) in SOURCE_BLOCKS {
        for block in element_contents(xml, tag) {
            let resolutions_dpi = resolutions(block);
            let color_modes = color_modes(block);
            let document_formats = document_formats(block);
            let max_width_300ths = dimension(
                block,
                &["MaxWidth", "MaxImageWidth"],
                ProtocolFault::MissingMaxWidth,
            )?;
            let max_height_300ths = dimension(
                block,
                &["MaxHeight", "MaxImageHeight"],
                ProtocolFault::MissingMaxHeight,
            )?;
            for &source in media_sources {
                sources.push(SourceCapabilities {
                    source,
                    resolutions_dpi: resolutions_dpi.clone(),
                    color_modes: color_modes.clone(),
                    document_formats: document_formats.clone(),
                    max_width_300ths,
                    max_height_300ths,
                });
            }
        }
    }
    sources.sort_by_key(|caps| caps.source);
    sources.dedup_by_key(|caps| caps.source);
    Ok(sources)
}

fn document_formats(xml: &str) -> Vec<EsclDocumentFormat> {
    let advertised = texts(xml, "DocumentFormat")
        .into_iter()
        .chain(texts(xml, "DocumentFormatExt"))
        .collect::<Vec<_>>();
    [EsclDocumentFormat::Tiff, EsclDocumentFormat::Png]
        .into_iter()
        .filter(|format| advertised.iter().any(|value| value == format.token()))
        .collect()
}

fn resolutions(xml: &str) -> Vec<u32> {
    let mut values = texts(xml, "XResolution")
        .iter()
        .filter_map(|value| value.trim().parse::<u32>().ok())
        .filter(|value| *value > 0)
        .collect::<Vec<_>>();
    values.sort_unstable();
    values.dedup();
    values
}

fn color_modes(xml: &str) -> Vec<EsclColorMode> {
    let mut modes = Vec::new();
    for text in texts(xml, "ColorMode") {
        if let Some(mode) = EsclColorMode::from_token(text.trim())
            && !modes.contains(&mode)
        {
            modes.push(mode);
        }
    }
    modes
}

fn dimension(xml: &str, tags: &[&str], fault: ProtocolFault) -> Result<u32, AcquireError> {
    first_text(xml, tags)
        .and_then(|value| value.trim().parse::<u32>().ok())
        .filter(|value| *value > 0)
        .ok_or_else(|| AcquireError::protocol(fault))
}

fn texts(xml: &str, tag: &str) -> Vec<String> {
    element_contents(xml, tag)
        .into_iter()
        .map(strip_tags)
        .collect()
}

fn first_text(xml: &str, tags: &[&str]) -> Option<String> {
    tags.iter()
        .find_map(|tag| texts(xml, tag).into_iter().next())
}

fn element_contents<'a>(xml: &'a str, tag: &str) -> Vec<&'a str> {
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
        found.push(&content[..close]);
        rest = &content[close..];
    }
    found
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
    let mut depth = 0u32;
    for character in xml.chars() {
        match character {
            '<' => depth += 1,
            '>' => depth = depth.saturating_sub(1),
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
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

fn request(
    endpoint: &EsclEndpoint,
    method: &str,
    target: &str,
    body: Option<(&str, &[u8])>,
    timeout: Duration,
    cancel: &CancelToken,
) -> Result<HttpResponse, AcquireError> {
    cancel.check()?;
    let started = Instant::now();
    let authority = endpoint.authority();
    let address = (endpoint.host.as_str(), endpoint.port)
        .to_socket_addrs()
        .map_err(|source| AcquireError::transport(authority.clone(), source))?
        .next()
        .ok_or_else(|| AcquireError::protocol(ProtocolFault::UnresolvedEndpoint))?;
    let remaining = timeout.saturating_sub(started.elapsed());
    if remaining.is_zero() {
        return Err(timeout_error(timeout));
    }
    let mut stream = TcpStream::connect_timeout(&address, remaining)
        .map_err(|source| AcquireError::transport(authority.clone(), source))?;
    cancel.check()?;
    let remaining = timeout.saturating_sub(started.elapsed());
    if remaining.is_zero() {
        return Err(timeout_error(timeout));
    }
    stream
        .set_write_timeout(Some(remaining))
        .map_err(|source| AcquireError::transport(authority.clone(), source))?;
    let content = body.map(|(_, bytes)| bytes);
    let mut head =
        format!("{method} {target} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\n",);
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
        .map_err(|source| AcquireError::transport(authority.clone(), source))?;
    ResponseReader {
        stream,
        authority,
        started,
        timeout,
        cancel,
    }
    .response()
}

fn timeout_error(timeout: Duration) -> AcquireError {
    AcquireError::Timeout {
        millis: u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX),
    }
}

struct ResponseReader<'a> {
    stream: TcpStream,
    authority: String,
    started: Instant,
    timeout: Duration,
    cancel: &'a CancelToken,
}

impl ResponseReader<'_> {
    fn read_more(&mut self, bytes: &mut Vec<u8>) -> Result<bool, AcquireError> {
        let mut buffer = [0; READ_BUFFER_SIZE];
        loop {
            self.cancel.check()?;
            let remaining = self.timeout.saturating_sub(self.started.elapsed());
            if remaining.is_zero() {
                return Err(timeout_error(self.timeout));
            }
            self.stream
                .set_read_timeout(Some(remaining.min(CANCEL_POLL)))
                .map_err(|source| AcquireError::transport(&self.authority, source))?;
            match self.stream.read(&mut buffer) {
                Ok(0) => return Ok(false),
                Ok(count) => {
                    bytes.extend_from_slice(&buffer[..count]);
                    return Ok(true);
                }
                Err(source)
                    if matches!(
                        source.kind(),
                        std::io::ErrorKind::WouldBlock
                            | std::io::ErrorKind::TimedOut
                            | std::io::ErrorKind::Interrupted
                    ) => {}
                Err(source) => return Err(AcquireError::transport(&self.authority, source)),
            }
        }
    }

    fn response(mut self) -> Result<HttpResponse, AcquireError> {
        let mut raw = Vec::new();
        let split = loop {
            if let Some(split) = raw.windows(4).position(|window| window == b"\r\n\r\n") {
                break split;
            }
            if !self.read_more(&mut raw)? {
                return Err(AcquireError::protocol(ProtocolFault::IncompleteHeaders));
            }
        };
        let mut response = parse_headers(&raw[..split])?;
        let mut body = raw.split_off(split + 4);
        response.body = if response.header("transfer-encoding").is_some_and(|value| {
            value
                .split(',')
                .any(|coding| coding.trim().eq_ignore_ascii_case("chunked"))
        }) {
            self.chunked(body)?
        } else if let Some(length) = response.header("content-length") {
            let expected = length
                .parse::<usize>()
                .map_err(|_| AcquireError::protocol(ProtocolFault::InvalidContentLength))?;
            while body.len() < expected && self.read_more(&mut body)? {}
            if body.len() < expected {
                return Err(AcquireError::protocol(ProtocolFault::TruncatedBody {
                    received: body.len(),
                    expected,
                }));
            }
            body.truncate(expected);
            body
        } else if matches!(response.status, 204 | 304) {
            Vec::new()
        } else {
            while self.read_more(&mut body)? {}
            body
        };
        self.cancel.check()?;
        Ok(response)
    }

    fn chunked(&mut self, mut body: Vec<u8>) -> Result<Vec<u8>, AcquireError> {
        let mut decoded = Vec::new();
        let mut cursor = 0;
        loop {
            let line_end = self.chunk_line(&mut body, cursor)?;
            let header = std::str::from_utf8(&body[cursor..line_end])
                .map_err(|_| AcquireError::protocol(ProtocolFault::NonUtf8Chunk))?;
            let size = usize::from_str_radix(header.split(';').next().unwrap_or("").trim(), 16)
                .map_err(|_| AcquireError::protocol(ProtocolFault::InvalidChunkSize))?;
            cursor = line_end + 2;
            if size == 0 {
                loop {
                    let end = self.chunk_line(&mut body, cursor)?;
                    if end == cursor {
                        return Ok(decoded);
                    }
                    cursor = end + 2;
                }
            }
            let end = cursor
                .checked_add(size)
                .and_then(|end| end.checked_add(2))
                .ok_or_else(|| AcquireError::protocol(ProtocolFault::TruncatedChunk))?;
            while body.len() < end && self.read_more(&mut body)? {}
            if body.len() < end || &body[end - 2..end] != b"\r\n" {
                return Err(AcquireError::protocol(ProtocolFault::TruncatedChunk));
            }
            decoded.extend_from_slice(&body[cursor..end - 2]);
            cursor = end;
            if cursor >= READ_BUFFER_SIZE || cursor == body.len() {
                body.drain(..cursor);
                cursor = 0;
            }
        }
    }

    fn chunk_line(&mut self, body: &mut Vec<u8>, cursor: usize) -> Result<usize, AcquireError> {
        loop {
            if let Some(end) = body[cursor..]
                .windows(2)
                .position(|window| window == b"\r\n")
            {
                return Ok(cursor + end);
            }
            if !self.read_more(body)? {
                return Err(AcquireError::protocol(ProtocolFault::UnterminatedChunk));
            }
        }
    }
}

fn parse_headers(raw: &[u8]) -> Result<HttpResponse, AcquireError> {
    let header_text = String::from_utf8_lossy(raw);
    let mut lines = header_text.split("\r\n");
    let status_line = lines
        .next()
        .ok_or_else(|| AcquireError::protocol(ProtocolFault::MissingStatusLine))?;
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| AcquireError::protocol(ProtocolFault::InvalidStatusLine))?;
    let headers = lines
        .filter_map(|line| {
            let (name, value) = line.split_once(':')?;
            Some((name.trim().to_owned(), value.trim().to_owned()))
        })
        .collect();
    Ok(HttpResponse {
        status,
        headers,
        body: Vec::new(),
    })
}

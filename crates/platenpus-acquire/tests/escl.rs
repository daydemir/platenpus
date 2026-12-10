use image::{DynamicImage, ImageBuffer, ImageFormat, Rgb};
use platenpus_acquire::{
    AcquireError, BitDepthRequirement, EsclColorMode, EsclEndpoint, escl::scan_job,
    parse_capabilities, probe_capabilities,
};
use platenpus_contracts::{
    BitDepth, MediaSource, PositiveFinite, RequestedSettings, TransferFunction, Transport,
};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

const CAPABILITIES: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<scan:ScannerCapabilities xmlns:scan="http://schemas.hp.com/imaging/escl/2011/05/03" xmlns:pwg="http://www.pwg.org/schemas/2010/12/sm">
  <pwg:MakeAndModel>Platenpus Virtual 9000</pwg:MakeAndModel>
  <pwg:SerialNumber>VIRTUAL-0001</pwg:SerialNumber>
  <scan:Platen>
    <scan:PlatenInputCaps>
      <scan:MinWidth>16</scan:MinWidth>
      <scan:MaxWidth>1200</scan:MaxWidth>
      <scan:MaxHeight>1600</scan:MaxHeight>
      <scan:SettingProfiles>
        <scan:SettingProfile>
          <scan:ColorModes>
            <scan:ColorMode>RGB24</scan:ColorMode>
            <scan:ColorMode>RGB48</scan:ColorMode>
          </scan:ColorModes>
          <scan:SupportedResolutions>
            <scan:DiscreteResolutions>
              <scan:DiscreteResolution><scan:XResolution>300</scan:XResolution><scan:YResolution>300</scan:YResolution></scan:DiscreteResolution>
            </scan:DiscreteResolutions>
          </scan:SupportedResolutions>
        </scan:SettingProfile>
      </scan:SettingProfiles>
      <scan:InputSource>Platen</scan:InputSource>
    </scan:PlatenInputCaps>
  </scan:Platen>
</scan:ScannerCapabilities>"#;

const FEEDER_CAPABILITIES: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<scan:ScannerCapabilities xmlns:scan="http://schemas.hp.com/imaging/escl/2011/05/03" xmlns:pwg="http://www.pwg.org/schemas/2010/12/sm">
  <pwg:MakeAndModel>Platenpus Virtual 9000</pwg:MakeAndModel>
  <scan:Adf>
    <scan:AdfSimplexInputCaps>
      <scan:MaxWidth>1200</scan:MaxWidth>
      <scan:MaxHeight>1600</scan:MaxHeight>
      <scan:SettingProfiles>
        <scan:SettingProfile>
          <scan:ColorModes>
            <scan:ColorMode>RGB24</scan:ColorMode>
            <scan:ColorMode>RGB48</scan:ColorMode>
          </scan:ColorModes>
          <scan:SupportedResolutions>
            <scan:DiscreteResolutions>
              <scan:DiscreteResolution><scan:XResolution>300</scan:XResolution><scan:YResolution>300</scan:YResolution></scan:DiscreteResolution>
            </scan:DiscreteResolutions>
          </scan:SupportedResolutions>
        </scan:SettingProfile>
      </scan:SettingProfiles>
      <scan:InputSource>Feeder</scan:InputSource>
    </scan:AdfSimplexInputCaps>
    <scan:AdfDuplexInputCaps>
      <scan:MaxWidth>1200</scan:MaxWidth>
      <scan:MaxHeight>1600</scan:MaxHeight>
      <scan:SettingProfiles>
        <scan:SettingProfile>
          <scan:ColorModes>
            <scan:ColorMode>RGB24</scan:ColorMode>
            <scan:ColorMode>RGB48</scan:ColorMode>
          </scan:ColorModes>
          <scan:SupportedResolutions>
            <scan:DiscreteResolutions>
              <scan:DiscreteResolution><scan:XResolution>300</scan:XResolution><scan:YResolution>300</scan:YResolution></scan:DiscreteResolution>
            </scan:DiscreteResolutions>
          </scan:SupportedResolutions>
        </scan:SettingProfile>
      </scan:SettingProfiles>
      <scan:InputSource>ADFDuplex</scan:InputSource>
    </scan:AdfDuplexInputCaps>
  </scan:Adf>
</scan:ScannerCapabilities>"#;

const NO_MODES_CAPABILITIES: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<scan:ScannerCapabilities xmlns:scan="http://schemas.hp.com/imaging/escl/2011/05/03" xmlns:pwg="http://www.pwg.org/schemas/2010/12/sm">
  <pwg:MakeAndModel>Platenpus Virtual 9000</pwg:MakeAndModel>
  <scan:Platen>
    <scan:PlatenInputCaps>
      <scan:MaxWidth>1200</scan:MaxWidth>
      <scan:MaxHeight>1600</scan:MaxHeight>
      <scan:InputSource>Platen</scan:InputSource>
    </scan:PlatenInputCaps>
  </scan:Platen>
</scan:ScannerCapabilities>"#;

const UNNAMED_CAPABILITIES: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<scan:ScannerCapabilities xmlns:scan="http://schemas.hp.com/imaging/escl/2011/05/03" xmlns:pwg="http://www.pwg.org/schemas/2010/12/sm">
  <pwg:MakeAndModel>Unnamed</pwg:MakeAndModel>
  <scan:Platen>
    <scan:PlatenInputCaps>
      <scan:MaxWidth>1200</scan:MaxWidth>
      <scan:MaxHeight>1600</scan:MaxHeight>
      <scan:InputSource>Platen</scan:InputSource>
    </scan:PlatenInputCaps>
  </scan:Platen>
</scan:ScannerCapabilities>"#;

#[derive(Clone, Copy, PartialEq, Eq)]
enum DocumentMode {
    True16Chunked,
    Padded16Length,
    Truncated,
}

struct VirtualEsclServer {
    address: SocketAddr,
    stop: Arc<AtomicBool>,
    requests: Arc<Mutex<Vec<String>>>,
    bodies: Arc<Mutex<Vec<String>>>,
    handle: Option<JoinHandle<()>>,
}

impl VirtualEsclServer {
    fn start(mode: DocumentMode) -> Self {
        Self::start_with(mode, CAPABILITIES)
    }

    fn start_with(mode: DocumentMode, capabilities: &'static str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let address = listener.local_addr().expect("address");
        listener.set_nonblocking(false).expect("blocking listener");
        let stop = Arc::new(AtomicBool::new(false));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let bodies = Arc::new(Mutex::new(Vec::new()));
        let document = document_bytes(mode);
        let stop_thread = Arc::clone(&stop);
        let requests_thread = Arc::clone(&requests);
        let bodies_thread = Arc::clone(&bodies);
        let handle = thread::spawn(move || {
            for incoming in listener.incoming() {
                if stop_thread.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = incoming else {
                    break;
                };
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .expect("read timeout");
                serve(
                    &mut stream,
                    mode,
                    capabilities,
                    &document,
                    &requests_thread,
                    &bodies_thread,
                );
            }
        });
        Self {
            address,
            stop,
            requests,
            bodies,
            handle: Some(handle),
        }
    }

    fn url(&self) -> String {
        format!("http://{}", self.address)
    }

    fn requests(&self) -> Vec<String> {
        self.requests.lock().expect("requests").clone()
    }

    fn bodies(&self) -> Vec<String> {
        self.bodies.lock().expect("bodies").clone()
    }

    fn deleted_job(&self) -> bool {
        self.requests()
            .iter()
            .any(|line| line.starts_with("DELETE /eSCL/ScanJobs/1"))
    }
}

impl Drop for VirtualEsclServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect_timeout(&self.address, Duration::from_millis(200));
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn document_bytes(mode: DocumentMode) -> Vec<u8> {
    let dynamic = match mode {
        DocumentMode::True16Chunked => {
            DynamicImage::ImageRgb16(ImageBuffer::from_fn(128, 96, |x, y| {
                let value = 2000 + ((x * 811 + y * 1237) % 60_000) as u16;
                Rgb([value, value.wrapping_mul(3), value.wrapping_mul(5)])
            }))
        }
        _ => DynamicImage::ImageRgb16(ImageBuffer::from_fn(128, 96, |x, y| {
            let value = ((x * 13 + y * 7) % 256) as u16 * 257;
            Rgb([value, value, value])
        })),
    };
    let mut buffer = std::io::Cursor::new(Vec::new());
    dynamic
        .write_to(&mut buffer, ImageFormat::Tiff)
        .expect("encode document");
    buffer.into_inner()
}

fn serve(
    stream: &mut TcpStream,
    mode: DocumentMode,
    capabilities: &'static str,
    document: &[u8],
    requests: &Mutex<Vec<String>>,
    bodies: &Mutex<Vec<String>>,
) {
    let Some(request) = read_request(stream) else {
        return;
    };
    let (head, body) = request;
    let mut words = head.split_whitespace();
    let method = words.next().unwrap_or_default();
    let target = words.next().unwrap_or_default();
    requests
        .lock()
        .expect("record")
        .push(format!("{method} {target}"));
    if !body.is_empty() {
        bodies
            .lock()
            .expect("body")
            .push(String::from_utf8_lossy(&body).into_owned());
    }
    let response = match (method, target) {
        ("GET", "/eSCL/ScannerCapabilities") => text_response(200, capabilities.as_bytes()),
        ("POST", "/eSCL/ScanJobs") => response(201, &["Location: /eSCL/ScanJobs/1"], b""),
        ("GET", "/eSCL/ScanJobs/1/NextDocument") => match mode {
            DocumentMode::True16Chunked => chunked_response(document),
            DocumentMode::Padded16Length => binary_response(document),
            DocumentMode::Truncated => truncated_response(document),
        },
        ("DELETE", _) => text_response(200, b""),
        _ => text_response(404, b""),
    };
    let _ = stream.write_all(&response);
}

fn read_request(stream: &mut TcpStream) -> Option<(String, Vec<u8>)> {
    let mut collected = Vec::new();
    let mut buffer = [0u8; 1024];
    let end = loop {
        let read = stream.read(&mut buffer).ok()?;
        if read == 0 {
            return None;
        }
        collected.extend_from_slice(&buffer[..read]);
        if let Some(end) = collected
            .windows(4)
            .position(|window| window == b"\r\n\r\n")
        {
            break end;
        }
    };
    let head = String::from_utf8(collected[..end].to_vec()).ok()?;
    let length = head
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            match name.trim().eq_ignore_ascii_case("content-length") {
                true => value.trim().parse::<usize>().ok(),
                false => None,
            }
        })
        .unwrap_or(0);
    let mut body = collected[end + 4..].to_vec();
    while body.len() < length {
        let read = stream.read(&mut buffer).ok()?;
        if read == 0 {
            break;
        }
        body.extend_from_slice(&buffer[..read]);
    }
    Some((head, body))
}

fn response(status: u16, headers: &[&str], body: &[u8]) -> Vec<u8> {
    let mut response = format!("HTTP/1.1 {status} OK\r\n").into_bytes();
    for header in headers {
        response.extend_from_slice(header.as_bytes());
        response.extend_from_slice(b"\r\n");
    }
    response.extend_from_slice(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes());
    response.extend_from_slice(body);
    response
}

fn text_response(status: u16, body: &[u8]) -> Vec<u8> {
    response(status, &["Content-Type: text/xml"], body)
}

fn binary_response(body: &[u8]) -> Vec<u8> {
    response(200, &["Content-Type: image/tiff"], body)
}

fn chunked_response(body: &[u8]) -> Vec<u8> {
    let mut response = Vec::new();
    response.extend_from_slice(
        b"HTTP/1.1 200 OK\r\nContent-Type: image/tiff\r\nTransfer-Encoding: chunked\r\n\r\n",
    );
    for chunk in body.chunks(4096) {
        response.extend_from_slice(format!("{:x}\r\n", chunk.len()).as_bytes());
        response.extend_from_slice(chunk);
        response.extend_from_slice(b"\r\n");
    }
    response.extend_from_slice(b"0\r\n\r\n");
    response
}

fn truncated_response(body: &[u8]) -> Vec<u8> {
    let mut response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: image/tiff\r\nContent-Length: {}\r\n\r\n",
        body.len()
    )
    .into_bytes();
    response.extend_from_slice(&body[..body.len() / 3]);
    response
}

fn settings(bit_depth: BitDepth, media_source: MediaSource, dpi: f64) -> RequestedSettings {
    RequestedSettings {
        dpi: PositiveFinite::new(dpi).expect("dpi"),
        bit_depth_per_channel: bit_depth,
        media_source,
        request_ir: false,
        exposure_ev: None,
    }
}

fn platen(bit_depth: BitDepth) -> RequestedSettings {
    settings(bit_depth, MediaSource::Platen, 300.0)
}

#[test]
fn true_sixteen_bit_transfer_is_chunked_measured_and_cleaned_up() {
    let server = VirtualEsclServer::start(DocumentMode::True16Chunked);
    let endpoint = EsclEndpoint::parse(&server.url()).expect("endpoint");
    let scan = scan_job(
        &endpoint,
        &platen(BitDepth::Bit16),
        BitDepthRequirement::True16Bit,
    )
    .expect("scan");
    assert_eq!(scan.device.transport, Transport::Escl);
    assert_eq!(scan.transfer_function, TransferFunction::Unknown);
    assert_eq!(scan.inspection.effective_bit_depth, BitDepth::Bit16);
    assert!(!scan.inspection.padded_bit_depth);
    assert!(scan.actual.effective_bit_depth_verified);
    assert!(scan.bytes.len() > 1000);
    assert!(server.deleted_job());
}

#[test]
fn padded_sixteen_bit_transfer_is_rejected_after_cleanup() {
    let server = VirtualEsclServer::start(DocumentMode::Padded16Length);
    let endpoint = EsclEndpoint::parse(&server.url()).expect("endpoint");
    assert!(matches!(
        scan_job(
            &endpoint,
            &platen(BitDepth::Bit16),
            BitDepthRequirement::True16Bit,
        ),
        Err(AcquireError::PaddedBitDepth { .. })
    ));
    assert!(server.deleted_job());
}

#[test]
fn aborted_transfer_fails_and_still_deletes_the_job() {
    let server = VirtualEsclServer::start(DocumentMode::Truncated);
    let endpoint = EsclEndpoint::parse(&server.url()).expect("endpoint");
    assert!(matches!(
        scan_job(
            &endpoint,
            &platen(BitDepth::Bit16),
            BitDepthRequirement::True16Bit,
        ),
        Err(AcquireError::Protocol { .. })
    ));
    assert!(server.deleted_job());
}

#[test]
fn duplex_captures_ask_the_scanner_for_duplex_scanning() {
    let server = VirtualEsclServer::start_with(DocumentMode::True16Chunked, FEEDER_CAPABILITIES);
    let endpoint = EsclEndpoint::parse(&server.url()).expect("endpoint");
    scan_job(
        &endpoint,
        &settings(BitDepth::Bit8, MediaSource::AdfDuplex, 300.0),
        BitDepthRequirement::Any,
    )
    .expect("scan");
    assert!(
        server
            .bodies()
            .iter()
            .any(|body| body.contains("<scan:Duplex>true</scan:Duplex>"))
    );
}

#[test]
fn simplex_captures_never_ask_for_duplex_scanning() {
    let server = VirtualEsclServer::start_with(DocumentMode::True16Chunked, FEEDER_CAPABILITIES);
    let endpoint = EsclEndpoint::parse(&server.url()).expect("endpoint");
    scan_job(
        &endpoint,
        &settings(BitDepth::Bit8, MediaSource::AdfSimplex, 300.0),
        BitDepthRequirement::Any,
    )
    .expect("scan");
    assert!(server.bodies().iter().all(|body| !body.contains("Duplex")));
}

#[test]
fn unadvertised_media_sources_fail_before_a_job_is_created() {
    let server = VirtualEsclServer::start(DocumentMode::True16Chunked);
    let endpoint = EsclEndpoint::parse(&server.url()).expect("endpoint");
    assert!(matches!(
        scan_job(
            &endpoint,
            &settings(BitDepth::Bit8, MediaSource::AdfSimplex, 300.0),
            BitDepthRequirement::Any,
        ),
        Err(AcquireError::UnsupportedMediaSource { .. })
    ));
    assert!(
        server
            .requests()
            .iter()
            .all(|line| !line.starts_with("POST"))
    );
}

#[test]
fn infrared_requests_fail_before_the_scanner_is_contacted() {
    let server = VirtualEsclServer::start(DocumentMode::True16Chunked);
    let endpoint = EsclEndpoint::parse(&server.url()).expect("endpoint");
    let mut request = platen(BitDepth::Bit16);
    request.request_ir = true;
    assert!(matches!(
        scan_job(&endpoint, &request, BitDepthRequirement::Any),
        Err(AcquireError::UnsupportedIr)
    ));
    assert!(server.requests().is_empty());
}

#[test]
fn resolutions_outside_the_advertised_set_are_rejected() {
    let server = VirtualEsclServer::start(DocumentMode::True16Chunked);
    let endpoint = EsclEndpoint::parse(&server.url()).expect("endpoint");
    assert!(matches!(
        scan_job(
            &endpoint,
            &settings(BitDepth::Bit16, MediaSource::Platen, 600.0),
            BitDepthRequirement::True16Bit,
        ),
        Err(AcquireError::UnsupportedResolution { dpi: 600, .. })
    ));
}

#[test]
fn scanners_that_advertise_no_modes_support_nothing() {
    let capabilities = parse_capabilities(NO_MODES_CAPABILITIES).expect("capabilities");
    assert!(capabilities.color_modes.is_empty());
    assert!(!capabilities.supports(EsclColorMode::Rgb24));
    assert!(!capabilities.supports(EsclColorMode::Rgb48));
}

#[test]
fn capabilities_are_parsed_into_typed_settings() {
    let server = VirtualEsclServer::start(DocumentMode::True16Chunked);
    let endpoint = EsclEndpoint::parse(&server.url()).expect("endpoint");
    let capabilities = probe_capabilities(&endpoint).expect("capabilities");
    assert_eq!(capabilities.max_width_300ths, 1200);
    assert_eq!(capabilities.max_height_300ths, 1600);
    assert!(capabilities.resolutions_dpi.contains(&300));
    assert!(capabilities.supports(EsclColorMode::Rgb48));
    assert_eq!(
        capabilities.device().expect("device").transport,
        Transport::Escl
    );
}

#[test]
fn a_device_name_without_a_space_cannot_be_split() {
    let capabilities = parse_capabilities(UNNAMED_CAPABILITIES).expect("capabilities");
    assert!(matches!(
        capabilities.device(),
        Err(AcquireError::MissingModel { .. })
    ));
}

#[test]
fn endpoints_reject_non_http_schemes() {
    assert!(matches!(
        EsclEndpoint::parse("https://scanner.local"),
        Err(AcquireError::MalformedEndpoint { .. })
    ));
}

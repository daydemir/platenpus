use image::{DynamicImage, ImageBuffer, ImageFormat, Rgb};
use platenpus_acquire::{
    AcquireError, ArchiveIntent, CancelToken, DepthVerdict, EsclColorMode, EsclDocumentFormat,
    EsclEndpoint, ProtocolFault, escl::scan_job, parse_capabilities, probe_capabilities,
};
use platenpus_contracts::{
    BatchId, BitDepth, MediaSource, PhysicalSide, PositiveFinite, ProducerVersion,
    RequestedSettings, TransferFunction, Transport,
};
use platenpus_core::{LedgerRecord, entries, init};
use platenpus_fixtures::escl_support::{
    CAPABILITIES, binary_response, read_request, response, text_response,
};
use platenpus_fixtures::sandbox;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const PLATEN_CAPABILITIES: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<scan:ScannerCapabilities xmlns:scan="http://schemas.hp.com/imaging/escl/2011/05/03" xmlns:pwg="http://www.pwg.org/schemas/2010/12/sm">
  <pwg:MakeAndModel>Platenpus Virtual 9000</pwg:MakeAndModel>
  <scan:Platen>
    <scan:PlatenInputCaps>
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
      <scan:DocumentFormat>image/tiff</scan:DocumentFormat>
    </scan:PlatenInputCaps>
  </scan:Platen>
</scan:ScannerCapabilities>"#;

const NO_MODES_CAPABILITIES: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<scan:ScannerCapabilities xmlns:scan="http://schemas.hp.com/imaging/escl/2011/05/03" xmlns:pwg="http://www.pwg.org/schemas/2010/12/sm">
  <pwg:MakeAndModel>Platenpus Virtual 9000</pwg:MakeAndModel>
  <scan:Platen>
    <scan:PlatenInputCaps>
      <scan:MaxWidth>1200</scan:MaxWidth>
      <scan:MaxHeight>1600</scan:MaxHeight>
      <scan:InputSource>Platen</scan:InputSource>
      <scan:DocumentFormat>image/tiff</scan:DocumentFormat>
    </scan:PlatenInputCaps>
  </scan:Platen>
</scan:ScannerCapabilities>"#;

const NO_RESOLUTIONS_CAPABILITIES: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<scan:ScannerCapabilities xmlns:scan="http://schemas.hp.com/imaging/escl/2011/05/03" xmlns:pwg="http://www.pwg.org/schemas/2010/12/sm">
  <pwg:MakeAndModel>Platenpus Virtual 9000</pwg:MakeAndModel>
  <scan:Platen>
    <scan:PlatenInputCaps>
      <scan:MaxWidth>1200</scan:MaxWidth>
      <scan:MaxHeight>1600</scan:MaxHeight>
      <scan:InputSource>Platen</scan:InputSource>
      <scan:DocumentFormat>image/tiff</scan:DocumentFormat>
      <scan:ColorMode>RGB48</scan:ColorMode>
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
      <scan:DocumentFormat>image/tiff</scan:DocumentFormat>
    </scan:PlatenInputCaps>
  </scan:Platen>
</scan:ScannerCapabilities>"#;

#[derive(Clone, Copy, PartialEq, Eq)]
enum DocumentMode {
    True16Chunked,
    Padded16,
    TwelfthBit,
    FourteenthBit,
    BusyOnce,
    Busy,
    KeepAliveLength,
    KeepAliveChunked,
    OverflowChunk,
    IncompleteChunk,
    MissingDpi,
    Truncated,
    Blank16,
    BlankDuplexBack,
    Png,
    StallOnce,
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
        Self::start_with(mode, CAPABILITIES, 1)
    }

    fn start_with(mut mode: DocumentMode, capabilities: &str, pages: usize) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let address = listener.local_addr().expect("address");
        listener.set_nonblocking(false).expect("blocking listener");
        let stop = Arc::new(AtomicBool::new(false));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let bodies = Arc::new(Mutex::new(Vec::new()));
        let documents = documents(mode, pages);
        let capabilities = capabilities.to_owned();
        let served = Arc::new(Mutex::new(0usize));
        let stop_thread = Arc::clone(&stop);
        let requests_thread = Arc::clone(&requests);
        let bodies_thread = Arc::clone(&bodies);
        let served_thread = Arc::clone(&served);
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
                    &mut mode,
                    &capabilities,
                    &documents,
                    &served_thread,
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

    fn posted(&self) -> bool {
        self.requests().iter().any(|line| line.starts_with("POST"))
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

fn documents(mode: DocumentMode, pages: usize) -> Vec<Vec<u8>> {
    (0..pages)
        .map(|page| match mode {
            DocumentMode::True16Chunked
            | DocumentMode::BusyOnce
            | DocumentMode::Busy
            | DocumentMode::KeepAliveLength
            | DocumentMode::KeepAliveChunked => page_tiff(2000 + page as u16 * 500, true),
            DocumentMode::Padded16 => page_tiff(0, false),
            DocumentMode::TwelfthBit | DocumentMode::FourteenthBit => {
                platenpus_fixtures::encode_tiff_rgb16(
                    &ImageBuffer::from_fn(128, 96, |x, y| {
                        let value = ((x * 97 + y * 31 + page as u32 * 13)
                            % if mode == DocumentMode::TwelfthBit {
                                4096
                            } else {
                                16384
                            }) as u16;
                        Rgb([value, value, value])
                    }),
                    300,
                )
            }
            DocumentMode::MissingDpi => encode_without_resolution(page as u32),
            DocumentMode::Truncated
            | DocumentMode::StallOnce
            | DocumentMode::OverflowChunk
            | DocumentMode::IncompleteChunk => page_tiff(2000, true),
            DocumentMode::BlankDuplexBack if page.is_multiple_of(2) => page_tiff(2000, true),
            DocumentMode::Blank16 | DocumentMode::BlankDuplexBack => {
                platenpus_fixtures::encode_tiff_rgb16(
                    &ImageBuffer::from_pixel(128, 96, Rgb([65535; 3])),
                    300,
                )
            }
            DocumentMode::Png => platenpus_fixtures::png_with_dpi(
                &platenpus_fixtures::encode_png(&image::RgbImage::from_fn(128, 96, |x, y| {
                    Rgb([((x + y) % 256) as u8; 3])
                })),
                300,
            ),
        })
        .collect()
}

fn page_tiff(seed: u16, true_sixteen: bool) -> Vec<u8> {
    let image = ImageBuffer::from_fn(128, 96, |x, y| {
        let value = match true_sixteen {
            true => seed + ((x * 811 + y * 1237) % 60_000) as u16,
            false => 0,
        };
        match true_sixteen {
            true => Rgb([value, value.wrapping_mul(3), value.wrapping_mul(5)]),
            false => {
                let padded = ((x * 13 + y * 7) % 256) as u16 * 257;
                Rgb([padded, padded, padded])
            }
        }
    });
    platenpus_fixtures::encode_tiff_rgb16(&image, 300)
}

fn encode_without_resolution(page: u32) -> Vec<u8> {
    let dynamic = DynamicImage::ImageRgb16(ImageBuffer::from_fn(128, 96, |x, y| {
        let value = 2000 + ((x * 811 + y * 1237 + page * 17) % 60_000) as u16;
        Rgb([value, value.wrapping_mul(3), value.wrapping_mul(5)])
    }));
    let mut buffer = std::io::Cursor::new(Vec::new());
    dynamic
        .write_to(&mut buffer, ImageFormat::Tiff)
        .expect("encode document");
    buffer.into_inner()
}

fn serve(
    stream: &mut TcpStream,
    mode: &mut DocumentMode,
    capabilities: &str,
    documents: &[Vec<u8>],
    served: &Mutex<usize>,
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
        ("POST", "/eSCL/ScanJobs") => {
            *served.lock().expect("served") = 0;
            response(201, &["Location: /eSCL/ScanJobs/1"], b"")
        }
        ("GET", "/eSCL/ScanJobs/1/NextDocument")
            if matches!(*mode, DocumentMode::BusyOnce | DocumentMode::Busy) =>
        {
            if *mode == DocumentMode::BusyOnce {
                *mode = DocumentMode::True16Chunked;
            }
            response(503, &[], b"")
        }
        ("GET", "/eSCL/ScanJobs/1/NextDocument") => {
            let index = {
                let mut served = served.lock().expect("served");
                let index = *served;
                *served += 1;
                index
            };
            if *mode == DocumentMode::StallOnce {
                *mode = DocumentMode::True16Chunked;
                let _ = stream.read(&mut [0u8; 1]);
                return;
            }
            match documents.get(index) {
                Some(document) => match *mode {
                    DocumentMode::True16Chunked | DocumentMode::KeepAliveChunked => {
                        chunked_response(document)
                    }
                    DocumentMode::Truncated => truncated_response(document),
                    DocumentMode::OverflowChunk => format!(
                        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n",
                        usize::MAX
                    )
                    .into_bytes(),
                    DocumentMode::IncompleteChunk => {
                        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n".to_vec()
                    }
                    DocumentMode::Png => binary_response(document, "image/png"),
                    _ => binary_response(document, "image/tiff"),
                },
                None => response(404, &[], b""),
            }
        }
        ("DELETE", _) => text_response(200, b""),
        _ => text_response(404, b""),
    };
    let _ = stream.write_all(&response);
    if matches!(
        *mode,
        DocumentMode::KeepAliveLength | DocumentMode::KeepAliveChunked
    ) {
        let _ = stream.read(&mut [0; 1]);
    }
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
    let mut scans = scan_job(
        &endpoint,
        &platen(BitDepth::Bit16),
        Duration::from_secs(30),
        &CancelToken::default(),
    )
    .expect("scan");
    assert_eq!(scans.len(), 1);
    let scan = scans.remove(0);
    assert_eq!(scan.device().transport, Transport::Escl);
    assert_eq!(scan.transfer_function(), TransferFunction::Unknown);
    assert_eq!(
        scan.inspection().depth_verdict(),
        DepthVerdict::Native {
            bits: BitDepth::Bit16
        }
    );
    assert_eq!(scan.actual().dpi_x.get(), 300.0);
    assert!(scan.actual().effective_bit_depth_verified);
    assert!(scan.bytes().len() > 1000);
    assert!(server.deleted_job());
}

#[test]
fn padded_sixteen_bit_transfer_is_rejected_after_cleanup() {
    let server = VirtualEsclServer::start(DocumentMode::Padded16);
    let endpoint = EsclEndpoint::parse(&server.url()).expect("endpoint");
    assert!(matches!(
        scan_job(
            &endpoint,
            &platen(BitDepth::Bit16),
            Duration::from_secs(30),
            &CancelToken::default()
        ),
        Err(AcquireError::PaddedBitDepth { .. })
    ));
    assert!(server.deleted_job());
}

#[test]
fn right_aligned_twelve_bit_delivery_is_rejected_for_eight_and_sixteen_bits() {
    let server = VirtualEsclServer::start(DocumentMode::TwelfthBit);
    let endpoint = EsclEndpoint::parse(&server.url()).expect("endpoint");
    for depth in [BitDepth::Bit8, BitDepth::Bit16] {
        assert!(matches!(
            scan_job(
                &endpoint,
                &platen(depth),
                Duration::from_secs(30),
                &CancelToken::default()
            ),
            Err(AcquireError::AmbiguousBitDepth)
        ));
    }
    assert!(server.deleted_job());
}

#[test]
fn images_without_resolution_metadata_fail_instead_of_inventing_dpi() {
    let server = VirtualEsclServer::start(DocumentMode::MissingDpi);
    let endpoint = EsclEndpoint::parse(&server.url()).expect("endpoint");
    assert!(matches!(
        scan_job(
            &endpoint,
            &platen(BitDepth::Bit16),
            Duration::from_secs(30),
            &CancelToken::default()
        ),
        Err(AcquireError::MissingMeasuredDpi)
    ));
}

#[test]
fn aborted_transfer_fails_and_still_deletes_the_job() {
    let server = VirtualEsclServer::start(DocumentMode::Truncated);
    let endpoint = EsclEndpoint::parse(&server.url()).expect("endpoint");
    assert!(matches!(
        scan_job(
            &endpoint,
            &platen(BitDepth::Bit16),
            Duration::from_secs(30),
            &CancelToken::default()
        ),
        Err(AcquireError::Protocol { .. })
    ));
    assert!(server.deleted_job());
}

#[test]
fn duplex_captures_ask_for_duplex_and_take_every_document() {
    let server = VirtualEsclServer::start_with(DocumentMode::True16Chunked, CAPABILITIES, 2);
    let endpoint = EsclEndpoint::parse(&server.url()).expect("endpoint");
    let scans = scan_job(
        &endpoint,
        &settings(BitDepth::Bit8, MediaSource::AdfDuplex, 300.0),
        Duration::from_secs(30),
        &CancelToken::default(),
    )
    .expect("scan");
    assert_eq!(scans.len(), 2);
    assert_ne!(scans[0].bytes(), scans[1].bytes());
    assert!(
        server
            .bodies()
            .iter()
            .any(|body| body.contains("<scan:Duplex>true</scan:Duplex>"))
    );
}

#[test]
fn duplex_pages_archive_alternating_front_and_back_sides() {
    let server = VirtualEsclServer::start_with(DocumentMode::True16Chunked, CAPABILITIES, 2);
    let endpoint = EsclEndpoint::parse(&server.url()).expect("endpoint");
    let scans = scan_job(
        &endpoint,
        &settings(BitDepth::Bit16, MediaSource::AdfDuplex, 300.0),
        Duration::from_secs(30),
        &CancelToken::default(),
    )
    .expect("scan");
    let root = sandbox("acquire-escl-duplex");
    init(&root).expect("init");
    let report = platenpus_acquire::acquire_and_archive(
        &root,
        scans,
        ArchiveIntent {
            batch_id: BatchId::new("batch_duplex").expect("batch"),
            side: PhysicalSide::Front,
            producer_version: ProducerVersion::new("test/1").expect("producer"),
        },
    )
    .expect("archive");
    assert_eq!(report.receipts.len(), 2);
    let sides = entries(&root)
        .expect("entries")
        .into_iter()
        .filter_map(|entry| LedgerRecord::from_json(entry.record_raw().get()).ok())
        .filter_map(|record| match record {
            LedgerRecord::Capture(capture) => Some(capture.physical_side),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(sides, [PhysicalSide::DuplexFront, PhysicalSide::DuplexBack]);
}

#[test]
fn simplex_captures_never_ask_for_duplex_scanning() {
    let server = VirtualEsclServer::start_with(DocumentMode::True16Chunked, CAPABILITIES, 2);
    let endpoint = EsclEndpoint::parse(&format!("{}/eSCL/", server.url())).expect("endpoint");
    assert!(probe_capabilities(&endpoint, &CancelToken::default()).is_ok());
    let scans = scan_job(
        &endpoint,
        &settings(BitDepth::Bit8, MediaSource::AdfSimplex, 300.0),
        Duration::from_secs(30),
        &CancelToken::default(),
    )
    .expect("scan");
    assert_eq!(scans.len(), 2);
    assert_ne!(scans[0].bytes(), scans[1].bytes());
    assert!(server.bodies().iter().all(|body| !body.contains("Duplex")));
}

#[test]
fn unadvertised_media_sources_fail_before_a_job_is_created() {
    let server = VirtualEsclServer::start_with(DocumentMode::True16Chunked, PLATEN_CAPABILITIES, 1);
    let endpoint = EsclEndpoint::parse(&server.url()).expect("endpoint");
    assert!(matches!(
        scan_job(
            &endpoint,
            &settings(BitDepth::Bit8, MediaSource::AdfSimplex, 300.0),
            Duration::from_secs(30),
            &CancelToken::default(),
        ),
        Err(AcquireError::UnsupportedMediaSource { .. })
    ));
    assert!(!server.posted());
}

#[test]
fn infrared_requests_fail_before_the_scanner_is_contacted() {
    let server = VirtualEsclServer::start(DocumentMode::True16Chunked);
    let endpoint = EsclEndpoint::parse(&server.url()).expect("endpoint");
    let mut request = platen(BitDepth::Bit16);
    request.request_ir = true;
    assert!(matches!(
        scan_job(
            &endpoint,
            &request,
            Duration::from_secs(30),
            &CancelToken::default()
        ),
        Err(AcquireError::UnsupportedIr)
    ));
    assert!(server.requests().is_empty());
}

#[test]
fn unsupported_bit_depths_fail_before_the_scanner_is_contacted() {
    let server = VirtualEsclServer::start(DocumentMode::True16Chunked);
    let endpoint = EsclEndpoint::parse(&server.url()).expect("endpoint");
    for depth in [BitDepth::Bit10, BitDepth::Bit12, BitDepth::Bit14] {
        assert!(matches!(
            scan_job(&endpoint, &platen(depth), Duration::from_secs(30), &CancelToken::default()),
            Err(AcquireError::UnsupportedBitDepth { requested }) if requested == depth
        ));
    }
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
            Duration::from_secs(30),
            &CancelToken::default(),
        ),
        Err(AcquireError::UnsupportedResolution { dpi: 600, .. })
    ));
}

#[test]
fn scanners_that_advertise_no_modes_support_nothing() {
    let server =
        VirtualEsclServer::start_with(DocumentMode::True16Chunked, NO_MODES_CAPABILITIES, 1);
    let endpoint = EsclEndpoint::parse(&server.url()).expect("endpoint");
    assert!(matches!(
        scan_job(
            &endpoint,
            &platen(BitDepth::Bit16),
            Duration::from_secs(30),
            &CancelToken::default()
        ),
        Err(AcquireError::UnsupportedColorMode { .. })
    ));
    assert!(!server.posted());
}

#[test]
fn capabilities_are_parsed_per_source_into_typed_settings() {
    let server = VirtualEsclServer::start(DocumentMode::True16Chunked);
    let endpoint = EsclEndpoint::parse(&server.url()).expect("endpoint");
    let capabilities =
        probe_capabilities(&endpoint, &CancelToken::default()).expect("capabilities");
    let platen = capabilities
        .source(MediaSource::Platen)
        .expect("platen caps");
    assert_eq!(platen.max_width_300ths, 1200);
    assert_eq!(platen.max_height_300ths, 1600);
    assert_eq!(platen.resolutions_dpi, [300]);
    assert_eq!(platen.document_formats, [EsclDocumentFormat::Tiff]);
    assert!(platen.color_modes.contains(&EsclColorMode::Rgb48));
    assert!(
        capabilities
            .source(MediaSource::AdfDuplex)
            .expect("duplex caps")
            .color_modes
            .contains(&EsclColorMode::Rgb24)
    );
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
fn bracketed_ipv6_endpoints_keep_the_host_and_port_apart() {
    let endpoint = EsclEndpoint::parse("http://[::1]:8080/eSCL").expect("endpoint");
    assert_eq!(endpoint.host(), "::1");
    assert_eq!(endpoint.port(), 8080);
}

#[test]
fn endpoints_reject_non_http_schemes() {
    assert!(matches!(
        EsclEndpoint::parse("https://scanner.local"),
        Err(AcquireError::MalformedEndpoint { .. })
    ));
}

#[test]
fn scanners_that_advertise_no_resolutions_support_nothing() {
    let server =
        VirtualEsclServer::start_with(DocumentMode::True16Chunked, NO_RESOLUTIONS_CAPABILITIES, 1);
    let endpoint = EsclEndpoint::parse(&server.url()).expect("endpoint");
    assert!(matches!(
        scan_job(
            &endpoint,
            &platen(BitDepth::Bit16),
            Duration::from_secs(30),
            &CancelToken::default()
        ),
        Err(AcquireError::UnsupportedResolution { .. })
    ));
    assert!(!server.posted());
}

#[test]
fn dimensions_must_be_present_and_positive() {
    for (tag, expected) in [
        ("MaxWidth", ProtocolFault::MissingMaxWidth),
        ("MaxHeight", ProtocolFault::MissingMaxHeight),
    ] {
        let xml = PLATEN_CAPABILITIES
            .replace(&format!("<scan:{tag}>"), &format!("<scan:Omitted{tag}>"))
            .replace(&format!("</scan:{tag}>"), &format!("</scan:Omitted{tag}>"));
        let error = parse_capabilities(&xml).expect_err("missing dimension");
        assert!(
            matches!(error, AcquireError::Protocol { fault } if std::mem::discriminant(&fault) == std::mem::discriminant(&expected))
        );
    }
}

#[test]
fn document_formats_are_selected_per_source_in_preference_order() {
    let xml = CAPABILITIES.replacen(
        "<scan:DocumentFormat>image/tiff</scan:DocumentFormat>",
        "<scan:DocumentFormat>image/png</scan:DocumentFormat>",
        1,
    );
    let server = VirtualEsclServer::start_with(DocumentMode::Png, &xml, 1);
    let endpoint = EsclEndpoint::parse(&server.url()).expect("endpoint");
    let caps = probe_capabilities(&endpoint, &CancelToken::default()).expect("caps");
    assert_eq!(
        caps.source(MediaSource::Platen)
            .expect("platen")
            .document_formats,
        [EsclDocumentFormat::Png]
    );
    assert_eq!(
        caps.source(MediaSource::AdfDuplex)
            .expect("duplex")
            .document_formats,
        [EsclDocumentFormat::Tiff]
    );
    let scans = scan_job(
        &endpoint,
        &platen(BitDepth::Bit8),
        Duration::from_secs(30),
        &CancelToken::default(),
    )
    .expect("png scan");
    assert_eq!(scans[0].inspection().format(), ImageFormat::Png);
    assert!(server.bodies().iter().any(|body| body.contains("<scan:DocumentFormatExt>image/png</scan:DocumentFormatExt>")));
    let root = sandbox("acquire-escl-png");
    init(&root).expect("init");
    let report = platenpus_acquire::acquire_and_archive(&root, scans, archive_intent("png"))
        .expect("archive");
    let record: serde_json::Value =
        serde_json::from_str(report.receipts[0].record_raw().get()).expect("record");
    assert!(
        record["channel_planes"][0]["original_filename"]
            .as_str()
            .expect("filename")
            .ends_with(".png")
    );

    let xml = CAPABILITIES.replace(
        "<scan:DocumentFormat>image/tiff</scan:DocumentFormat>",
        "<scan:DocumentFormat>image/png</scan:DocumentFormat><scan:DocumentFormat>image/tiff</scan:DocumentFormat>",
    );
    let server = VirtualEsclServer::start_with(DocumentMode::True16Chunked, &xml, 1);
    let endpoint = EsclEndpoint::parse(&server.url()).expect("endpoint");
    scan_job(
        &endpoint,
        &platen(BitDepth::Bit16),
        Duration::from_secs(30),
        &CancelToken::default(),
    )
    .expect("tiff scan");
    assert!(
        server.bodies().iter().any(
            |body| body.contains("<scan:DocumentFormatExt>image/tiff</scan:DocumentFormatExt>")
        )
    );
}

#[test]
fn absent_or_unsupported_document_formats_fail_before_creating_a_job() {
    for advertised in ["", "<scan:DocumentFormat>image/jpeg</scan:DocumentFormat>"] {
        let xml = PLATEN_CAPABILITIES.replace(
            "<scan:DocumentFormat>image/tiff</scan:DocumentFormat>",
            advertised,
        );
        let server = VirtualEsclServer::start_with(DocumentMode::True16Chunked, &xml, 1);
        let endpoint = EsclEndpoint::parse(&server.url()).expect("endpoint");
        assert!(matches!(
            scan_job(
                &endpoint,
                &platen(BitDepth::Bit16),
                Duration::from_secs(30),
                &CancelToken::default()
            ),
            Err(AcquireError::UnsupportedDocumentFormat)
        ));
        assert!(!server.posted());
    }
}

#[test]
fn film_caps_expose_both_film_sources() {
    let xml = PLATEN_CAPABILITIES
        .replace("PlatenInputCaps", "FilmInputCaps")
        .replace(
            "<scan:InputSource>Platen</scan:InputSource>",
            "<scan:InputSource>Film</scan:InputSource>",
        );
    let caps = parse_capabilities(&xml).expect("caps");
    assert!(caps.source(MediaSource::TpuNegative).is_some());
    assert!(caps.source(MediaSource::TpuPositive).is_some());
    assert!(caps.source(MediaSource::Platen).is_none());
}

fn archive_intent(batch: &str) -> ArchiveIntent {
    ArchiveIntent {
        batch_id: BatchId::new(batch).expect("batch"),
        side: PhysicalSide::Front,
        producer_version: ProducerVersion::new("test/1").expect("producer"),
    }
}

#[test]
fn identical_duplex_pages_have_distinct_stable_ids_across_sides_pages_and_batches() {
    let server = VirtualEsclServer::start_with(DocumentMode::Blank16, CAPABILITIES, 4);
    let endpoint = EsclEndpoint::parse(&server.url()).expect("endpoint");
    let scans = scan_job(
        &endpoint,
        &settings(BitDepth::Bit16, MediaSource::AdfDuplex, 300.0),
        Duration::from_secs(30),
        &CancelToken::default(),
    )
    .expect("scan");
    assert!(
        scans
            .windows(2)
            .all(|pages| pages[0].bytes() == pages[1].bytes())
    );
    let root = sandbox("acquire-escl-identical-duplex");
    init(&root).expect("init");
    let first =
        platenpus_acquire::acquire_and_archive(&root, scans.clone(), archive_intent("batch_a"))
            .expect("archive");
    let replay =
        platenpus_acquire::acquire_and_archive(&root, scans.clone(), archive_intent("batch_a"))
            .expect("replay");
    let second = platenpus_acquire::acquire_and_archive(&root, scans, archive_intent("batch_b"))
        .expect("archive");
    assert_eq!(
        first
            .receipts
            .iter()
            .map(|r| r.sequence)
            .collect::<Vec<_>>(),
        replay
            .receipts
            .iter()
            .map(|r| r.sequence)
            .collect::<Vec<_>>()
    );
    let ids = first
        .receipts
        .iter()
        .chain(&second.receipts)
        .map(|r| {
            serde_json::from_str::<platenpus_contracts::CaptureRecord>(r.record_raw().get())
                .expect("record")
                .id
        })
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(ids.len(), 8);
    assert_eq!(
        platenpus_core::status(&root).expect("status").capture_count,
        8
    );
    assert!(platenpus_core::verify(&root, None).expect("verify").ok);
}

#[test]
fn an_odd_duplex_scan_fails_before_archiving_any_page() {
    let server = VirtualEsclServer::start_with(DocumentMode::Blank16, CAPABILITIES, 3);
    let endpoint = EsclEndpoint::parse(&server.url()).expect("endpoint");
    let scans = scan_job(
        &endpoint,
        &settings(BitDepth::Bit16, MediaSource::AdfDuplex, 300.0),
        Duration::from_secs(30),
        &CancelToken::default(),
    )
    .expect("scan");
    let root = sandbox("acquire-escl-odd-duplex");
    init(&root).expect("init");
    assert!(matches!(
        platenpus_acquire::acquire_and_archive(&root, scans, archive_intent("odd")),
        Err(AcquireError::OddDuplexPageCount { pages: 3 })
    ));
    assert_eq!(
        platenpus_core::status(&root).expect("status").capture_count,
        0
    );
    assert!(platenpus_core::verify(&root, None).expect("verify").ok);
}

#[test]
fn cancelling_a_stalled_document_deletes_the_job_and_the_next_scan_succeeds() {
    let server = VirtualEsclServer::start(DocumentMode::StallOnce);
    let endpoint = EsclEndpoint::parse(&server.url()).expect("endpoint");
    let token = CancelToken::default();
    let scan_token = token.clone();
    let scan_endpoint = endpoint.clone();
    let scan = thread::spawn(move || {
        scan_job(
            &scan_endpoint,
            &platen(BitDepth::Bit16),
            Duration::from_secs(30),
            &scan_token,
        )
    });
    let started = Instant::now();
    while !server
        .requests()
        .iter()
        .any(|request| request.ends_with("/NextDocument"))
    {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "scan never requested a document"
        );
        thread::sleep(Duration::from_millis(10));
    }
    let cancelled = Instant::now();
    token.cancel();
    assert!(matches!(
        scan.join().expect("scan thread"),
        Err(AcquireError::Cancelled)
    ));
    assert!(cancelled.elapsed() < Duration::from_secs(3));
    assert!(server.deleted_job());
    let scans = scan_job(
        &endpoint,
        &platen(BitDepth::Bit16),
        Duration::from_secs(30),
        &CancelToken::default(),
    )
    .expect("recovery scan");
    assert_eq!(scans.len(), 1);
    assert_eq!(
        server
            .requests()
            .iter()
            .filter(|line| line.starts_with("DELETE"))
            .count(),
        2
    );
}

#[test]
fn framed_responses_finish_without_waiting_for_tcp_eof() {
    for mode in [
        DocumentMode::KeepAliveLength,
        DocumentMode::KeepAliveChunked,
    ] {
        let server = VirtualEsclServer::start(mode);
        let endpoint = EsclEndpoint::parse(&server.url()).expect("endpoint");
        let scans = scan_job(
            &endpoint,
            &platen(BitDepth::Bit16),
            Duration::from_secs(2),
            &CancelToken::default(),
        )
        .expect("scan");
        assert_eq!(scans.len(), 1);
        assert!(server.deleted_job());
    }
}

#[test]
fn busy_scanner_is_retried_until_a_document_is_ready() {
    let server = VirtualEsclServer::start(DocumentMode::BusyOnce);
    let endpoint = EsclEndpoint::parse(&server.url()).expect("endpoint");
    let scans = scan_job(
        &endpoint,
        &platen(BitDepth::Bit16),
        Duration::from_secs(2),
        &CancelToken::default(),
    )
    .expect("scan");
    assert_eq!(scans.len(), 1);
    assert_eq!(
        server
            .requests()
            .iter()
            .filter(|request| request.ends_with("/NextDocument"))
            .count(),
        2
    );
}

#[test]
fn busy_scanner_deadline_returns_scanner_busy_and_deletes_job() {
    let server = VirtualEsclServer::start(DocumentMode::Busy);
    let endpoint = EsclEndpoint::parse(&server.url()).expect("endpoint");
    assert!(matches!(
        scan_job(
            &endpoint,
            &platen(BitDepth::Bit16),
            Duration::from_millis(250),
            &CancelToken::default()
        ),
        Err(AcquireError::Protocol {
            fault: ProtocolFault::ScannerBusy
        })
    ));
    assert!(server.deleted_job());
}

#[test]
fn right_aligned_fourteen_bit_delivery_is_rejected() {
    let server = VirtualEsclServer::start(DocumentMode::FourteenthBit);
    let endpoint = EsclEndpoint::parse(&server.url()).expect("endpoint");
    assert!(matches!(
        scan_job(
            &endpoint,
            &platen(BitDepth::Bit16),
            Duration::from_secs(2),
            &CancelToken::default()
        ),
        Err(AcquireError::AmbiguousBitDepth)
    ));
    assert!(server.deleted_job());
}

#[test]
fn eight_bit_delivery_cannot_satisfy_a_sixteen_bit_request() {
    let server = VirtualEsclServer::start(DocumentMode::Png);
    let endpoint = EsclEndpoint::parse(&server.url()).expect("endpoint");
    assert!(matches!(
        scan_job(
            &endpoint,
            &platen(BitDepth::Bit16),
            Duration::from_secs(2),
            &CancelToken::default()
        ),
        Err(AcquireError::InsufficientBitDepth {
            requested: BitDepth::Bit16,
            effective: BitDepth::Bit8
        })
    ));
}

#[test]
fn malformed_or_incomplete_chunk_frames_fail_before_decoding() {
    for mode in [DocumentMode::OverflowChunk, DocumentMode::IncompleteChunk] {
        let server = VirtualEsclServer::start(mode);
        let endpoint = EsclEndpoint::parse(&server.url()).expect("endpoint");
        assert!(matches!(
            scan_job(
                &endpoint,
                &platen(BitDepth::Bit16),
                Duration::from_secs(2),
                &CancelToken::default()
            ),
            Err(AcquireError::Protocol {
                fault: ProtocolFault::TruncatedChunk | ProtocolFault::UnterminatedChunk
            })
        ));
        assert!(server.deleted_job());
    }
}

#[test]
fn busy_retry_respects_cancellation() {
    let server = VirtualEsclServer::start(DocumentMode::Busy);
    let endpoint = EsclEndpoint::parse(&server.url()).expect("endpoint");
    let cancel = CancelToken::default();
    let scan_token = cancel.clone();
    let scan = thread::spawn(move || {
        scan_job(
            &endpoint,
            &platen(BitDepth::Bit16),
            Duration::from_secs(10),
            &scan_token,
        )
    });
    let started = Instant::now();
    while !server
        .requests()
        .iter()
        .any(|request| request.ends_with("/NextDocument"))
    {
        assert!(started.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(10));
    }
    cancel.cancel();
    assert!(matches!(
        scan.join().expect("scan"),
        Err(AcquireError::Cancelled)
    ));
    assert!(server.deleted_job());
}

#[test]
fn duplex_blank_back_is_archived_without_claiming_verified_precision() {
    let server = VirtualEsclServer::start_with(DocumentMode::BlankDuplexBack, CAPABILITIES, 2);
    let endpoint = EsclEndpoint::parse(&server.url()).expect("endpoint");
    let scans = scan_job(
        &endpoint,
        &settings(BitDepth::Bit16, MediaSource::AdfDuplex, 300.0),
        Duration::from_secs(30),
        &CancelToken::default(),
    )
    .expect("scan");
    assert_eq!(scans.len(), 2);
    assert!(scans[0].actual().effective_bit_depth_verified);
    assert_eq!(
        scans[1].inspection().depth_verdict(),
        DepthVerdict::Indeterminate
    );
    assert!(!scans[1].actual().effective_bit_depth_verified);
    let root = sandbox("acquire-escl-blank-duplex-back");
    init(&root).expect("init");
    let report =
        platenpus_acquire::acquire_and_archive(&root, scans, archive_intent("batch_blank"))
            .expect("archive");
    let captures = report
        .receipts
        .iter()
        .map(|receipt| {
            serde_json::from_str::<platenpus_contracts::CaptureRecord>(receipt.record_raw().get())
                .expect("capture")
        })
        .collect::<Vec<_>>();
    assert_eq!(captures[0].physical_side, PhysicalSide::DuplexFront);
    assert_eq!(captures[1].physical_side, PhysicalSide::DuplexBack);
    let actual = captures[1].actual_settings.as_ref().expect("actual");
    assert_eq!(actual.bit_depth_per_channel, BitDepth::Bit16);
    assert!(!actual.effective_bit_depth_verified);
    assert!(platenpus_core::verify(&root, None).expect("verify").ok);
}

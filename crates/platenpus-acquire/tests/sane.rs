use platenpus_acquire::{
    AcquireError, ArchiveIntent, CancelToken, DepthVerdict, SaneAdapter, ScannerBackend,
    acquire_and_archive,
};
use platenpus_contracts::{
    BatchId, BitDepth, MediaSource, PhysicalSide, PositiveFinite, ProducerVersion,
    RequestedSettings, Transport,
};
use platenpus_core::{LedgerRecord, entries, init, status, verify};
use platenpus_fixtures::{built_binary, sandbox};
use std::process::Command;
use std::time::{Duration, Instant};

fn settings(bit_depth: BitDepth) -> RequestedSettings {
    RequestedSettings {
        dpi: PositiveFinite::new(300.0).expect("dpi"),
        bit_depth_per_channel: bit_depth,
        media_source: MediaSource::Platen,
        request_ir: false,
        exposure_ev: None,
    }
}

fn build_adapter() -> SaneAdapter {
    SaneAdapter::new(built_binary("virtual-sane")).with_timeout(Duration::from_secs(30))
}

fn find_device(adapter: &SaneAdapter, id: &str) -> platenpus_acquire::SaneDevice {
    adapter
        .list_devices()
        .expect("devices")
        .into_iter()
        .find(|device| device.id.as_str() == id)
        .expect("virtual device")
}

#[test]
fn virtual_sane_lists_devices_and_scans_true_sixteen_bit() {
    let adapter = build_adapter().with_timeout(Duration::from_secs(u64::MAX));
    let devices = adapter.list_devices().expect("devices");
    assert_eq!(
        devices
            .iter()
            .map(|device| device.id.as_str())
            .collect::<Vec<_>>(),
        ["padded", "virtual"]
    );
    let device = find_device(&adapter, "virtual");
    assert_eq!(device.model.as_str(), "Virtual Flatbed");
    let scans = adapter
        .scan(&device, &settings(BitDepth::Bit16), &CancelToken::default())
        .expect("scan");
    assert_eq!(scans.len(), 1);
    let scan = &scans[0];
    assert_eq!(scan.device().transport, Transport::Sane);
    assert_eq!(
        scan.inspection().depth_verdict(),
        DepthVerdict::Native {
            bits: BitDepth::Bit16
        }
    );
    assert_eq!(scan.actual().dpi_x.get(), 300.0);
    assert!(scan.actual().effective_bit_depth_verified);
    assert!(!scan.bytes().is_empty());
}

#[test]
fn virtual_sane_rejects_padded_sixteen_bit_samples() {
    let adapter = build_adapter();
    let device = find_device(&adapter, "padded");
    assert!(matches!(
        adapter.scan(&device, &settings(BitDepth::Bit16), &CancelToken::default()),
        Err(AcquireError::PaddedBitDepth { .. })
    ));
}

#[test]
fn virtual_sane_scan_archives_once_and_verifies() {
    let root = sandbox("acquire-sane");
    init(&root).expect("init");
    let adapter = build_adapter();
    let device = find_device(&adapter, "virtual");
    let backend = ScannerBackend::Sane { adapter, device };
    let scans = backend
        .scan(
            &settings(BitDepth::Bit16),
            Duration::from_secs(30),
            &CancelToken::default(),
        )
        .expect("scan");
    let report = acquire_and_archive(
        &root,
        scans,
        ArchiveIntent {
            batch_id: BatchId::new("batch_sane").expect("batch"),
            side: PhysicalSide::Front,
            producer_version: ProducerVersion::new("test/1").expect("producer"),
        },
    )
    .expect("archive");
    let summary = status(&root).expect("status");
    assert_eq!(summary.capture_count, 1);
    assert!(verify(&root, None).expect("verify").ok);

    let rescan_adapter = build_adapter();
    let rescan_device = find_device(&rescan_adapter, "virtual");
    let scans = ScannerBackend::Sane {
        adapter: rescan_adapter,
        device: rescan_device,
    }
    .scan(
        &settings(BitDepth::Bit16),
        Duration::from_secs(30),
        &CancelToken::default(),
    )
    .expect("rescan");
    let replay = acquire_and_archive(
        &root,
        scans,
        ArchiveIntent {
            batch_id: BatchId::new("batch_sane").expect("batch"),
            side: PhysicalSide::Front,
            producer_version: ProducerVersion::new("test/1").expect("producer"),
        },
    )
    .expect("replay");
    assert_eq!(replay.receipts[0].sequence, report.receipts[0].sequence);
    assert_eq!(status(&root).expect("status").capture_count, 1);
}

#[test]
fn infrared_capture_is_refused_before_the_helper_runs() {
    let adapter = build_adapter();
    let device = find_device(&adapter, "virtual");
    let mut request = settings(BitDepth::Bit8);
    request.request_ir = true;
    assert!(matches!(
        adapter.scan(&device, &request, &CancelToken::default()),
        Err(AcquireError::UnsupportedIr)
    ));
}

#[test]
fn missing_scanner_helper_reports_the_backend_as_unavailable() {
    let adapter = SaneAdapter::new("/nonexistent/scanimage");
    assert!(matches!(
        adapter.list_devices(),
        Err(AcquireError::BackendUnavailable { .. })
    ));
}

#[test]
fn a_stalled_helper_times_out_and_stops_beating() {
    let heartbeat = sandbox("acquire-stalled-heartbeat").join("beats");
    let adapter = SaneAdapter::new(built_binary("stalled-helper"))
        .with_timeout(Duration::from_secs(2))
        .with_arguments([format!("--heartbeat={}", heartbeat.display())]);
    assert!(matches!(
        adapter.list_devices(),
        Err(AcquireError::Timeout { .. })
    ));
    let stopped = std::fs::metadata(&heartbeat).expect("heartbeat").len();
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(
        std::fs::metadata(&heartbeat).expect("heartbeat").len(),
        stopped
    );
}

#[test]
fn the_virtual_scanner_rejects_unknown_arguments() {
    let output = Command::new(built_binary("virtual-sane"))
        .arg("--device-name=virtual")
        .arg("--surprise=1")
        .output()
        .expect("run virtual-sane");
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("unknown argument --surprise"));
}

#[test]
fn virtual_sane_adf_duplex_archives_both_sides_in_order() {
    let root = sandbox("acquire-sane-duplex");
    init(&root).expect("init");
    let adapter = build_adapter();
    let device = find_device(&adapter, "virtual");
    let backend = ScannerBackend::Sane { adapter, device };
    let mut request = settings(BitDepth::Bit16);
    request.media_source = MediaSource::AdfSimplex;
    let simplex = backend
        .scan(&request, Duration::from_secs(30), &CancelToken::default())
        .expect("simplex scan");
    assert_eq!(simplex.len(), 2);
    assert_ne!(simplex[0].bytes(), simplex[1].bytes());
    request.media_source = MediaSource::AdfDuplex;
    let scans = backend
        .scan(&request, Duration::from_secs(30), &CancelToken::default())
        .expect("duplex scan");
    assert_eq!(scans.len(), 2);
    assert_ne!(scans[0].bytes(), scans[1].bytes());
    let report = acquire_and_archive(
        &root,
        scans,
        ArchiveIntent {
            batch_id: BatchId::new("batch_sane_duplex").expect("batch"),
            side: PhysicalSide::Front,
            producer_version: ProducerVersion::new("test/1").expect("producer"),
        },
    )
    .expect("archive");
    assert_eq!(report.receipts.len(), 2);
    let sides = entries(&root)
        .expect("entries")
        .into_iter()
        .filter_map(|entry| {
            match LedgerRecord::from_json(entry.record_raw().get()).expect("record") {
                LedgerRecord::Capture(capture) => Some(capture.physical_side),
                _ => None,
            }
        })
        .collect::<Vec<_>>();
    assert_eq!(sides, [PhysicalSide::DuplexFront, PhysicalSide::DuplexBack]);
    assert!(verify(&root, None).expect("verify").ok);
}

#[test]
fn cancelling_a_stalled_helper_reaps_it_and_the_next_scan_succeeds() {
    let heartbeat = sandbox("acquire-cancel-heartbeat").join("beats");
    let adapter = build_adapter().with_arguments([format!("--stall-once={}", heartbeat.display())]);
    let device = find_device(&adapter, "virtual");
    let token = CancelToken::default();
    let scan_adapter = adapter.clone();
    let scan_device = device.clone();
    let scan_token = token.clone();
    let scan = std::thread::spawn(move || {
        scan_adapter.scan(&scan_device, &settings(BitDepth::Bit16), &scan_token)
    });
    let started = Instant::now();
    while !std::fs::metadata(&heartbeat).is_ok_and(|meta| meta.len() > 0) {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "helper did not start"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let cancelled = Instant::now();
    token.cancel();
    assert!(matches!(
        scan.join().expect("scan thread"),
        Err(AcquireError::Cancelled)
    ));
    assert!(cancelled.elapsed() < Duration::from_secs(3));
    let stopped = std::fs::metadata(&heartbeat).expect("heartbeat").len();
    let scans = adapter
        .scan(&device, &settings(BitDepth::Bit16), &CancelToken::default())
        .expect("recovery scan");
    assert_eq!(scans.len(), 1);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(
        std::fs::metadata(&heartbeat).expect("heartbeat").len(),
        stopped
    );
}

#[test]
fn unsupported_source_and_mode_tokens_propagate_helper_failure() {
    let adapter = build_adapter();
    let device = find_device(&adapter, "virtual");
    for (argument, detail) in [
        ("--source=flatbed", "unsupported --source value flatbed"),
        ("--mode=color", "unsupported --mode value color"),
    ] {
        let adapter = adapter.clone().with_arguments([argument.to_owned()]);
        assert!(matches!(
            adapter.scan(&device, &settings(BitDepth::Bit16), &CancelToken::default()),
            Err(AcquireError::HelperFailed { detail: message }) if message.contains(detail)
        ));
    }
}

#[test]
fn infrared_discovery_is_refused_even_when_the_helper_does_not_exist() {
    let adapter = SaneAdapter::new("/nonexistent/scanimage");
    let mut request = settings(BitDepth::Bit16);
    request.request_ir = true;
    assert!(matches!(
        adapter.find_device("virtual", &request),
        Err(AcquireError::UnsupportedIr)
    ));
}

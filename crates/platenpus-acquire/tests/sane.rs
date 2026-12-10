use platenpus_acquire::{
    AcquireError, ArchiveIntent, BitDepthRequirement, SaneAdapter, ScannerBackend,
    acquire_and_archive,
};
use platenpus_contracts::{
    BatchId, BitDepth, MediaSource, PhysicalSide, PositiveFinite, ProducerVersion,
    RequestedSettings, Transport,
};
use platenpus_core::{init, status, verify};
use platenpus_fixtures::{built_binary, sandbox};
use std::process::Command;
use std::time::Duration;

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
        .find(|device| device.id == id)
        .expect("virtual device")
}

#[test]
fn virtual_sane_lists_devices_and_scans_true_sixteen_bit() {
    let adapter = build_adapter();
    let devices = adapter.list_devices().expect("devices");
    assert_eq!(
        devices
            .iter()
            .map(|device| device.id.as_str())
            .collect::<Vec<_>>(),
        ["padded", "virtual"]
    );
    let device = find_device(&adapter, "virtual");
    assert_eq!(device.model, "Virtual Flatbed");
    let scan = adapter
        .scan(
            &device,
            &settings(BitDepth::Bit16),
            BitDepthRequirement::True16Bit,
        )
        .expect("scan");
    assert_eq!(scan.device.transport, Transport::Sane);
    assert_eq!(scan.inspection.effective_bit_depth, BitDepth::Bit16);
    assert!(!scan.inspection.padded_bit_depth);
    assert!(scan.actual.effective_bit_depth_verified);
    assert!(!scan.bytes.is_empty());
}

#[test]
fn virtual_sane_rejects_padded_sixteen_bit_samples() {
    let adapter = build_adapter();
    let device = find_device(&adapter, "padded");
    assert!(matches!(
        adapter.scan(
            &device,
            &settings(BitDepth::Bit16),
            BitDepthRequirement::True16Bit,
        ),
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
    let scan = backend
        .scan(&settings(BitDepth::Bit16), BitDepthRequirement::True16Bit)
        .expect("scan");
    let receipt = acquire_and_archive(
        &root,
        scan,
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
    let scan = ScannerBackend::Sane {
        adapter: rescan_adapter,
        device: rescan_device,
    }
    .scan(&settings(BitDepth::Bit16), BitDepthRequirement::True16Bit)
    .expect("rescan");
    let replay = acquire_and_archive(
        &root,
        scan,
        ArchiveIntent {
            batch_id: BatchId::new("batch_sane").expect("batch"),
            side: PhysicalSide::Front,
            producer_version: ProducerVersion::new("test/1").expect("producer"),
        },
    )
    .expect("replay");
    assert_eq!(replay.sequence, receipt.sequence);
    assert_eq!(status(&root).expect("status").capture_count, 1);
}

#[test]
fn infrared_capture_is_refused_before_the_helper_runs() {
    let adapter = build_adapter();
    let device = find_device(&adapter, "virtual");
    let mut request = settings(BitDepth::Bit8);
    request.request_ir = true;
    assert!(matches!(
        adapter.scan(&device, &request, BitDepthRequirement::Any),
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
    let heartbeat = std::env::temp_dir().join("platenpus-stalled-helper.beats");
    let _ = std::fs::remove_file(&heartbeat);
    let adapter =
        SaneAdapter::new(built_binary("stalled-helper")).with_timeout(Duration::from_secs(2));
    assert!(matches!(
        adapter.list_devices(),
        Err(AcquireError::Timeout { .. })
    ));
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !heartbeat.exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "stalled helper never started"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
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

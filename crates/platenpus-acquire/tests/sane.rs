use platenpus_acquire::{ArchiveIntent, SaneAdapter, ScannerBackend, acquire_and_archive};
use platenpus_contracts::{
    BatchId, BitDepth, MediaSource, PhysicalSide, PositiveFinite, ProducerVersion,
    RequestedSettings, Transport,
};
use platenpus_core::{init, status, verify};
use platenpus_fixtures::sandbox;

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
    SaneAdapter::new(env!("CARGO_BIN_EXE_virtual-sane"))
        .with_timeout(std::time::Duration::from_secs(30))
}

#[test]
fn virtual_sane_lists_devices_and_scans_true_sixteen_bit() {
    let adapter = build_adapter();
    let devices = adapter.list_devices().expect("devices");
    assert_eq!(devices.len(), 1);
    let device = devices.into_iter().next().expect("device");
    assert_eq!(device.id, "virtual");
    assert_eq!(device.model, "Virtual Flatbed");
    let scan = adapter
        .scan(&device, &settings(BitDepth::Bit16), true)
        .expect("scan");
    assert_eq!(scan.transport, Transport::Sane);
    assert_eq!(scan.inspection.effective_bit_depth, BitDepth::Bit16);
    assert!(!scan.inspection.padded_bit_depth);
    assert!(!scan.bytes.is_empty());
}

#[test]
fn virtual_sane_scan_archives_once_and_verifies() {
    let root = sandbox("acquire-sane");
    init(&root).expect("init");
    let adapter = build_adapter();
    let device = adapter.list_devices().expect("devices").remove(0);
    let backend = ScannerBackend::Sane { adapter, device };
    let scan = backend
        .scan(&settings(BitDepth::Bit16), true)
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
    let device = rescan_adapter.list_devices().expect("devices").remove(0);
    let scan = ScannerBackend::Sane {
        adapter: rescan_adapter,
        device,
    }
    .scan(&settings(BitDepth::Bit16), true)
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
fn missing_scanner_helper_reports_the_backend_as_unavailable() {
    let adapter = SaneAdapter::new("/nonexistent/scanimage");
    assert!(matches!(
        adapter.list_devices(),
        Err(platenpus_acquire::AcquireError::BackendUnavailable { .. })
    ));
}

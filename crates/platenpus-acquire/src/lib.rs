#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

pub mod bitdepth;
pub mod error;
pub mod escl;
pub mod os_bridge;
pub mod pair;
mod process;
pub mod sane;
pub mod split;
pub mod watch;

pub use bitdepth::{
    ImageInspection, inspect_bytes, inspect_bytes_with, inspect_file, inspect_file_with,
};
pub use error::AcquireError;
pub use escl::{
    EsclColorMode, EsclEndpoint, ScannerCapabilities, parse_capabilities, probe_capabilities,
};
pub use os_bridge::{OsBridgeAdapter, OsTarget};
pub use pair::{PairAssignment, PairOptions, PairReport, pair_captures};
pub use sane::{SaneAdapter, SaneDevice};
pub use split::{
    RegionCandidate, SplitOptions, SplitReport, SplitStatus, detect_regions, split_capture,
};
pub use watch::{FolderIngestReport, FolderIngestRequest, FolderReject, ingest_folder};

use platenpus_contracts::{
    ActualSettings, Backend, BatchId, Device, NonBlankText, PhysicalSide, ProducerVersion,
    RecordId, RequestedSettings, Sha256Digest, TransferFunction, Transport,
};
use platenpus_core::{HardwareIngestRequest, SealedReceipt, ingest_hardware_capture};
use sha2::{Digest, Sha256};
use std::path::Path;

#[derive(Debug, Clone, PartialEq)]
pub struct HardwareScan {
    pub transport: Transport,
    pub device: Device,
    pub backend: Backend,
    pub requested: RequestedSettings,
    pub actual: ActualSettings,
    pub transfer_function: TransferFunction,
    pub inspection: ImageInspection,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScannerBackend {
    Escl(EsclEndpoint),
    Sane {
        adapter: SaneAdapter,
        device: SaneDevice,
    },
    OperatingSystem {
        adapter: OsBridgeAdapter,
        target: OsTarget,
    },
}

impl ScannerBackend {
    pub fn scan(
        &self,
        settings: &RequestedSettings,
        require_true_16bit: bool,
    ) -> Result<HardwareScan, AcquireError> {
        match self {
            Self::Escl(endpoint) => escl::scan_job(endpoint, settings, require_true_16bit),
            Self::Sane { adapter, device } => adapter.scan(device, settings, require_true_16bit),
            Self::OperatingSystem { adapter, target } => {
                adapter.acquire(target, settings, require_true_16bit)
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveIntent {
    pub batch_id: BatchId,
    pub side: PhysicalSide,
    pub producer_version: ProducerVersion,
}

pub fn acquire_and_archive(
    root: &Path,
    scan: HardwareScan,
    intent: ArchiveIntent,
) -> Result<SealedReceipt, AcquireError> {
    let digest = Sha256Digest::from_bytes(Sha256::digest(&scan.bytes).into());
    let capture_id = RecordId::new(format!("cap_{}", digest.hex()))?;
    let request = HardwareIngestRequest {
        bytes: scan.bytes,
        original_filename: NonBlankText::new(format!("{}.tif", digest.hex()))?,
        capture_id,
        batch_id: intent.batch_id,
        side: intent.side,
        producer_version: intent.producer_version,
        device: scan.device,
        backend: scan.backend,
        requested_settings: scan.requested,
        actual_settings: scan.actual,
        dimensions_px: scan.inspection.dimensions,
        effective_bit_depth: scan.inspection.effective_bit_depth,
        container_bit_depth: scan.inspection.container_bit_depth,
        transfer_function: scan.transfer_function,
    };
    Ok(ingest_hardware_capture(root, request)?)
}

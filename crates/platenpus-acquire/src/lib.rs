#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

pub mod bitdepth;
pub mod error;
pub mod escl;
pub mod pair;
mod process;
pub mod sane;
pub mod split;
pub mod watch;

pub use bitdepth::{
    BitDepthRequirement, ImageInspection, inspect_bytes, inspect_bytes_with, inspect_file,
    inspect_file_with,
};
pub use error::{AcquireError, EndpointFault, ProtocolFault};
pub use escl::{
    EsclColorMode, EsclEndpoint, ScannerCapabilities, parse_capabilities, probe_capabilities,
};
pub use pair::{PairAssignment, PairOptions, PairReport, pair_captures};
pub use sane::{SaneAdapter, SaneDevice};
pub use split::{
    RegionCandidate, SplitOptions, SplitReport, SplitStatus, detect_regions, split_capture,
};
pub use watch::{FolderIngestReport, FolderIngestRequest, FolderReject, ingest_folder};

use platenpus_contracts::{
    ActualSettings, Backend, BatchId, Device, NonBlankText, PhysicalSide, ProducerVersion,
    RecordId, RequestedSettings, Sha256Digest, TransferFunction,
};
use platenpus_core::{HardwareIngestRequest, SealedReceipt, ingest_hardware_capture};
use sha2::{Digest, Sha256};
use std::path::Path;

#[derive(Debug, Clone, PartialEq)]
pub struct HardwareScan {
    pub device: Device,
    pub backend: Backend,
    pub requested: RequestedSettings,
    pub actual: ActualSettings,
    pub transfer_function: TransferFunction,
    pub inspection: ImageInspection,
    pub bytes: Vec<u8>,
}

impl HardwareScan {
    pub fn measured(
        device: Device,
        backend: Backend,
        requested: &RequestedSettings,
        transfer_function: TransferFunction,
        inspection: ImageInspection,
        bytes: Vec<u8>,
    ) -> Self {
        let actual = ActualSettings {
            dpi_x: requested.dpi,
            dpi_y: requested.dpi,
            bit_depth_per_channel: inspection.effective_bit_depth,
            effective_bit_depth_verified: !inspection.padded_bit_depth,
            ir_verified_non_synthetic: false,
        };
        Self {
            device,
            backend,
            requested: requested.clone(),
            actual,
            transfer_function,
            inspection,
            bytes,
        }
    }
}

pub(crate) fn backend(name: &str) -> Result<Backend, AcquireError> {
    Ok(Backend {
        name: NonBlankText::new(name)?,
        version: NonBlankText::new(env!("CARGO_PKG_VERSION"))?,
    })
}

pub(crate) fn requested_dpi(settings: &RequestedSettings) -> Result<u32, AcquireError> {
    let requested = settings.dpi.get();
    let rounded = requested.round();
    if !(1.0..=100_000.0).contains(&rounded) {
        return Err(AcquireError::ResolutionOutOfRange { dpi: requested });
    }
    Ok(rounded as u32)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScannerBackend {
    Escl(EsclEndpoint),
    Sane {
        adapter: SaneAdapter,
        device: SaneDevice,
    },
}

impl ScannerBackend {
    pub fn scan(
        &self,
        settings: &RequestedSettings,
        requirement: BitDepthRequirement,
    ) -> Result<HardwareScan, AcquireError> {
        match self {
            Self::Escl(endpoint) => escl::scan_job(endpoint, settings, requirement),
            Self::Sane { adapter, device } => adapter.scan(device, settings, requirement),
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
        channel_order: scan.inspection.channel_order,
    };
    Ok(ingest_hardware_capture(root, request)?)
}

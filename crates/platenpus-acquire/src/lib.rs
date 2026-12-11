#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

pub mod bitdepth;
pub mod error;
pub mod escl;
pub mod pair;
mod process;
pub mod sane;
pub mod split;
pub mod watch;

pub use bitdepth::{ImageInspection, MeasuredDpi, inspect_bytes, inspect_file};
pub use error::{AcquireError, AcquireErrorKind, EndpointFault, ProtocolFault};
pub use escl::{
    EsclColorMode, EsclEndpoint, ScannerCapabilities, SourceCapabilities, parse_capabilities,
    probe_capabilities,
};
pub use pair::{PairAssignment, PairOptions, PairReport, pair_captures};
pub use sane::{SaneAdapter, SaneDevice};
pub use split::{
    AmbiguityReason, RegionCandidate, SplitOptions, SplitReport, SplitStatus, detect_regions,
    split_capture,
};
pub use watch::{
    FolderIngestReport, FolderIngestRequest, FolderReject, WatchOptions, ingest_folder,
};

use platenpus_contracts::{
    ActualSettings, Backend, BatchId, BitDepth, Device, MediaSource, NonBlankText, PhysicalSide,
    ProducerVersion, RecordId, RequestedSettings, Sha256Digest, TransferFunction,
};
use platenpus_core::{HardwareIngestRequest, SealedReceipt, ingest_hardware_capture};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::Path;

#[derive(Debug, Clone, PartialEq)]
pub struct HardwareScan {
    device: Device,
    backend: Backend,
    requested: RequestedSettings,
    actual: ActualSettings,
    transfer_function: TransferFunction,
    inspection: ImageInspection,
    bytes: Vec<u8>,
}

impl HardwareScan {
    pub fn measured(
        device: Device,
        backend: Backend,
        requested: &RequestedSettings,
        transfer_function: TransferFunction,
        inspection: ImageInspection,
        bytes: Vec<u8>,
    ) -> Result<Self, AcquireError> {
        if inspection.padded_bit_depth() {
            return Err(AcquireError::PaddedBitDepth {
                container: inspection.container_bit_depth(),
                effective: inspection.effective_bit_depth(),
            });
        }
        let requested_depth = requested.bit_depth_per_channel;
        if requested_depth == BitDepth::Bit16 && inspection.is_ambiguous_right_aligned() {
            return Err(AcquireError::AmbiguousBitDepth);
        }
        if inspection.effective_bit_depth() < requested_depth {
            return Err(AcquireError::InsufficientBitDepth {
                requested: requested_depth,
                effective: inspection.effective_bit_depth(),
            });
        }
        let dpi = inspection.dpi().ok_or(AcquireError::MissingMeasuredDpi)?;
        let actual = ActualSettings {
            dpi_x: dpi.x,
            dpi_y: dpi.y,
            bit_depth_per_channel: inspection.effective_bit_depth(),
            effective_bit_depth_verified: !inspection.is_ambiguous_right_aligned(),
            ir_verified_non_synthetic: false,
        };
        Ok(Self {
            device,
            backend,
            requested: requested.clone(),
            actual,
            transfer_function,
            inspection,
            bytes,
        })
    }

    pub const fn device(&self) -> &Device {
        &self.device
    }

    pub const fn backend(&self) -> &Backend {
        &self.backend
    }

    pub const fn requested(&self) -> &RequestedSettings {
        &self.requested
    }

    pub const fn actual(&self) -> &ActualSettings {
        &self.actual
    }

    pub const fn transfer_function(&self) -> TransferFunction {
        self.transfer_function
    }

    pub const fn inspection(&self) -> &ImageInspection {
        &self.inspection
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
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
    pub fn scan(&self, settings: &RequestedSettings) -> Result<Vec<HardwareScan>, AcquireError> {
        match self {
            Self::Escl(endpoint) => escl::scan_job(endpoint, settings),
            Self::Sane { adapter, device } => adapter.scan(device, settings),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveIntent {
    pub batch_id: BatchId,
    pub side: PhysicalSide,
    pub producer_version: ProducerVersion,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AcquireReport {
    pub receipts: Vec<SealedReceipt>,
}

pub fn acquire_and_archive(
    root: &Path,
    scans: Vec<HardwareScan>,
    intent: ArchiveIntent,
) -> Result<AcquireReport, AcquireError> {
    let mut receipts = Vec::with_capacity(scans.len());
    for (index, scan) in scans.into_iter().enumerate() {
        let side = match scan.requested.media_source {
            MediaSource::AdfDuplex => match index % 2 {
                0 => PhysicalSide::DuplexFront,
                _ => PhysicalSide::DuplexBack,
            },
            _ => intent.side,
        };
        let digest = Sha256Digest::from_bytes(Sha256::digest(&scan.bytes).into());
        let capture_id = RecordId::new(format!("cap_{}", digest.hex()))?;
        let request = HardwareIngestRequest {
            bytes: scan.bytes,
            original_filename: NonBlankText::new(format!("{}.tif", digest.hex()))?,
            capture_id,
            batch_id: intent.batch_id.clone(),
            side,
            producer_version: intent.producer_version.clone(),
            device: scan.device,
            backend: scan.backend,
            requested_settings: scan.requested,
            actual_settings: scan.actual,
            dimensions_px: scan.inspection.dimensions(),
            effective_bit_depth: scan.inspection.effective_bit_depth(),
            container_bit_depth: scan.inspection.container_bit_depth(),
            transfer_function: scan.transfer_function,
            channel_order: scan.inspection.channel_order(),
        };
        receipts.push(ingest_hardware_capture(root, request)?);
    }
    Ok(AcquireReport { receipts })
}

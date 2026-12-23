#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

pub mod bitdepth;
pub mod error;
pub mod escl;
pub mod pair;
mod process;
pub mod sane;
pub mod split;
pub mod watch;

pub use bitdepth::{DepthVerdict, ImageInspection, MeasuredDpi, inspect_bytes, inspect_file};
pub use error::{
    AcquireError, AcquireErrorKind, EndpointFault, ErrorKind, PairAssociationFault,
    PairConfirmationFault, PairSideRole, ProtocolFault, SplitConflictFault, SplitCutFault,
};
pub use escl::{
    EsclColorMode, EsclDocumentFormat, EsclEndpoint, ScannerCapabilities, SourceCapabilities,
    parse_capabilities, probe_capabilities,
};
pub use pair::{
    ConfirmPairReport, ConfirmPairRequest, PairAssignment, PairOptions, PairReport, confirm_pair,
    pair_captures,
};
pub use sane::{SaneAdapter, SaneDevice};
pub use split::{
    AmbiguityReason, RegionCandidate, SplitCut, SplitOptions, SplitReport, SplitStatus,
    detect_regions, preview_split_capture, split_capture,
};
pub use watch::{
    FolderIngestReport, FolderIngestRequest, FolderReject, WatchOptions, ingest_folder,
    watch_folder,
};

use platenpus_contracts::{
    ActualSettings, Backend, BatchId, BitDepth, ContainerBitDepth, Device, LogicalItemId,
    MediaSource, NonBlankText, PhysicalSide, ProducerVersion, RecordId, RequestedSettings,
    Sha256Digest, TransferFunction,
};
use platenpus_core::{HardwareIngestRequest, SealedReceipt, ingest_hardware_capture};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    pub(crate) fn check(&self) -> Result<(), AcquireError> {
        if self.is_cancelled() {
            Err(AcquireError::Cancelled)
        } else {
            Ok(())
        }
    }
}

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
        let requested_depth = requested.bit_depth_per_channel;
        let (effective, verified) = match inspection.depth_verdict() {
            DepthVerdict::Native { bits } => (bits, true),
            DepthVerdict::Indeterminate => {
                let capacity = match inspection.container_bit_depth() {
                    ContainerBitDepth::Bit1 => BitDepth::Bit1,
                    ContainerBitDepth::Bit8 => BitDepth::Bit8,
                    ContainerBitDepth::Bit16 | ContainerBitDepth::Bit32 => BitDepth::Bit16,
                };
                (requested_depth.min(capacity), false)
            }
            DepthVerdict::Padded { bits } => {
                return Err(AcquireError::PaddedBitDepth {
                    container: inspection.container_bit_depth(),
                    effective: bits,
                });
            }
            DepthVerdict::RightAligned { .. } => return Err(AcquireError::AmbiguousBitDepth),
        };
        if verified && effective < requested_depth {
            return Err(AcquireError::InsufficientBitDepth {
                requested: requested_depth,
                effective,
            });
        }
        let dpi = inspection.dpi().ok_or(AcquireError::MissingMeasuredDpi)?;
        let actual = ActualSettings {
            dpi_x: dpi.x,
            dpi_y: dpi.y,
            bit_depth_per_channel: effective,
            effective_bit_depth_verified: verified,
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
    pub fn scan(
        &self,
        settings: &RequestedSettings,
        timeout: Duration,
        cancel: &CancelToken,
    ) -> Result<Vec<HardwareScan>, AcquireError> {
        match self {
            Self::Escl(endpoint) => escl::scan_job(endpoint, settings, timeout, cancel),
            Self::Sane { adapter, device } => adapter
                .clone()
                .with_timeout(timeout)
                .scan(device, settings, cancel),
        }
    }
}

pub(crate) fn supersede_geometry(
    mut record: platenpus_contracts::ItemGeometryRecord,
    previous: &platenpus_contracts::ItemGeometryRecord,
) -> Result<platenpus_contracts::ItemGeometryRecord, AcquireError> {
    let revision = previous
        .revision
        .get()
        .checked_add(1)
        .ok_or(platenpus_contracts::ContractError::InvalidRevision)?;
    record.logical_item_id = previous.logical_item_id.clone();
    record.revision = platenpus_contracts::Revision::new(revision)?;
    record.id = RecordId::new(format!("{}-r{revision}", previous.logical_item_id))?;
    record.supersedes = Some(previous.id.clone());
    record.validate()?;
    Ok(record)
}

pub(crate) fn fresh_item_id(
    prefix: &str,
    taken: &mut BTreeSet<LogicalItemId>,
) -> Result<LogicalItemId, AcquireError> {
    for index in 1..=usize::MAX {
        let id = LogicalItemId::new(format!("{prefix}-{index}"))?;
        if taken.insert(id.clone()) {
            return Ok(id);
        }
    }
    Err(platenpus_contracts::ContractError::InvalidRevision.into())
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
    if !scans.len().is_multiple_of(2)
        && scans
            .iter()
            .any(|scan| scan.requested.media_source == MediaSource::AdfDuplex)
    {
        return Err(AcquireError::OddDuplexPageCount { pages: scans.len() });
    }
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
        let mut hasher = Sha256::new();
        hasher.update(format!("{}\0{}\0{index}\0", intent.batch_id, side.as_str()));
        hasher.update(&scan.bytes);
        let capture_digest = Sha256Digest::from_bytes(hasher.finalize().into());
        let capture_id = RecordId::new(format!("cap_{}", capture_digest.hex()))?;
        let extension = match scan.inspection.format() {
            image::ImageFormat::Tiff => "tif",
            image::ImageFormat::Png => "png",
            image::ImageFormat::Jpeg => "jpg",
            _ => return Err(AcquireError::UnsupportedDocumentFormat),
        };
        let request = HardwareIngestRequest {
            bytes: scan.bytes,
            ir_plane: None,
            original_filename: NonBlankText::new(format!("{}.{extension}", digest.hex()))?,
            capture_id,
            batch_id: intent.batch_id.clone(),
            side,
            producer_version: intent.producer_version.clone(),
            device: scan.device,
            backend: scan.backend,
            requested_settings: scan.requested,
            effective_bit_depth: scan.actual.bit_depth_per_channel,
            actual_settings: scan.actual,
            dimensions_px: scan.inspection.dimensions(),
            container_bit_depth: scan.inspection.container_bit_depth(),
            transfer_function: scan.transfer_function,
            channel_order: scan.inspection.channel_order(),
        };
        receipts.push(ingest_hardware_capture(root, request)?);
    }
    Ok(AcquireReport { receipts })
}

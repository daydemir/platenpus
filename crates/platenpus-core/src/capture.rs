use platenpus_contracts::{
    AcquisitionKind, ActualSettings, Backend, BitDepth, CaptureRecord, ChannelPlane,
    CompletionState, ContainerBitDepth, Device, DimensionsPx, ExifOrientation, MediaSource,
    PhysicalSide, PlaneRole, RequestedSettings, SchemaVersion, Sha256Digest, TransferFunction,
    Transport,
};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::{CoreError, IngestRequest};

pub struct CaptureParts<'a> {
    pub capture_id: &'a str,
    pub batch_id: &'a str,
    pub producer_version: &'a str,
    pub captured_at_utc: &'a str,
    pub physical_side: PhysicalSide,
    pub pass_index: u32,
    pub acquisition_kind: AcquisitionKind,
    pub device: Device,
    pub backend: Backend,
    pub requested: RequestedSettings,
    pub actual: ActualSettings,
    pub dimensions: DimensionsPx,
    pub effective_bit_depth: BitDepth,
    pub container_bit_depth: ContainerBitDepth,
    pub transfer_function: TransferFunction,
    pub plane_role: PlaneRole,
    pub channel_order: &'a str,
    pub path: &'a str,
    pub sha256: Sha256Digest,
}

fn timestamp(text: &str) -> Result<OffsetDateTime, CoreError> {
    OffsetDateTime::parse(text, &Rfc3339).map_err(|error| {
        CoreError::Contract(platenpus_contracts::ContractError::InvalidEdtf(
            error.to_string(),
        ))
    })
}

pub fn build(parts: CaptureParts<'_>) -> Result<CaptureRecord, CoreError> {
    let record = CaptureRecord {
        schema_version: SchemaVersion::of(CaptureRecord::SCHEMA),
        id: platenpus_contracts::RecordId::new(parts.capture_id).map_err(CoreError::Contract)?,
        revision: platenpus_contracts::Revision::new(1).map_err(CoreError::Contract)?,
        producer_version: platenpus_contracts::ProducerVersion::new(parts.producer_version)
            .map_err(CoreError::Contract)?,
        batch_id: platenpus_contracts::BatchId::new(parts.batch_id).map_err(CoreError::Contract)?,
        physical_side: parts.physical_side,
        pass_index: parts.pass_index,
        acquisition_kind: parts.acquisition_kind,
        device: parts.device,
        backend: parts.backend,
        requested_settings: parts.requested,
        actual_settings: parts.actual,
        dimensions_px: parts.dimensions,
        effective_bit_depth: parts.effective_bit_depth,
        container_bit_depth: parts.container_bit_depth,
        transfer_function: parts.transfer_function,
        icc_profile_ref: None,
        black_level_ref: None,
        white_level_ref: None,
        channel_planes: vec![ChannelPlane {
            role: parts.plane_role,
            channel_order: parts.channel_order.to_owned(),
            path: parts.path.to_owned(),
            sha256: parts.sha256.clone(),
            original_raw_sha256: parts.sha256,
        }],
        completion_state: CompletionState::Completed,
        captured_at_utc: timestamp(parts.captured_at_utc)?,
    };
    record.validate().map_err(CoreError::Contract)?;
    Ok(record)
}

pub fn file_ingest(
    request: &IngestRequest,
    digest: &Sha256Digest,
) -> Result<CaptureRecord, CoreError> {
    let file_name = std::path::Path::new(&request.source_path)
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| {
            CoreError::NotInitialized(std::path::Path::new(&request.source_path).to_path_buf())
        })?;
    build(CaptureParts {
        capture_id: &request.capture_id,
        batch_id: &request.batch_id,
        producer_version: &request.producer_version,
        captured_at_utc: &request.captured_at_utc,
        physical_side: PhysicalSide::Unknown,
        pass_index: 1,
        acquisition_kind: AcquisitionKind::FileIngest,
        device: Device {
            manufacturer: "File".to_owned(),
            model: "Ingest".to_owned(),
            transport: Transport::File,
            serial_hash: None,
        },
        backend: Backend {
            name: "platenpus-cli".to_owned(),
            version: "0.1.0".to_owned(),
        },
        requested: RequestedSettings {
            dpi: 0.0,
            bit_depth_per_channel: BitDepth::Bit8,
            media_source: MediaSource::File,
            request_ir: false,
            exposure_ev: None,
        },
        actual: ActualSettings {
            dpi_x: 0.0,
            dpi_y: 0.0,
            bit_depth_per_channel: BitDepth::Bit8,
            effective_bit_depth_verified: true,
            has_ir_plane: false,
            ir_verified_non_synthetic: false,
        },
        dimensions: DimensionsPx::new(1, 1, ExifOrientation::Normal)?,
        effective_bit_depth: BitDepth::Bit8,
        container_bit_depth: ContainerBitDepth::Bit8,
        transfer_function: TransferFunction::Unknown,
        plane_role: PlaneRole::RawOriginal,
        channel_order: "unknown",
        path: &format!("archive/raw/{file_name}"),
        sha256: digest.clone(),
    })
}

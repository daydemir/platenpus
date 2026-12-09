use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::{
    BatchId, Contract, ContractError, ProducerVersion, RecordId, Revision, SchemaVersion,
    Sha256Digest,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PhysicalSide {
    Front,
    Back,
    DuplexFront,
    DuplexBack,
    FilmStrip,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AcquisitionKind {
    DirectOs,
    VendorAssisted,
    FileIngest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Transport {
    Ica,
    Escl,
    IppUsb,
    Sane,
    Wia,
    Twain,
    File,
    CameraFile,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaSource {
    Platen,
    AdfSimplex,
    AdfDuplex,
    TpuNegative,
    TpuPositive,
    File,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "u16", into = "u16")]
pub enum BitDepth {
    Bit1,
    Bit8,
    Bit10,
    Bit12,
    Bit14,
    Bit16,
}

impl BitDepth {
    pub const fn bits(self) -> u16 {
        match self {
            Self::Bit1 => 1,
            Self::Bit8 => 8,
            Self::Bit10 => 10,
            Self::Bit12 => 12,
            Self::Bit14 => 14,
            Self::Bit16 => 16,
        }
    }
}

impl From<BitDepth> for u16 {
    fn from(value: BitDepth) -> Self {
        value.bits()
    }
}

impl TryFrom<u16> for BitDepth {
    type Error = ContractError;

    fn try_from(bits: u16) -> Result<Self, Self::Error> {
        match bits {
            1 => Ok(Self::Bit1),
            8 => Ok(Self::Bit8),
            10 => Ok(Self::Bit10),
            12 => Ok(Self::Bit12),
            14 => Ok(Self::Bit14),
            16 => Ok(Self::Bit16),
            other => Err(ContractError::InvalidBitDepth(other)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "u16", into = "u16")]
pub enum ContainerBitDepth {
    Bit1,
    Bit8,
    Bit16,
    Bit32,
}

impl ContainerBitDepth {
    pub const fn bits(self) -> u16 {
        match self {
            Self::Bit1 => 1,
            Self::Bit8 => 8,
            Self::Bit16 => 16,
            Self::Bit32 => 32,
        }
    }
}

impl From<ContainerBitDepth> for u16 {
    fn from(value: ContainerBitDepth) -> Self {
        value.bits()
    }
}

impl TryFrom<u16> for ContainerBitDepth {
    type Error = ContractError;

    fn try_from(bits: u16) -> Result<Self, Self::Error> {
        match bits {
            1 => Ok(Self::Bit1),
            8 => Ok(Self::Bit8),
            16 => Ok(Self::Bit16),
            32 => Ok(Self::Bit32),
            other => Err(ContractError::InvalidContainerBitDepth(other)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferFunction {
    Linear,
    Gamma22,
    Srgb,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompletionState {
    Completed,
    PartialAborted,
    HardwareError,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaneRole {
    Rgb,
    Gray,
    Ir,
    RawOriginal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "u8", into = "u8")]
pub enum ExifOrientation {
    Normal,
    MirrorHorizontal,
    Rotate180,
    MirrorVertical,
    MirrorHorizontalRotate270,
    Rotate90,
    MirrorHorizontalRotate90,
    Rotate270,
}

impl ExifOrientation {
    pub const fn code(self) -> u8 {
        match self {
            Self::Normal => 1,
            Self::MirrorHorizontal => 2,
            Self::Rotate180 => 3,
            Self::MirrorVertical => 4,
            Self::MirrorHorizontalRotate270 => 5,
            Self::Rotate90 => 6,
            Self::MirrorHorizontalRotate90 => 7,
            Self::Rotate270 => 8,
        }
    }
}

impl From<ExifOrientation> for u8 {
    fn from(value: ExifOrientation) -> Self {
        value.code()
    }
}

impl TryFrom<u8> for ExifOrientation {
    type Error = ContractError;

    fn try_from(code: u8) -> Result<Self, Self::Error> {
        match code {
            1 => Ok(Self::Normal),
            2 => Ok(Self::MirrorHorizontal),
            3 => Ok(Self::Rotate180),
            4 => Ok(Self::MirrorVertical),
            5 => Ok(Self::MirrorHorizontalRotate270),
            6 => Ok(Self::Rotate90),
            7 => Ok(Self::MirrorHorizontalRotate90),
            8 => Ok(Self::Rotate270),
            other => Err(ContractError::InvalidExifOrientation(other)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub manufacturer: String,
    pub model: String,
    pub transport: Transport,
    pub serial_hash: Option<Sha256Digest>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Backend {
    pub name: String,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RequestedSettings {
    pub dpi: f64,
    pub bit_depth_per_channel: BitDepth,
    pub media_source: MediaSource,
    pub request_ir: bool,
    pub exposure_ev: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActualSettings {
    pub dpi_x: f64,
    pub dpi_y: f64,
    pub bit_depth_per_channel: BitDepth,
    pub effective_bit_depth_verified: bool,
    pub has_ir_plane: bool,
    pub ir_verified_non_synthetic: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DimensionsPx {
    pub width: u32,
    pub height: u32,
    pub exif_orientation: ExifOrientation,
}

impl DimensionsPx {
    pub fn new(
        width: u32,
        height: u32,
        exif_orientation: ExifOrientation,
    ) -> Result<Self, ContractError> {
        if width == 0 || height == 0 {
            return Err(ContractError::EmptyField("dimensions_px"));
        }
        Ok(Self {
            width,
            height,
            exif_orientation,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelPlane {
    pub role: PlaneRole,
    pub channel_order: String,
    pub path: String,
    pub sha256: Sha256Digest,
    pub original_raw_sha256: Sha256Digest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CaptureRecord {
    pub schema_version: SchemaVersion,
    pub id: RecordId,
    pub revision: Revision,
    pub producer_version: ProducerVersion,
    pub batch_id: BatchId,
    pub physical_side: PhysicalSide,
    pub pass_index: u32,
    pub acquisition_kind: AcquisitionKind,
    pub device: Device,
    pub backend: Backend,
    pub requested_settings: RequestedSettings,
    pub actual_settings: ActualSettings,
    pub dimensions_px: DimensionsPx,
    pub effective_bit_depth: BitDepth,
    pub container_bit_depth: ContainerBitDepth,
    pub transfer_function: TransferFunction,
    pub icc_profile_ref: Option<String>,
    pub black_level_ref: Option<Vec<f64>>,
    pub white_level_ref: Option<Vec<f64>>,
    pub channel_planes: Vec<ChannelPlane>,
    pub completion_state: CompletionState,
    #[serde(with = "time::serde::rfc3339")]
    pub captured_at_utc: OffsetDateTime,
}

impl CaptureRecord {
    pub const SCHEMA: Contract = Contract::CaptureV1;

    pub fn validate(&self) -> Result<(), ContractError> {
        self.schema_version.ensure(Self::SCHEMA)?;
        if self.pass_index == 0 {
            return Err(ContractError::InvalidRevision);
        }
        if self.channel_planes.is_empty() {
            return Err(ContractError::EmptyField("channel_planes"));
        }
        Ok(())
    }
}

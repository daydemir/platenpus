use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;
use std::str::FromStr;

use crate::{
    BatchId, Contract, ContractError, ProducerVersion, RecordId, RelativeAssetPath, Revision,
    Sha256Digest, UtcTimestamp,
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

impl PhysicalSide {
    pub const ALL_NAMES: &'static [&'static str] = &[
        "front",
        "back",
        "duplex-front",
        "duplex-back",
        "film-strip",
        "unknown",
    ];
}

impl FromStr for PhysicalSide {
    type Err = ContractError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "front" => Ok(Self::Front),
            "back" => Ok(Self::Back),
            "duplex-front" => Ok(Self::DuplexFront),
            "duplex-back" => Ok(Self::DuplexBack),
            "film-strip" => Ok(Self::FilmStrip),
            "unknown" => Ok(Self::Unknown),
            other => Err(ContractError::InvalidPhysicalSide(other.to_owned())),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AcquisitionKind {
    DirectOs,
    VendorAssisted,
    FileIngest,
}

impl AcquisitionKind {
    pub const fn measures_hardware(self) -> bool {
        !matches!(self, Self::FileIngest)
    }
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
#[serde(rename_all = "snake_case")]
pub enum ChannelOrder {
    Rgb,
    Bgr,
    Gray,
    Ir,
    Unknown,
}

macro_rules! integer_enum {
    ($name:ident, $int:ty, $name_str:literal, $error:ident, $accessor:ident, [$($variant:ident => $value:literal),+ $(,)?]) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(try_from = $name_str, into = $name_str)]
        pub enum $name {
            $($variant),+
        }

        impl $name {
            pub const fn $accessor(self) -> $int {
                match self {
                    $(Self::$variant => $value),+
                }
            }
        }

        impl From<$name> for $int {
            fn from(value: $name) -> Self {
                value.$accessor()
            }
        }

        impl TryFrom<$int> for $name {
            type Error = ContractError;

            fn try_from(value: $int) -> Result<Self, Self::Error> {
                match value {
                    $($value => Ok(Self::$variant),)+
                    other => Err(ContractError::$error(other)),
                }
            }
        }
    };
}

integer_enum!(BitDepth, u16, "u16", InvalidBitDepth, bits, [
    Bit1 => 1,
    Bit8 => 8,
    Bit10 => 10,
    Bit12 => 12,
    Bit14 => 14,
    Bit16 => 16,
]);

integer_enum!(ContainerBitDepth, u16, "u16", InvalidContainerBitDepth, bits, [
    Bit1 => 1,
    Bit8 => 8,
    Bit16 => 16,
    Bit32 => 32,
]);

integer_enum!(ExifOrientation, u8, "u8", InvalidExifOrientation, code, [
    Normal => 1,
    MirrorHorizontal => 2,
    Rotate180 => 3,
    MirrorVertical => 4,
    MirrorHorizontalRotate270 => 5,
    Rotate90 => 6,
    MirrorHorizontalRotate90 => 7,
    Rotate270 => 8,
]);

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Device {
    pub manufacturer: String,
    pub model: String,
    pub transport: Transport,
    pub serial_hash: Option<Sha256Digest>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Backend {
    pub name: String,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequestedSettings {
    pub dpi: f64,
    pub bit_depth_per_channel: BitDepth,
    pub media_source: MediaSource,
    pub request_ir: bool,
    pub exposure_ev: Option<f64>,
}

impl RequestedSettings {
    pub fn validate(&self) -> Result<(), ContractError> {
        if !(self.dpi.is_finite() && self.dpi > 0.0) {
            return Err(ContractError::FieldValueMismatch("requested_settings.dpi"));
        }
        if self.exposure_ev.is_some_and(|value| !value.is_finite()) {
            return Err(ContractError::FieldValueMismatch(
                "requested_settings.exposure_ev",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActualSettings {
    pub dpi_x: f64,
    pub dpi_y: f64,
    pub bit_depth_per_channel: BitDepth,
    pub effective_bit_depth_verified: bool,
    pub has_ir_plane: bool,
    pub ir_verified_non_synthetic: bool,
}

impl ActualSettings {
    pub fn validate(&self) -> Result<(), ContractError> {
        let positive = |value: f64| value.is_finite() && value > 0.0;
        if !positive(self.dpi_x) || !positive(self.dpi_y) {
            return Err(ContractError::FieldValueMismatch("actual_settings.dpi"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DimensionsPx {
    pub width: NonZeroU32,
    pub height: NonZeroU32,
    pub exif_orientation: ExifOrientation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelPlane {
    pub role: PlaneRole,
    pub channel_order: ChannelOrder,
    pub path: RelativeAssetPath,
    pub original_filename: String,
    pub sha256: Sha256Digest,
    pub original_raw_sha256: Sha256Digest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaptureRecord {
    pub schema_version: Contract,
    pub id: RecordId,
    pub revision: Revision,
    pub producer_version: ProducerVersion,
    pub batch_id: BatchId,
    pub physical_side: PhysicalSide,
    pub pass_index: NonZeroU32,
    pub acquisition_kind: AcquisitionKind,
    pub device: Option<Device>,
    pub backend: Option<Backend>,
    pub requested_settings: Option<RequestedSettings>,
    pub actual_settings: Option<ActualSettings>,
    pub dimensions_px: Option<DimensionsPx>,
    pub effective_bit_depth: Option<BitDepth>,
    pub container_bit_depth: Option<ContainerBitDepth>,
    pub transfer_function: Option<TransferFunction>,
    pub icc_profile_ref: Option<RelativeAssetPath>,
    pub black_level_ref: Option<Vec<f64>>,
    pub white_level_ref: Option<Vec<f64>>,
    pub channel_planes: Vec<ChannelPlane>,
    pub completion_state: CompletionState,
    pub captured_at_utc: UtcTimestamp,
}

impl CaptureRecord {
    pub const SCHEMA: Contract = Contract::CaptureV1;

    pub fn validate(&self) -> Result<(), ContractError> {
        self.schema_version.ensure(Self::SCHEMA)?;
        if self.channel_planes.is_empty() {
            return Err(ContractError::EmptyField("channel_planes"));
        }
        if self.acquisition_kind.measures_hardware()
            && (self.device.is_none()
                || self.backend.is_none()
                || self.requested_settings.is_none()
                || self.actual_settings.is_none()
                || self.dimensions_px.is_none()
                || self.effective_bit_depth.is_none()
                || self.container_bit_depth.is_none()
                || self.transfer_function.is_none())
        {
            return Err(ContractError::FieldValueMismatch("acquisition_kind"));
        }
        if let Some(actual) = &self.actual_settings {
            actual.validate()?;
        }
        if let Some(requested) = &self.requested_settings {
            requested.validate()?;
        }
        for (field, levels) in [
            ("black_level_ref", &self.black_level_ref),
            ("white_level_ref", &self.white_level_ref),
        ] {
            if levels
                .as_ref()
                .is_some_and(|values| !values.iter().all(|value| value.is_finite()))
            {
                return Err(ContractError::FieldValueMismatch(field));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_pass_index_can_never_deserialize() {
        let text = r#"{
            "schema_version": "capture.v1",
            "id": "cap_zero",
            "revision": 1,
            "producer_version": "platenpus-cli/0.1.0",
            "batch_id": "batch_zero",
            "physical_side": "front",
            "pass_index": 0,
            "acquisition_kind": "file_ingest",
            "device": null,
            "backend": null,
            "requested_settings": null,
            "actual_settings": null,
            "dimensions_px": null,
            "effective_bit_depth": null,
            "container_bit_depth": null,
            "transfer_function": null,
            "icc_profile_ref": null,
            "black_level_ref": null,
            "white_level_ref": null,
            "channel_planes": [],
            "completion_state": "completed",
            "captured_at_utc": "2026-12-08T10:01:12Z"
        }"#;
        assert!(serde_json::from_str::<CaptureRecord>(text).is_err());
    }
}

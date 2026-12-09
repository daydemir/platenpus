use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;

use crate::{
    BatchId, Contract, ContractError, ProducerVersion, RecordId, RelativeAssetPath, Revision,
    Sha256Digest, UtcTimestamp, require_text,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "cli", derive(clap::ValueEnum))]
#[cfg_attr(feature = "cli", value(rename_all = "snake_case"))]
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

impl Device {
    pub fn validate(&self) -> Result<(), ContractError> {
        require_text(&self.manufacturer, "device.manufacturer")?;
        require_text(&self.model, "device.model")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Backend {
    pub name: String,
    pub version: String,
}

impl Backend {
    pub fn validate(&self) -> Result<(), ContractError> {
        require_text(&self.name, "backend.name")?;
        require_text(&self.version, "backend.version")
    }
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
        if !self.has_ir_plane && self.ir_verified_non_synthetic {
            return Err(ContractError::FieldValueMismatch(
                "actual_settings.ir_verified_non_synthetic",
            ));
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
pub struct AssetDigestRef {
    pub path: RelativeAssetPath,
    pub sha256: Sha256Digest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelPlane {
    pub role: PlaneRole,
    pub channel_order: ChannelOrder,
    pub path: RelativeAssetPath,
    pub original_filename: String,
    pub sha256: Sha256Digest,
}

impl ChannelPlane {
    pub fn validate(&self) -> Result<(), ContractError> {
        require_text(&self.original_filename, "channel_planes.original_filename")?;
        let channel_order_matches = match self.role {
            PlaneRole::Rgb => matches!(self.channel_order, ChannelOrder::Rgb | ChannelOrder::Bgr),
            PlaneRole::Gray => self.channel_order == ChannelOrder::Gray,
            PlaneRole::Ir => matches!(self.channel_order, ChannelOrder::Gray | ChannelOrder::Ir),
            PlaneRole::RawOriginal => true,
        };
        if channel_order_matches {
            Ok(())
        } else {
            Err(ContractError::FieldValueMismatch("channel_order"))
        }
    }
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
    pub icc_profile_ref: Option<AssetDigestRef>,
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
        if self.acquisition_kind == AcquisitionKind::FileIngest && self.actual_settings.is_some() {
            return Err(ContractError::FieldValueMismatch("actual_settings"));
        }
        if self.acquisition_kind.measures_hardware() {
            let declares_file = self
                .device
                .as_ref()
                .is_some_and(|device| device.transport == Transport::File)
                || self
                    .requested_settings
                    .as_ref()
                    .is_some_and(|settings| settings.media_source == MediaSource::File);
            if declares_file {
                return Err(ContractError::FieldValueMismatch("acquisition_kind"));
            }
        }
        if let Some(actual) = &self.actual_settings {
            actual.validate()?;
        }
        if let Some(requested) = &self.requested_settings {
            requested.validate()?;
        }
        if let Some(device) = &self.device {
            device.validate()?;
        }
        if let Some(backend) = &self.backend {
            backend.validate()?;
        }
        for plane in &self.channel_planes {
            plane.validate()?;
        }
        let declares_ir_plane = self
            .channel_planes
            .iter()
            .any(|plane| plane.role == PlaneRole::Ir);
        if let Some(actual) = &self.actual_settings
            && actual.has_ir_plane != declares_ir_plane
        {
            return Err(ContractError::FieldValueMismatch(
                "actual_settings.has_ir_plane",
            ));
        }
        if let (Some(effective), Some(container)) =
            (self.effective_bit_depth, self.container_bit_depth)
            && effective.bits() > container.bits()
        {
            return Err(ContractError::FieldValueMismatch("effective_bit_depth"));
        }
        if let (Some(actual), Some(container)) = (&self.actual_settings, self.container_bit_depth)
            && actual.bit_depth_per_channel.bits() > container.bits()
        {
            return Err(ContractError::FieldValueMismatch(
                "actual_settings.bit_depth_per_channel",
            ));
        }
        if let (Some(effective), Some(actual)) = (self.effective_bit_depth, &self.actual_settings)
            && effective.bits() > actual.bit_depth_per_channel.bits()
        {
            return Err(ContractError::FieldValueMismatch("effective_bit_depth"));
        }
        for (field, levels) in [
            ("black_level_ref", &self.black_level_ref),
            ("white_level_ref", &self.white_level_ref),
        ] {
            if let Some(values) = levels {
                if values.is_empty() {
                    return Err(ContractError::EmptyField(field));
                }
                if !values.iter().all(|value| value.is_finite()) {
                    return Err(ContractError::FieldValueMismatch(field));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn capture() -> CaptureRecord {
        CaptureRecord {
            schema_version: Contract::CaptureV1,
            id: RecordId::new("cap_unit").unwrap(),
            revision: Revision::new(1).unwrap(),
            producer_version: ProducerVersion::new("test/1").unwrap(),
            batch_id: BatchId::new("batch_unit").unwrap(),
            physical_side: PhysicalSide::Front,
            pass_index: NonZeroU32::MIN,
            acquisition_kind: AcquisitionKind::DirectOs,
            device: Some(Device {
                manufacturer: "Epson".to_owned(),
                model: "V850".to_owned(),
                transport: Transport::Ica,
                serial_hash: None,
            }),
            backend: Some(Backend {
                name: "imagecapturecore".to_owned(),
                version: "1".to_owned(),
            }),
            requested_settings: Some(RequestedSettings {
                dpi: 600.0,
                bit_depth_per_channel: BitDepth::Bit16,
                media_source: MediaSource::Platen,
                request_ir: false,
                exposure_ev: None,
            }),
            actual_settings: Some(ActualSettings {
                dpi_x: 600.0,
                dpi_y: 600.0,
                bit_depth_per_channel: BitDepth::Bit16,
                effective_bit_depth_verified: true,
                has_ir_plane: false,
                ir_verified_non_synthetic: false,
            }),
            dimensions_px: Some(DimensionsPx {
                width: NonZeroU32::MIN,
                height: NonZeroU32::MIN,
                exif_orientation: ExifOrientation::Normal,
            }),
            effective_bit_depth: Some(BitDepth::Bit16),
            container_bit_depth: Some(ContainerBitDepth::Bit16),
            transfer_function: Some(TransferFunction::Linear),
            icc_profile_ref: None,
            black_level_ref: None,
            white_level_ref: None,
            channel_planes: vec![ChannelPlane {
                role: PlaneRole::Rgb,
                channel_order: ChannelOrder::Rgb,
                path: RelativeAssetPath::new(format!("raw/{}", "1".repeat(64))).unwrap(),
                original_filename: "a.tif".to_owned(),
                sha256: Sha256Digest::from_hex(&"1".repeat(64)).unwrap(),
            }],
            completion_state: CompletionState::Completed,
            captured_at_utc: UtcTimestamp::parse("2026-12-09T07:00:00Z").unwrap(),
        }
    }

    #[test]
    fn every_channel_order_a_plane_role_can_carry_is_accepted() {
        let base = capture().channel_planes[0].clone();
        for (role, channel_order) in [
            (PlaneRole::Rgb, ChannelOrder::Rgb),
            (PlaneRole::Rgb, ChannelOrder::Bgr),
            (PlaneRole::Gray, ChannelOrder::Gray),
            (PlaneRole::Ir, ChannelOrder::Gray),
            (PlaneRole::Ir, ChannelOrder::Ir),
            (PlaneRole::RawOriginal, ChannelOrder::Unknown),
        ] {
            let mut plane = base.clone();
            plane.role = role;
            plane.channel_order = channel_order;
            assert_eq!(plane.validate(), Ok(()), "{role:?}/{channel_order:?}");
        }
    }

    #[test]
    fn a_plane_role_never_carries_a_channel_order_from_another_role() {
        let base = capture().channel_planes[0].clone();
        for (role, channel_order) in [
            (PlaneRole::Rgb, ChannelOrder::Gray),
            (PlaneRole::Rgb, ChannelOrder::Ir),
            (PlaneRole::Gray, ChannelOrder::Rgb),
            (PlaneRole::Gray, ChannelOrder::Bgr),
            (PlaneRole::Ir, ChannelOrder::Rgb),
            (PlaneRole::Ir, ChannelOrder::Bgr),
        ] {
            let mut plane = base.clone();
            plane.role = role;
            plane.channel_order = channel_order;
            assert_eq!(
                plane.validate(),
                Err(ContractError::FieldValueMismatch("channel_order")),
                "{role:?}/{channel_order:?}"
            );
        }
    }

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

    #[test]
    fn ir_can_never_be_verified_without_an_ir_plane() {
        let mut record = capture();
        record
            .actual_settings
            .as_mut()
            .unwrap()
            .ir_verified_non_synthetic = true;
        assert_eq!(
            record.validate(),
            Err(ContractError::FieldValueMismatch(
                "actual_settings.ir_verified_non_synthetic"
            ))
        );
        record.actual_settings.as_mut().unwrap().has_ir_plane = true;
        assert_eq!(
            record.validate(),
            Err(ContractError::FieldValueMismatch(
                "actual_settings.has_ir_plane"
            ))
        );
        record.channel_planes.push(ChannelPlane {
            role: PlaneRole::Ir,
            channel_order: ChannelOrder::Gray,
            path: RelativeAssetPath::new(format!("raw/{}", "2".repeat(64))).unwrap(),
            original_filename: "ir.tif".to_owned(),
            sha256: Sha256Digest::from_hex(&"2".repeat(64)).unwrap(),
        });
        assert_eq!(record.validate(), Ok(()));
    }

    #[test]
    fn effective_bit_depth_can_never_exceed_the_container() {
        let mut record = capture();
        record.effective_bit_depth = Some(BitDepth::Bit16);
        record.container_bit_depth = Some(ContainerBitDepth::Bit8);
        assert_eq!(
            record.validate(),
            Err(ContractError::FieldValueMismatch("effective_bit_depth"))
        );
        record.effective_bit_depth = Some(BitDepth::Bit8);
        assert_eq!(
            record.validate(),
            Err(ContractError::FieldValueMismatch(
                "actual_settings.bit_depth_per_channel"
            ))
        );
        if let Some(actual) = record.actual_settings.as_mut() {
            actual.bit_depth_per_channel = BitDepth::Bit8;
        }
        assert_eq!(record.validate(), Ok(()));
    }

    #[test]
    fn a_hardware_capture_can_never_claim_the_file_transport() {
        let mut record = capture();
        if let Some(device) = record.device.as_mut() {
            device.transport = Transport::File;
        }
        assert_eq!(
            record.validate(),
            Err(ContractError::FieldValueMismatch("acquisition_kind"))
        );

        let mut record = capture();
        if let Some(settings) = record.requested_settings.as_mut() {
            settings.media_source = MediaSource::File;
        }
        assert_eq!(
            record.validate(),
            Err(ContractError::FieldValueMismatch("acquisition_kind"))
        );
    }

    #[test]
    fn file_ingest_can_never_claim_hardware_measured_settings() {
        let mut record = capture();
        record.acquisition_kind = AcquisitionKind::FileIngest;
        assert_eq!(
            record.validate(),
            Err(ContractError::FieldValueMismatch("actual_settings"))
        );

        let mut unverified = capture();
        unverified.acquisition_kind = AcquisitionKind::FileIngest;
        if let Some(actual) = unverified.actual_settings.as_mut() {
            actual.effective_bit_depth_verified = false;
        }
        assert_eq!(
            unverified.validate(),
            Err(ContractError::FieldValueMismatch("actual_settings"))
        );

        let mut record = capture();
        record.acquisition_kind = AcquisitionKind::FileIngest;
        record.device = None;
        record.backend = None;
        record.requested_settings = None;
        record.actual_settings = None;
        record.dimensions_px = None;
        record.effective_bit_depth = None;
        record.container_bit_depth = None;
        record.transfer_function = None;
        assert_eq!(record.validate(), Ok(()));
    }

    #[test]
    fn an_effective_bit_depth_can_never_exceed_the_measured_settings() {
        let mut record = capture();
        record.effective_bit_depth = Some(BitDepth::Bit16);
        if let Some(actual) = record.actual_settings.as_mut() {
            actual.bit_depth_per_channel = BitDepth::Bit8;
        }
        assert_eq!(
            record.validate(),
            Err(ContractError::FieldValueMismatch("effective_bit_depth"))
        );
        if let Some(actual) = record.actual_settings.as_mut() {
            actual.bit_depth_per_channel = BitDepth::Bit16;
        }
        assert_eq!(record.validate(), Ok(()));
    }

    #[test]
    fn identity_fields_can_never_be_blank() {
        type Mutation = (fn(&mut CaptureRecord), &'static str);
        let mutations: [Mutation; 5] = [
            (
                |record| {
                    record
                        .channel_planes
                        .first_mut()
                        .unwrap()
                        .original_filename
                        .clear();
                },
                "channel_planes.original_filename",
            ),
            (
                |record| record.device.as_mut().unwrap().manufacturer = "  ".to_owned(),
                "device.manufacturer",
            ),
            (
                |record| record.device.as_mut().unwrap().model.clear(),
                "device.model",
            ),
            (
                |record| record.backend.as_mut().unwrap().name = "\t".to_owned(),
                "backend.name",
            ),
            (
                |record| record.backend.as_mut().unwrap().version.clear(),
                "backend.version",
            ),
        ];
        for (mutate, field) in mutations {
            let mut record = capture();
            mutate(&mut record);
            assert_eq!(
                record.validate(),
                Err(ContractError::EmptyField(field)),
                "{field}"
            );
        }
    }
}

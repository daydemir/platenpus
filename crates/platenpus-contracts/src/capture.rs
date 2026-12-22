use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::num::NonZeroU32;

use crate::{
    BatchId, Contract, ContractError, Field, Finite, NonBlankText, PositiveFinite, ProducerVersion,
    RecordId, RelativeAssetPath, Revision, Sha256Digest, UtcTimestamp,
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

impl PhysicalSide {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Front => "front",
            Self::Back => "back",
            Self::DuplexFront => "duplex_front",
            Self::DuplexBack => "duplex_back",
            Self::FilmStrip => "film_strip",
            Self::Unknown => "unknown",
        }
    }

    pub const fn allows_front(self) -> bool {
        !matches!(self, Self::Back | Self::DuplexBack)
    }

    pub const fn allows_back(self) -> bool {
        !matches!(self, Self::Front | Self::DuplexFront | Self::FilmStrip)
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

impl Transport {
    pub const fn is_file(self) -> bool {
        matches!(self, Self::File | Self::CameraFile)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "cli", derive(clap::ValueEnum))]
#[cfg_attr(feature = "cli", value(rename_all = "snake_case"))]
pub enum MediaSource {
    Platen,
    AdfSimplex,
    AdfDuplex,
    TpuNegative,
    TpuPositive,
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
    (
        $(#[$enum_meta:meta])*
        $name:ident, $int:ty, $name_str:literal, $error:ident, $accessor:ident,
        [$( $(#[$variant_meta:meta])* $variant:ident => $value:literal ),+ $(,)?]
    ) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(try_from = $name_str, into = $name_str)]
        $(#[$enum_meta])*
        pub enum $name {
            $( $(#[$variant_meta])* $variant ),+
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

integer_enum!(
    #[cfg_attr(feature = "cli", derive(clap::ValueEnum))]
    BitDepth, u16, "u16", InvalidBitDepth, bits, [
        #[cfg_attr(feature = "cli", value(name = "1"))]
        Bit1 => 1,
        #[cfg_attr(feature = "cli", value(name = "8"))]
        Bit8 => 8,
        #[cfg_attr(feature = "cli", value(name = "10"))]
        Bit10 => 10,
        #[cfg_attr(feature = "cli", value(name = "12"))]
        Bit12 => 12,
        #[cfg_attr(feature = "cli", value(name = "14"))]
        Bit14 => 14,
        #[cfg_attr(feature = "cli", value(name = "16"))]
        Bit16 => 16,
    ]
);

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

impl PlaneRole {
    pub const fn is_primary(self) -> bool {
        matches!(self, Self::Rgb | Self::Gray | Self::RawOriginal)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Device {
    pub manufacturer: NonBlankText,
    pub model: NonBlankText,
    pub transport: Transport,
    pub serial_hash: Option<Sha256Digest>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Backend {
    pub name: NonBlankText,
    pub version: NonBlankText,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RequestedSettings {
    pub dpi: PositiveFinite,
    pub bit_depth_per_channel: BitDepth,
    pub media_source: MediaSource,
    pub request_ir: bool,
    pub exposure_ev: Option<Finite>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActualSettings {
    pub dpi_x: PositiveFinite,
    pub dpi_y: PositiveFinite,
    pub bit_depth_per_channel: BitDepth,
    pub effective_bit_depth_verified: bool,
    pub ir_verified_non_synthetic: bool,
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
    pub original_filename: NonBlankText,
    pub sha256: Sha256Digest,
}

impl ChannelPlane {
    pub fn validate(&self) -> Result<(), ContractError> {
        let channel_order_matches = match self.role {
            PlaneRole::Rgb => matches!(self.channel_order, ChannelOrder::Rgb | ChannelOrder::Bgr),
            PlaneRole::Gray => self.channel_order == ChannelOrder::Gray,
            PlaneRole::Ir => matches!(
                self.channel_order,
                ChannelOrder::Gray | ChannelOrder::Ir | ChannelOrder::Unknown
            ),
            PlaneRole::RawOriginal => true,
        };
        if channel_order_matches {
            Ok(())
        } else {
            Err(ContractError::FieldValueMismatch(Field::ChannelOrder))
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
    pub pass_index: Option<NonZeroU32>,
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
    pub black_level_ref: Option<Vec<Finite>>,
    pub white_level_ref: Option<Vec<Finite>>,
    pub channel_planes: Vec<ChannelPlane>,
    pub completion_state: CompletionState,
    pub captured_at_utc: UtcTimestamp,
}

impl CaptureRecord {
    pub const SCHEMA: Contract = Contract::CaptureV1;

    pub fn validate(&self) -> Result<(), ContractError> {
        self.schema_version.ensure(Self::SCHEMA)?;
        if self.channel_planes.is_empty() {
            return Err(ContractError::EmptyField(Field::ChannelPlanes));
        }
        let file_ingest = self.acquisition_kind == AcquisitionKind::FileIngest;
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
            return Err(ContractError::FieldValueMismatch(Field::AcquisitionKind));
        }
        if file_ingest && self.actual_settings.is_some() {
            return Err(ContractError::FieldValueMismatch(Field::ActualSettings));
        }
        if self.pass_index.is_some() == file_ingest {
            return Err(ContractError::FieldValueMismatch(Field::PassIndex));
        }
        if self
            .device
            .as_ref()
            .is_some_and(|device| device.transport.is_file() != file_ingest)
        {
            return Err(ContractError::FieldValueMismatch(Field::DeviceTransport));
        }
        if file_ingest && self.requested_settings.is_some() {
            return Err(ContractError::FieldValueMismatch(Field::RequestedSettings));
        }
        for plane in &self.channel_planes {
            plane.validate()?;
        }
        let roles = self
            .channel_planes
            .iter()
            .map(|plane| plane.role)
            .collect::<BTreeSet<_>>();
        if roles.len() != self.channel_planes.len() || !roles.iter().any(|role| role.is_primary()) {
            return Err(ContractError::FieldValueMismatch(Field::ChannelPlanes));
        }
        let declares_ir_plane = self
            .channel_planes
            .iter()
            .any(|plane| plane.role == PlaneRole::Ir);
        if self
            .actual_settings
            .as_ref()
            .is_some_and(|actual| actual.ir_verified_non_synthetic && !declares_ir_plane)
        {
            return Err(ContractError::FieldValueMismatch(
                Field::ActualSettingsIrVerifiedNonSynthetic,
            ));
        }
        if let (Some(effective), Some(container)) =
            (self.effective_bit_depth, self.container_bit_depth)
            && effective.bits() > container.bits()
        {
            return Err(ContractError::FieldValueMismatch(Field::EffectiveBitDepth));
        }
        if let (Some(actual), Some(container)) = (&self.actual_settings, self.container_bit_depth)
            && actual.bit_depth_per_channel.bits() > container.bits()
        {
            return Err(ContractError::FieldValueMismatch(
                Field::ActualSettingsBitDepthPerChannel,
            ));
        }
        if let (Some(effective), Some(actual)) = (self.effective_bit_depth, &self.actual_settings)
            && effective.bits() > actual.bit_depth_per_channel.bits()
        {
            return Err(ContractError::FieldValueMismatch(Field::EffectiveBitDepth));
        }
        for (field, levels) in [
            (Field::BlackLevelRef, &self.black_level_ref),
            (Field::WhiteLevelRef, &self.white_level_ref),
        ] {
            if levels.as_ref().is_some_and(Vec::is_empty) {
                return Err(ContractError::EmptyField(field));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(value: &str) -> NonBlankText {
        NonBlankText::new(value).expect("text")
    }

    fn positive(value: f64) -> PositiveFinite {
        PositiveFinite::new(value).expect("positive")
    }

    fn plane(role: PlaneRole, channel_order: ChannelOrder, seed: u8) -> ChannelPlane {
        ChannelPlane {
            role,
            channel_order,
            path: RelativeAssetPath::new(format!("raw/{}", "1".repeat(64))).expect("path"),
            original_filename: text(&format!("{seed}.tif")),
            sha256: Sha256Digest::from_hex(&"1".repeat(64)).expect("digest"),
        }
    }

    fn hardware() -> CaptureRecord {
        CaptureRecord {
            schema_version: Contract::CaptureV1,
            id: RecordId::new("cap_unit").expect("id"),
            revision: Revision::new(1).expect("revision"),
            producer_version: ProducerVersion::new("test/1").expect("producer"),
            batch_id: BatchId::new("batch_unit").expect("batch"),
            physical_side: PhysicalSide::Front,
            pass_index: Some(NonZeroU32::MIN),
            acquisition_kind: AcquisitionKind::DirectOs,
            device: Some(Device {
                manufacturer: text("Epson"),
                model: text("V850"),
                transport: Transport::Ica,
                serial_hash: None,
            }),
            backend: Some(Backend {
                name: text("imagecapturecore"),
                version: text("1"),
            }),
            requested_settings: Some(RequestedSettings {
                dpi: positive(600.0),
                bit_depth_per_channel: BitDepth::Bit16,
                media_source: MediaSource::Platen,
                request_ir: false,
                exposure_ev: None,
            }),
            actual_settings: Some(ActualSettings {
                dpi_x: positive(600.0),
                dpi_y: positive(600.0),
                bit_depth_per_channel: BitDepth::Bit16,
                effective_bit_depth_verified: true,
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
            channel_planes: vec![plane(PlaneRole::Rgb, ChannelOrder::Rgb, 1)],
            completion_state: CompletionState::Completed,
            captured_at_utc: UtcTimestamp::parse("2026-12-09T07:00:00Z").expect("stamp"),
        }
    }

    fn ingest() -> CaptureRecord {
        CaptureRecord {
            acquisition_kind: AcquisitionKind::FileIngest,
            pass_index: None,
            device: None,
            backend: None,
            requested_settings: None,
            actual_settings: None,
            dimensions_px: None,
            effective_bit_depth: None,
            container_bit_depth: None,
            transfer_function: None,
            channel_planes: vec![plane(PlaneRole::RawOriginal, ChannelOrder::Unknown, 2)],
            ..hardware()
        }
    }

    #[test]
    fn physical_sides_allow_only_compatible_pair_roles() {
        for (side, front, back) in [
            (PhysicalSide::Front, true, false),
            (PhysicalSide::Back, false, true),
            (PhysicalSide::DuplexFront, true, false),
            (PhysicalSide::DuplexBack, false, true),
            (PhysicalSide::FilmStrip, true, false),
            (PhysicalSide::Unknown, true, true),
        ] {
            assert_eq!(side.allows_front(), front, "{side:?} front");
            assert_eq!(side.allows_back(), back, "{side:?} back");
        }
    }

    #[test]
    fn a_plane_role_never_carries_a_channel_order_from_another_role() {
        for (role, channel_order) in [
            (PlaneRole::Rgb, ChannelOrder::Gray),
            (PlaneRole::Rgb, ChannelOrder::Ir),
            (PlaneRole::Gray, ChannelOrder::Rgb),
            (PlaneRole::Gray, ChannelOrder::Bgr),
            (PlaneRole::Ir, ChannelOrder::Rgb),
            (PlaneRole::Ir, ChannelOrder::Bgr),
        ] {
            assert_eq!(
                plane(role, channel_order, 1).validate(),
                Err(ContractError::FieldValueMismatch(Field::ChannelOrder)),
                "{role:?}/{channel_order:?}"
            );
        }
    }

    #[test]
    fn zero_pass_index_can_never_deserialize() {
        let mut value = serde_json::to_value(ingest()).expect("json");
        value["pass_index"] = serde_json::json!(0);
        assert!(serde_json::from_value::<CaptureRecord>(value).is_err());
    }

    #[test]
    fn a_pass_index_belongs_only_to_measured_hardware_acquisition() {
        let mut unmeasured = ingest();
        unmeasured.pass_index = Some(NonZeroU32::MIN);
        assert_eq!(
            unmeasured.validate(),
            Err(ContractError::FieldValueMismatch(Field::PassIndex))
        );
        let mut unmeasured_json = serde_json::to_value(ingest()).expect("json");
        unmeasured_json["pass_index"] = serde_json::json!(1);
        assert_eq!(
            serde_json::from_value::<CaptureRecord>(unmeasured_json)
                .expect("decoded")
                .validate(),
            Err(ContractError::FieldValueMismatch(Field::PassIndex))
        );

        let mut hardware = hardware();
        hardware.pass_index = None;
        assert_eq!(
            hardware.validate(),
            Err(ContractError::FieldValueMismatch(Field::PassIndex))
        );
        assert_eq!(
            hardware_with_pass(NonZeroU32::new(2).expect("pass")).validate(),
            Ok(())
        );
    }

    fn hardware_with_pass(pass_index: NonZeroU32) -> CaptureRecord {
        CaptureRecord {
            pass_index: Some(pass_index),
            ..hardware()
        }
    }

    #[test]
    fn ir_can_never_be_verified_without_an_ir_plane() {
        let mut record = hardware();
        if let Some(actual) = record.actual_settings.as_mut() {
            actual.ir_verified_non_synthetic = true;
        }
        assert_eq!(
            record.validate(),
            Err(ContractError::FieldValueMismatch(
                Field::ActualSettingsIrVerifiedNonSynthetic
            ))
        );
        record
            .channel_planes
            .push(plane(PlaneRole::Ir, ChannelOrder::Gray, 2));
        assert_eq!(record.validate(), Ok(()));
    }

    #[test]
    fn effective_bit_depth_can_never_exceed_the_container_or_the_measured_depth() {
        let mut record = hardware();
        record.container_bit_depth = Some(ContainerBitDepth::Bit8);
        assert_eq!(
            record.validate(),
            Err(ContractError::FieldValueMismatch(Field::EffectiveBitDepth))
        );
        record.effective_bit_depth = Some(BitDepth::Bit8);
        assert_eq!(
            record.validate(),
            Err(ContractError::FieldValueMismatch(
                Field::ActualSettingsBitDepthPerChannel
            ))
        );
        if let Some(actual) = record.actual_settings.as_mut() {
            actual.bit_depth_per_channel = BitDepth::Bit8;
        }
        assert_eq!(record.validate(), Ok(()));
        record.effective_bit_depth = Some(BitDepth::Bit16);
        assert_eq!(
            record.validate(),
            Err(ContractError::FieldValueMismatch(Field::EffectiveBitDepth))
        );
    }

    #[test]
    fn a_hardware_capture_can_never_claim_a_file_transport() {
        let mut record = hardware();
        if let Some(device) = record.device.as_mut() {
            device.transport = Transport::File;
        }
        assert_eq!(
            record.validate(),
            Err(ContractError::FieldValueMismatch(Field::DeviceTransport))
        );
    }

    #[test]
    fn file_ingest_can_never_claim_hardware_settings_or_a_hardware_transport() {
        let mut measured = ingest();
        measured.actual_settings = Some(ActualSettings {
            dpi_x: positive(600.0),
            dpi_y: positive(600.0),
            bit_depth_per_channel: BitDepth::Bit16,
            effective_bit_depth_verified: false,
            ir_verified_non_synthetic: false,
        });
        assert_eq!(
            measured.validate(),
            Err(ContractError::FieldValueMismatch(Field::ActualSettings))
        );

        let mut requested = ingest();
        requested.requested_settings = Some(RequestedSettings {
            dpi: positive(600.0),
            bit_depth_per_channel: BitDepth::Bit16,
            media_source: MediaSource::Platen,
            request_ir: false,
            exposure_ev: None,
        });
        assert_eq!(
            requested.validate(),
            Err(ContractError::FieldValueMismatch(Field::RequestedSettings))
        );

        let mut camera = ingest();
        camera.device = Some(Device {
            manufacturer: text("Canon"),
            model: text("R5"),
            transport: Transport::Ica,
            serial_hash: None,
        });
        assert_eq!(
            camera.validate(),
            Err(ContractError::FieldValueMismatch(Field::DeviceTransport))
        );

        assert_eq!(ingest().validate(), Ok(()));
    }

    #[test]
    fn a_capture_always_carries_at_least_one_primary_plane() {
        let mut ir_only = ingest();
        ir_only.channel_planes = vec![plane(PlaneRole::Ir, ChannelOrder::Gray, 2)];
        assert_eq!(
            ir_only.validate(),
            Err(ContractError::FieldValueMismatch(Field::ChannelPlanes))
        );
        for (role, channel_order) in [
            (PlaneRole::Rgb, ChannelOrder::Rgb),
            (PlaneRole::Gray, ChannelOrder::Gray),
            (PlaneRole::RawOriginal, ChannelOrder::Unknown),
        ] {
            let mut primary = ingest();
            primary.channel_planes = vec![plane(role, channel_order, 3)];
            assert_eq!(primary.validate(), Ok(()), "{role:?}");
        }
    }

    #[test]
    fn a_capture_can_never_repeat_a_plane_role() {
        let mut duplicated = ingest();
        duplicated
            .channel_planes
            .push(plane(PlaneRole::RawOriginal, ChannelOrder::Unknown, 2));
        assert_eq!(
            duplicated.validate(),
            Err(ContractError::FieldValueMismatch(Field::ChannelPlanes))
        );
        let mut paired = ingest();
        paired
            .channel_planes
            .push(plane(PlaneRole::Ir, ChannelOrder::Gray, 2));
        assert_eq!(paired.validate(), Ok(()));
    }

    #[test]
    fn identity_fields_can_never_be_blank() {
        for invalid in ["", "  ", "\t", " x", "x "] {
            assert!(NonBlankText::new(invalid).is_err(), "{invalid:?}");
        }
        assert_eq!(
            NonBlankText::new("Epson").map(|value| value.to_string()),
            Ok("Epson".to_owned())
        );
    }
}

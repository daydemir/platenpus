use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;
use time::format_description::well_known::Rfc3339;
use time::{OffsetDateTime, UtcOffset};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    Text,
    Id,
    LogicalItemId,
    BatchId,
    ProducerVersion,
    LocalPersonId,
    CorpusId,
    BaselineId,
    PreregisteredPrimaryMetric,
    AttemptId,
    Path,
    GitSha,
    RectPx,
    Subject,
    SupersededRevision,
    Value,
    RetainedPayloadPath,
    RemoteId,
    Scores,
    BailoutReason,
    ActualChangedMaskSha256,
    UserProtectedRegionsPx,
    PreviewSrgbSha256,
    MasterIrTiffSha256,
    IrRegistrationApplied,
    Matrix3x3,
    PolygonPx,
    OutputDimensionsPx,
    BackAssociationPolygonPx,
    CaptureId,
    ItemKind,
    FrontRegion,
    ChannelOrder,
    ChannelPlanes,
    AcquisitionKind,
    DeviceTransport,
    PassIndex,
    ActualSettings,
    ActualSettingsIrVerifiedNonSynthetic,
    RequestedSettings,
    EffectiveBitDepth,
    ActualSettingsBitDepthPerChannel,
    BlackLevelRef,
    WhiteLevelRef,
}

impl Field {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Id => "id",
            Self::LogicalItemId => "logical_item_id",
            Self::BatchId => "batch_id",
            Self::ProducerVersion => "producer_version",
            Self::LocalPersonId => "local_person_id",
            Self::CorpusId => "corpus_id",
            Self::BaselineId => "baseline_id",
            Self::PreregisteredPrimaryMetric => "preregistered_primary_metric",
            Self::AttemptId => "attempt_id",
            Self::Path => "path",
            Self::GitSha => "git_sha",
            Self::RectPx => "rect_px",
            Self::Subject => "subject",
            Self::SupersededRevision => "superseded_revision",
            Self::Value => "value",
            Self::RetainedPayloadPath => "retained_payload_path",
            Self::RemoteId => "remote_id",
            Self::Scores => "scores",
            Self::BailoutReason => "bailout_reason",
            Self::ActualChangedMaskSha256 => "actual_changed_mask_sha256",
            Self::UserProtectedRegionsPx => "user_protected_regions_px",
            Self::PreviewSrgbSha256 => "preview_srgb_sha256",
            Self::MasterIrTiffSha256 => "master_ir_tiff_sha256",
            Self::IrRegistrationApplied => "ir_registration.applied",
            Self::Matrix3x3 => "matrix_3x3",
            Self::PolygonPx => "polygon_px",
            Self::OutputDimensionsPx => "output_dimensions_px",
            Self::BackAssociationPolygonPx => "back_association.polygon_px",
            Self::CaptureId => "capture_id",
            Self::ItemKind => "item_kind",
            Self::FrontRegion => "front_region",
            Self::ChannelOrder => "channel_order",
            Self::ChannelPlanes => "channel_planes",
            Self::AcquisitionKind => "acquisition_kind",
            Self::DeviceTransport => "device.transport",
            Self::PassIndex => "pass_index",
            Self::ActualSettings => "actual_settings",
            Self::ActualSettingsIrVerifiedNonSynthetic => {
                "actual_settings.ir_verified_non_synthetic"
            }
            Self::RequestedSettings => "requested_settings",
            Self::EffectiveBitDepth => "effective_bit_depth",
            Self::ActualSettingsBitDepthPerChannel => "actual_settings.bit_depth_per_channel",
            Self::BlackLevelRef => "black_level_ref",
            Self::WhiteLevelRef => "white_level_ref",
        }
    }
}

impl std::fmt::Display for Field {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for Field {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(tag = "error", content = "detail", rename_all = "snake_case")]
pub enum ContractError {
    #[error("field must not be empty: {0}")]
    EmptyField(Field),
    #[error("sha256 digest must be sha256:<64 lowercase hex>")]
    InvalidSha256,
    #[error("invalid EDTF date: {0}")]
    InvalidEdtf(String),
    #[error("invalid bit depth: {0}")]
    InvalidBitDepth(u16),
    #[error("invalid container bit depth: {0}")]
    InvalidContainerBitDepth(u16),
    #[error("invalid exif orientation: {0}")]
    InvalidExifOrientation(u8),
    #[error("value must be finite")]
    InvalidFinite,
    #[error("value must be finite and non-negative")]
    InvalidNonNegativeFinite,
    #[error("value must be finite and within (0, 1]")]
    InvalidOpenUnitInterval,
    #[error("value must be finite and within [-1, 1]")]
    InvalidCorrelation,
    #[error("value must be finite and within [0, 1]")]
    InvalidUnitInterval,
    #[error("latitude must be finite and within [-90, 90]")]
    InvalidLatitude,
    #[error("longitude must be finite and within [-180, 180]")]
    InvalidLongitude,
    #[error("value must be finite and greater than zero")]
    InvalidPositiveFinite,
    #[error("revision must be at least 1")]
    InvalidRevision,
    #[error("timestamp must be RFC 3339 UTC: {0}")]
    InvalidTimestamp(String),
    #[error("asset path must stay inside the archive root: {0}")]
    InvalidRelativePath(String),
    #[error("text must not carry surrounding whitespace or control characters: {0}")]
    InvalidText(Field),
    #[error("git sha must be 7 to 40 lowercase hex characters")]
    InvalidGitSha,
    #[error("schema version mismatch: expected {expected:?}, found {found:?}")]
    SchemaMismatch { expected: Contract, found: Contract },
    #[error("value does not match field {0}")]
    FieldValueMismatch(Field),
}

macro_rules! string_newtype {
    ($name:ident, $field:expr, $validate:expr) => {
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Result<Self, ContractError> {
                let value = value.into();
                if value.trim().is_empty() {
                    return Err(ContractError::EmptyField($field));
                }
                if value != value.trim() || value.chars().any(char::is_control) {
                    return Err(ContractError::InvalidText($field));
                }
                let validate: fn(&str) -> Result<(), ContractError> = $validate;
                validate(&value)?;
                Ok(Self(value))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl std::str::FromStr for $name {
            type Err = ContractError;

            fn from_str(value: &str) -> Result<Self, Self::Err> {
                Self::new(value)
            }
        }

        impl TryFrom<String> for $name {
            type Error = ContractError;

            fn try_from(value: String) -> Result<Self, Self::Error> {
                Self::new(value)
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.0
            }
        }
    };
}

string_newtype!(NonBlankText, Field::Text, |_| Ok(()));
string_newtype!(RecordId, Field::Id, |_| Ok(()));
string_newtype!(LogicalItemId, Field::LogicalItemId, |_| Ok(()));
string_newtype!(BatchId, Field::BatchId, |_| Ok(()));
string_newtype!(ProducerVersion, Field::ProducerVersion, |_| Ok(()));
string_newtype!(PersonId, Field::LocalPersonId, |_| Ok(()));
string_newtype!(CorpusId, Field::CorpusId, |_| Ok(()));
string_newtype!(BaselineId, Field::BaselineId, |_| Ok(()));
string_newtype!(MetricName, Field::PreregisteredPrimaryMetric, |_| Ok(()));
string_newtype!(AttemptId, Field::AttemptId, |_| Ok(()));

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UtcTimestamp(OffsetDateTime);

impl UtcTimestamp {
    pub fn parse(text: &str) -> Result<Self, ContractError> {
        let timestamp = OffsetDateTime::parse(text, &Rfc3339)
            .map_err(|_| ContractError::InvalidTimestamp(text.to_owned()))?;
        match timestamp.offset() {
            offset if offset == UtcOffset::UTC => Ok(Self(timestamp)),
            _ => Err(ContractError::InvalidTimestamp(text.to_owned())),
        }
    }

    pub fn now_utc() -> Result<Self, ContractError> {
        OffsetDateTime::now_utc()
            .replace_nanosecond(0)
            .map(Self)
            .map_err(|_| ContractError::InvalidTimestamp("now".to_owned()))
    }

    pub const fn as_datetime(self) -> OffsetDateTime {
        self.0
    }
}

impl std::fmt::Display for UtcTimestamp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = self.0.format(&Rfc3339).map_err(|_| std::fmt::Error)?;
        f.write_str(&text)
    }
}

impl std::str::FromStr for UtcTimestamp {
    type Err = ContractError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::parse(value)
    }
}

impl Serialize for UtcTimestamp {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for UtcTimestamp {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Revision(NonZeroU32);

impl Revision {
    pub const FIRST: Self = Self(NonZeroU32::MIN);

    pub fn new(value: u32) -> Result<Self, ContractError> {
        NonZeroU32::new(value)
            .map(Self)
            .ok_or(ContractError::InvalidRevision)
    }

    pub const fn get(self) -> u32 {
        self.0.get()
    }
}

impl TryFrom<u32> for Revision {
    type Error = ContractError;

    fn try_from(value: u32) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl std::str::FromStr for Revision {
    type Err = ContractError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        value
            .parse::<u32>()
            .map_err(|_| ContractError::InvalidRevision)
            .and_then(Self::new)
    }
}

impl From<Revision> for u32 {
    fn from(value: Revision) -> Self {
        value.get()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Contract {
    #[serde(rename = "capture.v1")]
    CaptureV1,
    #[serde(rename = "item_geometry.v1")]
    ItemGeometryV1,
    #[serde(rename = "render_repair.v1")]
    RenderRepairV1,
    #[serde(rename = "assertion.v1")]
    AssertionV1,
    #[serde(rename = "export_receipt.v1")]
    ExportReceiptV1,
    #[serde(rename = "evaluation_run.v1")]
    EvaluationRunV1,
}

impl Contract {
    pub fn ensure(self, expected: Self) -> Result<(), ContractError> {
        if self == expected {
            return Ok(());
        }
        Err(ContractError::SchemaMismatch {
            expected,
            found: self,
        })
    }
}

string_newtype!(RelativeAssetPath, Field::Path, |value| {
    let portable = !value.starts_with('/')
        && !value.ends_with('/')
        && !value.contains(['\\', ':'])
        && value
            .split('/')
            .all(|segment| !matches!(segment, "" | "." | "..") && segment.trim() == segment);
    if portable {
        Ok(())
    } else {
        Err(ContractError::InvalidRelativePath(value.to_owned()))
    }
});

string_newtype!(GitSha, Field::GitSha, |value| {
    let valid = (7..=40).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
    if valid {
        Ok(())
    } else {
        Err(ContractError::InvalidGitSha)
    }
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_text_can_never_carry_surrounding_whitespace_or_control_characters() {
        for invalid in [" cap_1", "cap_1 ", "\tcap_1", "cap_1\n", "cap\u{1}_1"] {
            assert_eq!(
                RecordId::new(invalid),
                Err(ContractError::InvalidText(Field::Id)),
                "{invalid:?}"
            );
        }
        assert_eq!(
            RecordId::new("cap_1").map(|id| id.as_str().to_owned()),
            Ok("cap_1".to_owned())
        );
    }

    #[test]
    fn contract_decodes_only_its_versioned_schema_strings() {
        for (text, expected) in [
            ("capture.v1", Contract::CaptureV1),
            ("item_geometry.v1", Contract::ItemGeometryV1),
            ("render_repair.v1", Contract::RenderRepairV1),
            ("assertion.v1", Contract::AssertionV1),
            ("export_receipt.v1", Contract::ExportReceiptV1),
            ("evaluation_run.v1", Contract::EvaluationRunV1),
        ] {
            assert_eq!(
                serde_json::from_value::<Contract>(serde_json::Value::String(text.to_owned())).ok(),
                Some(expected),
                "{text}"
            );
            assert_eq!(
                serde_json::to_value(expected).ok(),
                Some(serde_json::Value::String(text.to_owned()))
            );
        }
        for unknown in ["capture.v2", "", "CULTURE", "capture"] {
            assert!(
                serde_json::from_value::<Contract>(serde_json::Value::String(unknown.to_owned()))
                    .is_err(),
                "{unknown}"
            );
        }
    }

    #[test]
    fn revision_wraps_a_nonzero_u32_and_round_trips_plain_json_numbers() {
        assert_eq!(Revision::new(0), Err(ContractError::InvalidRevision));
        assert_eq!(Revision::FIRST.get(), 1);
        let revision = Revision::new(7).expect("revision");
        assert_eq!(serde_json::to_string(&revision).ok(), Some("7".to_owned()));
        assert_eq!(serde_json::from_str::<Revision>("7").ok(), Some(revision));
        assert!(serde_json::from_str::<Revision>("0").is_err());
        assert_eq!(u32::from(revision), 7);
    }

    #[test]
    fn utc_parser_accepts_zulu_and_zero_offset() {
        for text in ["2026-12-09T07:00:00Z", "2026-12-09T07:00:00+00:00"] {
            assert_eq!(
                UtcTimestamp::parse(text).map(|value| value.as_datetime().offset()),
                Ok(UtcOffset::UTC)
            );
        }
    }

    #[test]
    fn utc_parser_rejects_shifted_offsets() {
        for text in [
            "2025-01-01T12:00:00+02:00",
            "2025-01-01T12:00:00-05:00",
            "2025-01-01T12:00:00",
            "yesterday",
            "",
        ] {
            assert_eq!(
                UtcTimestamp::parse(text),
                Err(ContractError::InvalidTimestamp(text.to_owned()))
            );
        }
    }

    #[test]
    fn measured_utc_timestamps_truncate_to_whole_seconds() {
        let stamp = UtcTimestamp::now_utc().expect("now");
        let text = stamp.to_string();
        assert!(text.ends_with('Z'), "{text}");
        assert_eq!(text.len(), "YYYY-MM-DDTHH:MM:SSZ".len(), "{text}");
        assert_eq!(stamp.as_datetime().nanosecond(), 0);
        assert_eq!(UtcTimestamp::parse(&text), Ok(stamp));
    }

    #[test]
    fn utc_timestamp_round_trips_only_utc() {
        let stamp = UtcTimestamp::parse("2026-12-09T07:00:00Z").expect("stamp");
        assert_eq!(stamp.to_string(), "2026-12-09T07:00:00Z");
        assert_eq!(
            serde_json::to_string(&stamp).ok(),
            Some("\"2026-12-09T07:00:00Z\"".to_owned())
        );
        assert_eq!(
            serde_json::from_str::<UtcTimestamp>("\"2026-12-09T07:00:00Z\"")
                .ok()
                .map(|value| value.as_datetime().offset()),
            Some(UtcOffset::UTC)
        );
        assert!(serde_json::from_str::<UtcTimestamp>("\"2025-01-01T12:00:00+02:00\"").is_err());
    }
}

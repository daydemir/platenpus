use serde::{Deserialize, Serialize};
use time::format_description::well_known::Rfc3339;
use time::{OffsetDateTime, UtcOffset};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(tag = "error", content = "detail", rename_all = "snake_case")]
pub enum ContractError {
    #[error("field must not be empty: {0}")]
    EmptyField(&'static str),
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
    #[error("transmittance must be finite and within [0, 1]")]
    InvalidTransmittance,
    #[error("base transmittance must be finite and within (0, 1]")]
    InvalidBaseTransmittance,
    #[error("epsilon must be finite and within (0, 1]")]
    InvalidEpsilon,
    #[error("revision must be at least 1")]
    InvalidRevision,
    #[error("timestamp must be RFC 3339 UTC: {0}")]
    InvalidTimestamp(String),
    #[error("asset path must stay inside the archive root: {0}")]
    InvalidRelativePath(String),
    #[error("text must not carry surrounding whitespace or control characters: {0}")]
    InvalidText(&'static str),
    #[error("git sha must be 7 to 40 lowercase hex characters")]
    InvalidGitSha,
    #[error("schema version mismatch: expected {expected:?}, found {found:?}")]
    SchemaMismatch { expected: Contract, found: Contract },
    #[error("value does not match field {0}")]
    FieldValueMismatch(&'static str),
}

pub(crate) fn require_text(value: &str, field: &'static str) -> Result<(), ContractError> {
    if value.trim().is_empty() {
        return Err(ContractError::EmptyField(field));
    }
    Ok(())
}

macro_rules! string_newtype {
    ($name:ident, $field:literal, $validate:expr) => {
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

string_newtype!(RecordId, "id", |_| Ok(()));
string_newtype!(LogicalItemId, "logical_item_id", |_| Ok(()));
string_newtype!(BatchId, "batch_id", |_| Ok(()));
string_newtype!(ProducerVersion, "producer_version", |_| Ok(()));
string_newtype!(PersonId, "local_person_id", |_| Ok(()));
string_newtype!(CorpusId, "corpus_id", |_| Ok(()));
string_newtype!(BaselineId, "baseline_id", |_| Ok(()));
string_newtype!(MetricName, "preregistered_primary_metric", |_| Ok(()));
string_newtype!(AttemptId, "attempt_id", |_| Ok(()));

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
#[serde(try_from = "u32", into = "u32")]
pub struct Revision(u32);

impl Revision {
    pub fn new(value: u32) -> Result<Self, ContractError> {
        if value == 0 {
            return Err(ContractError::InvalidRevision);
        }
        Ok(Self(value))
    }

    pub const fn get(self) -> u32 {
        self.0
    }
}

impl TryFrom<u32> for Revision {
    type Error = ContractError;

    fn try_from(value: u32) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<Revision> for u32 {
    fn from(value: Revision) -> Self {
        value.0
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

string_newtype!(RelativeAssetPath, "path", |value| {
    let portable = value == value.trim()
        && !value.starts_with('/')
        && !value.ends_with('/')
        && !value.contains(['\\', ':'])
        && !value.chars().any(char::is_control)
        && value
            .split('/')
            .all(|segment| !matches!(segment, "" | "." | ".."));
    if portable {
        Ok(())
    } else {
        Err(ContractError::InvalidRelativePath(value.to_owned()))
    }
});

string_newtype!(GitSha, "git_sha", |value| {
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
                Err(ContractError::InvalidText("id")),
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

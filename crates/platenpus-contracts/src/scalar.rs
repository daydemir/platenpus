use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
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
    #[error("transmittance must be finite and not negative")]
    InvalidTransmittance,
    #[error("base transmittance must be finite and within (0, 1]")]
    InvalidBaseTransmittance,
    #[error("epsilon must be finite and greater than zero")]
    InvalidEpsilon,
    #[error("density is not finite")]
    NonFiniteDensity,
    #[error("revision must be at least 1")]
    InvalidRevision,
    #[error("unknown schema version: {0}")]
    InvalidSchemaVersion(String),
    #[error("schema version mismatch: expected {expected}, found {found}")]
    SchemaMismatch {
        expected: SchemaVersion,
        found: SchemaVersion,
    },
    #[error("value does not match field {0}")]
    FieldValueMismatch(&'static str),
    #[error("precision does not match EDTF value")]
    PrecisionMismatch,
    #[error("expected literal {0}")]
    UnexpectedLiteral(&'static str),
}

macro_rules! string_newtype {
    ($name:ident, $field:literal) => {
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl $name {
            pub fn new(value: impl Into<String>) -> Result<Self, ContractError> {
                let value = value.into();
                if value.trim().is_empty() {
                    return Err(ContractError::EmptyField($field));
                }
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

string_newtype!(RecordId, "id");
string_newtype!(LogicalItemId, "logical_item_id");
string_newtype!(BatchId, "batch_id");
string_newtype!(ProducerVersion, "producer_version");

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

    pub fn get(self) -> u32 {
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
    pub const fn id(self) -> &'static str {
        match self {
            Self::CaptureV1 => "capture.v1",
            Self::ItemGeometryV1 => "item_geometry.v1",
            Self::RenderRepairV1 => "render_repair.v1",
            Self::AssertionV1 => "assertion.v1",
            Self::ExportReceiptV1 => "export_receipt.v1",
            Self::EvaluationRunV1 => "evaluation_run.v1",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct SchemaVersion(Contract);

impl SchemaVersion {
    pub const fn of(contract: Contract) -> Self {
        Self(contract)
    }

    pub const fn contract(self) -> Contract {
        self.0
    }

    pub fn ensure(self, expected: Contract) -> Result<Self, ContractError> {
        if self.0 == expected {
            Ok(self)
        } else {
            Err(ContractError::SchemaMismatch {
                expected: Self::of(expected),
                found: self,
            })
        }
    }
}

impl std::fmt::Display for SchemaVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0.id())
    }
}

impl TryFrom<String> for SchemaVersion {
    type Error = ContractError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        let contract = match value.as_str() {
            "capture.v1" => Contract::CaptureV1,
            "item_geometry.v1" => Contract::ItemGeometryV1,
            "render_repair.v1" => Contract::RenderRepairV1,
            "assertion.v1" => Contract::AssertionV1,
            "export_receipt.v1" => Contract::ExportReceiptV1,
            "evaluation_run.v1" => Contract::EvaluationRunV1,
            other => return Err(ContractError::InvalidSchemaVersion(other.to_owned())),
        };
        Ok(Self(contract))
    }
}

impl From<SchemaVersion> for String {
    fn from(value: SchemaVersion) -> Self {
        value.0.id().to_owned()
    }
}

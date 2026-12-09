use platenpus_contracts::{
    AssertionRecord, CaptureRecord, Contract, ContractError, EvaluationRunRecord,
    ExportIntentAndReceipt, ItemGeometryRecord, RecordId, RenderRepairRecord, Sha256Digest,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{CoreError, fsx};

#[derive(Debug, Clone, PartialEq)]
pub enum LedgerRecord {
    Capture(Box<CaptureRecord>),
    Geometry(Box<ItemGeometryRecord>),
    Render(Box<RenderRepairRecord>),
    Assertion(Box<AssertionRecord>),
    Export(Box<ExportIntentAndReceipt>),
    Evaluation(Box<EvaluationRunRecord>),
}

#[derive(Deserialize)]
struct SchemaProbe {
    schema_version: Contract,
}

impl Serialize for LedgerRecord {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_value()
            .map_err(|error| serde::ser::Error::custom(error.to_string()))
            .and_then(|value| value.serialize(serializer))
    }
}

impl<'de> Deserialize<'de> for LedgerRecord {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::from_value(Value::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

impl LedgerRecord {
    pub fn to_value(&self) -> Result<Value, CoreError> {
        Ok(match self {
            Self::Capture(record) => serde_json::to_value(record.as_ref())?,
            Self::Geometry(record) => serde_json::to_value(record.as_ref())?,
            Self::Render(record) => serde_json::to_value(record.as_ref())?,
            Self::Assertion(record) => serde_json::to_value(record.as_ref())?,
            Self::Export(record) => serde_json::to_value(record.as_ref())?,
            Self::Evaluation(record) => serde_json::to_value(record.as_ref())?,
        })
    }

    pub fn to_json(&self) -> Result<String, CoreError> {
        Ok(serde_json::to_string(&self.to_value()?)?)
    }

    pub fn from_value(value: Value) -> Result<Self, CoreError> {
        let schema = serde_json::from_value::<SchemaProbe>(value.clone())
            .map(|probe| probe.schema_version)
            .map_err(|_| CoreError::UnknownContract(value.to_string()))?;
        Ok(match schema {
            Contract::CaptureV1 => Self::Capture(Box::new(serde_json::from_value(value)?)),
            Contract::ItemGeometryV1 => Self::Geometry(Box::new(serde_json::from_value(value)?)),
            Contract::RenderRepairV1 => Self::Render(Box::new(serde_json::from_value(value)?)),
            Contract::AssertionV1 => Self::Assertion(Box::new(serde_json::from_value(value)?)),
            Contract::ExportReceiptV1 => Self::Export(Box::new(serde_json::from_value(value)?)),
            Contract::EvaluationRunV1 => Self::Evaluation(Box::new(serde_json::from_value(value)?)),
        })
    }

    pub fn token(&self) -> &RecordId {
        match self {
            Self::Capture(record) => &record.id,
            Self::Geometry(record) => &record.id,
            Self::Render(record) => &record.id,
            Self::Assertion(record) => &record.id,
            Self::Export(record) => &record.id,
            Self::Evaluation(record) => &record.id,
        }
    }

    pub fn validate(&self) -> Result<(), ContractError> {
        match self {
            Self::Capture(record) => record.validate(),
            Self::Geometry(record) => record.validate(),
            Self::Render(record) => record.validate(),
            Self::Assertion(record) => record.validate(),
            Self::Export(record) => record.validate(),
            Self::Evaluation(record) => record.validate(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LedgerEntry {
    pub prev_entry_sha256: Option<Sha256Digest>,
    pub entry_sha256: Sha256Digest,
    pub record: LedgerRecord,
}

#[derive(Serialize)]
struct EntryBody<'a> {
    prev_entry_sha256: &'a Option<Sha256Digest>,
    record: Value,
}

fn compute_sha256(
    prev_entry_sha256: &Option<Sha256Digest>,
    record: &LedgerRecord,
) -> Result<Sha256Digest, CoreError> {
    let body = EntryBody {
        prev_entry_sha256,
        record: record.to_value()?,
    };
    fsx::hash_str(&serde_json::to_string(&body)?)
}

impl LedgerEntry {
    pub fn seal(
        prev_entry_sha256: Option<Sha256Digest>,
        record: LedgerRecord,
    ) -> Result<Self, CoreError> {
        let entry_sha256 = compute_sha256(&prev_entry_sha256, &record)?;
        Ok(Self {
            prev_entry_sha256,
            entry_sha256,
            record,
        })
    }

    pub fn verify_chain_link(&self, expected_prev: Option<&Sha256Digest>) -> Result<(), CoreError> {
        let valid = self.prev_entry_sha256.as_ref() == expected_prev
            && compute_sha256(&self.prev_entry_sha256, &self.record)? == self.entry_sha256;
        if valid {
            Ok(())
        } else {
            Err(CoreError::ChainMismatch(self.record.token().to_string()))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArchiveManifest {
    pub format_version: u32,
    pub head_entry_sha256: Option<Sha256Digest>,
    pub record_count: usize,
}

impl Default for ArchiveManifest {
    fn default() -> Self {
        Self::of(&[])
    }
}

impl ArchiveManifest {
    pub fn of(entries: &[LedgerEntry]) -> Self {
        Self {
            format_version: 1,
            head_entry_sha256: entries.last().map(|entry| entry.entry_sha256.clone()),
            record_count: entries.len(),
        }
    }
}

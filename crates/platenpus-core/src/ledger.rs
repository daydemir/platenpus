use platenpus_contracts::{
    AssertionRecord, CaptureRecord, Contract, ContractError, EvaluationRunRecord,
    ExportIntentAndReceipt, ItemGeometryRecord, RecordId, RenderRepairRecord, Sha256Digest,
};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::value::RawValue;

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

impl LedgerRecord {
    pub fn to_raw(&self) -> Result<Box<RawValue>, CoreError> {
        Ok(match self {
            Self::Capture(record) => serde_json::value::to_raw_value(record.as_ref())?,
            Self::Geometry(record) => serde_json::value::to_raw_value(record.as_ref())?,
            Self::Render(record) => serde_json::value::to_raw_value(record.as_ref())?,
            Self::Assertion(record) => serde_json::value::to_raw_value(record.as_ref())?,
            Self::Export(record) => serde_json::value::to_raw_value(record.as_ref())?,
            Self::Evaluation(record) => serde_json::value::to_raw_value(record.as_ref())?,
        })
    }

    pub fn from_json(text: &str) -> Result<Self, CoreError> {
        let probe: SchemaProbe =
            serde_json::from_str(text).map_err(|_| CoreError::UnknownContract(text.to_owned()))?;
        let record = match probe.schema_version {
            Contract::CaptureV1 => Self::Capture(Box::new(decode(text)?)),
            Contract::ItemGeometryV1 => Self::Geometry(Box::new(decode(text)?)),
            Contract::RenderRepairV1 => Self::Render(Box::new(decode(text)?)),
            Contract::AssertionV1 => Self::Assertion(Box::new(decode(text)?)),
            Contract::ExportReceiptV1 => Self::Export(Box::new(decode(text)?)),
            Contract::EvaluationRunV1 => Self::Evaluation(Box::new(decode(text)?)),
        };
        Ok(record)
    }

    pub fn id(&self) -> &RecordId {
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

fn decode<T: DeserializeOwned>(text: &str) -> Result<T, CoreError> {
    serde_json::from_str(text).map_err(CoreError::Json)
}

fn chain_preimage(prev_entry_sha256: &Option<Sha256Digest>, record: &RawValue) -> Vec<u8> {
    let previous = prev_entry_sha256
        .as_ref()
        .map(Sha256Digest::as_str)
        .unwrap_or("");
    let body = record.get();
    let mut buffer = Vec::with_capacity(previous.len() + body.len() + 16);
    buffer.extend_from_slice(&(previous.len() as u64).to_le_bytes());
    buffer.extend_from_slice(previous.as_bytes());
    buffer.extend_from_slice(&(body.len() as u64).to_le_bytes());
    buffer.extend_from_slice(body.as_bytes());
    buffer
}

#[derive(Debug, Clone, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LedgerEntry {
    pub prev_entry_sha256: Option<Sha256Digest>,
    pub entry_sha256: Sha256Digest,
    pub record: Box<RawValue>,
}

impl LedgerEntry {
    pub fn seal(
        prev_entry_sha256: Option<Sha256Digest>,
        record: LedgerRecord,
    ) -> Result<Self, CoreError> {
        let raw = record.to_raw()?;
        let entry_sha256 = fsx::hash_bytes(&chain_preimage(&prev_entry_sha256, &raw))?;
        Ok(Self {
            prev_entry_sha256,
            entry_sha256,
            record: raw,
        })
    }

    pub fn parse(&self) -> Result<LedgerRecord, CoreError> {
        LedgerRecord::from_json(self.record.get())
    }

    pub fn links_to(&self, expected_prev: Option<&Sha256Digest>) -> Result<bool, CoreError> {
        Ok(self.prev_entry_sha256.as_ref() == expected_prev
            && fsx::hash_bytes(&chain_preimage(&self.prev_entry_sha256, &self.record))?
                == self.entry_sha256)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveManifest {
    pub format_version: u32,
    pub head_entry_sha256: Option<Sha256Digest>,
    pub record_count: usize,
}

pub const MANIFEST_FORMAT_VERSION: u32 = 1;

impl Default for ArchiveManifest {
    fn default() -> Self {
        Self::of(&[])
    }
}

impl ArchiveManifest {
    pub fn of(entries: &[LedgerEntry]) -> Self {
        Self {
            format_version: MANIFEST_FORMAT_VERSION,
            head_entry_sha256: entries.last().map(|entry| entry.entry_sha256.clone()),
            record_count: entries.len(),
        }
    }

    fn head_matches<'a>(
        &self,
        count: usize,
        hash_at: &impl Fn(usize) -> Option<&'a Sha256Digest>,
    ) -> bool {
        match count {
            0 => self.head_entry_sha256.is_none(),
            _ => self.head_entry_sha256.as_ref() == hash_at(count - 1),
        }
    }

    pub fn relation<'a>(
        &self,
        count: usize,
        hash_at: impl Fn(usize) -> Option<&'a Sha256Digest>,
    ) -> ManifestRelation {
        if self.record_count == count && self.head_matches(count, &hash_at) {
            ManifestRelation::Current
        } else if self.record_count < count && self.head_matches(self.record_count, &hash_at) {
            ManifestRelation::Behind
        } else {
            ManifestRelation::Mismatch
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManifestRelation {
    Current,
    Behind,
    Mismatch,
}

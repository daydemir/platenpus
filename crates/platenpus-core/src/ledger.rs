use platenpus_contracts::{
    AssertionRecord, CaptureRecord, EvaluationRunRecord, ExportIntentAndReceipt,
    ItemGeometryRecord, RenderRepairRecord,
};
use serde_json::Value;

use crate::CoreError;

#[derive(Debug, Clone, PartialEq)]
pub enum LedgerRecord {
    Capture(Box<CaptureRecord>),
    Geometry(Box<ItemGeometryRecord>),
    Render(Box<RenderRepairRecord>),
    Assertion(Box<AssertionRecord>),
    Export(Box<ExportIntentAndReceipt>),
    Evaluation(Box<EvaluationRunRecord>),
}

impl LedgerRecord {
    pub fn to_json(&self) -> Result<String, CoreError> {
        let value = match self {
            Self::Capture(record) => serde_json::to_value(record.as_ref())?,
            Self::Geometry(record) => serde_json::to_value(record.as_ref())?,
            Self::Render(record) => serde_json::to_value(record.as_ref())?,
            Self::Assertion(record) => serde_json::to_value(record.as_ref())?,
            Self::Export(record) => serde_json::to_value(record.as_ref())?,
            Self::Evaluation(record) => serde_json::to_value(record.as_ref())?,
        };
        Ok(serde_json::to_string(&value)?)
    }

    pub fn from_json(line: &str) -> Result<Self, CoreError> {
        let value: Value = serde_json::from_str(line)?;
        let schema = value
            .get("schema_version")
            .and_then(Value::as_str)
            .ok_or_else(|| CoreError::UnknownSchema("missing schema_version".to_owned()))?
            .to_owned();
        match schema.as_str() {
            "capture.v1" => Ok(Self::Capture(Box::new(serde_json::from_value(value)?))),
            "item_geometry.v1" => Ok(Self::Geometry(Box::new(serde_json::from_value(value)?))),
            "render_repair.v1" => Ok(Self::Render(Box::new(serde_json::from_value(value)?))),
            "assertion.v1" => Ok(Self::Assertion(Box::new(serde_json::from_value(value)?))),
            "export_receipt.v1" => Ok(Self::Export(Box::new(serde_json::from_value(value)?))),
            "evaluation_run.v1" => Ok(Self::Evaluation(Box::new(serde_json::from_value(value)?))),
            other => Err(CoreError::UnknownSchema(other.to_owned())),
        }
    }

    pub fn token(&self) -> &str {
        match self {
            Self::Capture(record) => record.id.as_str(),
            Self::Geometry(record) => record.id.as_str(),
            Self::Render(record) => record.id.as_str(),
            Self::Assertion(record) => record.id.as_str(),
            Self::Export(record) => record.id.as_str(),
            Self::Evaluation(record) => record.id.as_str(),
        }
    }

    pub fn validate(&self) -> Result<(), CoreError> {
        match self {
            Self::Capture(record) => record.validate(),
            Self::Geometry(record) => record.validate(),
            Self::Render(record) => record.validate(),
            Self::Assertion(record) => record.validate(),
            Self::Export(record) => record.validate(),
            Self::Evaluation(record) => record.validate(),
        }
        .map_err(CoreError::Contract)
    }
}

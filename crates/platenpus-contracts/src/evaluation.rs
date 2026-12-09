use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

use crate::{Contract, ContractError, ProducerVersion, RecordId, Revision, SchemaVersion};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ClimbName {
    #[serde(rename = "climb-drivers")]
    Drivers,
    #[serde(rename = "climb-crop")]
    Crop,
    #[serde(rename = "climb-color")]
    Color,
    #[serde(rename = "climb-restore")]
    Restore,
    #[serde(rename = "climb-enrich")]
    Enrich,
    #[serde(rename = "climb-export")]
    Export,
    #[serde(rename = "climb-design")]
    Design,
    #[serde(rename = "family-box-e2e")]
    FamilyBoxE2e,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CorpusSplit {
    V0Dev,
    V1Dev,
    V1EvalSealed,
    LiveHardware,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SampleUnit {
    Bed,
    Roll,
    Frame,
    Household,
    Operator,
    Scenario,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    KeepNewBest,
    RejectRestoreBest,
    InconclusiveBrokenMeasure,
    MilestonePromoted,
    StopBudgetOrPlateau,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Scores {
    pub point_estimate: f64,
    pub ci95_low: f64,
    pub ci95_high: f64,
    pub per_stratum: Option<BTreeMap<String, Value>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CostAndTime {
    pub wall_seconds: f64,
    pub council_tokens_cost_units: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvaluationRunRecord {
    pub schema_version: SchemaVersion,
    pub id: RecordId,
    pub revision: Revision,
    pub producer_version: ProducerVersion,
    pub climb_name: ClimbName,
    pub corpus_id: String,
    pub split: CorpusSplit,
    pub baseline_id: String,
    pub candidate_git_sha: String,
    pub hardware_and_os_env: Option<Value>,
    pub hypothesis: String,
    pub preregistered_primary_metric: String,
    pub gates: Value,
    pub missing_cells: Vec<String>,
    pub random_seed: Option<u64>,
    pub sample_unit: SampleUnit,
    pub scores: Scores,
    pub cost_and_time: CostAndTime,
    pub decision: Decision,
}

impl EvaluationRunRecord {
    pub const SCHEMA: Contract = Contract::EvaluationRunV1;

    pub fn validate(&self) -> Result<(), ContractError> {
        self.schema_version.ensure(Self::SCHEMA)?;
        let scores = &self.scores;
        let ordered =
            scores.ci95_low <= scores.point_estimate && scores.point_estimate <= scores.ci95_high;
        if !ordered || !scores.ci95_low.is_finite() || !scores.ci95_high.is_finite() {
            return Err(ContractError::FieldValueMismatch("scores"));
        }
        if self.hypothesis.trim().is_empty() || self.preregistered_primary_metric.trim().is_empty()
        {
            return Err(ContractError::EmptyField("hypothesis"));
        }
        Ok(())
    }
}

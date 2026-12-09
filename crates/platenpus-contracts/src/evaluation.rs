use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::num::NonZeroU64;

use crate::{
    BaselineId, Contract, ContractError, CorpusId, Field, Finite, GitSha, MetricName, NonBlankText,
    NonNegativeFinite, ProducerVersion, RecordId, Revision, Sha256Digest,
};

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateName {
    PrimaryMetricNonRegression,
    NoSealedSplitLeak,
    ByteExactInvariance,
    DeterministicRerun,
    CostUnderBudget,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvalGateResult {
    Pass,
    Fail,
    NotMeasured,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvalStratumScore {
    pub point_estimate: Finite,
    pub sample_count: std::num::NonZeroU32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostEnvironment {
    pub os: NonBlankText,
    pub os_version: NonBlankText,
    pub cpu: NonBlankText,
    pub memory_bytes: NonZeroU64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scores {
    pub point_estimate: Finite,
    pub ci95_low: Finite,
    pub ci95_high: Finite,
    pub per_stratum: Option<BTreeMap<NonBlankText, EvalStratumScore>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CostAndTime {
    pub wall_seconds: NonNegativeFinite,
    pub council_tokens_cost_units: NonNegativeFinite,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvaluationRunRecord {
    pub schema_version: Contract,
    pub id: RecordId,
    pub revision: Revision,
    pub producer_version: ProducerVersion,
    pub climb_name: ClimbName,
    pub corpus_id: CorpusId,
    pub split: CorpusSplit,
    pub baseline_id: BaselineId,
    pub candidate_git_sha: GitSha,
    pub artifact_sha256: Sha256Digest,
    pub host_environment: Option<HostEnvironment>,
    pub hypothesis: NonBlankText,
    pub preregistered_primary_metric: MetricName,
    pub gates: BTreeMap<GateName, EvalGateResult>,
    pub missing_cells: Vec<NonBlankText>,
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
        if scores.ci95_low.get() > scores.point_estimate.get()
            || scores.point_estimate.get() > scores.ci95_high.get()
        {
            return Err(ContractError::FieldValueMismatch(Field::Scores));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::num::NonZeroU32;

    #[test]
    fn a_stratum_can_never_hold_zero_samples() {
        assert!(
            serde_json::from_value::<EvalStratumScore>(serde_json::json!({
                "point_estimate": 1.5,
                "sample_count": 0,
            }))
            .is_err()
        );
        let score: EvalStratumScore = serde_json::from_value(serde_json::json!({
            "point_estimate": 1.5,
            "sample_count": 3,
        }))
        .expect("score");
        assert_eq!(score.sample_count, NonZeroU32::new(3).expect("count"));
    }
}

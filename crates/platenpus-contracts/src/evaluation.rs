use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::num::NonZeroU64;

use crate::{
    BaselineId, Contract, ContractError, CorpusId, GitSha, MetricName, ProducerVersion, RecordId,
    Revision, Sha256Digest, require_text,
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
pub enum EvalGateResult {
    #[serde(rename = "pass")]
    Pass,
    #[serde(rename = "fail")]
    Fail,
    #[serde(rename = "not_measured")]
    NotMeasured,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EvalStratumScore {
    pub point_estimate: f64,
    pub sample_count: std::num::NonZeroU32,
}

impl EvalStratumScore {
    pub fn validate(&self) -> Result<(), ContractError> {
        if !self.point_estimate.is_finite() {
            return Err(ContractError::FieldValueMismatch("per_stratum"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostEnvironment {
    pub os: String,
    pub os_version: String,
    pub cpu: String,
    pub memory_bytes: NonZeroU64,
}

impl HostEnvironment {
    pub fn validate(&self) -> Result<(), ContractError> {
        require_text(&self.os, "host_environment.os")?;
        require_text(&self.os_version, "host_environment.os_version")?;
        require_text(&self.cpu, "host_environment.cpu")
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scores {
    pub point_estimate: f64,
    pub ci95_low: f64,
    pub ci95_high: f64,
    pub per_stratum: Option<BTreeMap<String, EvalStratumScore>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CostAndTime {
    pub wall_seconds: f64,
    pub council_tokens_cost_units: f64,
}

impl CostAndTime {
    pub fn validate(&self) -> Result<(), ContractError> {
        let valid = |value: f64| value.is_finite() && value >= 0.0;
        if valid(self.wall_seconds) && valid(self.council_tokens_cost_units) {
            Ok(())
        } else {
            Err(ContractError::FieldValueMismatch("cost_and_time"))
        }
    }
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
    pub hypothesis: String,
    pub preregistered_primary_metric: MetricName,
    pub gates: BTreeMap<GateName, EvalGateResult>,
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
        if !scores.point_estimate.is_finite()
            || !scores.ci95_low.is_finite()
            || !scores.ci95_high.is_finite()
            || scores.ci95_low > scores.point_estimate
            || scores.point_estimate > scores.ci95_high
        {
            return Err(ContractError::FieldValueMismatch("scores"));
        }
        require_text(&self.hypothesis, "hypothesis")?;
        if let Some(host) = &self.host_environment {
            host.validate()?;
        }
        self.cost_and_time.validate()?;
        for cell in &self.missing_cells {
            require_text(cell, "missing_cells")?;
        }
        for (stratum, score) in self.scores.per_stratum.iter().flatten() {
            require_text(stratum, "per_stratum")?;
            score.validate()?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::num::NonZeroU32;

    fn run() -> EvaluationRunRecord {
        let text = serde_json::json!({
            "schema_version": "evaluation_run.v1",
            "id": "eval_unit",
            "revision": 1,
            "producer_version": "platenpus-climb/0.1.0",
            "climb_name": "climb-crop",
            "corpus_id": "corpus_v0_dev",
            "split": "v0_dev",
            "baseline_id": "baseline_crop_v0",
            "candidate_git_sha": "0350681",
            "artifact_sha256": format!("sha256:{}", "7".repeat(64)),
            "host_environment": null,
            "hypothesis": "Edge-only deskew raises corner accuracy",
            "preregistered_primary_metric": "corner_rmse_px",
            "gates": { "deterministic_rerun": "pass" },
            "missing_cells": [],
            "random_seed": null,
            "sample_unit": "bed",
            "scores": {
                "point_estimate": 1.8,
                "ci95_low": 1.7,
                "ci95_high": 1.9,
                "per_stratum": { "print": { "point_estimate": 1.8, "sample_count": 24 } },
            },
            "cost_and_time": { "wall_seconds": 1.0, "council_tokens_cost_units": 0.5 },
            "decision": "keep_new_best",
        })
        .to_string();
        serde_json::from_str(&text).expect("evaluation run")
    }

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
        assert_eq!(score.sample_count, NonZeroU32::new(3).unwrap());
        assert_eq!(score.validate(), Ok(()));
    }

    #[test]
    fn a_hypothesis_missing_cell_or_stratum_key_can_never_be_blank() {
        let base = run();
        assert_eq!(base.validate(), Ok(()));

        let mut blank_hypothesis = base.clone();
        blank_hypothesis.hypothesis = "   ".to_owned();
        assert_eq!(
            blank_hypothesis.validate(),
            Err(ContractError::EmptyField("hypothesis"))
        );

        let mut blank_cell = base.clone();
        blank_cell.missing_cells = vec![" \t".to_owned()];
        assert_eq!(
            blank_cell.validate(),
            Err(ContractError::EmptyField("missing_cells"))
        );

        let mut blank_stratum = base;
        if let Some(per_stratum) = blank_stratum.scores.per_stratum.as_mut() {
            per_stratum.insert(String::new(), *per_stratum.values().next().unwrap());
        }
        assert_eq!(
            blank_stratum.validate(),
            Err(ContractError::EmptyField("per_stratum"))
        );
    }
}

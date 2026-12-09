use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    Contract, ContractError, LogicalItemId, ProducerVersion, RecordId, Revision, SchemaVersion,
    Sha256Digest,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkingSpace {
    LinearProphotoRgb,
    LinearAdobeRgb,
    LinearSrgb,
    LinearDisplayP3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Polarity {
    Negative,
    Positive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StockMedium {
    C41,
    E6,
    Kodachrome,
    SilverBw,
    ChromogenicBw,
    PrintReflective,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum DensityFormula {
    #[serde(rename = "-log10(T / T_b)")]
    RelativeToBase,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImmutableOriginalRef {
    pub capture_id: RecordId,
    pub item_geometry_revision: Revision,
    pub rgb_sha256: Sha256Digest,
    pub ir_sha256: Option<Sha256Digest>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FilmPhysics {
    pub polarity: Polarity,
    pub stock_medium: StockMedium,
    pub film_base_tb: [f64; 3],
    pub density_formula: DensityFormula,
    pub noise_floor_epsilon: f64,
    pub crosstalk_3x3: [f64; 9],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IrRegistration {
    pub applied: bool,
    pub bailout_reason: Option<String>,
    pub row_drift_px: f64,
    pub col_drift_px: f64,
    pub ghost_correlation: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Operation {
    pub op_name: String,
    pub enabled: bool,
    pub params: Value,
    pub model_or_algo_hash: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RepairSafety {
    pub candidate_mask_sha256: Option<Sha256Digest>,
    pub actual_changed_mask_sha256: Option<Sha256Digest>,
    pub changed_fraction: f64,
    pub outside_mask_byte_identical: bool,
    pub user_protected_regions_px: Vec<[f64; 4]>,
    pub user_overrides: Vec<Value>,
}

impl RepairSafety {
    pub fn validate(&self) -> Result<(), ContractError> {
        if !(0.0..=1.0).contains(&self.changed_fraction) {
            return Err(ContractError::FieldValueMismatch("changed_fraction"));
        }
        if !self.outside_mask_byte_identical {
            return Err(ContractError::FieldValueMismatch(
                "outside_mask_byte_identical",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputArtifacts {
    pub master_rgb_tiff_sha256: Sha256Digest,
    pub master_ir_tiff_sha256: Option<Sha256Digest>,
    pub master_icc_profile: String,
    pub preview_srgb_sha256: Sha256Digest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RenderRepairRecord {
    pub schema_version: SchemaVersion,
    pub id: RecordId,
    pub revision: Revision,
    pub producer_version: ProducerVersion,
    pub logical_item_id: LogicalItemId,
    pub immutable_original_ref: ImmutableOriginalRef,
    pub working_space: WorkingSpace,
    pub film_physics: Option<FilmPhysics>,
    pub ir_registration: Option<IrRegistration>,
    pub operations: Vec<Operation>,
    pub repair_safety: RepairSafety,
    pub output_artifacts: OutputArtifacts,
}

impl RenderRepairRecord {
    pub const SCHEMA: Contract = Contract::RenderRepairV1;

    pub fn validate(&self) -> Result<(), ContractError> {
        self.schema_version.ensure(Self::SCHEMA)?;
        self.repair_safety.validate()?;
        match &self.film_physics {
            Some(physics) => validate_film_physics(physics),
            None => Ok(()),
        }
    }
}

fn validate_film_physics(physics: &FilmPhysics) -> Result<(), ContractError> {
    if !physics.noise_floor_epsilon.is_finite() || physics.noise_floor_epsilon <= 0.0 {
        return Err(ContractError::InvalidEpsilon);
    }
    let base_valid = physics
        .film_base_tb
        .iter()
        .all(|value| value.is_finite() && *value > 0.0 && *value <= 1.0);
    if !base_valid {
        return Err(ContractError::InvalidBaseTransmittance);
    }
    let crosstalk_valid = physics.crosstalk_3x3.iter().all(|value| value.is_finite());
    if !crosstalk_valid {
        return Err(ContractError::FieldValueMismatch("crosstalk_3x3"));
    }
    Ok(())
}

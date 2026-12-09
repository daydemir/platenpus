use serde::{Deserialize, Serialize};

use crate::{
    Contract, ContractError, LogicalItemId, ProducerVersion, RecordId, RelativeAssetPath, Revision,
    Sha256Digest, require_text,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IrBailoutReason {
    NoIrPlaneOnReflectivePrint,
    IrPlaneSynthetic,
    SilverBwDyeAbsorption,
    GhostCorrelationBelowFloor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UserOverrideKind {
    ProtectRegion,
    SkipOperation,
    PinWhiteBalance,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorimetricIntent {
    RelativeColorimetric,
    Perceptual,
    AbsoluteColorimetric,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Operation {
    IccTransform {
        enabled: bool,
        intent: ColorimetricIntent,
        model_or_algo_hash: String,
    },
    BeerLambertFade {
        enabled: bool,
        survival_rgb: [f64; 3],
        model_or_algo_hash: String,
    },
    HdPrintCurve {
        enabled: bool,
        toe: f64,
        shoulder: f64,
        model_or_algo_hash: String,
    },
    CrosstalkUnmix {
        enabled: bool,
        model_or_algo_hash: String,
    },
}

impl Operation {
    pub fn model_or_algo_hash(&self) -> &str {
        match self {
            Self::IccTransform {
                model_or_algo_hash, ..
            }
            | Self::BeerLambertFade {
                model_or_algo_hash, ..
            }
            | Self::HdPrintCurve {
                model_or_algo_hash, ..
            }
            | Self::CrosstalkUnmix {
                model_or_algo_hash, ..
            } => model_or_algo_hash,
        }
    }

    pub fn validate(&self) -> Result<(), ContractError> {
        let params_valid = match self {
            Self::IccTransform { .. } | Self::CrosstalkUnmix { .. } => true,
            Self::BeerLambertFade { survival_rgb, .. } => {
                survival_rgb.iter().all(|value| (0.0..=1.0).contains(value))
            }
            Self::HdPrintCurve { toe, shoulder, .. } => toe.is_finite() && shoulder.is_finite(),
        };
        if !params_valid {
            return Err(ContractError::FieldValueMismatch("params"));
        }
        if self.model_or_algo_hash().trim().is_empty() {
            return Err(ContractError::EmptyField("model_or_algo_hash"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImmutableOriginalRef {
    pub capture_id: RecordId,
    pub item_geometry_revision: Revision,
    pub rgb_sha256: Sha256Digest,
    pub ir_sha256: Option<Sha256Digest>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FilmPhysics {
    pub polarity: Polarity,
    pub stock_medium: StockMedium,
    pub film_base_tb: [f64; 3],
    pub density_formula: DensityFormula,
    pub noise_floor_epsilon: f64,
    pub crosstalk_3x3: [f64; 9],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IrRegistration {
    pub applied: bool,
    pub bailout_reason: Option<IrBailoutReason>,
    pub row_drift_px: f64,
    pub col_drift_px: f64,
    pub ghost_correlation: Option<f64>,
}

impl IrRegistration {
    pub fn validate(&self) -> Result<(), ContractError> {
        if !self.row_drift_px.is_finite()
            || !self.col_drift_px.is_finite()
            || self
                .ghost_correlation
                .is_some_and(|value| !value.is_finite() || !(-1.0..=1.0).contains(&value))
        {
            return Err(ContractError::FieldValueMismatch("ir_registration"));
        }
        let coherent = match self.applied {
            true => self.bailout_reason.is_none() && self.ghost_correlation.is_some(),
            false => self.bailout_reason.is_some(),
        };
        if coherent {
            Ok(())
        } else {
            Err(ContractError::FieldValueMismatch("bailout_reason"))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RepairSafety {
    pub candidate_mask_sha256: Option<Sha256Digest>,
    pub actual_changed_mask_sha256: Option<Sha256Digest>,
    pub changed_fraction: f64,
    pub user_protected_regions_px: Vec<[u32; 4]>,
    pub user_overrides: Vec<UserOverrideKind>,
}

impl RepairSafety {
    pub fn validate(&self) -> Result<(), ContractError> {
        if !(0.0..=1.0).contains(&self.changed_fraction) {
            return Err(ContractError::FieldValueMismatch("changed_fraction"));
        }
        if self.changed_fraction > 0.0 && self.actual_changed_mask_sha256.is_none() {
            return Err(ContractError::FieldValueMismatch(
                "actual_changed_mask_sha256",
            ));
        }
        if self
            .user_protected_regions_px
            .iter()
            .any(|region| !region_is_positive(*region))
        {
            return Err(ContractError::FieldValueMismatch(
                "user_protected_regions_px",
            ));
        }
        Ok(())
    }
}

fn region_is_positive([x0, y0, x1, y1]: [u32; 4]) -> bool {
    x1 > x0 && y1 > y0
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputArtifacts {
    pub master_rgb_tiff_sha256: Sha256Digest,
    pub master_ir_tiff_sha256: Option<Sha256Digest>,
    pub master_icc_profile: String,
    pub preview_srgb_sha256: Sha256Digest,
}

impl OutputArtifacts {
    pub fn validate(&self) -> Result<(), ContractError> {
        require_text(&self.master_icc_profile, "master_icc_profile")
    }

    pub fn validate_preview(&self) -> Result<(), ContractError> {
        let distinct = self.preview_srgb_sha256 != self.master_rgb_tiff_sha256
            && self.master_ir_tiff_sha256.as_ref() != Some(&self.preview_srgb_sha256);
        if distinct {
            Ok(())
        } else {
            Err(ContractError::FieldValueMismatch("preview_srgb_sha256"))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenderRepairRecord {
    pub schema_version: Contract,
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
    pub preview_path: Option<RelativeAssetPath>,
}

impl RenderRepairRecord {
    pub const SCHEMA: Contract = Contract::RenderRepairV1;

    pub fn validate(&self) -> Result<(), ContractError> {
        self.schema_version.ensure(Self::SCHEMA)?;
        self.repair_safety.validate()?;
        self.output_artifacts.validate()?;
        self.output_artifacts.validate_preview()?;
        if self.output_artifacts.master_ir_tiff_sha256.is_some()
            && self.immutable_original_ref.ir_sha256.is_none()
        {
            return Err(ContractError::FieldValueMismatch("master_ir_tiff_sha256"));
        }
        if let Some(registration) = &self.ir_registration {
            registration.validate()?;
            if registration.applied && self.immutable_original_ref.ir_sha256.is_none() {
                return Err(ContractError::FieldValueMismatch("ir_registration.applied"));
            }
        }
        for operation in &self.operations {
            operation.validate()?;
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn record() -> RenderRepairRecord {
        RenderRepairRecord {
            schema_version: RenderRepairRecord::SCHEMA,
            id: RecordId::new("ren_unit").unwrap(),
            revision: Revision::new(1).unwrap(),
            producer_version: ProducerVersion::new("test/1").unwrap(),
            logical_item_id: LogicalItemId::new("item_unit").unwrap(),
            immutable_original_ref: ImmutableOriginalRef {
                capture_id: RecordId::new("cap_unit").unwrap(),
                item_geometry_revision: Revision::new(1).unwrap(),
                rgb_sha256: Sha256Digest::from_hex(&"1".repeat(64)).unwrap(),
                ir_sha256: None,
            },
            working_space: WorkingSpace::LinearSrgb,
            film_physics: None,
            ir_registration: None,
            operations: Vec::new(),
            repair_safety: RepairSafety {
                candidate_mask_sha256: None,
                actual_changed_mask_sha256: None,
                changed_fraction: 0.0,
                user_protected_regions_px: Vec::new(),
                user_overrides: Vec::new(),
            },
            output_artifacts: OutputArtifacts {
                master_rgb_tiff_sha256: Sha256Digest::from_hex(&"2".repeat(64)).unwrap(),
                master_ir_tiff_sha256: None,
                master_icc_profile: "Display P3".to_owned(),
                preview_srgb_sha256: Sha256Digest::from_hex(&"3".repeat(64)).unwrap(),
            },
            preview_path: None,
        }
    }

    #[test]
    fn ir_registration_can_never_apply_without_an_ir_digest() {
        let mut record = record();
        record.ir_registration = Some(IrRegistration {
            applied: true,
            bailout_reason: None,
            row_drift_px: 0.0,
            col_drift_px: 0.0,
            ghost_correlation: Some(0.9),
        });
        assert_eq!(
            record.validate(),
            Err(ContractError::FieldValueMismatch("ir_registration.applied"))
        );
        record.immutable_original_ref.ir_sha256 =
            Some(Sha256Digest::from_hex(&"4".repeat(64)).unwrap());
        assert_eq!(record.validate(), Ok(()));
    }

    fn safety() -> RepairSafety {
        RepairSafety {
            candidate_mask_sha256: None,
            actual_changed_mask_sha256: None,
            changed_fraction: 0.0,
            user_protected_regions_px: Vec::new(),
            user_overrides: Vec::new(),
        }
    }

    #[test]
    fn a_changed_fraction_can_never_lack_its_measured_mask() {
        let mut changed = safety();
        changed.changed_fraction = 0.25;
        assert_eq!(
            changed.validate(),
            Err(ContractError::FieldValueMismatch(
                "actual_changed_mask_sha256"
            ))
        );
        changed.actual_changed_mask_sha256 = Some(Sha256Digest::from_hex(&"6".repeat(64)).unwrap());
        assert_eq!(changed.validate(), Ok(()));
    }

    #[test]
    fn a_protected_region_can_never_be_degenerate() {
        for region in [[0, 0, 0, 10], [0, 0, 10, 0], [5, 5, 4, 9]] {
            let mut broken = safety();
            broken.user_protected_regions_px = vec![region];
            assert_eq!(
                broken.validate(),
                Err(ContractError::FieldValueMismatch(
                    "user_protected_regions_px"
                )),
                "{region:?}"
            );
        }
        let mut valid = safety();
        valid.user_protected_regions_px = vec![[0, 0, 10, 10]];
        assert_eq!(valid.validate(), Ok(()));
    }

    #[test]
    fn a_preview_sidecar_must_carry_its_own_distinct_digest() {
        let mut record = record();
        record.preview_path =
            Some(RelativeAssetPath::new("preview/ren_unit_rev1.jpg").expect("path"));
        record.output_artifacts.preview_srgb_sha256 =
            record.output_artifacts.master_rgb_tiff_sha256.clone();
        assert_eq!(
            record.validate(),
            Err(ContractError::FieldValueMismatch("preview_srgb_sha256"))
        );
        record.output_artifacts.preview_srgb_sha256 =
            Sha256Digest::from_hex(&"5".repeat(64)).expect("digest");
        assert_eq!(record.validate(), Ok(()));
    }

    #[test]
    fn master_icc_profile_can_never_be_blank() {
        let mut record = record();
        record.output_artifacts.master_icc_profile = "   ".to_owned();
        assert_eq!(
            record.validate(),
            Err(ContractError::EmptyField("master_icc_profile"))
        );
    }

    #[test]
    fn a_master_ir_tiff_can_never_lack_its_original_ir_digest() {
        let mut record = record();
        record.output_artifacts.master_ir_tiff_sha256 =
            Some(Sha256Digest::from_hex(&"7".repeat(64)).unwrap());
        assert_eq!(
            record.validate(),
            Err(ContractError::FieldValueMismatch("master_ir_tiff_sha256"))
        );
        record.immutable_original_ref.ir_sha256 =
            Some(Sha256Digest::from_hex(&"4".repeat(64)).unwrap());
        assert_eq!(record.validate(), Ok(()));
    }

    #[test]
    fn a_ghost_correlation_can_never_leave_its_correlation_domain() {
        for correlation in [-1.0001, 1.0001, 2.0, f64::NEG_INFINITY] {
            let mut record = record();
            record.immutable_original_ref.ir_sha256 =
                Some(Sha256Digest::from_hex(&"4".repeat(64)).unwrap());
            record.ir_registration = Some(IrRegistration {
                applied: true,
                bailout_reason: None,
                row_drift_px: 0.0,
                col_drift_px: 0.0,
                ghost_correlation: Some(correlation),
            });
            assert_eq!(
                record.validate(),
                Err(ContractError::FieldValueMismatch("ir_registration")),
                "{correlation}"
            );
        }
        for correlation in [-1.0, 0.0, 1.0] {
            let mut record = record();
            record.immutable_original_ref.ir_sha256 =
                Some(Sha256Digest::from_hex(&"4".repeat(64)).unwrap());
            record.ir_registration = Some(IrRegistration {
                applied: true,
                bailout_reason: None,
                row_drift_px: 0.0,
                col_drift_px: 0.0,
                ghost_correlation: Some(correlation),
            });
            assert_eq!(record.validate(), Ok(()), "{correlation}");
        }
    }

    #[test]
    fn a_preview_digest_is_checked_even_without_a_preview_sidecar() {
        let mut record = record();
        assert_eq!(record.preview_path, None);
        record.output_artifacts.preview_srgb_sha256 =
            record.output_artifacts.master_rgb_tiff_sha256.clone();
        assert_eq!(
            record.validate(),
            Err(ContractError::FieldValueMismatch("preview_srgb_sha256"))
        );
    }
}

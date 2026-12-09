use serde::{Deserialize, Serialize};

use crate::{
    BoundsPx, Contract, ContractError, Field, LogicalItemId, Matrix3x3, NonBlankText,
    ProducerVersion, RecordId, RelativeAssetPath, Revision, Sha256Digest, UnitInterval,
    validate_base_transmittance, validate_epsilon,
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
    #[serde(rename = "-log10(max(T, eps) / T_b)")]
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
        model_or_algo_hash: NonBlankText,
    },
    BeerLambertFade {
        enabled: bool,
        survival_rgb: [UnitInterval; 3],
        model_or_algo_hash: NonBlankText,
    },
    HdPrintCurve {
        enabled: bool,
        toe: f64,
        shoulder: f64,
        model_or_algo_hash: NonBlankText,
    },
    CrosstalkUnmix {
        enabled: bool,
        model_or_algo_hash: NonBlankText,
    },
}

impl Operation {
    pub fn validate(&self) -> Result<(), ContractError> {
        let params_valid = match self {
            Self::HdPrintCurve { toe, shoulder, .. } => toe.is_finite() && shoulder.is_finite(),
            Self::IccTransform { .. }
            | Self::BeerLambertFade { .. }
            | Self::CrosstalkUnmix { .. } => true,
        };
        if params_valid {
            Ok(())
        } else {
            Err(ContractError::FieldValueMismatch(Field::Params))
        }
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
    pub crosstalk_3x3: Matrix3x3,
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
            return Err(ContractError::FieldValueMismatch(Field::IrRegistration));
        }
        let coherent = match self.applied {
            true => self.bailout_reason.is_none() && self.ghost_correlation.is_some(),
            false => self.bailout_reason.is_some(),
        };
        if coherent {
            Ok(())
        } else {
            Err(ContractError::FieldValueMismatch(Field::BailoutReason))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RepairSafety {
    pub candidate_mask_sha256: Option<Sha256Digest>,
    pub actual_changed_mask_sha256: Option<Sha256Digest>,
    pub changed_fraction: UnitInterval,
    pub user_protected_regions_px: Vec<BoundsPx>,
    pub user_overrides: Vec<UserOverrideKind>,
}

impl RepairSafety {
    pub fn validate(&self) -> Result<(), ContractError> {
        if self.changed_fraction.get() > 0.0 && self.actual_changed_mask_sha256.is_none() {
            return Err(ContractError::FieldValueMismatch(
                Field::ActualChangedMaskSha256,
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputArtifacts {
    pub master_rgb_tiff_sha256: Sha256Digest,
    pub master_ir_tiff_sha256: Option<Sha256Digest>,
    pub master_icc_profile: NonBlankText,
    pub preview_srgb_sha256: Sha256Digest,
}

impl OutputArtifacts {
    pub fn validate(&self) -> Result<(), ContractError> {
        let distinct = self.preview_srgb_sha256 != self.master_rgb_tiff_sha256
            && self.master_ir_tiff_sha256.as_ref() != Some(&self.preview_srgb_sha256);
        if distinct {
            Ok(())
        } else {
            Err(ContractError::FieldValueMismatch(Field::PreviewSrgbSha256))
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
        if self.output_artifacts.master_ir_tiff_sha256.is_some()
            && self.immutable_original_ref.ir_sha256.is_none()
        {
            return Err(ContractError::FieldValueMismatch(Field::MasterIrTiffSha256));
        }
        if let Some(registration) = &self.ir_registration {
            registration.validate()?;
            if registration.applied && self.immutable_original_ref.ir_sha256.is_none() {
                return Err(ContractError::FieldValueMismatch(
                    Field::IrRegistrationApplied,
                ));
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
    validate_epsilon(physics.noise_floor_epsilon)?;
    for base_transmittance in physics.film_base_tb {
        validate_base_transmittance(base_transmittance)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(value: &str) -> NonBlankText {
        NonBlankText::new(value).expect("text")
    }

    fn digest(seed: &str) -> Sha256Digest {
        Sha256Digest::from_hex(&seed.repeat(64)).expect("digest")
    }

    fn safety() -> RepairSafety {
        RepairSafety {
            candidate_mask_sha256: None,
            actual_changed_mask_sha256: None,
            changed_fraction: UnitInterval::new(0.0).expect("fraction"),
            user_protected_regions_px: Vec::new(),
            user_overrides: Vec::new(),
        }
    }

    fn record() -> RenderRepairRecord {
        RenderRepairRecord {
            schema_version: RenderRepairRecord::SCHEMA,
            id: RecordId::new("ren_unit").expect("id"),
            revision: Revision::new(1).expect("revision"),
            producer_version: ProducerVersion::new("test/1").expect("producer"),
            logical_item_id: LogicalItemId::new("item_unit").expect("item"),
            immutable_original_ref: ImmutableOriginalRef {
                capture_id: RecordId::new("cap_unit").expect("id"),
                item_geometry_revision: Revision::new(1).expect("revision"),
                rgb_sha256: digest("1"),
                ir_sha256: None,
            },
            working_space: WorkingSpace::LinearSrgb,
            film_physics: None,
            ir_registration: None,
            operations: Vec::new(),
            repair_safety: safety(),
            output_artifacts: OutputArtifacts {
                master_rgb_tiff_sha256: digest("2"),
                master_ir_tiff_sha256: None,
                master_icc_profile: text("Display P3"),
                preview_srgb_sha256: digest("3"),
            },
            preview_path: None,
        }
    }

    fn physics() -> FilmPhysics {
        FilmPhysics {
            polarity: Polarity::Positive,
            stock_medium: StockMedium::PrintReflective,
            film_base_tb: [0.96, 0.94, 0.87],
            density_formula: DensityFormula::RelativeToBase,
            noise_floor_epsilon: 1e-4,
            crosstalk_3x3: Matrix3x3::new([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0])
                .expect("crosstalk"),
        }
    }

    #[test]
    fn film_physics_rejects_an_out_of_domain_noise_floor() {
        for epsilon in [0.0, -1e-6, 1.0000001, f64::INFINITY, f64::NAN] {
            let mut record = record();
            let mut film = physics();
            film.noise_floor_epsilon = epsilon;
            record.film_physics = Some(film);
            assert_eq!(
                record.validate(),
                Err(ContractError::InvalidEpsilon),
                "{epsilon}"
            );
        }
        let mut record = record();
        record.film_physics = Some(physics());
        assert_eq!(record.validate(), Ok(()));
    }

    #[test]
    fn film_physics_rejects_a_bad_base_or_crosstalk() {
        let mut bad_base = record();
        let mut film = physics();
        film.film_base_tb = [0.96, 0.0, 0.87];
        bad_base.film_physics = Some(film);
        assert_eq!(
            bad_base.validate(),
            Err(ContractError::InvalidBaseTransmittance)
        );
        let mut json = serde_json::to_value(record()).expect("json");
        json["film_physics"] = serde_json::to_value(physics()).expect("physics");
        json["film_physics"]["crosstalk_3x3"][4] = serde_json::Value::Null;
        assert!(serde_json::from_value::<RenderRepairRecord>(json).is_err());
        let mut infinite = serde_json::to_value(physics()).expect("physics");
        infinite["crosstalk_3x3"][4] = serde_json::json!("not-a-number");
        assert!(serde_json::from_value::<FilmPhysics>(infinite).is_err());
    }

    #[test]
    fn a_protected_region_can_never_collapse_to_zero_area() {
        for region in [[10, 10, 10, 20], [10, 10, 20, 10], [20, 20, 10, 10]] {
            assert_eq!(
                BoundsPx::new(region),
                Err(ContractError::FieldValueMismatch(
                    Field::UserProtectedRegionsPx
                )),
                "{region:?}"
            );
            assert!(
                serde_json::from_value::<BoundsPx>(serde_json::json!(region)).is_err(),
                "{region:?} must never deserialize"
            );
        }
        assert_eq!(
            <[u32; 4]>::from(
                serde_json::from_value::<BoundsPx>(serde_json::json!([10, 10, 11, 11]))
                    .expect("bounds")
            ),
            [10, 10, 11, 11]
        );
    }

    #[test]
    fn the_density_formula_tag_names_the_exact_computed_formula() {
        assert_eq!(
            serde_json::to_value(DensityFormula::RelativeToBase).ok(),
            Some(serde_json::Value::String(
                "-log10(max(T, eps) / T_b)".to_owned()
            ))
        );
        assert_eq!(
            serde_json::from_str::<DensityFormula>("\"-log10(max(T, eps) / T_b)\"").ok(),
            Some(DensityFormula::RelativeToBase)
        );
    }

    #[test]
    fn beer_lambert_survival_is_refused_at_parse_time() {
        for survival in [
            serde_json::json!([0.5, 1.5, 0.5]),
            serde_json::json!([-0.1, 0.5, 0.5]),
        ] {
            let mut value = serde_json::to_value(record()).expect("json");
            value["operations"] = serde_json::json!([{
                "op": "beer_lambert_fade",
                "enabled": true,
                "survival_rgb": survival,
                "model_or_algo_hash": "openscan-fade:0.1.0",
            }]);
            assert!(
                serde_json::from_value::<RenderRepairRecord>(value.clone()).is_err(),
                "{value}"
            );
        }
        let mut blank = serde_json::to_value(record()).expect("json");
        blank["operations"] = serde_json::json!([{
            "op": "crosstalk_unmix",
            "enabled": true,
            "model_or_algo_hash": " ",
        }]);
        assert!(serde_json::from_value::<RenderRepairRecord>(blank).is_err());
    }
}

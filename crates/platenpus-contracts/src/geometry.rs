use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;

use crate::{
    Contract, ContractError, LogicalItemId, ProducerVersion, RecordId, Revision, Sha256Digest,
    require_text,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    Print,
    FilmFrame,
    Slide,
    OrphanBack,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetainedBorderIntent {
    TightContent,
    KeepPrintBorder,
    KeepPolaroidMount,
    KeepFilmRebate,
    DeckledPreserve,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewState {
    Suggested,
    Confirmed,
    UserAdjusted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackStatus {
    PairedAuto,
    PairedConfirmed,
    PairedBlank,
    Unmatched,
    Ambiguous,
    NoneCaptured,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlipModel {
    Duplex,
    SheetHorizontal,
    SheetVertical,
    IndividualInPlace,
    Manual,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "[f64; 2]", into = "[f64; 2]")]
pub struct PointPx([f64; 2]);

impl TryFrom<[f64; 2]> for PointPx {
    type Error = ContractError;

    fn try_from([x, y]: [f64; 2]) -> Result<Self, Self::Error> {
        if !x.is_finite() || !y.is_finite() {
            return Err(ContractError::FieldValueMismatch("polygon_px"));
        }
        Ok(Self([x, y]))
    }
}

impl From<PointPx> for [f64; 2] {
    fn from(value: PointPx) -> Self {
        value.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "[f64; 9]", into = "[f64; 9]")]
pub struct AffineMatrix([f64; 9]);

impl AffineMatrix {
    pub fn new(values: [f64; 9]) -> Result<Self, ContractError> {
        if !values.iter().all(|value| value.is_finite()) {
            return Err(ContractError::FieldValueMismatch("source_to_canonical_3x3"));
        }
        Ok(Self(values))
    }
}

impl TryFrom<[f64; 9]> for AffineMatrix {
    type Error = ContractError;

    fn try_from(values: [f64; 9]) -> Result<Self, Self::Error> {
        Self::new(values)
    }
}

impl From<AffineMatrix> for [f64; 9] {
    fn from(value: AffineMatrix) -> Self {
        value.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoordinateSpace {
    SourceRaw,
    CanonicalOriented,
    DisplayPreview,
    Exported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputDimensions {
    pub width: NonZeroU32,
    pub height: NonZeroU32,
}

impl OutputDimensions {
    pub fn new(width: u32, height: u32) -> Result<Self, ContractError> {
        Ok(Self {
            width: NonZeroU32::new(width)
                .ok_or(ContractError::EmptyField("output_dimensions_px"))?,
            height: NonZeroU32::new(height)
                .ok_or(ContractError::EmptyField("output_dimensions_px"))?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrontRegion {
    pub capture_id: RecordId,
    pub capture_sha256: Sha256Digest,
    pub coordinate_space: CoordinateSpace,
    pub polygon_px: Vec<PointPx>,
    pub rotation_deg: f64,
    pub source_to_canonical_3x3: AffineMatrix,
    pub retained_border_intent: RetainedBorderIntent,
    pub output_dimensions_px: Option<OutputDimensions>,
}

impl FrontRegion {
    pub fn validate(&self) -> Result<(), ContractError> {
        if self.polygon_px.len() < 4 {
            return Err(ContractError::FieldValueMismatch("polygon_px"));
        }
        if !self.rotation_deg.is_finite() {
            return Err(ContractError::FieldValueMismatch("rotation_deg"));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CandidateAlternative {
    pub capture_id: RecordId,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackAssociation {
    pub status: BackStatus,
    pub capture_id: Option<RecordId>,
    pub capture_sha256: Option<Sha256Digest>,
    pub polygon_px: Option<Vec<PointPx>>,
    pub rotation_deg: Option<f64>,
    pub pair_confidence: Option<f64>,
    pub flip_model_used: FlipModel,
    pub blank_back_detected: bool,
    pub candidate_alternatives: Vec<CandidateAlternative>,
}

impl BackAssociation {
    fn validate_for(&self, kind: ItemKind) -> Result<(), ContractError> {
        if self.blank_back_detected != (self.status == BackStatus::PairedBlank) {
            return Err(ContractError::FieldValueMismatch("blank_back_detected"));
        }
        if self.capture_id.is_some() != self.capture_sha256.is_some() {
            return Err(ContractError::FieldValueMismatch("capture_sha256"));
        }
        let paired = matches!(
            self.status,
            BackStatus::PairedAuto | BackStatus::PairedConfirmed | BackStatus::PairedBlank
        );
        let coherent = match kind {
            ItemKind::OrphanBack => {
                matches!(self.status, BackStatus::Unmatched | BackStatus::Ambiguous)
                    && self.capture_id.is_some()
            }
            _ => paired == self.capture_id.is_some(),
        };
        if !coherent {
            return Err(ContractError::FieldValueMismatch("capture_id"));
        }
        if self
            .polygon_px
            .as_ref()
            .is_some_and(|polygon| polygon.len() < 4)
        {
            return Err(ContractError::FieldValueMismatch(
                "back_association.polygon_px",
            ));
        }
        if self.rotation_deg.is_some_and(|value| !value.is_finite()) {
            return Err(ContractError::FieldValueMismatch(
                "back_association.rotation_deg",
            ));
        }
        match self.pair_confidence {
            Some(confidence) if !(0.0..=1.0).contains(&confidence) => {
                return Err(ContractError::FieldValueMismatch("pair_confidence"));
            }
            _ => {}
        }
        if self.capture_id.is_none()
            && (self.polygon_px.is_some()
                || self.rotation_deg.is_some()
                || self.pair_confidence.is_some())
        {
            return Err(ContractError::FieldValueMismatch("capture_id"));
        }
        for alternative in &self.candidate_alternatives {
            require_text(&alternative.reason, "candidate_alternatives.reason")?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemGeometryRecord {
    pub schema_version: Contract,
    pub id: RecordId,
    pub revision: Revision,
    pub producer_version: ProducerVersion,
    pub logical_item_id: LogicalItemId,
    pub item_kind: ItemKind,
    pub sequence_index: u32,
    pub front_region: Option<FrontRegion>,
    pub back_association: BackAssociation,
    pub review_state: ReviewState,
}

impl ItemGeometryRecord {
    pub const SCHEMA: Contract = Contract::ItemGeometryV1;

    pub fn validate(&self) -> Result<(), ContractError> {
        self.schema_version.ensure(Self::SCHEMA)?;
        self.back_association.validate_for(self.item_kind)?;
        match (&self.item_kind, &self.front_region) {
            (ItemKind::OrphanBack, None) => Ok(()),
            (ItemKind::OrphanBack, Some(_)) => Err(ContractError::FieldValueMismatch("item_kind")),
            (_, Some(region)) => region.validate(),
            (_, None) => Err(ContractError::FieldValueMismatch("front_region")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn corners() -> Vec<PointPx> {
        [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]
            .into_iter()
            .map(PointPx::try_from)
            .collect::<Result<Vec<_>, _>>()
            .expect("corners")
    }

    fn front() -> FrontRegion {
        FrontRegion {
            capture_id: RecordId::new("cap_unit").expect("id"),
            capture_sha256: Sha256Digest::from_hex(&"1".repeat(64)).expect("digest"),
            coordinate_space: CoordinateSpace::SourceRaw,
            polygon_px: corners(),
            rotation_deg: 0.0,
            source_to_canonical_3x3: AffineMatrix::new([
                1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0,
            ])
            .expect("matrix"),
            retained_border_intent: RetainedBorderIntent::TightContent,
            output_dimensions_px: None,
        }
    }

    fn association(status: &str) -> BackAssociation {
        serde_json::from_value(serde_json::json!({
            "status": status,
            "capture_id": null,
            "capture_sha256": null,
            "polygon_px": null,
            "rotation_deg": null,
            "pair_confidence": null,
            "flip_model_used": "none",
            "blank_back_detected": false,
            "candidate_alternatives": [],
        }))
        .expect("association")
    }

    fn captured(status: &str) -> BackAssociation {
        let mut back = association(status);
        back.capture_id = Some(RecordId::new("cap_back_orphan").expect("id"));
        back.capture_sha256 = Some(Sha256Digest::from_hex(&"2".repeat(64)).expect("digest"));
        back
    }

    fn orphan(item_kind: ItemKind, back: BackAssociation) -> ItemGeometryRecord {
        ItemGeometryRecord {
            schema_version: ItemGeometryRecord::SCHEMA,
            id: RecordId::new("geom_unit").expect("id"),
            revision: Revision::new(1).expect("revision"),
            producer_version: ProducerVersion::new("test/1").expect("producer"),
            logical_item_id: LogicalItemId::new("item_unit").expect("item"),
            item_kind,
            sequence_index: 1,
            front_region: None,
            back_association: back,
            review_state: ReviewState::Confirmed,
        }
    }

    #[test]
    fn non_finite_geometry_can_never_deserialize() {
        assert!(
            serde_json::from_str::<PointPx>(
                &serde_json::to_string(&[f64::INFINITY, 1.0]).expect("json")
            )
            .is_err()
        );
        let mut matrix = [0.0; 9];
        matrix[4] = f64::NAN;
        assert!(
            serde_json::from_str::<AffineMatrix>(&serde_json::to_string(&matrix).expect("json"))
                .is_err()
        );
        assert_eq!(
            PointPx::try_from([f64::NAN, 4.0]),
            Err(ContractError::FieldValueMismatch("polygon_px"))
        );
    }

    #[test]
    fn non_finite_front_rotation_names_rotation_deg() {
        let mut region = front();
        region.rotation_deg = f64::NAN;
        assert_eq!(
            region.validate(),
            Err(ContractError::FieldValueMismatch("rotation_deg"))
        );
    }

    #[test]
    fn blank_back_detection_must_agree_with_pairing_status() {
        let blank = serde_json::json!({
            "status": "paired_blank",
            "capture_id": "cap_back_01",
            "capture_sha256": format!("sha256:{}", "2".repeat(64)),
            "polygon_px": null,
            "rotation_deg": null,
            "pair_confidence": null,
            "flip_model_used": "none",
            "blank_back_detected": true,
            "candidate_alternatives": [],
        });
        let paired: BackAssociation = serde_json::from_value(blank.clone()).expect("paired blank");
        assert_eq!(paired.validate_for(ItemKind::Print), Ok(()));
        let mut inconsistent = blank;
        inconsistent["blank_back_detected"] = serde_json::Value::Bool(false);
        let undetected: BackAssociation =
            serde_json::from_value(inconsistent).expect("undetected blank");
        assert_eq!(
            undetected.validate_for(ItemKind::Print),
            Err(ContractError::FieldValueMismatch("blank_back_detected"))
        );
    }

    #[test]
    fn capture_id_presence_must_agree_with_pairing_status() {
        let paired = serde_json::json!({
            "status": "paired_confirmed",
            "capture_id": "cap_back_01",
            "capture_sha256": format!("sha256:{}", "2".repeat(64)),
            "polygon_px": null,
            "rotation_deg": null,
            "pair_confidence": null,
            "flip_model_used": "manual",
            "blank_back_detected": false,
            "candidate_alternatives": [],
        });
        let valid: BackAssociation = serde_json::from_value(paired.clone()).expect("paired");
        assert_eq!(valid.validate_for(ItemKind::Print), Ok(()));

        let mut unpaired = paired.clone();
        unpaired["status"] = serde_json::json!("unmatched");
        let unpaired: BackAssociation = serde_json::from_value(unpaired).expect("unmatched");
        assert_eq!(
            unpaired.validate_for(ItemKind::Print),
            Err(ContractError::FieldValueMismatch("capture_id"))
        );

        let mut missing = paired;
        missing["capture_id"] = serde_json::Value::Null;
        missing["capture_sha256"] = serde_json::Value::Null;
        let missing: BackAssociation = serde_json::from_value(missing).expect("missing");
        assert_eq!(
            missing.validate_for(ItemKind::Print),
            Err(ContractError::FieldValueMismatch("capture_id"))
        );
    }

    #[test]
    fn zero_output_dimensions_are_rejected() {
        assert_eq!(
            OutputDimensions::new(0, 10),
            Err(ContractError::EmptyField("output_dimensions_px"))
        );
    }

    #[test]
    fn an_unpaired_back_can_never_carry_back_geometry() {
        for mutate in [
            (|back: &mut BackAssociation| back.polygon_px = Some(corners()))
                as fn(&mut BackAssociation),
            |back: &mut BackAssociation| back.rotation_deg = Some(1.0),
            |back: &mut BackAssociation| back.pair_confidence = Some(0.5),
        ] {
            let mut back = association("none_captured");
            mutate(&mut back);
            assert_eq!(
                back.validate_for(ItemKind::Print),
                Err(ContractError::FieldValueMismatch("capture_id"))
            );
        }
    }

    #[test]
    fn a_candidate_alternative_must_carry_a_reason() {
        for reason in ["", "  "] {
            let mut back = captured("paired_confirmed");
            back.candidate_alternatives = vec![CandidateAlternative {
                capture_id: RecordId::new("cap_alt").expect("id"),
                reason: reason.to_owned(),
            }];
            assert_eq!(
                back.validate_for(ItemKind::Print),
                Err(ContractError::EmptyField("candidate_alternatives.reason")),
                "{reason:?}"
            );
        }
    }

    #[test]
    fn a_back_polygon_can_never_have_fewer_than_four_corners() {
        let mut back = captured("paired_confirmed");
        back.polygon_px = Some(corners().into_iter().take(3).collect());
        assert_eq!(
            back.validate_for(ItemKind::Print),
            Err(ContractError::FieldValueMismatch(
                "back_association.polygon_px"
            ))
        );
        back.polygon_px = Some(corners());
        assert_eq!(back.validate_for(ItemKind::Print), Ok(()));
    }

    #[test]
    fn an_orphan_back_can_never_carry_a_front_or_an_uncaptured_status() {
        for status in ["unmatched", "ambiguous"] {
            assert_eq!(
                orphan(ItemKind::OrphanBack, captured(status)).validate(),
                Ok(()),
                "{status}"
            );
        }
        assert_eq!(
            orphan(ItemKind::OrphanBack, association("none_captured")).validate(),
            Err(ContractError::FieldValueMismatch("capture_id"))
        );
        assert_eq!(
            orphan(ItemKind::OrphanBack, association("unmatched")).validate(),
            Err(ContractError::FieldValueMismatch("capture_id"))
        );
        for status in ["paired_auto", "paired_confirmed"] {
            assert_eq!(
                orphan(ItemKind::OrphanBack, captured(status)).validate(),
                Err(ContractError::FieldValueMismatch("capture_id")),
                "{status}"
            );
        }
        let mut with_front = orphan(ItemKind::OrphanBack, captured("unmatched"));
        with_front.front_region = Some(front());
        assert_eq!(
            with_front.validate(),
            Err(ContractError::FieldValueMismatch("item_kind"))
        );
    }

    #[test]
    fn a_non_orphan_item_must_pair_exactly_when_it_has_a_capture() {
        let mut unpaired = orphan(ItemKind::Print, captured("unmatched"));
        unpaired.front_region = Some(front());
        assert_eq!(
            unpaired.validate(),
            Err(ContractError::FieldValueMismatch("capture_id"))
        );
        unpaired.back_association = captured("paired_confirmed");
        assert_eq!(unpaired.validate(), Ok(()));
    }
}

use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;

use crate::{
    Contract, ContractError, LogicalItemId, ProducerVersion, RecordId, Revision, Sha256Digest,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    Print,
    FilmFrame,
    Slide,
    OrphanBack,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum PreservedInArchive {
    #[default]
    True,
}

impl Serialize for PreservedInArchive {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bool(true)
    }
}

impl<'de> Deserialize<'de> for PreservedInArchive {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match bool::deserialize(deserializer)? {
            true => Ok(Self::True),
            false => Err(serde::de::Error::custom(
                "preserved_in_archive must be true",
            )),
        }
    }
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

impl PointPx {
    pub fn from_pair([x, y]: [f64; 2]) -> Result<Self, ContractError> {
        if !x.is_finite() || !y.is_finite() {
            return Err(ContractError::FieldValueMismatch("polygon_px"));
        }
        Ok(Self([x, y]))
    }
}

impl TryFrom<[f64; 2]> for PointPx {
    type Error = ContractError;

    fn try_from(value: [f64; 2]) -> Result<Self, Self::Error> {
        Self::from_pair(value)
    }
}

impl From<PointPx> for [f64; 2] {
    fn from(value: PointPx) -> Self {
        value.0
    }
}

pub fn polygon(points: [[f64; 2]; 4]) -> Result<Vec<PointPx>, ContractError> {
    points.into_iter().map(PointPx::from_pair).collect()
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

    pub const fn values(self) -> [f64; 9] {
        self.0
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
        if self.polygon_px.len() < 4 || !self.rotation_deg.is_finite() {
            return Err(ContractError::FieldValueMismatch("polygon_px"));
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
    pub preserved_in_archive: PreservedInArchive,
    pub candidate_alternatives: Vec<CandidateAlternative>,
}

impl BackAssociation {
    pub fn validate(&self) -> Result<(), ContractError> {
        self.validate_for(ItemKind::Print)
    }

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
                Err(ContractError::FieldValueMismatch("pair_confidence"))
            }
            _ => Ok(()),
        }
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

    #[test]
    fn non_finite_geometry_can_never_deserialize() {
        assert!(
            serde_json::from_str::<PointPx>(&serde_json::to_string(&[f64::INFINITY, 1.0]).unwrap())
                .is_err()
        );
        let mut matrix = [0.0; 9];
        matrix[4] = f64::NAN;
        assert!(
            serde_json::from_str::<AffineMatrix>(&serde_json::to_string(&matrix).unwrap()).is_err()
        );
        let mut points = [[0.0, 0.0]; 4];
        points[2] = [f64::NAN, 4.0];
        assert_eq!(
            polygon(points),
            Err(ContractError::FieldValueMismatch("polygon_px"))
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
            "preserved_in_archive": true,
            "candidate_alternatives": [],
        });
        let paired: BackAssociation = serde_json::from_value(blank.clone()).expect("paired blank");
        assert_eq!(paired.validate(), Ok(()));
        let mut inconsistent = blank;
        inconsistent["blank_back_detected"] = serde_json::Value::Bool(false);
        let undetected: BackAssociation =
            serde_json::from_value(inconsistent).expect("undetected blank");
        assert_eq!(
            undetected.validate(),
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
            "preserved_in_archive": true,
            "candidate_alternatives": [],
        });
        let valid: BackAssociation = serde_json::from_value(paired.clone()).expect("paired");
        assert_eq!(valid.validate(), Ok(()));

        let mut unpaired = paired.clone();
        unpaired["status"] = serde_json::json!("unmatched");
        let unpaired: BackAssociation = serde_json::from_value(unpaired).expect("unmatched");
        assert_eq!(
            unpaired.validate(),
            Err(ContractError::FieldValueMismatch("capture_id"))
        );

        let mut missing = paired;
        missing["capture_id"] = serde_json::Value::Null;
        missing["capture_sha256"] = serde_json::Value::Null;
        let missing: BackAssociation = serde_json::from_value(missing).expect("missing");
        assert_eq!(
            missing.validate(),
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
            "preserved_in_archive": true,
            "candidate_alternatives": [],
        }))
        .expect("association")
    }

    fn captured(status: &str) -> BackAssociation {
        let mut back = association(status);
        back.capture_id = Some(RecordId::new("cap_back_orphan").unwrap());
        back.capture_sha256 = Some(Sha256Digest::from_hex(&"2".repeat(64)).unwrap());
        back
    }

    fn orphan(item_kind: ItemKind, back: BackAssociation) -> ItemGeometryRecord {
        ItemGeometryRecord {
            schema_version: ItemGeometryRecord::SCHEMA,
            id: RecordId::new("geom_unit").unwrap(),
            revision: Revision::new(1).unwrap(),
            producer_version: ProducerVersion::new("test/1").unwrap(),
            logical_item_id: LogicalItemId::new("item_unit").unwrap(),
            item_kind,
            sequence_index: 1,
            front_region: None,
            back_association: back,
            review_state: ReviewState::Confirmed,
        }
    }

    #[test]
    fn a_back_polygon_can_never_have_fewer_than_four_corners() {
        let mut back = association("unmatched");
        back.polygon_px = Some(vec![
            PointPx::from_pair([0.0, 0.0]).unwrap(),
            PointPx::from_pair([1.0, 0.0]).unwrap(),
            PointPx::from_pair([1.0, 1.0]).unwrap(),
        ]);
        assert_eq!(
            back.validate(),
            Err(ContractError::FieldValueMismatch(
                "back_association.polygon_px"
            ))
        );
        back.polygon_px = Some(polygon([[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]).unwrap());
        assert_eq!(back.validate(), Ok(()));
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
        with_front.front_region = Some(FrontRegion {
            capture_id: RecordId::new("cap_unit").unwrap(),
            capture_sha256: Sha256Digest::from_hex(&"1".repeat(64)).unwrap(),
            coordinate_space: CoordinateSpace::SourceRaw,
            polygon_px: polygon([[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]).unwrap(),
            rotation_deg: 0.0,
            source_to_canonical_3x3: AffineMatrix::new([
                1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0,
            ])
            .unwrap(),
            retained_border_intent: RetainedBorderIntent::TightContent,
            output_dimensions_px: None,
        });
        assert_eq!(
            with_front.validate(),
            Err(ContractError::FieldValueMismatch("item_kind"))
        );
    }

    #[test]
    fn a_non_orphan_item_must_pair_exactly_when_it_has_a_capture() {
        let mut unpaired = orphan(ItemKind::Print, captured("unmatched"));
        unpaired.front_region = Some(FrontRegion {
            capture_id: RecordId::new("cap_unit").unwrap(),
            capture_sha256: Sha256Digest::from_hex(&"1".repeat(64)).unwrap(),
            coordinate_space: CoordinateSpace::SourceRaw,
            polygon_px: polygon([[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]).unwrap(),
            rotation_deg: 0.0,
            source_to_canonical_3x3: AffineMatrix::new([
                1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0,
            ])
            .unwrap(),
            retained_border_intent: RetainedBorderIntent::TightContent,
            output_dimensions_px: None,
        });
        assert_eq!(
            unpaired.validate(),
            Err(ContractError::FieldValueMismatch("capture_id"))
        );
        unpaired.back_association = captured("paired_confirmed");
        assert_eq!(unpaired.validate(), Ok(()));
    }
}

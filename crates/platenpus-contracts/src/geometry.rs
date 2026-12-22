use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;

use crate::{
    Contract, ContractError, Field, Finite, LogicalItemId, NonBlankText, ProducerVersion, RecordId,
    Revision, Sha256Digest, UnitInterval,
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

impl BackStatus {
    pub const fn pairs_a_front(self) -> bool {
        matches!(
            self,
            Self::PairedAuto | Self::PairedConfirmed | Self::PairedBlank
        )
    }

    pub const fn is_blank(self) -> bool {
        matches!(self, Self::PairedBlank)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "cli", derive(clap::ValueEnum))]
#[cfg_attr(feature = "cli", value(rename_all = "snake_case"))]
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
            return Err(ContractError::FieldValueMismatch(Field::PolygonPx));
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
#[serde(try_from = "[f64; 4]", into = "[f64; 4]")]
pub struct RectF64([f64; 4]);

impl RectF64 {
    pub fn new([x0, y0, x1, y1]: [f64; 4]) -> Result<Self, ContractError> {
        let finite = [x0, y0, x1, y1].iter().all(|value| value.is_finite());
        if !finite || x1 <= x0 || y1 <= y0 {
            return Err(ContractError::FieldValueMismatch(Field::RectPx));
        }
        Ok(Self([x0, y0, x1, y1]))
    }
}

impl TryFrom<[f64; 4]> for RectF64 {
    type Error = ContractError;

    fn try_from(values: [f64; 4]) -> Result<Self, Self::Error> {
        Self::new(values)
    }
}

impl From<RectF64> for [f64; 4] {
    fn from(value: RectF64) -> Self {
        value.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "[u32; 4]", into = "[u32; 4]")]
pub struct BoundsPx([u32; 4]);

impl BoundsPx {
    pub fn new([x0, y0, x1, y1]: [u32; 4]) -> Result<Self, ContractError> {
        if x1 <= x0 || y1 <= y0 {
            return Err(ContractError::FieldValueMismatch(
                Field::UserProtectedRegionsPx,
            ));
        }
        Ok(Self([x0, y0, x1, y1]))
    }
}

impl TryFrom<[u32; 4]> for BoundsPx {
    type Error = ContractError;

    fn try_from(values: [u32; 4]) -> Result<Self, Self::Error> {
        Self::new(values)
    }
}

impl From<BoundsPx> for [u32; 4] {
    fn from(value: BoundsPx) -> Self {
        value.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "[f64; 9]", into = "[f64; 9]")]
pub struct Matrix3x3([f64; 9]);

impl Matrix3x3 {
    pub fn new(values: [f64; 9]) -> Result<Self, ContractError> {
        if !values.iter().all(|value| value.is_finite()) {
            return Err(ContractError::FieldValueMismatch(Field::Matrix3x3));
        }
        Ok(Self(values))
    }
}

impl TryFrom<[f64; 9]> for Matrix3x3 {
    type Error = ContractError;

    fn try_from(values: [f64; 9]) -> Result<Self, Self::Error> {
        Self::new(values)
    }
}

impl From<Matrix3x3> for [f64; 9] {
    fn from(value: Matrix3x3) -> Self {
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
                .ok_or(ContractError::EmptyField(Field::OutputDimensionsPx))?,
            height: NonZeroU32::new(height)
                .ok_or(ContractError::EmptyField(Field::OutputDimensionsPx))?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CaptureDigestRef {
    pub capture_id: RecordId,
    pub sha256: Sha256Digest,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrontRegion {
    pub capture: CaptureDigestRef,
    pub coordinate_space: CoordinateSpace,
    pub polygon_px: Vec<PointPx>,
    pub rotation_deg: Finite,
    pub source_to_canonical_3x3: Matrix3x3,
    pub retained_border_intent: RetainedBorderIntent,
    pub output_dimensions_px: Option<OutputDimensions>,
}

impl FrontRegion {
    pub fn validate(&self) -> Result<(), ContractError> {
        if self.polygon_px.len() < 4 {
            return Err(ContractError::FieldValueMismatch(Field::PolygonPx));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CandidateAlternative {
    pub capture_id: RecordId,
    pub reason: NonBlankText,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub back_region_index: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub polygon_px: Option<Vec<PointPx>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackAssociation {
    pub status: BackStatus,
    pub capture: Option<CaptureDigestRef>,
    pub polygon_px: Option<Vec<PointPx>>,
    pub rotation_deg: Option<Finite>,
    pub pair_confidence: Option<UnitInterval>,
    pub flip_model_used: FlipModel,
    pub candidate_alternatives: Vec<CandidateAlternative>,
}

impl BackAssociation {
    pub const fn none_captured() -> Self {
        Self {
            status: BackStatus::NoneCaptured,
            capture: None,
            polygon_px: None,
            rotation_deg: None,
            pair_confidence: None,
            flip_model_used: FlipModel::None,
            candidate_alternatives: Vec::new(),
        }
    }

    fn validate_for(&self, kind: ItemKind, superseding: bool) -> Result<(), ContractError> {
        let coherent = match kind {
            ItemKind::OrphanBack if superseding && self == &Self::none_captured() => true,
            ItemKind::OrphanBack => {
                matches!(self.status, BackStatus::Unmatched | BackStatus::Ambiguous)
                    && self.capture.is_some()
            }
            _ => self.status.pairs_a_front() == self.capture.is_some(),
        };
        if !coherent {
            return Err(ContractError::FieldValueMismatch(Field::CaptureId));
        }
        if self
            .polygon_px
            .as_ref()
            .is_some_and(|polygon| polygon.len() < 4)
        {
            return Err(ContractError::FieldValueMismatch(
                Field::BackAssociationPolygonPx,
            ));
        }
        if self.capture.is_none()
            && (self.polygon_px.is_some()
                || self.rotation_deg.is_some()
                || self.pair_confidence.is_some())
        {
            return Err(ContractError::FieldValueMismatch(Field::CaptureId));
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supersedes: Option<RecordId>,
    pub front_region: Option<FrontRegion>,
    pub back_association: BackAssociation,
    pub review_state: ReviewState,
}

impl ItemGeometryRecord {
    pub const SCHEMA: Contract = Contract::ItemGeometryV1;

    pub fn validate(&self) -> Result<(), ContractError> {
        self.schema_version.ensure(Self::SCHEMA)?;
        if self.supersedes.is_some() && self.revision == Revision::FIRST {
            return Err(ContractError::FieldValueMismatch(Field::SupersededRevision));
        }
        self.back_association
            .validate_for(self.item_kind, self.supersedes.is_some())?;
        match (&self.item_kind, &self.front_region) {
            (ItemKind::OrphanBack, None) => Ok(()),
            (ItemKind::OrphanBack, Some(_)) => {
                Err(ContractError::FieldValueMismatch(Field::ItemKind))
            }
            (_, Some(region)) => region.validate(),
            (_, None) => Err(ContractError::FieldValueMismatch(Field::FrontRegion)),
        }
    }

    pub fn is_self_paired(&self) -> bool {
        self.front_region
            .as_ref()
            .zip(self.back_association.capture.as_ref())
            .is_some_and(|(front, back)| front.capture.capture_id == back.capture_id)
    }

    pub fn confirmed_back_capture(&self) -> Option<&CaptureDigestRef> {
        self.back_association.capture.as_ref().filter(|_| {
            !self.is_self_paired()
                && self.review_state != ReviewState::Suggested
                && self.back_association.status.pairs_a_front()
        })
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

    fn digest(seed: &str) -> Sha256Digest {
        Sha256Digest::from_hex(&seed.repeat(64)).expect("digest")
    }

    fn capture_ref(id: &str, seed: &str) -> CaptureDigestRef {
        CaptureDigestRef {
            capture_id: RecordId::new(id).expect("id"),
            sha256: digest(seed),
        }
    }

    fn front() -> FrontRegion {
        FrontRegion {
            capture: capture_ref("cap_unit", "1"),
            coordinate_space: CoordinateSpace::SourceRaw,
            polygon_px: corners(),
            rotation_deg: Finite::new(0.0).expect("rotation"),
            source_to_canonical_3x3: Matrix3x3::new([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0])
                .expect("matrix"),
            retained_border_intent: RetainedBorderIntent::TightContent,
            output_dimensions_px: None,
        }
    }

    fn association(status: BackStatus) -> BackAssociation {
        BackAssociation {
            status,
            capture: None,
            polygon_px: None,
            rotation_deg: None,
            pair_confidence: None,
            flip_model_used: FlipModel::None,
            candidate_alternatives: Vec::new(),
        }
    }

    fn captured(status: BackStatus) -> BackAssociation {
        BackAssociation {
            capture: Some(capture_ref("cap_back_orphan", "2")),
            ..association(status)
        }
    }

    fn item(kind: ItemKind, back: BackAssociation) -> ItemGeometryRecord {
        ItemGeometryRecord {
            schema_version: ItemGeometryRecord::SCHEMA,
            id: RecordId::new("geom_unit").expect("id"),
            revision: Revision::new(1).expect("revision"),
            producer_version: ProducerVersion::new("test/1").expect("producer"),
            logical_item_id: LogicalItemId::new("item_unit").expect("item"),
            item_kind: kind,
            sequence_index: 1,
            supersedes: None,
            front_region: None,
            back_association: back,
            review_state: ReviewState::Confirmed,
        }
    }

    #[test]
    fn blank_back_detection_is_derived_from_the_pairing_status() {
        assert!(association(BackStatus::PairedBlank).status.is_blank());
        assert!(!association(BackStatus::PairedConfirmed).status.is_blank());
        assert!(!association(BackStatus::NoneCaptured).status.is_blank());
    }

    #[test]
    fn zero_output_dimensions_are_rejected() {
        assert_eq!(
            OutputDimensions::new(0, 10),
            Err(ContractError::EmptyField(Field::OutputDimensionsPx))
        );
    }

    #[test]
    fn legacy_self_paired_geometries_validate_but_never_confirm_a_back() {
        let mut record = item(ItemKind::Print, association(BackStatus::PairedConfirmed));
        record.front_region = Some(front());
        record.back_association.capture = Some(capture_ref("cap_unit", "2"));
        assert_eq!(record.validate(), Ok(()));
        assert!(record.is_self_paired());
        for review_state in [ReviewState::Confirmed, ReviewState::UserAdjusted] {
            for status in [BackStatus::PairedConfirmed, BackStatus::PairedBlank] {
                record.review_state = review_state;
                record.back_association = captured(status);
                record.back_association.capture = Some(capture_ref("cap_unit", "2"));
                assert!(record.is_self_paired());
                assert!(record.confirmed_back_capture().is_none());
            }
        }
        record.review_state = ReviewState::Suggested;
        record.back_association = captured(BackStatus::PairedAuto);
        record.back_association.capture = Some(capture_ref("cap_unit", "2"));
        assert!(record.is_self_paired());
        assert!(record.confirmed_back_capture().is_none());
        record.review_state = ReviewState::Confirmed;
        record.back_association = captured(BackStatus::PairedBlank);
        record.back_association.capture = Some(capture_ref("cap_other", "2"));
        assert_eq!(record.validate(), Ok(()));
        assert!(!record.is_self_paired());
        assert_eq!(
            record.confirmed_back_capture().map(|back| &back.capture_id),
            Some(&RecordId::new("cap_other").expect("id"))
        );
    }

    #[test]
    fn only_reviewed_paired_backs_are_confirmed_back_captures() {
        let mut record = item(ItemKind::Print, captured(BackStatus::PairedAuto));
        record.front_region = Some(front());
        record.review_state = ReviewState::Suggested;
        assert!(record.confirmed_back_capture().is_none());
        record.review_state = ReviewState::Confirmed;
        assert_eq!(
            record.confirmed_back_capture().map(|back| &back.capture_id),
            Some(&RecordId::new("cap_back_orphan").expect("id"))
        );
        record.review_state = ReviewState::UserAdjusted;
        assert!(record.confirmed_back_capture().is_some());
        record.back_association = association(BackStatus::Ambiguous);
        record.back_association.capture = Some(capture_ref("cap_back_orphan", "2"));
        assert!(record.confirmed_back_capture().is_none());
        record.back_association = captured(BackStatus::PairedBlank);
        assert!(record.confirmed_back_capture().is_some());
    }

    #[test]
    fn an_orphan_back_can_never_carry_a_front_or_an_uncaptured_status() {
        for status in [BackStatus::Unmatched, BackStatus::Ambiguous] {
            assert_eq!(
                item(ItemKind::OrphanBack, captured(status)).validate(),
                Ok(()),
                "{status:?}"
            );
        }
        for back in [
            association(BackStatus::NoneCaptured),
            association(BackStatus::Unmatched),
        ] {
            assert_eq!(
                item(ItemKind::OrphanBack, back).validate(),
                Err(ContractError::FieldValueMismatch(Field::CaptureId))
            );
        }
        for status in [BackStatus::PairedAuto, BackStatus::PairedConfirmed] {
            assert_eq!(
                item(ItemKind::OrphanBack, captured(status)).validate(),
                Err(ContractError::FieldValueMismatch(Field::CaptureId)),
                "{status:?}"
            );
        }
        let mut with_front = item(ItemKind::OrphanBack, captured(BackStatus::Unmatched));
        with_front.front_region = Some(front());
        assert_eq!(
            with_front.validate(),
            Err(ContractError::FieldValueMismatch(Field::ItemKind))
        );
    }
}

use serde::{Deserialize, Serialize};

use crate::{
    Contract, ContractError, LogicalItemId, ProducerVersion, RecordId, Revision, SchemaVersion,
    Sha256Digest,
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

impl PreservedInArchive {
    pub const fn is_preserved(self) -> bool {
        true
    }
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
pub struct PointPx {
    pub x: f64,
    pub y: f64,
}

impl PointPx {
    pub fn new(x: f64, y: f64) -> Result<Self, ContractError> {
        if !x.is_finite() || !y.is_finite() {
            return Err(ContractError::EmptyField("polygon_px"));
        }
        Ok(Self { x, y })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AffineMatrix([f64; 9]);

impl AffineMatrix {
    pub fn new(values: [f64; 9]) -> Result<Self, ContractError> {
        if !values.iter().all(|value| value.is_finite()) {
            return Err(ContractError::EmptyField("source_to_canonical_3x3"));
        }
        Ok(Self(values))
    }

    pub const fn values(self) -> [f64; 9] {
        self.0
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoordinateSpace {
    SourceRaw,
    CanonicalOriented,
    DisplayPreview,
    Exported,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputDimensions {
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CandidateAlternative {
    pub capture_id: RecordId,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
        if self.blank_back_detected && self.status != BackStatus::PairedBlank {
            return Err(ContractError::FieldValueMismatch("blank_back_detected"));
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
pub struct ItemGeometryRecord {
    pub schema_version: SchemaVersion,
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
        self.back_association.validate()?;
        match &self.front_region {
            Some(region) if region.polygon_px.len() < 4 => {
                Err(ContractError::FieldValueMismatch("polygon_px"))
            }
            None if self.item_kind != ItemKind::OrphanBack => {
                Err(ContractError::FieldValueMismatch("front_region"))
            }
            _ => Ok(()),
        }
    }
}

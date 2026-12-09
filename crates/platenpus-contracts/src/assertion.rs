use serde::{Deserialize, Serialize};

use crate::{
    Contract, ContractError, CoordinateSpace, EdtfDate, EdtfPrecision, LogicalItemId,
    ProducerVersion, RecordId, Revision, SchemaVersion,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubjectKind {
    Item,
    FaceRegion,
    InscriptionSpan,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldName {
    ExposureDateEdtf,
    LabProcessingDateEdtf,
    DepictedPlace,
    BackAddressText,
    CaptionText,
    PersonIdentity,
    FilmStockNote,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceSide {
    Front,
    Back,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssertedBy {
    User,
    VlmLocal,
    OcrLocal,
    FaceCluster,
    ExifOriginal,
    RuleInference,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssertionState {
    Suggested,
    Confirmed,
    Rejected,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct PersonId(String);

impl PersonId {
    pub fn new(value: impl Into<String>) -> Result<Self, ContractError> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err(ContractError::EmptyField("local_person_id"));
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for PersonId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for PersonId {
    type Error = ContractError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<PersonId> for String {
    fn from(value: PersonId) -> Self {
        value.0
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum AssertionValue {
    Date {
        edtf: EdtfDate,
        precision: EdtfPrecision,
        human_label: String,
    },
    Place {
        place_label: String,
        lat: f64,
        lon: f64,
        uncertainty_radius_m: f64,
        iptc_hierarchy: Vec<String>,
    },
    Person {
        local_person_id: PersonId,
        display_name: String,
        box_px: [f64; 4],
        coordinate_space: CoordinateSpace,
    },
    Text {
        text: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Evidence {
    pub side: EvidenceSide,
    pub capture_id: RecordId,
    pub literal_transcription: Option<String>,
    pub region_px: Option<[f64; 4]>,
    pub coordinate_space: CoordinateSpace,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Provenance {
    pub asserted_by: AssertedBy,
    pub model_id: Option<String>,
    pub confidence: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AssertionRecord {
    pub schema_version: SchemaVersion,
    pub id: RecordId,
    pub revision: Revision,
    pub producer_version: ProducerVersion,
    pub logical_item_id: LogicalItemId,
    pub subject_kind: SubjectKind,
    pub field_name: FieldName,
    pub value: AssertionValue,
    pub evidence: Option<Evidence>,
    pub provenance: Provenance,
    pub state: AssertionState,
    pub superseded_revision: Option<Revision>,
    pub conflicts_with_assertion_ids: Vec<RecordId>,
}

impl AssertionRecord {
    pub const SCHEMA: Contract = Contract::AssertionV1;

    pub fn validate(&self) -> Result<(), ContractError> {
        self.schema_version.ensure(Self::SCHEMA)?;
        if !(0.0..=1.0).contains(&self.provenance.confidence) {
            return Err(ContractError::FieldValueMismatch("confidence"));
        }
        self.field_name.accepts(&self.value)?;
        match (self.state, self.superseded_revision) {
            (AssertionState::Confirmed, None) => Ok(()),
            (AssertionState::Suggested, None) => Ok(()),
            (_, Some(previous)) if previous.get() < self.revision.get() => Ok(()),
            _ => Err(ContractError::FieldValueMismatch("superseded_revision")),
        }
    }
}

impl FieldName {
    pub const fn key(self) -> &'static str {
        match self {
            Self::ExposureDateEdtf => "exposure_date_edtf",
            Self::LabProcessingDateEdtf => "lab_processing_date_edtf",
            Self::DepictedPlace => "depicted_place",
            Self::BackAddressText => "back_address_text",
            Self::CaptionText => "caption_text",
            Self::PersonIdentity => "person_identity",
            Self::FilmStockNote => "film_stock_note",
        }
    }

    fn accepts(self, value: &AssertionValue) -> Result<(), ContractError> {
        let ok = match (self, value) {
            (
                Self::ExposureDateEdtf | Self::LabProcessingDateEdtf,
                AssertionValue::Date {
                    edtf, precision, ..
                },
            ) => edtf.precision() == *precision,
            (
                Self::DepictedPlace
                | Self::BackAddressText
                | Self::CaptionText
                | Self::FilmStockNote,
                AssertionValue::Text { text },
            ) => !text.trim().is_empty(),
            (Self::PersonIdentity, AssertionValue::Person { display_name, .. }) => {
                !display_name.trim().is_empty()
            }
            _ => false,
        };
        if ok {
            Ok(())
        } else {
            Err(ContractError::FieldValueMismatch("value"))
        }
    }
}

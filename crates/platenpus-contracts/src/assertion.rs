use serde::{Deserialize, Serialize};

use crate::{
    Contract, ContractError, CoordinateSpace, EdtfDate, Field, Latitude, LogicalItemId, Longitude,
    NonBlankText, NonNegativeFinite, PersonId, ProducerVersion, RecordId, RectF64, Revision,
    UnitInterval,
};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum AssertionSubject {
    Item {},
    FaceRegion { subject_key: RecordId },
}

impl AssertionSubject {
    pub const fn kind(&self) -> SubjectKind {
        match self {
            Self::Item {} => SubjectKind::Item,
            Self::FaceRegion { .. } => SubjectKind::FaceRegion,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubjectKind {
    Item,
    FaceRegion,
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

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct AssertionKey {
    pub logical_item_id: LogicalItemId,
    pub field_name: FieldName,
    pub subject: AssertionSubject,
}

impl AssertionKey {
    pub fn new(item: &LogicalItemId, field_name: FieldName, subject: &AssertionSubject) -> Self {
        Self {
            logical_item_id: item.clone(),
            field_name,
            subject: subject.clone(),
        }
    }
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum AssertionValue {
    Date {
        edtf: EdtfDate,
        human_label: NonBlankText,
    },
    Place {
        place_label: NonBlankText,
        lat: Latitude,
        lon: Longitude,
        uncertainty_radius_m: NonNegativeFinite,
        iptc_hierarchy: Vec<NonBlankText>,
    },
    Person {
        local_person_id: PersonId,
        display_name: NonBlankText,
        box_px: RectF64,
        coordinate_space: CoordinateSpace,
    },
    Text {
        text: LiteralText,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct LiteralText(String);

impl LiteralText {
    pub fn new(value: impl Into<String>) -> Result<Self, ContractError> {
        let value = value.into();
        if value.trim().is_empty() {
            return Err(ContractError::EmptyField(Field::Text));
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for LiteralText {
    type Error = ContractError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl std::str::FromStr for LiteralText {
    type Err = ContractError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::new(value)
    }
}

impl From<LiteralText> for String {
    fn from(value: LiteralText) -> Self {
        value.0
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    pub side: EvidenceSide,
    pub capture_id: RecordId,
    pub literal_transcription: Option<LiteralText>,
    pub region_px: Option<RectF64>,
    pub coordinate_space: CoordinateSpace,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provenance {
    pub asserted_by: AssertedBy,
    pub model_id: Option<NonBlankText>,
    pub confidence: UnitInterval,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssertionRecord {
    pub schema_version: Contract,
    pub id: RecordId,
    pub revision: Revision,
    pub producer_version: ProducerVersion,
    pub logical_item_id: LogicalItemId,
    pub subject: AssertionSubject,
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

    pub fn key(&self) -> AssertionKey {
        AssertionKey::new(&self.logical_item_id, self.field_name, &self.subject)
    }

    pub fn validate(&self) -> Result<(), ContractError> {
        self.schema_version.ensure(Self::SCHEMA)?;
        self.field_name.accepts(&self.value)?;
        if self.subject.kind() != self.field_name.subject_kind() {
            return Err(ContractError::FieldValueMismatch(Field::Subject));
        }
        match (self.state, self.superseded_revision) {
            (AssertionState::Confirmed | AssertionState::Suggested, None) => Ok(()),
            (_, Some(previous)) if previous.get() < self.revision.get() => Ok(()),
            _ => Err(ContractError::FieldValueMismatch(Field::SupersededRevision)),
        }
    }
}

impl FieldName {
    pub const fn subject_kind(self) -> SubjectKind {
        match self {
            Self::PersonIdentity => SubjectKind::FaceRegion,
            Self::ExposureDateEdtf
            | Self::LabProcessingDateEdtf
            | Self::DepictedPlace
            | Self::BackAddressText
            | Self::CaptionText
            | Self::FilmStockNote => SubjectKind::Item,
        }
    }

    fn accepts(self, value: &AssertionValue) -> Result<(), ContractError> {
        matches!(
            (self, value),
            (
                Self::ExposureDateEdtf | Self::LabProcessingDateEdtf,
                AssertionValue::Date { .. }
            ) | (Self::DepictedPlace, AssertionValue::Place { .. })
                | (
                    Self::BackAddressText | Self::CaptionText | Self::FilmStockNote,
                    AssertionValue::Text { .. }
                )
                | (Self::PersonIdentity, AssertionValue::Person { .. })
        )
        .then_some(())
        .ok_or(ContractError::FieldValueMismatch(Field::Value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(value: &str) -> NonBlankText {
        NonBlankText::new(value).expect("text")
    }

    fn subject(field_name: FieldName) -> AssertionSubject {
        match field_name.subject_kind() {
            SubjectKind::FaceRegion => AssertionSubject::FaceRegion {
                subject_key: RecordId::new("face_01").expect("id"),
            },
            SubjectKind::Item => AssertionSubject::Item {},
        }
    }

    fn record(field_name: FieldName, value: AssertionValue) -> AssertionRecord {
        AssertionRecord {
            schema_version: AssertionRecord::SCHEMA,
            id: RecordId::new("asrt").expect("id"),
            revision: Revision::new(1).expect("revision"),
            producer_version: ProducerVersion::new("test/1").expect("producer"),
            logical_item_id: LogicalItemId::new("item_P1").expect("item"),
            subject: subject(field_name),
            field_name,
            value,
            evidence: None,
            provenance: Provenance {
                asserted_by: AssertedBy::User,
                model_id: None,
                confidence: UnitInterval::new(1.0).expect("confidence"),
            },
            state: AssertionState::Confirmed,
            superseded_revision: None,
            conflicts_with_assertion_ids: Vec::new(),
        }
    }

    fn date() -> AssertionValue {
        AssertionValue::Date {
            edtf: EdtfDate::parse("1986-22").expect("edtf"),
            human_label: text("Summer 1986"),
        }
    }

    fn place(label: &str, lat: f64, lon: f64, radius: f64) -> AssertionValue {
        AssertionValue::Place {
            place_label: text(label),
            lat: Latitude::new(lat).expect("latitude"),
            lon: Longitude::new(lon).expect("longitude"),
            uncertainty_radius_m: NonNegativeFinite::new(radius).expect("radius"),
            iptc_hierarchy: vec![text("Turkey")],
        }
    }

    fn person() -> AssertionValue {
        AssertionValue::Person {
            local_person_id: PersonId::new("person_ali").expect("person"),
            display_name: text("Ali"),
            box_px: RectF64::new([10.0, 10.0, 20.0, 20.0]).expect("box"),
            coordinate_space: CoordinateSpace::CanonicalOriented,
        }
    }

    fn caption() -> AssertionValue {
        AssertionValue::Text {
            text: LiteralText::new("Summer").expect("caption"),
        }
    }

    #[test]
    fn every_assertion_variant_maps_to_exactly_one_field() {
        let cases = [
            (FieldName::ExposureDateEdtf, date()),
            (
                FieldName::DepictedPlace,
                place("Bodrum", 37.03, 27.43, 250.0),
            ),
            (FieldName::PersonIdentity, person()),
            (FieldName::CaptionText, caption()),
        ];
        for (field, value) in cases {
            let built = record(field, value.clone());
            assert_eq!(built.subject.kind(), field.subject_kind(), "{field:?}");
            assert_eq!(built.validate(), Ok(()), "{field:?}");
            for other in [
                caption(),
                date(),
                place("Bodrum", 37.03, 27.43, 250.0),
                person(),
            ] {
                if core::mem::discriminant(&other) == core::mem::discriminant(&value) {
                    continue;
                }
                assert_eq!(
                    record(field, other).validate(),
                    Err(ContractError::FieldValueMismatch(Field::Value)),
                    "{field:?} must reject a different value variant"
                );
            }
        }
        assert_eq!(
            record(FieldName::DepictedPlace, caption()).validate(),
            Err(ContractError::FieldValueMismatch(Field::Value))
        );
    }

    #[test]
    fn a_face_subject_can_never_deserialize_without_its_key() {
        assert!(serde_json::from_str::<AssertionSubject>(r#"{"kind":"face_region"}"#).is_err());
        assert_eq!(
            serde_json::from_str::<AssertionSubject>(r#"{"kind":"item"}"#).ok(),
            Some(AssertionSubject::Item {})
        );
    }

    #[test]
    fn date_values_carry_no_duplicate_precision() {
        let record = record(FieldName::ExposureDateEdtf, date());
        let value = serde_json::to_value(&record).expect("json")["value"].clone();
        assert_eq!(value["kind"], "date");
        assert!(value.get("precision").is_none());
        assert_eq!(
            serde_json::from_value::<AssertionValue>(value).expect("value"),
            record.value
        );
    }
}

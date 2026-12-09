use serde::{Deserialize, Serialize};

use crate::{
    Contract, ContractError, CoordinateSpace, EdtfDate, Field, LogicalItemId, NonBlankText,
    PersonId, ProducerVersion, RecordId, Revision,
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
        lat: f64,
        lon: f64,
        uncertainty_radius_m: f64,
        iptc_hierarchy: Vec<NonBlankText>,
    },
    Person {
        local_person_id: PersonId,
        display_name: NonBlankText,
        box_px: [f64; 4],
        coordinate_space: CoordinateSpace,
    },
    Text {
        text: NonBlankText,
    },
}

fn finite_lat(lat: f64) -> bool {
    lat.is_finite() && (-90.0..=90.0).contains(&lat)
}

fn finite_lon(lon: f64) -> bool {
    lon.is_finite() && (-180.0..=180.0).contains(&lon)
}

fn positive_rect([x0, y0, x1, y1]: [f64; 4]) -> bool {
    [x0, y0, x1, y1].iter().all(|value| value.is_finite()) && x1 > x0 && y1 > y0
}

fn valid_rect(rect: Option<[f64; 4]>) -> bool {
    rect.is_none_or(positive_rect)
}

fn valid_box_px(value: &AssertionValue) -> bool {
    match value {
        AssertionValue::Person { box_px, .. } => positive_rect(*box_px),
        AssertionValue::Date { .. }
        | AssertionValue::Place { .. }
        | AssertionValue::Text { .. } => true,
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    pub side: EvidenceSide,
    pub capture_id: RecordId,
    pub literal_transcription: Option<NonBlankText>,
    pub region_px: Option<[f64; 4]>,
    pub coordinate_space: CoordinateSpace,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provenance {
    pub asserted_by: AssertedBy,
    pub model_id: Option<NonBlankText>,
    pub confidence: f64,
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

    pub fn validate(&self) -> Result<(), ContractError> {
        self.schema_version.ensure(Self::SCHEMA)?;
        if !(0.0..=1.0).contains(&self.provenance.confidence) {
            return Err(ContractError::FieldValueMismatch(Field::Confidence));
        }
        self.field_name.accepts(&self.value)?;
        if !valid_box_px(&self.value) {
            return Err(ContractError::FieldValueMismatch(Field::BoxPx));
        }
        if self
            .evidence
            .as_ref()
            .is_some_and(|evidence| !valid_rect(evidence.region_px))
        {
            return Err(ContractError::FieldValueMismatch(Field::RegionPx));
        }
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
        let ok = match (self, value) {
            (Self::ExposureDateEdtf | Self::LabProcessingDateEdtf, AssertionValue::Date { .. }) => {
                true
            }
            (
                Self::DepictedPlace,
                AssertionValue::Place {
                    lat,
                    lon,
                    uncertainty_radius_m,
                    ..
                },
            ) => {
                finite_lat(*lat)
                    && finite_lon(*lon)
                    && uncertainty_radius_m.is_finite()
                    && *uncertainty_radius_m >= 0.0
            }
            (
                Self::BackAddressText | Self::CaptionText | Self::FilmStockNote,
                AssertionValue::Text { .. },
            ) => true,
            (Self::PersonIdentity, AssertionValue::Person { .. }) => true,
            _ => false,
        };
        if ok {
            Ok(())
        } else {
            Err(ContractError::FieldValueMismatch(Field::Value))
        }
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
                confidence: 1.0,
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
            lat,
            lon,
            uncertainty_radius_m: radius,
            iptc_hierarchy: vec![text("Turkey")],
        }
    }

    fn person() -> AssertionValue {
        AssertionValue::Person {
            local_person_id: PersonId::new("person_ali").expect("person"),
            display_name: text("Ali"),
            box_px: [10.0, 10.0, 20.0, 20.0],
            coordinate_space: CoordinateSpace::CanonicalOriented,
        }
    }

    fn caption() -> AssertionValue {
        AssertionValue::Text {
            text: text("Summer"),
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

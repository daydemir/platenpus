use serde::{Deserialize, Serialize};

use crate::{
    Contract, ContractError, CoordinateSpace, EdtfDate, LogicalItemId, PersonId, ProducerVersion,
    RecordId, Revision,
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AssertionValue {
    Date {
        edtf: EdtfDate,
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

fn finite_lat(lat: f64) -> bool {
    lat.is_finite() && (-90.0..=90.0).contains(&lat)
}

fn finite_lon(lon: f64) -> bool {
    lon.is_finite() && (-180.0..=180.0).contains(&lon)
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
    pub schema_version: Contract,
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
            (AssertionState::Confirmed | AssertionState::Suggested, None) => Ok(()),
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
                AssertionValue::Date { edtf, human_label },
            ) => !edtf.as_str().is_empty() && !human_label.trim().is_empty(),
            (
                Self::DepictedPlace,
                AssertionValue::Place {
                    place_label,
                    lat,
                    lon,
                    uncertainty_radius_m,
                    ..
                },
            ) => {
                !place_label.trim().is_empty()
                    && finite_lat(*lat)
                    && finite_lon(*lon)
                    && uncertainty_radius_m.is_finite()
                    && *uncertainty_radius_m >= 0.0
            }
            (
                Self::BackAddressText | Self::CaptionText | Self::FilmStockNote,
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

#[cfg(test)]
mod tests {
    use super::*;

    fn record(field_name: FieldName, value: AssertionValue) -> AssertionRecord {
        AssertionRecord {
            schema_version: AssertionRecord::SCHEMA,
            id: RecordId::new("asrt").unwrap(),
            revision: Revision::new(1).unwrap(),
            producer_version: ProducerVersion::new("test/1").unwrap(),
            logical_item_id: LogicalItemId::new("item_P1").unwrap(),
            subject_kind: SubjectKind::Item,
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
            conflicts_with_assertion_ids: vec![],
        }
    }

    fn place(label: &str, lat: f64, lon: f64, radius: f64) -> AssertionValue {
        AssertionValue::Place {
            place_label: label.to_owned(),
            lat,
            lon,
            uncertainty_radius_m: radius,
            iptc_hierarchy: vec!["Turkey".to_owned()],
        }
    }

    #[test]
    fn every_assertion_variant_maps_to_exactly_one_field() {
        let cases = [
            (
                FieldName::ExposureDateEdtf,
                AssertionValue::Date {
                    edtf: EdtfDate::parse("1986-22").unwrap(),
                    human_label: "Summer 1986".to_owned(),
                },
            ),
            (
                FieldName::DepictedPlace,
                place("Bodrum", 37.03, 27.43, 250.0),
            ),
            (
                FieldName::PersonIdentity,
                AssertionValue::Person {
                    local_person_id: PersonId::new("person_ali").unwrap(),
                    display_name: "Ali".to_owned(),
                    box_px: [0.0; 4],
                    coordinate_space: CoordinateSpace::CanonicalOriented,
                },
            ),
            (
                FieldName::CaptionText,
                AssertionValue::Text {
                    text: "Summer".to_owned(),
                },
            ),
        ];
        for (field, value) in cases {
            assert_eq!(record(field, value).validate(), Ok(()), "{field:?}");
        }
        assert_eq!(
            record(
                FieldName::DepictedPlace,
                AssertionValue::Text {
                    text: "Bodrum".to_owned()
                }
            )
            .validate(),
            Err(ContractError::FieldValueMismatch("value"))
        );
    }

    #[test]
    fn depicted_place_rejects_bad_geometry() {
        for bad in [
            place("", 37.03, 27.43, 250.0),
            place("Bodrum", 91.0, 27.43, 250.0),
            place("Bodrum", 37.03, -181.0, 250.0),
            place("Bodrum", 37.03, 27.43, -1.0),
            place("Bodrum", f64::NAN, 27.43, 1.0),
        ] {
            assert_eq!(
                record(FieldName::DepictedPlace, bad).validate(),
                Err(ContractError::FieldValueMismatch("value"))
            );
        }
    }

    #[test]
    fn date_values_carry_no_duplicate_precision() {
        let record = record(
            FieldName::ExposureDateEdtf,
            AssertionValue::Date {
                edtf: EdtfDate::parse("1986-22").unwrap(),
                human_label: "Summer 1986".to_owned(),
            },
        );
        let value = serde_json::to_value(&record).unwrap()["value"].clone();
        assert_eq!(value["kind"], "date");
        assert!(value.get("precision").is_none());
        assert_eq!(
            serde_json::from_value::<AssertionValue>(value).unwrap(),
            record.value
        );
    }
}

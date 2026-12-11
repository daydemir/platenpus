use std::collections::BTreeSet;
use std::path::Path;

use platenpus_contracts::{
    AssertedBy, AssertionKey, AssertionRecord, AssertionState, AssertionSubject, AssertionValue,
    CoordinateSpace, Evidence, EvidenceSide, FieldName, ItemGeometryRecord, Latitude,
    LogicalItemId, Longitude, NonBlankText, NonNegativeFinite, ProducerVersion, Provenance,
    UnitInterval,
};
use serde::{Deserialize, Serialize};

use crate::EnrichError;
use crate::assertions::{Archive, AssertionProposal, commit};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocationPreset {
    pub id: NonBlankText,
    pub place_label: NonBlankText,
    pub lat: Latitude,
    pub lon: Longitude,
    pub uncertainty_radius_m: NonNegativeFinite,
    pub iptc_hierarchy: Vec<NonBlankText>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LocationChange {
    pub previous: Option<AssertionRecord>,
    pub proposed: AssertionRecord,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LocationPreview {
    pub preset_id: NonBlankText,
    pub changes: Vec<LocationChange>,
}

fn item_evidence(geometry: &ItemGeometryRecord) -> Option<Evidence> {
    let (side, capture_id) = if let Some(front) = &geometry.front_region {
        (EvidenceSide::Front, front.capture.capture_id.clone())
    } else {
        (
            EvidenceSide::Back,
            geometry
                .back_association
                .capture
                .as_ref()?
                .capture_id
                .clone(),
        )
    };
    Some(Evidence {
        side,
        capture_id,
        literal_transcription: None,
        region_px: None,
        coordinate_space: CoordinateSpace::SourceRaw,
    })
}

pub fn preview_location_preset(
    root: &Path,
    item_ids: &[LogicalItemId],
    preset: &LocationPreset,
    actor: AssertedBy,
    producer: ProducerVersion,
) -> Result<LocationPreview, EnrichError> {
    let archive = Archive::open(root)?;
    for item in item_ids {
        archive.require_item(item)?;
    }
    let changes = item_ids
        .iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|item| {
            let subject = AssertionSubject::Item {};
            let field_name = FieldName::DepictedPlace;
            let previous = archive
                .heads
                .get(&AssertionKey::new(item, field_name, &subject))
                .cloned();
            let proposed = archive.prepare(AssertionProposal {
                producer_version: producer.clone(),
                logical_item_id: item.clone(),
                subject,
                field_name,
                value: AssertionValue::Place {
                    place_label: preset.place_label.clone(),
                    lat: preset.lat,
                    lon: preset.lon,
                    uncertainty_radius_m: preset.uncertainty_radius_m,
                    iptc_hierarchy: preset.iptc_hierarchy.clone(),
                },
                evidence: archive.geometry.get(item).and_then(item_evidence),
                provenance: Provenance {
                    asserted_by: actor,
                    model_id: None,
                    confidence: UnitInterval::ratio::<1, 1>(),
                },
                state: if actor == AssertedBy::User {
                    AssertionState::Confirmed
                } else {
                    AssertionState::Suggested
                },
                conflicts_with_assertion_ids: Vec::new(),
            })?;
            Ok(LocationChange { previous, proposed })
        })
        .collect::<Result<_, EnrichError>>()?;
    Ok(LocationPreview {
        preset_id: preset.id.clone(),
        changes,
    })
}

pub fn apply_location_preset(
    root: &Path,
    item_ids: &[LogicalItemId],
    preset: &LocationPreset,
    actor: AssertedBy,
    producer: ProducerVersion,
) -> Result<Vec<AssertionRecord>, EnrichError> {
    let preview = preview_location_preset(root, item_ids, preset, actor, producer)?;
    commit(
        root,
        preview
            .changes
            .into_iter()
            .map(|change| change.proposed)
            .collect(),
    )
}

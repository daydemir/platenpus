use std::collections::BTreeMap;

use platenpus_contracts::{
    DestinationKind, FieldOutcome, FieldProjectionPolicy, FieldTarget, SideSelection,
};

use crate::xmp::{display_iso_date, display_iso_day};

pub type ProjectedMetadata = crate::xmp::XmpMetadata;

pub const FIELD_TARGETS: [FieldTarget; 9] = [
    FieldTarget::MediaBytes,
    FieldTarget::Date,
    FieldTarget::Gps,
    FieldTarget::Description,
    FieldTarget::Title,
    FieldTarget::Keywords,
    FieldTarget::Caption,
    FieldTarget::Orientation,
    FieldTarget::MwgFaces,
];

pub fn field_outcomes_for(
    destination: DestinationKind,
    metadata: &ProjectedMetadata,
    policy: &FieldProjectionPolicy,
    sides: SideSelection,
) -> BTreeMap<FieldTarget, FieldOutcome> {
    use DestinationKind::*;
    use FieldOutcome::*;
    use FieldTarget::*;

    let present = |has_value, outcome| if has_value { outcome } else { Unobservable };
    let anchor = policy.edtf_display_anchor_used.as_ref();
    let date = metadata.edtf.as_ref();
    let gps = metadata.gps.is_some();
    let caption = metadata.description.is_some();
    let keywords = policy.person_tags_to_keywords && !metadata.keywords.is_empty();
    let faces = !metadata.face_regions.is_empty();
    let front = sides != SideSelection::BackSecondary;
    let observed = if destination == ArchivalFolder {
        VisibleSearchable
    } else {
        Accepted
    };
    FIELD_TARGETS
        .into_iter()
        .map(|field| {
            let outcome = match (destination, field) {
                (_, Title)
                | (GooglePhotos | Immich, Keywords)
                | (ApplePhotos | GooglePhotos, MwgFaces) => Unsupported,
                (_, MediaBytes) => observed,
                (_, Orientation) => present(front, observed),
                (GooglePhotos, Date) => Unobservable,
                (ArchivalFolder, Date) => match display_iso_date(date, anchor) {
                    Some(_) if anchor.is_some() => Normalized,
                    Some(_) => VisibleSearchable,
                    None => present(date.is_some(), Recoverable),
                },
                (Immich | ApplePhotos, Date) => {
                    present(display_iso_day(date, anchor).is_some(), Normalized)
                }
                (GooglePhotos, Gps) => present(gps, Dropped),
                (_, Gps) => present(gps, observed),
                (ApplePhotos, Description) | (GooglePhotos, Caption) => {
                    present(caption, Normalized)
                }
                (_, Description | Caption) => present(caption, observed),
                (_, Keywords) => present(keywords, observed),
                (_, MwgFaces) => present(faces, observed),
            };
            (field, outcome)
        })
        .collect()
}

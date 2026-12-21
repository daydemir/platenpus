use std::collections::BTreeMap;

use platenpus_contracts::{DestinationKind, FieldOutcome, FieldProjectionPolicy, FieldTarget};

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
) -> BTreeMap<FieldTarget, FieldOutcome> {
    use DestinationKind::*;
    use FieldOutcome::*;
    use FieldTarget::*;

    let present = |has_value, outcome| if has_value { outcome } else { Unobservable };
    let date = metadata.edtf.is_some();
    let gps = metadata.gps.is_some();
    let caption = metadata.description.is_some();
    let keywords = policy.person_tags_to_keywords && !metadata.keywords.is_empty();
    let faces = !metadata.face_regions.is_empty();
    let normalized_date = policy.edtf_display_anchor_used.is_some();
    FIELD_TARGETS
        .into_iter()
        .map(|field| {
            let outcome = match (destination, field) {
                (_, Title)
                | (GooglePhotos | Immich, Keywords)
                | (ApplePhotos | GooglePhotos, MwgFaces) => Unsupported,
                (GooglePhotos, MediaBytes | Orientation) => Accepted,
                (GooglePhotos, Date) => present(date, Normalized),
                (GooglePhotos, Gps) => present(gps, Dropped),
                (GooglePhotos, Description) => present(caption, Accepted),
                (GooglePhotos, Caption) | (ApplePhotos, Description) => {
                    present(caption, Normalized)
                }
                (_, MediaBytes | Orientation) => VisibleSearchable,
                (_, Date) => present(
                    date,
                    if normalized_date {
                        Normalized
                    } else {
                        VisibleSearchable
                    },
                ),
                (_, Gps) => present(gps, VisibleSearchable),
                (_, Description | Caption) => present(caption, VisibleSearchable),
                (_, Keywords) => present(keywords, VisibleSearchable),
                (_, MwgFaces) => present(faces, VisibleSearchable),
            };
            (field, outcome)
        })
        .collect()
}

use std::path::{Path, PathBuf};

use clap::{Subcommand, ValueEnum, value_parser};
use platenpus_contracts::{
    AssertedBy, CoordinateSpace, Latitude, LiteralText, LogicalItemId, Longitude, NonBlankText,
    NonNegativeFinite, RecordId, UnitInterval,
};
use platenpus_core::CoreError;
use platenpus_enrich::{
    EnrichError,
    assertions::{ReviewDecision, list_assertions, review_assertion},
    edtf::{BackTranscription, TranscriptionKind, transcribe_back},
    faces::{ClusterOptions, FaceDetection, cluster_faces},
    models::{SpdxLicense, registered_model},
    places::{LocationPreset, apply_location_preset, preview_location_preset},
};

use crate::{CliError, emit, producer_version};

#[derive(Clone, Copy, ValueEnum)]
#[value(rename_all = "snake_case")]
pub(super) enum PlaceActor {
    User,
    RuleInference,
}

impl From<PlaceActor> for AssertedBy {
    fn from(actor: PlaceActor) -> Self {
        match actor {
            PlaceActor::User => Self::User,
            PlaceActor::RuleInference => Self::RuleInference,
        }
    }
}

#[derive(Subcommand)]
pub(super) enum EnrichCommand {
    #[command(about = "Record a literal back inscription and suggest dates")]
    TranscribeBack {
        #[arg(long)]
        item_id: LogicalItemId,
        #[arg(long)]
        back_capture_id: RecordId,
        #[arg(long, value_name = "LITERAL")]
        text: LiteralText,
        #[arg(long)]
        model_id: NonBlankText,
        #[arg(long, value_name = "SPDX")]
        license: SpdxLicense,
        #[arg(long, value_parser = value_parser!(UnitInterval), default_value = "0")]
        confidence: UnitInterval,
        #[arg(long, value_name = "caption|back_address", default_value = "caption")]
        kind: TranscriptionKind,
    },
    #[command(about = "Preview or apply a place to a set of items")]
    ApplyPlace {
        #[arg(
            long,
            value_delimiter = ',',
            required = true,
            value_name = "ITEM1,ITEM2,..."
        )]
        items: Vec<LogicalItemId>,
        #[arg(long)]
        label: NonBlankText,
        #[arg(long, value_parser = value_parser!(Latitude), allow_negative_numbers = true)]
        lat: Latitude,
        #[arg(long, value_parser = value_parser!(Longitude), allow_negative_numbers = true)]
        lon: Longitude,
        #[arg(long, value_parser = value_parser!(NonNegativeFinite))]
        radius_m: NonNegativeFinite,
        #[arg(long, value_delimiter = ',', value_name = "H1,H2")]
        hierarchy: Vec<NonBlankText>,
        #[arg(long, value_enum, default_value = "user")]
        by: PlaceActor,
        #[arg(long, help = "Show the current and proposed assertions before writing")]
        preview: bool,
    },
    #[command(about = "Suggest identities from locally generated face embeddings")]
    ClusterFaces {
        #[arg(long, value_name = "JSON_FILE")]
        detections: PathBuf,
        #[arg(long)]
        model_id: NonBlankText,
        #[arg(long, value_name = "SPDX")]
        license: SpdxLicense,
    },
    #[command(about = "Confirm or reject the current revision of an assertion")]
    Review {
        #[arg(long)]
        assertion_id: RecordId,
        #[arg(long, value_name = "confirm|reject")]
        decision: ReviewDecision,
    },
    #[command(about = "List current assertion revisions")]
    List {
        #[arg(long)]
        item_id: Option<LogicalItemId>,
    },
}

impl EnrichCommand {
    pub(super) fn run(self, root: &Path) -> Result<(), CliError> {
        match self {
            Self::TranscribeBack {
                item_id,
                back_capture_id,
                text,
                model_id,
                license,
                confidence,
                kind,
            } => emit(&transcribe_back(
                root,
                BackTranscription {
                    logical_item_id: item_id,
                    back_capture_id,
                    text,
                    region_px: None,
                    coordinate_space: CoordinateSpace::SourceRaw,
                    kind,
                    confidence,
                },
                &registered_model(model_id, license)?,
                producer_version()?,
            )?),
            Self::ApplyPlace {
                items,
                label,
                lat,
                lon,
                radius_m,
                hierarchy,
                by,
                preview,
            } => {
                let preset = LocationPreset {
                    id: label.clone(),
                    place_label: label,
                    lat,
                    lon,
                    uncertainty_radius_m: radius_m,
                    iptc_hierarchy: hierarchy,
                };
                if preview {
                    emit(&preview_location_preset(
                        root,
                        &items,
                        &preset,
                        by.into(),
                        producer_version()?,
                    )?)
                } else {
                    emit(&apply_location_preset(
                        root,
                        &items,
                        &preset,
                        by.into(),
                        producer_version()?,
                    )?)
                }
            }
            Self::ClusterFaces {
                detections,
                model_id,
                license,
            } => {
                let model = registered_model(model_id, license)?;
                let data = std::fs::read(&detections)
                    .map_err(|error| CoreError::io(&detections, error))?;
                let faces: Vec<FaceDetection> =
                    serde_json::from_slice(&data).map_err(EnrichError::from)?;
                emit(&cluster_faces(
                    root,
                    &faces,
                    &model,
                    ClusterOptions::default(),
                    producer_version()?,
                )?)
            }
            Self::Review {
                assertion_id,
                decision,
            } => emit(&review_assertion(
                root,
                &assertion_id,
                decision,
                producer_version()?,
            )?),
            Self::List { item_id } => emit(&list_assertions(root, item_id.as_ref())?),
        }
    }
}

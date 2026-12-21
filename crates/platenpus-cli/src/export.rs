use std::path::{Path, PathBuf};

use clap::{Args, Subcommand};
use platenpus_contracts::{
    AttemptId, BackHandling, EdtfDate, FieldProjectionPolicy, LogicalItemId, NonBlankText,
    SideSelection, TzInferenceRule,
};
use platenpus_export::{
    ApiToken, ExportDestination, ExportRequest, HttpEndpoint, export_item, list_receipts,
};

use crate::{CliError, emit, producer_version};

#[derive(Args)]
pub(super) struct ItemAttempt {
    #[arg(long, value_name = "ITEM")]
    item_id: LogicalItemId,
    #[arg(long, value_name = "ATTEMPT")]
    attempt_id: AttemptId,
    #[arg(long, value_name = "EDTF", value_parser = |value: &str| EdtfDate::parse(value))]
    edtf_display_anchor: Option<EdtfDate>,
}

#[derive(Args)]
pub(super) struct RemoteTarget {
    #[command(flatten)]
    item: ItemAttempt,
    #[arg(long, value_name = "URL")]
    endpoint: HttpEndpoint,
    #[arg(long, value_name = "ID")]
    target_id: NonBlankText,
}

#[derive(Args)]
pub(super) struct SideProjection {
    #[arg(long, value_enum, default_value = "front_primary")]
    side_selection: SideSelection,
    #[arg(long, value_enum, default_value = "archive_only_caption_ref")]
    back_handling: BackHandling,
    #[arg(long)]
    person_tags_to_keywords: bool,
}

#[derive(Subcommand)]
pub(super) enum ExportCommand {
    #[command(about = "Write rendered images and XMP to a folder")]
    Folder {
        #[command(flatten)]
        item: ItemAttempt,
        #[arg(long, value_name = "OUT_DIR")]
        dest: PathBuf,
        #[command(flatten)]
        projection: SideProjection,
    },
    #[command(about = "Send a rendered item to an Apple Photos bridge")]
    ApplePhotos {
        #[command(flatten)]
        item: ItemAttempt,
        #[arg(long, value_name = "PATH")]
        bridge: PathBuf,
        #[arg(long, value_name = "ID")]
        target_id: NonBlankText,
        #[command(flatten)]
        projection: SideProjection,
    },
    #[command(about = "Send a rendered item to a local Immich endpoint")]
    Immich {
        #[command(flatten)]
        remote: RemoteTarget,
        #[arg(long, value_name = "ENV_VAR")]
        api_key_env: String,
    },
    #[command(about = "Send a rendered item using the loopback Google Photos protocol")]
    GooglePhotos {
        #[command(flatten)]
        remote: RemoteTarget,
        #[arg(long, value_name = "ENV_VAR")]
        token_env: String,
    },
    #[command(about = "List the latest export receipts")]
    Receipts {
        #[arg(long, value_name = "ITEM")]
        item_id: Option<LogicalItemId>,
    },
}

impl ExportCommand {
    pub(super) fn run(self, root: &Path) -> Result<(), CliError> {
        let (item, destination, projection) = match self {
            Self::Folder {
                item,
                dest,
                projection,
            } => (
                item,
                ExportDestination::ArchivalFolder { directory: dest },
                Some(projection),
            ),
            Self::ApplePhotos {
                item,
                bridge,
                target_id,
                projection,
            } => (
                item,
                ExportDestination::ApplePhotos { bridge, target_id },
                Some(projection),
            ),
            Self::Immich {
                remote,
                api_key_env,
            } => (
                remote.item,
                ExportDestination::Immich {
                    endpoint: remote.endpoint,
                    target_id: remote.target_id,
                    api_key: ApiToken::from_env(&api_key_env)?,
                },
                None,
            ),
            Self::GooglePhotos { remote, token_env } => (
                remote.item,
                ExportDestination::GooglePhotos {
                    endpoint: remote.endpoint,
                    target_id: remote.target_id,
                    token: ApiToken::from_env(&token_env)?,
                },
                None,
            ),
            Self::Receipts { item_id } => return emit(&list_receipts(root, item_id.as_ref())?),
        };
        let SideProjection {
            side_selection,
            back_handling,
            person_tags_to_keywords,
        } = projection.unwrap_or(SideProjection {
            side_selection: SideSelection::FrontPrimary,
            back_handling: BackHandling::ArchiveOnlyCaptionRef,
            person_tags_to_keywords: false,
        });
        emit(&export_item(
            root,
            ExportRequest {
                logical_item_id: item.item_id,
                attempt_id: item.attempt_id,
                destination,
                side_selection,
                field_projection_policy: FieldProjectionPolicy {
                    edtf_display_anchor_used: item.edtf_display_anchor,
                    person_tags_to_keywords,
                    back_handling,
                    tz_inference_rule: TzInferenceRule::FloatingLocalNone,
                },
                producer_version: producer_version()?,
            },
        )?)
    }
}

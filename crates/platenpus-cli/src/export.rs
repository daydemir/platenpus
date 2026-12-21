use std::path::{Path, PathBuf};

use clap::{Args, Subcommand};
use platenpus_contracts::{
    AttemptId, BackHandling, FieldProjectionPolicy, LogicalItemId, NonBlankText, SideSelection,
    TzInferenceRule,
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

#[derive(Subcommand)]
pub(super) enum ExportCommand {
    #[command(about = "Write rendered images and XMP to a folder")]
    Folder {
        #[command(flatten)]
        item: ItemAttempt,
        #[arg(long, value_name = "OUT_DIR")]
        dest: PathBuf,
        #[arg(long, value_enum, default_value = "front_primary")]
        side_selection: SideSelection,
        #[arg(long, value_enum, default_value = "archive_only_caption_ref")]
        back_handling: BackHandling,
        #[arg(long)]
        person_tags_to_keywords: bool,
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
        let mut side_selection = SideSelection::FrontPrimary;
        let mut policy = FieldProjectionPolicy {
            edtf_display_anchor_used: None,
            person_tags_to_keywords: false,
            back_handling: BackHandling::ArchiveOnlyCaptionRef,
            tz_inference_rule: TzInferenceRule::FloatingLocalNone,
        };
        let (item, destination) = match self {
            Self::Folder {
                item,
                dest,
                side_selection: sides,
                back_handling,
                person_tags_to_keywords,
            } => {
                side_selection = sides;
                policy.back_handling = back_handling;
                policy.person_tags_to_keywords = person_tags_to_keywords;
                (item, ExportDestination::ArchivalFolder { directory: dest })
            }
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
            ),
            Self::GooglePhotos { remote, token_env } => (
                remote.item,
                ExportDestination::GooglePhotos {
                    endpoint: remote.endpoint,
                    target_id: remote.target_id,
                    token: ApiToken::from_env(&token_env)?,
                },
            ),
            Self::Receipts { item_id } => return emit(&list_receipts(root, item_id.as_ref())?),
        };
        emit(&export_item(
            root,
            ExportRequest {
                logical_item_id: item.item_id,
                attempt_id: item.attempt_id,
                destination,
                side_selection,
                field_projection_policy: policy,
                producer_version: producer_version()?,
            },
        )?)
    }
}

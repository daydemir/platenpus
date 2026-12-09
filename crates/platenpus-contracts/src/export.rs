use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::{
    AttemptId, Contract, ContractError, EdtfDate, LogicalItemId, ProducerVersion, RecordId,
    RelativeAssetPath, Revision, Sha256Digest, require_text,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DestinationKind {
    ApplePhotos,
    GooglePhotos,
    Immich,
    ArchivalFolder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackHandling {
    ArchiveOnlyCaptionRef,
    SeparateLinkedAsset,
    MultiPageTiffOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TzInferenceRule {
    ExactOffset,
    LocationDerivedDisclosed,
    FloatingLocalNone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SideSelection {
    FrontPrimary,
    BackSecondary,
    BothSeparateAssets,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptStatus {
    Queued,
    Submitted,
    Succeeded,
    UncertainLostAck,
    FailedRetryable,
    FailedTerminal,
    Reconciled,
}

impl ReceiptStatus {
    pub const fn is_settled(self) -> bool {
        matches!(self, Self::Succeeded | Self::Reconciled)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldTarget {
    MediaBytes,
    Date,
    Gps,
    Description,
    Title,
    Keywords,
    Caption,
    Orientation,
    MwgFaces,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldOutcome {
    Submitted,
    Accepted,
    VisibleSearchable,
    Recoverable,
    Unsupported,
    Normalized,
    Dropped,
    Unobservable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Destination {
    pub kind: DestinationKind,
    pub target_id: String,
    pub contract_version: String,
}

impl Destination {
    pub fn validate(&self) -> Result<(), ContractError> {
        require_text(&self.target_id, "destination.target_id")?;
        require_text(&self.contract_version, "destination.contract_version")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemRevisionRefs {
    pub geometry_rev: Revision,
    pub render_rev: Revision,
    pub assertion_revs: Vec<Revision>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FieldProjectionPolicy {
    pub edtf_display_anchor_used: Option<EdtfDate>,
    pub person_tags_to_keywords: bool,
    pub back_handling: BackHandling,
    pub tz_inference_rule: TzInferenceRule,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportIntentAndReceipt {
    pub schema_version: Contract,
    pub id: RecordId,
    pub revision: Revision,
    pub producer_version: ProducerVersion,
    pub attempt_id: AttemptId,
    pub destination: Destination,
    pub logical_item_id: LogicalItemId,
    pub item_revision_refs: ItemRevisionRefs,
    pub field_projection_policy: FieldProjectionPolicy,
    pub side_selection: SideSelection,
    pub payload_sha256: Sha256Digest,
    pub retained_payload_path: Option<RelativeAssetPath>,
    pub status: ReceiptStatus,
    pub remote_id: Option<String>,
    pub field_outcomes: BTreeMap<FieldTarget, FieldOutcome>,
}

impl ExportIntentAndReceipt {
    pub const SCHEMA: Contract = Contract::ExportReceiptV1;

    pub fn validate(&self) -> Result<(), ContractError> {
        self.schema_version.ensure(Self::SCHEMA)?;
        self.destination.validate()?;
        match (self.status, &self.retained_payload_path, &self.remote_id) {
            (ReceiptStatus::UncertainLostAck, None, _) => {
                Err(ContractError::FieldValueMismatch("retained_payload_path"))
            }
            (ReceiptStatus::Reconciled | ReceiptStatus::Succeeded, _, None) => {
                Err(ContractError::FieldValueMismatch("remote_id"))
            }
            _ => match &self.remote_id {
                Some(id) if id.trim().is_empty() => {
                    Err(ContractError::FieldValueMismatch("remote_id"))
                }
                _ => Ok(()),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn destination_identity_can_never_be_blank() {
        for (target_id, contract_version, field) in [
            ("", "gphotos_v1", "destination.target_id"),
            ("  ", "gphotos_v1", "destination.target_id"),
            ("album", "", "destination.contract_version"),
            ("album", "\t", "destination.contract_version"),
        ] {
            let destination = Destination {
                kind: DestinationKind::GooglePhotos,
                target_id: target_id.to_owned(),
                contract_version: contract_version.to_owned(),
            };
            assert_eq!(
                destination.validate(),
                Err(ContractError::EmptyField(field)),
                "{field}"
            );
        }
        assert!(
            Destination {
                kind: DestinationKind::GooglePhotos,
                target_id: "album".to_owned(),
                contract_version: "gphotos_v1".to_owned(),
            }
            .validate()
            .is_ok()
        );
    }
}

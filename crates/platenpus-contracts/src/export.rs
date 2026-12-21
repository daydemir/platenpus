use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::{
    AttemptId, Contract, ContractError, EdtfDate, Field, LogicalItemId, NonBlankText,
    ProducerVersion, RecordId, RelativeAssetPath, Revision, Sha256Digest,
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
#[cfg_attr(
    feature = "cli",
    derive(clap::ValueEnum),
    value(rename_all = "snake_case")
)]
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
#[cfg_attr(
    feature = "cli",
    derive(clap::ValueEnum),
    value(rename_all = "snake_case")
)]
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
    pub target_id: NonBlankText,
    pub contract_version: NonBlankText,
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
    pub remote_id: Option<NonBlankText>,
    pub field_outcomes: BTreeMap<FieldTarget, FieldOutcome>,
}

impl ExportIntentAndReceipt {
    pub const SCHEMA: Contract = Contract::ExportReceiptV1;

    pub fn validate(&self) -> Result<(), ContractError> {
        self.schema_version.ensure(Self::SCHEMA)?;
        match (self.status, &self.retained_payload_path) {
            (ReceiptStatus::UncertainLostAck, None) => Err(ContractError::FieldValueMismatch(
                Field::RetainedPayloadPath,
            )),
            _ if self.status.is_settled() && self.remote_id.is_none() => {
                Err(ContractError::FieldValueMismatch(Field::RemoteId))
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn destination_identity_can_never_be_blank() {
        for (target_id, contract_version) in [
            ("", "gphotos_v1"),
            ("  ", "gphotos_v1"),
            ("album", ""),
            ("album", "\t"),
        ] {
            let text = serde_json::json!({
                "kind": "google_photos",
                "target_id": target_id,
                "contract_version": contract_version,
            })
            .to_string();
            assert!(
                serde_json::from_str::<Destination>(&text).is_err(),
                "{target_id:?}/{contract_version:?} must be rejected"
            );
        }
        let destination: Destination = serde_json::from_str(
            r#"{"kind":"google_photos","target_id":"album","contract_version":"gphotos_v1"}"#,
        )
        .expect("destination");
        assert_eq!(destination.target_id.as_str(), "album");
        assert_eq!(destination.contract_version.as_str(), "gphotos_v1");
    }

    #[test]
    fn a_settled_receipt_needs_a_remote_id_and_a_lost_ack_needs_its_payload() {
        let base = serde_json::json!({
            "schema_version": "export_receipt.v1",
            "id": "exp_unit",
            "revision": 1,
            "producer_version": "test/1",
            "attempt_id": "batch_unit",
            "destination": {
                "kind": "google_photos",
                "target_id": "album",
                "contract_version": "gphotos_v1",
            },
            "logical_item_id": "item_unit",
            "item_revision_refs": { "geometry_rev": 1, "render_rev": 1, "assertion_revs": [] },
            "field_projection_policy": {
                "edtf_display_anchor_used": null,
                "person_tags_to_keywords": false,
                "back_handling": "separate_linked_asset",
                "tz_inference_rule": "exact_offset",
            },
            "side_selection": "front_primary",
            "payload_sha256": format!("sha256:{}", "1".repeat(64)),
            "retained_payload_path": null,
            "status": "succeeded",
            "remote_id": null,
            "field_outcomes": {},
        });
        let decode = |value: serde_json::Value| {
            serde_json::from_value::<ExportIntentAndReceipt>(value).expect("receipt")
        };
        assert_eq!(
            decode(base.clone()).validate(),
            Err(ContractError::FieldValueMismatch(Field::RemoteId))
        );
        let mut present = base.clone();
        present["remote_id"] = serde_json::json!("GP_MEDIA_1");
        assert_eq!(decode(present).validate(), Ok(()));

        let mut lost = base.clone();
        lost["status"] = serde_json::json!("uncertain_lost_ack");
        assert_eq!(
            decode(lost.clone()).validate(),
            Err(ContractError::FieldValueMismatch(
                Field::RetainedPayloadPath
            ))
        );
        lost["retained_payload_path"] = serde_json::json!("export_spool/unit");
        assert_eq!(decode(lost).validate(), Ok(()));

        let mut blank_remote = base;
        blank_remote["remote_id"] = serde_json::json!(" ");
        assert!(serde_json::from_value::<ExportIntentAndReceipt>(blank_remote).is_err());
    }
}

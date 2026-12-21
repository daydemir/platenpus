use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use platenpus_contracts::{
    AssertedBy, AssertionKey, AssertionRecord, AssertionState, AssertionSubject, AssertionValue,
    Evidence, EvidenceSide, FieldName, ItemGeometryRecord, LogicalItemId, PhysicalSide,
    ProducerVersion, Provenance, RecordId, Revision, UnitInterval,
};
use platenpus_core::{LedgerRecord, append_batch, hash_bytes, records};
use serde::{Deserialize, Serialize};

use crate::EnrichError;

#[derive(Debug, Clone, PartialEq)]
pub struct AssertionProposal {
    pub producer_version: ProducerVersion,
    pub logical_item_id: LogicalItemId,
    pub subject: AssertionSubject,
    pub field_name: FieldName,
    pub value: AssertionValue,
    pub evidence: Option<Evidence>,
    pub provenance: Provenance,
    pub state: AssertionState,
    pub conflicts_with_assertion_ids: Vec<RecordId>,
}

impl AssertionProposal {
    fn validate_provenance(&self) -> Result<(), EnrichError> {
        if self.provenance.asserted_by != AssertedBy::User {
            if self.state != AssertionState::Suggested {
                return Err(EnrichError::AutoConfirmForbidden);
            }
            if self.evidence.is_none() {
                return Err(EnrichError::MissingEvidence);
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "cli", derive(clap::ValueEnum))]
#[serde(rename_all = "snake_case")]
pub enum ReviewDecision {
    Confirm,
    Reject,
}

#[derive(Default)]
pub(crate) struct Archive {
    pub(crate) heads: BTreeMap<AssertionKey, AssertionRecord>,
    pub(crate) geometry: BTreeMap<LogicalItemId, ItemGeometryRecord>,
    items: BTreeSet<LogicalItemId>,
    captures: BTreeMap<RecordId, PhysicalSide>,
}

impl Archive {
    pub(crate) fn open(root: &Path) -> Result<Self, EnrichError> {
        let mut archive = Self::default();
        for record in records(root)? {
            match record {
                LedgerRecord::Capture(capture) => {
                    archive.captures.insert(capture.id, capture.physical_side);
                }
                LedgerRecord::Geometry(geometry) => {
                    archive.items.insert(geometry.logical_item_id.clone());
                    archive
                        .geometry
                        .insert(geometry.logical_item_id.clone(), *geometry);
                }
                LedgerRecord::Assertion(assertion) => {
                    archive.items.insert(assertion.logical_item_id.clone());
                    archive.heads.insert(assertion.key(), *assertion);
                }
                _ => {}
            }
        }
        Ok(archive)
    }

    pub(crate) fn require_item(&self, item: &LogicalItemId) -> Result<(), EnrichError> {
        self.items
            .contains(item)
            .then_some(())
            .ok_or_else(|| EnrichError::ItemNotFound(item.clone()))
    }

    pub(crate) fn require_capture(
        &self,
        item: &LogicalItemId,
        evidence: &Evidence,
    ) -> Result<(), EnrichError> {
        let valid = matches!(
            (evidence.side, self.captures.get(&evidence.capture_id)),
            (
                EvidenceSide::Back,
                Some(PhysicalSide::Back | PhysicalSide::DuplexBack)
            ) | (
                EvidenceSide::Front,
                Some(PhysicalSide::Front | PhysicalSide::DuplexFront | PhysicalSide::FilmStrip)
            ) | (_, Some(PhysicalSide::Unknown))
        );
        let associated = self
            .geometry
            .get(item)
            .is_some_and(|geometry| match evidence.side {
                EvidenceSide::Front => geometry
                    .front_region
                    .as_ref()
                    .is_some_and(|front| front.capture.capture_id == evidence.capture_id),
                EvidenceSide::Back => {
                    let back = &geometry.back_association;
                    back.capture
                        .as_ref()
                        .is_some_and(|capture| capture.capture_id == evidence.capture_id)
                        || back
                            .candidate_alternatives
                            .iter()
                            .any(|candidate| candidate.capture_id == evidence.capture_id)
                }
            });
        (valid && associated)
            .then_some(())
            .ok_or_else(|| EnrichError::InvalidEvidenceCapture(evidence.capture_id.clone()))
    }

    pub(crate) fn prepare(
        &self,
        proposal: AssertionProposal,
    ) -> Result<AssertionRecord, EnrichError> {
        let key = AssertionKey::new(
            &proposal.logical_item_id,
            proposal.field_name,
            &proposal.subject,
        );
        let head = self.heads.get(&key);
        if proposal.provenance.asserted_by != AssertedBy::User
            && let Some(head) = head
            && !can_refresh(head)
        {
            return Err(EnrichError::ConfirmedHead {
                assertion_id: head.id.clone(),
            });
        }
        proposal.validate_provenance()?;
        self.require_item(&proposal.logical_item_id)?;
        if let Some(evidence) = &proposal.evidence {
            self.require_capture(&proposal.logical_item_id, evidence)?;
        }

        let (id, revision, superseded_revision) = match head {
            Some(head) => (head.id.clone(), next_revision(head)?, Some(head.revision)),
            None => {
                let digest = hash_bytes(&serde_json::to_vec(&key)?);
                (
                    RecordId::new(format!("asrt_{}", digest.hex()))?,
                    Revision::FIRST,
                    None,
                )
            }
        };
        let record = AssertionRecord {
            schema_version: AssertionRecord::SCHEMA,
            id,
            revision,
            producer_version: proposal.producer_version,
            logical_item_id: proposal.logical_item_id,
            subject: proposal.subject,
            field_name: proposal.field_name,
            value: proposal.value,
            evidence: proposal.evidence,
            provenance: proposal.provenance,
            state: proposal.state,
            superseded_revision,
            conflicts_with_assertion_ids: proposal.conflicts_with_assertion_ids,
        };
        record.validate()?;
        Ok(record)
    }
}

pub(crate) fn can_refresh(head: &AssertionRecord) -> bool {
    head.state == AssertionState::Suggested
        || (head.state == AssertionState::Rejected
            && head.provenance.asserted_by == AssertedBy::RuleInference)
}

pub(crate) fn retract_suggestion(
    head: &AssertionRecord,
    producer_version: ProducerVersion,
) -> Result<AssertionRecord, EnrichError> {
    let mut record = head.clone();
    record.superseded_revision = Some(record.revision);
    record.revision = next_revision(head)?;
    record.producer_version = producer_version;
    record.provenance.asserted_by = AssertedBy::RuleInference;
    record.state = AssertionState::Rejected;
    Ok(record)
}

fn next_revision(head: &AssertionRecord) -> Result<Revision, EnrichError> {
    let next = head
        .revision
        .get()
        .checked_add(1)
        .ok_or_else(|| EnrichError::RevisionOverflow(head.id.clone()))?;
    Ok(Revision::new(next)?)
}

pub(crate) fn commit(
    root: &Path,
    assertions: Vec<AssertionRecord>,
) -> Result<Vec<AssertionRecord>, EnrichError> {
    append_batch(
        root,
        assertions
            .iter()
            .cloned()
            .map(|record| LedgerRecord::Assertion(Box::new(record)))
            .collect(),
    )?;
    Ok(assertions)
}

pub fn propose_assertion(
    root: &Path,
    proposal: AssertionProposal,
) -> Result<AssertionRecord, EnrichError> {
    let record = Archive::open(root)?.prepare(proposal)?;
    commit(root, vec![record.clone()])?;
    Ok(record)
}

pub fn review_assertion(
    root: &Path,
    assertion_id: &RecordId,
    decision: ReviewDecision,
    producer_version: ProducerVersion,
) -> Result<AssertionRecord, EnrichError> {
    let archive = Archive::open(root)?;
    let mut record = archive
        .heads
        .into_values()
        .find(|head| &head.id == assertion_id)
        .ok_or_else(|| EnrichError::AssertionNotFound(assertion_id.clone()))?;
    record.superseded_revision = Some(record.revision);
    record.revision = next_revision(&record)?;
    record.producer_version = producer_version;
    record.provenance = Provenance {
        asserted_by: AssertedBy::User,
        model_id: None,
        confidence: UnitInterval::ratio::<1, 1>(),
    };
    record.state = match decision {
        ReviewDecision::Confirm => AssertionState::Confirmed,
        ReviewDecision::Reject => AssertionState::Rejected,
    };
    commit(root, vec![record.clone()])?;
    Ok(record)
}

pub fn list_assertions(
    root: &Path,
    item_id: Option<&LogicalItemId>,
) -> Result<Vec<AssertionRecord>, EnrichError> {
    Ok(Archive::open(root)?
        .heads
        .into_values()
        .filter(|record| item_id.is_none_or(|item| item == &record.logical_item_id))
        .collect())
}

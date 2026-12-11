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
#[serde(rename_all = "snake_case")]
pub enum ReviewDecision {
    Confirm,
    Reject,
}

impl std::str::FromStr for ReviewDecision {
    type Err = serde::de::value::Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::deserialize(serde::de::value::StrDeserializer::new(value))
    }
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

    pub(crate) fn require_capture(&self, evidence: &Evidence) -> Result<(), EnrichError> {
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
        valid
            .then_some(())
            .ok_or_else(|| EnrichError::InvalidEvidenceCapture(evidence.capture_id.clone()))
    }

    pub(crate) fn prepare(
        &self,
        proposal: AssertionProposal,
    ) -> Result<AssertionRecord, EnrichError> {
        proposal.validate_provenance()?;
        self.require_item(&proposal.logical_item_id)?;
        if let Some(evidence) = &proposal.evidence {
            self.require_capture(evidence)?;
        }

        let key = AssertionKey::new(
            &proposal.logical_item_id,
            proposal.field_name,
            &proposal.subject,
        );
        let (id, revision, superseded_revision) = match self.heads.get(&key) {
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

fn commit_one(root: &Path, record: AssertionRecord) -> Result<AssertionRecord, EnrichError> {
    append_batch(
        root,
        vec![LedgerRecord::Assertion(Box::new(record.clone()))],
    )?;
    Ok(record)
}

pub fn propose_assertion(
    root: &Path,
    proposal: AssertionProposal,
) -> Result<AssertionRecord, EnrichError> {
    proposal.validate_provenance()?;
    let record = Archive::open(root)?.prepare(proposal)?;
    commit_one(root, record)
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
    commit_one(root, record)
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

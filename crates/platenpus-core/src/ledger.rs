use platenpus_contracts::{
    AssertionRecord, CaptureRecord, ChannelPlane, Contract, ContractError, EvaluationRunRecord,
    ExportIntentAndReceipt, ItemGeometryRecord, PlaneRole, RecordId, RenderRepairRecord,
    Sha256Digest,
};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::value::RawValue;
use std::path::Path;

use crate::verify::ArchiveIssue;
use crate::{CoreError, fsx};
use fsx::LedgerLine;

#[derive(Debug, Clone, PartialEq)]
pub enum LedgerRecord {
    Capture(Box<CaptureRecord>),
    Geometry(Box<ItemGeometryRecord>),
    Render(Box<RenderRepairRecord>),
    Assertion(Box<AssertionRecord>),
    Export(Box<ExportIntentAndReceipt>),
    Evaluation(Box<EvaluationRunRecord>),
}

#[derive(Debug, Deserialize)]
struct SchemaProbe {
    schema_version: Contract,
}

impl LedgerRecord {
    pub fn to_raw(&self) -> Result<Box<RawValue>, CoreError> {
        let raw = match self {
            Self::Capture(record) => serde_json::value::to_raw_value(record.as_ref()),
            Self::Geometry(record) => serde_json::value::to_raw_value(record.as_ref()),
            Self::Render(record) => serde_json::value::to_raw_value(record.as_ref()),
            Self::Assertion(record) => serde_json::value::to_raw_value(record.as_ref()),
            Self::Export(record) => serde_json::value::to_raw_value(record.as_ref()),
            Self::Evaluation(record) => serde_json::value::to_raw_value(record.as_ref()),
        };
        raw.map_err(CoreError::Json)
    }

    pub fn from_json(text: &str) -> Result<Self, CoreError> {
        let probe: SchemaProbe =
            serde_json::from_str(text).map_err(|_| CoreError::UnknownContract(text.to_owned()))?;
        let record = match probe.schema_version {
            Contract::CaptureV1 => Self::Capture(Box::new(decode(text)?)),
            Contract::ItemGeometryV1 => Self::Geometry(Box::new(decode(text)?)),
            Contract::RenderRepairV1 => Self::Render(Box::new(decode(text)?)),
            Contract::AssertionV1 => Self::Assertion(Box::new(decode(text)?)),
            Contract::ExportReceiptV1 => Self::Export(Box::new(decode(text)?)),
            Contract::EvaluationRunV1 => Self::Evaluation(Box::new(decode(text)?)),
        };
        Ok(record)
    }

    pub fn id(&self) -> &RecordId {
        match self {
            Self::Capture(record) => &record.id,
            Self::Geometry(record) => &record.id,
            Self::Render(record) => &record.id,
            Self::Assertion(record) => &record.id,
            Self::Export(record) => &record.id,
            Self::Evaluation(record) => &record.id,
        }
    }

    pub fn channel_planes(&self) -> &[ChannelPlane] {
        match self {
            Self::Capture(record) => &record.channel_planes,
            _ => &[],
        }
    }

    pub fn validated(self) -> Result<Self, ContractError> {
        self.validate().map(|()| self)
    }

    pub fn validate(&self) -> Result<(), ContractError> {
        match self {
            Self::Capture(record) => record.validate(),
            Self::Geometry(record) => record.validate(),
            Self::Render(record) => record.validate(),
            Self::Assertion(record) => record.validate(),
            Self::Export(record) => record.validate(),
            Self::Evaluation(record) => record.validate(),
        }
    }

    pub(crate) fn capture_references(&self) -> Vec<CaptureReference<'_>> {
        match self {
            Self::Geometry(geometry) => {
                let mut references = Vec::new();
                if let Some(region) = &geometry.front_region {
                    references.push(CaptureReference::hashed(
                        &region.capture_id,
                        PlaneMatcher::Primary,
                        Some(&region.capture_sha256),
                    ));
                }
                let back = &geometry.back_association;
                if let Some(capture_id) = &back.capture_id {
                    references.push(CaptureReference::hashed(
                        capture_id,
                        PlaneMatcher::Primary,
                        back.capture_sha256.as_ref(),
                    ));
                }
                references
            }
            Self::Render(render) => {
                let reference = &render.immutable_original_ref;
                let mut references = vec![CaptureReference::hashed(
                    &reference.capture_id,
                    PlaneMatcher::Primary,
                    Some(&reference.rgb_sha256),
                )];
                if let Some(ir) = &reference.ir_sha256 {
                    references.push(CaptureReference::hashed(
                        &reference.capture_id,
                        PlaneMatcher::Ir,
                        Some(ir),
                    ));
                }
                references
            }
            Self::Assertion(assertion) => assertion
                .evidence
                .as_ref()
                .map(|evidence| vec![CaptureReference::any(&evidence.capture_id)])
                .unwrap_or_default(),
            Self::Capture(_) | Self::Export(_) | Self::Evaluation(_) => Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PlaneMatcher {
    Any,
    Primary,
    Ir,
}

impl PlaneMatcher {
    pub(crate) const fn matches(self, role: PlaneRole) -> bool {
        match self {
            Self::Any => true,
            Self::Primary => matches!(
                role,
                PlaneRole::Rgb | PlaneRole::Gray | PlaneRole::RawOriginal
            ),
            Self::Ir => matches!(role, PlaneRole::Ir),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct CaptureReference<'a> {
    pub capture_id: &'a RecordId,
    pub matcher: PlaneMatcher,
    pub sha256: Option<&'a Sha256Digest>,
}

impl<'a> CaptureReference<'a> {
    fn hashed(
        capture_id: &'a RecordId,
        matcher: PlaneMatcher,
        sha256: Option<&'a Sha256Digest>,
    ) -> Self {
        Self {
            capture_id,
            matcher,
            sha256,
        }
    }

    fn any(capture_id: &'a RecordId) -> Self {
        Self {
            capture_id,
            matcher: PlaneMatcher::Any,
            sha256: None,
        }
    }
}

fn decode<T: DeserializeOwned>(text: &str) -> Result<T, CoreError> {
    serde_json::from_str(text).map_err(CoreError::Json)
}

fn chain_preimage(prev_entry_sha256: &Option<Sha256Digest>, record: &RawValue) -> Vec<u8> {
    let previous = prev_entry_sha256
        .as_ref()
        .map(Sha256Digest::as_str)
        .unwrap_or("");
    let body = record.get();
    let mut buffer = Vec::with_capacity(previous.len() + body.len() + 16);
    buffer.extend_from_slice(&(previous.len() as u64).to_le_bytes());
    buffer.extend_from_slice(previous.as_bytes());
    buffer.extend_from_slice(&(body.len() as u64).to_le_bytes());
    buffer.extend_from_slice(body.as_bytes());
    buffer
}

#[derive(Debug, Clone, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LedgerEntry {
    pub prev_entry_sha256: Option<Sha256Digest>,
    pub entry_sha256: Sha256Digest,
    pub record: Box<RawValue>,
}

impl LedgerEntry {
    pub fn seal(
        prev_entry_sha256: Option<Sha256Digest>,
        record: LedgerRecord,
    ) -> Result<Self, CoreError> {
        let raw = record.to_raw()?;
        Ok(Self {
            entry_sha256: fsx::hash_bytes(&chain_preimage(&prev_entry_sha256, &raw)),
            prev_entry_sha256,
            record: raw,
        })
    }

    pub fn parse(&self) -> Result<LedgerRecord, CoreError> {
        LedgerRecord::from_json(self.record.get())
    }

    pub fn self_hashed(&self) -> bool {
        fsx::hash_bytes(&chain_preimage(&self.prev_entry_sha256, &self.record)) == self.entry_sha256
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveManifest {
    pub format_version: u32,
    pub head_entry_sha256: Option<Sha256Digest>,
    pub record_count: usize,
}

pub const MANIFEST_FORMAT_VERSION: u32 = 1;

impl Default for ArchiveManifest {
    fn default() -> Self {
        Self::from_hashes(&[])
    }
}

impl ArchiveManifest {
    pub fn from_hashes(hashes: &[Sha256Digest]) -> Self {
        Self {
            format_version: MANIFEST_FORMAT_VERSION,
            head_entry_sha256: hashes.last().cloned(),
            record_count: hashes.len(),
        }
    }

    fn head_matches(&self, count: usize, hashes: &[Sha256Digest]) -> bool {
        match count {
            0 => self.head_entry_sha256.is_none(),
            _ => self.head_entry_sha256.as_ref() == hashes.get(count - 1),
        }
    }

    pub fn relation(&self, hashes: &[Sha256Digest]) -> ManifestRelation {
        if self.record_count == hashes.len() && self.head_matches(hashes.len(), hashes) {
            ManifestRelation::Current
        } else if self.record_count < hashes.len() && self.head_matches(self.record_count, hashes) {
            ManifestRelation::Behind
        } else {
            ManifestRelation::Mismatch
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManifestRelation {
    Current,
    Behind,
    Mismatch,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManifestState {
    Missing,
    Unreadable(String),
    UnsupportedVersion { found: u32, expected: u32 },
    Parsed(ArchiveManifest),
}

pub fn read_manifest_state(root: &Path) -> ManifestState {
    let manifest: ArchiveManifest = match fsx::read_json(&fsx::manifest_path(root)) {
        Ok(manifest) => manifest,
        Err(CoreError::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
            return ManifestState::Missing;
        }
        Err(error) => return ManifestState::Unreadable(error.to_string()),
    };
    match manifest.format_version {
        MANIFEST_FORMAT_VERSION => ManifestState::Parsed(manifest),
        found => ManifestState::UnsupportedVersion {
            found,
            expected: MANIFEST_FORMAT_VERSION,
        },
    }
}

impl ManifestState {
    pub fn declared_count(&self) -> Option<usize> {
        match self {
            Self::Parsed(manifest) => Some(manifest.record_count),
            Self::Missing | Self::Unreadable(_) | Self::UnsupportedVersion { .. } => None,
        }
    }
}

#[derive(Debug)]
pub enum LineOutcome {
    Parsed(LedgerEntry),
    Unparseable,
}

#[derive(Debug)]
pub struct ChainLine {
    pub number: usize,
    pub byte_offset: u64,
    pub outcome: LineOutcome,
    pub linked: bool,
    pub terminated: bool,
}

#[derive(Debug)]
pub struct Chain {
    pub lines: Vec<ChainLine>,
    pub manifest: ManifestState,
    pub fragment: Option<LedgerLine>,
}

impl Chain {
    pub fn depth(&self) -> usize {
        self.lines.len()
    }

    pub fn entries(&self) -> impl Iterator<Item = &LedgerEntry> {
        self.lines.iter().filter_map(|line| match &line.outcome {
            LineOutcome::Parsed(entry) => Some(entry),
            LineOutcome::Unparseable => None,
        })
    }

    pub fn hashes(&self) -> Vec<Sha256Digest> {
        self.entries()
            .map(|entry| entry.entry_sha256.clone())
            .collect()
    }

    pub fn valid_hashes(&self) -> Vec<Sha256Digest> {
        self.lines
            .iter()
            .filter(|line| line.linked)
            .filter_map(|line| match &line.outcome {
                LineOutcome::Parsed(entry) => Some(entry.entry_sha256.clone()),
                LineOutcome::Unparseable => None,
            })
            .collect()
    }

    pub fn records(&self) -> Result<Vec<LedgerRecord>, CoreError> {
        self.entries().map(LedgerEntry::parse).collect()
    }

    pub fn damage(&self) -> Vec<ArchiveIssue> {
        let last = self.depth();
        let mut issues: Vec<ArchiveIssue> = self
            .lines
            .iter()
            .filter_map(|line| self.line_damage(line, last))
            .collect();
        if let Some(fragment) = &self.fragment {
            issues.push(match self.torn_tail(fragment.number, false) {
                true => ArchiveIssue::TornLedgerTail {
                    line: fragment.number,
                    byte_offset: fragment.byte_offset,
                },
                false => ArchiveIssue::UnparseableEntry {
                    line: fragment.number,
                },
            });
        }
        issues
    }

    fn line_damage(&self, line: &ChainLine, last: usize) -> Option<ArchiveIssue> {
        match (&line.outcome, line.linked, line.terminated) {
            (LineOutcome::Parsed(_), true, true) => None,
            (LineOutcome::Parsed(_), true, false) => {
                Some(ArchiveIssue::UnterminatedLedgerTail { line: line.number })
            }
            (LineOutcome::Parsed(_), false, _) => {
                Some(ArchiveIssue::ChainMismatch { line: line.number })
            }
            _ if line.number == last && self.torn_tail(line.number, line.terminated) => {
                Some(ArchiveIssue::TornLedgerTail {
                    line: line.number,
                    byte_offset: line.byte_offset,
                })
            }
            (LineOutcome::Unparseable, _, _) => {
                Some(ArchiveIssue::UnparseableEntry { line: line.number })
            }
        }
    }

    fn torn_tail(&self, line: usize, terminated: bool) -> bool {
        match self.manifest.declared_count() {
            Some(count) => count + 1 == line,
            None => !terminated,
        }
    }

    pub fn manifest_issue(&self, chain_valid: bool) -> Option<ArchiveIssue> {
        let hashes = self.hashes();
        match &self.manifest {
            ManifestState::Missing => Some(ArchiveIssue::ManifestMissing),
            ManifestState::Unreadable(detail) => Some(ArchiveIssue::ManifestUnreadable {
                detail: detail.clone(),
            }),
            ManifestState::UnsupportedVersion { found, expected } => {
                Some(ArchiveIssue::ManifestVersionUnsupported {
                    found: *found,
                    expected: *expected,
                })
            }
            ManifestState::Parsed(manifest) => match manifest.relation(&hashes) {
                ManifestRelation::Current => None,
                ManifestRelation::Behind if chain_valid => {
                    Some(ArchiveIssue::ManifestBehindLedger {
                        manifest_seq: manifest.record_count,
                        ledger_seq: hashes.len(),
                    })
                }
                ManifestRelation::Behind | ManifestRelation::Mismatch => {
                    Some(ArchiveIssue::ManifestMismatch {
                        expected_head: manifest.head_entry_sha256.clone(),
                        found_head: hashes.last().cloned(),
                        expected_count: manifest.record_count,
                        found_count: hashes.len(),
                    })
                }
            },
        }
    }
}

pub fn read_chain(root: &Path) -> Result<Chain, CoreError> {
    let text = fsx::read_ledger_text(&fsx::ledger_path(root))?;
    let mut lines = Vec::with_capacity(text.lines.len() + 1);
    let mut previous: Option<Sha256Digest> = None;
    let mut anchored = true;
    for line in text.lines {
        let outcome = serde_json::from_slice::<LedgerEntry>(&line.bytes);
        let chained = chain_line(
            line.number,
            line.byte_offset,
            true,
            outcome,
            anchored,
            &mut previous,
        );
        anchored = matches!(chained.outcome, LineOutcome::Parsed(_));
        lines.push(chained);
    }
    let mut fragment = text.fragment;
    if let Some(tail) = &fragment
        && let Ok(entry) = serde_json::from_slice::<LedgerEntry>(&tail.bytes)
    {
        let chained = chain_line(
            lines.len() + 1,
            tail.byte_offset,
            false,
            Ok(entry),
            anchored,
            &mut previous,
        );
        lines.push(chained);
        fragment = None;
    }
    Ok(Chain {
        lines,
        manifest: read_manifest_state(root),
        fragment,
    })
}

fn chain_line(
    number: usize,
    byte_offset: u64,
    terminated: bool,
    outcome: Result<LedgerEntry, serde_json::Error>,
    anchored: bool,
    previous: &mut Option<Sha256Digest>,
) -> ChainLine {
    match outcome {
        Ok(entry) => {
            let previous_matches =
                !anchored || entry.prev_entry_sha256.as_ref() == previous.as_ref();
            let linked = previous_matches && entry.self_hashed();
            *previous = Some(entry.entry_sha256.clone());
            ChainLine {
                number,
                byte_offset,
                outcome: LineOutcome::Parsed(entry),
                linked,
                terminated,
            }
        }
        Err(_) => ChainLine {
            number,
            byte_offset,
            outcome: LineOutcome::Unparseable,
            linked: false,
            terminated,
        },
    }
}

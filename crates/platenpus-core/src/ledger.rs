use platenpus_contracts::{
    AssertionRecord, AssetDigestRef, CaptureRecord, Contract, ContractError, EvaluationRunRecord,
    ExportIntentAndReceipt, ItemGeometryRecord, PlaneRole, RecordId, RelativeAssetPath,
    RenderRepairRecord, Sha256Digest,
};
use serde::Deserialize;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::value::RawValue;
use std::num::NonZeroUsize;
use std::path::Path;

use crate::error::UnreadableCause;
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
struct SchemaProbe<'a> {
    #[serde(borrow)]
    schema_version: &'a RawValue,
}

fn schema_version_name(raw: &RawValue) -> String {
    match serde_json::from_str::<String>(raw.get()) {
        Ok(name) => name,
        Err(_) => raw.get().to_owned(),
    }
}

macro_rules! each_record {
    ($record:expr, $bound:ident => $body:expr) => {
        match $record {
            Self::Capture($bound) => $body,
            Self::Geometry($bound) => $body,
            Self::Render($bound) => $body,
            Self::Assertion($bound) => $body,
            Self::Export($bound) => $body,
            Self::Evaluation($bound) => $body,
        }
    };
}

impl LedgerRecord {
    pub fn to_raw(&self) -> Result<Box<RawValue>, CoreError> {
        each_record!(self, record => serde_json::value::to_raw_value(record.as_ref()))
            .map_err(CoreError::Json)
    }

    pub fn from_json(text: &str) -> Result<Self, CoreError> {
        let probe: SchemaProbe = serde_json::from_str(text).map_err(CoreError::Json)?;
        let contract = serde_json::from_str::<Contract>(probe.schema_version.get())
            .map_err(|_| CoreError::UnknownContract(schema_version_name(probe.schema_version)))?;
        let record = match contract {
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
        each_record!(self, record => &record.id)
    }

    pub fn validate(&self) -> Result<(), ContractError> {
        each_record!(self, record => record.validate())
    }

    pub(crate) fn asset_refs(&self) -> Vec<(fsx::AssetDir, AssetDigestRef)> {
        let digest_ref = |path: &RelativeAssetPath, sha256: &Sha256Digest| AssetDigestRef {
            path: path.clone(),
            sha256: sha256.clone(),
        };
        match self {
            Self::Capture(capture) => capture
                .channel_planes
                .iter()
                .map(|plane| (fsx::AssetDir::Raw, digest_ref(&plane.path, &plane.sha256)))
                .chain(
                    capture
                        .icc_profile_ref
                        .iter()
                        .map(|profile| (fsx::AssetDir::Profiles, profile.clone())),
                )
                .collect(),
            Self::Render(render) => render
                .preview_path
                .iter()
                .map(|path| {
                    (
                        fsx::AssetDir::Preview,
                        digest_ref(path, &render.output_artifacts.preview_srgb_sha256),
                    )
                })
                .collect(),
            Self::Export(receipt) => receipt
                .retained_payload_path
                .iter()
                .map(|path| {
                    (
                        fsx::AssetDir::ExportSpool,
                        digest_ref(path, &receipt.payload_sha256),
                    )
                })
                .collect(),
            Self::Geometry(_) | Self::Assertion(_) | Self::Evaluation(_) => Vec::new(),
        }
    }

    pub(crate) fn capture_references(&self) -> Vec<CaptureReference<'_>> {
        match self {
            Self::Geometry(geometry) => {
                let mut references = Vec::new();
                if let Some(region) = &geometry.front_region {
                    references.push(CaptureReference::hashed(
                        &region.capture.capture_id,
                        PlaneMatcher::Primary,
                        &region.capture.sha256,
                    ));
                }
                if let Some(capture) = &geometry.back_association.capture {
                    references.push(CaptureReference::hashed(
                        &capture.capture_id,
                        PlaneMatcher::Primary,
                        &capture.sha256,
                    ));
                }
                references.extend(
                    geometry
                        .back_association
                        .candidate_alternatives
                        .iter()
                        .map(|candidate| CaptureReference::exists(&candidate.capture_id)),
                );
                references
            }
            Self::Render(render) => {
                let reference = &render.immutable_original_ref;
                let mut references = vec![CaptureReference::hashed(
                    &reference.capture_id,
                    PlaneMatcher::Primary,
                    &reference.rgb_sha256,
                )];
                if let Some(ir) = &reference.ir_sha256 {
                    references.push(CaptureReference::hashed(
                        &reference.capture_id,
                        PlaneMatcher::Ir,
                        ir,
                    ));
                }
                references
            }
            Self::Assertion(assertion) => assertion
                .evidence
                .as_ref()
                .map(|evidence| vec![CaptureReference::exists(&evidence.capture_id)])
                .unwrap_or_default(),
            Self::Capture(_) | Self::Export(_) | Self::Evaluation(_) => Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PlaneMatcher {
    Primary,
    Ir,
}

impl PlaneMatcher {
    pub(crate) const fn matches(self, role: PlaneRole) -> bool {
        match self {
            Self::Primary => role.is_primary(),
            Self::Ir => matches!(role, PlaneRole::Ir),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum ReferenceCheck<'a> {
    ExistsOnly,
    Digest {
        matcher: PlaneMatcher,
        sha256: &'a Sha256Digest,
    },
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct CaptureReference<'a> {
    pub capture_id: &'a RecordId,
    pub check: ReferenceCheck<'a>,
}

impl<'a> CaptureReference<'a> {
    fn hashed(capture_id: &'a RecordId, matcher: PlaneMatcher, sha256: &'a Sha256Digest) -> Self {
        Self {
            capture_id,
            check: ReferenceCheck::Digest { matcher, sha256 },
        }
    }

    fn exists(capture_id: &'a RecordId) -> Self {
        Self {
            capture_id,
            check: ReferenceCheck::ExistsOnly,
        }
    }
}

fn decode<T: DeserializeOwned>(text: &str) -> Result<T, CoreError> {
    serde_json::from_str(text).map_err(CoreError::Json)
}

fn chain_preimage(
    prev_entry_sha256: &Option<Sha256Digest>,
    record: &RawValue,
    batch_record_count: Option<NonZeroUsize>,
) -> Vec<u8> {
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
    if let Some(count) = batch_record_count {
        buffer.extend_from_slice(&(count.get() as u64).to_le_bytes());
    }
    buffer
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub struct JsonRecord(Box<RawValue>);

impl JsonRecord {
    pub fn new(raw: Box<RawValue>) -> Self {
        Self(raw)
    }

    pub fn get(&self) -> &str {
        self.0.get()
    }

    pub fn as_raw(&self) -> &RawValue {
        &self.0
    }
}

impl PartialEq for JsonRecord {
    fn eq(&self, other: &Self) -> bool {
        self.get() == other.get()
    }
}

impl Eq for JsonRecord {}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LedgerEntry {
    prev_entry_sha256: Option<Sha256Digest>,
    entry_sha256: Sha256Digest,
    record: JsonRecord,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    batch_record_count: Option<NonZeroUsize>,
}

impl LedgerEntry {
    pub fn seal(
        prev_entry_sha256: Option<Sha256Digest>,
        record: LedgerRecord,
    ) -> Result<Self, CoreError> {
        Ok(Self::seal_raw(prev_entry_sha256, record.to_raw()?))
    }

    pub fn seal_raw(prev_entry_sha256: Option<Sha256Digest>, record: Box<RawValue>) -> Self {
        Self::seal_raw_with_batch(prev_entry_sha256, record, None)
    }

    pub(crate) fn seal_batch_tail(
        prev_entry_sha256: Option<Sha256Digest>,
        record: LedgerRecord,
        batch_record_count: NonZeroUsize,
    ) -> Result<Self, CoreError> {
        Ok(Self::seal_raw_with_batch(
            prev_entry_sha256,
            record.to_raw()?,
            Some(batch_record_count),
        ))
    }

    fn seal_raw_with_batch(
        prev_entry_sha256: Option<Sha256Digest>,
        record: Box<RawValue>,
        batch_record_count: Option<NonZeroUsize>,
    ) -> Self {
        let entry_sha256 = fsx::hash_bytes(&chain_preimage(
            &prev_entry_sha256,
            &record,
            batch_record_count,
        ));
        Self {
            entry_sha256,
            prev_entry_sha256,
            record: JsonRecord::new(record),
            batch_record_count,
        }
    }

    pub fn prev_entry_sha256(&self) -> Option<&Sha256Digest> {
        self.prev_entry_sha256.as_ref()
    }

    pub fn entry_sha256(&self) -> &Sha256Digest {
        &self.entry_sha256
    }

    pub fn record_raw(&self) -> &RawValue {
        self.record.as_raw()
    }

    pub fn self_hashed(&self) -> bool {
        fsx::hash_bytes(&chain_preimage(
            &self.prev_entry_sha256,
            self.record.as_raw(),
            self.batch_record_count,
        )) == self.entry_sha256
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

    pub fn relation(&self, hashes: &[Sha256Digest], commit_size: usize) -> ManifestRelation {
        let behind_by = hashes.len().saturating_sub(self.record_count);
        if self.record_count <= hashes.len() && self.head_matches(self.record_count, hashes) {
            return match behind_by {
                0 => ManifestRelation::Current,
                count if count == commit_size => ManifestRelation::Behind,
                _ => ManifestRelation::Mismatch,
            };
        }
        ManifestRelation::Mismatch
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
    Unreadable(UnreadableCause),
    UnsupportedVersion { found: u32, expected: u32 },
    Parsed(ArchiveManifest),
}

#[derive(Debug, Deserialize)]
struct ManifestVersionProbe {
    format_version: u32,
}

pub fn read_manifest_state(root: &Path) -> Result<ManifestState, CoreError> {
    let path = fsx::manifest_path(root);
    fsx::require_regular(&path)?;
    let bytes = match std::fs::read(&path) {
        Ok(bytes) => bytes,
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ManifestState::Missing);
        }
        Err(source) => return Ok(ManifestState::Unreadable(UnreadableCause::of(&source))),
    };
    let probe: ManifestVersionProbe = match serde_json::from_slice(&bytes) {
        Ok(probe) => probe,
        Err(_) => return Ok(ManifestState::Unreadable(UnreadableCause::InvalidJson)),
    };
    if probe.format_version != MANIFEST_FORMAT_VERSION {
        return Ok(ManifestState::UnsupportedVersion {
            found: probe.format_version,
            expected: MANIFEST_FORMAT_VERSION,
        });
    }
    match serde_json::from_slice(&bytes) {
        Ok(manifest) => Ok(ManifestState::Parsed(manifest)),
        Err(_) => Ok(ManifestState::Unreadable(UnreadableCause::InvalidJson)),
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
    Parsed {
        entry: LedgerEntry,
        record: Option<LedgerRecord>,
    },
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

impl ChainLine {
    pub fn entry(&self) -> Option<&LedgerEntry> {
        match &self.outcome {
            LineOutcome::Parsed { entry, .. } => Some(entry),
            LineOutcome::Unparseable => None,
        }
    }

    pub fn decoded(&self) -> Option<&LedgerRecord> {
        match &self.outcome {
            LineOutcome::Parsed {
                record: Some(record),
                ..
            } => Some(record),
            LineOutcome::Parsed { record: None, .. } | LineOutcome::Unparseable => None,
        }
    }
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
        self.lines.iter().filter_map(ChainLine::entry)
    }

    pub fn decoded(&self) -> impl Iterator<Item = (usize, &LedgerEntry, &LedgerRecord)> {
        self.lines
            .iter()
            .filter_map(|line| Some((line.number, line.entry()?, line.decoded()?)))
    }

    pub fn valid_hashes(&self) -> Vec<Sha256Digest> {
        self.lines
            .iter()
            .take_while(|line| line.linked && line.decoded().is_some())
            .filter_map(|line| line.entry())
            .map(|entry| entry.entry_sha256().clone())
            .collect()
    }

    pub fn records(&self) -> Vec<&LedgerRecord> {
        self.lines.iter().filter_map(ChainLine::decoded).collect()
    }

    pub fn damage(&self) -> Vec<ArchiveIssue> {
        let last = self.depth();
        let mut issues: Vec<ArchiveIssue> = self
            .lines
            .iter()
            .filter_map(|line| self.line_damage(line, last))
            .collect();
        issues.extend(
            self.lines
                .iter()
                .filter(|line| line.entry().is_some() && line.decoded().is_none())
                .map(|line| ArchiveIssue::UnparseableEntry { line: line.number }),
        );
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
        let parsed = matches!(line.outcome, LineOutcome::Parsed { .. });
        match (parsed, line.linked, line.terminated) {
            (true, true, true) => None,
            (true, true, false) => Some(ArchiveIssue::UnterminatedLedgerTail { line: line.number }),
            (true, false, _) => Some(ArchiveIssue::ChainMismatch { line: line.number }),
            _ if line.number == last
                && self.fragment.is_none()
                && self.torn_tail(line.number, line.terminated) =>
            {
                Some(ArchiveIssue::TornLedgerTail {
                    line: line.number,
                    byte_offset: line.byte_offset,
                })
            }
            (false, _, _) => Some(ArchiveIssue::UnparseableEntry { line: line.number }),
        }
    }

    fn torn_tail(&self, line: usize, terminated: bool) -> bool {
        match self.manifest.declared_count() {
            Some(count) => count + 1 == line,
            None => !terminated,
        }
    }

    pub fn audit(&self) -> ChainAudit {
        let hashes = self.valid_hashes();
        let damage = self.damage();
        let manifest = self.manifest_issue(&hashes, &damage);
        ChainAudit {
            hashes,
            damage,
            manifest,
        }
    }

    fn manifest_issue(
        &self,
        hashes: &[Sha256Digest],
        damage: &[ArchiveIssue],
    ) -> Option<ArchiveIssue> {
        let commit_size = self
            .lines
            .last()
            .and_then(ChainLine::entry)
            .and_then(|entry| entry.batch_record_count)
            .map_or(1, NonZeroUsize::get);
        match &self.manifest {
            ManifestState::Missing => Some(ArchiveIssue::ManifestMissing),
            ManifestState::Unreadable(cause) => {
                Some(ArchiveIssue::ManifestUnreadable { cause: *cause })
            }
            ManifestState::UnsupportedVersion { found, expected } => {
                Some(ArchiveIssue::ManifestVersionUnsupported {
                    found: *found,
                    expected: *expected,
                })
            }
            ManifestState::Parsed(manifest) => match manifest.relation(hashes, commit_size) {
                ManifestRelation::Current => None,
                ManifestRelation::Behind if self.is_linked(damage) => {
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

    fn is_linked(&self, damage: &[ArchiveIssue]) -> bool {
        damage
            .iter()
            .all(|issue| matches!(issue, ArchiveIssue::UnterminatedLedgerTail { .. }))
            && self
                .lines
                .iter()
                .all(|line| line.linked && line.decoded().is_some())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainAudit {
    pub hashes: Vec<Sha256Digest>,
    pub damage: Vec<ArchiveIssue>,
    pub manifest: Option<ArchiveIssue>,
}

impl ChainAudit {
    pub fn first(&self) -> Option<&ArchiveIssue> {
        self.damage.first().or(self.manifest.as_ref())
    }

    pub fn issues(&self) -> Vec<ArchiveIssue> {
        self.damage
            .iter()
            .cloned()
            .chain(self.manifest.iter().cloned())
            .collect()
    }
}

pub fn read_chain(root: &Path) -> Result<Chain, CoreError> {
    let text = fsx::read_ledger_text(&fsx::ledger_path(root))?;
    let mut lines = Vec::with_capacity(text.lines.len() + 1);
    let mut previous: Option<Sha256Digest> = None;
    let mut anchored = true;
    for line in text.lines {
        let entry = serde_json::from_slice::<LedgerEntry>(&line.bytes).ok();
        let chained = chain_line(
            line.number,
            line.byte_offset,
            true,
            entry,
            anchored,
            &mut previous,
        );
        anchored = matches!(chained.outcome, LineOutcome::Parsed { .. });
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
            Some(entry),
            anchored,
            &mut previous,
        );
        lines.push(chained);
        fragment = None;
    }
    Ok(Chain {
        lines,
        manifest: read_manifest_state(root)?,
        fragment,
    })
}

fn chain_line(
    number: usize,
    byte_offset: u64,
    terminated: bool,
    entry: Option<LedgerEntry>,
    anchored: bool,
    previous: &mut Option<Sha256Digest>,
) -> ChainLine {
    match entry {
        Some(entry) => {
            let previous_matches =
                !anchored || entry.prev_entry_sha256.as_ref() == previous.as_ref();
            let linked = previous_matches && entry.self_hashed();
            let record = LedgerRecord::from_json(entry.record_raw().get()).ok();
            *previous = Some(entry.entry_sha256.clone());
            ChainLine {
                number,
                byte_offset,
                outcome: LineOutcome::Parsed { entry, record },
                linked,
                terminated,
            }
        }
        None => ChainLine {
            number,
            byte_offset,
            outcome: LineOutcome::Unparseable,
            linked: false,
            terminated,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicU64, Ordering};

    static CHAIN_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn geometry(id: &str, revision: u32) -> LedgerRecord {
        let text = json!({
            "schema_version": "item_geometry.v1",
            "id": id,
            "revision": revision,
            "producer_version": "platenpus-crop/0.1.0",
            "logical_item_id": "item_link",
            "item_kind": "print",
            "sequence_index": 1,
            "front_region": {
                "capture": { "capture_id": "cap_link", "sha256": format!("sha256:{}", "1".repeat(64)) },
                "coordinate_space": "source_raw",
                "polygon_px": [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
                "rotation_deg": 0.0,
                "source_to_canonical_3x3": [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
                "retained_border_intent": "tight_content",
                "output_dimensions_px": null
            },
            "back_association": {
                "status": "none_captured",
                "capture": null,
                "polygon_px": null,
                "rotation_deg": null,
                "pair_confidence": null,
                "flip_model_used": "none",
                "candidate_alternatives": []
            },
            "review_state": "confirmed"
        })
        .to_string();
        LedgerRecord::from_json(&text).expect("geometry")
    }

    fn chain(lines: &[String]) -> Chain {
        let dir = std::env::temp_dir().join(format!(
            "platenpus-ledger-chain-{}-{}",
            std::process::id(),
            CHAIN_COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(dir.join("archive")).expect("scratch");
        let mut text = lines.join("\n");
        text.push('\n');
        std::fs::write(dir.join("archive/ledger.jsonl"), text).expect("ledger");
        fsx::write_json_atomic(
            &dir.join("archive/manifest.json"),
            &ArchiveManifest::default(),
        )
        .expect("manifest");
        let rebuilt = read_chain(&dir).expect("chain");
        let _ = std::fs::remove_dir_all(&dir);
        rebuilt
    }

    fn sealed(previous: Option<Sha256Digest>, record: LedgerRecord) -> (String, Sha256Digest) {
        let entry = LedgerEntry::seal(previous, record).expect("seal");
        let digest = entry.entry_sha256().clone();
        (serde_json::to_string(&entry).expect("json"), digest)
    }

    fn hashes(count: usize) -> Vec<Sha256Digest> {
        (0..count)
            .map(|index| Sha256Digest::from_hex(&format!("{:064x}", index + 1)).expect("digest"))
            .collect()
    }

    #[test]
    fn a_manifest_is_only_ever_one_entry_behind() {
        let full = hashes(4);
        let at = |count: usize| ArchiveManifest::from_hashes(&full[..count]);
        assert_eq!(at(4).relation(&full, 1), ManifestRelation::Current);
        assert_eq!(at(3).relation(&full, 1), ManifestRelation::Behind);
        for stale in [0, 1, 2] {
            assert_eq!(
                at(stale).relation(&full, 1),
                ManifestRelation::Mismatch,
                "a {stale}-entry manifest is more than one behind"
            );
        }
        let mut foreign = full.clone();
        foreign[3] = Sha256Digest::from_hex(&"9".repeat(64)).expect("digest");
        assert_eq!(at(4).relation(&foreign, 1), ManifestRelation::Mismatch);
        assert_eq!(at(3).relation(&foreign[..3], 1), ManifestRelation::Current);
    }

    #[test]
    fn valid_hashes_stop_at_the_first_unlinked_line() {
        let (first, first_hash) = sealed(None, geometry("geom_1", 1));
        let (second, second_hash) = sealed(Some(first_hash.clone()), geometry("geom_2", 2));
        let (third, third_hash) = sealed(Some(second_hash.clone()), geometry("geom_3", 3));
        assert_eq!(
            chain(&[first.clone(), second.clone(), third]).valid_hashes(),
            [first_hash.clone(), second_hash.clone(), third_hash.clone()]
        );
        let tampered = second.replace("geom_2", "geom_x");
        let rebuilt = chain(&[first, tampered]);
        assert_eq!(rebuilt.valid_hashes(), [first_hash]);
        assert_eq!(rebuilt.entries().count(), 2);
        assert!(!rebuilt.valid_hashes().contains(&third_hash));
    }

    #[test]
    fn a_terminated_unparseable_line_before_a_fragment_is_not_a_torn_tail() {
        let (first, _) = sealed(None, geometry("geom_1", 1));
        let mut rebuilt = chain(&[first, "{\"broken\":true}".to_owned()]);
        rebuilt.fragment = Some(LedgerLine {
            number: 3,
            byte_offset: 4096,
            bytes: b"{\"torn\":true".to_vec(),
        });
        let issues = rebuilt.damage();
        assert_eq!(
            issues,
            [
                ArchiveIssue::UnparseableEntry { line: 2 },
                ArchiveIssue::UnparseableEntry { line: 3 },
            ],
            "{issues:?}"
        );
        assert!(
            !issues
                .iter()
                .any(|issue| matches!(issue, ArchiveIssue::TornLedgerTail { .. }))
        );
    }

    #[test]
    fn a_decoded_record_is_visible_without_a_second_parse() {
        let (first, first_hash) = sealed(None, geometry("geom_1", 1));
        let rebuilt = chain(&[first]);
        assert_eq!(rebuilt.decoded().count(), 1);
        let (_, entry, record) = rebuilt.decoded().next().expect("decoded");
        assert_eq!(entry.entry_sha256(), &first_hash);
        assert_eq!(record.id().as_str(), "geom_1");
        assert_eq!(rebuilt.decoded().count(), 1);
    }

    #[test]
    fn the_chain_preimage_is_pinned_to_golden_vectors() {
        let first = LedgerEntry::seal(None, geometry("geom_golden", 1)).expect("first");
        let second = LedgerEntry::seal(
            Some(first.entry_sha256().clone()),
            geometry("geom_golden_next", 2),
        )
        .expect("second");
        assert_eq!(first.record_raw().get(), GOLDEN_RECORD);
        assert_eq!(
            first.entry_sha256().as_str(),
            "sha256:ae863f3cd14470543cbcefd9b45710d70f271c98f0eaf2ac1fa633bf22f63c5b"
        );
        assert_eq!(
            second.entry_sha256().as_str(),
            "sha256:5d2a576471fa3377f02e468e77961a442f7a813771e5f176968ae5d9a3281a37"
        );
    }

    const GOLDEN_RECORD: &str = r#"{"schema_version":"item_geometry.v1","id":"geom_golden","revision":1,"producer_version":"platenpus-crop/0.1.0","logical_item_id":"item_link","item_kind":"print","sequence_index":1,"front_region":{"capture":{"capture_id":"cap_link","sha256":"sha256:1111111111111111111111111111111111111111111111111111111111111111"},"coordinate_space":"source_raw","polygon_px":[[0.0,0.0],[1.0,0.0],[1.0,1.0],[0.0,1.0]],"rotation_deg":0.0,"source_to_canonical_3x3":[1.0,0.0,0.0,0.0,1.0,0.0,0.0,0.0,1.0],"retained_border_intent":"tight_content","output_dimensions_px":null},"back_association":{"status":"none_captured","capture":null,"polygon_px":null,"rotation_deg":null,"pair_confidence":null,"flip_model_used":"none","candidate_alternatives":[]},"review_state":"confirmed"}"#;

    #[test]
    fn from_json_names_malformed_and_unknown_contracts() {
        assert!(matches!(
            LedgerRecord::from_json("{\"schema_version\":\"future.v9\"}"),
            Err(CoreError::UnknownContract(version)) if version == "future.v9"
        ));
        assert!(matches!(
            LedgerRecord::from_json("{not json"),
            Err(CoreError::Json(_))
        ));
        assert!(matches!(
            LedgerRecord::from_json("{\"id\":\"x\"}"),
            Err(CoreError::Json(_))
        ));
        assert!(matches!(
            LedgerRecord::from_json("{\"schema_version\":7}"),
            Err(CoreError::UnknownContract(_))
        ));
    }
}

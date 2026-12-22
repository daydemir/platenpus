pub mod escl_support;

use platenpus_contracts::{
    BatchId, CaptureRecord, PhysicalSide, ProducerVersion, RecordId, Sha256Digest, UtcTimestamp,
};
use platenpus_core::{
    ArchiveManifest, Attachment, IngestRequest, LedgerEntry, LedgerRecord, SealedReceipt,
    SidecarDir, append, ingest_file, init,
};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static SANDBOX_COUNTER: AtomicU64 = AtomicU64::new(0);

pub fn sandbox(label: &str) -> PathBuf {
    let counter = SANDBOX_COUNTER.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "platenpus-{label}-{}-{counter}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("sandbox");
    root
}

pub struct WorkedBox {
    pub root: PathBuf,
    pub front_sha: Sha256Digest,
    pub back_sha: Sha256Digest,
    pub preview_path: String,
    pub payload_path: String,
}

pub const ICC_BYTES: &[u8] = b"icc-profile";

pub fn sidecar_source(root: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = root.join(name);
    std::fs::write(&path, bytes).expect("sidecar source");
    path
}

pub fn icc_path() -> String {
    format!("profiles/{}", digest_of(ICC_BYTES).hex())
}
pub const PREVIEW_BYTES: &[u8] = b"preview-bytes";
pub const PAYLOAD_BYTES: &[u8] = b"retained-export-payload";

pub fn preview_path() -> String {
    format!("preview/{}", digest_of(PREVIEW_BYTES).hex())
}

pub fn payload_path() -> String {
    format!("export_spool/{}", digest_of(PAYLOAD_BYTES).hex())
}

impl WorkedBox {
    pub fn seeded(name: &str) -> Self {
        let root = sandbox(name);
        init(&root).expect("init");
        let front = tiff_rgb(0x11, 0x00);
        let back = tiff_rgb(0x22, 0x40);
        let front_sha = digest_of(&front);
        let back_sha = digest_of(&back);
        let preview = sidecar_source(&root, "preview.jpg", PREVIEW_BYTES);
        let payload = sidecar_source(&root, "payload.jpg", PAYLOAD_BYTES);
        let profile = root.join("incoming-profile.icc");
        std::fs::write(&profile, ICC_BYTES).expect("profile");
        for request in [
            ingest(&root, "cap_front_01.tif", &front, "cap_front_01"),
            ingest(&root, "cap_back_01.tif", &back, "cap_back_01"),
        ] {
            ingest_file(
                &root,
                IngestRequest {
                    icc_profile: Some(profile.clone()),
                    ..request
                },
            )
            .expect("ingest capture");
        }
        let _ = std::fs::remove_file(&profile);
        for record in records(&front_sha, &back_sha, &digest_of(PAYLOAD_BYTES)) {
            let attachments = sidecar_attachments(&record, &preview, &payload);
            append(&root, record, &attachments).expect("append");
        }
        Self {
            root,
            front_sha,
            back_sha,
            preview_path: preview_path(),
            payload_path: payload_path(),
        }
    }

    pub fn report(&self) -> platenpus_core::VerificationReport {
        platenpus_core::verify(&self.root, None).expect("verify")
    }

    pub fn ok(&self) -> bool {
        self.report().ok
    }

    pub fn summary(&self) -> platenpus_core::ArchiveSummary {
        self.summary_result().expect("status")
    }

    pub fn summary_result(
        &self,
    ) -> Result<platenpus_core::ArchiveSummary, platenpus_core::CoreError> {
        platenpus_core::status(&self.root)
    }

    pub fn records(&self) -> Vec<LedgerRecord> {
        ledger_records(&self.root)
    }

    pub fn entries(&self) -> Vec<LedgerEntry> {
        self.entries_result().expect("entries")
    }

    pub fn entries_result(&self) -> Result<Vec<LedgerEntry>, platenpus_core::CoreError> {
        platenpus_core::entries(&self.root)
    }

    pub fn repair(&self) -> Result<platenpus_core::RepairReceipt, platenpus_core::CoreError> {
        platenpus_core::repair_manifest(&self.root, None)
    }

    pub fn raw(&self, digest: &Sha256Digest) -> PathBuf {
        self.root.join("archive/raw").join(digest.hex())
    }

    pub fn manifest(&self) -> PathBuf {
        self.root.join("archive/manifest.json")
    }

    pub fn ledger(&self) -> PathBuf {
        self.root.join("archive/ledger.jsonl")
    }

    pub fn sealed(&self, entry: &LedgerEntry) {
        seal_into_root(&self.root, entry);
    }

    pub fn seal(&self, record: LedgerRecord) {
        let previous = platenpus_core::entries(&self.root)
            .expect("entries")
            .last()
            .map(|entry| entry.entry_sha256().clone());
        self.sealed(&LedgerEntry::seal(previous, record).expect("seal"));
    }
}

impl Drop for WorkedBox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

pub fn seal_into_root(root: &Path, entry: &LedgerEntry) {
    let ledger = root.join("archive/ledger.jsonl");
    let mut text = std::fs::read(&ledger).expect("ledger");
    text.extend_from_slice(serde_json::to_string(entry).expect("entry").as_bytes());
    text.push(b'\n');
    std::fs::write(&ledger, &text).expect("sealed ledger");
    let count = text.iter().filter(|byte| **byte == b'\n').count();
    std::fs::write(
        root.join("archive/manifest.json"),
        serde_json::json!({
            "format_version": 1,
            "head_entry_sha256": entry.entry_sha256(),
            "record_count": count,
        })
        .to_string(),
    )
    .expect("manifest");
}

pub fn digest_of(bytes: &[u8]) -> Sha256Digest {
    Sha256Digest::from_bytes(Sha256::digest(bytes).into())
}

pub fn captured(receipt: &SealedReceipt) -> CaptureRecord {
    serde_json::from_str(receipt.record_raw().get()).expect("capture record")
}

pub fn capture_value(id: &str, path: &str, sha: &Sha256Digest) -> serde_json::Value {
    let record = CaptureRecord {
        schema_version: platenpus_contracts::Contract::CaptureV1,
        id: RecordId::new(id).expect("id"),
        revision: platenpus_contracts::Revision::new(1).expect("revision"),
        producer_version: ProducerVersion::new("platenpus-cli/0.1.0").expect("producer"),
        batch_id: BatchId::new("batch_ingest").expect("batch"),
        physical_side: PhysicalSide::Front,
        pass_index: None,
        acquisition_kind: platenpus_contracts::AcquisitionKind::FileIngest,
        device: None,
        backend: None,
        requested_settings: None,
        actual_settings: None,
        dimensions_px: None,
        effective_bit_depth: None,
        container_bit_depth: None,
        transfer_function: None,
        icc_profile_ref: None,
        black_level_ref: None,
        white_level_ref: None,
        channel_planes: vec![platenpus_contracts::ChannelPlane {
            role: platenpus_contracts::PlaneRole::RawOriginal,
            channel_order: platenpus_contracts::ChannelOrder::Unknown,
            path: platenpus_contracts::RelativeAssetPath::new(path).expect("path"),
            original_filename: platenpus_contracts::NonBlankText::new("cap.tif").expect("name"),
            sha256: sha.clone(),
        }],
        completion_state: platenpus_contracts::CompletionState::Completed,
        captured_at_utc: timeline(),
    };
    serde_json::to_value(record).expect("capture json")
}

pub fn asset_path(digest: &Sha256Digest) -> String {
    format!("raw/{}", digest.hex())
}

fn tiff_rgb(seed: u8, band: u8) -> Vec<u8> {
    let mut bytes = b"II\x2a\x00\x08\x00\x00\x00front_rgb_plane".to_vec();
    bytes.extend([seed, band]);
    bytes
}

pub fn records(
    front: &Sha256Digest,
    back: &Sha256Digest,
    payload: &Sha256Digest,
) -> Vec<LedgerRecord> {
    let boxed = Template {
        front_sha: front.as_str().to_owned(),
        back_sha: back.as_str().to_owned(),
        payload_sha: payload.as_str().to_owned(),
        preview_sha: digest_of(PREVIEW_BYTES).as_str().to_owned(),
        preview_path: preview_path(),
        payload_path: payload_path(),
    };
    TEMPLATE
        .trim()
        .lines()
        .map(|line| boxed.fill(line))
        .map(|line| LedgerRecord::from_json(&line).expect("record"))
        .collect()
}

pub fn sidecar_attachments(
    record: &LedgerRecord,
    preview: &Path,
    payload: &Path,
) -> Vec<Attachment> {
    match record {
        LedgerRecord::Render(render) if render.preview_path.is_some() => {
            vec![Attachment::new(SidecarDir::Preview, preview)]
        }
        LedgerRecord::Export(receipt) if receipt.retained_payload_path.is_some() => {
            vec![Attachment::new(SidecarDir::ExportSpool, payload)]
        }
        _ => Vec::new(),
    }
}

struct Template {
    front_sha: String,
    back_sha: String,
    payload_sha: String,
    preview_sha: String,
    preview_path: String,
    payload_path: String,
}

impl Template {
    fn fill(&self, line: &str) -> String {
        line.replace("{front_sha}", &self.front_sha)
            .replace("{back_sha}", &self.back_sha)
            .replace("{payload_sha}", &self.payload_sha)
            .replace("{payload_path}", &self.payload_path)
            .replace("{preview_sha}", &self.preview_sha)
            .replace("{preview_path}", &self.preview_path)
    }
}

pub fn hardware_capture() -> CaptureRecord {
    let plane = format!("raw/{}", digest_of(b"hw").hex());
    let capture = fill(
        HARDWARE,
        &[("{plane}", &plane), ("{sha}", digest_of(b"hw").as_str())],
    );
    let record: CaptureRecord = serde_json::from_str(&capture).expect("hardware capture");
    record.validate().expect("hardware capture");
    record
}

pub struct Fact<'a> {
    pub id: &'a str,
    pub digest: &'a Sha256Digest,
}

impl<'a> Fact<'a> {
    pub fn new(id: &'a str, digest: &'a Sha256Digest) -> Self {
        Self { id, digest }
    }
}

fn fill(template: &str, pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .fold(template.to_owned(), |text, (needle, value)| {
            text.replace(needle, value)
        })
}

pub fn geometry_record(
    id: &str,
    revision: u32,
    item: &str,
    front: Fact<'_>,
    back: Option<Fact<'_>>,
) -> LedgerRecord {
    let (status, capture) = match back {
        Some(back) => (
            "paired_confirmed",
            format!(
                r#"{{"capture_id":"{}","sha256":"{}"}}"#,
                back.id, back.digest
            ),
        ),
        None => ("none_captured", "null".to_owned()),
    };
    let text = fill(
        GEOMETRY,
        &[
            ("{id}", id),
            ("{revision}", &revision.to_string()),
            ("{item}", item),
            ("{capture_id}", front.id),
            ("{capture_sha}", front.digest.as_str()),
            ("{status}", status),
            ("{back}", &capture),
        ],
    );
    let record = LedgerRecord::from_json(&text).expect("geometry");
    assert_eq!(record.validate(), Ok(()));
    record
}

pub fn render_record(
    id: &str,
    revision: u32,
    item: &str,
    capture: &str,
    rgb: &Sha256Digest,
    geometry_revision: u32,
) -> LedgerRecord {
    let text = fill(
        RENDER,
        &[
            ("{id}", id),
            ("{revision}", &revision.to_string()),
            ("{item}", item),
            ("{capture_id}", capture),
            ("{rgb}", rgb.as_str()),
            ("{geometry_revision}", &geometry_revision.to_string()),
            ("{preview}", digest_of(PREVIEW_BYTES).as_str()),
        ],
    );
    let record = LedgerRecord::from_json(&text).expect("render");
    assert_eq!(record.validate(), Ok(()));
    record
}

pub fn assertion_record(
    id: &str,
    revision: u32,
    item: &str,
    superseded: Option<u32>,
) -> LedgerRecord {
    let record = assertion(id, revision, item, superseded);
    let record = LedgerRecord::from_json(&record).expect("assertion");
    assert_eq!(record.validate(), Ok(()));
    record
}

pub fn export_record(
    id: &str,
    revision: u32,
    item: &str,
    geometry_revision: u32,
    render_revision: u32,
    assertion_revisions: Vec<u32>,
) -> LedgerRecord {
    let revisions = assertion_revisions
        .into_iter()
        .map(|value| value.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let text = fill(
        EXPORT,
        &[
            ("{id}", id),
            ("{revision}", &revision.to_string()),
            ("{item}", item),
            ("{geometry_revision}", &geometry_revision.to_string()),
            ("{render_revision}", &render_revision.to_string()),
            ("{assertion_revisions}", &revisions),
            ("{payload}", digest_of(PAYLOAD_BYTES).as_str()),
        ],
    );
    let record = LedgerRecord::from_json(&text).expect("export");
    assert_eq!(record.validate(), Ok(()));
    record
}

pub fn evaluation_record(id: &str) -> LedgerRecord {
    let text = fill(EVALUATION, &[("{id}", id)]);
    let record = LedgerRecord::from_json(&text).expect("evaluation");
    assert_eq!(record.validate(), Ok(()));
    record
}

const HARDWARE: &str = r#"{"schema_version":"capture.v1","id":"cap_hw","revision":1,"producer_version":"test/1","batch_id":"batch_hw","physical_side":"front","pass_index":1,"acquisition_kind":"direct_os","device":{"manufacturer":"Epson","model":"V850","transport":"ica","serial_hash":null},"backend":{"name":"imagecapturecore","version":"1"},"requested_settings":{"dpi":600.0,"bit_depth_per_channel":16,"media_source":"platen","request_ir":false,"exposure_ev":null},"actual_settings":{"dpi_x":600.0,"dpi_y":600.0,"bit_depth_per_channel":16,"effective_bit_depth_verified":true,"ir_verified_non_synthetic":false},"dimensions_px":{"width":1,"height":1,"exif_orientation":1},"effective_bit_depth":16,"container_bit_depth":16,"transfer_function":"linear","icc_profile_ref":null,"black_level_ref":null,"white_level_ref":null,"channel_planes":[{"role":"rgb","channel_order":"rgb","path":"{plane}","original_filename":"cap.tif","sha256":"{sha}"}],"completion_state":"completed","captured_at_utc":"2026-12-09T07:00:00Z"}"#;

const GEOMETRY: &str = r#"{"schema_version":"item_geometry.v1","id":"{id}","revision":{revision},"producer_version":"platenpus-crop/0.1.0","logical_item_id":"{item}","item_kind":"print","sequence_index":1,"front_region":{"capture":{"capture_id":"{capture_id}","sha256":"{capture_sha}"},"coordinate_space":"source_raw","polygon_px":[[0.0,0.0],[10.0,0.0],[10.0,10.0],[0.0,10.0]],"rotation_deg":0.0,"source_to_canonical_3x3":[1.0,0.0,0.0,0.0,1.0,0.0,0.0,0.0,1.0],"retained_border_intent":"tight_content","output_dimensions_px":null},"back_association":{"status":"{status}","capture":{back},"polygon_px":null,"rotation_deg":null,"pair_confidence":null,"flip_model_used":"manual","candidate_alternatives":[]},"review_state":"confirmed"}"#;

const RENDER: &str = r#"{"schema_version":"render_repair.v1","id":"{id}","revision":{revision},"producer_version":"platenpus-color/0.1.0","logical_item_id":"{item}","immutable_original_ref":{"capture_id":"{capture_id}","item_geometry_revision":{geometry_revision},"rgb_sha256":"{rgb}","ir_sha256":null},"working_space":"linear_display_p3","film_physics":null,"ir_registration":null,"operations":[],"repair_safety":{"candidate_mask_sha256":null,"actual_changed_mask_sha256":null,"changed_fraction":0.0,"user_protected_regions_px":[],"user_overrides":[]},"output_artifacts":{"master_rgb_tiff_sha256":"sha256:9999999999999999999999999999999999999999999999999999999999999999","master_ir_tiff_sha256":null,"master_icc_profile":"Display P3","preview_srgb_sha256":"{preview}"},"preview_path":null}"#;

const EXPORT: &str = r#"{"schema_version":"export_receipt.v1","id":"{id}","revision":{revision},"producer_version":"platenpus-export/0.1.0","attempt_id":"batch_fixture","destination":{"kind":"archival_folder","target_id":"folder_fixture","contract_version":"folder_v1"},"logical_item_id":"{item}","item_revision_refs":{"geometry_rev":{geometry_revision},"render_rev":{render_revision},"assertion_revs":[{assertion_revisions}]},"field_projection_policy":{"edtf_display_anchor_used":null,"person_tags_to_keywords":false,"back_handling":"separate_linked_asset","tz_inference_rule":"exact_offset"},"side_selection":"front_primary","payload_sha256":"{payload}","retained_payload_path":null,"status":"succeeded","remote_id":"folder-item-1","field_outcomes":{}}"#;

const EVALUATION: &str = r#"{"schema_version":"evaluation_run.v1","id":"{id}","revision":1,"producer_version":"platenpus-climb/0.1.0","climb_name":"climb-crop","corpus_id":"corpus_v0_dev","split":"v0_dev","baseline_id":"baseline_crop_v0","candidate_git_sha":"0350681","artifact_sha256":"sha256:7777777777777777777777777777777777777777777777777777777777777777","host_environment":{"os":"macOS","os_version":"15.4","cpu":"Apple M4 Max","memory_bytes":68719476736},"hypothesis":"Edge-only deskew raises corner accuracy","preregistered_primary_metric":"corner_rmse_px","gates":{"deterministic_rerun":"pass"},"missing_cells":[],"random_seed":7,"sample_unit":"bed","scores":{"point_estimate":1.82,"ci95_low":1.71,"ci95_high":1.94,"per_stratum":null},"cost_and_time":{"wall_seconds":412.0,"council_tokens_cost_units":3.5},"decision":"keep_new_best"}"#;

pub fn geometry(id: &str, revision: u32, item: &str, digest: &Sha256Digest) -> String {
    format!(
        r#"{{"schema_version":"item_geometry.v1","id":"{id}","revision":{revision},"producer_version":"platenpus-crop/0.1.0","logical_item_id":"{item}","item_kind":"print","sequence_index":9,"front_region":{{"capture":{{"capture_id":"cap_front_01","sha256":"{digest}"}},"coordinate_space":"source_raw","polygon_px":[[10.0,10.0],[20.0,10.0],[20.0,20.0],[10.0,20.0]],"rotation_deg":0.0,"source_to_canonical_3x3":[1.0,0.0,0.0,0.0,1.0,0.0,0.0,0.0,1.0],"retained_border_intent":"tight_content","output_dimensions_px":null}},"back_association":{{"status":"none_captured","capture":null,"polygon_px":null,"rotation_deg":null,"pair_confidence":null,"flip_model_used":"none","candidate_alternatives":[]}},"review_state":"confirmed"}}"#
    )
}

pub fn assertion(id: &str, revision: u32, item: &str, superseded: Option<u32>) -> String {
    let superseded = match superseded {
        Some(value) => value.to_string(),
        None => "null".to_owned(),
    };
    format!(
        r#"{{"schema_version":"assertion.v1","id":"{id}","revision":{revision},"producer_version":"platenpus-enrich/0.1.0","logical_item_id":"{item}","subject":{{"kind":"item"}},"field_name":"caption_text","value":{{"kind":"text","text":"caption"}},"evidence":null,"provenance":{{"asserted_by":"user","model_id":null,"confidence":1.0}},"state":"confirmed","superseded_revision":{superseded},"conflicts_with_assertion_ids":[]}}"#
    )
}

pub fn person_assertion(
    id: &str,
    revision: u32,
    item: &str,
    subject_key: &str,
    person: &str,
    box_px: [f64; 4],
    superseded: Option<u32>,
) -> String {
    let superseded = match superseded {
        Some(value) => value.to_string(),
        None => "null".to_owned(),
    };
    format!(
        r#"{{"schema_version":"assertion.v1","id":"{id}","revision":{revision},"producer_version":"platenpus-enrich/0.1.0","logical_item_id":"{item}","subject":{{"kind":"face_region","subject_key":"{subject_key}"}},"field_name":"person_identity","value":{{"kind":"person","local_person_id":"{person}","display_name":"{person}","box_px":{box_px:?},"coordinate_space":"canonical_oriented"}},"evidence":null,"provenance":{{"asserted_by":"user","model_id":null,"confidence":1.0}},"state":"confirmed","superseded_revision":{superseded},"conflicts_with_assertion_ids":[]}}"#
    )
}

pub fn export(
    id: &str,
    revision: u32,
    item: &str,
    kind: platenpus_contracts::DestinationKind,
    status: platenpus_contracts::ReceiptStatus,
) -> LedgerRecord {
    let kind = serde_json::to_value(kind).expect("kind");
    let status = serde_json::to_value(status).expect("status");
    let payload = Sha256Digest::from_hex(&"6".repeat(64)).expect("digest");
    let text = format!(
        r#"{{"schema_version":"export_receipt.v1","id":"{id}","revision":{revision},"producer_version":"platenpus-export/0.1.0","attempt_id":"batch_exp_duplicate","destination":{{"kind":{kind},"target_id":"album_bodrum_1986","contract_version":"gphotos_v1_2026"}},"logical_item_id":"{item}","item_revision_refs":{{"geometry_rev":2,"render_rev":1,"assertion_revs":[]}},"field_projection_policy":{{"edtf_display_anchor_used":null,"person_tags_to_keywords":false,"back_handling":"separate_linked_asset","tz_inference_rule":"exact_offset"}},"side_selection":"front_primary","payload_sha256":"{payload}","retained_payload_path":null,"status":{status},"remote_id":"remote-1","field_outcomes":{{}}}}"#
    );
    LedgerRecord::from_json(&text).expect("export")
}

pub fn timeline() -> UtcTimestamp {
    UtcTimestamp::parse("2026-12-08T00:00:00Z").expect("timestamp")
}

pub fn kinds(report: &platenpus_core::VerificationReport) -> Vec<&platenpus_core::IssueKind> {
    report.issues.iter().map(|issue| &issue.kind).collect()
}

pub fn archive_kinds(
    report: &platenpus_core::VerificationReport,
) -> Vec<&platenpus_core::ArchiveIssue> {
    report.archive_issues.iter().collect()
}

pub fn rewrite_ledger(root: &Path, transform: impl FnOnce(Vec<String>) -> Vec<String>) {
    let ledger = root.join("archive/ledger.jsonl");
    let text = std::fs::read_to_string(&ledger).expect("ledger");
    let lines = transform(text.lines().map(str::to_owned).collect());
    std::fs::write(&ledger, format!("{}\n", lines.join("\n"))).expect("write ledger");
}

pub fn write_manifest(root: &Path, format_version: u32, head: Option<&Sha256Digest>, count: usize) {
    std::fs::write(
        root.join("archive/manifest.json"),
        serde_json::json!({
            "format_version": format_version,
            "head_entry_sha256": head,
            "record_count": count,
        })
        .to_string(),
    )
    .expect("manifest");
}

pub fn stored_manifest(root: &Path) -> ArchiveManifest {
    serde_json::from_slice(&std::fs::read(root.join("archive/manifest.json")).expect("manifest"))
        .expect("manifest json")
}

pub fn known_anchor(root: &Path) -> Sha256Digest {
    platenpus_core::entries(root)
        .expect("entries")
        .last()
        .map(|entry| entry.entry_sha256().clone())
        .expect("anchor")
}

pub fn ledger_records(root: &Path) -> Vec<LedgerRecord> {
    platenpus_core::entries(root)
        .expect("entries")
        .iter()
        .map(|entry| LedgerRecord::from_json(entry.record_raw().get()).expect("record"))
        .collect()
}

pub fn record_value(record: &LedgerRecord) -> serde_json::Value {
    serde_json::from_str(record.to_raw().expect("raw").get()).expect("json")
}

pub fn tamper(path: &Path, bytes: &[u8]) {
    clear_readonly(path);
    std::fs::write(path, bytes).expect("tamper");
}

pub fn remove_asset(path: &Path) {
    clear_readonly(path);
    std::fs::remove_file(path).expect("remove asset");
}

pub fn clear_readonly(path: &Path) {
    let Ok(metadata) = std::fs::metadata(path) else {
        return;
    };
    if !metadata.permissions().readonly() {
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644))
            .expect("clear readonly");
    }
    #[cfg(not(unix))]
    set_read_only(path, false);
}

pub fn set_read_only(path: &Path, readonly: bool) {
    let mut permissions = std::fs::metadata(path)
        .expect("read permissions")
        .permissions();
    permissions.set_readonly(readonly);
    std::fs::set_permissions(path, permissions).expect("set readonly");
}

pub fn set_mode(path: &Path, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("chmod");
    }
    #[cfg(not(unix))]
    {
        let _ = (path, mode);
    }
}

pub fn ingest(root: &Path, name: &str, bytes: &[u8], capture_id: &str) -> IngestRequest {
    let source = root.join(name);
    std::fs::write(&source, bytes).expect("source");
    IngestRequest {
        source_path: source,
        icc_profile: None,
        ir_plane: None,
        capture_id: RecordId::new(capture_id).expect("capture id"),
        batch_id: BatchId::new("batch_ingest").expect("batch"),
        side: PhysicalSide::Unknown,
        producer_version: ProducerVersion::new("platenpus-cli/0.1.0").expect("producer"),
    }
}

const TEMPLATE: &str = include_str!("../../worked_box.jsonl");

#[derive(Clone, Copy)]
pub enum Content {
    Blank,
    Tone { level: f64 },
    Stripes { period: f64 },
}

#[derive(Clone, Copy)]
pub struct Print {
    pub center: [f64; 2],
    pub size: [f64; 2],
    pub angle_deg: f64,
    pub content: Content,
}

pub fn render_sheet(width: u32, height: u32, prints: &[Print]) -> image::RgbImage {
    image::RgbImage::from_fn(width, height, |x, y| {
        let point = [f64::from(x) + 0.5, f64::from(y) + 0.5];
        let mut value = 243.0 + ((x * 7 + y * 13) % 5) as f64;
        for print in prints {
            let local = local_point(print, point);
            if local[0].abs() <= print.size[0] / 2.0 && local[1].abs() <= print.size[1] / 2.0 {
                value = match print.content {
                    Content::Blank => 198.0,
                    Content::Tone { level } => level,
                    Content::Stripes { period } => {
                        match ((local[0] + local[1]) / period).floor() as i64 % 2 {
                            0 => 24.0,
                            _ => 214.0,
                        }
                    }
                };
            }
        }
        let level = value.clamp(0.0, 255.0) as u8;
        image::Rgb([level, level, level])
    })
}

fn local_point(print: &Print, point: [f64; 2]) -> [f64; 2] {
    let dx = point[0] - print.center[0];
    let dy = point[1] - print.center[1];
    let (sin, cos) = print.angle_deg.to_radians().sin_cos();
    [dx * cos + dy * sin, -dx * sin + dy * cos]
}

pub fn fill_gray_rect(image: &mut image::RgbImage, x0: u32, y0: u32, x1: u32, y1: u32, level: u8) {
    for y in y0..y1 {
        for x in x0..x1 {
            image.put_pixel(x, y, image::Rgb([level, level, level]));
        }
    }
}

pub fn tilted_card(cx: f64, cy: f64, angle_deg: f64, patch: bool) -> image::RgbImage {
    let print = Print {
        center: [cx, cy],
        size: [200.0, 150.0],
        angle_deg,
        content: Content::Blank,
    };
    image::RgbImage::from_fn(640, 480, |i, j| {
        let [lx, ly] = local_point(&print, [f64::from(i) + 0.5, f64::from(j) + 0.5]);
        let level = if (-100.0..100.0).contains(&lx) && (-75.0..75.0).contains(&ly) {
            if patch && (-20.0..20.0).contains(&lx) && (-10.0..10.0).contains(&ly) {
                20
            } else {
                53
            }
        } else {
            242
        };
        image::Rgb([level, level, level])
    })
}

pub fn encode_png(image: &image::RgbImage) -> Vec<u8> {
    let dynamic = image::DynamicImage::ImageRgb8(image.clone());
    let mut buffer = std::io::Cursor::new(Vec::new());
    dynamic
        .write_to(&mut buffer, image::ImageFormat::Png)
        .expect("encode sheet");
    buffer.into_inner()
}

pub fn write_png(path: &Path, image: &image::RgbImage) {
    std::fs::write(path, encode_png(image)).expect("write sheet");
}

pub fn encode_tiff_rgb8(image: &image::RgbImage, dpi: u32) -> Vec<u8> {
    tiff(image.dimensions(), 8, image.as_raw().to_vec(), dpi, 3)
}

pub fn encode_tiff_rgb16(
    image: &image::ImageBuffer<image::Rgb<u16>, Vec<u16>>,
    dpi: u32,
) -> Vec<u8> {
    let pixels = image
        .as_raw()
        .iter()
        .flat_map(|sample| sample.to_le_bytes())
        .collect();
    tiff(image.dimensions(), 16, pixels, dpi, 3)
}

fn tiff(
    (width, height): (u32, u32),
    bits: u16,
    pixels: Vec<u8>,
    dpi: u32,
    samples: u16,
) -> Vec<u8> {
    const ENTRIES: u16 = 13;
    let ifd_offset = 8u32;
    let bits_offset = ifd_offset + 2 + u32::from(ENTRIES) * 12 + 4;
    let x_resolution_offset = bits_offset + u32::from(samples) * 2;
    let y_resolution_offset = x_resolution_offset + 8;
    let pixel_offset = y_resolution_offset + 8;
    let mut bytes = Vec::with_capacity(pixel_offset as usize + pixels.len());
    bytes.extend_from_slice(b"II");
    bytes.extend_from_slice(&42u16.to_le_bytes());
    bytes.extend_from_slice(&ifd_offset.to_le_bytes());
    bytes.extend_from_slice(&ENTRIES.to_le_bytes());
    let entry = |tag: u16, kind: u16, count: u32, value: u32| {
        let mut entry = tag.to_le_bytes().to_vec();
        entry.extend_from_slice(&kind.to_le_bytes());
        entry.extend_from_slice(&count.to_le_bytes());
        entry.extend_from_slice(&value.to_le_bytes());
        entry
    };
    bytes.extend(entry(256, 4, 1, width));
    bytes.extend(entry(257, 4, 1, height));
    bytes.extend(entry(258, 3, u32::from(samples), bits_offset));
    bytes.extend(entry(259, 3, 1, 1));
    bytes.extend(entry(262, 3, 1, 2));
    bytes.extend(entry(273, 4, 1, pixel_offset));
    bytes.extend(entry(277, 3, 1, u32::from(samples)));
    bytes.extend(entry(278, 4, 1, height));
    bytes.extend(entry(279, 4, 1, pixels.len() as u32));
    bytes.extend(entry(282, 5, 1, x_resolution_offset));
    bytes.extend(entry(283, 5, 1, y_resolution_offset));
    bytes.extend(entry(284, 3, 1, 1));
    bytes.extend(entry(296, 3, 1, 2));
    bytes.extend_from_slice(&0u32.to_le_bytes());
    for _ in 0..samples {
        bytes.extend_from_slice(&bits.to_le_bytes());
    }
    bytes.extend_from_slice(&dpi.to_le_bytes());
    bytes.extend_from_slice(&1u32.to_le_bytes());
    bytes.extend_from_slice(&dpi.to_le_bytes());
    bytes.extend_from_slice(&1u32.to_le_bytes());
    bytes.extend(pixels);
    bytes
}

pub fn png_with_dpi(png: &[u8], dpi: u32) -> Vec<u8> {
    let pixels_per_metre = (f64::from(dpi) / 0.0254).round() as u32;
    let mut chunk = 9u32.to_be_bytes().to_vec();
    chunk.extend_from_slice(b"pHYs");
    chunk.extend_from_slice(&pixels_per_metre.to_be_bytes());
    chunk.extend_from_slice(&pixels_per_metre.to_be_bytes());
    chunk.push(1);
    let crc = crc32(&chunk[4..]);
    chunk.extend_from_slice(&crc.to_be_bytes());
    let mut bytes = png[..33].to_vec();
    bytes.extend(chunk);
    bytes.extend_from_slice(&png[33..]);
    bytes
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = match crc & 1 {
                1 => (crc >> 1) ^ 0xEDB8_8320,
                _ => crc >> 1,
            };
        }
    }
    !crc
}

pub fn built_binary(name: &str) -> PathBuf {
    build_binary(name)
}

fn build_binary(name: &str) -> PathBuf {
    static BUILD_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = BUILD_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_owned());
    let output = std::process::Command::new(cargo)
        .args([
            "build",
            "-p",
            "platenpus-fixtures",
            "--bin",
            name,
            "--message-format=json",
        ])
        .output()
        .expect("run cargo build for a fixture helper");
    assert!(
        output.status.success(),
        "cargo build {name} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .find_map(|message| {
            let target = message.get("target")?;
            let matches = message.get("reason")?.as_str()? == "compiler-artifact"
                && target.get("name")?.as_str()? == name;
            let executable = message.get("executable")?.as_str()?;
            matches.then(|| PathBuf::from(executable))
        })
        .expect("cargo build reported no executable for the fixture helper")
}

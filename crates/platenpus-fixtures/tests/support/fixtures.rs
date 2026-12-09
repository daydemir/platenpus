use platenpus_contracts::{
    BatchId, PhysicalSide, ProducerVersion, RecordId, Sha256Digest, UtcTimestamp,
};
use platenpus_core::{IngestRequest, LedgerRecord, append, init};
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
    pub payload_sha: Sha256Digest,
}

pub const ICC_BYTES: &[u8] = b"icc-profile";
pub const ICC_PATH: &str = "profiles/v850_reflective.icc";
pub const PREVIEW_BYTES: &[u8] = b"preview-bytes";
pub const PREVIEW_PATH: &str = "preview/ren_p1_rev1.jpg";
pub const PAYLOAD_BYTES: &[u8] = b"retained-export-payload";
pub const PAYLOAD_PATH: &str = "export_spool/exp_gp_p2_attempt1.jpg";

impl WorkedBox {
    pub fn seeded(name: &str) -> Self {
        let root = sandbox(name);
        init(&root).expect("init");
        let front = tiff_rgb(0x11, 0x00);
        let back = tiff_rgb(0x22, 0x40);
        let front_sha = digest_of(&front);
        let back_sha = digest_of(&back);
        let payload_sha = digest_of(PAYLOAD_BYTES);
        write_asset(&root, &front_sha, &front);
        write_asset(&root, &back_sha, &back);
        write_file(&root, ICC_PATH, ICC_BYTES);
        write_file(&root, PREVIEW_PATH, PREVIEW_BYTES);
        write_file(&root, PAYLOAD_PATH, PAYLOAD_BYTES);
        for record in records(&front_sha, &back_sha, &payload_sha) {
            append(&root, record).expect("append");
        }
        Self {
            root,
            front_sha,
            back_sha,
            payload_sha,
        }
    }

    pub fn raw(&self, digest: &Sha256Digest) -> PathBuf {
        self.root
            .join("archive/raw")
            .join(format!("{}.tif", digest.hex()))
    }

    pub fn manifest(&self) -> PathBuf {
        self.root.join("archive/manifest.json")
    }
}

impl Drop for WorkedBox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

pub fn digest_of(bytes: &[u8]) -> Sha256Digest {
    Sha256Digest::from_bytes(Sha256::digest(bytes).into())
}

pub fn asset_path(digest: &Sha256Digest) -> String {
    format!("raw/{}.tif", digest.hex())
}

fn write_asset(root: &Path, digest: &Sha256Digest, bytes: &[u8]) {
    let path = root.join("archive").join(asset_path(digest));
    std::fs::create_dir_all(path.parent().expect("dir")).expect("raw dir");
    std::fs::write(path, bytes).expect("asset");
}

fn write_file(root: &Path, relative: &str, bytes: &[u8]) {
    let path = root.join("archive").join(relative);
    std::fs::create_dir_all(path.parent().expect("dir")).expect("asset dir");
    std::fs::write(path, bytes).expect("asset file");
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
        front: asset_path(front),
        back: asset_path(back),
        front_sha: front.as_str().to_owned(),
        back_sha: back.as_str().to_owned(),
        payload_sha: payload.as_str().to_owned(),
        icc_sha: digest_of(ICC_BYTES).as_str().to_owned(),
        preview_sha: digest_of(PREVIEW_BYTES).as_str().to_owned(),
    };
    TEMPLATE
        .trim()
        .lines()
        .map(|line| boxed.fill(line))
        .map(|line| LedgerRecord::from_json(&line).expect("record"))
        .collect()
}

struct Template {
    front: String,
    back: String,
    front_sha: String,
    back_sha: String,
    payload_sha: String,
    icc_sha: String,
    preview_sha: String,
}

impl Template {
    fn fill(&self, line: &str) -> String {
        line.replace("{front}", &self.front)
            .replace("{back}", &self.back)
            .replace("{front_sha}", &self.front_sha)
            .replace("{back_sha}", &self.back_sha)
            .replace("{payload_sha}", &self.payload_sha)
            .replace("{icc_sha}", &self.icc_sha)
            .replace("{preview_sha}", &self.preview_sha)
    }
}

pub fn geometry(id: &str, revision: u32, item: &str, digest: &Sha256Digest) -> String {
    format!(
        r#"{{"schema_version":"item_geometry.v1","id":"{id}","revision":{revision},"producer_version":"platenpus-crop/0.1.0","logical_item_id":"{item}","item_kind":"print","sequence_index":9,"front_region":{{"capture_id":"cap_front_01","capture_sha256":"{digest}","coordinate_space":"source_raw","polygon_px":[[10.0,10.0],[20.0,10.0],[20.0,20.0],[10.0,20.0]],"rotation_deg":0.0,"source_to_canonical_3x3":[1.0,0.0,0.0,0.0,1.0,0.0,0.0,0.0,1.0],"retained_border_intent":"tight_content","output_dimensions_px":null}},"back_association":{{"status":"none_captured","capture_id":null,"capture_sha256":null,"polygon_px":null,"rotation_deg":null,"pair_confidence":null,"flip_model_used":"none","blank_back_detected":false,"preserved_in_archive":true,"candidate_alternatives":[]}},"review_state":"confirmed"}}"#
    )
}

pub fn assertion(id: &str, revision: u32, item: &str, superseded: Option<u32>) -> String {
    let superseded = match superseded {
        Some(value) => value.to_string(),
        None => "null".to_owned(),
    };
    format!(
        r#"{{"schema_version":"assertion.v1","id":"{id}","revision":{revision},"producer_version":"platenpus-enrich/0.1.0","logical_item_id":"{item}","subject_kind":"item","field_name":"caption_text","value":{{"kind":"text","text":"caption"}},"evidence":null,"provenance":{{"asserted_by":"user","model_id":null,"confidence":1.0}},"state":"confirmed","superseded_revision":{superseded},"conflicts_with_assertion_ids":[]}}"#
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
        r#"{{"schema_version":"assertion.v1","id":"{id}","revision":{revision},"producer_version":"platenpus-enrich/0.1.0","logical_item_id":"{item}","subject_kind":"face_region","subject_key":"{subject_key}","field_name":"person_identity","value":{{"kind":"person","local_person_id":"{person}","display_name":"{person}","box_px":{box_px:?},"coordinate_space":"canonical_oriented"}},"evidence":null,"provenance":{{"asserted_by":"user","model_id":null,"confidence":1.0}},"state":"confirmed","superseded_revision":{superseded},"conflicts_with_assertion_ids":[]}}"#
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

pub fn ingest(root: &Path, name: &str, bytes: &[u8], capture_id: &str) -> IngestRequest {
    let source = root.join(name);
    std::fs::write(&source, bytes).expect("source");
    IngestRequest {
        source_path: source,
        capture_id: RecordId::new(capture_id).expect("capture id"),
        batch_id: BatchId::new("batch_ingest").expect("batch"),
        side: PhysicalSide::Unknown,
        captured_at_utc: timeline(),
        producer_version: ProducerVersion::new("platenpus-cli/0.1.0").expect("producer"),
    }
}

const TEMPLATE: &str = r#"
{ "schema_version": "capture.v1", "id": "cap_front_01", "revision": 1, "producer_version": "platenpus-cli/0.1.0", "batch_id": "box_demo_003", "physical_side": "front", "pass_index": 1, "acquisition_kind": "direct_os", "device": { "manufacturer": "Epson", "model": "Perfection V850 Pro", "transport": "ica", "serial_hash": "sha256:0101010101010101010101010101010101010101010101010101010101010101" }, "backend": { "name": "imagecapturecore", "version": "macOS-15.4" }, "requested_settings": { "dpi": 600.0, "bit_depth_per_channel": 16, "media_source": "platen", "request_ir": false, "exposure_ev": null }, "actual_settings": { "dpi_x": 600.0, "dpi_y": 600.0, "bit_depth_per_channel": 16, "effective_bit_depth_verified": true, "has_ir_plane": false, "ir_verified_non_synthetic": false }, "dimensions_px": { "width": 5100, "height": 7020, "exif_orientation": 1 }, "effective_bit_depth": 16, "container_bit_depth": 16, "transfer_function": "linear", "icc_profile_ref": { "path": "profiles/v850_reflective.icc", "sha256": "{icc_sha}" }, "black_level_ref": [0.0, 0.0, 0.0], "white_level_ref": [65535.0, 65535.0, 65535.0], "channel_planes": [{ "role": "rgb", "channel_order": "rgb", "path": "{front}", "original_filename": "cap_front_01.tif", "sha256": "{front_sha}", "original_raw_sha256": "{front_sha}" }], "completion_state": "completed", "captured_at_utc": "2026-12-08T10:01:12Z" }
{ "schema_version": "capture.v1", "id": "cap_back_01", "revision": 1, "producer_version": "platenpus-cli/0.1.0", "batch_id": "box_demo_003", "physical_side": "back", "pass_index": 2, "acquisition_kind": "direct_os", "device": { "manufacturer": "Epson", "model": "Perfection V850 Pro", "transport": "ica", "serial_hash": "sha256:0101010101010101010101010101010101010101010101010101010101010101" }, "backend": { "name": "imagecapturecore", "version": "macOS-15.4" }, "requested_settings": { "dpi": 600.0, "bit_depth_per_channel": 16, "media_source": "platen", "request_ir": false, "exposure_ev": null }, "actual_settings": { "dpi_x": 600.0, "dpi_y": 600.0, "bit_depth_per_channel": 16, "effective_bit_depth_verified": true, "has_ir_plane": false, "ir_verified_non_synthetic": false }, "dimensions_px": { "width": 5100, "height": 7020, "exif_orientation": 1 }, "effective_bit_depth": 16, "container_bit_depth": 16, "transfer_function": "linear", "icc_profile_ref": { "path": "profiles/v850_reflective.icc", "sha256": "{icc_sha}" }, "black_level_ref": [0.0, 0.0, 0.0], "white_level_ref": [65535.0, 65535.0, 65535.0], "channel_planes": [{ "role": "rgb", "channel_order": "rgb", "path": "{back}", "original_filename": "cap_back_01.tif", "sha256": "{back_sha}", "original_raw_sha256": "{back_sha}" }], "completion_state": "completed", "captured_at_utc": "2026-12-08T10:02:05Z" }
{"schema_version":"item_geometry.v1","id":"geom_p1_rev1","revision":1,"producer_version":"platenpus-crop/0.1.0","logical_item_id":"item_P1","item_kind":"print","sequence_index":1,"front_region":{"capture_id":"cap_front_01","capture_sha256":"{front_sha}","coordinate_space":"source_raw","polygon_px":[[120.0,140.0],[2520.0,145.0],[2512.0,3745.0],[112.0,3740.0]],"rotation_deg":-0.15,"source_to_canonical_3x3":[1.0,0.0026,-120.0,-0.0026,1.0,-140.0,0.0,0.0,1.0],"retained_border_intent":"keep_print_border","output_dimensions_px":{"width":2400,"height":3600}},"back_association":{"status":"paired_auto","capture_id":"cap_back_01","capture_sha256":"{back_sha}","polygon_px":[[2585.0,138.0],[4985.0,142.0],[4980.0,3742.0],[2580.0,3738.0]],"rotation_deg":0.0,"pair_confidence":0.99,"flip_model_used":"sheet_horizontal","blank_back_detected":false,"preserved_in_archive":true,"candidate_alternatives":[]},"review_state":"confirmed"}
{"schema_version":"item_geometry.v1","id":"geom_p2_rev1","revision":1,"producer_version":"platenpus-crop/0.1.0","logical_item_id":"item_P2","item_kind":"print","sequence_index":2,"front_region":{"capture_id":"cap_front_01","capture_sha256":"{front_sha}","coordinate_space":"source_raw","polygon_px":[[290.0,310.0],[2619.0,891.0],[1748.0,4384.0],[-581.0,3803.0]],"rotation_deg":-14.0,"source_to_canonical_3x3":[1.0,0.0026,-120.0,-0.0026,1.0,-140.0,0.0,0.0,1.0],"retained_border_intent":"tight_content","output_dimensions_px":{"width":2400,"height":3600}},"back_association":{"status":"ambiguous","capture_id":null,"capture_sha256":null,"polygon_px":null,"rotation_deg":null,"pair_confidence":0.42,"flip_model_used":"sheet_horizontal","blank_back_detected":false,"preserved_in_archive":true,"candidate_alternatives":[{"capture_id":"cap_back_01","reason":"centroid_shift_gt_25mm_after_flip"}]},"review_state":"suggested"}
{"schema_version":"item_geometry.v1","id":"geom_p2_rev2","revision":2,"producer_version":"platenpus-crop/0.1.0","logical_item_id":"item_P2","item_kind":"print","sequence_index":2,"front_region":{"capture_id":"cap_front_01","capture_sha256":"{front_sha}","coordinate_space":"source_raw","polygon_px":[[290.0,310.0],[2619.0,891.0],[1748.0,4384.0],[-581.0,3803.0]],"rotation_deg":-14.0,"source_to_canonical_3x3":[1.0,0.0026,-120.0,-0.0026,1.0,-140.0,0.0,0.0,1.0],"retained_border_intent":"tight_content","output_dimensions_px":{"width":2400,"height":3600}},"back_association":{"status":"paired_confirmed","capture_id":"cap_back_01","capture_sha256":"{back_sha}","polygon_px":[[2600.0,180.0],[5000.0,180.0],[5000.0,3780.0],[2600.0,3780.0]],"rotation_deg":0.0,"pair_confidence":1.0,"flip_model_used":"manual","blank_back_detected":false,"preserved_in_archive":true,"candidate_alternatives":[]},"review_state":"user_adjusted"}
{ "schema_version": "render_repair.v1", "id": "ren_p2_rev1", "revision": 1, "producer_version": "platenpus-color/0.1.0", "logical_item_id": "item_P2", "immutable_original_ref": { "capture_id": "cap_front_01", "item_geometry_revision": 2, "rgb_sha256": "{front_sha}", "ir_sha256": null }, "working_space": "linear_display_p3", "film_physics": { "polarity": "positive", "stock_medium": "print_reflective", "film_base_tb": [0.96, 0.94, 0.87], "density_formula": "-log10(T / T_b)", "noise_floor_epsilon": 0.0001, "crosstalk_3x3": [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0] }, "ir_registration": { "applied": false, "bailout_reason": "no_ir_plane_on_reflective_print", "row_drift_px": 0.0, "col_drift_px": 0.0, "ghost_correlation": null }, "operations": [{ "op": "icc_transform", "enabled": true, "intent": "relative_colorimetric", "model_or_algo_hash": "lcms2:2.16" }], "repair_safety": { "candidate_mask_sha256": null, "actual_changed_mask_sha256": null, "changed_fraction": 0.0, "outside_mask_byte_identical": true, "user_protected_regions_px": [], "user_overrides": [] }, "output_artifacts": { "master_rgb_tiff_sha256": "sha256:9999999999999999999999999999999999999999999999999999999999999999", "master_ir_tiff_sha256": null, "master_icc_profile": "Display P3", "preview_srgb_sha256": "sha256:8888888888888888888888888888888888888888888888888888888888888888" }, "preview_path": null }
{"schema_version":"item_geometry.v1","id":"geom_p3_rev1","revision":1,"producer_version":"platenpus-crop/0.1.0","logical_item_id":"item_P3","item_kind":"print","sequence_index":3,"front_region":{"capture_id":"cap_front_01","capture_sha256":"{front_sha}","coordinate_space":"source_raw","polygon_px":[[140.0,3920.0],[2540.0,3920.0],[2540.0,6900.0],[140.0,6900.0]],"rotation_deg":0.0,"source_to_canonical_3x3":[1.0,0.0,-140.0,0.0,1.0,-3920.0,0.0,0.0,1.0],"retained_border_intent":"keep_polaroid_mount","output_dimensions_px":{"width":2400,"height":2980}},"back_association":{"status":"paired_blank","capture_id":"cap_back_01","capture_sha256":"{back_sha}","polygon_px":[[2560.0,3920.0],[4960.0,3920.0],[4960.0,6900.0],[2560.0,6900.0]],"rotation_deg":0.0,"pair_confidence":0.98,"flip_model_used":"sheet_horizontal","blank_back_detected":true,"preserved_in_archive":true,"candidate_alternatives":[]},"review_state":"confirmed"}
{ "schema_version": "render_repair.v1", "id": "ren_p1_rev1", "revision": 1, "producer_version": "platenpus-color/0.1.0", "logical_item_id": "item_P1", "immutable_original_ref": { "capture_id": "cap_front_01", "item_geometry_revision": 1, "rgb_sha256": "{front_sha}", "ir_sha256": null }, "working_space": "linear_display_p3", "film_physics": { "polarity": "positive", "stock_medium": "print_reflective", "film_base_tb": [0.96, 0.94, 0.87], "density_formula": "-log10(T / T_b)", "noise_floor_epsilon": 0.0001, "crosstalk_3x3": [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0] }, "ir_registration": { "applied": false, "bailout_reason": "no_ir_plane_on_reflective_print", "row_drift_px": 0.0, "col_drift_px": 0.0, "ghost_correlation": null }, "operations": [{ "op": "icc_transform", "enabled": true, "intent": "relative_colorimetric", "model_or_algo_hash": "lcms2:2.16" }, { "op": "beer_lambert_fade", "enabled": true, "survival_rgb": [0.58, 0.91, 0.95], "model_or_algo_hash": "openscan-fade:0.1.0" }], "repair_safety": { "candidate_mask_sha256": null, "actual_changed_mask_sha256": null, "changed_fraction": 0.0, "outside_mask_byte_identical": true, "user_protected_regions_px": [[900, 700, 460, 500]], "user_overrides": ["protect_region"] }, "output_artifacts": { "master_rgb_tiff_sha256": "sha256:4444444444444444444444444444444444444444444444444444444444444444", "master_ir_tiff_sha256": null, "master_icc_profile": "Display P3", "preview_srgb_sha256": "{preview_sha}" }, "preview_path": "preview/ren_p1_rev1.jpg" }
{ "schema_version": "assertion.v1", "id": "asrt_p1_date_labstamp", "revision": 1, "producer_version": "platenpus-enrich/0.1.0", "logical_item_id": "item_P1", "subject_kind": "item", "field_name": "lab_processing_date_edtf", "value": { "kind": "date", "edtf": "1986-09-04", "human_label": "1986-09-04 (Lab print stamp)" }, "evidence": { "side": "back", "capture_id": "cap_back_01", "literal_transcription": "KODAK SEP 04 86", "region_px": [1850.0, 2900.0, 2240.0, 3040.0], "coordinate_space": "canonical_oriented" }, "provenance": { "asserted_by": "ocr_local", "model_id": "apple-vision-accurate", "confidence": 0.96 }, "state": "confirmed", "superseded_revision": null, "conflicts_with_assertion_ids": [] }
{ "schema_version": "assertion.v1", "id": "asrt_p1_date_handwriting", "revision": 1, "producer_version": "platenpus-enrich/0.1.0", "logical_item_id": "item_P1", "subject_kind": "item", "field_name": "exposure_date_edtf", "value": { "kind": "date", "edtf": "1986-22", "human_label": "Summer 1986" }, "evidence": { "side": "back", "capture_id": "cap_back_01", "literal_transcription": "Summer 1986, Bodrum - Grandpa & Deniz", "region_px": [340.0, 1210.0, 1620.0, 1480.0], "coordinate_space": "canonical_oriented" }, "provenance": { "asserted_by": "vlm_local", "model_id": "qwen3-vl-4b-instruct-q4", "confidence": 0.93 }, "state": "confirmed", "superseded_revision": null, "conflicts_with_assertion_ids": ["asrt_p1_date_labstamp"] }
{ "schema_version": "assertion.v1", "id": "asrt_p1_place_bodrum", "revision": 1, "producer_version": "platenpus-enrich/0.1.0", "logical_item_id": "item_P1", "subject_kind": "item", "field_name": "depicted_place", "value": { "kind": "place", "place_label": "Bodrum, Mugla, Turkey", "lat": 37.0344, "lon": 27.4305, "uncertainty_radius_m": 250.0, "iptc_hierarchy": ["Turkey", "Mugla", "Bodrum"] }, "evidence": null, "provenance": { "asserted_by": "vlm_local", "model_id": "qwen3-vl-4b-instruct-q4", "confidence": 0.71 }, "state": "suggested", "superseded_revision": null, "conflicts_with_assertion_ids": [] }
{ "schema_version": "assertion.v1", "id": "asrt_p2_face_rev1", "revision": 1, "producer_version": "platenpus-enrich/0.1.0", "logical_item_id": "item_P2", "subject_kind": "face_region", "subject_key": "face_mehmet_01", "field_name": "person_identity", "value": { "kind": "person", "local_person_id": "person_mehmet", "display_name": "Mehmet Aydemir", "box_px": [980.0, 740.0, 1340.0, 1180.0], "coordinate_space": "canonical_oriented" }, "evidence": { "side": "front", "capture_id": "cap_front_01", "literal_transcription": null, "region_px": [980.0, 740.0, 1340.0, 1180.0], "coordinate_space": "canonical_oriented" }, "provenance": { "asserted_by": "face_cluster", "model_id": "aurafaces-v1-onnx", "confidence": 0.64 }, "state": "suggested", "superseded_revision": null, "conflicts_with_assertion_ids": [] }
{ "schema_version": "assertion.v1", "id": "asrt_p2_face_rev2_reject", "revision": 2, "producer_version": "platenpus-cli/0.1.0", "logical_item_id": "item_P2", "subject_kind": "face_region", "subject_key": "face_mehmet_01", "field_name": "person_identity", "value": { "kind": "person", "local_person_id": "person_mehmet", "display_name": "Mehmet Aydemir", "box_px": [980.0, 740.0, 1340.0, 1180.0], "coordinate_space": "canonical_oriented" }, "evidence": null, "provenance": { "asserted_by": "user", "model_id": null, "confidence": 1.0 }, "state": "rejected", "superseded_revision": 1, "conflicts_with_assertion_ids": [] }
{ "schema_version": "assertion.v1", "id": "asrt_p2_face_rev3_assign", "revision": 3, "producer_version": "platenpus-cli/0.1.0", "logical_item_id": "item_P2", "subject_kind": "face_region", "subject_key": "face_mehmet_01", "field_name": "person_identity", "value": { "kind": "person", "local_person_id": "person_ali", "display_name": "Ali Aydemir", "box_px": [980.0, 740.0, 1340.0, 1180.0], "coordinate_space": "canonical_oriented" }, "evidence": null, "provenance": { "asserted_by": "user", "model_id": null, "confidence": 1.0 }, "state": "confirmed", "superseded_revision": 2, "conflicts_with_assertion_ids": [] }
{ "schema_version": "export_receipt.v1", "id": "exp_gp_p2_attempt1", "revision": 1, "producer_version": "platenpus-export/0.1.0", "attempt_id": "batch_exp_20261208_01", "destination": { "kind": "google_photos", "target_id": "album_bodrum_1986", "contract_version": "gphotos_v1_2026" }, "logical_item_id": "item_P2", "item_revision_refs": { "geometry_rev": 2, "render_rev": 1, "assertion_revs": [3] }, "field_projection_policy": { "edtf_display_anchor_used": null, "person_tags_to_keywords": false, "back_handling": "separate_linked_asset", "tz_inference_rule": "location_derived_disclosed" }, "side_selection": "front_primary", "payload_sha256": "{payload_sha}", "retained_payload_path": "export_spool/exp_gp_p2_attempt1.jpg", "status": "uncertain_lost_ack", "remote_id": null, "field_outcomes": { "media_bytes": "submitted", "date": "unobservable", "gps": "unobservable", "mwg_faces": "unsupported" } }
{ "schema_version": "export_receipt.v1", "id": "exp_gp_p2_attempt2_reconciled", "revision": 2, "producer_version": "platenpus-export/0.1.0", "attempt_id": "batch_exp_20261208_02", "destination": { "kind": "google_photos", "target_id": "album_bodrum_1986", "contract_version": "gphotos_v1_2026" }, "logical_item_id": "item_P2", "item_revision_refs": { "geometry_rev": 2, "render_rev": 1, "assertion_revs": [3] }, "field_projection_policy": { "edtf_display_anchor_used": null, "person_tags_to_keywords": false, "back_handling": "separate_linked_asset", "tz_inference_rule": "location_derived_disclosed" }, "side_selection": "front_primary", "payload_sha256": "{payload_sha}", "retained_payload_path": "export_spool/exp_gp_p2_attempt1.jpg", "status": "reconciled", "remote_id": "GP_MEDIA_ITEM_987654", "field_outcomes": { "media_bytes": "accepted", "date": "visible_searchable", "gps": "visible_searchable", "description": "accepted", "mwg_faces": "unsupported" } }
{ "schema_version": "evaluation_run.v1", "id": "eval_crop_20261208_01", "revision": 1, "producer_version": "platenpus-climb/0.1.0", "climb_name": "climb-crop", "corpus_id": "corpus_v0_dev", "split": "v0_dev", "baseline_id": "baseline_crop_v0", "candidate_git_sha": "0350681", "artifact_sha256": "sha256:7777777777777777777777777777777777777777777777777777777777777777", "host_environment": { "os": "macOS", "os_version": "15.4", "cpu": "Apple M4 Max", "memory_bytes": 68719476736 }, "hypothesis": "Edge-only deskew raises corner accuracy without touching content pixels", "preregistered_primary_metric": "corner_rmse_px", "gates": { "primary_metric_non_regression": "pass", "no_sealed_split_leak": "pass", "byte_exact_invariance": "pass", "deterministic_rerun": "pass", "cost_under_budget": "pass" }, "missing_cells": [], "random_seed": 7, "sample_unit": "bed", "scores": { "point_estimate": 1.82, "ci95_low": 1.71, "ci95_high": 1.94, "per_stratum": { "print": { "point_estimate": 1.8, "sample_count": 24 } } }, "cost_and_time": { "wall_seconds": 412.0, "council_tokens_cost_units": 3.5 }, "decision": "keep_new_best" }
"#;

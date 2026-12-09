use platenpus_core::{ArchiveStore, IngestRequest};
use serde_json::Value;
use std::path::PathBuf;

struct Sandbox {
    root: PathBuf,
}

impl Sandbox {
    fn seeded(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("platenpus-json-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("sandbox");
        ArchiveStore::init(&root).expect("init");
        let report = ArchiveStore::seed_demo_box(&root).expect("seed");
        assert!(report.ok, "{report:?}");
        Self { root }
    }

    fn records(&self) -> Vec<Value> {
        ArchiveStore::read_records(&self.root)
            .expect("records")
            .iter()
            .map(|record| {
                let text = record.to_json().expect("json");
                serde_json::from_str(&text).expect("parse")
            })
            .collect()
    }

    fn find(&self, id: &str) -> Value {
        self.records()
            .into_iter()
            .find(|value| value["id"] == id)
            .expect("record present")
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn capture_matches_contract_shape() {
    let sandbox = Sandbox::seeded("capture");
    let capture = sandbox.find("cap_front_01");
    assert_eq!(capture["schema_version"], Value::from("capture.v1"));
    assert_eq!(capture["revision"], Value::from(1));
    assert_eq!(capture["batch_id"], Value::from("box_demo_003"));
    assert_eq!(capture["physical_side"], Value::from("front"));
    assert_eq!(capture["acquisition_kind"], Value::from("direct_os"));
    assert_eq!(capture["device"]["transport"], Value::from("ica"));
    assert_eq!(
        capture["requested_settings"]["media_source"],
        Value::from("platen")
    );
    assert_eq!(capture["dimensions_px"]["exif_orientation"], Value::from(1));
    assert_eq!(capture["effective_bit_depth"], Value::from(16));
    assert_eq!(capture["container_bit_depth"], Value::from(16));
    assert_eq!(capture["transfer_function"], Value::from("linear"));
    assert_eq!(capture["channel_planes"][0]["role"], Value::from("rgb"));
    assert_eq!(capture["completion_state"], Value::from("completed"));
    assert_eq!(
        capture["captured_at_utc"],
        Value::from("2026-12-08T10:01:12Z")
    );
}

#[test]
fn geometry_matches_contract_shape() {
    let sandbox = Sandbox::seeded("geometry");
    let geometry = sandbox.find("geom_p2_rev2");
    assert_eq!(geometry["schema_version"], Value::from("item_geometry.v1"));
    assert_eq!(geometry["logical_item_id"], Value::from("item_P2"));
    assert_eq!(geometry["item_kind"], Value::from("print"));
    assert_eq!(geometry["review_state"], Value::from("user_adjusted"));
    assert_eq!(
        geometry["front_region"]["coordinate_space"],
        Value::from("source_raw")
    );
    assert_eq!(
        geometry["front_region"]["polygon_px"]
            .as_array()
            .map(Vec::len),
        Some(4)
    );
    assert_eq!(
        geometry["back_association"]["status"],
        Value::from("paired_confirmed")
    );
    assert_eq!(
        geometry["back_association"]["flip_model_used"],
        Value::from("manual")
    );
    assert_eq!(
        geometry["back_association"]["preserved_in_archive"],
        Value::Bool(true)
    );
    let blank = sandbox.find("geom_p3_rev1");
    assert_eq!(
        blank["back_association"]["status"],
        Value::from("paired_blank")
    );
    assert_eq!(
        blank["back_association"]["blank_back_detected"],
        Value::Bool(true)
    );
    assert_eq!(
        blank["back_association"]["preserved_in_archive"],
        Value::Bool(true)
    );
}

#[test]
fn assertions_and_receipts_match_contract_shape() {
    let sandbox = Sandbox::seeded("assertion");
    let handwritten = sandbox.find("asrt_p1_date_handwriting");
    assert_eq!(handwritten["schema_version"], Value::from("assertion.v1"));
    assert_eq!(handwritten["field_name"], Value::from("exposure_date_edtf"));
    assert_eq!(handwritten["value"]["edtf"], Value::from("1986-22"));
    assert_eq!(handwritten["value"]["precision"], Value::from("season"));
    assert_eq!(handwritten["state"], Value::from("confirmed"));
    assert_eq!(
        handwritten["provenance"]["asserted_by"],
        Value::from("vlm_local")
    );
    let face = sandbox.find("asrt_p2_face_rev3_assign");
    assert_eq!(face["superseded_revision"], Value::from(2));
    assert_eq!(face["state"], Value::from("confirmed"));
    assert_eq!(face["value"]["local_person_id"], Value::from("person_ali"));

    let lost = sandbox.find("exp_gp_p2_attempt1");
    assert_eq!(lost["schema_version"], Value::from("export_receipt.v1"));
    assert_eq!(lost["destination"]["kind"], Value::from("google_photos"));
    assert_eq!(lost["status"], Value::from("uncertain_lost_ack"));
    assert_eq!(lost["field_outcomes"]["date"], Value::from("unobservable"));
    let reconciled = sandbox.find("exp_gp_p2_attempt2_reconciled");
    assert_eq!(reconciled["status"], Value::from("reconciled"));
    assert_eq!(reconciled["payload_sha256"], lost["payload_sha256"]);
    assert_eq!(reconciled["remote_id"], Value::from("GP_MEDIA_ITEM_987654"));

    let render = sandbox.find("ren_p1_rev1");
    assert_eq!(render["schema_version"], Value::from("render_repair.v1"));
    assert_eq!(
        render["film_physics"]["density_formula"],
        Value::from("-log10(T / T_b)")
    );
    assert_eq!(
        render["repair_safety"]["outside_mask_byte_identical"],
        Value::Bool(true)
    );
}

#[test]
fn ingest_records_timestamp_and_digest() {
    let root = std::env::temp_dir().join(format!("platenpus-json-ingest-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("sandbox");
    ArchiveStore::init(&root).expect("init");
    let source = root.join("incoming.tif");
    std::fs::write(&source, b"bytes").expect("source");
    let receipt = ArchiveStore::ingest_file(
        &root,
        IngestRequest {
            source_path: source.to_string_lossy().into_owned(),
            capture_id: "cap_ingest_01".to_owned(),
            batch_id: "batch_ingest".to_owned(),
            producer_version: "platenpus-cli/0.1.0".to_owned(),
            captured_at_utc: "2026-12-08T00:00:00Z".to_owned(),
        },
    )
    .expect("ingest");
    let record = ArchiveStore::read_records(&root).expect("records");
    let value: Value = serde_json::from_str(&record[0].to_json().expect("json")).expect("parse");
    assert_eq!(value["id"], Value::from("cap_ingest_01"));
    assert_eq!(
        value["captured_at_utc"],
        Value::from("2026-12-08T00:00:00Z")
    );
    assert_eq!(
        value["channel_planes"][0]["sha256"],
        Value::from(receipt.sha256.as_str())
    );
    assert_eq!(value["acquisition_kind"], Value::from("file_ingest"));
    let report = ArchiveStore::verify(&root).expect("verify");
    assert!(report.ok, "{report:?}");
    let _ = std::fs::remove_dir_all(&root);
}

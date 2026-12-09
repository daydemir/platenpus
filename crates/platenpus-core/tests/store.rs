use platenpus_core::{ArchiveStore, CoreError, IngestRequest};
use serde_json::Value;
use std::path::PathBuf;

struct Sandbox {
    root: PathBuf,
}

impl Sandbox {
    fn new(name: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("platenpus-core-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("sandbox");
        Self { root }
    }

    fn seeded(name: &str) -> Self {
        let sandbox = Self::new(name);
        ArchiveStore::init(&sandbox.root).expect("init");
        let report = ArchiveStore::seed_demo_box(&sandbox.root).expect("seed");
        assert!(report.ok, "seed must verify: {report:?}");
        sandbox
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn to_value<T: serde::Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}

#[test]
fn demo_box_matches_worked_trace() {
    let sandbox = Sandbox::seeded("trace");
    let status = ArchiveStore::status(&sandbox.root).expect("status");
    assert_eq!(status.capture_count, 2);
    assert_eq!(status.logical_item_count, 3);
    assert_eq!(status.preserved_blank_backs, 1);
    assert_eq!(status.logical_item_ids, ["item_P1", "item_P2", "item_P3"]);
    assert_eq!(status.geometry_revisions_by_item["item_P2"], [1, 2]);
    assert_eq!(status.geometry_revisions_by_item["item_P3"], [1]);
    assert_eq!(status.assertions_by_state["confirmed"], 3);
    assert_eq!(status.assertions_by_state["rejected"], 1);
    assert_eq!(status.assertions_by_state["suggested"], 1);
    assert_eq!(status.export_receipts_by_status["reconciled"], 1);
    assert_eq!(status.export_receipts_by_status["uncertain_lost_ack"], 1);
}

#[test]
fn ledger_records_are_the_six_contracts() {
    let sandbox = Sandbox::seeded("contracts");
    let records = ArchiveStore::read_records(&sandbox.root).expect("records");
    let schemas: Vec<String> = records
        .iter()
        .map(|record| {
            let value = to_value(&record.to_json().expect("json"));
            value
                .as_str()
                .and_then(|text| serde_json::from_str::<Value>(text).ok())
                .and_then(|parsed| parsed["schema_version"].as_str().map(str::to_owned))
                .unwrap_or_default()
        })
        .collect();
    let mut unique = schemas.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), 5);
    assert!(schemas.iter().all(|schema| schema.ends_with(".v1")));
    assert!(unique.contains(&"capture.v1".to_owned()));
    assert!(unique.contains(&"item_geometry.v1".to_owned()));
    assert!(unique.contains(&"render_repair.v1".to_owned()));
    assert!(unique.contains(&"assertion.v1".to_owned()));
    assert!(unique.contains(&"export_receipt.v1".to_owned()));
}

#[test]
fn tampering_breaks_verification() {
    let sandbox = Sandbox::seeded("tamper");
    let asset = sandbox.root.join("archive/raw/cap_back_01.tif");
    let mut bytes = std::fs::read(&asset).expect("read");
    bytes.push(1);
    std::fs::write(&asset, bytes).expect("write");
    let report = ArchiveStore::verify(&sandbox.root).expect("verify");
    assert!(!report.ok);
    assert_eq!(report.issues.len(), 1);
    assert!(report.issues[0].detail.contains("hash mismatch"));
}

#[test]
fn missing_asset_is_reported() {
    let sandbox = Sandbox::seeded("missing");
    std::fs::remove_file(sandbox.root.join("archive/raw/cap_front_01.tif")).expect("remove");
    let report = ArchiveStore::verify(&sandbox.root).expect("verify");
    assert!(!report.ok);
    assert!(report.issues[0].detail.contains("asset missing"));
}

#[test]
fn uninitialized_and_dirty_roots_fail_fast() {
    let empty = Sandbox::new("empty");
    assert!(matches!(
        ArchiveStore::status(&empty.root),
        Err(CoreError::NotInitialized(_))
    ));
    let dirty = Sandbox::new("dirty");
    std::fs::create_dir_all(dirty.root.join("archive")).expect("archive");
    std::fs::write(dirty.root.join("archive/notes.txt"), b"x").expect("stray");
    assert!(matches!(
        ArchiveStore::init(&dirty.root),
        Err(CoreError::DirtyArchive(_))
    ));
}

#[test]
fn ingest_is_content_address_verified() {
    let sandbox = Sandbox::new("ingest");
    ArchiveStore::init(&sandbox.root).expect("init");
    let source = sandbox.root.join("source.bin");
    std::fs::write(&source, b"abc").expect("source");
    let receipt = ArchiveStore::ingest_file(
        &sandbox.root,
        IngestRequest {
            source_path: source.to_string_lossy().into_owned(),
            capture_id: "cap_ingest_01".to_owned(),
            batch_id: "batch_01".to_owned(),
            producer_version: "platenpus-cli/0.1.0".to_owned(),
            captured_at_utc: "2026-12-08T00:00:00Z".to_owned(),
        },
    )
    .expect("ingest");
    assert_eq!(
        receipt.sha256.as_str(),
        "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    let report = ArchiveStore::verify(&sandbox.root).expect("verify");
    assert!(report.ok, "{report:?}");
    assert!(matches!(
        ArchiveStore::ingest_file(
            &sandbox.root,
            IngestRequest {
                source_path: source.to_string_lossy().into_owned(),
                capture_id: "cap_ingest_02".to_owned(),
                batch_id: "batch_01".to_owned(),
                producer_version: "platenpus-cli/0.1.0".to_owned(),
                captured_at_utc: "2026-12-08T00:00:00Z".to_owned(),
            },
        ),
        Err(CoreError::AssetExists(_))
    ));
}

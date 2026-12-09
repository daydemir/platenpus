use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

struct Workspace {
    root: PathBuf,
}

impl Workspace {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "platenpus-it-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |value| value.as_nanos())
        ));
        std::fs::create_dir_all(&root).expect("temp dir");
        Self { root }
    }

    fn run(&self, args: &[&str]) -> (bool, Value) {
        let output = Command::new(env!("CARGO_BIN_EXE_platenpus"))
            .arg("--root")
            .arg(&self.root)
            .args(args)
            .output()
            .expect("run platenpus");
        assert!(
            output.status.success() || !output.stderr.is_empty(),
            "command must report failures on stderr: {args:?}"
        );
        (output.status.success(), stdout_value(&output.stdout))
    }

    fn ok(&self, args: &[&str]) -> Value {
        let (success, value) = self.run(args);
        assert!(success, "command failed: {args:?} -> {value}");
        value
    }

    fn archive(&self) -> PathBuf {
        self.root.join("archive")
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn stdout_value(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).unwrap_or(Value::Null)
}

fn count(map: &Value, key: &str) -> u64 {
    map.get(key).and_then(Value::as_u64).unwrap_or(0)
}

fn assert_clean_workspace(root: &Path) {
    for entry in std::fs::read_dir(root).expect("read root") {
        let entry = entry.expect("entry");
        assert_eq!(entry.file_name(), "archive");
    }
}

#[test]
fn demo_box_verifies_and_summarizes() {
    let workspace = Workspace::new("demo");
    workspace.ok(&["init"]);
    let report = workspace.ok(&["demo-box"]);
    assert_eq!(report["ok"], Value::Bool(true));
    assert_eq!(count(&report, "records_checked"), 14);
    assert_eq!(count(&report, "assets_checked"), 2);
    assert_eq!(count(&report, "logical_items_checked"), 3);
    assert_eq!(report["issues"], Value::Array(vec![]));

    let status = workspace.ok(&["status"]);
    assert_eq!(count(&status, "capture_count"), 2);
    assert_eq!(count(&status, "logical_item_count"), 3);
    assert_eq!(count(&status, "preserved_blank_backs"), 1);
    assert_eq!(count(&status["assertions_by_state"], "rejected"), 1);
    assert_eq!(count(&status["assertions_by_state"], "suggested"), 1);
    assert_eq!(count(&status["assertions_by_state"], "confirmed"), 3);
    assert_eq!(
        count(&status["export_receipts_by_status"], "uncertain_lost_ack"),
        1
    );
    assert_eq!(count(&status["export_receipts_by_status"], "reconciled"), 1);
    assert_eq!(
        status["geometry_revisions_by_item"]["item_P2"],
        Value::Array(vec![Value::from(1), Value::from(2)])
    );
    assert_clean_workspace(&workspace.root);
    assert!(workspace.archive().join("raw/cap_front_01.tif").is_file());
    assert!(workspace.archive().join("raw/cap_back_01.tif").is_file());
}

#[test]
fn density_matches_film_physics() {
    let workspace = Workspace::new("density");
    workspace.ok(&["init"]);
    let one = workspace.ok(&[
        "density",
        "--transmittance",
        "0.087",
        "--base-transmittance",
        "0.87",
    ]);
    let density = one["relative_optical_density"].as_f64().unwrap_or(f64::NAN);
    assert!((density - 1.0).abs() < 1e-9);
    assert_eq!(one["epsilon"], serde_json::json!(1e-6));
    let clear = workspace.ok(&[
        "density",
        "--transmittance",
        "0.5",
        "--base-transmittance",
        "0.5",
    ]);
    assert_eq!(clear["relative_optical_density"], serde_json::json!(0.0));
    let (success, _) = workspace.run(&[
        "density",
        "--transmittance",
        "0.5",
        "--base-transmittance",
        "0",
    ]);
    assert!(!success);
}

#[test]
fn tampered_asset_fails_verification() {
    let workspace = Workspace::new("tamper");
    workspace.ok(&["init"]);
    workspace.ok(&["demo-box"]);
    let back = workspace.archive().join("raw/cap_back_01.tif");
    let mut bytes = std::fs::read(&back).expect("read back");
    bytes.push(0);
    std::fs::write(&back, bytes).expect("tamper");

    let (success, report) = workspace.run(&["verify"]);
    assert!(!success);
    assert_eq!(report["ok"], Value::Bool(false));
    let issues = report["issues"].as_array().cloned().unwrap_or_default();
    assert_eq!(issues.len(), 1);
    assert!(
        issues[0]["detail"]
            .as_str()
            .unwrap_or_default()
            .contains("hash mismatch")
    );
    workspace.ok(&["status"]);
}

#[test]
fn verify_reports_hash_mismatch_without_exiting_clean() {
    let workspace = Workspace::new("mismatch");
    workspace.ok(&["init"]);
    workspace.ok(&["demo-box"]);
    let front = workspace.archive().join("raw/cap_front_01.tif");
    std::fs::write(&front, b"tampered").expect("tamper");
    let (success, report) = workspace.run(&["verify"]);
    assert!(!success);
    assert_eq!(report["ok"], Value::Bool(false));
    assert_eq!(count(&report, "records_checked"), 14);
    let (success, _) = workspace.run(&["verify"]);
    assert!(!success);
    std::fs::remove_file(workspace.archive().join("raw/cap_front_01.tif")).expect("remove");
    let (success, missing) = workspace.run(&["verify"]);
    assert!(!success);
    assert_eq!(missing["ok"], Value::Bool(false));
    let issue = missing["issues"][0]["detail"].as_str().unwrap_or_default();
    assert!(issue.contains("asset missing"));
}

#[test]
fn init_rejects_dirty_and_duplicate_state() {
    let workspace = Workspace::new("init");
    workspace.ok(&["init"]);
    let (success, _) = workspace.run(&["init"]);
    assert!(!success);
    let dirty = Workspace::new("dirty");
    std::fs::create_dir_all(dirty.root.join("archive/raw")).expect("raw");
    std::fs::write(dirty.root.join("archive/stray.txt"), b"x").expect("stray");
    let (success, _) = dirty.run(&["init"]);
    assert!(!success);
    let missing = Workspace::new("missing");
    let (success, _) = missing.run(&["status"]);
    assert!(!success);
}

#[test]
fn ingest_hashes_bytes_and_verifies() {
    let workspace = Workspace::new("ingest");
    workspace.ok(&["init"]);
    let source = workspace.root.join("scan.tif");
    std::fs::write(&source, b"deterministic-source-bytes").expect("source");
    let receipt = workspace.ok(&[
        "ingest",
        "--source",
        source.to_str().unwrap_or_default(),
        "--capture-id",
        "cap_ingest_01",
    ]);
    let digest = receipt["sha256"].as_str().unwrap_or_default();
    assert!(digest.starts_with("sha256:"));
    assert_eq!(digest.len(), 71);
    assert!(workspace.archive().join("raw/scan.tif").is_file());
    let report = workspace.ok(&["verify"]);
    assert_eq!(report["ok"], Value::Bool(true));
    let status = workspace.ok(&["status"]);
    assert_eq!(count(&status, "capture_count"), 1);
    let (success, _) = workspace.run(&[
        "ingest",
        "--source",
        source.to_str().unwrap_or_default(),
        "--capture-id",
        "cap_ingest_01",
    ]);
    assert!(!success);
}

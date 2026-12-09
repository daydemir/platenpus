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

    fn run(&self, args: &[&str]) -> (bool, Value, Value) {
        let output = Command::new(env!("CARGO_BIN_EXE_platenpus"))
            .arg("--root")
            .arg(&self.root)
            .args(args)
            .output()
            .expect("run platenpus");
        let stdout = stdout_value(&output.stdout);
        let stderr = stdout_value(&output.stderr);
        (output.status.success(), stdout, stderr)
    }

    fn ok(&self, args: &[&str]) -> Value {
        let (success, value, stderr) = self.run(args);
        assert!(success, "command failed: {args:?} -> {value} / {stderr}");
        value
    }

    fn fails(&self, args: &[&str]) -> Value {
        let (success, _, stderr) = self.run(args);
        assert!(!success, "command should fail: {args:?}");
        assert!(
            stderr.get("error").and_then(Value::as_str).is_some(),
            "stderr must be structured JSON: {stderr}"
        );
        stderr
    }

    fn archive(&self) -> PathBuf {
        self.root.join("archive")
    }

    fn raw_file_count(&self) -> usize {
        std::fs::read_dir(self.archive().join("raw"))
            .expect("raw dir")
            .count()
    }

    fn ingest_args<'a>(&'a self, source: &'a str, capture_id: &'a str) -> Vec<&'a str> {
        vec![
            "ingest",
            "--source",
            source,
            "--capture-id",
            capture_id,
            "--batch-id",
            "batch_it",
            "--side",
            "front",
            "--captured-at",
            "2026-12-09T07:00:00Z",
        ]
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn stdout_value(bytes: &[u8]) -> Value {
    if bytes.iter().all(u8::is_ascii_whitespace) {
        Value::Null
    } else {
        serde_json::from_slice(bytes).expect("structured JSON")
    }
}

fn count(map: &Value, key: &str) -> u64 {
    map.get(key).and_then(Value::as_u64).expect("numeric key")
}

fn assert_clean_workspace(root: &Path) {
    for entry in std::fs::read_dir(root).expect("read root") {
        let entry = entry.expect("entry");
        assert_eq!(entry.file_name(), "archive");
    }
}

#[test]
fn init_status_and_verify_round_trip() {
    let workspace = Workspace::new("roundtrip");
    let summary = workspace.ok(&["init"]);
    assert_eq!(count(&summary, "capture_count"), 0);
    let report = workspace.ok(&["verify"]);
    assert_eq!(report["ok"], Value::Bool(true));
    assert_eq!(report["issues"], Value::Array(vec![]));
    assert_clean_workspace(&workspace.root);
    assert!(workspace.archive().join("manifest.json").is_file());
    workspace.fails(&["init"]);
}

#[test]
fn density_matches_film_physics() {
    let workspace = Workspace::new("density");
    let one = workspace.ok(&[
        "density",
        "--transmittance",
        "0.087",
        "--base-transmittance",
        "0.87",
    ]);
    let density = one["relative_optical_density"].as_f64().expect("density");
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
    workspace.fails(&[
        "density",
        "--transmittance",
        "0.5",
        "--base-transmittance",
        "0",
    ]);
}

fn scan(workspace: &Workspace, directory: &str, bytes: &[u8]) -> String {
    let dir = workspace.root.join(directory);
    std::fs::create_dir_all(&dir).expect("dir");
    let path = dir.join("scan.tif");
    std::fs::write(&path, bytes).expect("source");
    path.to_string_lossy().into_owned()
}

#[test]
fn ingest_is_content_addressed_and_rejects_duplicates() {
    let workspace = Workspace::new("ingest");
    workspace.ok(&["init"]);
    let first_source = scan(&workspace, "dir_a", b"deterministic-source-bytes-a");
    let receipt = workspace.ok(&workspace.ingest_args(&first_source, "cap_ingest_01"));
    assert!(
        receipt["sha256"]
            .as_str()
            .expect("digest")
            .starts_with("sha256:")
    );
    assert_eq!(receipt["original_filename"], "scan.tif");
    assert!(receipt["path"].as_str().expect("path").starts_with("raw/"));
    assert_eq!(receipt["record"]["acquisition_kind"], "file_ingest");
    assert!(receipt["record"]["dimensions_px"].is_null());
    assert!(receipt["record"]["actual_settings"].is_null());

    let twin = workspace
        .ok(&workspace.ingest_args(&scan(&workspace, "dir_b", b"other-bytes"), "cap_ingest_02"));
    assert_ne!(twin["path"], receipt["path"]);
    assert_eq!(twin["original_filename"], receipt["original_filename"]);
    assert_eq!(workspace.raw_file_count(), 2);
    assert_eq!(count(&workspace.ok(&["status"]), "capture_count"), 2);
    assert_eq!(workspace.ok(&["verify"])["ok"], Value::Bool(true));
    workspace.fails(&workspace.ingest_args(&first_source, "cap_ingest_01"));
    assert_eq!(workspace.raw_file_count(), 2);
}

#[test]
fn bad_timestamp_and_missing_provenance_write_nothing() {
    let workspace = Workspace::new("reject");
    workspace.ok(&["init"]);
    let source = scan(&workspace, "incoming", b"payload");
    workspace.fails(&[
        "ingest",
        "--source",
        &source,
        "--capture-id",
        "cap_ingest_01",
        "--batch-id",
        "batch_it",
        "--side",
        "front",
        "--captured-at",
        "yesterday",
    ]);
    workspace.fails(&[
        "ingest",
        "--source",
        &source,
        "--capture-id",
        "cap_ingest_01",
    ]);
    assert!(workspace.raw_file_count() == 0);
    assert_eq!(workspace.ok(&["verify"])["ok"], Value::Bool(true));
}

#[test]
fn tampered_asset_and_ledger_both_fail_verification() {
    let workspace = Workspace::new("tamper");
    workspace.ok(&["init"]);
    let source = scan(&workspace, "incoming", b"asset-bytes");
    let receipt = workspace.ok(&workspace.ingest_args(&source, "cap_ingest_01"));
    let asset = workspace
        .archive()
        .join(receipt["path"].as_str().expect("path"));
    let mut bytes = std::fs::read(&asset).expect("read");
    bytes.push(0);
    std::fs::write(&asset, bytes).expect("tamper");
    let (success, report, _) = workspace.run(&["verify"]);
    assert!(!success);
    assert_eq!(report["issues"][0]["kind"]["kind"], "asset_hash_mismatch");

    let ledger = workspace.archive().join("ledger.jsonl");
    let text = std::fs::read_to_string(&ledger).expect("ledger");
    std::fs::write(&ledger, text.replace("cap_ingest_01", "cap_ingest_09")).expect("tamper");
    let (success, report, _) = workspace.run(&["verify"]);
    assert!(!success);
    assert_eq!(report["issues"][0]["kind"]["kind"], "chain_mismatch");
}

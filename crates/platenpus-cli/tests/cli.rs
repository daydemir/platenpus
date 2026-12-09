use platenpus_fixtures::sandbox;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

struct Workspace {
    root: PathBuf,
}

impl Workspace {
    fn new(name: &str) -> Self {
        Self {
            root: sandbox(&format!("it-{name}")),
        }
    }

    fn run(&self, args: &[&str]) -> (bool, Value, Value) {
        let output = Command::new(env!("CARGO_BIN_EXE_platenpus"))
            .arg("--root")
            .arg(&self.root)
            .args(args)
            .output()
            .expect("run platenpus");
        (
            output.status.success(),
            stdout_value(&output.stdout),
            stdout_value(&output.stderr),
        )
    }

    fn raw(&self, args: &[&str]) -> (bool, String, String) {
        let output = Command::new(env!("CARGO_BIN_EXE_platenpus"))
            .arg("--root")
            .arg(&self.root)
            .args(args)
            .output()
            .expect("run platenpus");
        (
            output.status.success(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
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

    fn scan(&self, directory: &str, bytes: &[u8]) -> String {
        let dir = self.root.join(directory);
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("scan.tif");
        std::fs::write(&path, bytes).expect("source");
        path.to_string_lossy().into_owned()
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

fn tool(args: &[&str]) -> (bool, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_platenpus"))
        .args(args)
        .output()
        .expect("run platenpus");
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn init_status_and_verify_round_trip() {
    let workspace = Workspace::new("roundtrip");
    let summary = workspace.ok(&["init"]);
    assert_eq!(count(&summary, "capture_count"), 0);
    assert_eq!(count(&summary, "evaluation_runs"), 0);
    let report = workspace.ok(&["verify"]);
    assert_eq!(report["ok"], Value::Bool(true));
    assert_eq!(report["issues"], Value::Array(vec![]));
    assert_clean_workspace(&workspace.root);
    assert!(workspace.archive().join("manifest.json").is_file());
    workspace.fails(&["init"]);
}

#[test]
fn help_and_version_exit_zero_with_human_text() {
    for args in [
        vec!["--help"],
        vec!["-h"],
        vec!["--version"],
        vec!["-V"],
        vec!["ingest", "--help"],
        vec!["init", "--help"],
        vec!["repair-manifest", "--help"],
    ] {
        let (success, stdout, stderr) = tool(&args);
        assert!(success, "help must exit 0: {args:?} -> {stderr}");
        assert!(!stdout.trim().is_empty(), "help must print: {args:?}");
        assert!(
            !stdout.trim_start().starts_with('{'),
            "help must be human text, not JSON: {args:?} -> {stdout}"
        );
        assert!(
            stderr.trim().is_empty(),
            "help must not use stderr: {args:?}"
        );
    }
    let (success, stdout, _) = tool(&["ingest", "--help"]);
    assert!(success);
    for side in [
        "front",
        "back",
        "duplex-front",
        "duplex-back",
        "film-strip",
        "unknown",
    ] {
        assert!(stdout.contains(side), "--side must list {side}: {stdout}");
    }
}

#[test]
fn unknown_subcommand_fails_with_structured_json() {
    let (success, _, stderr) = tool(&["definitely-not-a-command"]);
    assert!(!success);
    let value = stdout_value(stderr.as_bytes());
    assert!(value.get("error").and_then(Value::as_str).is_some());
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

#[test]
fn ingest_is_content_addressed_and_rejects_duplicates() {
    let workspace = Workspace::new("ingest");
    workspace.ok(&["init"]);
    let first_source = workspace.scan("dir_a", b"deterministic-source-bytes-a");
    let receipt = workspace.ok(&workspace.ingest_args(&first_source, "cap_ingest_01"));
    let plane = &receipt["record"]["channel_planes"][0];
    assert!(
        plane["sha256"]
            .as_str()
            .expect("digest")
            .starts_with("sha256:")
    );
    assert_eq!(plane["original_filename"], "scan.tif");
    assert!(plane["path"].as_str().expect("path").starts_with("raw/"));
    assert_eq!(receipt["record"]["acquisition_kind"], "file_ingest");
    assert!(receipt["record"]["dimensions_px"].is_null());
    assert!(receipt["record"]["actual_settings"].is_null());

    let twin = workspace
        .ok(&workspace.ingest_args(&workspace.scan("dir_b", b"other-bytes"), "cap_ingest_02"));
    assert_ne!(twin["record"]["channel_planes"][0]["path"], plane["path"]);
    assert_eq!(
        twin["record"]["channel_planes"][0]["original_filename"],
        plane["original_filename"]
    );
    assert_eq!(workspace.raw_file_count(), 2);
    assert_eq!(count(&workspace.ok(&["status"]), "capture_count"), 2);
    assert_eq!(workspace.ok(&["verify"])["ok"], Value::Bool(true));
    workspace.fails(&workspace.ingest_args(&first_source, "cap_ingest_01"));
    assert_eq!(workspace.raw_file_count(), 2);
}

#[test]
fn identical_bytes_under_a_new_capture_id_are_accepted() {
    let workspace = Workspace::new("dedup");
    workspace.ok(&["init"]);
    let payload = b"byte-identical-payload";
    let first =
        workspace.ok(&workspace.ingest_args(&workspace.scan("dir_a", payload), "cap_same_01"));
    let second =
        workspace.ok(&workspace.ingest_args(&workspace.scan("dir_b", payload), "cap_same_02"));
    assert_eq!(
        first["record"]["channel_planes"][0]["path"],
        second["record"]["channel_planes"][0]["path"]
    );
    assert_eq!(workspace.raw_file_count(), 1);
    assert_eq!(count(&workspace.ok(&["status"]), "capture_count"), 2);
    assert_eq!(workspace.ok(&["verify"])["ok"], Value::Bool(true));
}

#[test]
fn non_utc_timestamp_is_rejected_with_no_files_written() {
    let workspace = Workspace::new("utc");
    workspace.ok(&["init"]);
    let source = workspace.scan("incoming", b"payload");
    workspace.fails(&[
        "ingest",
        "--source",
        &source,
        "--capture-id",
        "cap_utc_01",
        "--batch-id",
        "batch_it",
        "--side",
        "front",
        "--captured-at",
        "2025-01-01T12:00:00+02:00",
    ]);
    assert_eq!(workspace.raw_file_count(), 0);
    assert_eq!(count(&workspace.ok(&["status"]), "capture_count"), 0);
    assert_eq!(workspace.ok(&["verify"])["ok"], Value::Bool(true));

    let zero = workspace.ok(&[
        "ingest",
        "--source",
        &workspace.scan("zero", b"payload-zero"),
        "--capture-id",
        "cap_utc_02",
        "--batch-id",
        "batch_it",
        "--side",
        "unknown",
        "--captured-at",
        "2025-01-01T12:00:00+00:00",
    ]);
    assert_eq!(zero["record"]["captured_at_utc"], "2025-01-01T12:00:00Z");
}

#[test]
fn bad_side_and_missing_provenance_write_nothing() {
    let workspace = Workspace::new("reject");
    workspace.ok(&["init"]);
    let source = workspace.scan("incoming", b"payload");
    workspace.fails(&[
        "ingest",
        "--source",
        &source,
        "--capture-id",
        "cap_bad_01",
        "--batch-id",
        "batch_it",
        "--side",
        "emulsion-side",
        "--captured-at",
        "2026-12-09T07:00:00Z",
    ]);
    workspace.fails(&[
        "ingest",
        "--source",
        &source,
        "--capture-id",
        "cap_bad_02",
        "--batch-id",
        "batch_it",
        "--captured-at",
        "not-a-timestamp",
    ]);
    workspace.fails(&["ingest", "--source", &source, "--capture-id", "cap_bad_03"]);
    assert_eq!(workspace.raw_file_count(), 0);
    assert_eq!(workspace.ok(&["verify"])["ok"], Value::Bool(true));
}

#[test]
fn tampered_asset_and_ledger_both_fail_verification() {
    let workspace = Workspace::new("tamper");
    workspace.ok(&["init"]);
    let source = workspace.scan("incoming", b"asset-bytes");
    let receipt = workspace.ok(&workspace.ingest_args(&source, "cap_ingest_01"));
    let asset = workspace.archive().join(
        receipt["record"]["channel_planes"][0]["path"]
            .as_str()
            .expect("path"),
    );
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
    assert_eq!(report["archive_issues"][0]["kind"], "chain_mismatch");
}

#[test]
fn orphan_asset_is_reported_through_the_cli() {
    let workspace = Workspace::new("orphan");
    workspace.ok(&["init"]);
    std::fs::write(workspace.archive().join("raw/stray.tif"), b"stranger").expect("stray");
    let (success, report, _) = workspace.raw(&["verify"]);
    assert!(!success);
    let value = serde_json::from_str::<Value>(&report).expect("json");
    assert_eq!(value["archive_issues"][0]["kind"], "orphan_asset");
    assert_eq!(value["archive_issues"][0]["path"], "raw/stray.tif");
}

#[test]
fn repair_manifest_recovers_a_behind_manifest() {
    let workspace = Workspace::new("repair");
    workspace.ok(&["init"]);
    let source = workspace.scan("incoming", b"asset-bytes");
    let receipt = workspace.ok(&workspace.ingest_args(&source, "cap_ingest_01"));
    let manifest_path = workspace.archive().join("manifest.json");
    let manifest =
        serde_json::from_str::<Value>(&std::fs::read_to_string(&manifest_path).expect("manifest"))
            .expect("json");
    std::fs::write(
        &manifest_path,
        serde_json::json!({
            "format_version": 1,
            "head_entry_sha256": null,
            "record_count": 0,
        })
        .to_string(),
    )
    .expect("write");
    let (success, report, _) = workspace.raw(&["verify"]);
    assert!(!success);
    let value = serde_json::from_str::<Value>(&report).expect("json");
    assert_eq!(value["archive_issues"][0]["kind"], "manifest_behind_ledger");
    let repaired = workspace.ok(&["repair-manifest"]);
    assert_eq!(repaired["record_count"], manifest["record_count"]);
    assert_eq!(repaired["head_entry_sha256"], manifest["head_entry_sha256"]);
    let value = workspace.ok(&["verify"]);
    assert_eq!(value["ok"], Value::Bool(true));
    assert!(
        receipt["record"]["channel_planes"][0]["path"]
            .as_str()
            .is_some()
    );
}

#[test]
fn concurrent_ingest_processes_keep_the_archive_sound() {
    let workspace = Workspace::new("race");
    workspace.ok(&["init"]);
    let handles: Vec<_> = (0..4)
        .map(|index| {
            let source = workspace.scan(
                &format!("dir_{index}"),
                format!("payload-{index}").as_bytes(),
            );
            let root = workspace.root.clone();
            std::thread::spawn(move || {
                let output = Command::new(env!("CARGO_BIN_EXE_platenpus"))
                    .arg("--root")
                    .arg(&root)
                    .args([
                        "ingest",
                        "--source",
                        &source,
                        "--capture-id",
                        &format!("cap_race_{index}"),
                        "--batch-id",
                        "batch_it",
                        "--side",
                        "back",
                        "--captured-at",
                        "2026-12-09T07:00:00Z",
                    ])
                    .output()
                    .expect("spawn");
                assert!(
                    output.status.success(),
                    "ingest {index} failed: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
            })
        })
        .collect();
    for handle in handles {
        handle.join().expect("join");
    }
    assert_eq!(count(&workspace.ok(&["status"]), "capture_count"), 4);
    assert_eq!(workspace.raw_file_count(), 4);
    assert_eq!(workspace.ok(&["verify"])["ok"], Value::Bool(true));
}

#[test]
fn stale_manifest_temp_does_not_brick_the_cli() {
    let workspace = Workspace::new("stale");
    workspace.ok(&["init"]);
    std::fs::write(
        workspace.archive().join(".manifest.json.4242.0.tmp"),
        b"{partial",
    )
    .expect("stale");
    let source = workspace.scan("incoming", b"after-crash");
    workspace.ok(&workspace.ingest_args(&source, "cap_after"));
    assert_eq!(workspace.ok(&["verify"])["ok"], Value::Bool(true));
}

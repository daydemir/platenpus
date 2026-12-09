use platenpus_contracts::{
    AcquisitionKind, BatchId, CaptureRecord, ChannelPlane, CompletionState, Contract, PhysicalSide,
    ProducerVersion, RecordId, Revision, Sha256Digest, UtcTimestamp,
};
use platenpus_core::{LedgerEntry, LedgerRecord};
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

    fn invoke(&self, args: &[&str]) -> (bool, String, String) {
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

    fn value(&self, args: &[&str]) -> Value {
        let (success, stdout, stderr) = self.invoke(args);
        assert!(success, "command failed: {args:?} -> {stdout} / {stderr}");
        parse(&stdout)
    }

    fn fails(&self, args: &[&str]) -> Value {
        let (success, _, stderr) = self.invoke(args);
        assert!(!success, "command should fail: {args:?}");
        let value = parse(&stderr);
        assert!(
            value.get("error_kind").and_then(Value::as_str).is_some(),
            "stderr must be structured JSON with error_kind: {stderr}"
        );
        assert!(
            value.get("message").and_then(Value::as_str).is_some(),
            "stderr must carry a message: {stderr}"
        );
        value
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

    fn scan(&self, directory: &str, name: &str, bytes: &[u8]) -> String {
        let dir = self.root.join(directory);
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join(name);
        std::fs::write(&path, bytes).expect("source");
        path.to_string_lossy().into_owned()
    }

    fn record(&self, name: &str, record: &Value) -> String {
        let dir = self.root.join("records");
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join(name);
        std::fs::write(&path, serde_json::to_vec(record).expect("record json")).expect("record");
        path.to_string_lossy().into_owned()
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn parse(text: &str) -> Value {
    if text.trim().is_empty() {
        Value::Null
    } else {
        serde_json::from_str(text).expect("structured JSON")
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
    let summary = workspace.value(&["init"]);
    assert_eq!(count(&summary, "capture_count"), 0);
    assert_eq!(count(&summary, "evaluation_runs"), 0);
    let report = workspace.value(&["verify"]);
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
        "duplex_front",
        "duplex_back",
        "film_strip",
        "unknown",
    ] {
        assert!(stdout.contains(side), "--side must list {side}: {stdout}");
    }
}

#[test]
fn unknown_subcommand_fails_with_structured_json() {
    let (success, _, stderr) = tool(&["definitely-not-a-command"]);
    assert!(!success);
    let value = parse(&stderr);
    assert_eq!(value["error_kind"], "invalid_arguments");
    assert!(value.get("message").and_then(Value::as_str).is_some());
}

#[test]
fn typed_error_kinds_are_stable_for_machine_callers() {
    let workspace = Workspace::new("error-kinds");
    workspace.value(&["init"]);
    let source = workspace.scan("incoming", "scan.tif", b"payload");

    let already = workspace.fails(&["init"]);
    assert_eq!(already["error_kind"], "already_initialized");

    let duplicate = workspace.ingest_args(&source, "cap_dup");
    let first = workspace.value(&duplicate);
    let retried = workspace.value(&duplicate);
    assert_eq!(retried["entry_sha256"], first["entry_sha256"]);
    assert_eq!(retried["sequence"], first["sequence"]);
    let conflicting = workspace.fails(&workspace.ingest_args(
        &workspace.scan("elsewhere", "scan.tif", b"different-payload"),
        "cap_dup",
    ));
    assert_eq!(conflicting["error_kind"], "invariant");
    assert_eq!(conflicting["issue"]["kind"], "duplicate_id");
    assert!(
        conflicting["message"]
            .as_str()
            .expect("message")
            .contains("duplicate")
    );

    let transmittance = workspace.fails(&[
        "density",
        "--transmittance",
        "0.5",
        "--base-transmittance",
        "0",
    ]);
    assert_eq!(transmittance["error_kind"], "contract");

    let missing = workspace.fails(&workspace.ingest_args("no-such-file.tif", "cap_missing_source"));
    assert_eq!(missing["error_kind"], "io");
}

#[test]
fn not_initialized_is_reported_by_kind() {
    let workspace = Workspace::new("uninitialized");
    let status = workspace.fails(&["status"]);
    assert_eq!(status["error_kind"], "not_initialized");
    let verify = workspace.fails(&["verify"]);
    assert_eq!(verify["error_kind"], "not_initialized");
}

#[test]
fn density_matches_film_physics() {
    let workspace = Workspace::new("density");
    let one = workspace.value(&[
        "density",
        "--transmittance",
        "0.087",
        "--base-transmittance",
        "0.87",
    ]);
    let density = one["relative_optical_density"].as_f64().expect("density");
    assert!((density - 1.0).abs() < 1e-9);
    assert_eq!(one["epsilon"], serde_json::json!(1e-6));
    let (success, stdout, stderr) = workspace.invoke(&[
        "density",
        "--transmittance",
        "0.5",
        "--base-transmittance",
        "0.5",
    ]);
    assert!(success, "{stdout} {stderr}");
    assert!(
        !stdout.contains("-0.0"),
        "clear base must never print negative zero: {stdout}"
    );
    assert_eq!(
        parse(&stdout)["relative_optical_density"],
        serde_json::json!(0.0)
    );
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
    workspace.value(&["init"]);
    let first_source = workspace.scan("dir_a", "scan.tif", b"deterministic-source-bytes-a");
    let receipt = workspace.value(&workspace.ingest_args(&first_source, "cap_ingest_01"));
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
    assert_eq!(receipt["sequence"], serde_json::json!(1));
    let anchor = receipt["entry_sha256"].as_str().expect("entry anchor");
    assert!(anchor.starts_with("sha256:") && anchor.len() == 71);
    assert_eq!(
        Some(anchor),
        platenpus_core::entries(&workspace.root)
            .expect("entries")
            .last()
            .map(|entry| entry.entry_sha256().as_str())
    );

    let twin = workspace.value(&workspace.ingest_args(
        &workspace.scan("dir_b", "scan.tif", b"other-bytes"),
        "cap_ingest_02",
    ));
    assert_ne!(twin["record"]["channel_planes"][0]["path"], plane["path"]);
    assert_eq!(
        twin["record"]["channel_planes"][0]["original_filename"],
        plane["original_filename"]
    );
    assert_eq!(workspace.raw_file_count(), 2);
    assert_eq!(count(&workspace.value(&["status"]), "capture_count"), 2);
    assert_eq!(workspace.value(&["verify"])["ok"], Value::Bool(true));
    let retried = workspace.value(&workspace.ingest_args(&first_source, "cap_ingest_01"));
    assert_eq!(retried["entry_sha256"], receipt["entry_sha256"]);
    assert_eq!(retried["sequence"], receipt["sequence"]);
    assert_eq!(workspace.raw_file_count(), 2);
    let conflicting = workspace.fails(&workspace.ingest_args(
        &workspace.scan("dir_c", "scan.tif", b"other-bytes"),
        "cap_ingest_01",
    ));
    assert_eq!(conflicting["issue"]["kind"], "duplicate_id");
    assert_eq!(workspace.raw_file_count(), 2);
}

#[test]
fn differently_extensioned_identical_bytes_share_one_raw_file() {
    let workspace = Workspace::new("case");
    workspace.value(&["init"]);
    let upper = workspace.value(&workspace.ingest_args(
        &workspace.scan("upper", "SCAN.TIF", b"case-payload"),
        "cap_case_01",
    ));
    let lower = workspace.value(&workspace.ingest_args(
        &workspace.scan("lower", "scan.tiff", b"case-payload"),
        "cap_case_02",
    ));
    let plane = &upper["record"]["channel_planes"][0];
    assert_eq!(plane["path"], lower["record"]["channel_planes"][0]["path"]);
    assert_eq!(plane["original_filename"], "SCAN.TIF");
    assert_eq!(
        lower["record"]["channel_planes"][0]["original_filename"],
        "scan.tiff"
    );
    let path = plane["path"].as_str().expect("path");
    assert!(path.starts_with("raw/") && !path.contains('.'), "{path}");
    assert_eq!(workspace.raw_file_count(), 1);
    assert_eq!(workspace.value(&["verify"])["ok"], Value::Bool(true));
    assert_eq!(count(&workspace.value(&["status"]), "capture_count"), 2);
}

#[test]
fn an_extensionless_source_ingests_cleanly() {
    let workspace = Workspace::new("no-extension");
    workspace.value(&["init"]);
    let receipt = workspace.value(&workspace.ingest_args(
        &workspace.scan("incoming", "scan", b"extensionless-payload"),
        "cap_no_ext",
    ));
    let plane = &receipt["record"]["channel_planes"][0];
    assert_eq!(plane["original_filename"], "scan");
    assert!(plane["path"].as_str().expect("path").starts_with("raw/"));
    assert_eq!(workspace.raw_file_count(), 1);
    assert_eq!(workspace.value(&["verify"])["ok"], Value::Bool(true));
}

#[test]
fn identical_bytes_under_a_new_capture_id_are_accepted() {
    let workspace = Workspace::new("dedup");
    workspace.value(&["init"]);
    let payload = b"byte-identical-payload";
    let first = workspace.value(
        &workspace.ingest_args(&workspace.scan("dir_a", "scan.tif", payload), "cap_same_01"),
    );
    let second = workspace.value(
        &workspace.ingest_args(&workspace.scan("dir_b", "scan.tif", payload), "cap_same_02"),
    );
    assert_eq!(
        first["record"]["channel_planes"][0]["path"],
        second["record"]["channel_planes"][0]["path"]
    );
    assert_eq!(workspace.raw_file_count(), 1);
    assert_eq!(count(&workspace.value(&["status"]), "capture_count"), 2);
    assert_eq!(workspace.value(&["verify"])["ok"], Value::Bool(true));
}

#[test]
fn non_utc_timestamp_is_rejected_with_no_files_written() {
    let workspace = Workspace::new("utc");
    workspace.value(&["init"]);
    let source = workspace.scan("incoming", "scan.tif", b"payload");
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
    assert_eq!(count(&workspace.value(&["status"]), "capture_count"), 0);
    assert_eq!(workspace.value(&["verify"])["ok"], Value::Bool(true));

    let zero = workspace.value(&[
        "ingest",
        "--source",
        &workspace.scan("zero", "scan.tif", b"payload-zero"),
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
    workspace.value(&["init"]);
    let source = workspace.scan("incoming", "scan.tif", b"payload");
    let bad_side = workspace.fails(&[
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
    assert_eq!(bad_side["error_kind"], "invalid_arguments");
    let bad_stamp = workspace.fails(&[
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
    assert_eq!(bad_stamp["error_kind"], "invalid_arguments");
    let missing = workspace.fails(&["ingest", "--source", &source, "--capture-id", "cap_bad_03"]);
    assert_eq!(missing["error_kind"], "invalid_arguments");
    assert_eq!(workspace.raw_file_count(), 0);
    assert_eq!(workspace.value(&["verify"])["ok"], Value::Bool(true));
}

#[cfg(unix)]
fn tamper(path: &Path, bytes: &[u8]) {
    use std::os::unix::fs::PermissionsExt;
    let original = std::fs::metadata(path).expect("metadata").permissions();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644)).expect("writable");
    std::fs::write(path, bytes).expect("tamper");
    std::fs::set_permissions(path, original).expect("restore mode");
}

#[cfg(not(unix))]
fn tamper(path: &Path, bytes: &[u8]) {
    std::fs::write(path, bytes).expect("tamper");
}

#[test]
fn tampered_asset_and_ledger_both_fail_verification() {
    let workspace = Workspace::new("tamper");
    workspace.value(&["init"]);
    let source = workspace.scan("incoming", "scan.tif", b"asset-bytes");
    let receipt = workspace.value(&workspace.ingest_args(&source, "cap_ingest_01"));
    let asset = workspace.archive().join(
        receipt["record"]["channel_planes"][0]["path"]
            .as_str()
            .expect("path"),
    );
    let mut bytes = std::fs::read(&asset).expect("read");
    bytes.push(0);
    tamper(&asset, &bytes);
    let (success, report, _) = workspace.invoke(&["verify"]);
    assert!(!success);
    assert_eq!(
        parse(&report)["issues"][0]["kind"]["kind"],
        "asset_hash_mismatch"
    );

    let ledger = workspace.archive().join("ledger.jsonl");
    let text = std::fs::read_to_string(&ledger).expect("ledger");
    std::fs::write(&ledger, text.replace("cap_ingest_01", "cap_ingest_09")).expect("tamper");
    let (success, report, _) = workspace.invoke(&["verify"]);
    assert!(!success);
    assert_eq!(
        parse(&report)["archive_issues"][0]["kind"],
        "chain_mismatch"
    );
}

#[test]
fn orphan_asset_is_reported_through_the_cli() {
    let workspace = Workspace::new("orphan");
    workspace.value(&["init"]);
    std::fs::write(workspace.archive().join("raw/stray.tif"), b"stranger").expect("stray");
    let (success, report, _) = workspace.invoke(&["verify"]);
    assert!(!success);
    let value = parse(&report);
    assert_eq!(value["archive_issues"][0]["kind"], "orphan_asset");
    assert_eq!(value["archive_issues"][0]["path"], "raw/stray.tif");
}

#[test]
fn repair_manifest_quarantines_an_orphan_and_verify_then_succeeds() {
    let workspace = Workspace::new("quarantine");
    workspace.value(&["init"]);
    let source = workspace.scan("incoming", "crash.tif", b"crash-payload");
    let receipt = workspace.value(&workspace.ingest_args(&source, "cap_crash"));
    let quarantined = workspace.archive().join("raw/orphan_left_by_crash.tif");
    std::fs::write(&quarantined, b"unreferenced").expect("orphan");

    let repaired = workspace.value(&["repair-manifest"]);
    assert_eq!(
        repaired["quarantined_assets"],
        serde_json::json!(["quarantine/orphan_left_by_crash.tif"])
    );
    assert_eq!(repaired["ledger_action"]["kind"], "none");
    assert!(!quarantined.exists());
    assert!(
        workspace
            .archive()
            .join("quarantine/orphan_left_by_crash.tif")
            .is_file()
    );
    let report = workspace.value(&["verify"]);
    assert_eq!(report["ok"], Value::Bool(true));
    assert_eq!(repaired["manifest"]["record_count"], serde_json::json!(1));
    assert_eq!(
        repaired["manifest"]["head_entry_sha256"],
        serde_json::json!(
            platenpus_core::entries(&workspace.root)
                .expect("entries")
                .last()
                .expect("head")
                .entry_sha256()
        )
    );
    assert_eq!(count(&workspace.value(&["status"]), "capture_count"), 1);
    let plane = receipt["record"]["channel_planes"][0]["path"]
        .as_str()
        .expect("path");
    assert!(workspace.archive().join(plane).is_file());
}

#[test]
fn repair_manifest_recovers_a_behind_manifest() {
    let workspace = Workspace::new("repair");
    workspace.value(&["init"]);
    let source = workspace.scan("incoming", "scan.tif", b"asset-bytes");
    workspace.value(&workspace.ingest_args(&source, "cap_ingest_01"));
    let manifest_path = workspace.archive().join("manifest.json");
    let manifest = parse(&std::fs::read_to_string(&manifest_path).expect("manifest"));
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
    let (success, report, _) = workspace.invoke(&["verify"]);
    assert!(!success);
    assert_eq!(
        parse(&report)["archive_issues"][0]["kind"],
        "manifest_behind_ledger"
    );
    let repaired = workspace.value(&["repair-manifest"]);
    assert_eq!(
        repaired["manifest"]["record_count"],
        manifest["record_count"]
    );
    assert_eq!(
        repaired["manifest"]["head_entry_sha256"],
        manifest["head_entry_sha256"]
    );
    assert_eq!(workspace.value(&["verify"])["ok"], Value::Bool(true));
}

#[test]
fn invalid_contract_entry_serializes_a_clean_verifier_report() {
    let workspace = Workspace::new("invalid-contract");
    workspace.value(&["init"]);
    let source = workspace.scan("incoming", "scan.tif", b"payload");
    workspace.value(&workspace.ingest_args(&source, "cap_ok"));
    let bad = CaptureRecord {
        schema_version: Contract::CaptureV1,
        id: RecordId::new("cap_empty_planes").expect("id"),
        revision: Revision::new(1).expect("revision"),
        producer_version: ProducerVersion::new("platenpus-cli/0.1.0").expect("producer"),
        batch_id: BatchId::new("batch_it").expect("batch"),
        physical_side: PhysicalSide::Front,
        pass_index: std::num::NonZeroU32::MIN,
        acquisition_kind: AcquisitionKind::FileIngest,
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
        channel_planes: Vec::<ChannelPlane>::new(),
        completion_state: CompletionState::Completed,
        captured_at_utc: UtcTimestamp::parse("2026-12-09T07:00:00Z").expect("stamp"),
    };
    let previous = platenpus_core::entries(&workspace.root)
        .expect("entries")
        .last()
        .map(|entry| entry.entry_sha256().clone());
    let entry = LedgerEntry::seal(previous, LedgerRecord::Capture(Box::new(bad))).expect("seal");
    let ledger = workspace.archive().join("ledger.jsonl");
    let mut text = std::fs::read_to_string(&ledger).expect("ledger");
    text.push_str(&serde_json::to_string(&entry).expect("entry"));
    text.push('\n');
    std::fs::write(&ledger, &text).expect("append");
    let head = serde_json::from_str::<Value>(text.lines().last().expect("tail")).expect("json");
    std::fs::write(
        workspace.archive().join("manifest.json"),
        serde_json::json!({
            "format_version": 1,
            "head_entry_sha256": head["entry_sha256"],
            "record_count": 2,
        })
        .to_string(),
    )
    .expect("manifest");

    let (success, report, _) = workspace.invoke(&["verify"]);
    assert!(!success);
    let value = parse(&report);
    assert_eq!(value["issues"][0]["kind"]["kind"], "invalid_contract");
    assert_eq!(value["issues"][0]["kind"]["error"], "empty_field");
    assert_eq!(value["issues"][0]["kind"]["detail"], "channel_planes");
    assert_eq!(value["archive_issues"], Value::Array(vec![]));
}

#[test]
fn torn_multibyte_tail_repairs_without_utf8_errors() {
    let workspace = Workspace::new("torn-utf8");
    workspace.value(&["init"]);
    let source = workspace.scan("incoming", "Şükrü.tif", b"non-ascii-name-payload");
    workspace.value(&workspace.ingest_args(&source, "cap_sukru"));
    let ledger = workspace.archive().join("ledger.jsonl");
    let mut text = std::fs::read(&ledger).expect("ledger");
    let head = serde_json::from_slice::<Value>(&text).expect("entry json");
    let head_hash = head["entry_sha256"].as_str().expect("hash").to_owned();
    let mut torn = serde_json::json!({
        "prev_entry_sha256": head_hash,
        "entry_sha256": format!("sha256:{}", "a".repeat(64)),
        "record": { "original_filename": "Şükrü.tif" },
    })
    .to_string()
    .into_bytes();
    torn.truncate(torn.len() - 3);
    let offset = text.len() as u64;
    text.extend_from_slice(&torn);
    std::fs::write(&ledger, &text).expect("torn");

    let (success, report, stderr) = workspace.invoke(&["verify"]);
    assert!(!success, "verify must fail on a torn tail: {stderr}");
    let value = parse(&report);
    assert_eq!(value["archive_issues"][0]["kind"], "torn_ledger_tail");
    assert_eq!(value["archive_issues"][0]["line"], serde_json::json!(2));
    assert_eq!(
        value["archive_issues"][0]["byte_offset"],
        serde_json::json!(offset)
    );

    workspace.value(&["repair-manifest"]);
    let report = workspace.value(&["verify"]);
    assert_eq!(report["ok"], Value::Bool(true));
    assert!(workspace.raw_file_count() == 1);
}

#[test]
fn concurrent_ingest_processes_keep_the_archive_sound() {
    let workspace = Workspace::new("race");
    workspace.value(&["init"]);
    let handles: Vec<_> = (0..4)
        .map(|index| {
            let source = workspace.scan(
                &format!("dir_{index}"),
                "scan.tif",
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
    assert_eq!(count(&workspace.value(&["status"]), "capture_count"), 4);
    assert_eq!(workspace.raw_file_count(), 4);
    assert_eq!(workspace.value(&["verify"])["ok"], Value::Bool(true));
}

#[test]
fn stale_manifest_temp_does_not_brick_the_cli() {
    let workspace = Workspace::new("stale");
    workspace.value(&["init"]);
    std::fs::write(
        workspace.archive().join(".manifest.json.4242.0.tmp"),
        b"{partial",
    )
    .expect("stale");
    let source = workspace.scan("incoming", "scan.tif", b"after-crash");
    workspace.value(&workspace.ingest_args(&source, "cap_after"));
    let (success, report, _) = workspace.invoke(&["verify"]);
    assert!(!success);
    let value = parse(&report);
    assert_eq!(
        value["archive_issues"],
        serde_json::json!([{ "kind": "orphan_asset", "path": ".manifest.json.4242.0.tmp" }])
    );
    let repaired = workspace.value(&["repair-manifest"]);
    assert_eq!(
        repaired["quarantined_assets"],
        serde_json::json!(["quarantine/.manifest.json.4242.0.tmp"])
    );
    assert_eq!(workspace.value(&["verify"])["ok"], Value::Bool(true));
}

#[test]
fn verify_anchor_catches_a_rollback_with_a_rewritten_manifest() {
    let workspace = Workspace::new("anchor");
    workspace.value(&["init"]);
    let first = workspace.value(&workspace.ingest_args(
        &workspace.scan("dir_a", "scan.tif", b"anchor-payload-a"),
        "cap_anchor_01",
    ));
    let second = workspace.value(&workspace.ingest_args(
        &workspace.scan("dir_b", "scan.tif", b"anchor-payload-b"),
        "cap_anchor_02",
    ));
    let anchor = first["entry_sha256"].as_str().expect("anchor").to_owned();
    let head = second["entry_sha256"].as_str().expect("head").to_owned();
    let dropped = second["record"]["channel_planes"][0]["path"]
        .as_str()
        .expect("path")
        .to_owned();
    std::fs::remove_file(workspace.archive().join(&dropped)).expect("drop asset");
    let ledger = workspace.archive().join("ledger.jsonl");
    let text = std::fs::read_to_string(&ledger).expect("ledger");
    let kept: Vec<&str> = text.lines().take(1).collect();
    std::fs::write(&ledger, format!("{}\n", kept.join("\n"))).expect("truncate ledger");
    std::fs::write(
        workspace.archive().join("manifest.json"),
        serde_json::json!({
            "format_version": 1,
            "head_entry_sha256": anchor,
            "record_count": 1,
        })
        .to_string(),
    )
    .expect("rewrite manifest");
    assert_eq!(workspace.value(&["verify"])["ok"], Value::Bool(true));

    let (success, report, _) = workspace.invoke(&["verify", "--anchor", &head]);
    assert!(!success);
    let value = parse(&report);
    assert_eq!(value["archive_issues"][0]["kind"], "anchor_missing");
    assert_eq!(value["archive_issues"][0]["anchor"], head);

    let (success, report, _) = workspace.invoke(&["verify", "--anchor", &anchor]);
    assert!(success, "{report}");
}

#[test]
fn tampered_preview_and_icc_sidecars_fail_verification_end_to_end() {
    let boxed = platenpus_fixtures::WorkedBox::seeded("cli-sidecar-tamper");
    let invoke = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_platenpus"))
            .arg("--root")
            .arg(&boxed.root)
            .args(args)
            .output()
            .expect("run platenpus");
        (
            output.status.success(),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    };

    let (success, report, _) = invoke(&["verify"]);
    assert!(success, "{report}");

    let preview = boxed
        .root
        .join("archive")
        .join(platenpus_fixtures::PREVIEW_PATH);
    std::fs::write(&preview, b"tampered-preview").expect("tamper preview");
    let (success, report, _) = invoke(&["verify"]);
    assert!(!success, "preview tamper must fail: {report}");
    let value = parse(&report);
    assert_eq!(value["issues"][0]["kind"]["kind"], "asset_hash_mismatch");
    assert_eq!(
        value["issues"][0]["kind"]["path"],
        platenpus_fixtures::PREVIEW_PATH
    );
    std::fs::write(&preview, platenpus_fixtures::PREVIEW_BYTES).expect("restore preview");

    let icc = boxed
        .root
        .join("archive")
        .join(platenpus_fixtures::ICC_PATH);
    std::fs::write(&icc, b"tampered-icc").expect("tamper icc");
    let (success, report, _) = invoke(&["verify"]);
    assert!(!success, "icc tamper must fail: {report}");
    let value = parse(&report);
    let mismatches: Vec<&Value> = value["issues"]
        .as_array()
        .expect("issues")
        .iter()
        .filter(|issue| issue["kind"]["path"] == platenpus_fixtures::ICC_PATH)
        .collect();
    assert_eq!(mismatches.len(), 2);
    for issue in mismatches {
        assert_eq!(issue["kind"]["kind"], "asset_hash_mismatch");
    }
    std::fs::write(&icc, platenpus_fixtures::ICC_BYTES).expect("restore icc");
    assert!(invoke(&["verify"]).0);
}

#[test]
fn deleted_ledger_in_a_live_archive_reports_ledger_missing() {
    let workspace = Workspace::new("ledger-missing");
    workspace.value(&["init"]);
    let source = workspace.scan("incoming", "scan.tif", b"ledger-missing-payload");
    workspace.value(&workspace.ingest_args(&source, "cap_ledger_missing"));
    std::fs::remove_file(workspace.archive().join("ledger.jsonl")).expect("remove ledger");

    let (success, report, _) = workspace.invoke(&["verify"]);
    assert!(!success);
    let value = parse(&report);
    assert_eq!(
        value["archive_issues"],
        serde_json::json!([{ "kind": "ledger_missing" }])
    );
    let status = workspace.fails(&["status"]);
    assert_eq!(status["error_kind"], "archive");
    assert_eq!(status["archive_issue"]["kind"], "ledger_missing");
    let repaired = workspace.fails(&["repair-manifest"]);
    assert_eq!(repaired["archive_issue"]["kind"], "ledger_missing");
}

#[test]
fn repair_manifest_requires_a_known_anchor_for_a_missing_manifest() {
    let workspace = Workspace::new("repair-anchor");
    workspace.value(&["init"]);
    let source = workspace.scan("incoming", "scan.tif", b"anchor-repair-payload");
    let receipt = workspace.value(&workspace.ingest_args(&source, "cap_anchor_repair"));
    let anchor = receipt["entry_sha256"].as_str().expect("anchor").to_owned();
    let manifest_path = workspace.archive().join("manifest.json");

    std::fs::remove_file(&manifest_path).expect("remove manifest");
    let required = workspace.fails(&["repair-manifest"]);
    assert_eq!(required["archive_issue"]["kind"], "anchor_required");
    let unknown = workspace.fails(&[
        "repair-manifest",
        "--anchor",
        &format!("sha256:{}", "d".repeat(64)),
    ]);
    assert_eq!(unknown["archive_issue"]["kind"], "anchor_missing");
    assert!(!manifest_path.exists());

    let repaired = workspace.value(&["repair-manifest", "--anchor", &anchor]);
    assert_eq!(repaired["manifest"]["record_count"], serde_json::json!(1));
    assert!(workspace.value(&["verify"])["ok"].as_bool().expect("ok"));

    std::fs::write(&manifest_path, b"{not json").expect("corrupt manifest");
    let unreadable = workspace.fails(&["repair-manifest"]);
    assert_eq!(unreadable["archive_issue"]["kind"], "anchor_required");
    assert_eq!(
        std::fs::read(&manifest_path).expect("manifest"),
        b"{not json"
    );
    workspace.value(&["repair-manifest", "--anchor", &anchor]);
    assert_eq!(workspace.value(&["verify"])["ok"], Value::Bool(true));
}

#[test]
fn terminated_tampered_entry_is_a_chain_mismatch_and_is_never_truncated() {
    let workspace = Workspace::new("chain-mismatch");
    workspace.value(&["init"]);
    let source = workspace.scan("incoming", "scan.tif", b"chain-mismatch-payload");
    workspace.value(&workspace.ingest_args(&source, "cap_chain_mismatch"));
    let ledger = workspace.archive().join("ledger.jsonl");

    let previous = platenpus_core::entries(&workspace.root)
        .expect("entries")
        .last()
        .map(|entry| entry.entry_sha256().clone());
    let record = LedgerRecord::from_json(&platenpus_fixtures::geometry(
        "geom_chain_mismatch_rev1",
        1,
        "item_chain_mismatch",
        &Sha256Digest::from_hex(&"1".repeat(64)).expect("digest"),
    ))
    .expect("geometry");
    let sealed = LedgerEntry::seal(previous, record).expect("seal");
    let forged = serde_json::to_value(&sealed)
        .expect("entry json")
        .to_string()
        .replace(
            sealed.entry_sha256().as_str(),
            &format!("sha256:{}", "b".repeat(64)),
        );
    let mut text = std::fs::read_to_string(&ledger).expect("ledger");
    text.push_str(&forged);
    text.push('\n');
    std::fs::write(&ledger, &text).expect("append forged");

    let (success, report, _) = workspace.invoke(&["verify"]);
    assert!(!success);
    let value = parse(&report);
    let kinds: Vec<&str> = value["archive_issues"]
        .as_array()
        .expect("issues")
        .iter()
        .map(|issue| issue["kind"].as_str().expect("kind"))
        .collect();
    assert!(kinds.contains(&"chain_mismatch"), "{value}");
    assert!(!kinds.contains(&"torn_ledger_tail"), "{value}");

    let refused = workspace.fails(&["repair-manifest"]);
    assert_eq!(refused["archive_issue"]["kind"], "chain_mismatch");
    assert_eq!(std::fs::read_to_string(&ledger).expect("ledger"), text);
}

#[test]
fn append_drives_every_contract_record_through_the_cli() {
    let workspace = Workspace::new("append-contracts");
    workspace.value(&["init"]);
    let receipt = workspace.value(&workspace.ingest_args(
        &workspace.scan("incoming", "scan.tif", b"append-contract-payload"),
        "cap_append",
    ));
    let plane = &receipt["record"]["channel_planes"][0];
    let capture_sha = plane["sha256"].as_str().expect("sha").to_owned();
    let capture_path = plane["path"].as_str().expect("path").to_owned();
    let plane_bytes = std::fs::read(workspace.archive().join(&capture_path)).expect("asset");
    let sidecar_sha = platenpus_fixtures::digest_of(b"render-master-bytes");

    let geometry = serde_json::json!({
        "schema_version": "item_geometry.v1",
        "id": "geom_append_rev1",
        "revision": 1,
        "producer_version": "platenpus-crop/0.1.0",
        "logical_item_id": "item_append",
        "item_kind": "print",
        "sequence_index": 1,
        "front_region": {
            "capture_id": "cap_append",
            "capture_sha256": capture_sha,
            "coordinate_space": "source_raw",
            "polygon_px": [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
            "rotation_deg": 0.0,
            "source_to_canonical_3x3": [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
            "retained_border_intent": "tight_content",
            "output_dimensions_px": null,
        },
        "back_association": {
            "status": "none_captured",
            "capture_id": null,
            "capture_sha256": null,
            "polygon_px": null,
            "rotation_deg": null,
            "pair_confidence": null,
            "flip_model_used": "none",
            "blank_back_detected": false,
            "candidate_alternatives": [],
        },
        "review_state": "confirmed",
    });
    let sealed = workspace.value(&[
        "append",
        "--record",
        &workspace.record("geometry.json", &geometry),
    ]);
    assert_eq!(sealed["sequence"], serde_json::json!(2));
    assert_eq!(sealed["record"], geometry);
    let entry_sha = sealed["entry_sha256"].as_str().expect("entry sha");
    assert!(entry_sha.starts_with("sha256:") && entry_sha.len() == 71);

    let render = serde_json::json!({
        "schema_version": "render_repair.v1",
        "id": "ren_append_rev1",
        "revision": 1,
        "producer_version": "platenpus-color/0.1.0",
        "logical_item_id": "item_append",
        "immutable_original_ref": {
            "capture_id": "cap_append",
            "item_geometry_revision": 1,
            "rgb_sha256": capture_sha,
            "ir_sha256": null,
        },
        "working_space": "linear_display_p3",
        "film_physics": null,
        "ir_registration": null,
        "operations": [],
        "repair_safety": {
            "candidate_mask_sha256": null,
            "actual_changed_mask_sha256": null,
            "changed_fraction": 0.0,
            "user_protected_regions_px": [],
            "user_overrides": [],
        },
        "output_artifacts": {
            "master_rgb_tiff_sha256": sidecar_sha,
            "master_ir_tiff_sha256": null,
            "master_icc_profile": "Display P3",
            "preview_srgb_sha256": platenpus_fixtures::digest_of(b"preview-bytes"),
        },
        "preview_path": null,
    });
    let sealed = workspace.value(&[
        "append",
        "--record",
        &workspace.record("render.json", &render),
    ]);
    assert_eq!(sealed["sequence"], serde_json::json!(3));
    assert_eq!(sealed["record"], render);

    let assertion = serde_json::json!({
        "schema_version": "assertion.v1",
        "id": "asrt_append_rev1",
        "revision": 1,
        "producer_version": "platenpus-enrich/0.1.0",
        "logical_item_id": "item_append",
        "subject_kind": "item",
        "subject_key": null,
        "field_name": "caption_text",
        "value": { "kind": "text", "text": "Grandpa on the pier" },
        "evidence": null,
        "provenance": {
            "asserted_by": "user",
            "model_id": null,
            "confidence": 1.0,
        },
        "state": "confirmed",
        "superseded_revision": null,
        "conflicts_with_assertion_ids": [],
    });
    let sealed = workspace.value(&[
        "append",
        "--record",
        &workspace.record("assertion.json", &assertion),
    ]);
    assert_eq!(sealed["sequence"], serde_json::json!(4));

    let export = serde_json::json!({
        "schema_version": "export_receipt.v1",
        "id": "exp_append_rev1",
        "revision": 1,
        "producer_version": "platenpus-export/0.1.0",
        "attempt_id": "batch_append_01",
        "destination": {
            "kind": "archival_folder",
            "target_id": "folder_bodrum",
            "contract_version": "folder_v1",
        },
        "logical_item_id": "item_append",
        "item_revision_refs": { "geometry_rev": 1, "render_rev": 1, "assertion_revs": [1] },
        "field_projection_policy": {
            "edtf_display_anchor_used": null,
            "person_tags_to_keywords": false,
            "back_handling": "separate_linked_asset",
            "tz_inference_rule": "exact_offset",
        },
        "side_selection": "front_primary",
        "payload_sha256": platenpus_fixtures::digest_of(&plane_bytes),
        "retained_payload_path": null,
        "status": "succeeded",
        "remote_id": "folder-item-append",
        "field_outcomes": {},
    });
    let sealed = workspace.value(&[
        "append",
        "--record",
        &workspace.record("export.json", &export),
    ]);
    assert_eq!(sealed["sequence"], serde_json::json!(5));

    let evaluation = serde_json::json!({
        "schema_version": "evaluation_run.v1",
        "id": "eval_append_rev1",
        "revision": 1,
        "producer_version": "platenpus-climb/0.1.0",
        "climb_name": "climb-crop",
        "corpus_id": "corpus_v0_dev",
        "split": "v0_dev",
        "baseline_id": "baseline_crop_v0",
        "candidate_git_sha": "0350681",
        "artifact_sha256": platenpus_fixtures::digest_of(b"artifact"),
        "host_environment": {
            "os": "macOS",
            "os_version": "15.4",
            "cpu": "Apple M4 Max",
            "memory_bytes": 68719476736_u64,
        },
        "hypothesis": "Edge-only deskew raises corner accuracy",
        "preregistered_primary_metric": "corner_rmse_px",
        "gates": { "primary_metric_non_regression": "pass" },
        "missing_cells": [],
        "random_seed": 7,
        "sample_unit": "bed",
        "scores": { "point_estimate": 1.82, "ci95_low": 1.71, "ci95_high": 1.94, "per_stratum": null },
        "cost_and_time": { "wall_seconds": 412.0, "council_tokens_cost_units": 3.5 },
        "decision": "keep_new_best",
    });
    let sealed = workspace.value(&[
        "append",
        "--record",
        &workspace.record("evaluation.json", &evaluation),
    ]);
    assert_eq!(sealed["sequence"], serde_json::json!(6));

    let report = workspace.value(&["verify"]);
    assert_eq!(report["ok"], Value::Bool(true), "{report}");
    assert_eq!(report["records_checked"], serde_json::json!(6));
    let summary = workspace.value(&["status"]);
    assert_eq!(count(&summary, "capture_count"), 1);
    assert_eq!(count(&summary, "logical_item_count"), 1);
    assert_eq!(count(&summary, "evaluation_runs"), 1);
}

#[test]
fn append_rejects_a_logically_invalid_record_without_touching_the_ledger() {
    let workspace = Workspace::new("append-invalid");
    workspace.value(&["init"]);
    let dangling = platenpus_fixtures::geometry(
        "geom_dangling_rev1",
        1,
        "item_dangling",
        &Sha256Digest::from_hex(&"9".repeat(64)).expect("digest"),
    );
    let path = workspace.record(
        "dangling.json",
        &serde_json::from_str(&dangling).expect("geometry json"),
    );
    let rejected = workspace.fails(&["append", "--record", &path]);
    assert_eq!(rejected["error_kind"], "invariant");
    assert_eq!(rejected["issue"]["kind"], "dangling_capture");
    assert_eq!(
        workspace.value(&["status"])["capture_count"],
        serde_json::json!(0)
    );

    let malformed = workspace.scan("records", "malformed.json", b"{not json");
    let rejected = workspace.fails(&["append", "--record", &malformed]);
    assert_eq!(rejected["error_kind"], "json");
    let unknown = workspace.scan(
        "records",
        "unknown.json",
        br#"{"schema_version":"future.v9"}"#,
    );
    let rejected = workspace.fails(&["append", "--record", &unknown]);
    assert_eq!(rejected["error_kind"], "unknown_contract");
    assert_eq!(workspace.value(&["verify"])["ok"], Value::Bool(true));
}

#[test]
fn a_future_manifest_version_with_extra_fields_is_refused_without_writing() {
    let workspace = Workspace::new("manifest-probe");
    workspace.value(&["init"]);
    let receipt = workspace.value(&workspace.ingest_args(
        &workspace.scan("incoming", "scan.tif", b"probe-payload"),
        "cap_probe",
    ));
    let anchor = receipt["entry_sha256"].as_str().expect("anchor").to_owned();
    let manifest_path = workspace.archive().join("manifest.json");
    let manifest = parse(&std::fs::read_to_string(&manifest_path).expect("manifest"));
    std::fs::write(
        &manifest_path,
        serde_json::json!({
            "format_version": 2,
            "head_entry_sha256": manifest["head_entry_sha256"],
            "record_count": manifest["record_count"],
            "future_field": true,
        })
        .to_string(),
    )
    .expect("future manifest");
    let before = std::fs::read(&manifest_path).expect("manifest");

    let (success, report, _) = workspace.invoke(&["verify"]);
    assert!(!success);
    let value = parse(&report);
    assert_eq!(
        value["archive_issues"],
        serde_json::json!([
            { "kind": "manifest_version_unsupported", "found": 2, "expected": 1 }
        ])
    );

    let refused = workspace.fails(&["repair-manifest", "--anchor", &anchor]);
    assert_eq!(
        refused["archive_issue"]["kind"],
        "manifest_version_unsupported"
    );
    assert_eq!(refused["archive_issue"]["found"], serde_json::json!(2));
    assert_eq!(std::fs::read(&manifest_path).expect("manifest"), before);
}

#[test]
fn append_retries_idempotently_after_a_lost_ack() {
    let workspace = Workspace::new("append-idempotent");
    workspace.value(&["init"]);
    let receipt = workspace.value(&workspace.ingest_args(
        &workspace.scan("incoming", "scan.tif", b"append-idempotent-payload"),
        "cap_append_idem",
    ));
    let capture_sha = receipt["record"]["channel_planes"][0]["sha256"].clone();
    let geometry = serde_json::json!({
        "schema_version": "item_geometry.v1",
        "id": "geom_idem_rev1",
        "revision": 1,
        "producer_version": "platenpus-crop/0.1.0",
        "logical_item_id": "item_idem",
        "item_kind": "print",
        "sequence_index": 1,
        "front_region": {
            "capture_id": "cap_append_idem",
            "capture_sha256": capture_sha,
            "coordinate_space": "source_raw",
            "polygon_px": [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
            "rotation_deg": 0.0,
            "source_to_canonical_3x3": [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
            "retained_border_intent": "tight_content",
            "output_dimensions_px": null,
        },
        "back_association": {
            "status": "none_captured",
            "capture_id": null,
            "capture_sha256": null,
            "polygon_px": null,
            "rotation_deg": null,
            "pair_confidence": null,
            "flip_model_used": "none",
            "blank_back_detected": false,
            "candidate_alternatives": [],
        },
        "review_state": "confirmed",
    });
    let path = workspace.record("idem.json", &geometry);
    let first = workspace.value(&["append", "--record", &path]);
    let retried = workspace.value(&["append", "--record", &path]);
    assert_eq!(retried["entry_sha256"], first["entry_sha256"]);
    assert_eq!(retried["sequence"], first["sequence"]);
    assert_eq!(retried["record"], geometry);
    assert_eq!(
        count(&workspace.value(&["status"]), "logical_item_count"),
        1
    );

    let mut conflicting = geometry;
    conflicting["logical_item_id"] = serde_json::json!("item_other");
    let conflict_path = workspace.record("idem_conflict.json", &conflicting);
    let rejected = workspace.fails(&["append", "--record", &conflict_path]);
    assert_eq!(rejected["error_kind"], "invariant");
    assert_eq!(rejected["issue"]["kind"], "duplicate_id");
    assert_eq!(
        workspace.value(&["verify"])["records_checked"],
        serde_json::json!(2)
    );
}

#[test]
fn a_hand_placed_plane_path_is_refused_and_never_write_path_addressed_bytes() {
    let workspace = Workspace::new("plane-addressing");
    workspace.value(&["init"]);
    let receipt = workspace.value(&workspace.ingest_args(
        &workspace.scan("incoming", "scan.tif", b"plane-address-payload"),
        "cap_plane",
    ));
    let mut capture = receipt["record"].clone();
    capture["id"] = serde_json::json!("cap_hand_placed");
    capture["channel_planes"][0]["path"] = serde_json::json!("raw/hand_placed.tif");
    std::fs::write(
        workspace.archive().join("raw/hand_placed.tif"),
        b"hand placed",
    )
    .expect("hand placed");

    let rejected = workspace.fails(&[
        "append",
        "--record",
        &workspace.record("hand.json", &capture),
    ]);
    assert_eq!(rejected["error_kind"], "invariant");
    assert_eq!(rejected["issue"]["kind"], "non_content_addressed_plane");
    let (success, report, _) = workspace.invoke(&["verify"]);
    assert!(!success);
    let value = parse(&report);
    assert_eq!(
        value["archive_issues"],
        serde_json::json!([{ "kind": "orphan_asset", "path": "raw/hand_placed.tif" }])
    );
    let repaired = workspace.value(&["repair-manifest"]);
    assert_eq!(
        repaired["quarantined_assets"],
        serde_json::json!(["quarantine/hand_placed.tif"])
    );
    assert_eq!(workspace.value(&["verify"])["ok"], Value::Bool(true));
}

#[test]
fn an_unreferenced_preview_sidecar_is_reported_and_quarantined() {
    let workspace = Workspace::new("preview-orphan");
    workspace.value(&["init"]);
    std::fs::create_dir_all(workspace.archive().join("preview")).expect("preview");
    std::fs::write(
        workspace.archive().join("preview/stale_sidecar.jpg"),
        b"never referenced",
    )
    .expect("sidecar");
    let (success, report, _) = workspace.invoke(&["verify"]);
    assert!(!success);
    let value = parse(&report);
    assert_eq!(
        value["archive_issues"],
        serde_json::json!([{ "kind": "orphan_asset", "path": "preview/stale_sidecar.jpg" }])
    );
    let repaired = workspace.value(&["repair-manifest"]);
    assert_eq!(
        repaired["quarantined_assets"],
        serde_json::json!(["quarantine/stale_sidecar.jpg"])
    );
    assert!(
        !workspace
            .archive()
            .join("preview/stale_sidecar.jpg")
            .exists()
    );
    assert_eq!(workspace.value(&["verify"])["ok"], Value::Bool(true));
}

#[test]
fn a_subdirectory_inside_raw_is_unexpected_and_blocks_repair() {
    let workspace = Workspace::new("raw-subdir");
    workspace.value(&["init"]);
    workspace.value(&workspace.ingest_args(
        &workspace.scan("incoming", "scan.tif", b"raw-subdir-payload"),
        "cap_subdir",
    ));
    std::fs::create_dir_all(workspace.archive().join("raw/subdir")).expect("subdir");
    let manifest_path = workspace.archive().join("manifest.json");
    let before = std::fs::read(&manifest_path).expect("manifest");

    let (success, report, _) = workspace.invoke(&["verify"]);
    assert!(!success);
    let value = parse(&report);
    assert_eq!(
        value["archive_issues"],
        serde_json::json!([{ "kind": "unexpected_directory", "path": "raw/subdir" }])
    );

    let refused = workspace.fails(&["repair-manifest"]);
    assert_eq!(refused["archive_issue"]["kind"], "unexpected_directory");
    assert_eq!(refused["archive_issue"]["path"], "raw/subdir");
    assert_eq!(std::fs::read(&manifest_path).expect("manifest"), before);
}

#[cfg(unix)]
#[test]
fn a_symlinked_raw_asset_is_rejected_as_not_a_regular_file() {
    use std::os::unix::fs::symlink;

    let workspace = Workspace::new("asset-symlink");
    workspace.value(&["init"]);
    let source = workspace.scan("incoming", "scan.tif", b"asset-symlink-payload");
    let receipt = workspace.value(&workspace.ingest_args(&source, "cap_symlink"));
    let relative = receipt["record"]["channel_planes"][0]["path"]
        .as_str()
        .expect("path")
        .to_owned();
    let asset = workspace.archive().join(&relative);
    let external = workspace.root.join("external-copy.tif");
    std::fs::copy(&asset, &external).expect("copy");
    let bytes = std::fs::read(&asset).expect("bytes");
    std::fs::remove_file(&asset).expect("remove");
    symlink(&external, &asset).expect("symlink");

    let (success, report, _) = workspace.invoke(&["verify"]);
    assert!(!success, "symlink must fail verification: {report}");
    let value = parse(&report);
    assert_eq!(
        value["issues"],
        serde_json::json!([{
            "record_id": "cap_symlink",
            "kind": { "kind": "asset_not_regular_file", "path": relative },
        }])
    );
    assert_eq!(std::fs::read(&external).expect("external copy"), bytes);
}

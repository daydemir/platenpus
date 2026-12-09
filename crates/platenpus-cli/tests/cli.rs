use platenpus_contracts::{
    PhysicalSide, ProducerVersion, RecordId, Revision, Sha256Digest, UtcTimestamp,
};
use platenpus_core::{LedgerEntry, LedgerRecord};
use platenpus_fixtures::{
    Fact, WorkedBox, assertion_record, digest_of, evaluation_record, export_record,
    geometry_record, icc_path, record_value, render_record, sandbox, seal_into_root, tamper,
};
use serde_json::{Value, json};
use std::path::PathBuf;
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
        run(&self.root, args)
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
            value["error_kind"].is_string() && value["message"].is_string(),
            "stderr must be structured JSON: {stderr}"
        );
        value
    }

    fn fails_with(&self, args: &[&str], error_kind: &str) -> Value {
        let value = self.fails(args);
        assert_eq!(value["error_kind"], error_kind, "{args:?} -> {value}");
        value
    }

    fn verify_fail(&self) -> Value {
        let (success, report, stderr) = self.invoke(&["verify"]);
        assert!(!success, "verify must fail: {stderr}");
        parse(&report)
    }

    fn repair(&self) -> Value {
        self.value(&["repair-manifest"])
    }

    fn init(&self) {
        self.value(&["init"]);
    }

    fn archive(&self) -> PathBuf {
        self.root.join("archive")
    }

    fn ledger(&self) -> PathBuf {
        self.archive().join("ledger.jsonl")
    }

    fn manifest(&self) -> PathBuf {
        self.archive().join("manifest.json")
    }

    fn raw_count(&self) -> usize {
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
        self.scan(
            "records",
            name,
            &serde_json::to_vec(record).expect("record json"),
        )
    }

    fn ingest(&self, name: &str, bytes: &[u8], capture_id: &str) -> Value {
        self.value(&self.ingest_args(&self.scan("incoming", name, bytes), capture_id))
    }

    fn entries(&self) -> Vec<LedgerEntry> {
        platenpus_core::entries(&self.root).expect("entries")
    }

    fn head(&self) -> Sha256Digest {
        self.entries().last().expect("head").entry_sha256().clone()
    }

    fn assert_ok(&self) {
        assert_eq!(self.value(&["verify"])["ok"], Value::Bool(true));
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn run(root: &PathBuf, args: &[&str]) -> (bool, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_platenpus"))
        .arg("--root")
        .arg(root)
        .args(args)
        .output()
        .expect("run platenpus");
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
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

fn parse(text: &str) -> Value {
    match text.trim().is_empty() {
        true => Value::Null,
        false => serde_json::from_str(text).expect("structured JSON"),
    }
}

fn count(map: &Value, key: &str) -> u64 {
    map[key].as_u64().expect("numeric key")
}

fn revision(value: u32) -> Revision {
    Revision::new(value).expect("revision")
}

#[test]
fn init_status_and_verify_round_trip() {
    let workspace = Workspace::new("roundtrip");
    let summary = workspace.value(&["init"]);
    assert_eq!(count(&summary, "capture_count"), 0);
    assert_eq!(count(&summary, "evaluation_runs"), 0);
    let report = workspace.value(&["verify"]);
    assert_eq!(report["ok"], Value::Bool(true));
    assert_eq!(report["issues"], json!([]));
    for entry in std::fs::read_dir(&workspace.root).expect("read root") {
        assert_eq!(entry.expect("entry").file_name(), "archive");
    }
    assert!(workspace.manifest().is_file());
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
            "help must be human text: {args:?}"
        );
        assert!(stderr.trim().is_empty(), "help must not use stderr");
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
        assert!(stdout.contains(side), "--side must list {side}");
    }
    for flag in ["--icc-profile", "--ir-plane"] {
        assert!(stdout.contains(flag), "ingest must expose {flag}");
    }
}

#[test]
fn typed_error_kinds_are_stable_for_machine_callers() {
    let workspace = Workspace::new("error-kinds");
    workspace.init();
    let source = workspace.scan("incoming", "scan.tif", b"payload");

    assert_eq!(
        workspace.fails(&["init"])["error_kind"],
        "already_initialized"
    );
    assert_eq!(
        workspace.fails(&["definitely-not-a-command"])["error_kind"],
        "invalid_arguments"
    );
    assert_eq!(
        workspace.fails(&[
            "density",
            "--transmittance",
            "0.5",
            "--base-transmittance",
            "0"
        ])["error_kind"],
        "contract"
    );
    assert_eq!(
        workspace.fails(&workspace.ingest_args("no-such-file.tif", "cap_missing_source"))["error_kind"],
        "io"
    );

    let args = workspace.ingest_args(&source, "cap_dup");
    let first = workspace.value(&args);
    let retried = workspace.value(&args);
    assert_eq!(retried["entry_sha256"], first["entry_sha256"]);
    assert_eq!(retried["sequence"], first["sequence"]);
    let conflicting = workspace.fails(&workspace.ingest_args(
        &workspace.scan("elsewhere", "scan.tif", b"different-payload"),
        "cap_dup",
    ));
    assert_eq!(conflicting["error_kind"], "invariant");
    assert_eq!(conflicting["issue"]["kind"], "duplicate_id");
}

#[test]
fn not_initialized_is_reported_by_kind() {
    let workspace = Workspace::new("uninitialized");
    for command in ["status", "verify"] {
        assert_eq!(workspace.fails(&[command])["error_kind"], "not_initialized");
    }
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
    assert_eq!(one["epsilon"], json!(1e-6));

    let (success, stdout, stderr) = workspace.invoke(&[
        "density",
        "--transmittance",
        "0.5",
        "--base-transmittance",
        "0.5",
    ]);
    assert!(success, "{stdout} {stderr}");
    assert!(!stdout.contains("-0.0"), "clear base must never print -0.0");
    assert_eq!(parse(&stdout)["relative_optical_density"], json!(0.0));

    for (transmittance, base) in [("0.5", "0"), ("1.5", "0.5"), ("0.5", "1.5")] {
        workspace.fails(&[
            "density",
            "--transmittance",
            transmittance,
            "--base-transmittance",
            base,
        ]);
    }
}

#[test]
fn ingest_is_content_addressed_and_rejects_duplicates() {
    let workspace = Workspace::new("ingest");
    workspace.init();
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
    assert!(receipt["record"]["icc_profile_ref"].is_null());
    assert_eq!(receipt["sequence"], json!(1));
    let anchor = receipt["entry_sha256"].as_str().expect("anchor");
    assert!(anchor.starts_with("sha256:") && anchor.len() == 71);
    assert_eq!(Some(anchor), Some(workspace.head().as_str()));

    let twin = workspace.value(&workspace.ingest_args(
        &workspace.scan("dir_b", "scan.tif", b"other-bytes"),
        "cap_ingest_02",
    ));
    assert_ne!(twin["record"]["channel_planes"][0]["path"], plane["path"]);
    assert_eq!(
        twin["record"]["channel_planes"][0]["original_filename"],
        plane["original_filename"]
    );
    assert_eq!(workspace.raw_count(), 2);
    assert_eq!(count(&workspace.value(&["status"]), "capture_count"), 2);
    workspace.assert_ok();

    let retried = workspace.value(&workspace.ingest_args(&first_source, "cap_ingest_01"));
    assert_eq!(retried["entry_sha256"], receipt["entry_sha256"]);
    assert_eq!(retried["sequence"], receipt["sequence"]);
    assert_eq!(workspace.raw_count(), 2);
    let conflicting = workspace.fails(&workspace.ingest_args(
        &workspace.scan("dir_c", "scan.tif", b"other-bytes"),
        "cap_ingest_01",
    ));
    assert_eq!(conflicting["issue"]["kind"], "duplicate_id");
    assert_eq!(workspace.raw_count(), 2);
}

#[test]
fn identical_bytes_share_one_raw_file_whatever_the_extension() {
    let workspace = Workspace::new("dedup");
    workspace.init();
    let first = workspace.value(&workspace.ingest_args(
        &workspace.scan("upper", "SCAN.TIF", b"case-payload"),
        "cap_case_01",
    ));
    let second = workspace.value(&workspace.ingest_args(
        &workspace.scan("lower", "scan.tiff", b"case-payload"),
        "cap_case_02",
    ));
    let plane = &first["record"]["channel_planes"][0];
    assert_eq!(plane["path"], second["record"]["channel_planes"][0]["path"]);
    assert_eq!(plane["original_filename"], "SCAN.TIF");
    assert_eq!(
        second["record"]["channel_planes"][0]["original_filename"],
        "scan.tiff"
    );
    let stored = plane["path"].as_str().expect("path");
    assert!(
        stored.starts_with("raw/") && !stored.contains('.'),
        "{stored}"
    );
    assert_eq!(workspace.raw_count(), 1);

    let extensionless = workspace.value(&workspace.ingest_args(
        &workspace.scan("incoming", "scan", b"extensionless-payload"),
        "cap_no_ext",
    ));
    assert_eq!(
        extensionless["record"]["channel_planes"][0]["original_filename"],
        "scan"
    );
    assert_eq!(workspace.raw_count(), 2);
    assert_eq!(count(&workspace.value(&["status"]), "capture_count"), 3);
    workspace.assert_ok();
}

#[test]
fn a_measured_icc_profile_and_ir_plane_are_content_addressed() {
    let workspace = Workspace::new("measured-planes");
    workspace.init();
    let icc = workspace.scan("sidecars", "profile.icc", b"icc-bytes");
    let ir = workspace.scan("sidecars", "ir.tif", b"ir-bytes");
    let source = workspace.scan("incoming", "scan.tif", b"rgb-bytes");
    let receipt = workspace.value(&[
        "ingest",
        "--source",
        &source,
        "--icc-profile",
        &icc,
        "--ir-plane",
        &ir,
        "--capture-id",
        "cap_measured",
        "--batch-id",
        "batch_it",
        "--side",
        "front",
        "--captured-at",
        "2026-12-09T07:00:00Z",
    ]);
    let record = &receipt["record"];
    assert_eq!(
        record["icc_profile_ref"]["path"],
        json!(format!("profiles/{}.icc", digest_of(b"icc-bytes").hex()))
    );
    assert_eq!(
        record["icc_profile_ref"]["sha256"],
        json!(digest_of(b"icc-bytes"))
    );
    let ir_plane = record["channel_planes"]
        .as_array()
        .expect("planes")
        .iter()
        .find(|plane| plane["role"] == "ir")
        .expect("ir plane");
    assert_eq!(ir_plane["sha256"], json!(digest_of(b"ir-bytes")));
    assert_eq!(ir_plane["channel_order"], "unknown");
    assert_eq!(ir_plane["original_filename"], "ir.tif");
    assert_ne!(
        ir_plane["original_filename"],
        record["channel_planes"][0]["original_filename"]
    );
    assert_eq!(record["channel_planes"][0]["original_filename"], "scan.tif");
    workspace.assert_ok();
    assert_eq!(workspace.raw_count(), 2);
}

#[test]
fn a_non_utc_timestamp_is_rejected_with_no_files_written() {
    let workspace = Workspace::new("utc");
    workspace.init();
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
    assert_eq!(workspace.raw_count(), 0);
    assert_eq!(count(&workspace.value(&["status"]), "capture_count"), 0);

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
    workspace.assert_ok();
}

#[test]
fn invalid_arguments_write_nothing() {
    let workspace = Workspace::new("reject");
    workspace.init();
    let source = workspace.scan("incoming", "scan.tif", b"payload");
    for args in [
        vec![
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
        ],
        vec![
            "ingest",
            "--source",
            &source,
            "--capture-id",
            "cap_bad_02",
            "--batch-id",
            "batch_it",
            "--captured-at",
            "not-a-timestamp",
        ],
        vec!["ingest", "--source", &source, "--capture-id", "cap_bad_03"],
        vec![
            "ingest",
            "--source",
            &source,
            "--capture-id",
            "cap_bad_04",
            "--batch-id",
            "batch_it",
            "--side",
            "front",
            "--captured-at",
            "2026-12-09T07:00:00Z",
            "--ir-plane",
            "no-such-ir.tif",
        ],
    ] {
        let rejected = workspace.fails(&args);
        assert!(
            matches!(
                rejected["error_kind"].as_str(),
                Some("invalid_arguments" | "io")
            ),
            "{args:?} -> {rejected}"
        );
    }
    assert_eq!(workspace.raw_count(), 0);
    workspace.assert_ok();
}

#[test]
fn a_tampered_asset_and_ledger_both_fail_verification() {
    let workspace = Workspace::new("tamper");
    workspace.init();
    let receipt = workspace.ingest("scan.tif", b"asset-bytes", "cap_ingest_01");
    let asset = workspace.archive().join(
        receipt["record"]["channel_planes"][0]["path"]
            .as_str()
            .expect("path"),
    );
    let mut bytes = std::fs::read(&asset).expect("read");
    bytes.push(0);
    tamper(&asset, &bytes);
    let report = workspace.verify_fail();
    assert_eq!(report["issues"][0]["kind"]["kind"], "asset_hash_mismatch");

    let text = std::fs::read_to_string(workspace.ledger()).expect("ledger");
    std::fs::write(
        workspace.ledger(),
        text.replace("cap_ingest_01", "cap_ingest_09"),
    )
    .expect("tamper");
    let report = workspace.verify_fail();
    assert_eq!(report["archive_issues"][0]["kind"], "chain_mismatch");
}

#[test]
fn repair_manifest_quarantines_an_orphan_and_refuses_a_stray_directory() {
    let workspace = Workspace::new("quarantine");
    workspace.init();
    workspace.ingest("crash.tif", b"crash-payload", "cap_crash");
    let orphan = workspace.archive().join("raw/orphan_left_by_crash.tif");
    std::fs::write(&orphan, b"unreferenced").expect("orphan");
    assert_eq!(
        workspace.verify_fail()["archive_issues"],
        json!([{ "kind": "orphan_asset", "path": "raw/orphan_left_by_crash.tif" }])
    );
    let repaired = workspace.repair();
    assert_eq!(
        repaired["quarantined_assets"],
        json!(["quarantine/orphan_left_by_crash.tif"])
    );
    assert_eq!(repaired["ledger_action"]["kind"], "none");
    assert!(!orphan.exists());
    assert_eq!(repaired["manifest"]["record_count"], json!(1));
    assert_eq!(
        repaired["manifest"]["head_entry_sha256"],
        json!(workspace.head())
    );
    assert_eq!(count(&workspace.value(&["status"]), "capture_count"), 1);
    workspace.assert_ok();

    std::fs::create_dir_all(workspace.archive().join("scratch")).expect("scratch");
    assert_eq!(
        workspace.verify_fail()["archive_issues"],
        json!([{ "kind": "unexpected_directory", "path": "scratch" }])
    );
    assert_eq!(
        workspace.fails_with(&["repair-manifest"], "archive")["archive_issue"]["kind"],
        "unexpected_directory"
    );
}

#[test]
fn repair_manifest_recovers_a_one_entry_behind_manifest() {
    let workspace = Workspace::new("repair");
    workspace.init();
    workspace.ingest("scan.tif", b"asset-bytes", "cap_ingest_01");
    let manifest = parse(&std::fs::read_to_string(workspace.manifest()).expect("manifest"));
    std::fs::write(
        workspace.manifest(),
        json!({ "format_version": 1, "head_entry_sha256": null, "record_count": 0 }).to_string(),
    )
    .expect("write");
    let report = workspace.verify_fail();
    assert_eq!(
        report["archive_issues"][0]["kind"],
        "manifest_behind_ledger"
    );
    let repaired = workspace.repair();
    assert_eq!(
        repaired["manifest"]["record_count"],
        manifest["record_count"]
    );
    assert_eq!(
        repaired["manifest"]["head_entry_sha256"],
        manifest["head_entry_sha256"]
    );
    workspace.assert_ok();
}

#[test]
fn a_manifest_two_entries_behind_is_a_mismatch_repair_refuses() {
    let workspace = Workspace::new("behind-two");
    workspace.init();
    for (index, bytes) in [b"one".as_slice(), b"two", b"three"].iter().enumerate() {
        workspace.ingest("scan.tif", bytes, &format!("cap_behind_{index}"));
    }
    let head = workspace
        .entries()
        .first()
        .expect("first")
        .entry_sha256()
        .clone();
    std::fs::write(
        workspace.manifest(),
        json!({ "format_version": 1, "head_entry_sha256": head, "record_count": 1 }).to_string(),
    )
    .expect("write");
    let report = workspace.verify_fail();
    assert_eq!(report["archive_issues"][0]["kind"], "manifest_mismatch");
    let refused = workspace.fails(&["repair-manifest"]);
    assert_eq!(refused["archive_issue"]["kind"], "manifest_mismatch");
}

#[test]
fn an_invalid_contract_entry_serializes_a_clean_verifier_report() {
    let workspace = Workspace::new("invalid-contract");
    workspace.init();
    workspace.ingest("scan.tif", b"payload", "cap_ok");
    let bad = platenpus_contracts::CaptureRecord {
        schema_version: platenpus_contracts::Contract::CaptureV1,
        id: RecordId::new("cap_empty_planes").expect("id"),
        revision: revision(1),
        producer_version: ProducerVersion::new("platenpus-cli/0.1.0").expect("producer"),
        batch_id: platenpus_contracts::BatchId::new("batch_it").expect("batch"),
        physical_side: PhysicalSide::Front,
        pass_index: std::num::NonZeroU32::MIN,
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
        channel_planes: Vec::new(),
        completion_state: platenpus_contracts::CompletionState::Completed,
        captured_at_utc: UtcTimestamp::parse("2026-12-09T07:00:00Z").expect("stamp"),
    };
    let entry = LedgerEntry::seal(Some(workspace.head()), LedgerRecord::Capture(Box::new(bad)))
        .expect("seal");
    seal_into_root(&workspace.root, &entry);

    let value = workspace.verify_fail();
    assert_eq!(value["issues"][0]["kind"]["kind"], "invalid_contract");
    assert_eq!(value["issues"][0]["kind"]["error"], "empty_field");
    assert_eq!(value["issues"][0]["kind"]["detail"], "channel_planes");
    assert_eq!(value["archive_issues"], json!([]));
}

#[test]
fn a_torn_multibyte_tail_repairs_without_utf8_errors() {
    let workspace = Workspace::new("torn-utf8");
    workspace.init();
    let source = workspace.scan("incoming", "Şükrü.tif", b"non-ascii-name-payload");
    workspace.value(&workspace.ingest_args(&source, "cap_sukru"));
    let mut text = std::fs::read(workspace.ledger()).expect("ledger");
    let head = serde_json::from_slice::<Value>(&text).expect("entry json");
    let mut torn = json!({
        "prev_entry_sha256": head["entry_sha256"],
        "entry_sha256": format!("sha256:{}", "a".repeat(64)),
        "record": { "original_filename": "Şükrü.tif" },
    })
    .to_string()
    .into_bytes();
    torn.truncate(torn.len() - 3);
    let offset = text.len() as u64;
    text.extend_from_slice(&torn);
    std::fs::write(workspace.ledger(), &text).expect("torn");

    let (success, report, stderr) = workspace.invoke(&["verify"]);
    assert!(!success, "verify must fail on a torn tail: {stderr}");
    let value = parse(&report);
    assert_eq!(value["archive_issues"][0]["kind"], "torn_ledger_tail");
    assert_eq!(value["archive_issues"][0]["line"], json!(2));
    assert_eq!(value["archive_issues"][0]["byte_offset"], json!(offset));

    workspace.repair();
    workspace.assert_ok();
    assert_eq!(workspace.raw_count(), 1);
}

#[test]
fn concurrent_ingest_processes_keep_the_archive_sound() {
    let workspace = Workspace::new("race");
    workspace.init();
    let sources: Vec<(String, PathBuf)> = (0..4)
        .map(|index| {
            let source = workspace.scan(
                &format!("dir_{index}"),
                "scan.tif",
                format!("payload-{index}").as_bytes(),
            );
            (source, workspace.root.clone())
        })
        .collect();
    let handles: Vec<_> = sources
        .into_iter()
        .enumerate()
        .map(|(index, (source, root))| {
            std::thread::spawn(move || {
                let (success, _, stderr) = run(
                    &root,
                    &[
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
                    ],
                );
                assert!(success, "ingest {index} failed: {stderr}");
            })
        })
        .collect();
    for handle in handles {
        handle.join().expect("join");
    }
    assert_eq!(count(&workspace.value(&["status"]), "capture_count"), 4);
    assert_eq!(workspace.raw_count(), 4);
    workspace.assert_ok();
}

#[test]
fn stale_manifest_temp_does_not_brick_the_cli() {
    let workspace = Workspace::new("stale");
    workspace.init();
    std::fs::write(
        workspace.archive().join(".manifest.json.4242.0.tmp"),
        b"{partial",
    )
    .expect("stale");
    workspace.ingest("scan.tif", b"after-crash", "cap_after");
    let report = workspace.verify_fail();
    assert_eq!(
        report["archive_issues"],
        json!([{ "kind": "orphan_asset", "path": ".manifest.json.4242.0.tmp" }])
    );
    assert_eq!(
        workspace.repair()["quarantined_assets"],
        json!(["quarantine/.manifest.json.4242.0.tmp"])
    );
    workspace.assert_ok();
}

#[test]
fn verify_anchor_catches_a_rollback_with_a_rewritten_manifest() {
    let workspace = Workspace::new("anchor");
    workspace.init();
    let first = workspace.ingest("a.tif", b"anchor-payload-a", "cap_anchor_01");
    let second = workspace.ingest("b.tif", b"anchor-payload-b", "cap_anchor_02");
    let anchor = first["entry_sha256"].as_str().expect("anchor").to_owned();
    let head = second["entry_sha256"].as_str().expect("head").to_owned();
    let dropped = second["record"]["channel_planes"][0]["path"]
        .as_str()
        .expect("path")
        .to_owned();
    std::fs::remove_file(workspace.archive().join(&dropped)).expect("drop asset");
    let text = std::fs::read_to_string(workspace.ledger()).expect("ledger");
    let kept: Vec<&str> = text.lines().take(1).collect();
    std::fs::write(workspace.ledger(), format!("{}\n", kept.join("\n"))).expect("truncate");
    std::fs::write(
        workspace.manifest(),
        json!({ "format_version": 1, "head_entry_sha256": anchor, "record_count": 1 }).to_string(),
    )
    .expect("rewrite manifest");
    workspace.assert_ok();

    let (success, report, _) = workspace.invoke(&["verify", "--anchor", &head]);
    assert!(!success);
    let value = parse(&report);
    assert_eq!(value["archive_issues"][0]["kind"], "anchor_missing");
    assert_eq!(value["archive_issues"][0]["anchor"], head);
    assert!(workspace.invoke(&["verify", "--anchor", &anchor]).0);
}

#[test]
fn tampered_preview_and_icc_sidecars_fail_verification_end_to_end() {
    let boxed = WorkedBox::seeded("cli-sidecar-tamper");
    let verify = |root: &PathBuf| run(root, &["verify"]);
    assert!(verify(&boxed.root).0);

    let preview = boxed
        .root
        .join("archive")
        .join(platenpus_fixtures::PREVIEW_PATH);
    tamper(&preview, b"tampered-preview");
    let (success, report, _) = verify(&boxed.root);
    assert!(!success, "preview tamper must fail: {report}");
    let value = parse(&report);
    assert_eq!(value["issues"][0]["kind"]["kind"], "asset_hash_mismatch");
    assert_eq!(
        value["issues"][0]["kind"]["path"],
        platenpus_fixtures::PREVIEW_PATH
    );
    tamper(&preview, platenpus_fixtures::PREVIEW_BYTES);

    let icc = boxed.root.join("archive").join(icc_path());
    tamper(&icc, b"tampered-icc");
    let (success, report, _) = verify(&boxed.root);
    assert!(!success, "icc tamper must fail: {report}");
    let value = parse(&report);
    let mismatched: Vec<&Value> = value["issues"]
        .as_array()
        .expect("issues")
        .iter()
        .filter(|issue| issue["kind"]["path"] == json!(icc_path()))
        .collect();
    assert_eq!(mismatched.len(), 2);
    for issue in mismatched {
        assert_eq!(issue["kind"]["kind"], "asset_hash_mismatch");
    }
    tamper(&icc, platenpus_fixtures::ICC_BYTES);
    assert!(verify(&boxed.root).0);
}

#[test]
fn a_deleted_ledger_in_a_live_archive_reports_ledger_missing() {
    let workspace = Workspace::new("ledger-missing");
    workspace.init();
    workspace.ingest("scan.tif", b"ledger-missing-payload", "cap_ledger_missing");
    std::fs::remove_file(workspace.ledger()).expect("remove ledger");
    let report = workspace.verify_fail();
    assert_eq!(
        report["archive_issues"],
        json!([{ "kind": "ledger_missing" }])
    );
    for command in ["status", "repair-manifest"] {
        let refused = workspace.fails(&[command]);
        assert_eq!(refused["error_kind"], "archive");
        assert_eq!(refused["archive_issue"]["kind"], "ledger_missing");
    }
}

#[test]
fn repair_manifest_requires_a_known_anchor_for_a_missing_manifest() {
    let workspace = Workspace::new("repair-anchor");
    workspace.init();
    let receipt = workspace.ingest("scan.tif", b"anchor-repair-payload", "cap_anchor_repair");
    let anchor = receipt["entry_sha256"].as_str().expect("anchor").to_owned();
    std::fs::remove_file(workspace.manifest()).expect("remove manifest");
    assert_eq!(
        workspace.fails(&["repair-manifest"])["archive_issue"]["kind"],
        "anchor_required"
    );
    assert_eq!(
        workspace.fails(&[
            "repair-manifest",
            "--anchor",
            &format!("sha256:{}", "d".repeat(64)),
        ])["archive_issue"]["kind"],
        "anchor_missing"
    );
    assert!(!workspace.manifest().exists());
    let repaired = workspace.value(&["repair-manifest", "--anchor", &anchor]);
    assert_eq!(repaired["manifest"]["record_count"], json!(1));
    workspace.assert_ok();

    std::fs::write(workspace.manifest(), b"{not json").expect("corrupt manifest");
    assert_eq!(
        workspace.fails(&["repair-manifest"])["archive_issue"]["kind"],
        "anchor_required"
    );
    assert_eq!(
        std::fs::read(workspace.manifest()).expect("manifest"),
        b"{not json"
    );
    workspace.value(&["repair-manifest", "--anchor", &anchor]);
    workspace.assert_ok();
}

#[test]
fn a_terminated_tampered_entry_is_a_chain_mismatch_and_is_never_truncated() {
    let workspace = Workspace::new("chain-mismatch");
    workspace.init();
    workspace.ingest("scan.tif", b"chain-mismatch-payload", "cap_chain_mismatch");
    let record = LedgerRecord::from_json(&platenpus_fixtures::geometry(
        "geom_chain_mismatch_rev1",
        1,
        "item_chain_mismatch",
        &Sha256Digest::from_hex(&"1".repeat(64)).expect("digest"),
    ))
    .expect("geometry");
    let sealed = LedgerEntry::seal(Some(workspace.head()), record).expect("seal");
    let forged = serde_json::to_value(&sealed)
        .expect("entry json")
        .to_string()
        .replace(
            sealed.entry_sha256().as_str(),
            &format!("sha256:{}", "b".repeat(64)),
        );
    let mut text = std::fs::read_to_string(workspace.ledger()).expect("ledger");
    text.push_str(&forged);
    text.push('\n');
    std::fs::write(workspace.ledger(), &text).expect("append forged");

    let value = workspace.verify_fail();
    let kinds: Vec<&str> = value["archive_issues"]
        .as_array()
        .expect("issues")
        .iter()
        .map(|issue| issue["kind"].as_str().expect("kind"))
        .collect();
    assert!(kinds.contains(&"chain_mismatch"), "{value}");
    assert!(!kinds.contains(&"torn_ledger_tail"), "{value}");
    assert_eq!(
        workspace.fails(&["repair-manifest"])["archive_issue"]["kind"],
        "chain_mismatch"
    );
    assert_eq!(
        std::fs::read_to_string(workspace.ledger()).expect("ledger"),
        text
    );
}

#[test]
fn append_drives_every_contract_record_through_the_cli() {
    let workspace = Workspace::new("append-contracts");
    workspace.init();
    let receipt = workspace.ingest("scan.tif", b"append-contract-payload", "cap_append");
    let capture_sha = receipt["record"]["channel_planes"][0]["sha256"]
        .as_str()
        .expect("sha")
        .to_owned();
    let capture_digest = Sha256Digest::from_hex(&capture_sha["sha256:".len()..]).expect("digest");

    let records = [
        (
            "geometry.json",
            geometry_record(
                "geom_append_rev1",
                1,
                "item_append",
                Fact::new("cap_append", &capture_digest),
                None,
            ),
        ),
        (
            "render.json",
            render_record(
                "ren_append_rev1",
                1,
                "item_append",
                "cap_append",
                &capture_digest,
                1,
            ),
        ),
        (
            "assertion.json",
            assertion_record("asrt_append_rev1", 1, "item_append", None),
        ),
        (
            "export.json",
            export_record("exp_append_rev1", 1, "item_append", 1, 1, vec![1]),
        ),
        ("evaluation.json", evaluation_record("eval_append_rev1")),
    ];
    for (index, (name, record)) in records.into_iter().enumerate() {
        let value = record_value(&record);
        let path = workspace.record(name, &value);
        let sealed = workspace.value(&["append", "--record", &path]);
        assert_eq!(sealed["sequence"], json!(index + 2));
        assert_eq!(sealed["record"], value);
        let entry_sha = sealed["entry_sha256"].as_str().expect("entry sha");
        assert!(entry_sha.starts_with("sha256:") && entry_sha.len() == 71);
    }

    let report = workspace.value(&["verify"]);
    assert_eq!(report["ok"], Value::Bool(true), "{report}");
    assert_eq!(report["records_checked"], json!(6));
    let summary = workspace.value(&["status"]);
    assert_eq!(count(&summary, "capture_count"), 1);
    assert_eq!(count(&summary, "evaluation_runs"), 1);
    assert_eq!(summary["logical_item_ids"], json!(["item_append"]));
}

#[test]
fn append_rejects_logically_invalid_records_without_touching_the_ledger() {
    let workspace = Workspace::new("append-invalid");
    workspace.init();
    let dangling = platenpus_fixtures::geometry(
        "geom_dangling_rev1",
        1,
        "item_dangling",
        &Sha256Digest::from_hex(&"9".repeat(64)).expect("digest"),
    );
    let path = workspace.record("dangling.json", &parse(&dangling));
    let rejected = workspace.fails(&["append", "--record", &path]);
    assert_eq!(rejected["error_kind"], "invariant");
    assert_eq!(rejected["issue"]["kind"], "dangling_capture");

    for (contents, expected) in [
        (b"{not json".as_slice(), "json"),
        (
            br#"{"schema_version":"future.v9"}"#.as_slice(),
            "unknown_contract",
        ),
    ] {
        let path = workspace.scan("records", &format!("{expected}.json"), contents);
        assert_eq!(
            workspace.fails(&["append", "--record", &path])["error_kind"],
            expected
        );
    }
    assert_eq!(workspace.value(&["status"])["capture_count"], json!(0));
    workspace.assert_ok();
}

#[test]
fn a_future_manifest_version_with_extra_fields_is_refused_without_writing() {
    let workspace = Workspace::new("manifest-probe");
    workspace.init();
    let receipt = workspace.ingest("scan.tif", b"probe-payload", "cap_probe");
    let anchor = receipt["entry_sha256"].as_str().expect("anchor").to_owned();
    let manifest = parse(&std::fs::read_to_string(workspace.manifest()).expect("manifest"));
    std::fs::write(
        workspace.manifest(),
        json!({
            "format_version": 2,
            "head_entry_sha256": manifest["head_entry_sha256"],
            "record_count": manifest["record_count"],
            "future_field": true,
        })
        .to_string(),
    )
    .expect("future manifest");
    let before = std::fs::read(workspace.manifest()).expect("manifest");
    let report = workspace.verify_fail();
    assert_eq!(
        report["archive_issues"],
        json!([{ "kind": "manifest_version_unsupported", "found": 2, "expected": 1 }])
    );
    let refused = workspace.fails(&["repair-manifest", "--anchor", &anchor]);
    assert_eq!(
        refused["archive_issue"]["kind"],
        "manifest_version_unsupported"
    );
    assert_eq!(refused["archive_issue"]["found"], json!(2));
    assert_eq!(
        std::fs::read(workspace.manifest()).expect("manifest"),
        before
    );
}

#[test]
fn append_retries_idempotently_after_a_lost_ack() {
    let workspace = Workspace::new("append-idempotent");
    workspace.init();
    let receipt = workspace.ingest("scan.tif", b"append-idempotent-payload", "cap_append_idem");
    let geometry = json!({
        "schema_version": "item_geometry.v1",
        "id": "geom_idem_rev1",
        "revision": 1,
        "producer_version": "platenpus-crop/0.1.0",
        "logical_item_id": "item_idem",
        "item_kind": "print",
        "sequence_index": 1,
        "front_region": {
            "capture": {
                "capture_id": "cap_append_idem",
                "sha256": receipt["record"]["channel_planes"][0]["sha256"],
            },
            "coordinate_space": "source_raw",
            "polygon_px": [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
            "rotation_deg": 0.0,
            "source_to_canonical_3x3": [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
            "retained_border_intent": "tight_content",
            "output_dimensions_px": null,
        },
        "back_association": {
            "status": "none_captured",
            "capture": null,
            "polygon_px": null,
            "rotation_deg": null,
            "pair_confidence": null,
            "flip_model_used": "none",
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

    let mut conflicting = geometry;
    conflicting["logical_item_id"] = json!("item_other");
    let path = workspace.record("idem_conflict.json", &conflicting);
    assert_eq!(
        workspace.fails(&["append", "--record", &path])["issue"]["kind"],
        "duplicate_id"
    );
    assert_eq!(workspace.value(&["verify"])["records_checked"], json!(2));
}

#[test]
fn a_hand_placed_plane_path_is_refused_and_never_becomes_an_orphan() {
    let workspace = Workspace::new("plane-addressing");
    workspace.init();
    let receipt = workspace.ingest("scan.tif", b"plane-address-payload", "cap_plane");
    let mut capture = receipt["record"].clone();
    capture["id"] = json!("cap_hand_placed");
    capture["channel_planes"][0]["path"] = json!("raw/hand_placed.tif");
    std::fs::write(
        workspace.archive().join("raw/hand_placed.tif"),
        b"hand placed",
    )
    .expect("hand placed");
    let path = workspace.record("hand.json", &capture);
    let rejected = workspace.fails(&["append", "--record", &path]);
    assert_eq!(rejected["error_kind"], "invariant");
    assert_eq!(rejected["issue"]["kind"], "unmeasured_capture_append");

    let report = workspace.verify_fail();
    assert_eq!(
        report["archive_issues"],
        json!([{ "kind": "orphan_asset", "path": "raw/hand_placed.tif" }])
    );
    assert_eq!(
        workspace.repair()["quarantined_assets"],
        json!(["quarantine/hand_placed.tif"])
    );
    workspace.assert_ok();
}

#[test]
fn an_unreferenced_preview_sidecar_is_reported_and_quarantined() {
    let workspace = Workspace::new("preview-orphan");
    workspace.init();
    std::fs::create_dir_all(workspace.archive().join("preview")).expect("preview");
    std::fs::write(
        workspace.archive().join("preview/stale_sidecar.jpg"),
        b"never referenced",
    )
    .expect("sidecar");
    let report = workspace.verify_fail();
    assert_eq!(
        report["archive_issues"],
        json!([{ "kind": "orphan_asset", "path": "preview/stale_sidecar.jpg" }])
    );
    assert_eq!(
        workspace.repair()["quarantined_assets"],
        json!(["quarantine/stale_sidecar.jpg"])
    );
    assert!(
        !workspace
            .archive()
            .join("preview/stale_sidecar.jpg")
            .exists()
    );
    workspace.assert_ok();
}

#[test]
fn an_unterminated_ledger_tail_is_terminated_then_verifies() {
    let workspace = Workspace::new("unterminated-tail");
    workspace.init();
    workspace.ingest("scan.tif", b"unterminated-payload", "cap_unterminated");
    workspace.assert_ok();
    let before = std::fs::read(workspace.ledger()).expect("ledger");
    let stripped = before.strip_suffix(b"\n").expect("terminated ledger");
    std::fs::write(workspace.ledger(), stripped).expect("strip newline");

    let report = workspace.verify_fail();
    assert_eq!(
        report["archive_issues"],
        json!([{ "kind": "unterminated_ledger_tail", "line": 1 }])
    );
    assert_eq!(report["records_checked"], json!(1));
    assert_eq!(workspace.repair()["ledger_action"]["kind"], "terminated");
    assert_eq!(std::fs::read(workspace.ledger()).expect("ledger"), before);
    workspace.assert_ok();
}

#[test]
fn a_nested_subdirectory_under_a_standard_archive_dir_is_refused_before_mutating() {
    for (label, directory, relative) in [
        ("preview-nested", "preview/nested", "preview/nested"),
        ("profiles-nested", "profiles/nested", "profiles/nested"),
    ] {
        let workspace = Workspace::new(label);
        workspace.init();
        workspace.ingest("scan.tif", b"nested-payload", "cap_nested");
        workspace.assert_ok();
        std::fs::create_dir_all(workspace.archive().join(directory)).expect("nested");
        std::fs::write(
            workspace.archive().join(directory).join("file.bin"),
            b"stray",
        )
        .expect("stray");

        assert_eq!(
            workspace.verify_fail()["archive_issues"],
            json!([{ "kind": "unexpected_directory", "path": relative }]),
            "{label}"
        );
        let ledger = std::fs::read(workspace.ledger()).expect("ledger");
        let manifest = std::fs::read(workspace.manifest()).expect("manifest");
        assert_eq!(
            workspace.fails_with(&["repair-manifest"], "archive")["archive_issue"]["kind"],
            "unexpected_directory",
            "{label}"
        );
        assert_eq!(
            std::fs::read(workspace.ledger()).expect("ledger"),
            ledger,
            "{label}"
        );
        assert_eq!(
            std::fs::read(workspace.manifest()).expect("manifest"),
            manifest,
            "{label}"
        );
        assert!(
            workspace
                .archive()
                .join(directory)
                .join("file.bin")
                .is_file(),
            "refused repair must never quarantine: {label}"
        );
    }
}

#[cfg(unix)]
#[test]
fn a_symlinked_raw_asset_is_rejected_as_not_a_regular_file() {
    use std::os::unix::fs::symlink;

    let workspace = Workspace::new("asset-symlink");
    workspace.init();
    let receipt = workspace.ingest("scan.tif", b"asset-symlink-payload", "cap_symlink");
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

    let report = workspace.verify_fail();
    assert_eq!(
        report["issues"],
        json!([{
            "record_id": "cap_symlink",
            "kind": { "kind": "asset_not_regular_file", "path": relative },
        }])
    );
    assert_eq!(std::fs::read(&external).expect("external copy"), bytes);
}

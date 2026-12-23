use platenpus_contracts::{
    PhysicalSide, ProducerVersion, RecordId, Revision, Sha256Digest, UtcTimestamp,
};
use platenpus_core::{LedgerEntry, LedgerRecord, status};
use platenpus_fixtures::{
    Content, Fact, Print, assertion_record, digest_of, evaluation_record, export_record,
    fill_gray_rect, geometry_record, record_value, remove_asset, render_record, render_sheet,
    sandbox, seal_into_root, tamper, tilted_card, write_png,
};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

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

    fn staged_count(&self) -> usize {
        ["profiles", "preview", "export_spool"]
            .into_iter()
            .map(|name| match std::fs::read_dir(self.archive().join(name)) {
                Ok(listing) => listing.count(),
                Err(error) if error.kind() == ErrorKind::NotFound => 0,
                Err(error) => panic!("staging directory {name} is unreadable: {error}"),
            })
            .sum()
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

    fn head(&self) -> Sha256Digest {
        let log = self.value(&["log"]);
        let text = log
            .as_array()
            .expect("log entries")
            .last()
            .expect("head entry")["entry_sha256"]
            .as_str()
            .expect("entry sha")
            .to_owned();
        Sha256Digest::parse(text).expect("head digest")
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
    workspace.fails_with(&["init"], "already_initialized");
    assert_eq!(count(&workspace.value(&["status"]), "capture_count"), 0);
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
    for command in ["status", "verify"] {
        workspace.fails_with(&[command], "not_initialized");
    }
    workspace.init();
    let source = workspace.scan("incoming", "scan.tif", b"payload");

    workspace.fails_with(&["init"], "already_initialized");
    workspace.fails_with(&["definitely-not-a-command"], "invalid_arguments");
    workspace.fails_with(
        &[
            "density",
            "--transmittance",
            "0.5",
            "--base-transmittance",
            "0",
        ],
        "contract",
    );
    workspace.fails_with(
        &workspace.ingest_args("no-such-file.tif", "cap_missing_source"),
        "io",
    );

    let args = workspace.ingest_args(&source, "cap_dup");
    let first = workspace.value(&args);
    let retried = workspace.value(&args);
    assert_eq!(retried["entry_sha256"], first["entry_sha256"]);
    assert_eq!(retried["sequence"], first["sequence"]);
    let conflicting = workspace.fails_with(
        &workspace.ingest_args(
            &workspace.scan("elsewhere", "scan.tif", b"different-payload"),
            "cap_dup",
        ),
        "invariant",
    );
    assert_eq!(conflicting["issue"]["record_id"], "cap_dup");
    assert_eq!(conflicting["issue"]["kind"]["kind"], "duplicate_id");
}

#[test]
fn density_reports_the_exact_film_physics_formula() {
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
        let refused = workspace.fails_with(
            &[
                "density",
                "--transmittance",
                transmittance,
                "--base-transmittance",
                base,
            ],
            "contract",
        );
        assert!(
            refused["contract"]["error"].is_string(),
            "a contract failure carries its structured detail: {refused}"
        );
    }
}

#[test]
fn density_rejects_negative_transmittance_as_a_contract_error() {
    let workspace = Workspace::new("density-negative");
    let refused = workspace.fails_with(
        &[
            "density",
            "--transmittance",
            "-0.1",
            "--base-transmittance",
            "0.8",
        ],
        "contract",
    );
    assert_eq!(
        refused["contract"]["error"], "invalid_unit_interval",
        "{refused}"
    );
    let refused = workspace.fails_with(
        &[
            "density",
            "--transmittance",
            "0.5",
            "--base-transmittance",
            "0.8",
            "--epsilon",
            "-1e-6",
        ],
        "contract",
    );
    assert_eq!(
        refused["contract"]["error"], "invalid_open_unit_interval",
        "{refused}"
    );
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
    let conflicting = workspace.fails_with(
        &workspace.ingest_args(
            &workspace.scan("dir_c", "scan.tif", b"other-bytes"),
            "cap_ingest_01",
        ),
        "invariant",
    );
    assert_eq!(conflicting["issue"]["record_id"], "cap_ingest_01");
    assert_eq!(conflicting["issue"]["kind"]["kind"], "duplicate_id");
    assert_eq!(workspace.raw_count(), 2);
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
    ]);
    let record = &receipt["record"];
    assert_eq!(
        record["icc_profile_ref"]["path"],
        json!(format!("profiles/{}", digest_of(b"icc-bytes").hex()))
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
fn ingest_stamps_a_measured_utc_timestamp() {
    let workspace = Workspace::new("utc");
    workspace.init();
    let receipt = workspace.ingest("scan.tif", b"payload", "cap_utc_01");
    let stamp = receipt["record"]["captured_at_utc"]
        .as_str()
        .expect("stamp")
        .to_owned();
    assert_eq!(stamp.len(), "YYYY-MM-DDTHH:MM:SSZ".len(), "{stamp}");
    assert!(stamp.ends_with('Z'), "{stamp}");
    let parsed = UtcTimestamp::parse(&stamp).expect("stamp");
    assert_eq!(parsed.to_string(), stamp);

    let retried = workspace.ingest("scan.tif", b"payload", "cap_utc_01");
    assert_eq!(retried["record"]["captured_at_utc"], json!(stamp));
    assert_eq!(retried["entry_sha256"], receipt["entry_sha256"]);
    assert_eq!(workspace.raw_count(), 1);
    workspace.assert_ok();
}

#[test]
fn invalid_arguments_write_nothing() {
    let workspace = Workspace::new("reject");
    workspace.init();
    let source = workspace.scan("incoming", "scan.tif", b"payload");
    for (args, expected) in [
        (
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
            ],
            "invalid_arguments",
        ),
        (
            vec![
                "ingest",
                "--source",
                &source,
                "--capture-id",
                " cap_bad_id",
                "--batch-id",
                "batch_it",
                "--side",
                "front",
            ],
            "invalid_arguments",
        ),
        (
            vec!["ingest", "--source", &source, "--capture-id", "cap_bad_03"],
            "invalid_arguments",
        ),
        (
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
                "--ir-plane",
                "no-such-ir.tif",
            ],
            "io",
        ),
    ] {
        workspace.fails_with(&args, expected);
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
    assert_eq!(report["issues"][0]["kind"]["kind"], "asset");
    assert_eq!(report["issues"][0]["kind"]["fault"], "hash_mismatch");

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
    remove_asset(&workspace.archive().join(&dropped));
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
    assert_eq!(value["anchored"], Value::Bool(false));
    assert!(workspace.invoke(&["verify", "--anchor", &anchor]).0);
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
    assert_eq!(report["record_count"], json!(6));
    assert_eq!(report["anchored"], Value::Bool(false));
    assert_eq!(report["head_entry_sha256"], json!(workspace.head()));
    let summary = workspace.value(&["status"]);
    assert_eq!(summary["head_entry_sha256"], json!(workspace.head()));
    assert_eq!(count(&summary, "capture_count"), 1);
    assert_eq!(count(&summary, "evaluation_runs"), 1);
    assert_eq!(summary["logical_item_ids"], json!(["item_append"]));
}

#[test]
fn append_rejects_undecodable_records_with_typed_errors() {
    let workspace = Workspace::new("append-invalid");
    workspace.init();
    for (contents, expected) in [
        (b"{not json".as_slice(), "json"),
        (
            br#"{"schema_version":"future.v9"}"#.as_slice(),
            "unknown_contract",
        ),
    ] {
        let path = workspace.scan("records", &format!("{expected}.json"), contents);
        workspace.fails_with(&["append", "--record", &path], expected);
    }
    assert_eq!(workspace.value(&["status"])["capture_count"], json!(0));
    workspace.assert_ok();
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
        json!([{
            "path": "quarantine/orphan_left_by_crash.tif",
            "sha256": digest_of(b"unreferenced"),
        }])
    );
    assert_eq!(repaired["ledger_action"]["kind"], "none");
    assert!(!orphan.exists());
    assert_eq!(repaired["manifest"]["record_count"], json!(1));
    assert_eq!(
        repaired["manifest"]["head_entry_sha256"],
        json!(workspace.head())
    );
    assert_eq!(count(&workspace.value(&["status"]), "capture_count"), 1);
    let healed = workspace.value(&["verify"]);
    assert_eq!(healed["ok"], Value::Bool(true), "{healed}");
    assert_eq!(
        healed["quarantine_inventory"],
        json!([{
            "path": "quarantine/orphan_left_by_crash.tif",
            "sha256": digest_of(b"unreferenced"),
        }])
    );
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
fn an_unterminated_tail_with_a_one_behind_manifest_repairs_end_to_end() {
    let workspace = Workspace::new("unterminated-behind");
    workspace.init();
    workspace.ingest("a.tif", b"behind-tail-a", "cap_behind_a");
    let second = workspace.ingest("b.tif", b"behind-tail-b", "cap_behind_b");
    let first_head = workspace.value(&["log"])[0]["entry_sha256"]
        .as_str()
        .expect("first head")
        .to_owned();
    let before = std::fs::read(workspace.ledger()).expect("ledger");
    let stripped = before.strip_suffix(b"\n").expect("terminated ledger");
    std::fs::write(workspace.ledger(), stripped).expect("strip newline");
    std::fs::write(
        workspace.manifest(),
        json!({ "format_version": 1, "head_entry_sha256": first_head, "record_count": 1 })
            .to_string(),
    )
    .expect("write");

    let report = workspace.verify_fail();
    assert_eq!(
        report["archive_issues"],
        json!([
            { "kind": "unterminated_ledger_tail", "line": 2 },
            { "kind": "manifest_behind_ledger", "manifest_seq": 1, "ledger_seq": 2 },
        ])
    );
    let repaired = workspace.repair();
    assert_eq!(repaired["ledger_action"]["kind"], "terminated");
    assert_eq!(repaired["manifest"]["record_count"], json!(2));
    assert_eq!(
        repaired["manifest"]["head_entry_sha256"],
        second["entry_sha256"]
    );
    assert_eq!(std::fs::read(workspace.ledger()).expect("ledger"), before);
    workspace.assert_ok();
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

    let repaired = workspace.repair();
    assert_eq!(repaired["ledger_action"]["kind"], "truncated");
    assert_eq!(
        repaired["ledger_action"]["quarantined"]["sha256"],
        json!(digest_of(&torn))
    );
    let healed = workspace.value(&["verify"]);
    assert_eq!(healed["ok"], Value::Bool(true), "{healed}");
    assert_eq!(
        healed["quarantine_inventory"],
        json!([{
            "path": format!("quarantine/ledger-tail-{offset}.bin"),
            "sha256": digest_of(&torn),
        }])
    );
    assert_eq!(workspace.raw_count(), 1);
}

#[test]
fn append_attaches_a_preview_atomically_read_only_under_one_lock() {
    let workspace = Workspace::new("attach-preview");
    workspace.init();
    let receipt = workspace.ingest("scan.tif", b"attach-preview-payload", "cap_attach");
    let capture_sha = receipt["record"]["channel_planes"][0]["sha256"]
        .as_str()
        .expect("sha")
        .to_owned();
    let capture_digest = Sha256Digest::from_hex(&capture_sha["sha256:".len()..]).expect("digest");
    let geometry = record_value(&geometry_record(
        "geom_attach_rev1",
        1,
        "item_attach",
        Fact::new("cap_attach", &capture_digest),
        None,
    ));
    let path = workspace.record("geometry.json", &geometry);
    workspace.value(&["append", "--record", &path]);

    let preview_bytes = platenpus_fixtures::PREVIEW_BYTES;
    let preview = workspace.scan("sidecars", "preview.jpg", preview_bytes);
    let render = record_value(&render_record(
        "ren_attach_rev1",
        1,
        "item_attach",
        "cap_attach",
        &capture_digest,
        1,
    ));
    let mut attached = render.clone();
    attached["preview_path"] = json!(platenpus_fixtures::preview_path());
    let path = workspace.record("render.json", &attached);
    let sealed = workspace.value(&[
        "append",
        "--record",
        &path,
        "--attach",
        &format!("preview={preview}"),
    ]);
    assert_eq!(sealed["record"]["preview_path"], attached["preview_path"]);

    let stored = workspace
        .archive()
        .join(sealed["record"]["preview_path"].as_str().expect("path"));
    assert_eq!(std::fs::read(&stored).expect("stored"), preview_bytes);
    assert!(
        std::fs::metadata(&stored)
            .expect("metadata")
            .permissions()
            .readonly(),
        "an attached sidecar is installed read-only"
    );
    workspace.assert_ok();
    assert_eq!(workspace.staged_count(), 1, "no orphan window");
}

#[test]
fn append_attaches_an_export_spool_payload_end_to_end() {
    let workspace = Workspace::new("attach-export");
    workspace.init();
    let receipt = workspace.ingest("scan.tif", b"export-payload-roundtrip", "cap_export");
    let capture_digest = Sha256Digest::from_hex(
        &receipt["record"]["channel_planes"][0]["sha256"]
            .as_str()
            .expect("sha")["sha256:".len()..],
    )
    .expect("digest");
    let geometry = record_value(&geometry_record(
        "geom_export_rev1",
        1,
        "item_export",
        Fact::new("cap_export", &capture_digest),
        None,
    ));
    let path = workspace.record("geometry.json", &geometry);
    workspace.value(&["append", "--record", &path]);

    let render = record_value(&render_record(
        "ren_export_rev1",
        1,
        "item_export",
        "cap_export",
        &capture_digest,
        1,
    ));
    let path = workspace.record("render.json", &render);
    workspace.value(&["append", "--record", &path]);

    let export = record_value(&export_record(
        "exp_export_rev1",
        1,
        "item_export",
        1,
        1,
        Vec::new(),
    ));
    let mut attached = export.clone();
    attached["retained_payload_path"] = json!(platenpus_fixtures::payload_path());
    attached["status"] = json!("uncertain_lost_ack");
    attached["remote_id"] = Value::Null;
    let path = workspace.record("export.json", &attached);
    let payload = workspace.scan("sidecars", "payload.jpg", platenpus_fixtures::PAYLOAD_BYTES);
    let sealed = workspace.value(&[
        "append",
        "--record",
        &path,
        "--attach",
        &format!("export_spool={payload}"),
    ]);
    assert_eq!(
        sealed["record"]["retained_payload_path"],
        attached["retained_payload_path"]
    );
    let stored = workspace.archive().join(
        sealed["record"]["retained_payload_path"]
            .as_str()
            .expect("path"),
    );
    assert_eq!(
        std::fs::read(&stored).expect("stored"),
        platenpus_fixtures::PAYLOAD_BYTES
    );
    workspace.assert_ok();
    assert_eq!(workspace.staged_count(), 1);
}

#[test]
fn an_unreferenced_attachment_is_refused_with_nothing_written() {
    let workspace = Workspace::new("attach-unreferenced");
    workspace.init();
    let receipt = workspace.ingest("scan.tif", b"attach-unreferenced", "cap_attach_orphan");
    assert_eq!(receipt["sequence"], json!(1));
    let preview = workspace.scan("sidecars", "preview.jpg", b"orphan-preview");
    let geometry = record_value(&geometry_record(
        "geom_attach_orphan",
        1,
        "item_attach_orphan",
        Fact::new(
            "cap_attach_orphan",
            &Sha256Digest::from_hex(
                receipt["record"]["channel_planes"][0]["sha256"]
                    .as_str()
                    .expect("sha")["sha256:".len()..]
                    .trim(),
            )
            .expect("digest"),
        ),
        None,
    ));
    let path = workspace.record("geometry.json", &geometry);
    let refused = workspace.fails_with(
        &[
            "append",
            "--record",
            &path,
            "--attach",
            &format!("preview={preview}"),
        ],
        "invariant",
    );
    assert_eq!(refused["issue"]["kind"]["kind"], "unreferenced_attachment");
    assert_eq!(refused["issue"]["record_id"], "geom_attach_orphan");
    assert!(
        refused["issue"]["kind"]["path"]
            .as_str()
            .expect("path")
            .starts_with("preview/")
    );
    assert_eq!(workspace.staged_count(), 0);
    workspace.assert_ok();
}

#[test]
fn an_attach_argument_names_a_typed_sidecar_directory() {
    let workspace = Workspace::new("attach-args");
    workspace.init();
    let source = workspace.scan("sidecars", "preview.jpg", b"arg-preview");
    let record = workspace.scan("records", "empty.json", b"{}");
    for malformed in [
        format!("raw={source}"),
        "preview=".to_owned(),
        source.clone(),
    ] {
        workspace.fails_with(
            &["append", "--record", &record, "--attach", &malformed],
            "invalid_arguments",
        );
    }
    assert_eq!(workspace.staged_count(), 0);
}

#[test]
fn attach_refuses_a_rolled_back_or_future_archive_without_writing_anything() {
    for label in ["rollback", "future"] {
        let workspace = Workspace::new(&format!("attach-{label}"));
        workspace.init();
        workspace.ingest("scan.tif", b"attach-preflight", "cap_attach_preflight");
        workspace.ingest(
            "scan.tif",
            b"attach-preflight-2",
            "cap_attach_preflight_two",
        );
        match label {
            "rollback" => {
                let text = std::fs::read_to_string(workspace.ledger()).expect("ledger");
                let kept: Vec<&str> = text.lines().take(1).collect();
                std::fs::write(workspace.ledger(), format!("{}\n", kept.join("\n")))
                    .expect("rollback");
            }
            _ => std::fs::write(
                workspace.manifest(),
                json!({ "format_version": 2, "head_entry_sha256": null, "record_count": 0 })
                    .to_string(),
            )
            .expect("future manifest"),
        }
        let before = workspace.staged_count();
        let preview = workspace.scan("sidecars", "preview.jpg", b"never-attached-bytes");
        let path = workspace.record(
            "eval.json",
            &record_value(&evaluation_record("eval_attach_preflight")),
        );
        let refused = workspace.fails(&[
            "append",
            "--record",
            &path,
            "--attach",
            &format!("preview={preview}"),
        ]);
        assert_eq!(refused["error_kind"], "archive", "{label}: {refused}");
        let expected_kind = match label {
            "rollback" => "manifest_mismatch",
            _ => "manifest_version_unsupported",
        };
        assert_eq!(
            refused["archive_issue"]["kind"], expected_kind,
            "{label}: {refused}"
        );
        assert_eq!(workspace.staged_count(), before, "{label}");
        assert_eq!(workspace.raw_count(), 2, "{label}");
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
        workspace.fails_with(&["repair-manifest"], "archive")["archive_issue"]["kind"],
        "anchor_required"
    );
    assert_eq!(
        workspace.fails_with(
            &[
                "repair-manifest",
                "--anchor",
                &format!("sha256:{}", "d".repeat(64)),
            ],
            "archive",
        )["archive_issue"]["kind"],
        "anchor_missing"
    );
    assert!(!workspace.manifest().exists());
    let repaired = workspace.value(&["repair-manifest", "--anchor", &anchor]);
    assert_eq!(repaired["manifest"]["record_count"], json!(1));
    workspace.assert_ok();
}

#[test]
fn an_invariant_error_names_the_offending_record_and_its_issue() {
    let workspace = Workspace::new("invariant-record-id");
    workspace.init();
    workspace.ingest("scan.tif", b"invariant-payload", "cap_invariant");
    let clashing = workspace.fails_with(
        &workspace.ingest_args(
            &workspace.scan("elsewhere", "scan.tif", b"invariant-payload-other"),
            "cap_invariant",
        ),
        "invariant",
    );
    assert_eq!(clashing["issue"]["record_id"], "cap_invariant");
    assert_eq!(clashing["issue"]["kind"]["kind"], "duplicate_id");
    assert_eq!(
        clashing["message"],
        format!(
            "record would break a verified archive invariant: cap_invariant: {}",
            "duplicate record id"
        )
    );
}

#[test]
fn a_stored_asset_conflict_reports_its_path_and_fault() {
    let workspace = Workspace::new("asset-conflict");
    workspace.init();
    let receipt = workspace.ingest("scan.tif", b"asset-conflict-payload", "cap_asset");
    let stored = workspace.archive().join(
        receipt["record"]["channel_planes"][0]["path"]
            .as_str()
            .expect("path"),
    );
    platenpus_fixtures::tamper(&stored, b"squatter-bytes");
    let refused = workspace.fails_with(
        &workspace.ingest_args(
            &workspace.scan("incoming", "scan.tif", b"asset-conflict-payload"),
            "cap_asset_retry",
        ),
        "asset",
    );
    assert_eq!(
        refused["asset_issue"]["path"],
        receipt["record"]["channel_planes"][0]["path"]
    );
    assert_eq!(refused["asset_issue"]["fault"], "hash_mismatch");
    let settled_retry = workspace.fails_with(
        &workspace.ingest_args(
            &workspace.scan("incoming", "scan.tif", b"asset-conflict-payload"),
            "cap_asset",
        ),
        "asset",
    );
    assert_eq!(
        settled_retry["asset_issue"]["path"],
        receipt["record"]["channel_planes"][0]["path"]
    );
    assert_eq!(settled_retry["asset_issue"]["fault"], "hash_mismatch");
    let message = refused["message"].as_str().expect("message");
    assert!(
        message.contains("hash mismatch"),
        "asset faults read as human text: {message}"
    );
    assert!(
        !message.contains("AssetIssue {") && !message.contains("AssetFault {"),
        "asset faults must never leak Rust Debug: {message}"
    );
}

#[test]
fn a_stored_asset_that_is_not_a_regular_file_reads_as_human_text() {
    let workspace = Workspace::new("asset-not-regular");
    workspace.init();
    let receipt = workspace.ingest("scan.tif", b"asset-shape-payload", "cap_asset_shape");
    let stored = workspace.archive().join(
        receipt["record"]["channel_planes"][0]["path"]
            .as_str()
            .expect("path"),
    );
    remove_asset(&stored);
    std::fs::create_dir(&stored).expect("directory in place of asset");
    let refused = workspace.fails_with(
        &workspace.ingest_args(
            &workspace.scan("incoming", "scan.tif", b"asset-shape-payload"),
            "cap_asset_shape_retry",
        ),
        "asset",
    );
    assert_eq!(refused["asset_issue"]["fault"], "not_regular_file");
    let message = refused["message"].as_str().expect("message");
    assert!(
        message.contains("not a regular file"),
        "asset faults read as human text: {message}"
    );
    assert!(
        !message.contains("AssetIssue {"),
        "asset faults must never leak Rust Debug: {message}"
    );
}

#[test]
fn log_prints_every_verified_ledger_entry() {
    let workspace = Workspace::new("log");
    workspace.init();
    assert_eq!(workspace.value(&["log"]), json!([]));
    workspace.ingest("a.tif", b"log-payload-a", "cap_log_a");
    let second = workspace.ingest("b.tif", b"log-payload-b", "cap_log_b");
    let log = workspace.value(&["log"]);
    let entries = log.as_array().expect("log entries");
    assert_eq!(entries.len(), 2);
    for entry in entries {
        assert!(entry["prev_entry_sha256"].is_null() || entry["prev_entry_sha256"].is_string());
        assert!(
            entry["entry_sha256"]
                .as_str()
                .expect("entry sha")
                .starts_with("sha256:")
        );
        assert!(entry["record"]["schema_version"].is_string());
    }
    assert_eq!(entries[1]["entry_sha256"], second["entry_sha256"]);
    assert_eq!(entries[1]["record"], second["record"]);
    assert_eq!(entries[0]["record"]["id"], "cap_log_a");
    assert_eq!(entries[0]["prev_entry_sha256"], Value::Null);
}

fn seal_record(workspace: &Workspace, record: LedgerRecord) {
    let entry = LedgerEntry::seal(Some(workspace.head()), record).expect("seal");
    seal_into_root(&workspace.root, &entry);
}

#[test]
fn log_status_and_append_fail_fast_on_a_logically_invalid_ledger() {
    let workspace = Workspace::new("log-invalid");
    workspace.init();
    workspace.ingest("a.tif", b"log-invalid-a", "cap_log_invalid_a");
    let record = geometry_record(
        "geom_log_invalid",
        1,
        "item_log_invalid",
        Fact::new("cap_log_invalid_a", &digest_of(b"log-invalid-a")),
        None,
    );
    seal_record(&workspace, record.clone());
    seal_record(&workspace, record);

    for command in ["log", "status"] {
        let value = workspace.fails_with(&[command], "invariant");
        assert_eq!(
            value["issue"]["record_id"], "geom_log_invalid",
            "{command}: {value}"
        );
        assert_eq!(value["issue"]["kind"]["kind"], "duplicate_id", "{command}");
    }
    let appendable = workspace.record(
        "append.json",
        &record_value(&geometry_record(
            "geom_log_appendable",
            1,
            "item_log_appendable",
            Fact::new("cap_log_invalid_a", &digest_of(b"log-invalid-a")),
            None,
        )),
    );
    let refused = workspace.fails_with(&["append", "--record", &appendable], "invariant");
    assert_eq!(
        refused["issue"]["kind"]["kind"], "duplicate_id",
        "{refused}"
    );
}

#[test]
fn inspect_image_reports_measured_depth_as_json() {
    let workspace = Workspace::new("inspect-image");
    let source = workspace.root.join("sheet.png");
    write_png(
        &source,
        &render_sheet(
            400,
            300,
            &[Print {
                center: [200.0, 150.0],
                size: [160.0, 120.0],
                angle_deg: 6.0,
                content: Content::Stripes { period: 9.0 },
            }],
        ),
    );
    let value = workspace.value(&["inspect-image", "--source", source.to_str().expect("path")]);
    assert_eq!(value["container_bit_depth"], 8);
    assert_eq!(
        value["depth_verdict"],
        serde_json::json!({"kind":"native","bits":8})
    );
    assert_eq!(value["dimensions"]["width"], 400);
    assert_eq!(value["dimensions"]["height"], 300);
}

#[test]
fn inspect_image_failure_is_structured_json() {
    let workspace = Workspace::new("inspect-image-bad");
    let source = workspace.root.join("broken.png");
    std::fs::write(&source, b"not an image").expect("broken");
    let value = workspace.fails_with(
        &["inspect-image", "--source", source.to_str().expect("path")],
        "image_decode",
    );
    assert!(
        value["message"]
            .as_str()
            .expect("message")
            .contains("decode")
    );
}

#[test]
fn ingest_folder_and_split_and_pair_round_trip_through_the_cli() {
    let workspace = Workspace::new("acquire-cli");
    workspace.init();
    let front_folder = sandbox("acquire-cli-front-folder");
    let back_folder = sandbox("acquire-cli-back-folder");
    write_png(
        &front_folder.join("a_front.png"),
        &render_sheet(
            600,
            450,
            &[Print {
                center: [300.0, 225.0],
                size: [240.0, 180.0],
                angle_deg: 5.0,
                content: Content::Stripes { period: 11.0 },
            }],
        ),
    );
    write_png(
        &back_folder.join("b_back.png"),
        &render_sheet(
            600,
            450,
            &[Print {
                center: [300.0, 225.0],
                size: [240.0, 180.0],
                angle_deg: 5.0,
                content: Content::Blank,
            }],
        ),
    );
    let front_report = workspace.value(&[
        "ingest-folder",
        "--folder",
        front_folder.to_str().expect("folder"),
        "--batch-id",
        "batch_cli",
        "--side",
        "front",
    ]);
    let back_report = workspace.value(&[
        "ingest-folder",
        "--folder",
        back_folder.to_str().expect("folder"),
        "--batch-id",
        "batch_cli",
        "--side",
        "back",
    ]);
    let front_id = front_report["ingested"][0]["record"]["id"]
        .as_str()
        .expect("front id")
        .to_owned();
    let back_id = back_report["ingested"][0]["record"]["id"]
        .as_str()
        .expect("back id")
        .to_owned();
    assert_ne!(front_id, back_id);
    let split = workspace.value(&["split", "--capture-id", &front_id]);
    assert_eq!(split["regions"].as_array().expect("regions").len(), 1);
    assert_eq!(split["receipts"].as_array().expect("receipts").len(), 1);
    let paired = workspace.value(&[
        "pair",
        "--front",
        &front_id,
        "--back",
        &back_id,
        "--flip-model",
        "duplex",
    ]);
    assert_eq!(
        paired["assignments"].as_array().expect("assignments").len(),
        1
    );
    assert_eq!(paired["assignments"][0]["status"], "paired_blank");
    workspace.assert_ok();
    let _ = std::fs::remove_dir_all(&front_folder);
    let _ = std::fs::remove_dir_all(&back_folder);
}

#[test]
fn back_pair_confirmation_gates_export_and_requires_a_fresh_render() {
    let workspace = Workspace::new("confirm-export");
    workspace.init();
    let front_source = workspace.root.join("front.png");
    write_png(
        &front_source,
        &render_sheet(
            400,
            300,
            &[Print {
                center: [200.0, 150.0],
                size: [180.0, 120.0],
                angle_deg: 0.0,
                content: Content::Stripes { period: 11.0 },
            }],
        ),
    );
    let back_source = workspace.root.join("back.png");
    write_png(
        &back_source,
        &render_sheet(
            400,
            300,
            &[Print {
                center: [200.0, 150.0],
                size: [180.0, 120.0],
                angle_deg: 0.0,
                content: Content::Stripes { period: 9.0 },
            }],
        ),
    );
    let front = workspace.value(&[
        "ingest",
        "--source",
        front_source.to_str().expect("front"),
        "--capture-id",
        "cap_front",
        "--batch-id",
        "batch_pair",
        "--side",
        "front",
    ]);
    workspace.value(&[
        "ingest",
        "--source",
        back_source.to_str().expect("back"),
        "--capture-id",
        "cap_back",
        "--batch-id",
        "batch_pair",
        "--side",
        "back",
    ]);
    let split = workspace.value(&["split", "--capture-id", "cap_front"]);
    let item = split["receipts"][0]["record"]["logical_item_id"]
        .as_str()
        .expect("item")
        .to_owned();
    let paired = workspace.value(&[
        "pair",
        "--front",
        "cap_front",
        "--back",
        "cap_back",
        "--flip-model",
        "duplex",
    ]);
    assert_eq!(paired["assignments"][0]["status"], "paired_auto");
    let geometry_revision = paired["receipts"][0]["record"]["revision"]
        .as_u64()
        .expect("geometry revision")
        .to_string();
    let back_sha = paired["receipts"][0]["record"]["back_association"]["capture"]["sha256"]
        .as_str()
        .expect("back sha")
        .to_owned();
    assert_eq!(
        front["record"]["physical_side"],
        json!("front"),
        "front capture keeps its side"
    );
    let render_args = [
        "render",
        "--item-id",
        &item,
        "--stock",
        "print_reflective",
        "--polarity",
        "positive",
        "--input-transfer",
        "srgb",
    ];
    workspace.value(&render_args);
    let destination = workspace.root.join("delivered");
    let export_args = [
        "export",
        "folder",
        "--item-id",
        &item,
        "--dest",
        destination.to_str().expect("destination"),
        "--attempt-id",
        "attempt_back",
        "--side-selection",
        "both_separate_assets",
        "--back-handling",
        "separate_linked_asset",
    ];
    workspace.fails_with(&export_args, "unconfirmed_back_association");
    let confirmed = workspace.value(&[
        "confirm-pair",
        "--item-id",
        &item,
        "--geometry-revision",
        &geometry_revision,
        "--back-capture-id",
        "cap_back",
        "--back-sha256",
        &back_sha,
    ]);
    assert_eq!(confirmed["status"], "paired_confirmed");
    assert_eq!(confirmed["review_state"], "confirmed");
    assert_eq!(
        confirmed["confirmed_revision"],
        json!(geometry_revision.parse::<u64>().expect("revision") + 1)
    );
    workspace.fails_with(&export_args, "missing_render");
    workspace.value(&render_args);
    let exported = workspace.value(&export_args);
    assert_eq!(exported["receipt"]["status"], "succeeded");
    assert_eq!(workspace.value(&export_args), exported);
    workspace.assert_ok();
    let _ = std::fs::remove_dir_all(destination);
}

struct EsclFixture {
    child: std::process::Child,
    address_file: PathBuf,
}

impl EsclFixture {
    fn start(label: &str) -> Self {
        let directory = sandbox(label);
        let address_file = directory.join("address");
        let child = Command::new(platenpus_fixtures::built_binary("virtual-escl"))
            .arg(format!("--address-file={}", address_file.display()))
            .spawn()
            .expect("start virtual escl");
        let fixture = Self {
            child,
            address_file,
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while fixture.url().is_empty() {
            assert!(
                std::time::Instant::now() < deadline,
                "virtual escl never published its address"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        fixture
    }

    fn url(&self) -> String {
        std::fs::read_to_string(&self.address_file).unwrap_or_default()
    }
}

impl Drop for EsclFixture {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn acquire_scans_through_escl_and_archives_both_duplex_pages() {
    let workspace = Workspace::new("acquire-escl");
    workspace.init();
    let server = EsclFixture::start("acquire-escl-server");
    let url = server.url();

    let single = workspace.value(&[
        "acquire",
        "--escl",
        &url,
        "--batch-id",
        "batch_escl",
        "--side",
        "front",
        "--dpi",
        "300",
        "--bit-depth",
        "16",
    ]);
    assert_eq!(single["receipts"].as_array().expect("receipts").len(), 1);
    assert_eq!(status(&workspace.root).expect("status").capture_count, 1);

    let duplex = workspace.value(&[
        "acquire",
        "--escl",
        &url,
        "--batch-id",
        "batch_duplex",
        "--side",
        "front",
        "--dpi",
        "300",
        "--bit-depth",
        "16",
        "--media-source",
        "adf_duplex",
    ]);
    assert_eq!(duplex["receipts"].as_array().expect("receipts").len(), 2);
    assert_eq!(status(&workspace.root).expect("status").capture_count, 3);
    workspace.assert_ok();
}

#[test]
fn acquire_scans_through_sane_and_rejects_padded_and_malformed_requests() {
    let workspace = Workspace::new("acquire-sane");
    workspace.init();
    let helper = platenpus_fixtures::built_binary("virtual-sane");
    let helper = helper.to_str().expect("helper");
    let scanned = workspace.value(&[
        "acquire",
        "--sane-device",
        "virtual",
        "--sane-binary",
        helper,
        "--batch-id",
        "batch_scan",
        "--side",
        "front",
        "--dpi",
        "300",
        "--bit-depth",
        "16",
        "--timeout-secs",
        "30",
    ]);
    let first = &scanned["receipts"][0]["record"];
    assert_eq!(first["acquisition_kind"], "direct_os");
    assert_eq!(first["effective_bit_depth"], 16);
    assert_eq!(first["container_bit_depth"], 16);
    assert_eq!(status(&workspace.root).expect("status").capture_count, 1);

    let padded = workspace.fails_with(
        &[
            "acquire",
            "--sane-device",
            "padded",
            "--sane-binary",
            helper,
            "--batch-id",
            "batch_scan",
            "--side",
            "front",
            "--dpi",
            "300",
            "--bit-depth",
            "16",
        ],
        "padded_bit_depth",
    );
    assert!(
        padded["message"]
            .as_str()
            .expect("message")
            .contains("padded")
    );

    workspace.fails_with(
        &[
            "acquire",
            "--sane-device",
            "virtual",
            "--sane-binary",
            helper,
            "--batch-id",
            "batch_scan",
            "--side",
            "front",
            "--dpi",
            "300",
            "--bit-depth",
            "7",
        ],
        "invalid_arguments",
    );

    workspace.fails_with(
        &[
            "acquire",
            "--sane-device",
            "absent",
            "--sane-binary",
            helper,
            "--batch-id",
            "batch_scan",
            "--side",
            "front",
            "--dpi",
            "300",
            "--bit-depth",
            "16",
        ],
        "invalid_arguments",
    );
}

#[test]
fn acquire_refuses_ir_and_conflicting_backend_arguments() {
    let workspace = Workspace::new("acquire-invalid");
    workspace.init();
    let args = [
        "acquire",
        "--escl",
        "http://127.0.0.1:1",
        "--batch-id",
        "batch_ir",
        "--side",
        "front",
        "--dpi",
        "300",
        "--bit-depth",
        "16",
    ];
    let mut invalid_timeout = args.to_vec();
    invalid_timeout.extend(["--timeout-secs", "0"]);
    workspace.fails_with(&invalid_timeout, "invalid_arguments");
    let mut ir = args.to_vec();
    ir.push("--request-ir");
    let refusal = workspace.fails_with(&ir, "unsupported_request");
    assert!(
        refusal["message"]
            .as_str()
            .expect("message")
            .contains("infrared")
    );
    let mut conflict = args.to_vec();
    conflict.extend(["--sane-binary", "scanimage"]);
    workspace.fails_with(&conflict, "invalid_arguments");

    let missing = workspace.root.join("not-a-sane-helper");
    let helper = missing.to_str().expect("helper");
    workspace.fails_with(
        &[
            "acquire",
            "--sane-device",
            "virtual",
            "--sane-binary",
            helper,
            "--batch-id",
            "batch_ir",
            "--side",
            "front",
            "--dpi",
            "300",
            "--bit-depth",
            "16",
            "--request-ir",
        ],
        "unsupported_request",
    );
    assert_eq!(status(&workspace.root).expect("status").capture_count, 0);
}

#[test]
fn watch_folder_and_render_split_item_end_to_end() {
    let workspace = Workspace::new("watch-render");
    workspace.init();
    let folder = sandbox("watch-render-folder");
    write_png(
        &folder.join("front.png"),
        &render_sheet(
            400,
            300,
            &[Print {
                center: [200.0, 150.0],
                size: [180.0, 120.0],
                angle_deg: 6.0,
                content: Content::Stripes { period: 11.0 },
            }],
        ),
    );
    let summary = workspace.value(&[
        "watch-folder",
        "--folder",
        folder.to_str().expect("folder"),
        "--batch-id",
        "batch_render",
        "--side",
        "front",
        "--poll-interval-ms",
        "1",
        "--stability-window-ms",
        "1",
        "--max-passes",
        "2",
    ]);
    assert_eq!(summary["capture_count"], 1);
    let log = workspace.value(&["log"]);
    let capture_id = log[0]["record"]["id"].as_str().expect("capture id");
    let split = workspace.value(&["split", "--capture-id", capture_id]);
    let item_id = split["receipts"][0]["record"]["logical_item_id"]
        .as_str()
        .expect("item");
    let master_out = workspace.root.join("master.tiff");
    let root = workspace.root.to_str().expect("root");
    let (success, stdout, stderr) = tool(&[
        "render",
        "--archive",
        root,
        "--item-id",
        item_id,
        "--working-space",
        "linear_display_p3",
        "--stock",
        "print_reflective",
        "--polarity",
        "positive",
        "--input-transfer",
        "srgb",
        "--film-base-rgb",
        "1,1,1",
        "--fade-survival-rgb",
        "0.8,0.9,1",
        "--enable-ir",
        "--protect-region",
        "10,10,20,20",
        "--protect-region",
        "30,30,40,40",
        "--master-out",
        master_out.to_str().expect("path"),
    ]);
    assert!(success, "{stdout} / {stderr}");
    let report = parse(&stdout);
    assert_eq!(report["record"]["schema_version"], "render_repair.v1");
    assert_eq!(report["record"]["logical_item_id"], item_id);
    assert_eq!(report["record"]["working_space"], "linear_display_p3");
    assert_eq!(
        report["ir_registration"]["bailout_reason"],
        "no_ir_plane_on_reflective_print"
    );
    assert_eq!(report["ir_registration"]["applied"], false);
    assert_eq!(
        report["repair_safety"]["user_protected_regions_px"],
        json!([[10, 10, 20, 20], [30, 30, 40, 40]])
    );
    let bytes = std::fs::read(&master_out).expect("master");
    assert_eq!(report["master_rgb_sha256"], digest_of(&bytes).as_str());
    let preview =
        std::fs::read(report["preview_path"].as_str().expect("preview path")).expect("preview");
    assert_eq!(
        report["record"]["output_artifacts"]["preview_srgb_sha256"],
        digest_of(&preview).as_str()
    );
    assert_ne!(
        report["master_rgb_sha256"],
        report["record"]["output_artifacts"]["preview_srgb_sha256"]
    );
    workspace.assert_ok();
    let before = std::fs::read(workspace.ledger()).expect("ledger");
    let managed_output = workspace.archive().join("master.tiff");
    for path in [&master_out, &managed_output] {
        workspace.fails_with(
            &[
                "render",
                "--item-id",
                item_id,
                "--stock",
                "print_reflective",
                "--polarity",
                "positive",
                "--master-out",
                path.to_str().expect("path"),
            ],
            "invalid_arguments",
        );
    }
    assert_eq!(bytes, std::fs::read(&master_out).expect("preserved output"));
    assert!(!managed_output.exists());
    assert_eq!(before, std::fs::read(workspace.ledger()).expect("ledger"));
    workspace.fails_with(
        &[
            "render",
            "--item-id",
            item_id,
            "--stock",
            "print_reflective",
            "--polarity",
            "positive",
            "--input-transfer",
            "srgb",
            "--fade-survival-rgb",
            "1,0,1",
        ],
        "zero_survival",
    );
    assert_eq!(before, std::fs::read(workspace.ledger()).expect("ledger"));
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn render_file_ingest_with_non_ir_payload_bails_out_without_touching_it() {
    let workspace = Workspace::new("unverified-ir-render");
    workspace.init();
    let rgb = workspace.root.join("front.png");
    write_png(
        &rgb,
        &render_sheet(
            400,
            300,
            &[Print {
                center: [200.0, 150.0],
                size: [200.0, 140.0],
                angle_deg: 0.0,
                content: Content::Stripes { period: 9.0 },
            }],
        ),
    );
    let ir = workspace.scan("sources", "ir.tiff", b"not a decodable IR plane");
    let mut args = workspace.ingest_args(rgb.to_str().expect("rgb"), "cap_ir_test");
    args.extend(["--ir-plane", &ir]);
    let capture = workspace.value(&args);
    let split = workspace.value(&["split", "--capture-id", "cap_ir_test"]);
    let item = split["receipts"][0]["record"]["logical_item_id"]
        .as_str()
        .expect("item");
    let report = workspace.value(&[
        "render",
        "--item-id",
        item,
        "--stock",
        "c41",
        "--polarity",
        "positive",
        "--input-transfer",
        "srgb",
        "--enable-ir",
    ]);
    let registration = &report["record"]["ir_registration"];
    assert_eq!(registration["applied"], false);
    assert_eq!(registration["bailout_reason"], "ir_plane_synthetic");
    assert_eq!(
        report["record"]["immutable_original_ref"]["ir_sha256"],
        capture["record"]["channel_planes"][1]["sha256"]
    );
    assert!(report["record"]["output_artifacts"]["master_ir_tiff_sha256"].is_null());
    assert!(report["repair_safety"]["actual_changed_mask_sha256"].is_null());
    workspace.assert_ok();
}

#[test]
fn render_negative_file_requires_explicit_linear_transfer_and_applies_density_models() {
    use platenpus_color::{Rgb16Image, physics::encode_master};
    use platenpus_contracts::WorkingSpace;

    let workspace = Workspace::new("negative-render");
    workspace.init();
    let negative = Rgb16Image::from_fn(10, 10, |x, y| {
        let value = 10000 + (x * 1900 + y * 1300) as u16;
        image::Rgb([value, value - 1500, value - 3000])
    });
    let bytes = encode_master(&negative, WorkingSpace::LinearSrgb).expect("encode TIFF");
    let capture = workspace.ingest("negative.tiff", &bytes, "cap_negative");
    assert!(capture["record"]["transfer_function"].is_null());
    let digest = digest_of(&bytes);
    let mut geometry = record_value(&geometry_record(
        "geom_negative",
        1,
        "item_negative",
        Fact::new("cap_negative", &digest),
        None,
    ));
    geometry["item_kind"] = json!("film_frame");
    geometry["front_region"]["output_dimensions_px"] = json!({"width": 10, "height": 10});
    let geometry_path = workspace.record("geometry.json", &geometry);
    workspace.value(&["append", "--record", &geometry_path]);
    let before = std::fs::read(workspace.ledger()).expect("ledger");
    let mut args = vec![
        "render",
        "--item-id",
        "item_negative",
        "--stock",
        "c41",
        "--polarity",
        "negative",
        "--film-base-rgb",
        "0.9,0.8,0.7",
        "--fade-survival-rgb",
        "0.5,0.8,1",
    ];
    workspace.fails_with(&args, "nonlinear_negative");
    for (declaration, error) in [
        ("srgb", "nonlinear_negative"),
        ("gamma22", "nonlinear_negative"),
        ("unknown", "invalid_arguments"),
    ] {
        let mut invalid = args.clone();
        invalid.extend(["--input-transfer", declaration]);
        workspace.fails_with(&invalid, error);
    }
    assert_eq!(
        before,
        std::fs::read(workspace.ledger()).expect("unchanged ledger")
    );
    assert_eq!(workspace.staged_count(), 0);

    let master = workspace.root.join("negative-master.tiff");
    let mut default_args = args.clone();
    default_args.extend([
        "--input-transfer",
        "linear",
        "--master-out",
        master.to_str().expect("master"),
    ]);
    let report = workspace.value(&default_args);
    let expected_matrix = [1.08, -0.06, -0.02, -0.04, 1.07, -0.03, -0.02, -0.05, 1.07];
    assert_eq!(
        report["record"]["film_physics"]["crosstalk_3x3"],
        json!(expected_matrix)
    );
    let operations = report["record"]["operations"]
        .as_array()
        .expect("operations");
    assert_eq!(operations.len(), 3);
    for name in ["crosstalk_unmix", "beer_lambert_fade", "hd_print_curve"] {
        assert!(
            operations
                .iter()
                .any(|op| op["op"] == name && op["enabled"] == true)
        );
    }
    let master_bytes = std::fs::read(&master).expect("master bytes");
    assert_eq!(
        report["master_rgb_sha256"],
        digest_of(&master_bytes).as_str()
    );
    let decoded = image::load_from_memory(&master_bytes)
        .expect("master TIFF")
        .into_rgb16();
    for (source, actual) in negative.pixels().zip(decoded.pixels()) {
        let density: [f64; 3] = std::array::from_fn(|ch| {
            -(f64::from(source.0[ch]) / 65535.0 / [0.9, 0.8, 0.7][ch]).log10()
        });
        let expected: [u16; 3] = std::array::from_fn(|row| {
            let unmixed: f64 = (0..3)
                .map(|col| expected_matrix[row * 3 + col] * density[col])
                .sum();
            let position = (unmixed / [0.5, 0.8, 1.0][row] / 2.5).clamp(0., 1.);
            (65535. * position * position * (3. - 2. * position)).round() as u16
        });
        assert_eq!(actual.0, expected);
    }
    let preview_bytes =
        std::fs::read(report["preview_path"].as_str().expect("preview")).expect("preview bytes");
    assert_eq!(
        report["record"]["output_artifacts"]["preview_srgb_sha256"],
        digest_of(&preview_bytes).as_str()
    );
    assert_eq!(
        image::load_from_memory(&preview_bytes)
            .expect("preview PNG")
            .into_rgb8()
            .dimensions(),
        (10, 10)
    );
    args.extend([
        "--input-transfer",
        "linear",
        "--crosstalk-3x3",
        "1,0,0,0,1,0,0,0,1",
    ]);
    let identity = workspace.value(&args);
    assert_eq!(
        identity["record"]["film_physics"]["crosstalk_3x3"],
        json!([1., 0., 0., 0., 1., 0., 0., 0., 1.])
    );
    assert_eq!(
        identity["record"]["operations"]
            .as_array()
            .expect("operations")
            .len(),
        2
    );
    assert_ne!(identity["master_rgb_sha256"], report["master_rgb_sha256"]);

    let mut custom = args.clone();
    custom.pop();
    custom.push("1.1,-0.1,0,0,1,0,0,0,1");
    let overridden = workspace.value(&custom);
    assert_eq!(
        overridden["record"]["film_physics"]["crosstalk_3x3"],
        json!([1.1, -0.1, 0., 0., 1., 0., 0., 0., 1.])
    );
    assert_eq!(
        overridden["record"]["operations"][0]["op"],
        "crosstalk_unmix"
    );
    let mut custom_curve = args.clone();
    custom_curve.extend(["--hd-toe", "0.1", "--hd-shoulder", "1.8"]);
    let curved = workspace.value(&custom_curve);
    assert_eq!(curved["record"]["operations"][1]["toe"], 0.1);
    assert_eq!(curved["record"]["operations"][1]["shoulder"], 1.8);
    assert_ne!(curved["master_rgb_sha256"], identity["master_rgb_sha256"]);
    args.extend(["--hd-toe", "3"]);
    workspace.fails_with(&args, "invalid_print_curve");
    workspace.assert_ok();
}

#[test]
fn render_positive_file_requires_transfer_declaration_and_decodes_the_declared_curve() {
    use platenpus_color::{Rgb16Image, physics::encode_master};
    use platenpus_contracts::WorkingSpace;
    let workspace = Workspace::new("positive-transfer");
    workspace.init();
    let source = Rgb16Image::from_pixel(10, 10, image::Rgb([32768; 3]));
    let bytes = encode_master(&source, WorkingSpace::LinearSrgb).expect("encode TIFF");
    workspace.ingest("positive.tiff", &bytes, "cap_positive");
    let mut geometry = record_value(&geometry_record(
        "geom_positive",
        1,
        "item_positive",
        Fact::new("cap_positive", &digest_of(&bytes)),
        None,
    ));
    geometry["front_region"]["output_dimensions_px"] = json!({"width": 10, "height": 10});
    let path = workspace.record("geometry.json", &geometry);
    workspace.value(&["append", "--record", &path]);
    let args = [
        "render",
        "--item-id",
        "item_positive",
        "--polarity",
        "positive",
        "--stock",
        "print_reflective",
        "--film-base-rgb",
        "1,1,1",
    ];
    let before = std::fs::read(workspace.ledger()).expect("ledger");
    workspace.fails_with(&args, "unknown_transfer");
    assert_eq!(
        before,
        std::fs::read(workspace.ledger()).expect("unchanged ledger")
    );
    for (transfer, value) in [("linear", 32768), ("srgb", 14028), ("gamma22", 14263)] {
        let master = workspace.root.join(format!("{transfer}.tiff"));
        let mut render = args.to_vec();
        render.extend([
            "--input-transfer",
            transfer,
            "--master-out",
            master.to_str().expect("path"),
        ]);
        let report = workspace.value(&render);
        assert_eq!(report["record"]["operations"], json!([]));
        let actual = image::open(master).expect("TIFF").into_rgb16();
        for sample in actual.as_raw() {
            assert!(sample.abs_diff(value) <= 1, "{transfer}: {sample}");
        }
    }
    workspace.assert_ok();
}

#[test]
fn enrich_transcribe_list_review_and_verify() {
    let workspace = Workspace::new("enrich");
    workspace.init();
    let front = b"front";
    let back = b"back";
    workspace.ingest("front.tiff", front, "cap_front");
    let source = workspace.scan("incoming", "back.tiff", back);
    workspace.value(&[
        "ingest",
        "--source",
        &source,
        "--capture-id",
        "cap_back",
        "--batch-id",
        "batch_it",
        "--side",
        "back",
    ]);
    let geometry = record_value(&geometry_record(
        "geo_enrich",
        1,
        "item_enrich",
        Fact::new("cap_front", &digest_of(front)),
        Some(Fact::new("cap_back", &digest_of(back))),
    ));
    let path = workspace.record("geometry.json", &geometry);
    workspace.value(&["append", "--record", &path]);

    let literal = "July 1986? Bodrum - Ali & Deniz";
    let result = workspace.value(&[
        "enrich",
        "transcribe-back",
        "--archive",
        workspace.root.to_str().expect("archive"),
        "--item-id",
        "item_enrich",
        "--back-capture-id",
        "cap_back",
        "--text",
        literal,
        "--confidence",
        "0.84",
    ]);
    assert_eq!(result.as_array().expect("results").len(), 2);
    let list = workspace.value(&["enrich", "list", "--item-id", "item_enrich"]);
    let list = list.as_array().expect("list");
    assert_eq!(list.len(), 2);
    for suggestion in list {
        assert_eq!(suggestion["state"], "suggested");
        assert_eq!(suggestion["evidence"]["literal_transcription"], literal);
        assert_eq!(suggestion["provenance"]["confidence"], 0.84);
        assert!(suggestion["provenance"]["model_id"].is_null());
        let actor = if suggestion["field_name"] == "caption_text" {
            "user"
        } else {
            "rule_inference"
        };
        assert_eq!(suggestion["provenance"]["asserted_by"], actor);
    }
    let date = list
        .iter()
        .find(|record| record["field_name"] == "exposure_date_edtf")
        .expect("date");
    assert_eq!(date["value"]["edtf"], "1986-07?");
    let id = date["id"].as_str().expect("id");
    let confirmed = workspace.value(&[
        "enrich",
        "review",
        "--assertion-id",
        id,
        "--decision",
        "confirm",
    ]);
    assert_eq!(confirmed["id"], id);
    assert_eq!(confirmed["state"], "confirmed");
    assert_eq!(confirmed["revision"], 2);
    assert_eq!(confirmed["superseded_revision"], 1);
    assert_eq!(confirmed["provenance"]["asserted_by"], "user");

    let revised = workspace.value(&[
        "enrich",
        "transcribe-back",
        "--item-id",
        "item_enrich",
        "--back-capture-id",
        "cap_back",
        "--text",
        "July 1987",
    ]);
    assert_eq!(revised.as_array().expect("revised caption").len(), 1);
    assert_eq!(revised[0]["field_name"], "caption_text");
    assert_eq!(revised[0]["revision"], 2);
    assert!(
        workspace
            .value(&["enrich", "list", "--item-id", "item_enrich"])
            .as_array()
            .expect("heads")
            .contains(&confirmed)
    );
    let caption = workspace.value(&[
        "enrich",
        "review",
        "--assertion-id",
        revised[0]["id"].as_str().expect("caption id"),
        "--decision",
        "confirm",
    ]);
    assert_eq!(
        workspace.value(&[
            "enrich",
            "transcribe-back",
            "--item-id",
            "item_enrich",
            "--back-capture-id",
            "cap_back",
            "--text",
            "July 1988",
        ]),
        json!([])
    );
    assert!(
        workspace
            .value(&["enrich", "list", "--item-id", "item_enrich"])
            .as_array()
            .expect("heads")
            .contains(&caption)
    );

    let preview = workspace.value(&[
        "enrich",
        "apply-place",
        "--items",
        "item_enrich",
        "--label",
        "Bodrum",
        "--lat",
        "37.03",
        "--lon",
        "27.43",
        "--radius-m",
        "250",
        "--hierarchy",
        "Türkiye,Muğla",
        "--by",
        "rule_inference",
        "--preview",
    ]);
    assert_eq!(
        preview["changes"][0]["proposed"]["field_name"],
        "depicted_place"
    );
    assert_eq!(preview["changes"][0]["proposed"]["state"], "suggested");
    assert_eq!(
        workspace
            .value(&["enrich", "list"])
            .as_array()
            .expect("heads")
            .len(),
        2
    );

    let face = |subject_key: &str, embedding: [f64; 3]| {
        json!({
            "subject_key": subject_key,
            "logical_item_id": "item_enrich",
            "capture_id": "cap_front",
            "box_px": [0, 0, 4, 4],
            "coordinate_space": "canonical_oriented",
            "embedding": embedding
        })
    };
    let left = face("left", [1., 0., 0.]);
    let near_left = face("near_left", [1., 0.1, 0.]);
    let right = face("right", [0., 1., 0.]);
    let detections = workspace.record("detections.json", &json!([left, near_left, right]));
    let people = workspace.value(&[
        "enrich",
        "cluster-faces",
        "--detections",
        &detections,
        "--model-id",
        "fal/AuraFace-v1",
        "--license",
        "Apache-2.0",
    ]);
    let people = people.as_array().expect("people");
    assert_eq!(people.len(), 3);
    for person in people {
        assert_eq!(person["state"], "suggested");
        assert_eq!(person["provenance"]["asserted_by"], "face_cluster");
    }
    let person_id = |subject| {
        &people
            .iter()
            .find(|person| person["subject"]["subject_key"] == subject)
            .expect("face assertion")["value"]["local_person_id"]
    };
    assert!(person_id("left").is_string());
    assert_eq!(person_id("left"), person_id("near_left"));
    assert_ne!(person_id("left"), person_id("right"));

    let duplicate = workspace.record("duplicate.json", &json!([left, left]));
    let head = workspace.head();
    workspace.fails_with(
        &[
            "enrich",
            "cluster-faces",
            "--detections",
            &duplicate,
            "--model-id",
            "fal/AuraFace-v1",
            "--license",
            "Apache-2.0",
        ],
        "duplicate_face",
    );
    assert_eq!(workspace.head(), head);
    workspace.fails_with(
        &[
            "enrich",
            "cluster-faces",
            "--detections",
            "absent.json",
            "--model-id",
            "fal/AuraFace-v1",
            "--license",
            "CC-BY-NC-4.0",
        ],
        "disallowed_model_license",
    );
    workspace.assert_ok();
}

fn split_export_scan(workspace: &Workspace) -> String {
    workspace.init();
    let scan = workspace.root.join("front.png");
    write_png(
        &scan,
        &render_sheet(
            400,
            300,
            &[Print {
                center: [200.0, 150.0],
                size: [180.0, 120.0],
                angle_deg: 6.0,
                content: Content::Stripes { period: 11.0 },
            }],
        ),
    );
    workspace.value(&workspace.ingest_args(scan.to_str().expect("scan"), "export_front"));
    let split = workspace.value(&["split", "--capture-id", "export_front"]);
    split["receipts"][0]["record"]["logical_item_id"]
        .as_str()
        .expect("item")
        .to_owned()
}

fn render_export_scan(workspace: &Workspace, item: &str) -> Value {
    workspace.value(&[
        "render",
        "--item-id",
        item,
        "--stock",
        "print_reflective",
        "--polarity",
        "positive",
        "--input-transfer",
        "srgb",
    ])
}

#[test]
fn export_folder_receipts_and_verify() {
    let workspace = Workspace::new("export-folder");
    let item = split_export_scan(&workspace);
    let item = item.as_str();
    let destination = workspace.root.join("delivered");
    let args = [
        "export",
        "folder",
        "--archive",
        workspace.root.to_str().expect("archive"),
        "--item-id",
        item,
        "--dest",
        destination.to_str().expect("output"),
        "--attempt-id",
        "folder_attempt",
    ];
    workspace.fails_with(&args, "missing_render");
    let render = render_export_scan(&workspace, item);
    let export = workspace.value(&args);
    let receipt = &export["receipt"];
    assert_eq!(receipt["status"], "succeeded");
    assert_eq!(
        receipt["field_outcomes"]
            .as_object()
            .expect("outcomes")
            .len(),
        9
    );
    let media = destination.join(receipt["remote_id"].as_str().expect("filename"));
    assert_eq!(
        std::fs::read(&media).expect("exported image"),
        std::fs::read(
            render["preview_path"]
                .as_str()
                .expect("rendered image path")
        )
        .expect("rendered image"),
    );
    assert!(media.with_extension("xmp").is_file());
    let ledger = std::fs::read(workspace.ledger()).expect("ledger");
    assert_eq!(workspace.value(&args), export);
    assert_eq!(
        workspace.value(&["export", "receipts", "--item-id", item]),
        json!([receipt]),
    );
    assert_eq!(
        workspace.value(&["export", "receipts", "--item-id", "absent"]),
        json!([])
    );
    assert_eq!(
        std::fs::read(workspace.ledger()).expect("unchanged ledger"),
        ledger
    );
    assert_eq!(
        std::fs::read_dir(destination).expect("destination").count(),
        2
    );
    workspace.assert_ok();
}

fn export_http_request(listener: &TcpListener) -> (TcpStream, String, Vec<u8>) {
    let deadline = Instant::now() + Duration::from_secs(10);
    let socket = loop {
        match listener.accept() {
            Ok((socket, _)) => break socket,
            Err(error) if error.kind() == ErrorKind::WouldBlock && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("accept export request: {error}"),
        }
    };
    socket.set_nonblocking(false).expect("blocking connection");
    socket
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("request timeout");
    let mut reader = BufReader::new(&socket);
    let mut headers = String::new();
    while !headers.ends_with("\r\n\r\n") {
        assert_ne!(reader.read_line(&mut headers).expect("request header"), 0);
    }
    let length = headers
        .lines()
        .find_map(|line| line.strip_prefix("Content-Length: "))
        .expect("content length")
        .parse()
        .expect("length");
    let mut body = vec![0; length];
    reader.read_exact(&mut body).expect("request body");
    (socket, headers, body)
}

fn export_http_reply(mut socket: TcpStream, body: &str) {
    write!(
        socket,
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .expect("export reply");
}

#[test]
fn export_immich_and_google_photos_use_runtime_env_credentials() {
    let workspace = Workspace::new("export-remotes");
    let item = split_export_scan(&workspace);
    let render = render_export_scan(&workspace, &item);
    let preview =
        std::fs::read(render["preview_path"].as_str().expect("render preview")).expect("media");
    let date = workspace.record(
        "exposure",
        &json!({
            "schema_version":"assertion.v1", "id":"exposure_date", "revision":1,
            "producer_version":"test/1", "logical_item_id":item,
            "subject":{"kind":"item"}, "field_name":"exposure_date_edtf",
            "value":{"kind":"date","edtf":"1986-22?","human_label":"Summer 1986?"},
            "state":"confirmed", "provenance":{"asserted_by":"user","model_id":null,"confidence":1},
            "evidence":null,"superseded_revision":null,"conflicts_with_assertion_ids":[],
        }),
    );
    workspace.value(&["append", "--record", &date]);
    const SECRET: &str = "cli-test-runtime-secret_86";
    const UPLOAD_TOKEN: &str = "cli-test-upload-token_86";

    for (command, env_flag) in [
        ("immich", "--api-key-env"),
        ("google-photos", "--token-env"),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").expect("listen");
        listener.set_nonblocking(true).expect("nonblocking");
        let endpoint = format!("http://{}", listener.local_addr().expect("address"));
        let bytes = preview.clone();
        let worker = thread::spawn(move || {
            let (socket, headers, body) = export_http_request(&listener);
            if command == "immich" {
                assert!(headers.starts_with("POST /api/assets "));
                assert!(headers.contains(&format!("x-api-key: {SECRET}\r\n")));
                assert!(body.windows(bytes.len()).any(|window| window == bytes));
                export_http_reply(socket, r#"{"id":"immich_asset"}"#);
                let (metadata, headers, body) = export_http_request(&listener);
                assert!(headers.starts_with("PUT /api/assets/immich_asset "));
                assert_eq!(
                    serde_json::from_slice::<Value>(&body).expect("metadata"),
                    json!({"dateTimeOriginal":"1986-07-01"})
                );
                export_http_reply(metadata, "{}");
            } else {
                assert!(headers.starts_with("POST /v1/uploads "));
                assert!(headers.contains(&format!("Authorization: Bearer {SECRET}\r\n")));
                assert_eq!(body, bytes);
                export_http_reply(socket, UPLOAD_TOKEN);
                let (create, headers, body) = export_http_request(&listener);
                assert!(headers.starts_with("POST /v1/mediaItems:batchCreate "));
                assert!(headers.contains(&format!("Authorization: Bearer {SECRET}\r\n")));
                let body: Value = serde_json::from_slice(&body).expect("batch body");
                assert_eq!(
                    body["newMediaItems"][0]["simpleMediaItem"]["uploadToken"],
                    UPLOAD_TOKEN,
                );
                assert!(body["newMediaItems"][0].get("dateTimeOriginal").is_none());
                export_http_reply(
                    create,
                    r#"{"newMediaItemResults":[{"status":{"code":0},"mediaItem":{"id":"google_asset"}}]}"#,
                );
            }
        });
        let output = Command::new(env!("CARGO_BIN_EXE_platenpus"))
            .arg("--root")
            .arg(&workspace.root)
            .args([
                "export",
                command,
                "--endpoint",
                &endpoint,
                "--target-id",
                "photos",
                "--item-id",
                &item,
                "--attempt-id",
                "cli_attempt",
                "--edtf-display-anchor",
                "1986-07-01",
                env_flag,
                "PLATENPUS_TEST_SECRET",
            ])
            .env("PLATENPUS_TEST_SECRET", SECRET)
            .output()
            .expect("CLI export");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let result: Value = serde_json::from_slice(&output.stdout).expect("receipt");
        let (remote_id, date_outcome) = if command == "immich" {
            ("immich_asset", "normalized")
        } else {
            ("google_asset", "unobservable")
        };
        assert_eq!(result["receipt"]["status"], "succeeded");
        assert_eq!(result["receipt"]["remote_id"], remote_id);
        assert_eq!(result["receipt"]["field_outcomes"]["date"], date_outcome);
        worker.join().expect("mock");
    }
    let mut paths = vec![workspace.archive()];
    while let Some(path) = paths.pop() {
        if path.is_dir() {
            paths.extend(
                std::fs::read_dir(path)
                    .expect("directory")
                    .map(|entry| entry.expect("entry").path()),
            );
        } else {
            let bytes = std::fs::read(path).expect("archive file");
            for secret in [SECRET, UPLOAD_TOKEN] {
                assert!(
                    !bytes
                        .windows(secret.len())
                        .any(|window| window == secret.as_bytes())
                );
            }
        }
    }
    workspace.assert_ok();
}

#[test]
fn export_cli_exposes_apple_bridge_and_structured_core_errors() {
    let (ok, output, _) = tool(&["export", "apple-photos", "--help"]);
    assert!(ok);
    for flag in [
        "--bridge <PATH>",
        "--target-id <ID>",
        "--edtf-display-anchor <EDTF>",
    ] {
        assert!(output.contains(flag), "{output}");
    }
    let workspace = Workspace::new("export-errors");
    split_export_scan(&workspace);
    let mut ledger = std::fs::read(workspace.ledger()).expect("ledger");
    ledger[0] = b'!';
    std::fs::write(workspace.ledger(), ledger).expect("tamper ledger");
    let normal = workspace.fails(&["status"]);
    assert_eq!(workspace.fails(&["export", "receipts"]), normal);
}

fn render_positive_print(workspace: &Workspace, item: &str) -> Value {
    workspace.value(&[
        "render",
        "--item-id",
        item,
        "--stock",
        "print_reflective",
        "--polarity",
        "positive",
        "--input-transfer",
        "srgb",
        "--film-base-rgb",
        "1,1,1",
    ])
}

#[test]
fn notched_and_full_prints_export_exact_dimensions_and_edges() {
    for (label, notched) in [("full", false), ("notched", true)] {
        let workspace = Workspace::new(&format!("pixel-edge-{label}"));
        workspace.init();
        let mut sheet = image::RgbImage::from_pixel(640, 480, image::Rgb([242, 242, 242]));
        fill_gray_rect(&mut sheet, 120, 165, 320, 315, 56);
        fill_gray_rect(&mut sheet, 120, 165, 122, 315, 15);
        if notched {
            fill_gray_rect(&mut sheet, 120, 165, 156, 225, 242);
        }
        let source = workspace.root.join("front.png");
        write_png(&source, &sheet);
        workspace.value(&workspace.ingest_args(source.to_str().expect("source"), "cap_front"));
        let split = workspace.value(&["split", "--capture-id", "cap_front"]);
        assert_eq!(split["receipts"].as_array().expect("receipts").len(), 1);
        let item = split["receipts"][0]["record"]["logical_item_id"]
            .as_str()
            .expect("item")
            .to_owned();
        render_positive_print(&workspace, &item);
        let destination = workspace.root.join("delivered");
        let exported = workspace.value(&[
            "export",
            "folder",
            "--item-id",
            &item,
            "--dest",
            destination.to_str().expect("destination"),
            "--attempt-id",
            "attempt_pixel_edge",
        ]);
        let media = destination.join(
            exported["receipt"]["remote_id"]
                .as_str()
                .expect("exported file"),
        );
        let image = image::open(&media).expect("exported image").into_rgb8();
        assert_eq!(image.dimensions(), (200, 150));
        for x in 0..200 {
            let [red, green, blue] = image.get_pixel(x, 98).0;
            assert_eq!(red, green);
            assert_eq!(green, blue);
            if x < 2 {
                assert!(red <= 25, "{label} stripe at {x}: {red}");
            } else {
                assert!((45..=70).contains(&red), "{label} body at {x}: {red}");
            }
        }
        workspace.assert_ok();
    }
}

#[test]
fn confirmed_back_exports_full_size_without_zero_edges_and_resplit_revokes_confirmation() {
    let workspace = Workspace::new("back-pixel-edges");
    workspace.init();
    let mut front = image::RgbImage::from_pixel(640, 480, image::Rgb([242, 242, 242]));
    fill_gray_rect(&mut front, 120, 165, 320, 315, 56);
    let front_source = workspace.root.join("front.png");
    write_png(&front_source, &front);
    let mut back = image::RgbImage::from_pixel(640, 480, image::Rgb([242, 242, 242]));
    fill_gray_rect(&mut back, 320, 165, 520, 315, 180);
    fill_gray_rect(&mut back, 360, 200, 400, 240, 90);
    let back_source = workspace.root.join("back.png");
    write_png(&back_source, &back);
    workspace.value(&[
        "ingest",
        "--source",
        front_source.to_str().expect("front"),
        "--capture-id",
        "cap_front",
        "--batch-id",
        "batch_pair",
        "--side",
        "front",
    ]);
    workspace.value(&[
        "ingest",
        "--source",
        back_source.to_str().expect("back"),
        "--capture-id",
        "cap_back",
        "--batch-id",
        "batch_pair",
        "--side",
        "back",
    ]);
    let split = workspace.value(&["split", "--capture-id", "cap_front"]);
    let item = split["receipts"][0]["record"]["logical_item_id"]
        .as_str()
        .expect("item")
        .to_owned();
    let paired = workspace.value(&[
        "pair",
        "--front",
        "cap_front",
        "--back",
        "cap_back",
        "--flip-model",
        "sheet_horizontal",
    ]);
    assert_eq!(paired["assignments"][0]["status"], "paired_auto");
    let geometry_revision = paired["receipts"][0]["record"]["revision"]
        .as_u64()
        .expect("geometry revision")
        .to_string();
    let back_sha = paired["receipts"][0]["record"]["back_association"]["capture"]["sha256"]
        .as_str()
        .expect("back sha")
        .to_owned();
    workspace.value(&[
        "confirm-pair",
        "--item-id",
        &item,
        "--geometry-revision",
        &geometry_revision,
        "--back-capture-id",
        "cap_back",
        "--back-sha256",
        &back_sha,
    ]);
    render_positive_print(&workspace, &item);
    let destination = workspace.root.join("delivered");
    let exported = workspace.value(&[
        "export",
        "folder",
        "--item-id",
        &item,
        "--dest",
        destination.to_str().expect("destination"),
        "--attempt-id",
        "attempt_back_edges",
        "--side-selection",
        "both_separate_assets",
        "--back-handling",
        "separate_linked_asset",
    ]);
    let front_name = exported["receipt"]["remote_id"]
        .as_str()
        .expect("front file");
    let stem = std::path::Path::new(front_name)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .expect("stem");
    let front_image = image::open(destination.join(front_name))
        .expect("front image")
        .into_rgb8();
    let back_image = image::open(destination.join(format!("{stem}_back.png")))
        .expect("back image")
        .into_rgb8();
    assert_eq!(front_image.dimensions(), (200, 150));
    assert_eq!(back_image.dimensions(), (200, 150));
    for pixel in back_image.pixels() {
        assert!(pixel.0.iter().all(|&channel| channel >= 80));
    }
    workspace.value(&["split", "--capture-id", "cap_front"]);
    render_positive_print(&workspace, &item);
    workspace.fails_with(
        &[
            "export",
            "folder",
            "--item-id",
            &item,
            "--dest",
            workspace
                .root
                .join("revoked")
                .to_str()
                .expect("destination"),
            "--attempt-id",
            "attempt_back_revoked",
            "--side-selection",
            "both_separate_assets",
            "--back-handling",
            "separate_linked_asset",
        ],
        "unconfirmed_back_association",
    );
    workspace.assert_ok();
}

#[test]
fn tilted_mirrored_backs_export_without_synthetic_zeros_and_bounds_gate_works() {
    for (index, (cx, angle)) in [(230.0, 14.0), (230.0, -14.0), (121.0, 20.0)]
        .into_iter()
        .enumerate()
    {
        let workspace = Workspace::new(&format!("tilted-mirrored-{index}"));
        workspace.init();
        let front_source = workspace.root.join("front.png");
        write_png(&front_source, &tilted_card(cx, 233.0, angle, true));
        let back_source = workspace.root.join("back.png");
        write_png(&back_source, &tilted_card(640.0 - cx, 233.0, -angle, true));
        workspace.value(&workspace.ingest_args(front_source.to_str().expect("front"), "cap_front"));
        workspace.value(&[
            "ingest",
            "--source",
            back_source.to_str().expect("back"),
            "--capture-id",
            "cap_back",
            "--batch-id",
            "batch_it",
            "--side",
            "back",
        ]);
        let split = workspace.value(&["split", "--capture-id", "cap_front"]);
        assert_eq!(split["receipts"].as_array().expect("receipts").len(), 1);
        let item = split["receipts"][0]["record"]["logical_item_id"]
            .as_str()
            .expect("item")
            .to_owned();
        let paired = workspace.value(&[
            "pair",
            "--front",
            "cap_front",
            "--back",
            "cap_back",
            "--flip-model",
            "sheet_horizontal",
        ]);
        assert_eq!(paired["assignments"][0]["status"], "paired_auto");
        let geometry_revision = paired["receipts"][0]["record"]["revision"]
            .as_u64()
            .expect("geometry revision")
            .to_string();
        let back_sha = paired["receipts"][0]["record"]["back_association"]["capture"]["sha256"]
            .as_str()
            .expect("back sha")
            .to_owned();
        workspace.value(&[
            "confirm-pair",
            "--item-id",
            &item,
            "--geometry-revision",
            &geometry_revision,
            "--back-capture-id",
            "cap_back",
            "--back-sha256",
            &back_sha,
        ]);
        render_positive_print(&workspace, &item);
        let destination = workspace.root.join("delivered");
        let exported = workspace.value(&[
            "export",
            "folder",
            "--item-id",
            &item,
            "--dest",
            destination.to_str().expect("destination"),
            "--attempt-id",
            "attempt_tilted",
            "--side-selection",
            "both_separate_assets",
            "--back-handling",
            "separate_linked_asset",
        ]);
        let front_name = exported["receipt"]["remote_id"]
            .as_str()
            .expect("front file");
        let stem = std::path::Path::new(front_name)
            .file_stem()
            .and_then(|stem| stem.to_str())
            .expect("stem");
        let front_image = image::open(destination.join(front_name))
            .expect("front image")
            .into_rgb8();
        let back_image = image::open(destination.join(format!("{stem}_back.png")))
            .expect("back image")
            .into_rgb8();
        assert_eq!(front_image.dimensions(), back_image.dimensions());
        for pixel in back_image.pixels() {
            assert!(
                pixel.0.iter().all(|&channel| channel > 0),
                "case {cx}/{angle} produced synthetic black pixel {pixel:?}"
            );
        }
        let center = back_image
            .get_pixel(back_image.width() / 2, back_image.height() / 2)
            .0;
        assert!(
            center.iter().all(|&channel| channel <= 30),
            "case {cx}/{angle} center not dark: {center:?}"
        );
        let interior = back_image
            .get_pixel(back_image.width() / 2 + 40, back_image.height() / 2)
            .0;
        assert!(
            interior.iter().all(|&channel| (45..=65).contains(&channel)),
            "case {cx}/{angle} interior not card level: {interior:?}"
        );
    }

    let workspace = Workspace::new("tilted-bounds-gate");
    workspace.init();
    let source = workspace.root.join("front.png");
    write_png(&source, &tilted_card(120.0, 233.0, 20.0, true));
    workspace.value(&workspace.ingest_args(source.to_str().expect("source"), "cap_front"));
    let split = workspace.value(&["split", "--capture-id", "cap_front"]);
    assert_eq!(split["regions"][0]["status"], "ambiguous");
    assert_eq!(split["regions"][0]["reason"], "out_of_bounds");
    assert_eq!(
        split["regions"][0]["polygon_px"]
            .as_array()
            .expect("polygon")
            .len(),
        4
    );
    assert!(split["receipts"].as_array().expect("receipts").is_empty());
    workspace.assert_ok();
}

fn cli_archive_snapshot(workspace: &Workspace) -> (Vec<u8>, Vec<u8>) {
    (
        std::fs::read(workspace.ledger()).expect("ledger"),
        std::fs::read(workspace.manifest()).expect("manifest"),
    )
}

fn touching_sheet(width: u32, height: u32, rects: &[(u32, u32, u32, u32)]) -> image::RgbImage {
    let mut image = image::RgbImage::from_pixel(width, height, image::Rgb([242, 242, 242]));
    for &(x0, y0, x1, y1) in rects {
        for y in y0..y1 {
            for x in x0..x1 {
                let level = match ((x + y) / 6) % 2 {
                    0 => 40,
                    _ => 96,
                };
                image.put_pixel(x, y, image::Rgb([level, level, level]));
            }
        }
    }
    image
}

fn ingest_cli(
    workspace: &Workspace,
    name: &str,
    capture_id: &str,
    side: &str,
    image: &image::RgbImage,
) {
    let path = workspace.root.join(name);
    write_png(&path, image);
    let source = path.to_str().expect("source");
    workspace.value(&[
        "ingest",
        "--source",
        source,
        "--capture-id",
        capture_id,
        "--batch-id",
        "batch_it",
        "--side",
        side,
    ]);
}

fn assert_archive_unchanged(workspace: &Workspace, before: &(Vec<u8>, Vec<u8>)) {
    assert_eq!(&cli_archive_snapshot(workspace), before);
}

fn fails_unchanged(
    workspace: &Workspace,
    args: &[&str],
    error_kind: &str,
    before: &(Vec<u8>, Vec<u8>),
) {
    workspace.fails_with(args, error_kind);
    assert_archive_unchanged(workspace, before);
}

#[test]
fn split_cut_cli_dry_run_save_and_failure_preserve_archive_bytes() {
    let workspace = Workspace::new("split-cut-cli");
    workspace.init();
    ingest_cli(
        &workspace,
        "front.png",
        "cap_front",
        "front",
        &touching_sheet(600, 400, &[(100, 100, 250, 300), (250, 100, 430, 300)]),
    );
    for command in ["split", "pair"] {
        let (success, stdout, stderr) = tool(&[command, "--help"]);
        assert!(success, "{stderr}");
        for needle in [
            "x:NN|y:NN",
            "lowercase x/y and unsigned ASCII digits",
            "before the column/row",
        ] {
            assert!(stdout.contains(needle), "{stdout}");
        }
    }
    let (_, split_help, _) = tool(&["split", "--help"]);
    assert!(
        split_help.contains("Preview split regions only without committing records"),
        "{split_help}"
    );
    let before = cli_archive_snapshot(&workspace);
    for bad in ["X:250", "x:250.0", "x:+250", "x:", "z:250", "x:２５０"] {
        fails_unchanged(
            &workspace,
            &[
                "split",
                "--capture-id",
                "cap_front",
                "--cut",
                bad,
                "--dry-run",
            ],
            "invalid_arguments",
            &before,
        );
    }
    let dry = workspace.value(&[
        "split",
        "--capture-id",
        "cap_front",
        "--cut",
        "x:250",
        "--dry-run",
    ]);
    assert_eq!(dry["receipts"], json!([]));
    let regions = dry["regions"].as_array().expect("regions");
    assert_eq!(regions.len(), 2);
    assert!(
        regions
            .iter()
            .all(|region| region["from_cut"] == json!(true))
    );
    assert_archive_unchanged(&workspace, &before);
    let saved = workspace.value(&["split", "--capture-id", "cap_front", "--cut", "x:250"]);
    assert_eq!(saved["regions"], dry["regions"]);
    assert_eq!(saved["receipts"].as_array().expect("receipts").len(), 2);
    let after = cli_archive_snapshot(&workspace);
    assert_ne!(after, before);
    fails_unchanged(
        &workspace,
        &["split", "--capture-id", "cap_front", "--cut", "x:250"],
        "split_conflict_rejected",
        &after,
    );
    workspace.assert_ok();
}

#[test]
fn pair_back_cut_cli_pairs_both_halves_and_rejects_repeats_atomically() {
    let workspace = Workspace::new("pair-back-cut-cli");
    workspace.init();
    let rects = [(100, 100, 250, 300), (250, 100, 430, 300)];
    let front = touching_sheet(600, 400, &rects);
    ingest_cli(&workspace, "front.png", "cap_front", "front", &front);
    ingest_cli(&workspace, "back.png", "cap_back", "back", &front);
    workspace.value(&["split", "--capture-id", "cap_front", "--cut", "x:250"]);
    let before = cli_archive_snapshot(&workspace);
    let pair = |cut: &'static str| {
        [
            "pair",
            "--front",
            "cap_front",
            "--back",
            "cap_back",
            "--back-cut",
            cut,
        ]
    };
    fails_unchanged(&workspace, &pair("X:250"), "invalid_arguments", &before);
    fails_unchanged(&workspace, &pair("x:600"), "split_cut_rejected", &before);
    fails_unchanged(
        &workspace,
        &pair("x:400"),
        "pair_association_rejected",
        &before,
    );
    let paired = workspace.value(&pair("x:250"));
    let assignments = paired["assignments"].as_array().expect("assignments");
    assert_eq!(assignments.len(), 2);
    assert!(
        assignments
            .iter()
            .all(|assignment| assignment["status"] == json!("paired_auto"))
    );
    assert_eq!(paired["orphan_backs"], json!([]));
    let after = cli_archive_snapshot(&workspace);
    assert_ne!(after, before);
    fails_unchanged(
        &workspace,
        &pair("x:250"),
        "pair_association_rejected",
        &after,
    );
    fails_unchanged(
        &workspace,
        &["pair", "--front", "cap_front", "--back", "cap_back"],
        "pair_association_rejected",
        &after,
    );
    workspace.assert_ok();
}

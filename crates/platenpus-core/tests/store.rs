use platenpus_contracts::{DestinationKind, LogicalItemId, ReceiptStatus, Revision, Sha256Digest};
use platenpus_core::{
    ArchiveIssue, CoreError, IssueKind, LedgerRecord, append, entries, ingest_file, init,
    read_manifest, repair_manifest, status, verify,
};
use platenpus_fixtures::{WorkedBox, digest_of, ingest, sandbox};
use serde_json::Value;
use std::path::{Path, PathBuf};

fn rewrite_record(root: &Path, index: usize, transform: impl FnOnce(&mut Value)) {
    rewrite_ledger(root, |mut lines| {
        let mut value: Value = serde_json::from_str(&lines[index]).expect("record json");
        transform(&mut value["record"]);
        lines[index] = value.to_string();
        lines
    });
}

fn rewrite_ledger(root: &Path, transform: impl FnOnce(Vec<String>) -> Vec<String>) {
    let ledger = root.join("archive/ledger.jsonl");
    let text = std::fs::read_to_string(&ledger).expect("ledger");
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    lines = transform(lines);
    std::fs::write(&ledger, format!("{}\n", lines.join("\n"))).expect("write ledger");
}

fn kinds(report: &platenpus_core::VerificationReport) -> Vec<&IssueKind> {
    report.issues.iter().map(|issue| &issue.kind).collect()
}

fn archive_kinds(report: &platenpus_core::VerificationReport) -> Vec<&ArchiveIssue> {
    report.archive_issues.iter().collect()
}

#[test]
fn status_counts_every_contract() {
    let boxed = WorkedBox::seeded("status");
    let summary = status(&boxed.root).expect("status");
    assert_eq!(summary.capture_count, 2);
    assert_eq!(summary.logical_item_count, 3);
    assert_eq!(summary.preserved_blank_backs, 1);
    assert_eq!(summary.evaluation_runs, 1);
    assert_eq!(
        summary
            .logical_item_ids
            .iter()
            .map(|item| item.as_str())
            .collect::<Vec<_>>(),
        ["item_P1", "item_P2", "item_P3"]
    );
    assert_eq!(summary.geometry_revisions_by_item.len(), 3);
    assert_eq!(summary.assertions_by_state.values().sum::<usize>(), 6);
    assert_eq!(summary.export_receipts_by_status.values().sum::<usize>(), 2);
}

#[test]
fn worked_box_verifies_and_evaluation_run_round_trips() {
    let boxed = WorkedBox::seeded("verify-clean");
    let report = verify(&boxed.root).expect("verify");
    assert!(report.ok, "{report:?}");
    assert_eq!(report.records_checked, 16);
    assert_eq!(report.assets_checked, 2);
    assert_eq!(report.logical_items_checked, 3);
    assert!(report.issues.is_empty() && report.archive_issues.is_empty());
    let evaluation = entries(&boxed.root)
        .expect("entries")
        .into_iter()
        .find_map(|entry| match entry.parse().expect("parse") {
            LedgerRecord::Evaluation(record) => Some(*record),
            _ => None,
        })
        .expect("evaluation run");
    assert_eq!(evaluation.climb_name, platenpus_contracts::ClimbName::Crop);
    assert_eq!(evaluation.sample_unit, platenpus_contracts::SampleUnit::Bed);
    assert_eq!(
        evaluation.scores.per_stratum.as_ref().map(|map| map.len()),
        Some(1)
    );
}

#[test]
fn tampered_asset_fails_verification() {
    let boxed = WorkedBox::seeded("tamper-asset");
    let asset = boxed.raw(&boxed.back_sha);
    let mut bytes = std::fs::read(&asset).expect("read");
    bytes.push(1);
    std::fs::write(&asset, bytes).expect("write");
    let report = verify(&boxed.root).expect("verify");
    assert!(!report.ok);
    assert_eq!(kinds(&report).len(), 1);
    assert!(matches!(
        kinds(&report)[0],
        IssueKind::AssetHashMismatch { path, .. } if path.as_str() == platenpus_fixtures::asset_path(&boxed.back_sha)
    ));
}

#[test]
fn missing_asset_is_reported_apart_from_unreadable() {
    let boxed = WorkedBox::seeded("missing");
    std::fs::remove_file(boxed.raw(&boxed.front_sha)).expect("remove");
    let report = verify(&boxed.root).expect("verify");
    assert!(!report.ok);
    assert_eq!(kinds(&report).len(), 1);
    assert!(matches!(kinds(&report)[0], IssueKind::AssetMissing { .. }));
}

#[test]
fn unreadable_asset_path_is_distinct_from_missing() {
    let boxed = WorkedBox::seeded("unreadable");
    let asset = boxed.raw(&boxed.front_sha);
    std::fs::remove_file(&asset).expect("remove");
    std::fs::create_dir(&asset).expect("directory in place of asset");
    let report = verify(&boxed.root).expect("verify");
    assert!(!report.ok);
    assert!(
        report
            .issues
            .iter()
            .any(|issue| matches!(issue.kind, IssueKind::AssetUnreadable { .. }))
    );
    assert!(
        !report
            .issues
            .iter()
            .any(|issue| matches!(issue.kind, IssueKind::AssetMissing { .. }))
    );
}

#[test]
fn orphan_asset_written_outside_the_ledger_is_reported() {
    let boxed = WorkedBox::seeded("orphan-scan");
    let stray = boxed.root.join("archive/raw/decafbad.tif");
    std::fs::write(&stray, b"never referenced").expect("stray");
    let report = verify(&boxed.root).expect("verify");
    assert!(!report.ok);
    assert_eq!(kinds(&report).len(), 1);
    assert!(matches!(
        kinds(&report)[0],
        IssueKind::OrphanAsset { path } if path.as_str() == "raw/decafbad.tif"
    ));
}

#[test]
fn stale_manifest_temp_does_not_brick_later_writes() {
    let boxed = WorkedBox::seeded("stale-temp");
    std::fs::write(
        boxed.root.join("archive/.manifest.json.9999.0.tmp"),
        b"{partial",
    )
    .expect("stale temp");
    let receipt = ingest_file(
        &boxed.root,
        ingest(&boxed.root, "later.tif", b"later-bytes", "cap_later"),
    )
    .expect("ingest after stale temp");
    assert!(receipt.path.as_str().starts_with("raw/"));
    assert!(verify(&boxed.root).expect("verify").ok);
    assert_eq!(status(&boxed.root).expect("status").capture_count, 3);
}

#[test]
fn injected_unknown_field_breaks_the_chain() {
    let boxed = WorkedBox::seeded("inject");
    rewrite_ledger(&boxed.root, |mut lines| {
        let needle = "\"id\":\"geom_p1_rev1\"";
        lines[2] = lines[2].replacen(needle, &format!("\"note\":\"x\",{needle}"), 1);
        lines
    });
    let report = verify(&boxed.root).expect("verify");
    assert!(!report.ok);
    assert!(
        report
            .issues
            .iter()
            .any(|issue| matches!(issue.kind, IssueKind::ChainMismatch { .. }))
    );
}

#[test]
fn number_reformatting_inside_a_record_breaks_the_chain() {
    let boxed = WorkedBox::seeded("reformat");
    rewrite_ledger(&boxed.root, |mut lines| {
        lines[2] = lines[2].replacen("\"rotation_deg\":-0.15", "\"rotation_deg\":-0.150", 1);
        lines
    });
    let report = verify(&boxed.root).expect("verify");
    assert!(!report.ok);
    assert_eq!(kinds(&report).len(), 1);
    assert!(matches!(kinds(&report)[0], IssueKind::ChainMismatch { .. }));
}

#[test]
fn truncated_trailing_line_is_corrupt() {
    let boxed = WorkedBox::seeded("truncate");
    rewrite_ledger(&boxed.root, |mut lines| {
        if let Some(last) = lines.last_mut() {
            last.truncate(last.len() / 2);
        }
        lines
    });
    assert!(matches!(
        verify(&boxed.root),
        Err(CoreError::CorruptLedger { .. })
    ));
}

#[test]
fn swapped_ledger_lines_break_the_chain() {
    let boxed = WorkedBox::seeded("swap");
    rewrite_ledger(&boxed.root, |mut lines| {
        lines.swap(2, 3);
        lines
    });
    let report = verify(&boxed.root).expect("verify");
    assert!(!report.ok);
    assert!(
        report
            .issues
            .iter()
            .any(|issue| matches!(issue.kind, IssueKind::ChainMismatch { .. }))
    );
}

#[test]
fn malformed_capture_without_planes_never_panics() {
    let boxed = WorkedBox::seeded("no-planes");
    rewrite_record(&boxed.root, 0, |record| {
        record["channel_planes"] = Value::Array(Vec::new());
    });
    let report = verify(&boxed.root).expect("verify");
    assert!(!report.ok);
    assert!(report.issues.iter().any(|issue| matches!(
        issue.kind,
        IssueKind::InvalidContract(platenpus_contracts::ContractError::EmptyField(
            "channel_planes"
        ))
    )));
}

#[test]
fn duplicate_id_and_dangling_capture_are_reported() {
    let boxed = WorkedBox::seeded("references");
    let dangling = platenpus_fixtures::geometry("geom_p1_rev3", 3, "item_P1", &boxed.front_sha)
        .replace("cap_front_01", "cap_missing");
    append(
        &boxed.root,
        LedgerRecord::from_json(&dangling).expect("geometry"),
    )
    .expect("append dangling");
    append(
        &boxed.root,
        LedgerRecord::from_json(&platenpus_fixtures::geometry(
            "geom_p2_rev2",
            2,
            "item_P2",
            &boxed.front_sha,
        ))
        .expect("geometry"),
    )
    .expect("append duplicate id");
    let wrong_digest = Sha256Digest::from_hex(&"9".repeat(64)).expect("digest");
    append(
        &boxed.root,
        LedgerRecord::from_json(&platenpus_fixtures::geometry(
            "geom_p9_rev1",
            1,
            "item_P9",
            &wrong_digest,
        ))
        .expect("geometry"),
    )
    .expect("append wrong digest");
    let report = verify(&boxed.root).expect("verify");
    assert!(!report.ok);
    assert!(
        report
            .issues
            .iter()
            .any(|issue| matches!(issue.kind, IssueKind::DuplicateId))
    );
    assert!(report.issues.iter().any(|issue| matches!(
        issue.kind,
        IssueKind::DanglingCapture { ref capture_id } if capture_id.as_str() == "cap_missing"
    )));
    assert!(report.issues.iter().any(|issue| matches!(
        issue.kind,
        IssueKind::CaptureHashMismatch { ref capture_id, .. } if capture_id.as_str() == "cap_front_01"
    )));
}

#[test]
fn non_monotonic_revision_across_records_of_one_item_is_reported() {
    let boxed = WorkedBox::seeded("revisions");
    let displaced = platenpus_fixtures::geometry("geom_p1_rev0", 1, "item_P1", &boxed.front_sha)
        .replace("\"geom_p1_rev0\"", "\"geom_p1_same\"");
    append(
        &boxed.root,
        LedgerRecord::from_json(&displaced).expect("geometry"),
    )
    .expect("append");
    let report = verify(&boxed.root).expect("verify");
    assert!(!report.ok);
    assert!(
        report
            .issues
            .iter()
            .any(|issue| matches!(issue.kind, IssueKind::NonMonotonicRevision { .. }))
    );
}

#[test]
fn dangling_supersedes_is_reported() {
    let boxed = WorkedBox::seeded("supersedes");
    let assertion = platenpus_fixtures::assertion("asrt_p3_date", 2, "item_P3", Some(1));
    append(
        &boxed.root,
        LedgerRecord::from_json(&assertion).expect("assertion"),
    )
    .expect("append");
    let report = verify(&boxed.root).expect("verify");
    assert!(!report.ok);
    assert!(
        report
            .issues
            .iter()
            .any(|issue| matches!(issue.kind, IssueKind::DanglingSupersedes { previous: 1 }))
    );
}

#[test]
fn blank_back_status_without_detection_is_reported() {
    let boxed = WorkedBox::seeded("blank-back");
    let blank = platenpus_fixtures::geometry("geom_p3_rev2", 2, "item_P3", &boxed.front_sha)
        .replace("\"none_captured\"", "\"paired_blank\"");
    append(
        &boxed.root,
        LedgerRecord::from_json(&blank).expect("geometry"),
    )
    .expect("append");
    let report = verify(&boxed.root).expect("verify");
    assert!(
        report
            .issues
            .iter()
            .any(|issue| matches!(issue.kind, IssueKind::BlankBackNotRecorded))
    );
}

#[test]
fn duplicate_reconciled_export_is_reported() {
    let boxed = WorkedBox::seeded("duplicate-export");
    let duplicate = platenpus_fixtures::export(
        "exp_gp_p2_attempt2_dup",
        3,
        "item_P2",
        DestinationKind::GooglePhotos,
        ReceiptStatus::Reconciled,
    );
    append(&boxed.root, duplicate).expect("append");
    let report = verify(&boxed.root).expect("verify");
    assert!(!report.ok);
    assert!(report.issues.iter().any(|issue| matches!(
        issue.kind,
        IssueKind::DuplicateReconciledExport { ref attempt_id } if attempt_id == "batch_exp_duplicate"
    )));
}

#[test]
fn manifest_mismatch_is_reported_by_kind() {
    let boxed = WorkedBox::seeded("manifest-mismatch");
    let manifest = read_manifest(&boxed.root).expect("manifest");
    assert!(manifest.head_entry_sha256.is_some());
    let tampered = Sha256Digest::from_hex(&"8".repeat(64)).expect("digest");
    std::fs::write(
        boxed.manifest(),
        serde_json::json!({
            "format_version": 1,
            "head_entry_sha256": tampered,
            "record_count": manifest.record_count,
        })
        .to_string(),
    )
    .expect("write manifest");
    let report = verify(&boxed.root).expect("verify");
    assert!(!report.ok);
    assert_eq!(archive_kinds(&report).len(), 1);
    assert!(matches!(
        archive_kinds(&report)[0],
        ArchiveIssue::ManifestMismatch { .. }
    ));
}

#[test]
fn manifest_behind_ledger_is_repairable() {
    let boxed = WorkedBox::seeded("manifest-behind");
    let manifest = read_manifest(&boxed.root).expect("manifest");
    let first_head = entries(&boxed.root)
        .expect("entries")
        .first()
        .map(|entry| entry.entry_sha256.clone());
    std::fs::write(
        boxed.manifest(),
        serde_json::json!({
            "format_version": 1,
            "head_entry_sha256": first_head,
            "record_count": 1,
        })
        .to_string(),
    )
    .expect("write manifest");
    let report = verify(&boxed.root).expect("verify");
    assert!(!report.ok);
    assert_eq!(archive_kinds(&report).len(), 1);
    assert!(matches!(
        archive_kinds(&report)[0],
        ArchiveIssue::ManifestBehindLedger {
            manifest_seq: 1,
            ledger_seq: 16
        }
    ));
    let repaired = repair_manifest(&boxed.root).expect("repair");
    assert_eq!(repaired, manifest);
    assert_eq!(read_manifest(&boxed.root).expect("manifest"), manifest);
    assert!(verify(&boxed.root).expect("verify").ok);
}

#[test]
fn repair_manifest_rebuilds_a_deleted_manifest() {
    let boxed = WorkedBox::seeded("manifest-deleted");
    let manifest = read_manifest(&boxed.root).expect("manifest");
    std::fs::remove_file(boxed.manifest()).expect("remove manifest");
    assert!(matches!(
        verify(&boxed.root).expect("verify").archive_issues[0],
        ArchiveIssue::ManifestMissing
    ));
    assert_eq!(repair_manifest(&boxed.root).expect("repair"), manifest);
    assert!(verify(&boxed.root).expect("verify").ok);
}

#[test]
fn corrupt_manifest_is_unreadable_not_missing() {
    let boxed = WorkedBox::seeded("manifest-corrupt");
    std::fs::write(boxed.manifest(), b"{not json").expect("write");
    let report = verify(&boxed.root).expect("verify");
    assert!(!report.ok);
    assert_eq!(archive_kinds(&report).len(), 1);
    assert!(matches!(
        archive_kinds(&report)[0],
        ArchiveIssue::ManifestUnreadable { .. }
    ));
}

#[test]
fn unknown_manifest_fields_are_unreadable() {
    let boxed = WorkedBox::seeded("manifest-unknown");
    let manifest = read_manifest(&boxed.root).expect("manifest");
    std::fs::write(
        boxed.manifest(),
        serde_json::json!({
            "format_version": 1,
            "head_entry_sha256": manifest.head_entry_sha256,
            "record_count": manifest.record_count,
            "note": "x",
        })
        .to_string(),
    )
    .expect("write");
    let report = verify(&boxed.root).expect("verify");
    assert!(!report.ok);
    assert!(matches!(
        archive_kinds(&report)[0],
        ArchiveIssue::ManifestUnreadable { .. }
    ));
}

#[test]
fn unsupported_manifest_version_is_reported() {
    let boxed = WorkedBox::seeded("manifest-version");
    let manifest = read_manifest(&boxed.root).expect("manifest");
    std::fs::write(
        boxed.manifest(),
        serde_json::json!({
            "format_version": 2,
            "head_entry_sha256": manifest.head_entry_sha256,
            "record_count": manifest.record_count,
        })
        .to_string(),
    )
    .expect("write");
    let report = verify(&boxed.root).expect("verify");
    assert!(!report.ok);
    assert_eq!(archive_kinds(&report).len(), 1);
    assert!(matches!(
        archive_kinds(&report)[0],
        ArchiveIssue::ManifestVersionUnsupported {
            found: 2,
            expected: 1
        }
    ));
}

#[test]
fn missing_manifest_is_reported() {
    let boxed = WorkedBox::seeded("manifest-missing-file");
    std::fs::remove_file(boxed.manifest()).expect("remove");
    let report = verify(&boxed.root).expect("verify");
    assert!(!report.ok);
    assert_eq!(archive_kinds(&report).len(), 1);
    assert!(matches!(
        archive_kinds(&report)[0],
        ArchiveIssue::ManifestMissing
    ));
}

#[test]
fn init_refuses_to_overwrite_an_existing_ledger() {
    let root = sandbox("init-ledger");
    std::fs::create_dir_all(root.join("archive/raw")).expect("archive");
    std::fs::write(root.join("archive/ledger.jsonl"), b"{\"sealed\":true}\n").expect("ledger");
    assert!(matches!(init(&root), Err(CoreError::AlreadyInitialized(_))));
    assert_eq!(
        std::fs::read_to_string(root.join("archive/ledger.jsonl")).expect("ledger"),
        "{\"sealed\":true}\n"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn init_refuses_a_dirty_archive() {
    let root = sandbox("init-dirty");
    std::fs::create_dir_all(root.join("archive/raw")).expect("archive");
    assert!(matches!(init(&root), Err(CoreError::DirtyArchive(_))));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn uninitialized_roots_fail_fast() {
    let root = sandbox("init-empty");
    assert!(matches!(status(&root), Err(CoreError::NotInitialized(_))));
    assert!(matches!(verify(&root), Err(CoreError::NotInitialized(_))));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn ingest_is_content_addressed_and_rejects_duplicate_ids() {
    let boxed = WorkedBox::seeded("ingest");
    let first = ingest_file(
        &boxed.root,
        ingest(&boxed.root, "scan.tif", b"abc", "cap_ingest_01"),
    )
    .expect("ingest");
    assert_eq!(
        first.sha256.as_str(),
        "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        first.path.as_str(),
        "raw/ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad.tif"
    );
    let twin = ingest_file(
        &boxed.root,
        ingest(&boxed.root, "scan.tif", b"different bytes", "cap_ingest_02"),
    )
    .expect("second ingest");
    assert_ne!(twin.path, first.path);
    assert_eq!(twin.original_filename, first.original_filename);
    assert!(matches!(
        ingest_file(
            &boxed.root,
            ingest(&boxed.root, "other.tif", b"abc", "cap_ingest_01")
        ),
        Err(CoreError::DuplicateCaptureId(_))
    ));
    assert!(verify(&boxed.root).expect("verify").ok);
}

#[test]
fn identical_bytes_under_a_new_capture_id_are_deduplicated() {
    let boxed = WorkedBox::seeded("dedup");
    let first = ingest_file(
        &boxed.root,
        ingest(
            &boxed.root,
            "dedupe.tif",
            b"identical-payload",
            "cap_dedup_01",
        ),
    )
    .expect("first");
    let second = ingest_file(
        &boxed.root,
        ingest(
            &boxed.root,
            "dedupe.tif",
            b"identical-payload",
            "cap_dedup_02",
        ),
    )
    .expect("second");
    assert_eq!(first.path, second.path);
    assert_eq!(
        std::fs::read_dir(boxed.root.join("archive/raw"))
            .expect("raw")
            .count(),
        3
    );
    assert!(verify(&boxed.root).expect("verify").ok);
    assert_eq!(status(&boxed.root).expect("status").capture_count, 4);
}

#[test]
fn corrupt_existing_asset_bytes_are_refused() {
    let boxed = WorkedBox::seeded("corrupt");
    let digest = digest_of(b"payload");
    let asset = boxed
        .root
        .join("archive")
        .join(platenpus_fixtures::asset_path(&digest));
    std::fs::write(&asset, b"tampered-bytes").expect("tamper");
    assert!(matches!(
        ingest_file(
            &boxed.root,
            ingest(&boxed.root, "payload.tif", b"payload", "cap_corrupt")
        ),
        Err(CoreError::CorruptAsset(_))
    ));
    assert!(!verify(&boxed.root).expect("verify").ok);
}

#[test]
fn failed_ingest_never_leaves_an_orphan_asset() {
    let boxed = WorkedBox::seeded("orphan-fail");
    let missing = ingest(&boxed.root, "gone.tif", b"payload", "cap_ingest_missing");
    std::fs::remove_file(&missing.source_path).expect("remove source");
    assert!(ingest_file(&boxed.root, missing).is_err());
    assert_eq!(
        std::fs::read_dir(boxed.root.join("archive/raw"))
            .expect("raw")
            .count(),
        2
    );
    assert!(verify(&boxed.root).expect("verify").ok);
}

#[test]
fn concurrent_ingests_keep_the_chain_sound() {
    let boxed = WorkedBox::seeded("concurrent");
    let root: PathBuf = boxed.root.clone();
    let handles: Vec<_> = (0..6)
        .map(|index| {
            let root = root.clone();
            let bytes = format!("concurrent-payload-{index}").into_bytes();
            std::thread::spawn(move || {
                ingest_file(
                    &root,
                    ingest(
                        &root,
                        &format!("scan-{index}.tif"),
                        &bytes,
                        &format!("cap_conc_{index}"),
                    ),
                )
            })
        })
        .collect();
    for handle in handles {
        handle.join().expect("join").expect("concurrent ingest");
    }
    let report = verify(&boxed.root).expect("verify");
    assert!(report.ok, "{report:?}");
    assert_eq!(status(&boxed.root).expect("status").capture_count, 8);
    assert_eq!(
        std::fs::read_dir(boxed.root.join("archive/raw"))
            .expect("raw")
            .count(),
        8
    );
}

#[test]
fn revisions_are_typed_and_strict() {
    assert_eq!(
        Revision::new(0),
        Err(platenpus_contracts::ContractError::InvalidRevision)
    );
    assert_eq!(
        LogicalItemId::new("item_P1").map(|item| item.as_str().to_owned()),
        Ok("item_P1".to_owned())
    );
}

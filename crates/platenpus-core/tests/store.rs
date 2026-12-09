use platenpus_contracts::{DestinationKind, ReceiptStatus, Sha256Digest};
use platenpus_core::{
    ArchiveIssue, ArchiveManifest, CoreError, IssueKind, LedgerEntry, LedgerRecord, LedgerRepair,
    append, entries, ingest_file, init, repair_manifest, status, verify,
};
use platenpus_fixtures::{WorkedBox, captured, digest_of, ingest, sandbox};
use std::path::Path;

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

fn stored_manifest(root: &Path) -> ArchiveManifest {
    serde_json::from_slice(&std::fs::read(root.join("archive/manifest.json")).expect("manifest"))
        .expect("manifest json")
}

fn derived_manifest(root: &Path) -> ArchiveManifest {
    let hashes: Vec<Sha256Digest> = entries(root)
        .expect("entries")
        .iter()
        .map(|entry| entry.entry_sha256().clone())
        .collect();
    ArchiveManifest::from_hashes(&hashes)
}

fn archive_kinds(report: &platenpus_core::VerificationReport) -> Vec<&ArchiveIssue> {
    report.archive_issues.iter().collect()
}

fn append_raw_line(root: &Path, entry: &LedgerEntry) {
    rewrite_ledger(root, |mut lines| {
        lines.push(serde_json::to_string(entry).expect("entry"));
        lines
    });
    let text = std::fs::read_to_string(root.join("archive/ledger.jsonl")).expect("ledger");
    let count = text.lines().count();
    let head = serde_json::from_str::<serde_json::Value>(text.lines().last().expect("tail"))
        .expect("entry json")["entry_sha256"]
        .clone();
    std::fs::write(
        root.join("archive/manifest.json"),
        serde_json::json!({
            "format_version": 1,
            "head_entry_sha256": head,
            "record_count": count,
        })
        .to_string(),
    )
    .expect("manifest");
}

fn seal_malformed(root: &Path, text: &str) {
    let previous = entries(root)
        .expect("entries")
        .last()
        .map(|e| e.entry_sha256().clone());
    let record = LedgerRecord::from_json(text).expect("record");
    let entry = LedgerEntry::seal(previous, record).expect("seal");
    append_raw_line(root, &entry);
}

fn write_manifest(root: &Path, format_version: u32, head: Option<&Sha256Digest>, count: usize) {
    std::fs::write(
        root.join("archive/manifest.json"),
        serde_json::json!({
            "format_version": format_version,
            "head_entry_sha256": head,
            "record_count": count,
        })
        .to_string(),
    )
    .expect("manifest");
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
    let revisions = |values: &[u32]| {
        values
            .iter()
            .map(|value| platenpus_contracts::Revision::new(*value).expect("revision"))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        summary.geometry_revisions_by_item,
        std::collections::BTreeMap::from([
            (
                platenpus_contracts::LogicalItemId::new("item_P1").expect("item"),
                revisions(&[1])
            ),
            (
                platenpus_contracts::LogicalItemId::new("item_P2").expect("item"),
                revisions(&[1, 2])
            ),
            (
                platenpus_contracts::LogicalItemId::new("item_P3").expect("item"),
                revisions(&[1])
            ),
        ])
    );
    assert_eq!(
        summary.assertions_by_state,
        std::collections::BTreeMap::from([
            (platenpus_contracts::AssertionState::Confirmed, 3),
            (platenpus_contracts::AssertionState::Suggested, 1),
        ])
    );
    assert_eq!(
        summary.export_receipts_by_status,
        std::collections::BTreeMap::from([(ReceiptStatus::Reconciled, 1)])
    );
}

#[test]
fn status_reports_only_current_head_state() {
    let boxed = WorkedBox::seeded("head-only");
    let unpair = platenpus_fixtures::geometry("geom_p3_rev2", 2, "item_P3", &boxed.front_sha)
        .replace("\"paired_blank\"", "\"paired_confirmed\"")
        .replace(
            "\"blank_back_detected\":true",
            "\"blank_back_detected\":false",
        );
    append(
        &boxed.root,
        LedgerRecord::from_json(&unpair).expect("geometry"),
    )
    .expect("append unpaired revision");
    let summary = status(&boxed.root).expect("status");
    assert_eq!(summary.preserved_blank_backs, 0);
    assert!(verify(&boxed.root, None).expect("verify").ok);
}

#[test]
fn worked_box_verifies_and_evaluation_run_round_trips() {
    let boxed = WorkedBox::seeded("verify-clean");
    let report = verify(&boxed.root, None).expect("verify");
    assert!(report.ok, "{report:?}");
    assert_eq!(report.records_checked, 17);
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
    let report = verify(&boxed.root, None).expect("verify");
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
    let report = verify(&boxed.root, None).expect("verify");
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
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert!(
        report
            .issues
            .iter()
            .any(|issue| matches!(issue.kind, IssueKind::AssetNotRegularFile { .. }))
    );
    assert!(
        !report
            .issues
            .iter()
            .any(|issue| matches!(issue.kind, IssueKind::AssetMissing { .. }))
    );
}

#[cfg(unix)]
#[test]
fn an_unreadable_regular_asset_is_reported_as_unreadable() {
    let boxed = WorkedBox::seeded("asset-unreadable");
    let asset = boxed.raw(&boxed.front_sha);
    set_mode(&asset, 0o000);
    let report = verify(&boxed.root, None).expect("verify");
    set_mode(&asset, 0o444);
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
            .any(|issue| matches!(issue.kind, IssueKind::AssetNotRegularFile { .. }))
    );
}

#[test]
fn orphan_asset_written_outside_the_ledger_is_reported() {
    let boxed = WorkedBox::seeded("orphan-scan");
    std::fs::write(
        boxed.root.join("archive/raw/decafbad.tif"),
        b"never referenced",
    )
    .expect("stray");
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert_eq!(archive_kinds(&report).len(), 1);
    assert!(matches!(
        archive_kinds(&report)[0],
        ArchiveIssue::OrphanAsset { path } if path.as_str() == "raw/decafbad.tif"
    ));
    assert!(report.issues.is_empty());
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
    assert!(
        captured(&receipt).channel_planes[0]
            .path
            .as_str()
            .starts_with("raw/")
    );
    assert_eq!(status(&boxed.root).expect("status").capture_count, 3);
    let report = verify(&boxed.root, None).expect("verify");
    assert_eq!(
        archive_kinds(&report),
        [&ArchiveIssue::OrphanAsset {
            path: platenpus_contracts::RelativeAssetPath::new(".manifest.json.9999.0.tmp")
                .expect("path"),
        }]
    );
    let repaired = repair_manifest(&boxed.root, None).expect("repair");
    assert_eq!(repaired.quarantined_assets.len(), 1);
    assert!(verify(&boxed.root, None).expect("verify").ok);
}

#[test]
fn injected_unknown_field_breaks_the_chain() {
    let boxed = WorkedBox::seeded("inject");
    rewrite_ledger(&boxed.root, |mut lines| {
        let needle = "\"id\":\"geom_p1_rev1\"";
        lines[2] = lines[2].replacen(needle, &format!("\"note\":\"x\",{needle}"), 1);
        lines
    });
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert_eq!(
        report.archive_issues,
        [
            ArchiveIssue::ChainMismatch { line: 3 },
            ArchiveIssue::UnparseableEntry { line: 3 },
        ]
    );
    assert_eq!(
        report.issues,
        [platenpus_core::VerificationIssue::new(
            platenpus_contracts::RecordId::new("ren_p1_rev1").expect("id"),
            IssueKind::DanglingGeometryRevision {
                revision: platenpus_contracts::Revision::new(1).expect("revision"),
            },
        )]
    );
}

#[test]
fn number_reformatting_inside_a_record_breaks_the_chain() {
    let boxed = WorkedBox::seeded("reformat");
    rewrite_ledger(&boxed.root, |mut lines| {
        lines[2] = lines[2].replacen("\"rotation_deg\":-0.15", "\"rotation_deg\":-0.150", 1);
        lines
    });
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert_eq!(archive_kinds(&report).len(), 1);
    assert!(matches!(
        archive_kinds(&report)[0],
        ArchiveIssue::ChainMismatch { line: 3 }
    ));
    assert!(report.issues.is_empty());
}

#[test]
fn post_unparseable_self_hash_tamper_is_caught() {
    let boxed = WorkedBox::seeded("tamper-after-unparseable");
    rewrite_ledger(&boxed.root, |mut lines| {
        lines[2] = "{\"not\":\"a ledger entry\"}".to_owned();
        let needle = "\"rotation_deg\":-14.0";
        lines[3] = lines[3].replacen(needle, "\"rotation_deg\":-13.0", 1);
        lines
    });
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert!(
        report
            .archive_issues
            .contains(&ArchiveIssue::UnparseableEntry { line: 3 }),
        "{report:?}"
    );
    assert!(
        report
            .archive_issues
            .contains(&ArchiveIssue::ChainMismatch { line: 4 }),
        "{report:?}"
    );
}

#[test]
fn torn_ledger_tail_is_detected_and_repaired() {
    let boxed = WorkedBox::seeded("torn-tail");
    let before = std::fs::read(boxed.root.join("archive/ledger.jsonl")).expect("ledger");
    let torn = b"{\"prev_entry_sha256\":null,\"entry_sha256\":\"sha256:";
    let byte_offset = before.len() as u64;
    let mut text = before.clone();
    text.extend_from_slice(torn);
    std::fs::write(boxed.root.join("archive/ledger.jsonl"), &text).expect("torn");
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert_eq!(
        archive_kinds(&report),
        [&ArchiveIssue::TornLedgerTail {
            line: 18,
            byte_offset,
        }]
    );
    assert!(report.issues.is_empty());
    assert_eq!(report.records_checked, 17);
    let repaired = repair_manifest(&boxed.root, None).expect("repair");
    let quarantined = boxed
        .root
        .join("archive/quarantine")
        .join(format!("ledger-tail-{byte_offset}.bin"));
    assert_eq!(std::fs::read(&quarantined).expect("quarantined tail"), torn);
    assert_eq!(
        repaired.ledger_action,
        LedgerRepair::Truncated {
            byte_offset,
            bytes: torn.len() as u64,
            quarantined_path: platenpus_contracts::RelativeAssetPath::new(format!(
                "quarantine/ledger-tail-{byte_offset}.bin"
            ))
            .expect("relative path"),
        }
    );
    assert_eq!(
        std::fs::read(boxed.root.join("archive/ledger.jsonl")).expect("ledger"),
        before
    );
    let report = verify(&boxed.root, None).expect("verify");
    assert!(report.ok, "{report:?}");
    assert_eq!(report.records_checked, 17);
    assert_eq!(status(&boxed.root).expect("status").capture_count, 2);
}

#[test]
fn zeroed_terminated_line_beyond_the_manifest_head_is_a_torn_tail() {
    let boxed = WorkedBox::seeded("zeroed-pages");
    let ledger = boxed.root.join("archive/ledger.jsonl");
    let mut text = std::fs::read(&ledger).expect("ledger");
    let offset = text.len() as u64;
    text.extend_from_slice(&[0u8; 64]);
    text.push(b'\n');
    std::fs::write(&ledger, &text).expect("zeroed tail");
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert_eq!(
        archive_kinds(&report),
        [&ArchiveIssue::TornLedgerTail {
            line: 18,
            byte_offset: offset,
        }]
    );
    assert!(report.issues.is_empty());
    assert_eq!(report.records_checked, 17);
    let repaired = repair_manifest(&boxed.root, None).expect("repair");
    assert!(matches!(
        repaired.ledger_action,
        LedgerRepair::Truncated { byte_offset, bytes, .. }
            if byte_offset == offset && bytes == 65
    ));
    assert_eq!(
        std::fs::read(&ledger).expect("ledger"),
        &text[..offset as usize]
    );
    assert!(verify(&boxed.root, None).expect("verify").ok);
}

#[test]
fn tampered_terminated_entry_beyond_the_manifest_head_is_a_chain_mismatch() {
    let boxed = WorkedBox::seeded("unlinked-tail");
    let ledger = boxed.root.join("archive/ledger.jsonl");
    let before = std::fs::read(&ledger).expect("ledger");
    let record = platenpus_fixtures::geometry("geom_tail_rev1", 1, "item_tail", &boxed.front_sha);
    let sealed = LedgerEntry::seal(
        entries(&boxed.root)
            .expect("entries")
            .last()
            .map(|entry| entry.entry_sha256().clone()),
        LedgerRecord::from_json(&record).expect("record"),
    )
    .expect("seal");
    let forged = serde_json::to_value(&sealed)
        .expect("entry json")
        .to_string()
        .replace(
            sealed.entry_sha256().as_str(),
            &format!("sha256:{}", "a".repeat(64)),
        );
    let mut tail = forged.into_bytes();
    tail.push(b'\n');
    let mut text = before.clone();
    text.extend_from_slice(&tail);
    std::fs::write(&ledger, &text).expect("append tail");

    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert!(
        report
            .archive_issues
            .contains(&ArchiveIssue::ChainMismatch { line: 18 }),
        "{report:?}"
    );
    assert!(
        !report
            .archive_issues
            .iter()
            .any(|issue| matches!(issue, ArchiveIssue::TornLedgerTail { .. })),
        "a terminated entry must never be truncatable: {report:?}"
    );
    assert_eq!(report.records_checked, 18);

    assert!(matches!(
        repair_manifest(&boxed.root, None),
        Err(CoreError::Archive(ArchiveIssue::ChainMismatch { line: 18 }))
    ));
    assert_eq!(std::fs::read(&ledger).expect("ledger"), text);
}

#[test]
fn repair_refuses_a_torn_tail_when_the_manifest_is_unsupported() {
    let boxed = WorkedBox::seeded("torn-future");
    let ledger = boxed.root.join("archive/ledger.jsonl");
    let mut text = std::fs::read(&ledger).expect("ledger");
    text.extend_from_slice(b"{\"torn\":true");
    std::fs::write(&ledger, &text).expect("torn");
    let manifest = stored_manifest(&boxed.root);
    write_manifest(
        &boxed.root,
        2,
        manifest.head_entry_sha256.as_ref(),
        manifest.record_count,
    );
    assert!(matches!(
        repair_manifest(&boxed.root, None),
        Err(CoreError::Archive(
            ArchiveIssue::ManifestVersionUnsupported {
                found: 2,
                expected: 1
            }
        ))
    ));
    assert_eq!(std::fs::read(&ledger).expect("ledger"), text);
}

#[test]
fn repair_refuses_a_torn_tail_when_the_manifest_mismatches() {
    let boxed = WorkedBox::seeded("torn-mismatch");
    let ledger = boxed.root.join("archive/ledger.jsonl");
    let mut text = std::fs::read(&ledger).expect("ledger");
    text.extend_from_slice(b"{\"torn\":true");
    std::fs::write(&ledger, &text).expect("torn");
    let tampered = Sha256Digest::from_hex(&"7".repeat(64)).expect("digest");
    write_manifest(&boxed.root, 1, Some(&tampered), 17);
    assert!(matches!(
        repair_manifest(&boxed.root, None),
        Err(CoreError::Archive(ArchiveIssue::ManifestMismatch { .. }))
    ));
    assert_eq!(std::fs::read(&ledger).expect("ledger"), text);
}

#[test]
fn torn_ledger_tail_fails_writes_and_status_fast() {
    let boxed = WorkedBox::seeded("torn-writes");
    let mut text =
        std::fs::read_to_string(boxed.root.join("archive/ledger.jsonl")).expect("ledger");
    text.push_str("{\"torn\":true");
    std::fs::write(boxed.root.join("archive/ledger.jsonl"), text).expect("torn");
    assert!(matches!(
        status(&boxed.root),
        Err(CoreError::Archive(ArchiveIssue::TornLedgerTail {
            line: 18,
            ..
        }))
    ));
    assert!(matches!(
        entries(&boxed.root),
        Err(CoreError::Archive(ArchiveIssue::TornLedgerTail {
            line: 18,
            ..
        }))
    ));
    let geometry = platenpus_fixtures::geometry("geom_torn_rev1", 1, "item_torn", &boxed.front_sha);
    assert!(matches!(
        append(
            &boxed.root,
            LedgerRecord::from_json(&geometry).expect("geometry")
        ),
        Err(CoreError::Archive(ArchiveIssue::TornLedgerTail { .. }))
    ));
}

#[test]
fn unterminated_valid_final_line_fails_fast_and_is_terminated_by_repair() {
    let boxed = WorkedBox::seeded("unterminated");
    let ledger = boxed.root.join("archive/ledger.jsonl");
    let text = std::fs::read_to_string(&ledger).expect("ledger");
    let stripped = text.trim_end_matches('\n');
    std::fs::write(&ledger, stripped).expect("strip newline");
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert_eq!(
        archive_kinds(&report),
        [&ArchiveIssue::UnterminatedLedgerTail { line: 17 }]
    );
    assert!(matches!(
        status(&boxed.root),
        Err(CoreError::Archive(ArchiveIssue::UnterminatedLedgerTail {
            line: 17,
        }))
    ));
    assert!(matches!(
        entries(&boxed.root),
        Err(CoreError::Archive(ArchiveIssue::UnterminatedLedgerTail {
            line: 17,
        }))
    ));
    let repaired = repair_manifest(&boxed.root, None).expect("repair");
    assert_eq!(repaired.ledger_action, LedgerRepair::Terminated);
    assert!(
        std::fs::read_to_string(&ledger)
            .expect("ledger")
            .ends_with('\n')
    );
    assert_eq!(status(&boxed.root).expect("status").capture_count, 2);
    assert_eq!(entries(&boxed.root).expect("entries").len(), 17);
}

#[test]
fn swapped_ledger_lines_break_the_chain() {
    let boxed = WorkedBox::seeded("swap");
    rewrite_ledger(&boxed.root, |mut lines| {
        lines.swap(2, 3);
        lines
    });
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert_eq!(
        archive_kinds(&report),
        [
            &ArchiveIssue::ChainMismatch { line: 3 },
            &ArchiveIssue::ChainMismatch { line: 4 },
            &ArchiveIssue::ChainMismatch { line: 5 },
        ]
    );
    assert!(report.issues.is_empty());
}

#[test]
fn validly_chained_invalid_contract_is_not_a_chain_mismatch() {
    let boxed = WorkedBox::seeded("invalid-contract");
    let sealed = entries(&boxed.root).expect("entries");
    let previous = sealed.last().expect("tail").entry_sha256().clone();
    let text = serde_json::json!({
        "schema_version": "capture.v1",
        "id": "cap_empty_planes",
        "revision": 1,
        "producer_version": "platenpus-cli/0.1.0",
        "batch_id": "box_demo_003",
        "physical_side": "front",
        "pass_index": 1,
        "acquisition_kind": "file_ingest",
        "device": null,
        "backend": null,
        "requested_settings": null,
        "actual_settings": null,
        "dimensions_px": null,
        "effective_bit_depth": null,
        "container_bit_depth": null,
        "transfer_function": null,
        "icc_profile_ref": null,
        "black_level_ref": null,
        "white_level_ref": null,
        "channel_planes": [],
        "completion_state": "completed",
        "captured_at_utc": "2026-12-08T10:01:12Z"
    })
    .to_string();
    let record = LedgerRecord::from_json(&text).expect("record");
    assert_eq!(
        record.validate(),
        Err(platenpus_contracts::ContractError::EmptyField(
            "channel_planes"
        ))
    );
    let entry = LedgerEntry::seal(Some(previous), record).expect("seal");
    append_raw_line(&boxed.root, &entry);
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert!(!report.archive_issues.iter().any(|issue| matches!(
        issue,
        ArchiveIssue::ChainMismatch { .. } | ArchiveIssue::UnparseableEntry { .. }
    )));
    assert!(report.issues.iter().any(|issue| matches!(
        issue.kind,
        IssueKind::InvalidContract(platenpus_contracts::ContractError::EmptyField(
            "channel_planes"
        ))
    )));
}

#[test]
fn append_rejects_duplicate_ids_and_dangling_captures_before_writing() {
    let boxed = WorkedBox::seeded("append-guard");
    let duplicate = platenpus_fixtures::geometry("geom_p2_rev2", 2, "item_P2", &boxed.front_sha);
    assert!(matches!(
        append(
            &boxed.root,
            LedgerRecord::from_json(&duplicate).expect("geometry")
        ),
        Err(CoreError::Invariant(IssueKind::DuplicateId))
    ));
    let dangling = platenpus_fixtures::geometry("geom_p1_rev3", 3, "item_P1", &boxed.front_sha)
        .replace("cap_front_01", "cap_missing");
    assert!(matches!(
        append(
            &boxed.root,
            LedgerRecord::from_json(&dangling).expect("geometry")
        ),
        Err(CoreError::Invariant(IssueKind::DanglingCapture { .. }))
    ));
    let wrong_digest = Sha256Digest::from_hex(&"9".repeat(64)).expect("digest");
    let mismatch = platenpus_fixtures::geometry("geom_p9_rev1", 1, "item_P9", &wrong_digest);
    assert!(matches!(
        append(
            &boxed.root,
            LedgerRecord::from_json(&mismatch).expect("geometry")
        ),
        Err(CoreError::Invariant(IssueKind::CaptureHashMismatch { .. }))
    ));
    assert_eq!(entries(&boxed.root).expect("entries").len(), 17);
    assert!(verify(&boxed.root, None).expect("verify").ok);
}

#[test]
fn append_rejects_non_monotonic_revision_before_writing() {
    let boxed = WorkedBox::seeded("append-revision");
    let displaced = platenpus_fixtures::geometry("geom_p1_rev0", 1, "item_P1", &boxed.front_sha);
    assert!(matches!(
        append(
            &boxed.root,
            LedgerRecord::from_json(&displaced).expect("geometry")
        ),
        Err(CoreError::Invariant(IssueKind::NonMonotonicRevision { .. }))
    ));
    assert_eq!(entries(&boxed.root).expect("entries").len(), 17);
    assert!(verify(&boxed.root, None).expect("verify").ok);
}

#[test]
fn append_rejects_dangling_supersedes_before_writing() {
    let boxed = WorkedBox::seeded("append-supersedes");
    let assertion = platenpus_fixtures::assertion("asrt_p3_date", 2, "item_P3", Some(1));
    assert!(matches!(
        append(
            &boxed.root,
            LedgerRecord::from_json(&assertion).expect("assertion")
        ),
        Err(CoreError::Invariant(IssueKind::DanglingSupersedes {
            previous
        })) if previous.get() == 1
    ));
    assert_eq!(entries(&boxed.root).expect("entries").len(), 17);
    assert!(verify(&boxed.root, None).expect("verify").ok);
}

#[test]
fn append_rejects_duplicate_reconciled_export_before_writing() {
    let boxed = WorkedBox::seeded("append-export");
    let duplicate = platenpus_fixtures::export(
        "exp_gp_p2_attempt2_dup",
        3,
        "item_P2",
        DestinationKind::GooglePhotos,
        ReceiptStatus::Reconciled,
    );
    assert!(matches!(
        append(&boxed.root, duplicate),
        Err(CoreError::Invariant(
            IssueKind::DuplicateSettledExport { .. }
        ))
    ));
    assert_eq!(entries(&boxed.root).expect("entries").len(), 17);
    assert!(verify(&boxed.root, None).expect("verify").ok);
}

#[test]
fn duplicate_id_and_dangling_capture_are_reported() {
    let boxed = WorkedBox::seeded("references");
    let dangling = platenpus_fixtures::geometry("geom_p1_rev3", 3, "item_P1", &boxed.front_sha)
        .replace("cap_front_01", "cap_missing");
    seal_malformed(&boxed.root, &dangling);
    seal_malformed(
        &boxed.root,
        &platenpus_fixtures::geometry("geom_p2_rev2", 2, "item_P2", &boxed.front_sha),
    );
    let wrong_digest = Sha256Digest::from_hex(&"9".repeat(64)).expect("digest");
    seal_malformed(
        &boxed.root,
        &platenpus_fixtures::geometry("geom_p9_rev1", 1, "item_P9", &wrong_digest),
    );
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert_eq!(
        report.issues,
        [
            platenpus_core::VerificationIssue::new(
                platenpus_contracts::RecordId::new("geom_p1_rev3").expect("id"),
                IssueKind::DanglingCapture {
                    capture_id: platenpus_contracts::RecordId::new("cap_missing").expect("id"),
                },
            ),
            platenpus_core::VerificationIssue::new(
                platenpus_contracts::RecordId::new("geom_p2_rev2").expect("id"),
                IssueKind::DuplicateId,
            ),
            platenpus_core::VerificationIssue::new(
                platenpus_contracts::RecordId::new("geom_p2_rev2").expect("id"),
                IssueKind::NonMonotonicRevision {
                    revisions: [1u32, 2, 2]
                        .into_iter()
                        .map(|value| platenpus_contracts::Revision::new(value).expect("revision"))
                        .collect(),
                },
            ),
            platenpus_core::VerificationIssue::new(
                platenpus_contracts::RecordId::new("geom_p9_rev1").expect("id"),
                IssueKind::CaptureHashMismatch {
                    capture_id: platenpus_contracts::RecordId::new("cap_front_01").expect("id"),
                    found: wrong_digest,
                },
            ),
        ]
    );
}

#[test]
fn non_monotonic_revision_across_records_of_one_item_is_reported() {
    let boxed = WorkedBox::seeded("revisions");
    seal_malformed(
        &boxed.root,
        &platenpus_fixtures::geometry("geom_p1_rev0", 1, "item_P1", &boxed.front_sha),
    );
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert!(
        report
            .issues
            .iter()
            .any(|issue| matches!(issue.kind, IssueKind::NonMonotonicRevision { .. }))
    );
}

#[test]
fn multiple_faces_on_one_photo_do_not_collide_on_revision() {
    let boxed = WorkedBox::seeded("multi-face");
    for (record_id, key, person, box_px) in [
        (
            "asrt_p2_face_b",
            "face_b",
            "person_b",
            [100.0, 100.0, 200.0, 200.0],
        ),
        (
            "asrt_p2_face_c",
            "face_c",
            "person_c",
            [900.0, 700.0, 1200.0, 1100.0],
        ),
    ] {
        let text = platenpus_fixtures::person_assertion(
            record_id, 1, "item_P2", key, person, box_px, None,
        );
        append(
            &boxed.root,
            LedgerRecord::from_json(&text).expect("assertion"),
        )
        .expect("append face");
    }
    let report = verify(&boxed.root, None).expect("verify");
    assert!(report.ok, "{report:?}");
}

#[test]
fn adjusted_face_box_keeps_the_faces_supersede_lineage() {
    let boxed = WorkedBox::seeded("face-revision");
    let first = platenpus_fixtures::person_assertion(
        "asrt_p2_face_mehmet_rev1",
        1,
        "item_P2",
        "face_mehmet",
        "person_mehmet",
        [980.0, 740.0, 1340.0, 1180.0],
        None,
    );
    let adjusted = platenpus_fixtures::person_assertion(
        "asrt_p2_face_mehmet_rev2",
        2,
        "item_P2",
        "face_mehmet",
        "person_mehmet",
        [990.0, 745.0, 1350.0, 1185.0],
        Some(1),
    );
    for text in [first, adjusted] {
        append(
            &boxed.root,
            LedgerRecord::from_json(&text).expect("assertion"),
        )
        .expect("append face revision");
    }
    let report = verify(&boxed.root, None).expect("verify");
    assert!(report.ok, "{report:?}");
}

#[test]
fn dangling_supersedes_is_reported() {
    let boxed = WorkedBox::seeded("supersedes");
    seal_malformed(
        &boxed.root,
        &platenpus_fixtures::assertion("asrt_p3_date", 2, "item_P3", Some(1)),
    );
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert_eq!(
        report.issues,
        [platenpus_core::VerificationIssue::new(
            platenpus_contracts::RecordId::new("asrt_p3_date").expect("id"),
            IssueKind::DanglingSupersedes {
                previous: platenpus_contracts::Revision::new(1).expect("revision"),
            },
        )]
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
    seal_malformed(
        &boxed.root,
        &serde_json::to_string(&record_json(&duplicate)).expect("json"),
    );
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert!(report.issues.iter().any(|issue| matches!(
        issue.kind,
        IssueKind::DuplicateSettledExport { ref attempt_id } if attempt_id.as_str() == "batch_exp_duplicate"
    )));
}

fn record_json(record: &LedgerRecord) -> serde_json::Value {
    serde_json::from_str(record.to_raw().expect("raw").get()).expect("json")
}

#[test]
fn manifest_mismatch_is_reported_by_kind() {
    let boxed = WorkedBox::seeded("manifest-mismatch");
    let manifest = stored_manifest(&boxed.root);
    let tampered = Sha256Digest::from_hex(&"8".repeat(64)).expect("digest");
    write_manifest(&boxed.root, 1, Some(&tampered), manifest.record_count);
    let report = verify(&boxed.root, None).expect("verify");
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
    let manifest = stored_manifest(&boxed.root);
    let first_head = entries(&boxed.root)
        .expect("entries")
        .first()
        .map(|entry| entry.entry_sha256().clone());
    write_manifest(&boxed.root, 1, first_head.as_ref(), 1);
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert_eq!(archive_kinds(&report).len(), 1);
    assert!(matches!(
        archive_kinds(&report)[0],
        ArchiveIssue::ManifestBehindLedger {
            manifest_seq: 1,
            ledger_seq: 17
        }
    ));
    let repaired = repair_manifest(&boxed.root, None).expect("repair");
    assert_eq!(repaired.manifest, derived_manifest(&boxed.root));
    assert_eq!(repaired.manifest, manifest);
    assert_eq!(repaired.ledger_action, LedgerRepair::None);
    assert!(repaired.quarantined_assets.is_empty());
    assert_eq!(stored_manifest(&boxed.root), manifest);
    assert!(verify(&boxed.root, None).expect("verify").ok);
}

fn known_anchor(root: &Path) -> Sha256Digest {
    entries(root)
        .expect("entries")
        .last()
        .map(|entry| entry.entry_sha256().clone())
        .expect("anchor")
}

#[test]
fn repair_manifest_rebuilds_a_deleted_manifest() {
    let boxed = WorkedBox::seeded("manifest-deleted");
    let manifest = stored_manifest(&boxed.root);
    let anchor = known_anchor(&boxed.root);
    std::fs::remove_file(boxed.manifest()).expect("remove manifest");
    assert!(matches!(
        verify(&boxed.root, None).expect("verify").archive_issues[0],
        ArchiveIssue::ManifestMissing
    ));
    assert_eq!(
        repair_manifest(&boxed.root, Some(anchor))
            .expect("repair")
            .manifest,
        manifest
    );
    assert!(verify(&boxed.root, None).expect("verify").ok);
}

#[test]
fn deleted_manifest_is_reported_as_missing_not_uninitialized() {
    let boxed = WorkedBox::seeded("manifest-deleted-status");
    let anchor = known_anchor(&boxed.root);
    std::fs::remove_file(boxed.manifest()).expect("remove manifest");
    assert!(matches!(
        status(&boxed.root),
        Err(CoreError::Archive(ArchiveIssue::ManifestMissing))
    ));
    assert!(matches!(
        entries(&boxed.root),
        Err(CoreError::Archive(ArchiveIssue::ManifestMissing))
    ));
    assert_eq!(
        repair_manifest(&boxed.root, Some(anchor))
            .expect("repair")
            .ledger_action,
        LedgerRepair::None
    );
    assert!(verify(&boxed.root, None).expect("verify").ok);
}

#[test]
fn repairing_a_missing_manifest_requires_a_known_anchor() {
    let boxed = WorkedBox::seeded("manifest-anchor-required");
    let manifest = std::fs::read(boxed.manifest()).expect("manifest");
    let ledger = std::fs::read(boxed.root.join("archive/ledger.jsonl")).expect("ledger");
    let anchor = known_anchor(&boxed.root);
    for damage in ["missing", "unreadable"] {
        match damage {
            "missing" => std::fs::remove_file(boxed.manifest()).expect("remove manifest"),
            _ => std::fs::write(boxed.manifest(), b"{not json").expect("corrupt manifest"),
        }
        assert!(matches!(
            repair_manifest(&boxed.root, None),
            Err(CoreError::Archive(ArchiveIssue::AnchorRequired))
        ));
        let unknown = Sha256Digest::from_hex(&"d".repeat(64)).expect("digest");
        assert!(matches!(
            repair_manifest(&boxed.root, Some(unknown)),
            Err(CoreError::Archive(ArchiveIssue::AnchorMissing { .. }))
        ));
        let repaired = repair_manifest(&boxed.root, Some(anchor.clone())).expect("repair");
        assert_eq!(repaired.manifest.record_count, 17);
        assert!(verify(&boxed.root, None).expect("verify").ok);
        std::fs::write(boxed.manifest(), &manifest).expect("restore manifest");
        std::fs::write(boxed.root.join("archive/ledger.jsonl"), &ledger).expect("restore ledger");
    }
}

#[test]
fn corrupt_manifest_is_unreadable_when_writing() {
    let boxed = WorkedBox::seeded("manifest-corrupt-write");
    let anchor = known_anchor(&boxed.root);
    std::fs::write(boxed.manifest(), b"{not json").expect("write");
    assert!(matches!(
        status(&boxed.root),
        Err(CoreError::Archive(ArchiveIssue::ManifestUnreadable { .. }))
    ));
    assert!(matches!(
        append(
            &boxed.root,
            LedgerRecord::from_json(&platenpus_fixtures::geometry(
                "geom_corrupt_rev1",
                1,
                "item_corrupt",
                &boxed.front_sha,
            ))
            .expect("geometry")
        ),
        Err(CoreError::Archive(ArchiveIssue::ManifestUnreadable { .. }))
    ));
    assert!(repair_manifest(&boxed.root, Some(anchor)).is_ok());
    assert!(verify(&boxed.root, None).expect("verify").ok);
}

#[test]
fn corrupt_manifest_is_unreadable_not_missing() {
    let boxed = WorkedBox::seeded("manifest-corrupt");
    let anchor = known_anchor(&boxed.root);
    std::fs::write(boxed.manifest(), b"{not json").expect("write");
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert_eq!(archive_kinds(&report).len(), 1);
    assert!(matches!(
        archive_kinds(&report)[0],
        ArchiveIssue::ManifestUnreadable { .. }
    ));
    assert!(repair_manifest(&boxed.root, Some(anchor)).is_ok());
    assert!(verify(&boxed.root, None).expect("verify").ok);
}

#[test]
fn unknown_manifest_fields_are_unreadable() {
    let boxed = WorkedBox::seeded("manifest-unknown");
    let manifest = stored_manifest(&boxed.root);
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
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert!(matches!(
        archive_kinds(&report)[0],
        ArchiveIssue::ManifestUnreadable { .. }
    ));
}

#[test]
fn unsupported_manifest_version_is_reported() {
    let boxed = WorkedBox::seeded("manifest-version");
    let manifest = stored_manifest(&boxed.root);
    write_manifest(
        &boxed.root,
        2,
        manifest.head_entry_sha256.as_ref(),
        manifest.record_count,
    );
    let report = verify(&boxed.root, None).expect("verify");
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
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert_eq!(archive_kinds(&report).len(), 1);
    assert!(matches!(
        archive_kinds(&report)[0],
        ArchiveIssue::ManifestMissing
    ));
}

#[test]
fn writes_and_repair_refuse_a_rolled_back_ledger() {
    let boxed = WorkedBox::seeded("rollback");
    rewrite_ledger(&boxed.root, |mut lines| {
        lines.pop();
        lines
    });
    assert!(matches!(
        ingest_file(
            &boxed.root,
            ingest(&boxed.root, "rollback.tif", b"payload", "cap_rollback")
        ),
        Err(CoreError::Archive(ArchiveIssue::ManifestMismatch { .. }))
    ));
    assert!(matches!(
        append(
            &boxed.root,
            LedgerRecord::from_json(&platenpus_fixtures::geometry(
                "geom_roll_rev1",
                1,
                "item_roll",
                &boxed.front_sha,
            ))
            .expect("geometry")
        ),
        Err(CoreError::Archive(ArchiveIssue::ManifestMismatch { .. }))
    ));
    let original = std::fs::read_to_string(boxed.manifest()).expect("manifest");
    assert!(matches!(
        repair_manifest(&boxed.root, None),
        Err(CoreError::Archive(ArchiveIssue::ManifestMismatch { .. }))
    ));
    assert_eq!(
        std::fs::read_to_string(boxed.manifest()).expect("manifest"),
        original
    );
    assert_eq!(
        std::fs::read_dir(boxed.root.join("archive/raw"))
            .expect("raw")
            .count(),
        2
    );
}

#[test]
fn status_and_entries_refuse_a_rolled_back_ledger() {
    let boxed = WorkedBox::seeded("rollback-read");
    rewrite_ledger(&boxed.root, |mut lines| {
        lines.pop();
        lines
    });
    assert!(matches!(
        status(&boxed.root),
        Err(CoreError::Archive(ArchiveIssue::ManifestMismatch { .. }))
    ));
    assert!(matches!(
        entries(&boxed.root),
        Err(CoreError::Archive(ArchiveIssue::ManifestMismatch { .. }))
    ));
}

#[test]
fn status_and_entries_refuse_a_future_manifest_version() {
    let boxed = WorkedBox::seeded("future-read");
    let manifest = stored_manifest(&boxed.root);
    write_manifest(
        &boxed.root,
        2,
        manifest.head_entry_sha256.as_ref(),
        manifest.record_count,
    );
    assert!(matches!(
        status(&boxed.root),
        Err(CoreError::Archive(
            ArchiveIssue::ManifestVersionUnsupported { .. }
        ))
    ));
    assert!(matches!(
        entries(&boxed.root),
        Err(CoreError::Archive(
            ArchiveIssue::ManifestVersionUnsupported { .. }
        ))
    ));
}

#[test]
fn writes_and_repair_refuse_a_future_manifest_version() {
    let boxed = WorkedBox::seeded("future-manifest");
    let manifest = stored_manifest(&boxed.root);
    write_manifest(
        &boxed.root,
        2,
        manifest.head_entry_sha256.as_ref(),
        manifest.record_count,
    );
    let future = std::fs::read_to_string(boxed.manifest()).expect("manifest");
    assert!(matches!(
        ingest_file(
            &boxed.root,
            ingest(&boxed.root, "future.tif", b"payload", "cap_future")
        ),
        Err(CoreError::Archive(
            ArchiveIssue::ManifestVersionUnsupported {
                found: 2,
                expected: 1
            }
        ))
    ));
    assert!(matches!(
        append(
            &boxed.root,
            LedgerRecord::from_json(&platenpus_fixtures::geometry(
                "geom_future_rev1",
                1,
                "item_future",
                &boxed.front_sha,
            ))
            .expect("geometry")
        ),
        Err(CoreError::Archive(
            ArchiveIssue::ManifestVersionUnsupported { .. }
        ))
    ));
    assert!(matches!(
        repair_manifest(&boxed.root, None),
        Err(CoreError::Archive(
            ArchiveIssue::ManifestVersionUnsupported { .. }
        ))
    ));
    assert_eq!(
        std::fs::read_to_string(boxed.manifest()).expect("manifest"),
        future
    );
}

#[test]
fn duplicate_capture_id_is_rejected_before_staging_an_asset() {
    let boxed = WorkedBox::seeded("ingest-order");
    let before = std::fs::read_dir(boxed.root.join("archive/raw"))
        .expect("raw")
        .count();
    ingest_file(
        &boxed.root,
        ingest(&boxed.root, "first.tif", b"first-payload", "cap_order_01"),
    )
    .expect("first");
    assert!(matches!(
        ingest_file(
            &boxed.root,
            ingest(&boxed.root, "again.tif", b"other-payload", "cap_order_01")
        ),
        Err(CoreError::Invariant(IssueKind::DuplicateId))
    ));
    assert_eq!(
        std::fs::read_dir(boxed.root.join("archive/raw"))
            .expect("raw")
            .count(),
        before + 1
    );
    assert!(verify(&boxed.root, None).expect("verify").ok);
}

#[test]
fn quarantine_filename_collision_never_overwrites() {
    let boxed = WorkedBox::seeded("quarantine-collision");
    let orphan = boxed.root.join("archive/raw/orphan.tif");
    std::fs::write(&orphan, b"first-unreferenced").expect("orphan");
    let first = repair_manifest(&boxed.root, None).expect("first repair");
    assert_eq!(first.quarantined_assets.len(), 1);
    std::fs::write(&orphan, b"second-unreferenced").expect("orphan again");
    let second = repair_manifest(&boxed.root, None).expect("second repair");
    assert_eq!(second.quarantined_assets.len(), 1);
    assert_ne!(first.quarantined_assets[0], second.quarantined_assets[0]);
    let quarantine = boxed.root.join("archive/quarantine");
    assert_eq!(
        std::fs::read(quarantine.join("orphan.tif")).expect("first"),
        b"first-unreferenced"
    );
    assert_eq!(
        std::fs::read(quarantine.join("orphan-1.tif")).expect("second"),
        b"second-unreferenced"
    );
    assert!(verify(&boxed.root, None).expect("verify").ok);
    assert_eq!(
        std::fs::read_dir(quarantine).expect("quarantine").count(),
        2
    );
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
fn init_finds_a_manifest_behind_a_dirty_entry() {
    let root = sandbox("init-manifest");
    std::fs::create_dir_all(root.join("archive/raw")).expect("archive");
    std::fs::write(root.join("archive/raw/stray.tif"), b"stray").expect("stray");
    std::fs::write(root.join("archive/manifest.json"), b"{}").expect("manifest");
    assert!(matches!(init(&root), Err(CoreError::AlreadyInitialized(_))));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn init_refuses_a_dirty_archive() {
    let root = sandbox("init-dirty");
    std::fs::create_dir_all(root.join("archive/raw")).expect("archive");
    std::fs::write(root.join("archive/raw/stray.tif"), b"stray").expect("stray");
    assert!(matches!(init(&root), Err(CoreError::DirtyArchive(_))));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn init_tolerates_its_own_lock_file() {
    let root = sandbox("init-lock");
    std::fs::create_dir_all(root.join("archive")).expect("archive");
    std::fs::write(root.join("archive/.lock"), b"").expect("lock");
    assert!(init(&root).is_ok());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn uninitialized_roots_fail_fast() {
    let root = sandbox("init-empty");
    assert!(matches!(status(&root), Err(CoreError::NotInitialized(_))));
    assert!(matches!(
        verify(&root, None),
        Err(CoreError::NotInitialized(_))
    ));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn status_fails_fast_on_a_corrupt_ledger() {
    let boxed = WorkedBox::seeded("status-corrupt");
    rewrite_ledger(&boxed.root, |mut lines| {
        lines[2] = "{\"not\":\"a ledger entry\"}".to_owned();
        lines
    });
    assert!(matches!(
        status(&boxed.root),
        Err(CoreError::Archive(ArchiveIssue::UnparseableEntry {
            line: 3
        }))
    ));
    assert!(matches!(
        entries(&boxed.root),
        Err(CoreError::Archive(ArchiveIssue::UnparseableEntry {
            line: 3
        }))
    ));
}

#[test]
fn ingest_is_content_addressed_and_rejects_duplicate_ids() {
    let boxed = WorkedBox::seeded("ingest");
    let first = ingest_file(
        &boxed.root,
        ingest(&boxed.root, "scan.tif", b"abc", "cap_ingest_01"),
    )
    .expect("ingest");
    let first_record = captured(&first);
    assert_eq!(
        first_record.channel_planes[0].sha256.as_str(),
        "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        first_record.channel_planes[0].path.as_str(),
        "raw/ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(first_record.channel_planes[0].original_filename, "scan.tif");
    let twin = ingest_file(
        &boxed.root,
        ingest(&boxed.root, "scan.tif", b"different bytes", "cap_ingest_02"),
    )
    .expect("second ingest");
    let twin_record = captured(&twin);
    assert_ne!(
        twin_record.channel_planes[0].path,
        first_record.channel_planes[0].path
    );
    assert_eq!(
        twin_record.channel_planes[0].original_filename,
        first_record.channel_planes[0].original_filename
    );
    let retried = ingest_file(
        &boxed.root,
        ingest(&boxed.root, "scan.tif", b"abc", "cap_ingest_01"),
    )
    .expect("idempotent retry after a lost ack");
    assert_eq!(retried.entry_sha256, first.entry_sha256);
    assert_eq!(retried.sequence, first.sequence);
    assert_eq!(retried.record.get(), first.record.get());
    assert!(matches!(
        ingest_file(
            &boxed.root,
            ingest(&boxed.root, "other.tif", b"other bytes", "cap_ingest_01")
        ),
        Err(CoreError::Invariant(IssueKind::DuplicateId))
    ));
    assert!(verify(&boxed.root, None).expect("verify").ok);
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
    assert_eq!(
        captured(&first).channel_planes[0].path,
        captured(&second).channel_planes[0].path
    );
    assert_eq!(
        std::fs::read_dir(boxed.root.join("archive/raw"))
            .expect("raw")
            .count(),
        3
    );
    assert!(verify(&boxed.root, None).expect("verify").ok);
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
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert_eq!(archive_kinds(&report).len(), 1);
    assert!(matches!(
        archive_kinds(&report)[0],
        ArchiveIssue::OrphanAsset { path }
            if path.as_str() == platenpus_fixtures::asset_path(&digest)
    ));
    assert!(report.issues.is_empty());
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).expect("chmod");
}

#[cfg(unix)]
#[test]
fn manifest_write_failure_keeps_the_committed_asset_and_is_repairable() {
    let boxed = WorkedBox::seeded("manifest-fail");
    let archive = boxed.root.join("archive");
    let payload = b"crash-safe-payload";
    let digest = digest_of(payload);
    let asset = boxed
        .root
        .join("archive")
        .join(platenpus_fixtures::asset_path(&digest));
    set_mode(&archive, 0o555);
    let failed = ingest_file(
        &boxed.root,
        ingest(&boxed.root, "crash.tif", payload, "cap_crash"),
    );
    set_mode(&archive, 0o755);
    assert!(failed.is_err(), "manifest write must fail");
    assert!(asset.is_file(), "committed asset must survive the failure");

    let retried = ingest_file(
        &boxed.root,
        ingest(&boxed.root, "crash.tif", payload, "cap_crash"),
    );
    assert!(matches!(
        retried,
        Err(CoreError::Archive(ArchiveIssue::ManifestBehindLedger {
            manifest_seq: 17,
            ledger_seq: 18,
        }))
    ));

    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert_eq!(
        archive_kinds(&report),
        [&ArchiveIssue::ManifestBehindLedger {
            manifest_seq: 17,
            ledger_seq: 18,
        }]
    );
    repair_manifest(&boxed.root, None).expect("repair");

    let settled = ingest_file(
        &boxed.root,
        ingest(&boxed.root, "crash.tif", payload, "cap_crash"),
    )
    .expect("idempotent retry after repair");
    assert_eq!(settled.sequence, 18);
    let entry_sha256 = entries(&boxed.root).expect("entries")[17]
        .entry_sha256()
        .clone();
    assert_eq!(settled.entry_sha256, entry_sha256);

    let report = verify(&boxed.root, None).expect("verify");
    assert!(report.ok, "{report:?}");
    assert_eq!(report.records_checked, 18);
}

#[cfg(unix)]
#[test]
fn unreadable_raw_directory_is_reported_separately() {
    let boxed = WorkedBox::seeded("raw-unreadable");
    let raw = boxed.root.join("archive/raw");
    set_mode(&raw, 0o000);
    let report = verify(&boxed.root, None).expect("verify");
    set_mode(&raw, 0o755);
    assert!(!report.ok);
    assert!(
        report
            .archive_issues
            .iter()
            .any(|issue| matches!(issue, ArchiveIssue::ArchiveUnreadable { .. }))
    );
    assert!(!report.archive_issues.iter().any(|issue| matches!(
        issue,
        ArchiveIssue::ManifestUnreadable { .. } | ArchiveIssue::ManifestMissing
    )));
    assert!(verify(&boxed.root, None).expect("verify").ok);
}

#[test]
fn concurrent_ingests_keep_the_chain_sound() {
    let boxed = WorkedBox::seeded("concurrent");
    let root: std::path::PathBuf = boxed.root.clone();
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
    let report = verify(&boxed.root, None).expect("verify");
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
fn concurrent_verify_and_ingest_see_no_false_issues() {
    let boxed = WorkedBox::seeded("concurrent-verify");
    let root = boxed.root.clone();
    let writer = std::thread::spawn(move || {
        for index in 0..4 {
            ingest_file(
                &root,
                ingest(
                    &root,
                    &format!("writer-{index}.tif"),
                    format!("writer-payload-{index}").as_bytes(),
                    &format!("cap_writer_{index}"),
                ),
            )
            .expect("writer ingest");
        }
    });
    let reader_root = boxed.root.clone();
    let reader = std::thread::spawn(move || {
        for _ in 0..8 {
            let report = verify(&reader_root, None).expect("verify");
            assert!(report.ok, "false issue under lock: {report:?}");
            assert!(report.issues.is_empty());
            assert!(report.archive_issues.is_empty());
        }
    });
    writer.join().expect("writer");
    reader.join().expect("reader");
    assert!(verify(&boxed.root, None).expect("verify").ok);
    assert_eq!(status(&boxed.root).expect("status").capture_count, 6);
}

#[test]
fn concurrent_init_yields_exactly_one_archive() {
    let root = sandbox("concurrent-init");
    let handles: Vec<_> = (0..6)
        .map(|_| {
            let root = root.clone();
            std::thread::spawn(move || init(&root).is_ok())
        })
        .collect();
    let outcomes: Vec<bool> = handles
        .into_iter()
        .map(|handle| handle.join().expect("join"))
        .collect();
    assert_eq!(outcomes.iter().filter(|ok| **ok).count(), 1);
    assert!(verify(&root, None).expect("verify").ok);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn append_rejects_a_capture_whose_asset_is_missing_on_disk() {
    let boxed = WorkedBox::seeded("append-missing-asset");
    let mut capture = capture_json(&boxed, "cap_absent_01");
    let digest = Sha256Digest::from_hex(&"b".repeat(64)).expect("digest");
    capture["channel_planes"][0]["path"] =
        serde_json::json!(platenpus_fixtures::asset_path(&digest));
    capture["channel_planes"][0]["sha256"] = serde_json::json!(digest);
    assert!(matches!(
        append(
            &boxed.root,
            LedgerRecord::from_json(&capture.to_string()).expect("capture")
        ),
        Err(CoreError::Invariant(IssueKind::AssetMissing { .. }))
    ));
    assert_eq!(entries(&boxed.root).expect("entries").len(), 17);
    assert!(verify(&boxed.root, None).expect("verify").ok);
}

#[test]
fn append_rejects_a_capture_whose_asset_hash_is_wrong_on_disk() {
    let boxed = WorkedBox::seeded("append-wrong-asset");
    let mut capture = capture_json(&boxed, "cap_wrong_01");
    let digest = Sha256Digest::from_hex(&"c".repeat(64)).expect("digest");
    capture["channel_planes"][0]["path"] =
        serde_json::json!(platenpus_fixtures::asset_path(&digest));
    capture["channel_planes"][0]["sha256"] = serde_json::json!(digest);
    let mismatched = boxed
        .root
        .join("archive")
        .join(platenpus_fixtures::asset_path(&digest));
    std::fs::write(&mismatched, b"bytes that never hash to their address").expect("stale asset");
    assert!(matches!(
        append(
            &boxed.root,
            LedgerRecord::from_json(&capture.to_string()).expect("capture")
        ),
        Err(CoreError::Invariant(IssueKind::AssetHashMismatch { .. }))
    ));
    std::fs::remove_file(&mismatched).expect("remove stale asset");
    assert_eq!(entries(&boxed.root).expect("entries").len(), 17);
    assert!(verify(&boxed.root, None).expect("verify").ok);
}

fn capture_json(boxed: &WorkedBox, id: &str) -> serde_json::Value {
    let record = platenpus_fixtures::records(&boxed.front_sha, &boxed.back_sha, &boxed.payload_sha)
        .into_iter()
        .find_map(|record| match record {
            LedgerRecord::Capture(record) => Some(*record),
            _ => None,
        })
        .expect("capture template");
    let mut value = serde_json::to_value(&record).expect("capture json");
    value["id"] = serde_json::json!(id);
    value
}

#[test]
fn repair_manifest_validates_records_before_blessing_the_manifest() {
    let boxed = WorkedBox::seeded("repair-invalid-record");
    let broken = platenpus_fixtures::geometry("geom_p1_rev1", 1, "item_P1", &boxed.front_sha);
    let mut value = record_json(&LedgerRecord::from_json(&broken).expect("geometry"));
    value["front_region"]["polygon_px"] = serde_json::json!([[1.0, 1.0]]);
    seal_malformed(&boxed.root, &value.to_string());
    let manifest = std::fs::read(boxed.manifest()).expect("manifest");
    let ledger = std::fs::read(boxed.root.join("archive/ledger.jsonl")).expect("ledger");
    assert!(matches!(
        repair_manifest(&boxed.root, None),
        Err(CoreError::Contract(
            platenpus_contracts::ContractError::FieldValueMismatch("polygon_px")
        ))
    ));
    assert_eq!(std::fs::read(boxed.manifest()).expect("manifest"), manifest);
    assert_eq!(
        std::fs::read(boxed.root.join("archive/ledger.jsonl")).expect("ledger"),
        ledger
    );
}

#[test]
fn same_pid_stale_temp_files_never_brick_writes() {
    let boxed = WorkedBox::seeded("same-pid-temp");
    let pid = std::process::id();
    for counter in 0..8 {
        std::fs::write(
            boxed
                .root
                .join("archive")
                .join(format!(".manifest.json.{pid}.{counter}.tmp")),
            b"{partial",
        )
        .expect("stale temp");
    }
    let digest = digest_of(b"same-pid-payload");
    let asset_name = format!("{}.tif", digest.hex());
    for counter in 0..8 {
        std::fs::write(
            boxed
                .root
                .join("archive/raw")
                .join(format!(".{asset_name}.{pid}.{counter}.tmp")),
            b"{partial",
        )
        .expect("stale asset temp");
    }
    assert!(!boxed.raw(&digest).exists());
    let receipt = ingest_file(
        &boxed.root,
        ingest(&boxed.root, "stale.tif", b"same-pid-payload", "cap_stale"),
    )
    .expect("ingest after stale temps");
    assert_eq!(captured(&receipt).channel_planes[0].sha256, digest);
    assert_eq!(
        std::fs::read(boxed.raw(&digest)).expect("asset"),
        b"same-pid-payload"
    );
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert_eq!(
        report
            .archive_issues
            .iter()
            .filter(|issue| matches!(issue, ArchiveIssue::OrphanAsset { .. }))
            .count(),
        16
    );
    let repaired = repair_manifest(&boxed.root, None).expect("repair");
    assert_eq!(repaired.quarantined_assets.len(), 16);
    assert!(verify(&boxed.root, None).expect("verify").ok);
    assert_eq!(status(&boxed.root).expect("status").capture_count, 3);
}

#[test]
fn settled_export_uniqueness_spans_succeeded_and_reconciled() {
    let boxed = WorkedBox::seeded("settled-export");
    let succeeded = platenpus_fixtures::export(
        "exp_gp_p2_attempt3_succeeded",
        3,
        "item_P2",
        DestinationKind::GooglePhotos,
        ReceiptStatus::Succeeded,
    );
    assert!(matches!(
        append(&boxed.root, succeeded),
        Err(CoreError::Invariant(
            IssueKind::DuplicateSettledExport { .. }
        ))
    ));
    let other_side = platenpus_fixtures::export(
        "exp_gp_p2_back",
        3,
        "item_P2",
        DestinationKind::GooglePhotos,
        ReceiptStatus::Succeeded,
    );
    let other_side = serde_json::to_string(&record_json(&other_side))
        .expect("json")
        .replace("\"front_primary\"", "\"back_secondary\"");
    append(
        &boxed.root,
        LedgerRecord::from_json(&other_side).expect("export"),
    )
    .expect("a different side selection settles independently");
    assert!(verify(&boxed.root, None).expect("verify").ok);
}

#[test]
fn export_referencing_a_missing_revision_is_reported() {
    let boxed = WorkedBox::seeded("export-dangling-rev");
    let receipt = platenpus_fixtures::export(
        "exp_gp_p1_attempt1",
        1,
        "item_P1",
        DestinationKind::Immich,
        ReceiptStatus::Queued,
    );
    let text = serde_json::to_string(&record_json(&receipt))
        .expect("json")
        .replace("\"geometry_rev\":2", "\"geometry_rev\":9");
    seal_malformed(&boxed.root, &text);
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert_eq!(
        report.issues,
        [platenpus_core::VerificationIssue::new(
            platenpus_contracts::RecordId::new("exp_gp_p1_attempt1").expect("id"),
            IssueKind::DanglingGeometryRevision {
                revision: platenpus_contracts::Revision::new(9).expect("revision"),
            },
        )]
    );
}

#[test]
fn render_referencing_a_missing_geometry_revision_is_reported() {
    let boxed = WorkedBox::seeded("render-dangling-geom");
    let render = platenpus_fixtures::records(&boxed.front_sha, &boxed.back_sha, &boxed.payload_sha)
        .into_iter()
        .find_map(|record| match record {
            LedgerRecord::Render(record) => Some(*record),
            _ => None,
        })
        .expect("render");
    let mut value = serde_json::to_value(&render).expect("json");
    value["id"] = serde_json::json!("ren_p1_rev2");
    value["revision"] = serde_json::json!(2);
    value["immutable_original_ref"]["item_geometry_revision"] = serde_json::json!(7);
    seal_malformed(&boxed.root, &value.to_string());
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert!(report.issues.iter().any(|issue| matches!(
        issue.kind,
        IssueKind::DanglingGeometryRevision { revision }
            if revision.get() == 7
    )));
}

#[test]
fn conflicting_assertion_reference_must_exist() {
    let boxed = WorkedBox::seeded("conflict-dangling");
    let text = platenpus_fixtures::assertion("asrt_p3_conflict", 1, "item_P3", None).replace(
        "\"conflicts_with_assertion_ids\":[]",
        "\"conflicts_with_assertion_ids\":[\"asrt_absent\"]",
    );
    seal_malformed(&boxed.root, &text);
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert!(report.issues.iter().any(|issue| matches!(
        issue.kind,
        IssueKind::DanglingConflict { ref assertion_id } if assertion_id.as_str() == "asrt_absent"
    )));
}

fn ingest_capture(
    boxed: &WorkedBox,
    name: &str,
    bytes: &[u8],
    id: &str,
) -> platenpus_core::SealedReceipt {
    ingest_file(boxed.root.as_path(), ingest(&boxed.root, name, bytes, id)).expect("ingest")
}

#[test]
fn file_ingested_raw_originals_link_into_geometry_render_and_export() {
    let boxed = WorkedBox::seeded("ingest-chain");
    let front = captured(&ingest_capture(
        &boxed,
        "front.tif",
        b"pair-front-bytes",
        "cap_paired_front",
    ));
    let back = captured(&ingest_capture(
        &boxed,
        "back.tif",
        b"pair-back-bytes",
        "cap_paired_back",
    ));
    let geometry = serde_json::json!({
        "schema_version": "item_geometry.v1",
        "id": "geom_ingest_rev1",
        "revision": 1,
        "producer_version": "platenpus-crop/0.1.0",
        "logical_item_id": "item_ingest",
        "item_kind": "print",
        "sequence_index": 1,
        "front_region": {
            "capture_id": "cap_paired_front",
            "capture_sha256": front.channel_planes[0].sha256,
            "coordinate_space": "source_raw",
            "polygon_px": [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
            "rotation_deg": 0.0,
            "source_to_canonical_3x3": [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
            "retained_border_intent": "tight_content",
            "output_dimensions_px": null,
        },
        "back_association": {
            "status": "paired_confirmed",
            "capture_id": "cap_paired_back",
            "capture_sha256": back.channel_planes[0].sha256,
            "polygon_px": null,
            "rotation_deg": null,
            "pair_confidence": 1.0,
            "flip_model_used": "manual",
            "blank_back_detected": false,
            "candidate_alternatives": [],
        },
        "review_state": "confirmed",
    });
    append(
        &boxed.root,
        LedgerRecord::from_json(&geometry.to_string()).expect("geometry"),
    )
    .expect("geometry links a file-ingested raw original");
    let render = serde_json::json!({
        "schema_version": "render_repair.v1",
        "id": "ren_ingest_rev1",
        "revision": 1,
        "producer_version": "platenpus-color/0.1.0",
        "logical_item_id": "item_ingest",
        "immutable_original_ref": {
            "capture_id": "cap_paired_front",
            "item_geometry_revision": 1,
            "rgb_sha256": front.channel_planes[0].sha256,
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
            "master_rgb_tiff_sha256": Sha256Digest::from_hex(&"4".repeat(64)).expect("digest"),
            "master_ir_tiff_sha256": null,
            "master_icc_profile": "Display P3",
            "preview_srgb_sha256": Sha256Digest::from_hex(&"5".repeat(64)).expect("digest"),
        },
        "preview_path": null,
    });
    append(
        &boxed.root,
        LedgerRecord::from_json(&render.to_string()).expect("render"),
    )
    .expect("render links a file-ingested raw original");
    let export = serde_json::json!({
        "schema_version": "export_receipt.v1",
        "id": "exp_ingest_attempt1",
        "revision": 1,
        "producer_version": "platenpus-export/0.1.0",
        "attempt_id": "batch_ingest_export",
        "destination": {
            "kind": "archival_folder",
            "target_id": "folder_bodrum",
            "contract_version": "folder_v1",
        },
        "logical_item_id": "item_ingest",
        "item_revision_refs": { "geometry_rev": 1, "render_rev": 1, "assertion_revs": [] },
        "field_projection_policy": {
            "edtf_display_anchor_used": null,
            "person_tags_to_keywords": false,
            "back_handling": "separate_linked_asset",
            "tz_inference_rule": "exact_offset",
        },
        "side_selection": "both_separate_assets",
        "payload_sha256": Sha256Digest::from_hex(&"6".repeat(64)).expect("digest"),
        "retained_payload_path": null,
        "status": "succeeded",
        "remote_id": "folder-item-1",
        "field_outcomes": {},
    });
    append(
        &boxed.root,
        LedgerRecord::from_json(&export.to_string()).expect("export"),
    )
    .expect("export links ingested item revisions");
    let report = verify(&boxed.root, None).expect("verify");
    assert!(report.ok, "{report:?}");
    assert_eq!(report.logical_items_checked, 4);
}

#[test]
fn append_rejects_dangling_render_and_assertion_revisions_before_writing() {
    let boxed = WorkedBox::seeded("append-dangling-revs");
    let before = entries(&boxed.root).expect("entries").len();
    let mut render = record_json(
        &platenpus_fixtures::records(&boxed.front_sha, &boxed.back_sha, &boxed.payload_sha)
            .into_iter()
            .find(|record| matches!(record, LedgerRecord::Render(_)))
            .expect("render"),
    );
    render["id"] = serde_json::json!("ren_p1_rev9");
    render["revision"] = serde_json::json!(9);
    render["immutable_original_ref"]["item_geometry_revision"] = serde_json::json!(42);
    assert!(matches!(
        append(
            &boxed.root,
            LedgerRecord::from_json(&render.to_string()).expect("render")
        ),
        Err(CoreError::Invariant(
            IssueKind::DanglingGeometryRevision { .. }
        ))
    ));
    let export = record_json(&platenpus_fixtures::export(
        "exp_gp_p1_attempt9",
        9,
        "item_P1",
        DestinationKind::Immich,
        ReceiptStatus::Queued,
    ));
    let mut dangling_render = export.clone();
    dangling_render["item_revision_refs"]["geometry_rev"] = serde_json::json!(1);
    dangling_render["item_revision_refs"]["render_rev"] = serde_json::json!(42);
    assert!(matches!(
        append(
            &boxed.root,
            LedgerRecord::from_json(&dangling_render.to_string()).expect("export")
        ),
        Err(CoreError::Invariant(
            IssueKind::DanglingRenderRevision { .. }
        ))
    ));
    let mut dangling_assertion = export;
    dangling_assertion["item_revision_refs"]["geometry_rev"] = serde_json::json!(1);
    dangling_assertion["item_revision_refs"]["render_rev"] = serde_json::json!(1);
    dangling_assertion["item_revision_refs"]["assertion_revs"] = serde_json::json!([42]);
    assert!(matches!(
        append(
            &boxed.root,
            LedgerRecord::from_json(&dangling_assertion.to_string()).expect("export")
        ),
        Err(CoreError::Invariant(
            IssueKind::DanglingAssertionRevision { .. }
        ))
    ));
    assert_eq!(entries(&boxed.root).expect("entries").len(), before);
    assert!(verify(&boxed.root, None).expect("verify").ok);
}

#[test]
fn append_rejects_self_and_non_assertion_conflicts_before_writing() {
    let boxed = WorkedBox::seeded("append-conflicts");
    let before = entries(&boxed.root).expect("entries").len();
    let self_conflict = platenpus_fixtures::assertion("asrt_self", 1, "item_P3", None).replace(
        "\"conflicts_with_assertion_ids\":[]",
        "\"conflicts_with_assertion_ids\":[\"asrt_self\"]",
    );
    assert!(matches!(
        append(
            &boxed.root,
            LedgerRecord::from_json(&self_conflict).expect("assertion")
        ),
        Err(CoreError::Invariant(IssueKind::DanglingConflict { .. }))
    ));
    let non_assertion = platenpus_fixtures::assertion("asrt_non_assertion", 1, "item_P3", None)
        .replace(
            "\"conflicts_with_assertion_ids\":[]",
            "\"conflicts_with_assertion_ids\":[\"geom_p1_rev1\"]",
        );
    assert!(matches!(
        append(
            &boxed.root,
            LedgerRecord::from_json(&non_assertion).expect("assertion")
        ),
        Err(CoreError::Invariant(IssueKind::DanglingConflict { .. }))
    ));
    assert_eq!(entries(&boxed.root).expect("entries").len(), before);
    assert!(verify(&boxed.root, None).expect("verify").ok);
}

#[test]
fn behind_manifest_refuses_mid_ledger_corruption_without_touching_bytes() {
    let boxed = WorkedBox::seeded("behind-mid-corruption");
    let ledger = boxed.root.join("archive/ledger.jsonl");
    let head = entries(&boxed.root)
        .expect("entries")
        .first()
        .map(|entry| entry.entry_sha256().clone());
    write_manifest(&boxed.root, 1, head.as_ref(), 1);
    rewrite_ledger(&boxed.root, |mut lines| {
        assert_eq!(lines.len(), 17);
        lines.truncate(8);
        lines[4] = "{\"not\":\"a ledger entry\"}".to_owned();
        lines
    });
    let corrupted = std::fs::read(&ledger).expect("ledger");
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert!(
        report
            .archive_issues
            .contains(&ArchiveIssue::UnparseableEntry { line: 5 }),
        "{report:?}"
    );
    assert!(
        !report
            .archive_issues
            .iter()
            .any(|issue| matches!(issue, ArchiveIssue::TornLedgerTail { .. })),
        "mid-ledger corruption must never look like a torn tail: {report:?}"
    );
    assert!(matches!(
        repair_manifest(&boxed.root, None),
        Err(CoreError::Archive(ArchiveIssue::UnparseableEntry {
            line: 5
        }))
    ));
    assert_eq!(std::fs::read(&ledger).expect("ledger"), corrupted);
}

#[test]
fn manifest_two_behind_never_truncates_valid_committed_entries() {
    let boxed = WorkedBox::seeded("behind-two");
    let ledger = boxed.root.join("archive/ledger.jsonl");
    let before: Vec<Sha256Digest> = entries(&boxed.root)
        .expect("entries")
        .iter()
        .map(|entry| entry.entry_sha256().clone())
        .collect();
    let head_15 = before.get(14).cloned();
    write_manifest(&boxed.root, 1, head_15.as_ref(), 15);
    let bytes = std::fs::read(&ledger).expect("ledger");
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert!(
        report
            .archive_issues
            .iter()
            .any(|issue| matches!(issue, ArchiveIssue::ManifestBehindLedger { .. }))
    );
    assert!(!report.archive_issues.iter().any(|issue| matches!(
        issue,
        ArchiveIssue::TornLedgerTail { .. } | ArchiveIssue::ChainMismatch { .. }
    )));
    let repaired = repair_manifest(&boxed.root, None).expect("repair");
    assert_eq!(repaired.ledger_action, LedgerRepair::None);
    assert_eq!(std::fs::read(&ledger).expect("ledger"), bytes);
    assert_eq!(
        entries(&boxed.root)
            .expect("entries")
            .iter()
            .map(|entry| entry.entry_sha256().clone())
            .collect::<Vec<_>>(),
        before
    );
    assert!(verify(&boxed.root, None).expect("verify").ok);
}

#[test]
fn non_final_damaged_line_is_never_mistaken_for_a_torn_tail() {
    let boxed = WorkedBox::seeded("non-final-damage");
    let ledger = boxed.root.join("archive/ledger.jsonl");
    rewrite_ledger(&boxed.root, |mut lines| {
        lines[2] = "{\"torn\":true".to_owned();
        lines
    });
    let damaged = std::fs::read(&ledger).expect("ledger");
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert!(
        report
            .archive_issues
            .contains(&ArchiveIssue::UnparseableEntry { line: 3 }),
        "{report:?}"
    );
    assert!(
        !report
            .archive_issues
            .iter()
            .any(|issue| matches!(issue, ArchiveIssue::TornLedgerTail { .. }))
    );
    assert!(repair_manifest(&boxed.root, None).is_err());
    assert_eq!(std::fs::read(&ledger).expect("ledger"), damaged);
}

#[test]
fn missing_manifest_never_truncates_a_terminated_ledger_line() {
    let boxed = WorkedBox::seeded("missing-manifest-damage");
    std::fs::remove_file(boxed.manifest()).expect("remove manifest");
    let ledger = boxed.root.join("archive/ledger.jsonl");
    rewrite_ledger(&boxed.root, |mut lines| {
        lines[2] = "{\"torn\":true".to_owned();
        lines
    });
    let damaged = std::fs::read(&ledger).expect("ledger");
    assert!(matches!(
        repair_manifest(&boxed.root, None),
        Err(CoreError::Archive(ArchiveIssue::UnparseableEntry {
            line: 3
        }))
    ));
    assert_eq!(std::fs::read(&ledger).expect("ledger"), damaged);
}

#[test]
fn anchored_verify_catches_a_rollback_with_a_rewritten_manifest() {
    let boxed = WorkedBox::seeded("anchor-rollback");
    let head = entries(&boxed.root)
        .expect("entries")
        .last()
        .map(|entry| entry.entry_sha256().clone())
        .expect("head");
    rewrite_ledger(&boxed.root, |mut lines| {
        lines.pop();
        lines
    });
    write_manifest(&boxed.root, 1, None, 0);
    let repaired = repair_manifest(&boxed.root, None).expect("repair truncated ledger");
    assert_eq!(repaired.manifest.record_count, 16);
    assert!(verify(&boxed.root, None).expect("verify").ok);

    let report = verify(&boxed.root, Some(head.clone())).expect("anchored verify");
    assert!(!report.ok);
    assert_eq!(
        report.archive_issues,
        [ArchiveIssue::AnchorMissing { anchor: head }]
    );
    assert!(report.issues.is_empty());
}

#[test]
fn missing_retained_payload_fails_verification() {
    let boxed = WorkedBox::seeded("payload-missing");
    std::fs::remove_file(
        boxed
            .root
            .join("archive/export_spool/exp_gp_p2_attempt1.jpg"),
    )
    .expect("remove payload");
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert_eq!(
        report.issues,
        [
            platenpus_core::VerificationIssue::new(
                platenpus_contracts::RecordId::new("exp_gp_p2_attempt1").expect("id"),
                IssueKind::AssetMissing {
                    path: platenpus_contracts::RelativeAssetPath::new(
                        "export_spool/exp_gp_p2_attempt1.jpg"
                    )
                    .expect("path"),
                },
            ),
            platenpus_core::VerificationIssue::new(
                platenpus_contracts::RecordId::new("exp_gp_p2_attempt2_reconciled").expect("id"),
                IssueKind::AssetMissing {
                    path: platenpus_contracts::RelativeAssetPath::new(
                        "export_spool/exp_gp_p2_attempt1.jpg"
                    )
                    .expect("path"),
                },
            ),
        ]
    );
}

#[test]
fn mis_hashed_retained_payload_fails_verification() {
    let boxed = WorkedBox::seeded("payload-mismatch");
    std::fs::write(
        boxed
            .root
            .join("archive/export_spool/exp_gp_p2_attempt1.jpg"),
        b"tampered-export-payload",
    )
    .expect("tamper payload");
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    let kinds: Vec<&IssueKind> = kinds(&report);
    assert_eq!(kinds.len(), 2);
    for kind in kinds {
        assert!(
            matches!(kind, IssueKind::AssetHashMismatch { path, .. }
                if path.as_str() == "export_spool/exp_gp_p2_attempt1.jpg"),
            "{kind:?}"
        );
    }
}

#[test]
fn repair_manifest_never_quarantines_a_non_plane_reference_under_raw() {
    let boxed = WorkedBox::seeded("raw-sidecar");
    let sidecar = b"retained-sidecar-payload";
    let digest = digest_of(sidecar);
    let profile = format!("raw/{}.icc", digest.hex());
    std::fs::write(boxed.root.join("archive").join(&profile), sidecar).expect("sidecar");
    let mut capture = capture_json(&boxed, "cap_sidecar_01");
    capture["icc_profile_ref"] = serde_json::json!({ "path": profile, "sha256": digest.clone() });
    append(
        &boxed.root,
        LedgerRecord::from_json(&capture.to_string()).expect("capture"),
    )
    .expect("capture referencing a raw sidecar");

    let repaired = repair_manifest(&boxed.root, None).expect("repair");
    assert!(repaired.quarantined_assets.is_empty(), "{repaired:?}");
    assert!(boxed.root.join("archive").join(&profile).is_file());
    assert!(verify(&boxed.root, None).expect("verify").ok);
}

#[test]
fn ingest_retry_rejects_a_settled_capture_whose_raw_file_was_deleted() {
    let boxed = WorkedBox::seeded("settled-deleted");
    let receipt = ingest_capture(&boxed, "settled.tif", b"settled-payload", "cap_settled");
    std::fs::remove_file(boxed.raw(&captured(&receipt).channel_planes[0].sha256)).expect("remove");
    let retried = ingest_file(
        &boxed.root,
        ingest(
            &boxed.root,
            "settled.tif",
            b"settled-payload",
            "cap_settled",
        ),
    );
    assert!(
        matches!(
            retried,
            Err(CoreError::Invariant(IssueKind::AssetMissing { .. }))
        ),
        "{retried:?}"
    );
}

#[test]
fn ingest_retry_rejects_a_settled_capture_with_a_different_original_filename() {
    let boxed = WorkedBox::seeded("settled-filename");
    ingest_capture(&boxed, "first.tif", b"settled-payload", "cap_settled_name");
    let retried = ingest_file(
        &boxed.root,
        ingest(
            &boxed.root,
            "renamed.tif",
            b"settled-payload",
            "cap_settled_name",
        ),
    );
    assert!(
        matches!(retried, Err(CoreError::Invariant(IssueKind::DuplicateId))),
        "{retried:?}"
    );
}

#[test]
fn missing_icc_profile_and_preview_are_reported() {
    let boxed = WorkedBox::seeded("sidecar-missing");
    std::fs::remove_file(boxed.root.join("archive/profiles/v850_reflective.icc"))
        .expect("remove icc");
    std::fs::remove_file(boxed.root.join("archive/preview/ren_p1_rev1.jpg"))
        .expect("remove preview");
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert_eq!(
        report.issues,
        [
            platenpus_core::VerificationIssue::new(
                platenpus_contracts::RecordId::new("cap_front_01").expect("id"),
                IssueKind::AssetMissing {
                    path: platenpus_contracts::RelativeAssetPath::new(
                        "profiles/v850_reflective.icc"
                    )
                    .expect("path"),
                },
            ),
            platenpus_core::VerificationIssue::new(
                platenpus_contracts::RecordId::new("cap_back_01").expect("id"),
                IssueKind::AssetMissing {
                    path: platenpus_contracts::RelativeAssetPath::new(
                        "profiles/v850_reflective.icc"
                    )
                    .expect("path"),
                },
            ),
            platenpus_core::VerificationIssue::new(
                platenpus_contracts::RecordId::new("ren_p1_rev1").expect("id"),
                IssueKind::AssetMissing {
                    path: platenpus_contracts::RelativeAssetPath::new("preview/ren_p1_rev1.jpg")
                        .expect("path"),
                },
            ),
        ]
    );
}

#[test]
fn deleted_ledger_in_a_live_archive_is_never_reported_as_uninitialized() {
    let boxed = WorkedBox::seeded("ledger-deleted");
    std::fs::remove_file(boxed.root.join("archive/ledger.jsonl")).expect("remove ledger");
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert_eq!(report.archive_issues, [ArchiveIssue::LedgerMissing]);
    assert!(report.issues.is_empty());
    assert!(matches!(
        status(&boxed.root),
        Err(CoreError::Archive(ArchiveIssue::LedgerMissing))
    ));
    assert!(matches!(
        entries(&boxed.root),
        Err(CoreError::Archive(ArchiveIssue::LedgerMissing))
    ));
    assert!(matches!(
        append(
            &boxed.root,
            LedgerRecord::from_json(&platenpus_fixtures::geometry(
                "geom_no_ledger_rev1",
                1,
                "item_no_ledger",
                &boxed.front_sha,
            ))
            .expect("geometry")
        ),
        Err(CoreError::Archive(ArchiveIssue::LedgerMissing))
    ));
    assert!(matches!(
        ingest_file(
            &boxed.root,
            ingest(&boxed.root, "no-ledger.tif", b"payload", "cap_no_ledger")
        ),
        Err(CoreError::Archive(ArchiveIssue::LedgerMissing))
    ));
    assert!(matches!(
        repair_manifest(&boxed.root, None),
        Err(CoreError::Archive(ArchiveIssue::LedgerMissing))
    ));
}

#[test]
fn deleted_ledger_with_only_raw_bytes_is_still_ledger_missing() {
    let boxed = WorkedBox::seeded("ledger-deleted-raw");
    std::fs::remove_file(boxed.root.join("archive/ledger.jsonl")).expect("remove ledger");
    std::fs::remove_file(boxed.manifest()).expect("remove manifest");
    assert!(matches!(
        status(&boxed.root),
        Err(CoreError::Archive(ArchiveIssue::LedgerMissing))
    ));
}

#[test]
fn deleted_ledger_with_only_a_preview_remnant_is_still_ledger_missing() {
    let boxed = WorkedBox::seeded("ledger-deleted-preview");
    std::fs::remove_file(boxed.root.join("archive/ledger.jsonl")).expect("remove ledger");
    std::fs::remove_file(boxed.manifest()).expect("remove manifest");
    std::fs::remove_dir_all(boxed.root.join("archive/raw")).expect("remove raw");
    std::fs::write(
        boxed.root.join("archive/preview/stray.bin"),
        b"no-ledger-no-manifest",
    )
    .expect("stray preview");
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert_eq!(report.archive_issues, [ArchiveIssue::LedgerMissing]);
    assert!(matches!(
        status(&boxed.root),
        Err(CoreError::Archive(ArchiveIssue::LedgerMissing))
    ));
    assert!(matches!(
        entries(&boxed.root),
        Err(CoreError::Archive(ArchiveIssue::LedgerMissing))
    ));
}

#[test]
fn tampered_preview_sidecar_is_caught_by_its_recorded_digest() {
    let boxed = WorkedBox::seeded("preview-tamper");
    std::fs::write(
        boxed
            .root
            .join("archive")
            .join(platenpus_fixtures::PREVIEW_PATH),
        b"tampered-preview-bytes",
    )
    .expect("tamper preview");
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    let matches_preview = |kind: &IssueKind| {
        matches!(kind, IssueKind::AssetHashMismatch { path, .. }
            if path.as_str() == platenpus_fixtures::PREVIEW_PATH)
    };
    assert_eq!(kinds(&report).len(), 1);
    assert!(matches_preview(kinds(&report)[0]), "{report:?}");
}

#[test]
fn tampered_icc_sidecar_is_caught_by_its_recorded_digest() {
    let boxed = WorkedBox::seeded("icc-tamper");
    std::fs::write(
        boxed
            .root
            .join("archive")
            .join(platenpus_fixtures::ICC_PATH),
        b"tampered-icc-bytes",
    )
    .expect("tamper icc");
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    let mismatches: Vec<&platenpus_contracts::RecordId> = report
        .issues
        .iter()
        .filter(|issue| {
            matches!(&issue.kind, IssueKind::AssetHashMismatch { path, .. }
                if path.as_str() == platenpus_fixtures::ICC_PATH)
        })
        .map(|issue| &issue.record_id)
        .collect();
    assert_eq!(
        mismatches.iter().map(|id| id.as_str()).collect::<Vec<_>>(),
        ["cap_front_01", "cap_back_01"]
    );
}

#[test]
fn conflicting_same_capture_retry_is_rejected() {
    let boxed = WorkedBox::seeded("settled-conflict");
    let payload = b"settled-conflict-payload";
    ingest_capture(&boxed, "settled.tif", payload, "cap_settled_conflict");
    let mut different_dimensions =
        ingest(&boxed.root, "settled.tif", payload, "cap_settled_conflict");
    different_dimensions.side = platenpus_contracts::PhysicalSide::Back;
    assert!(matches!(
        ingest_file(&boxed.root, different_dimensions),
        Err(CoreError::Invariant(IssueKind::DuplicateId))
    ));
    let mut different_stamp = ingest(&boxed.root, "settled.tif", payload, "cap_settled_conflict");
    different_stamp.captured_at_utc =
        platenpus_contracts::UtcTimestamp::parse("2026-12-09T08:00:00Z").expect("stamp");
    assert!(matches!(
        ingest_file(&boxed.root, different_stamp),
        Err(CoreError::Invariant(IssueKind::DuplicateId))
    ));
    let replay = ingest_file(
        &boxed.root,
        ingest(&boxed.root, "settled.tif", payload, "cap_settled_conflict"),
    )
    .expect("identical retry");
    assert_eq!(captured(&replay).id.as_str(), "cap_settled_conflict");
}

#[test]
fn settled_capture_retry_with_a_different_pass_index_is_rejected() {
    let boxed = WorkedBox::seeded("settled-pass-index");
    let mut capture = capture_json(&boxed, "cap_settled_pass");
    capture["pass_index"] = serde_json::json!(2);
    append(
        &boxed.root,
        LedgerRecord::from_json(&capture.to_string()).expect("capture"),
    )
    .expect("append settled capture");
    let retried = ingest_file(
        &boxed.root,
        ingest(
            &boxed.root,
            "cap_front_01.tif",
            &std::fs::read(boxed.raw(&boxed.back_sha)).expect("back bytes"),
            "cap_settled_pass",
        ),
    );
    assert!(
        matches!(retried, Err(CoreError::Invariant(IssueKind::DuplicateId))),
        "{retried:?}"
    );
}

#[test]
fn append_rejects_a_capture_whose_icc_sidecar_hash_is_wrong_on_disk() {
    let boxed = WorkedBox::seeded("append-wrong-icc");
    std::fs::write(
        boxed
            .root
            .join("archive")
            .join(platenpus_fixtures::ICC_PATH),
        b"mutated-icc",
    )
    .expect("tamper icc");
    let capture = capture_json(&boxed, "cap_wrong_icc");
    assert!(matches!(
        append(
            &boxed.root,
            LedgerRecord::from_json(&capture.to_string()).expect("capture")
        ),
        Err(CoreError::Invariant(IssueKind::AssetHashMismatch { .. }))
    ));
    assert_eq!(entries(&boxed.root).expect("entries").len(), 17);
}

#[test]
fn identical_bytes_with_different_extensions_deduplicate_to_one_raw_file() {
    let boxed = WorkedBox::seeded("dedup-extensions");
    let a = ingest_capture(&boxed, "a.tif", b"same-bytes-two-names", "cap_ext_a");
    let b = ingest_capture(&boxed, "b.tiff", b"same-bytes-two-names", "cap_ext_b");
    assert_eq!(
        captured(&a).channel_planes[0].path,
        captured(&b).channel_planes[0].path
    );
    assert_eq!(captured(&a).channel_planes[0].original_filename, "a.tif");
    assert_eq!(captured(&b).channel_planes[0].original_filename, "b.tiff");
    let path = captured(&a).channel_planes[0].path.as_str().to_owned();
    assert!(path.starts_with("raw/") && !path.contains('.'), "{path}");
    assert_eq!(
        std::fs::read_dir(boxed.root.join("archive/raw"))
            .expect("raw")
            .count(),
        3
    );
    assert!(verify(&boxed.root, None).expect("verify").ok);
}

#[test]
fn an_extensionless_source_ingests_into_a_digest_only_path() {
    let boxed = WorkedBox::seeded("ingest-extensionless");
    let receipt = ingest_capture(&boxed, "scan", b"no-extension-bytes", "cap_no_extension");
    let record = captured(&receipt);
    assert_eq!(record.channel_planes[0].original_filename, "scan");
    assert_eq!(
        record.channel_planes[0].path.as_str(),
        format!("raw/{}", digest_of(b"no-extension-bytes").hex())
    );
    assert!(verify(&boxed.root, None).expect("verify").ok);
}

#[test]
fn logical_invalidity_in_an_existing_ledger_fails_status_append_and_audited_fast() {
    let boxed = WorkedBox::seeded("audited-invalid");
    seal_malformed(
        &boxed.root,
        &platenpus_fixtures::geometry("geom_p2_rev2", 2, "item_P2", &boxed.front_sha),
    );
    assert!(matches!(
        status(&boxed.root),
        Err(CoreError::Invariant(IssueKind::DuplicateId))
    ));
    assert!(matches!(
        append(
            &boxed.root,
            LedgerRecord::from_json(&platenpus_fixtures::geometry(
                "geom_after_invalid_rev1",
                1,
                "item_after_invalid",
                &boxed.front_sha,
            ))
            .expect("geometry")
        ),
        Err(CoreError::Invariant(IssueKind::DuplicateId))
    ));
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert!(
        report
            .issues
            .iter()
            .any(|issue| issue.kind == IssueKind::DuplicateId),
        "{report:?}"
    );
}

#[cfg(unix)]
#[test]
fn a_ledger_write_failure_after_staging_leaves_a_quarantinable_orphan() {
    let boxed = WorkedBox::seeded("fault-injection");
    let ledger = boxed.root.join("archive/ledger.jsonl");
    let payload = b"fault-injected-payload";
    let digest = digest_of(payload);
    let before = std::fs::read(&ledger).expect("ledger");
    set_mode(&ledger, 0o444);
    let failed = ingest_file(
        &boxed.root,
        ingest(&boxed.root, "fault.tif", payload, "cap_fault"),
    );
    set_mode(&ledger, 0o644);
    assert!(failed.is_err(), "read-only ledger must refuse the append");
    assert_eq!(std::fs::read(&ledger).expect("ledger"), before);

    let orphan = format!("raw/{}", digest.hex());
    assert!(boxed.root.join("archive").join(&orphan).is_file());
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert_eq!(
        archive_kinds(&report),
        [&ArchiveIssue::OrphanAsset {
            path: platenpus_contracts::RelativeAssetPath::new(&orphan).expect("path"),
        }]
    );

    let repaired = repair_manifest(&boxed.root, None).expect("repair");
    assert_eq!(
        repaired.quarantined_assets,
        [
            platenpus_contracts::RelativeAssetPath::new(format!("quarantine/{}", digest.hex()))
                .expect("path")
        ]
    );
    assert!(!boxed.root.join("archive").join(&orphan).exists());
    assert!(verify(&boxed.root, None).expect("verify").ok);
}

#[test]
fn a_future_manifest_version_is_refused_before_strict_parsing() {
    let boxed = WorkedBox::seeded("manifest-probe");
    let anchor = known_anchor(&boxed.root);
    let manifest = stored_manifest(&boxed.root);
    std::fs::write(
        boxed.manifest(),
        serde_json::json!({
            "format_version": 2,
            "head_entry_sha256": manifest.head_entry_sha256,
            "record_count": manifest.record_count,
            "future_field": true,
        })
        .to_string(),
    )
    .expect("manifest");
    let before = std::fs::read(boxed.manifest()).expect("manifest");
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert_eq!(
        report.archive_issues,
        [ArchiveIssue::ManifestVersionUnsupported {
            found: 2,
            expected: 1
        }]
    );
    assert!(matches!(
        repair_manifest(&boxed.root, Some(anchor)),
        Err(CoreError::Archive(
            ArchiveIssue::ManifestVersionUnsupported {
                found: 2,
                expected: 1
            }
        ))
    ));
    assert_eq!(std::fs::read(boxed.manifest()).expect("manifest"), before);
}

#[test]
fn append_retries_idempotently_and_rejects_a_conflicting_payload() {
    let boxed = WorkedBox::seeded("append-idempotent");
    let geometry = platenpus_fixtures::geometry("geom_idem_rev1", 1, "item_idem", &boxed.front_sha);
    let first = append(
        &boxed.root,
        LedgerRecord::from_json(&geometry).expect("geometry"),
    )
    .expect("append");
    let retried = append(
        &boxed.root,
        LedgerRecord::from_json(&geometry).expect("geometry"),
    )
    .expect("idempotent retry after a lost ack");
    assert_eq!(retried, first);
    assert_eq!(retried.sequence, 18);
    let conflicting =
        platenpus_fixtures::geometry("geom_idem_rev1", 1, "item_other", &boxed.front_sha);
    assert!(matches!(
        append(
            &boxed.root,
            LedgerRecord::from_json(&conflicting).expect("geometry")
        ),
        Err(CoreError::Invariant(IssueKind::DuplicateId))
    ));
    assert_eq!(entries(&boxed.root).expect("entries").len(), 18);
    assert!(verify(&boxed.root, None).expect("verify").ok);
}

#[test]
fn a_hand_placed_plane_path_is_refused_and_never_becomes_an_orphan() {
    let boxed = WorkedBox::seeded("plane-addressing");
    std::fs::write(
        boxed.root.join("archive/raw/hand_placed.tif"),
        b"hand bytes",
    )
    .expect("place");
    let mut capture = capture_json(&boxed, "cap_hand_placed");
    capture["channel_planes"][0]["path"] = serde_json::json!("raw/hand_placed.tif");
    assert!(matches!(
        append(
            &boxed.root,
            LedgerRecord::from_json(&capture.to_string()).expect("capture")
        ),
        Err(CoreError::Invariant(
            IssueKind::NonContentAddressedPlane { .. }
        ))
    ));
    assert_eq!(entries(&boxed.root).expect("entries").len(), 17);
    assert!(boxed.root.join("archive/raw/hand_placed.tif").is_file());
    let repaired = repair_manifest(&boxed.root, None).expect("repair");
    assert_eq!(repaired.quarantined_assets.len(), 1);
    assert!(verify(&boxed.root, None).expect("verify").ok);
}

#[test]
fn verify_reports_a_non_content_addressed_plane_sealed_into_the_ledger() {
    let boxed = WorkedBox::seeded("plane-sealed");
    let mut capture = capture_json(&boxed, "cap_plane_sealed");
    capture["channel_planes"][0]["path"] =
        serde_json::json!(platenpus_fixtures::asset_path(&boxed.back_sha));
    let sealed = entries(&boxed.root)
        .expect("entries")
        .last()
        .map(|entry| entry.entry_sha256().clone());
    let entry = LedgerEntry::seal(
        sealed,
        LedgerRecord::from_json(&capture.to_string()).expect("capture"),
    )
    .expect("seal");
    append_raw_line(&boxed.root, &entry);
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert!(
        report.issues.iter().any(|issue| matches!(
            issue.kind,
            IssueKind::NonContentAddressedPlane { ref path }
                if path.as_str() == platenpus_fixtures::asset_path(&boxed.back_sha)
        )),
        "{report:?}"
    );
}

#[test]
fn an_unreferenced_sidecar_outside_raw_is_reported_and_quarantined() {
    let boxed = WorkedBox::seeded("sidecar-orphan");
    std::fs::write(
        boxed.root.join("archive/preview/stale_sidecar.jpg"),
        b"never referenced",
    )
    .expect("sidecar");
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert_eq!(
        archive_kinds(&report),
        [&ArchiveIssue::OrphanAsset {
            path: platenpus_contracts::RelativeAssetPath::new("preview/stale_sidecar.jpg")
                .expect("path"),
        }]
    );
    assert!(report.issues.is_empty());
    let repaired = repair_manifest(&boxed.root, None).expect("repair");
    assert_eq!(
        repaired.quarantined_assets,
        [
            platenpus_contracts::RelativeAssetPath::new("quarantine/stale_sidecar.jpg")
                .expect("path")
        ]
    );
    assert!(
        !boxed
            .root
            .join("archive/preview/stale_sidecar.jpg")
            .exists()
    );
    assert!(verify(&boxed.root, None).expect("verify").ok);
}

#[test]
fn a_subdirectory_inside_raw_is_an_unexpected_directory_that_blocks_repair() {
    let boxed = WorkedBox::seeded("raw-subdir");
    std::fs::create_dir_all(boxed.root.join("archive/raw/subdir")).expect("subdir");
    let manifest = std::fs::read(boxed.manifest()).expect("manifest");
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert_eq!(
        archive_kinds(&report),
        [&ArchiveIssue::UnexpectedDirectory {
            path: platenpus_contracts::RelativeAssetPath::new("raw/subdir").expect("path"),
        }]
    );
    assert!(matches!(
        repair_manifest(&boxed.root, None),
        Err(CoreError::Archive(ArchiveIssue::UnexpectedDirectory { .. }))
    ));
    assert_eq!(std::fs::read(boxed.manifest()).expect("manifest"), manifest);
}

#[test]
fn an_empty_unexpected_archive_directory_is_refused_by_repair() {
    let boxed = WorkedBox::seeded("empty-dir");
    std::fs::create_dir_all(boxed.root.join("archive/scratch")).expect("scratch");
    let manifest = std::fs::read(boxed.manifest()).expect("manifest");
    let report = verify(&boxed.root, None).expect("verify");
    assert!(!report.ok);
    assert_eq!(
        archive_kinds(&report),
        [&ArchiveIssue::UnexpectedDirectory {
            path: platenpus_contracts::RelativeAssetPath::new("scratch").expect("path"),
        }]
    );
    assert!(matches!(
        repair_manifest(&boxed.root, None),
        Err(CoreError::Archive(ArchiveIssue::UnexpectedDirectory { .. }))
    ));
    assert_eq!(std::fs::read(boxed.manifest()).expect("manifest"), manifest);
}

#[test]
fn quarantine_contents_are_never_audited_as_orphans() {
    let boxed = WorkedBox::seeded("quarantine-ignored");
    std::fs::create_dir_all(boxed.root.join("archive/quarantine")).expect("quarantine");
    std::fs::write(
        boxed.root.join("archive/quarantine/old_orphan.tif"),
        b"already quarantined",
    )
    .expect("quarantined file");
    let report = verify(&boxed.root, None).expect("verify");
    assert!(report.ok, "{report:?}");
    assert!(
        repair_manifest(&boxed.root, None)
            .expect("repair")
            .quarantined_assets
            .is_empty()
    );
}

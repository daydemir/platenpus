use platenpus_contracts::{
    AssertionState, AssetDigestRef, ClimbName, ContractError, DestinationKind, Field,
    LogicalItemId, PhysicalSide, PlaneRole, ReceiptStatus, RecordId, RelativeAssetPath, Revision,
    SampleUnit, Sha256Digest,
};
use platenpus_core::{
    ArchiveIssue, ArchiveManifest, AssetFault, AssetIssue, Attachment, CoreError, IssueKind,
    LedgerEntry, LedgerRecord, LedgerRepair, SidecarDir, VerificationIssue, VerificationReport,
    append, append_at, append_batch, append_batch_at, entries, geometry_head, ingest_file, init,
    ledger_head, repair_manifest, status, verify,
};
#[cfg(unix)]
use platenpus_fixtures::set_mode;
use platenpus_fixtures::{
    Fact, WorkedBox, archive_kinds, assertion_record, asset_path, capture_value, captured,
    digest_of, evaluation_record, export_record, geometry, geometry_record, ingest, kinds,
    known_anchor, ledger_records, record_value, remove_asset, render_record, rewrite_ledger,
    sandbox, stored_manifest, tamper, write_manifest,
};
use std::io::ErrorKind;
use std::path::Path;

const SEEDED: usize = 17;

fn item(value: &str) -> LogicalItemId {
    LogicalItemId::new(value).expect("item")
}

fn revision(value: u32) -> Revision {
    Revision::new(value).expect("revision")
}

fn id(value: &str) -> RecordId {
    RecordId::new(value).expect("id")
}

fn path(value: &str) -> RelativeAssetPath {
    RelativeAssetPath::new(value).expect("path")
}

fn digest(seed: &str) -> Sha256Digest {
    Sha256Digest::from_hex(&seed.repeat(64)).expect("digest")
}

fn report(root: &Path) -> VerificationReport {
    verify(root, None).expect("verify")
}

fn seal_all(boxed: &WorkedBox, records: impl IntoIterator<Item = LedgerRecord>) {
    let mut previous = known_anchor(&boxed.root);
    for record in records {
        let entry = LedgerEntry::seal(Some(previous), record).expect("seal");
        previous = entry.entry_sha256().clone();
        boxed.sealed(&entry);
    }
}

fn entry_count(root: &Path) -> usize {
    entries(root).expect("entries").len()
}

fn raw_count(root: &Path) -> usize {
    std::fs::read_dir(root.join("archive/raw"))
        .expect("raw")
        .count()
}

fn rewrite_torn(root: &Path, bytes: &[u8]) {
    let mut text = std::fs::read(root.join("archive/ledger.jsonl")).expect("ledger");
    text.extend_from_slice(bytes);
    std::fs::write(root.join("archive/ledger.jsonl"), text).expect("torn");
}

fn append_record(root: &Path, text: &str) -> Result<(), CoreError> {
    append(root, LedgerRecord::from_json(text).expect("record"), &[]).map(|_| ())
}

fn seal_direct(root: &Path, record: &LedgerRecord) -> LedgerEntry {
    let current = entries(root).expect("entries");
    let previous = current.last().map(|entry| entry.entry_sha256().clone());
    let entry = LedgerEntry::seal(previous, record.clone()).expect("seal");
    let hashes: Vec<Sha256Digest> = current
        .iter()
        .map(|entry| entry.entry_sha256().clone())
        .chain(std::iter::once(entry.entry_sha256().clone()))
        .collect();
    let path = root.join("archive/ledger.jsonl");
    let mut ledger = std::fs::read(&path).expect("ledger");
    ledger.extend_from_slice(serde_json::to_string(&entry).expect("entry").as_bytes());
    ledger.push(b'\n');
    std::fs::write(&path, ledger).expect("ledger");
    std::fs::write(
        root.join("archive/manifest.json"),
        serde_json::to_vec(&ArchiveManifest::from_hashes(&hashes)).expect("manifest"),
    )
    .expect("manifest");
    entry
}

#[test]
fn legacy_self_paired_geometries_verify_retry_idempotently_and_refuse_new_writes() {
    let boxed = WorkedBox::seeded("legacy-self-pair");
    let mut front_request = ingest(
        &boxed.root,
        "self-front.tif",
        b"self-front",
        "cap_self_front",
    );
    front_request.side = PhysicalSide::Front;
    let front_capture = captured(&ingest_file(&boxed.root, front_request).expect("front"));
    let front_sha = front_capture.channel_planes[0].sha256.clone();
    let record = geometry_record(
        "geom_legacy_self",
        1,
        "item_legacy_self",
        Fact::new("cap_front_01", &boxed.front_sha),
        Some(Fact::new("cap_front_01", &boxed.front_sha)),
    );
    let LedgerRecord::Geometry(geometry) = &record else {
        panic!("expected geometry record");
    };
    assert!(geometry.is_self_paired());
    assert!(geometry.confirmed_back_capture().is_none());
    let entry = seal_direct(&boxed.root, &record);
    let sealed_entries = entries(&boxed.root).expect("entries");
    let sealed_ledger = std::fs::read(boxed.ledger()).expect("ledger");
    let report = report(&boxed.root);
    assert!(report.ok, "{report:?}");
    let summary = status(&boxed.root).expect("status");
    assert!(
        summary
            .geometry_revisions_by_item
            .contains_key(&item("item_legacy_self"))
    );
    let head = geometry_head(&boxed.root, &item("item_legacy_self"))
        .expect("geometry head")
        .expect("geometry");
    assert!(head.is_self_paired());

    let appended = append(&boxed.root, record.clone(), &[]).expect("settled append");
    assert_eq!(appended.entry_sha256, *entry.entry_sha256());
    assert_eq!(appended.sequence, sealed_entries.len());
    assert_eq!(appended.record_raw().get(), entry.record_raw().get());
    let batch = append_batch(&boxed.root, vec![record.clone()]).expect("settled batch");
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0].entry_sha256, *entry.entry_sha256());
    assert_eq!(batch[0].sequence, sealed_entries.len());
    assert_eq!(batch[0].record_raw().get(), entry.record_raw().get());
    assert_eq!(entries(&boxed.root).expect("entries"), sealed_entries);
    assert_eq!(
        std::fs::read(boxed.ledger()).expect("ledger"),
        sealed_ledger
    );

    let cases = [
        (
            "append_front",
            "geom_new_self_front",
            "cap_self_front",
            front_sha.clone(),
            false,
        ),
        (
            "batch_front",
            "geom_new_self_front_batch",
            "cap_self_front",
            front_sha,
            true,
        ),
        (
            "append_unknown",
            "geom_new_self_unknown",
            "cap_front_01",
            boxed.front_sha.clone(),
            false,
        ),
        (
            "batch_unknown",
            "geom_new_self_unknown_batch",
            "cap_front_01",
            boxed.front_sha.clone(),
            true,
        ),
    ];
    for (label, geom_id, capture_id, sha, batch) in cases {
        let candidate = geometry_record(
            geom_id,
            1,
            &format!("item_{geom_id}"),
            Fact::new(capture_id, &sha),
            Some(Fact::new(capture_id, &sha)),
        );
        let recorded = if batch {
            append_batch(&boxed.root, vec![candidate]).map(|_| ())
        } else {
            append(&boxed.root, candidate, &[]).map(|_| ())
        };
        assert!(
            matches!(
                &recorded,
                Err(CoreError::Invariant(VerificationIssue {
                    kind: IssueKind::SelfPairedCapture { capture_id: found },
                    ..
                })) if found.as_str() == capture_id
            ),
            "{label}: {recorded:?}"
        );
    }
    assert_eq!(entries(&boxed.root).expect("entries"), sealed_entries);
    assert_eq!(
        std::fs::read(boxed.ledger()).expect("ledger"),
        sealed_ledger
    );
}

#[test]
fn geometry_appends_reject_contradictory_physical_sides_but_allow_unknown() {
    let boxed = WorkedBox::seeded("side-invariant");
    assert!(boxed.report().ok);
    let mut front_request = ingest(
        &boxed.root,
        "side-front.tif",
        b"side-front",
        "cap_side_front",
    );
    front_request.side = PhysicalSide::Front;
    let front = captured(&ingest_file(&boxed.root, front_request).expect("front"));
    let mut wrong_request = ingest(
        &boxed.root,
        "side-wrong.tif",
        b"side-wrong",
        "cap_side_wrong",
    );
    wrong_request.side = PhysicalSide::Front;
    let wrong = captured(&ingest_file(&boxed.root, wrong_request).expect("wrong"));
    let mut back_request = ingest(&boxed.root, "side-back.tif", b"side-back", "cap_side_back");
    back_request.side = PhysicalSide::Back;
    let back = captured(&ingest_file(&boxed.root, back_request).expect("back"));
    let front_sha = front.channel_planes[0].sha256.clone();
    let wrong_sha = wrong.channel_planes[0].sha256.clone();
    let back_sha = back.channel_planes[0].sha256.clone();
    let before = entry_count(&boxed.root);
    let refused = append(
        &boxed.root,
        geometry_record(
            "geom_side_wrong_back",
            1,
            "item_side_wrong_back",
            Fact::new("cap_side_front", &front_sha),
            Some(Fact::new("cap_side_wrong", &wrong_sha)),
        ),
        &[],
    );
    assert!(matches!(
        refused,
        Err(CoreError::Invariant(VerificationIssue {
            kind: IssueKind::ContradictoryPhysicalSide {
                capture_id,
                side: PhysicalSide::Front,
            },
            ..
        })) if capture_id.as_str() == "cap_side_wrong"
    ));
    let refused_front = append_batch(
        &boxed.root,
        vec![geometry_record(
            "geom_side_wrong_front",
            1,
            "item_side_wrong_front",
            Fact::new("cap_side_back", &back_sha),
            None,
        )],
    )
    .expect_err("wrong front side in batch");
    assert!(matches!(
        refused_front,
        CoreError::Invariant(VerificationIssue {
            kind: IssueKind::ContradictoryPhysicalSide {
                capture_id,
                side: PhysicalSide::Back,
            },
            ..
        }) if capture_id.as_str() == "cap_side_back"
    ));
    assert_eq!(entry_count(&boxed.root), before);
    let unknown = captured(
        &ingest_file(
            &boxed.root,
            ingest(
                &boxed.root,
                "side-unknown.tif",
                b"side-unknown",
                "cap_side_unknown",
            ),
        )
        .expect("unknown"),
    );
    let allowed = geometry_record(
        "geom_side_unknown",
        1,
        "item_side_unknown",
        Fact::new("cap_side_front", &front_sha),
        Some(Fact::new(
            "cap_side_unknown",
            &unknown.channel_planes[0].sha256,
        )),
    );
    append(&boxed.root, allowed, &[]).expect("unknown side is allowed");
    assert!(verify(&boxed.root, None).expect("verify").ok);
}

#[test]
fn status_counts_every_contract() {
    let boxed = WorkedBox::seeded("status");
    let summary = boxed.summary();
    assert_eq!(summary.capture_count, 2);
    assert_eq!(summary.preserved_blank_backs, 1);
    assert_eq!(summary.evaluation_runs, 1);
    assert_eq!(
        summary
            .logical_item_ids
            .iter()
            .map(LogicalItemId::as_str)
            .collect::<Vec<_>>(),
        ["item_P1", "item_P2", "item_P3"]
    );
    assert_eq!(
        summary.geometry_revisions_by_item,
        std::collections::BTreeMap::from([
            (item("item_P1"), vec![revision(1)]),
            (item("item_P2"), vec![revision(1), revision(2)]),
            (item("item_P3"), vec![revision(1)]),
        ])
    );
    assert_eq!(
        summary.assertions_by_state,
        std::collections::BTreeMap::from([
            (AssertionState::Confirmed, 3),
            (AssertionState::Suggested, 1),
        ])
    );
    assert_eq!(
        summary.export_receipts_by_status,
        std::collections::BTreeMap::from([(ReceiptStatus::Reconciled, 1)])
    );
}

#[test]
fn worked_box_verifies_and_round_trips_every_record() {
    let boxed = WorkedBox::seeded("verify-clean");
    let found = boxed.report();
    assert!(found.ok, "{found:?}");
    assert_eq!(found.records_checked, SEEDED);
    assert_eq!(found.record_count, SEEDED);
    assert_eq!(
        found.head_entry_sha256.as_ref(),
        boxed.entries().last().map(LedgerEntry::entry_sha256)
    );
    assert!(!found.anchored);
    assert_eq!(found.assets_checked, 7);
    assert_eq!(found.logical_items_checked, 3);
    assert!(found.issues.is_empty() && found.archive_issues.is_empty());
    assert_eq!(boxed.summary().head_entry_sha256, found.head_entry_sha256);

    let stored = boxed.records();
    for entry in boxed.entries() {
        let record = stored
            .iter()
            .find(|record| record.id() == &entry_id(&entry))
            .expect("record");
        assert_eq!(
            record.to_raw().expect("raw").get(),
            entry.record_raw().get()
        );
        assert_eq!(record.validate(), Ok(()));
    }
    let evaluation = stored
        .iter()
        .find_map(|record| match record {
            LedgerRecord::Evaluation(record) => Some(record.as_ref()),
            _ => None,
        })
        .expect("evaluation run");
    assert_eq!(evaluation.climb_name, ClimbName::Crop);
    assert_eq!(evaluation.sample_unit, SampleUnit::Bed);
    assert_eq!(
        evaluation.scores.per_stratum.as_ref().map(|map| map.len()),
        Some(1)
    );
}

fn entry_id(entry: &LedgerEntry) -> RecordId {
    LedgerRecord::from_json(entry.record_raw().get())
        .expect("record")
        .id()
        .clone()
}

#[test]
fn verify_declares_its_anchor_and_status_declares_the_same_head() {
    let boxed = WorkedBox::seeded("anchor-declared");
    let head = known_anchor(&boxed.root);
    let unanchored = boxed.report();
    assert!(!unanchored.anchored);
    assert_eq!(unanchored.head_entry_sha256.as_ref(), Some(&head));
    let anchored = verify(&boxed.root, Some(head.clone())).expect("anchored verify");
    assert!(anchored.anchored);
    assert!(anchored.ok, "{anchored:?}");
    assert_eq!(anchored.head_entry_sha256, Some(head.clone()));
    assert_eq!(boxed.summary().head_entry_sha256, Some(head));
}

#[test]
fn status_reports_only_the_measured_head_state() {
    let boxed = WorkedBox::seeded("head-only");
    let unpair = geometry("geom_p3_rev2", 2, "item_P3", &boxed.front_sha)
        .replace("\"paired_blank\"", "\"paired_confirmed\"");
    append_record(&boxed.root, &unpair).expect("append unpaired revision");
    assert_eq!(boxed.summary().preserved_blank_backs, 0);
    assert!(boxed.report().ok);
}

#[test]
fn every_failing_asset_kind_is_reported_apart() {
    let tampered = WorkedBox::seeded("tamper-asset");
    let asset = tampered.raw(&tampered.back_sha);
    let mut bytes = std::fs::read(&asset).expect("read");
    bytes.push(1);
    tamper(&asset, &bytes);
    assert_eq!(
        kinds(&report(&tampered.root)),
        [&IssueKind::Asset(AssetIssue {
            path: path(&asset_path(&tampered.back_sha)),
            fault: AssetFault::HashMismatch {
                found: digest_of(&bytes),
            },
        })]
    );

    let missing = WorkedBox::seeded("missing");
    remove_asset(&missing.raw(&missing.front_sha));
    assert_eq!(
        kinds(&report(&missing.root)),
        [&IssueKind::Asset(AssetIssue {
            path: path(&asset_path(&missing.front_sha)),
            fault: AssetFault::Missing,
        })]
    );

    let not_regular = WorkedBox::seeded("unreadable");
    let in_place = not_regular.raw(&not_regular.front_sha);
    remove_asset(&in_place);
    std::fs::create_dir(&in_place).expect("directory in place of asset");
    let found = report(&not_regular.root);
    assert!(found.issues.iter().any(|issue| matches!(
        issue.kind,
        IssueKind::Asset(AssetIssue {
            fault: AssetFault::NotRegularFile,
            ..
        })
    )));
    assert!(!found.issues.iter().any(|issue| matches!(
        issue.kind,
        IssueKind::Asset(AssetIssue {
            fault: AssetFault::Missing,
            ..
        })
    )));
}

#[cfg(unix)]
#[test]
fn an_unreadable_regular_asset_is_reported_as_unreadable() {
    let boxed = WorkedBox::seeded("asset-unreadable");
    let asset = boxed.raw(&boxed.front_sha);
    set_mode(&asset, 0o000);
    let found = boxed.report();
    set_mode(&asset, 0o444);
    assert!(found.issues.iter().any(|issue| matches!(
        issue.kind,
        IssueKind::Asset(AssetIssue {
            fault: AssetFault::Unreadable { .. },
            ..
        })
    )));
    assert!(!found.issues.iter().any(|issue| matches!(
        issue.kind,
        IssueKind::Asset(AssetIssue {
            fault: AssetFault::NotRegularFile,
            ..
        })
    )));
}

#[test]
fn orphan_assets_are_reported_then_quarantined() {
    let boxed = WorkedBox::seeded("orphan-scan");
    std::fs::write(
        boxed.root.join("archive/raw/decafbad.tif"),
        b"never referenced",
    )
    .expect("stray");
    let found = boxed.report();
    assert_eq!(
        archive_kinds(&found),
        [&ArchiveIssue::OrphanAsset {
            path: path("raw/decafbad.tif"),
        }]
    );
    assert!(found.issues.is_empty());

    std::fs::create_dir_all(boxed.root.join("archive/preview")).expect("preview");
    std::fs::write(
        boxed.root.join("archive/preview/stale_sidecar"),
        b"never referenced",
    )
    .expect("sidecar");
    let repaired = boxed.repair().expect("repair");
    assert_eq!(
        repaired
            .quarantined_assets
            .iter()
            .map(|asset| (asset.path.clone(), asset.sha256.clone()))
            .collect::<Vec<_>>(),
        [
            (
                path("quarantine/stale_sidecar"),
                digest_of(b"never referenced"),
            ),
            (
                path("quarantine/decafbad.tif"),
                digest_of(b"never referenced"),
            ),
        ]
    );
    assert!(boxed.report().ok);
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
    assert_eq!(
        captured(&receipt).channel_planes[0]
            .original_filename
            .as_str(),
        "later.tif"
    );
    assert_eq!(boxed.summary().capture_count, 3);
    assert_eq!(
        boxed.report().archive_issues,
        [ArchiveIssue::OrphanAsset {
            path: path(".manifest.json.9999.0.tmp"),
        }]
    );
    assert_eq!(boxed.repair().expect("repair").quarantined_assets.len(), 1);
    assert!(boxed.report().ok);
}

#[test]
fn ledger_bytes_are_the_sole_chain_of_trust() {
    let injected = WorkedBox::seeded("inject");
    rewrite_ledger(&injected.root, |mut lines| {
        let needle = "\"id\":\"geom_p1_rev1\"";
        lines[2] = lines[2].replacen(needle, &format!("\"note\":\"x\",{needle}"), 1);
        lines
    });
    let found = report(&injected.root).archive_issues;
    assert_eq!(
        found[..2],
        [
            ArchiveIssue::ChainMismatch { line: 3 },
            ArchiveIssue::UnparseableEntry { line: 3 },
        ]
    );
    assert!(
        found
            .iter()
            .any(|issue| matches!(issue, ArchiveIssue::ManifestMismatch { .. })),
        "a head that stops before the manifest can never be blessed: {found:?}"
    );

    let reformatted = WorkedBox::seeded("reformat");
    rewrite_ledger(&reformatted.root, |mut lines| {
        lines[2] = lines[2].replacen("\"rotation_deg\":-0.15", "\"rotation_deg\":-0.150", 1);
        lines
    });
    let found = report(&reformatted.root).archive_issues;
    assert_eq!(found[0], ArchiveIssue::ChainMismatch { line: 3 });
    assert!(
        found
            .iter()
            .any(|issue| matches!(issue, ArchiveIssue::ManifestMismatch { .. })),
        "{found:?}"
    );

    let swapped = WorkedBox::seeded("swap");
    rewrite_ledger(&swapped.root, |mut lines| {
        lines.swap(2, 3);
        lines
    });
    let found = report(&swapped.root).archive_issues;
    assert_eq!(
        found[..3],
        [
            ArchiveIssue::ChainMismatch { line: 3 },
            ArchiveIssue::ChainMismatch { line: 4 },
            ArchiveIssue::ChainMismatch { line: 5 },
        ]
    );
    assert!(
        found
            .iter()
            .any(|issue| matches!(issue, ArchiveIssue::ManifestMismatch { .. })),
        "{found:?}"
    );
}

#[test]
fn a_post_unparseable_tamper_is_still_caught() {
    let boxed = WorkedBox::seeded("tamper-after-unparseable");
    rewrite_ledger(&boxed.root, |mut lines| {
        lines[2] = "{\"not\":\"a ledger entry\"}".to_owned();
        lines[3] = lines[3].replacen("\"rotation_deg\":-14.0", "\"rotation_deg\":-13.0", 1);
        lines
    });
    let found = boxed.report().archive_issues;
    assert!(
        found.contains(&ArchiveIssue::UnparseableEntry { line: 3 }),
        "{found:?}"
    );
    assert!(
        found.contains(&ArchiveIssue::ChainMismatch { line: 4 }),
        "{found:?}"
    );
}

#[test]
fn a_torn_ledger_tail_is_detected_then_truncated_into_quarantine() {
    for (label, tail, expected_bytes) in [
        (
            "torn-tail",
            b"{\"prev_entry_sha256\":null,\"entry_sha256\":\"sha256:".as_slice(),
            0,
        ),
        ("zeroed-pages", b"", 65),
    ] {
        let boxed = WorkedBox::seeded(label);
        let before = std::fs::read(boxed.ledger()).expect("ledger");
        let byte_offset = before.len() as u64;
        let mut text = before.clone();
        let quarantined_tail = match tail.is_empty() {
            true => [0u8; 64]
                .iter()
                .copied()
                .chain(b"\n".iter().copied())
                .collect(),
            false => tail.to_vec(),
        };
        text.extend_from_slice(&quarantined_tail);
        std::fs::write(boxed.ledger(), &text).expect("torn");
        let found = boxed.report();
        assert_eq!(
            found.archive_issues,
            [ArchiveIssue::TornLedgerTail {
                line: SEEDED + 1,
                byte_offset,
            }],
            "{label}"
        );
        assert_eq!(found.records_checked, SEEDED);
        let repaired = boxed.repair().expect("repair");
        let expected_len = match expected_bytes {
            0 => tail.len() as u64,
            bytes => bytes,
        };
        assert_eq!(
            repaired.ledger_action,
            LedgerRepair::Truncated {
                byte_offset,
                bytes: expected_len,
                quarantined: AssetDigestRef {
                    path: path(&format!("quarantine/ledger-tail-{byte_offset}.bin")),
                    sha256: digest_of(&quarantined_tail),
                },
            },
            "{label}"
        );
        assert_eq!(
            std::fs::read(boxed.ledger()).expect("ledger"),
            before,
            "{label}"
        );
        let quarantined = boxed
            .root
            .join("archive/quarantine")
            .join(format!("ledger-tail-{byte_offset}.bin"));
        assert_eq!(
            std::fs::read(&quarantined).expect("quarantined tail").len() as u64,
            expected_len
        );
        assert!(boxed.ok());
    }
}

#[test]
fn a_tampered_terminated_entry_beyond_the_head_is_never_truncated() {
    let boxed = WorkedBox::seeded("unlinked-tail");
    let sealed = LedgerEntry::seal(
        Some(known_anchor(&boxed.root)),
        LedgerRecord::from_json(&geometry(
            "geom_tail_rev1",
            1,
            "item_tail",
            &boxed.front_sha,
        ))
        .expect("record"),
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
    rewrite_torn(&boxed.root, &tail);
    let found = boxed.report();
    assert!(
        found
            .archive_issues
            .contains(&ArchiveIssue::ChainMismatch { line: SEEDED + 1 }),
        "{found:?}"
    );
    assert!(
        !found
            .archive_issues
            .iter()
            .any(|issue| matches!(issue, ArchiveIssue::TornLedgerTail { .. })),
        "a terminated entry must never be truncatable: {found:?}"
    );
    assert_eq!(found.records_checked, SEEDED + 1);

    let before = std::fs::read(boxed.ledger()).expect("ledger");
    assert!(matches!(
        repair_manifest(&boxed.root, None),
        Err(CoreError::Archive(ArchiveIssue::ChainMismatch { line })) if line == SEEDED + 1
    ));
    assert_eq!(std::fs::read(boxed.ledger()).expect("ledger"), before);
}

#[test]
fn every_tampered_sidecar_is_caught_by_its_recorded_digest() {
    let preview = WorkedBox::seeded("preview-tamper");
    tamper(
        &preview.root.join("archive").join(&preview.preview_path),
        b"tampered-preview-bytes",
    );
    assert_eq!(
        kinds(&preview.report()),
        [&IssueKind::Asset(AssetIssue {
            path: path(&preview.preview_path),
            fault: AssetFault::HashMismatch {
                found: digest_of(b"tampered-preview-bytes"),
            },
        })]
    );
}

#[test]
fn missing_sidecars_and_payloads_are_reported_by_record() {
    let sidecar = WorkedBox::seeded("sidecar-missing");
    for path in [
        sidecar
            .root
            .join("archive")
            .join(platenpus_fixtures::icc_path()),
        sidecar.root.join("archive").join(&sidecar.preview_path),
    ] {
        remove_asset(&path);
    }
    let expected = [
        ("cap_front_01", platenpus_fixtures::icc_path()),
        ("cap_back_01", platenpus_fixtures::icc_path()),
        ("ren_p1_rev1", sidecar.preview_path.clone()),
    ];
    assert_eq!(
        report(&sidecar.root).issues,
        expected
            .into_iter()
            .map(|(record, relative)| VerificationIssue::new(
                id(record),
                IssueKind::Asset(AssetIssue {
                    path: path(&relative),
                    fault: AssetFault::Missing,
                }),
            ))
            .collect::<Vec<_>>()
    );

    let payload = WorkedBox::seeded("payload-missing");
    let payload_path = payload.root.join("archive").join(&payload.payload_path);
    remove_asset(&payload_path);
    assert_eq!(
        report(&payload.root).issues,
        ["exp_gp_p2_attempt1", "exp_gp_p2_attempt2_reconciled"]
            .into_iter()
            .map(|record| VerificationIssue::new(
                id(record),
                IssueKind::Asset(AssetIssue {
                    path: path(&payload.payload_path),
                    fault: AssetFault::Missing,
                }),
            ))
            .collect::<Vec<_>>()
    );

    let hash = WorkedBox::seeded("payload-mismatch");
    tamper(&payload_path_in(&hash), b"tampered-export-payload");
    let found = report(&hash.root);
    let mismatched = kinds(&found);
    assert_eq!(mismatched.len(), 2);
    for kind in mismatched {
        assert!(
            matches!(kind, IssueKind::Asset(AssetIssue {
                path,
                fault: AssetFault::HashMismatch { .. },
            }) if path.as_str() == hash.payload_path),
            "{kind:?}"
        );
    }
}

fn payload_path_in(boxed: &WorkedBox) -> std::path::PathBuf {
    boxed.root.join("archive").join(&boxed.payload_path)
}

#[test]
fn every_manifest_damage_kind_is_named() {
    let boxed = WorkedBox::seeded("manifest-damage");
    let manifest = stored_manifest(&boxed.root);
    write_manifest(&boxed.root, 1, Some(&digest("8")), manifest.record_count);
    assert!(matches!(
        boxed.report().archive_issues.as_slice(),
        [ArchiveIssue::ManifestMismatch { .. }]
    ));
    let before = std::fs::read(boxed.manifest()).expect("manifest");
    assert!(matches!(
        boxed.repair(),
        Err(CoreError::Archive(ArchiveIssue::ManifestMismatch { .. }))
    ));
    assert_eq!(std::fs::read(boxed.manifest()).expect("manifest"), before);

    let future = WorkedBox::seeded("manifest-version");
    write_manifest(
        &future.root,
        2,
        manifest.head_entry_sha256.as_ref(),
        manifest.record_count,
    );
    let unsupported = [ArchiveIssue::ManifestVersionUnsupported {
        found: 2,
        expected: 1,
    }];
    assert_eq!(future.report().archive_issues, unsupported);
    let refused = |result: Result<(), CoreError>| {
        matches!(
            result,
            Err(CoreError::Archive(
                ArchiveIssue::ManifestVersionUnsupported { .. }
            ))
        )
    };
    assert!(refused(future.summary_result().map(|_| ())));
    assert!(refused(future.entries_result().map(|_| ())));

    let missing = WorkedBox::seeded("manifest-missing-file");
    std::fs::remove_file(missing.manifest()).expect("remove");
    assert_eq!(
        missing.report().archive_issues,
        [ArchiveIssue::ManifestMissing]
    );

    for (label, contents) in [
        ("manifest-corrupt", b"{not json".to_vec()),
        (
            "manifest-unknown",
            serde_json::to_vec(&serde_json::json!({
                "format_version": 1,
                "head_entry_sha256": manifest.head_entry_sha256,
                "record_count": manifest.record_count,
                "note": "x",
            }))
            .expect("json"),
        ),
    ] {
        let damaged = WorkedBox::seeded(label);
        std::fs::write(damaged.manifest(), contents).expect("write");
        assert!(
            matches!(
                damaged.report().archive_issues.as_slice(),
                [ArchiveIssue::ManifestUnreadable { .. }]
            ),
            "{label}"
        );
        assert!(matches!(
            damaged.summary_result(),
            Err(CoreError::Archive(ArchiveIssue::ManifestUnreadable { .. }))
        ));
    }
}

#[test]
fn a_missing_or_unreadable_manifest_is_rebuilt_only_with_a_known_anchor() {
    let boxed = WorkedBox::seeded("manifest-anchor");
    let manifest = stored_manifest(&boxed.root);
    let anchor = known_anchor(&boxed.root);
    let ledger = std::fs::read(boxed.ledger()).expect("ledger");
    for damage in ["missing", "unreadable"] {
        match damage {
            "missing" => std::fs::remove_file(boxed.manifest()).expect("remove manifest"),
            _ => std::fs::write(boxed.manifest(), b"{not json").expect("corrupt manifest"),
        }
        assert!(matches!(
            status(&boxed.root),
            Err(CoreError::Archive(
                ArchiveIssue::ManifestMissing | ArchiveIssue::ManifestUnreadable { .. }
            ))
        ));
        assert!(matches!(
            repair_manifest(&boxed.root, None),
            Err(CoreError::Archive(ArchiveIssue::AnchorRequired))
        ));
        assert!(matches!(
            repair_manifest(&boxed.root, Some(digest("d"))),
            Err(CoreError::Archive(ArchiveIssue::AnchorMissing { .. }))
        ));
        let repaired = repair_manifest(&boxed.root, Some(anchor.clone())).expect("repair");
        assert_eq!(repaired.manifest, manifest);
        assert_eq!(repaired.ledger_action, LedgerRepair::None);
        assert!(boxed.report().ok);
        std::fs::write(
            boxed.manifest(),
            serde_json::to_vec(&manifest).expect("json"),
        )
        .expect("restore manifest");
        std::fs::write(boxed.ledger(), &ledger).expect("restore ledger");
    }
}

#[test]
fn a_rolled_back_ledger_is_refused_by_every_reader_and_writer() {
    let boxed = WorkedBox::seeded("rollback");
    rewrite_ledger(&boxed.root, |mut lines| {
        lines.pop();
        lines
    });
    let mismatch = |result: Result<(), CoreError>| {
        matches!(
            result,
            Err(CoreError::Archive(ArchiveIssue::ManifestMismatch { .. }))
        )
    };
    assert!(mismatch(status(&boxed.root).map(|_| ())));
    assert!(mismatch(entries(&boxed.root).map(|_| ())));
    assert!(mismatch(
        ingest_file(
            &boxed.root,
            ingest(&boxed.root, "rollback.tif", b"payload", "cap_rollback")
        )
        .map(|_| ())
    ));
    assert!(mismatch(append_record(
        &boxed.root,
        &geometry("geom_roll_rev1", 1, "item_roll", &boxed.front_sha)
    )));
    let original = std::fs::read_to_string(boxed.manifest()).expect("manifest");
    assert!(mismatch(repair_manifest(&boxed.root, None).map(|_| ())));
    assert_eq!(
        std::fs::read_to_string(boxed.manifest()).expect("manifest"),
        original
    );
    assert_eq!(raw_count(&boxed.root), 2);
}

#[test]
fn a_damaged_archive_refuses_an_attached_append_before_any_byte_is_written() {
    for label in ["rollback", "future"] {
        let boxed = WorkedBox::seeded(&format!("attach-preflight-{label}"));
        let hashes: Vec<Sha256Digest> = boxed
            .entries()
            .iter()
            .map(|entry| entry.entry_sha256().clone())
            .collect();
        let damage = match label {
            "rollback" => {
                rewrite_ledger(&boxed.root, |mut lines| {
                    lines.pop();
                    lines
                });
                ArchiveIssue::ManifestMismatch {
                    expected_head: hashes.last().cloned(),
                    found_head: hashes.get(SEEDED - 2).cloned(),
                    expected_count: SEEDED,
                    found_count: SEEDED - 1,
                }
            }
            _ => {
                write_manifest(&boxed.root, 2, None, 0);
                ArchiveIssue::ManifestVersionUnsupported {
                    found: 2,
                    expected: 1,
                }
            }
        };
        let before = staging_snapshot(&boxed.root);
        let source =
            platenpus_fixtures::sidecar_source(&boxed.root, "fresh-preview.jpg", b"never-staged");
        let record = platenpus_fixtures::render_record(
            "ren_attach_preflight",
            9,
            "item_P1",
            "cap_front_01",
            &boxed.front_sha,
            1,
        );
        let refused = append(
            &boxed.root,
            record,
            &[Attachment::new(SidecarDir::Preview, &source)],
        );
        match refused {
            Err(CoreError::Archive(issue)) => assert_eq!(issue, damage, "{label}"),
            other => panic!("{label}: a damaged archive must refuse the append: {other:?}"),
        }
        assert_eq!(staging_snapshot(&boxed.root), before, "{label}");
    }
}

fn staging_snapshot(root: &Path) -> Vec<(String, u64)> {
    let mut found = Vec::new();
    for name in ["raw", "profiles", "preview", "export_spool"] {
        let listing = match std::fs::read_dir(root.join("archive").join(name)) {
            Ok(listing) => listing,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => panic!("staging directory {name} is unreadable: {error}"),
        };
        for entry in listing.flatten() {
            let path = entry.path();
            let file = path
                .file_name()
                .map(|value| value.to_string_lossy().into_owned())
                .expect("staged entry name");
            let bytes = std::fs::metadata(&path).expect("staged metadata").len();
            found.push((format!("{name}/{file}"), bytes));
        }
    }
    found.sort();
    found
}

#[test]
fn a_damaged_archive_refuses_ingest_before_any_source_is_hashed_or_written() {
    for label in ["rollback", "future"] {
        let boxed = WorkedBox::seeded(&format!("ingest-preflight-{label}"));
        let hashes: Vec<Sha256Digest> = boxed
            .entries()
            .iter()
            .map(|entry| entry.entry_sha256().clone())
            .collect();
        let damage = match label {
            "rollback" => {
                rewrite_ledger(&boxed.root, |mut lines| {
                    lines.pop();
                    lines
                });
                ArchiveIssue::ManifestMismatch {
                    expected_head: hashes.last().cloned(),
                    found_head: hashes.get(SEEDED - 2).cloned(),
                    expected_count: SEEDED,
                    found_count: SEEDED - 1,
                }
            }
            _ => {
                write_manifest(&boxed.root, 2, None, 0);
                ArchiveIssue::ManifestVersionUnsupported {
                    found: 2,
                    expected: 1,
                }
            }
        };
        let before = staging_snapshot(&boxed.root);
        let refused = ingest_file(
            &boxed.root,
            ingest(&boxed.root, "later.tif", b"never-ingested", "cap_later"),
        );
        match refused {
            Err(CoreError::Archive(issue)) => assert_eq!(issue, damage, "{label}"),
            other => panic!("{label}: a damaged archive must refuse the ingest: {other:?}"),
        }
        assert_eq!(staging_snapshot(&boxed.root), before, "{label}");
    }
}

#[test]
fn init_refuses_overwrites_dirty_archives_and_tolerates_its_lock() {
    let ledger = sandbox("init-ledger");
    std::fs::create_dir_all(ledger.join("archive/raw")).expect("archive");
    std::fs::write(ledger.join("archive/ledger.jsonl"), b"{\"sealed\":true}\n").expect("ledger");
    assert!(matches!(
        init(&ledger),
        Err(CoreError::AlreadyInitialized(_))
    ));
    assert_eq!(
        std::fs::read_to_string(ledger.join("archive/ledger.jsonl")).expect("ledger"),
        "{\"sealed\":true}\n"
    );

    let manifest_behind = sandbox("init-manifest");
    std::fs::create_dir_all(manifest_behind.join("archive/raw")).expect("archive");
    std::fs::write(manifest_behind.join("archive/raw/stray.tif"), b"stray").expect("stray");
    std::fs::write(manifest_behind.join("archive/manifest.json"), b"{}").expect("manifest");
    assert!(matches!(
        init(&manifest_behind),
        Err(CoreError::AlreadyInitialized(_))
    ));

    let dirty = sandbox("init-dirty");
    std::fs::create_dir_all(dirty.join("archive/raw")).expect("archive");
    std::fs::write(dirty.join("archive/raw/stray.tif"), b"stray").expect("stray");
    assert!(matches!(init(&dirty), Err(CoreError::DirtyArchive(_))));

    let locked = sandbox("init-lock");
    std::fs::create_dir_all(locked.join("archive")).expect("archive");
    std::fs::write(locked.join("archive/.lock"), b"").expect("lock");
    assert!(init(&locked).is_ok());
    assert!(locked.join("archive/ledger.jsonl").is_file());
    assert!(locked.join("archive/raw").is_dir());

    let rejected = sandbox("init-rejected-lock");
    std::fs::create_dir_all(rejected.join("archive/raw")).expect("archive");
    std::fs::write(rejected.join("archive/raw/stray.tif"), b"stray").expect("stray");
    assert!(matches!(init(&rejected), Err(CoreError::DirtyArchive(_))));
    assert!(
        !rejected.join("archive/.lock").exists(),
        "a rejected dirty archive must never be polluted with .lock"
    );

    let empty = sandbox("init-empty");
    assert!(matches!(status(&empty), Err(CoreError::NotInitialized(_))));
    assert!(matches!(
        verify(&empty, None),
        Err(CoreError::NotInitialized(_))
    ));
    for root in [ledger, manifest_behind, dirty, locked, rejected, empty] {
        let _ = std::fs::remove_dir_all(root);
    }
}

#[test]
fn a_corrupt_ledger_fails_reads_and_writes_fast() {
    let boxed = WorkedBox::seeded("status-corrupt");
    rewrite_ledger(&boxed.root, |mut lines| {
        lines[2] = "{\"not\":\"a ledger entry\"}".to_owned();
        lines
    });
    let unparseable = |result: Result<(), CoreError>| {
        matches!(
            result,
            Err(CoreError::Archive(ArchiveIssue::UnparseableEntry {
                line: 3
            }))
        )
    };
    assert!(unparseable(boxed.summary_result().map(|_| ())));
    assert!(unparseable(boxed.entries_result().map(|_| ())));
}

#[test]
fn ingest_is_content_addressed_and_rejects_duplicate_ids() {
    let boxed = WorkedBox::seeded("ingest");
    let first = ingest_file(
        &boxed.root,
        ingest(&boxed.root, "scan.tif", b"abc", "cap_ingest_01"),
    )
    .expect("ingest");
    let plane = captured(&first).channel_planes[0].clone();
    assert_eq!(
        plane.sha256.as_str(),
        "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(
        plane.path.as_str(),
        "raw/ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(plane.original_filename.as_str(), "scan.tif");

    let twin = ingest_file(
        &boxed.root,
        ingest(&boxed.root, "scan.tif", b"different bytes", "cap_ingest_02"),
    )
    .expect("second ingest");
    let twin_plane = captured(&twin).channel_planes[0].clone();
    assert_ne!(twin_plane.path, plane.path);
    assert_eq!(twin_plane.original_filename, plane.original_filename);

    let retried = ingest_file(
        &boxed.root,
        ingest(&boxed.root, "scan.tif", b"abc", "cap_ingest_01"),
    )
    .expect("idempotent retry after a lost ack");
    assert_eq!(retried.entry_sha256, first.entry_sha256);
    assert_eq!(retried.sequence, first.sequence);
    assert_eq!(retried.record_raw().get(), first.record_raw().get());

    assert!(matches!(
        ingest_file(
            &boxed.root,
            ingest(&boxed.root, "other.tif", b"other bytes", "cap_ingest_01")
        ),
        Err(CoreError::Invariant(VerificationIssue {
            kind: IssueKind::DuplicateId,
            ..
        }))
    ));
    assert!(boxed.report().ok);
}

#[test]
fn identical_bytes_are_deduplicated_into_one_raw_file() {
    let boxed = WorkedBox::seeded("dedup");
    let same = [("a.tif", "cap_ext_a"), ("b.tiff", "cap_ext_b")];
    let receipts: Vec<_> = same
        .iter()
        .map(|(name, capture)| {
            ingest_file(
                &boxed.root,
                ingest(&boxed.root, name, b"same-bytes-two-names", capture),
            )
            .expect("ingest")
        })
        .collect();
    let planes: Vec<_> = receipts
        .iter()
        .map(|receipt| captured(receipt).channel_planes[0].clone())
        .collect();
    assert_eq!(planes[0].path, planes[1].path);
    assert_eq!(planes[0].original_filename.as_str(), "a.tif");
    assert_eq!(planes[1].original_filename.as_str(), "b.tiff");
    let stored = planes[0].path.as_str();
    assert!(
        stored.starts_with("raw/") && !stored.contains('.'),
        "{stored}"
    );
    assert_eq!(raw_count(&boxed.root), 3);
    assert!(boxed.report().ok);
    assert_eq!(boxed.summary().capture_count, 4);
}

#[test]
fn intra_call_duplicate_bytes_are_deduplicated_without_orphans() {
    let boxed = WorkedBox::seeded("intra-call-dedup");
    let mut request = ingest(&boxed.root, "pair.tif", b"pair-bytes", "cap_pair");
    request.ir_plane = Some(request.source_path.clone());
    let receipt = ingest_file(&boxed.root, request).expect("dual-plane ingest");
    let planes = captured(&receipt).channel_planes;
    assert_eq!(planes.len(), 2);
    assert_eq!(planes[0].path, planes[1].path);
    assert_eq!(planes[0].sha256, planes[1].sha256);
    assert_eq!(
        raw_count(&boxed.root),
        3,
        "identical source and IR bytes share one content address"
    );

    let payload_sha = digest_of(b"shared-payload-bytes");
    let payload = platenpus_fixtures::sidecar_source(
        &boxed.root,
        "shared-payload.jpg",
        b"shared-payload-bytes",
    );
    let attachment = Attachment::new(SidecarDir::ExportSpool, &payload);
    append(
        &boxed.root,
        export_attachment_record(&payload_sha),
        &[attachment.clone(), attachment],
    )
    .expect("duplicate attachments");
    assert_eq!(entry_count(&boxed.root), SEEDED + 2);
    let found = boxed.report();
    assert!(found.ok, "{found:?}");
    assert!(found.archive_issues.is_empty(), "{found:?}");
}

#[test]
fn an_attachment_filename_with_surrounding_spaces_is_accepted() {
    let boxed = WorkedBox::seeded("attach-space-name");
    let payload = b"spaced-attachment-payload";
    let payload_sha = digest_of(payload);
    let source = platenpus_fixtures::sidecar_source(&boxed.root, " payload .jpg", payload);
    append(
        &boxed.root,
        export_attachment_record(&payload_sha),
        &[Attachment::new(SidecarDir::ExportSpool, &source)],
    )
    .expect("a valid OS filename with spaces attaches cleanly");
    assert_eq!(entry_count(&boxed.root), SEEDED + 1);
    assert_eq!(
        std::fs::read(
            boxed
                .root
                .join("archive/export_spool")
                .join(payload_sha.hex())
        )
        .expect("stored attachment"),
        payload
    );
    assert!(boxed.report().ok);
}

#[test]
fn ingest_is_content_addressed_for_every_filename_shape() {
    let boxed = WorkedBox::seeded("ingest-shapes");
    let record = captured(
        &ingest_file(
            &boxed.root,
            ingest(
                &boxed.root,
                "scan",
                b"no-extension-bytes",
                "cap_no_extension",
            ),
        )
        .expect("ingest"),
    );
    assert_eq!(record.channel_planes[0].original_filename.as_str(), "scan");
    assert_eq!(
        record.channel_planes[0].path.as_str(),
        format!("raw/{}", digest_of(b"no-extension-bytes").hex())
    );

    let before = raw_count(&boxed.root);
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
        Err(CoreError::Invariant(VerificationIssue {
            kind: IssueKind::DuplicateId,
            ..
        }))
    ));
    assert_eq!(raw_count(&boxed.root), before + 1);
    assert!(boxed.ok());
}

#[test]
fn a_settled_capture_retry_must_be_byte_identical() {
    let boxed = WorkedBox::seeded("settled-conflict");
    let payload = b"settled-conflict-payload";
    ingest_file(
        &boxed.root,
        ingest(&boxed.root, "settled.tif", payload, "cap_settled_conflict"),
    )
    .expect("ingest");
    let mut different_side = ingest(&boxed.root, "settled.tif", payload, "cap_settled_conflict");
    different_side.side = platenpus_contracts::PhysicalSide::Back;
    assert!(matches!(
        ingest_file(&boxed.root, different_side),
        Err(CoreError::Invariant(VerificationIssue {
            kind: IssueKind::DuplicateId,
            ..
        }))
    ));
    let renamed = ingest(&boxed.root, "renamed.tif", payload, "cap_settled_conflict");
    assert!(matches!(
        ingest_file(&boxed.root, renamed),
        Err(CoreError::Invariant(VerificationIssue {
            kind: IssueKind::DuplicateId,
            ..
        }))
    ));
    let replay = ingest_file(
        &boxed.root,
        ingest(&boxed.root, "settled.tif", payload, "cap_settled_conflict"),
    )
    .expect("identical retry");
    assert_eq!(captured(&replay).id.as_str(), "cap_settled_conflict");
}

#[test]
fn a_settled_capture_retry_rejects_a_deleted_raw_file() {
    let boxed = WorkedBox::seeded("settled-deleted");
    let receipt = ingest_file(
        &boxed.root,
        ingest(
            &boxed.root,
            "settled.tif",
            b"settled-payload",
            "cap_settled",
        ),
    )
    .expect("ingest");
    remove_asset(&boxed.raw(&captured(&receipt).channel_planes[0].sha256));
    assert!(matches!(
        ingest_file(
            &boxed.root,
            ingest(
                &boxed.root,
                "settled.tif",
                b"settled-payload",
                "cap_settled"
            )
        ),
        Err(CoreError::Asset(AssetIssue {
            fault: AssetFault::Missing,
            ..
        }))
    ));
}

#[test]
fn corrupt_existing_asset_bytes_are_refused() {
    let boxed = WorkedBox::seeded("corrupt");
    let asset_digest = digest_of(b"payload");
    let asset = boxed.root.join("archive").join(asset_path(&asset_digest));
    std::fs::write(&asset, b"tampered-bytes").expect("tamper");
    let refused = ingest_file(
        &boxed.root,
        ingest(&boxed.root, "payload.tif", b"payload", "cap_corrupt"),
    );
    assert!(matches!(
        refused,
        Err(CoreError::Asset(platenpus_core::AssetIssue {
            fault: platenpus_core::AssetFault::HashMismatch { .. },
            ..
        }))
    ));
    let message = refused
        .expect_err("a squatted asset is refused")
        .to_string();
    assert!(
        message.contains("hash mismatch") && !message.contains("AssetIssue {"),
        "asset failures read as human text: {message}"
    );
    let found = boxed.report();
    assert_eq!(
        archive_kinds(&found),
        [&ArchiveIssue::OrphanAsset {
            path: path(&asset_path(&asset_digest)),
        }]
    );
    assert!(found.issues.is_empty());
}

#[test]
fn quarantine_filenames_never_overwrite() {
    let boxed = WorkedBox::seeded("quarantine-collision");
    let orphan = boxed.root.join("archive/raw/orphan.tif");
    std::fs::write(&orphan, b"first-unreferenced").expect("orphan");
    let first = repair_manifest(&boxed.root, None).expect("first repair");
    std::fs::write(&orphan, b"second-unreferenced").expect("orphan again");
    let second = repair_manifest(&boxed.root, None).expect("second repair");
    assert_eq!(first.quarantined_assets.len(), 1);
    assert_eq!(second.quarantined_assets.len(), 1);
    assert_ne!(
        first.quarantined_assets[0].path,
        second.quarantined_assets[0].path
    );
    assert_eq!(
        first.quarantined_assets[0].sha256,
        digest_of(b"first-unreferenced")
    );
    assert_eq!(
        second.quarantined_assets[0].sha256,
        digest_of(b"second-unreferenced")
    );
    let quarantine = boxed.root.join("archive/quarantine");
    assert_eq!(
        std::fs::read(quarantine.join("orphan.tif")).expect("first"),
        b"first-unreferenced"
    );
    assert_eq!(
        std::fs::read(quarantine.join("orphan-1.tif")).expect("second"),
        b"second-unreferenced"
    );
    assert!(boxed.report().ok);
}

#[test]
fn quarantine_contents_are_never_audited_as_orphans_but_are_inventoried() {
    let boxed = WorkedBox::seeded("quarantine-ignored");
    std::fs::create_dir_all(boxed.root.join("archive/quarantine")).expect("quarantine");
    std::fs::write(
        boxed.root.join("archive/quarantine/old_orphan.tif"),
        b"already quarantined",
    )
    .expect("quarantined file");
    let found = boxed.report();
    assert!(found.ok);
    assert_eq!(
        found.quarantine_inventory,
        [AssetDigestRef {
            path: path("quarantine/old_orphan.tif"),
            sha256: digest_of(b"already quarantined"),
        }]
    );
    assert!(
        boxed
            .repair()
            .expect("repair")
            .quarantined_assets
            .is_empty()
    );
}

#[cfg(unix)]
#[test]
fn a_symlink_inside_quarantine_is_an_unexpected_entry() {
    use std::os::unix::fs::symlink;

    let boxed = WorkedBox::seeded("quarantine-symlink");
    let quarantine = boxed.root.join("archive/quarantine");
    std::fs::create_dir_all(&quarantine).expect("quarantine");
    let outside = boxed.root.join("outside.bin");
    std::fs::write(&outside, b"never followed").expect("outside");
    symlink(&outside, quarantine.join("link.bin")).expect("symlink");
    let found = boxed.report();
    assert!(!found.ok);
    assert_eq!(
        found.archive_issues,
        [ArchiveIssue::UnexpectedEntry {
            path: path("quarantine/link.bin"),
        }]
    );
    assert!(found.quarantine_inventory.is_empty());
    assert_eq!(std::fs::read(&outside).expect("outside"), b"never followed");
}

#[cfg(unix)]
#[test]
fn an_unreadable_quarantined_file_is_an_unreadable_archive() {
    let boxed = WorkedBox::seeded("quarantine-unreadable");
    let quarantine = boxed.root.join("archive/quarantine");
    std::fs::create_dir_all(&quarantine).expect("quarantine");
    let file = quarantine.join("sealed.bin");
    std::fs::write(&file, b"sealed bytes").expect("quarantined file");
    set_mode(&file, 0o000);
    let found = boxed.report();
    set_mode(&file, 0o444);
    assert!(!found.ok);
    assert!(
        found
            .archive_issues
            .iter()
            .any(|issue| matches!(issue, ArchiveIssue::ArchiveUnreadable { .. })),
        "{found:?}"
    );
    assert!(found.quarantine_inventory.is_empty());
}

#[cfg(unix)]
#[test]
fn an_unreadable_quarantine_directory_is_an_unreadable_archive() {
    let boxed = WorkedBox::seeded("quarantine-unreadable-dir");
    let quarantine = boxed.root.join("archive/quarantine");
    std::fs::create_dir_all(&quarantine).expect("quarantine");
    set_mode(&quarantine, 0o000);
    let found = boxed.report();
    set_mode(&quarantine, 0o755);
    assert!(!found.ok);
    assert!(
        found
            .archive_issues
            .iter()
            .any(|issue| matches!(issue, ArchiveIssue::ArchiveUnreadable { .. })),
        "{found:?}"
    );
}

#[test]
fn a_nested_directory_inside_quarantine_is_an_unexpected_directory() {
    let boxed = WorkedBox::seeded("quarantine-subdir");
    std::fs::create_dir_all(boxed.root.join("archive/quarantine/nested")).expect("nested");
    let found = boxed.report();
    assert!(!found.ok);
    assert_eq!(
        found.archive_issues,
        [ArchiveIssue::UnexpectedDirectory {
            path: path("quarantine/nested"),
        }]
    );
}

#[test]
fn a_non_portable_quarantine_name_is_reported_lossily() {
    let boxed = WorkedBox::seeded("quarantine-non-portable");
    let quarantine = boxed.root.join("archive/quarantine");
    std::fs::create_dir_all(&quarantine).expect("quarantine");
    std::fs::write(quarantine.join(" leading.tif"), b"unnamed").expect("non-portable");
    let found = boxed.report();
    assert!(!found.ok);
    assert_eq!(
        found.archive_issues,
        [ArchiveIssue::NonPortableEntry {
            path_lossy: " leading.tif".to_owned(),
        }]
    );
    assert!(found.quarantine_inventory.is_empty());
}

#[test]
fn a_finished_quarantine_write_leaves_no_hidden_temp_behind() {
    let boxed = WorkedBox::seeded("quarantine-no-temp");
    let orphan = boxed.root.join("archive/raw/orphan.tif");
    std::fs::write(&orphan, b"orphan bytes").expect("orphan");
    rewrite_torn(&boxed.root, b"{\"torn\":true");
    let repaired = boxed.repair().expect("repair");
    assert_eq!(
        repaired
            .quarantined_assets
            .iter()
            .map(|asset| asset.path.clone())
            .collect::<Vec<_>>(),
        [path("quarantine/orphan.tif")]
    );
    let hidden: Vec<String> = std::fs::read_dir(boxed.root.join("archive/quarantine"))
        .expect("quarantine")
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| entry.file_name().to_str().map(str::to_owned))
        .filter(|name| name.starts_with('.'))
        .collect();
    assert_eq!(hidden, Vec::<String>::new(), "{hidden:?}");
    assert!(boxed.report().ok);
}

#[test]
fn a_crashed_quarantine_temp_is_reported_then_recovered_by_repair() {
    let boxed = WorkedBox::seeded("quarantine-temp");
    let quarantine = boxed.root.join("archive/quarantine");
    std::fs::create_dir_all(&quarantine).expect("quarantine");
    std::fs::write(
        quarantine.join(".orphan.tif.4242.0.tmp"),
        b"recovered bytes",
    )
    .expect("crashed temp");
    let found = boxed.report();
    assert!(!found.ok, "{found:?}");
    assert_eq!(
        found.archive_issues,
        [ArchiveIssue::CrashedQuarantineTemp {
            path: path("quarantine/.orphan.tif.4242.0.tmp"),
            original: "orphan.tif".to_owned(),
        }]
    );
    assert!(found.quarantine_inventory.is_empty());

    let repaired = boxed.repair().expect("repair recovers the temp");
    assert_eq!(
        repaired
            .quarantined_assets
            .iter()
            .map(|asset| (asset.path.clone(), asset.sha256.clone()))
            .collect::<Vec<_>>(),
        [(path("quarantine/orphan.tif"), digest_of(b"recovered bytes"),)]
    );
    let healed = boxed.report();
    assert!(healed.ok, "{healed:?}");
    assert_eq!(
        healed.quarantine_inventory,
        [AssetDigestRef {
            path: path("quarantine/orphan.tif"),
            sha256: digest_of(b"recovered bytes"),
        }]
    );
}

#[cfg(unix)]
#[test]
fn a_refused_crashed_quarantine_recovery_never_discards_the_temp() {
    let boxed = WorkedBox::seeded("quarantine-temp-refused");
    let quarantine = boxed.root.join("archive/quarantine");
    std::fs::create_dir_all(&quarantine).expect("quarantine");
    let temp = quarantine.join(".orphan.tif.4242.0.tmp");
    let crashed = b"crashed recovery bytes";
    std::fs::write(&temp, crashed).expect("crashed temp");
    set_mode(&quarantine, 0o555);
    let refused = boxed.repair();
    set_mode(&quarantine, 0o755);
    match refused {
        Err(CoreError::Io { path, .. }) => assert!(
            path.starts_with(&quarantine),
            "a read-only quarantine must refuse recovery inside quarantine/: {path:?}"
        ),
        other => panic!("a read-only quarantine must refuse recovery: {other:?}"),
    }
    assert_eq!(
        std::fs::read(&temp).expect("crashed temp must survive a refused recovery"),
        crashed
    );
    assert_eq!(
        boxed.report().archive_issues,
        [ArchiveIssue::CrashedQuarantineTemp {
            path: path("quarantine/.orphan.tif.4242.0.tmp"),
            original: "orphan.tif".to_owned(),
        }]
    );

    let repaired = boxed.repair().expect("second repair recovers the temp");
    assert_eq!(
        repaired
            .quarantined_assets
            .iter()
            .map(|asset| (asset.path.clone(), asset.sha256.clone()))
            .collect::<Vec<_>>(),
        [(path("quarantine/orphan.tif"), digest_of(crashed))]
    );
    assert!(!temp.exists());
    assert!(boxed.report().ok);
}

#[test]
fn a_stray_archive_directory_blocks_repair() {
    for (label, directory, relative) in [
        ("raw-subdir", "archive/raw/subdir", "raw/subdir"),
        ("empty-dir", "archive/scratch", "scratch"),
    ] {
        let boxed = WorkedBox::seeded(label);
        std::fs::create_dir_all(boxed.root.join(directory)).expect("subdir");
        assert_eq!(
            boxed.report().archive_issues,
            [ArchiveIssue::UnexpectedDirectory {
                path: path(relative),
            }],
            "{label}"
        );
        let manifest = std::fs::read(boxed.manifest()).expect("manifest");
        assert!(matches!(
            boxed.repair(),
            Err(CoreError::Archive(ArchiveIssue::UnexpectedDirectory { .. }))
        ));
        assert_eq!(std::fs::read(boxed.manifest()).expect("manifest"), manifest);
    }
}

#[test]
fn repair_validates_every_record_before_blessing_the_manifest() {
    let boxed = WorkedBox::seeded("repair-invalid-record");
    let mut value = record_value(
        &LedgerRecord::from_json(&geometry("geom_p1_rev1", 1, "item_P1", &boxed.front_sha))
            .expect("geometry"),
    );
    value["front_region"]["polygon_px"] = serde_json::json!([[1.0, 1.0]]);
    boxed.seal(LedgerRecord::from_json(&value.to_string()).expect("geometry"));
    let manifest = std::fs::read(boxed.manifest()).expect("manifest");
    let ledger = std::fs::read(boxed.ledger()).expect("ledger");
    assert!(matches!(
        repair_manifest(&boxed.root, None),
        Err(CoreError::Invariant(VerificationIssue {
            record_id,
            kind: IssueKind::InvalidContract(ContractError::FieldValueMismatch(Field::PolygonPx)),
        })) if record_id.as_str() == "geom_p1_rev1"
    ));
    assert_eq!(std::fs::read(boxed.manifest()).expect("manifest"), manifest);
    assert_eq!(std::fs::read(boxed.ledger()).expect("ledger"), ledger);
}

#[test]
fn a_terminated_damaged_line_is_never_truncated() {
    for (label, remove_manifest) in [
        ("missing-manifest-damage", true),
        ("non-final-damage", false),
    ] {
        let boxed = WorkedBox::seeded(label);
        if remove_manifest {
            std::fs::remove_file(boxed.manifest()).expect("remove manifest");
        }
        rewrite_ledger(&boxed.root, |mut lines| {
            lines[2] = "{\"torn\":true".to_owned();
            lines
        });
        let damaged = std::fs::read(boxed.ledger()).expect("ledger");
        let found = boxed.report();
        assert!(
            found
                .archive_issues
                .contains(&ArchiveIssue::UnparseableEntry { line: 3 }),
            "{label}: {found:?}"
        );
        assert!(
            !found
                .archive_issues
                .iter()
                .any(|issue| matches!(issue, ArchiveIssue::TornLedgerTail { .. })),
            "{label}"
        );
        let outcome = boxed.repair();
        assert!(
            matches!(
                outcome,
                Err(CoreError::Archive(ArchiveIssue::UnparseableEntry {
                    line: 3
                }))
            ),
            "{outcome:?}"
        );
        assert_eq!(std::fs::read(boxed.ledger()).expect("ledger"), damaged);
    }
}

#[test]
fn a_behind_manifest_refuses_mid_ledger_corruption_without_touching_bytes() {
    let boxed = WorkedBox::seeded("behind-mid-corruption");
    let first = entries(&boxed.root)
        .expect("entries")
        .first()
        .map(|entry| entry.entry_sha256().clone());
    write_manifest(&boxed.root, 1, first.as_ref(), 1);
    rewrite_ledger(&boxed.root, |mut lines| {
        assert_eq!(lines.len(), SEEDED);
        lines.truncate(8);
        lines[4] = "{\"not\":\"a ledger entry\"}".to_owned();
        lines
    });
    let corrupted = std::fs::read(boxed.ledger()).expect("ledger");
    let found = boxed.report();
    assert!(
        found
            .archive_issues
            .contains(&ArchiveIssue::UnparseableEntry { line: 5 }),
        "{found:?}"
    );
    assert!(
        !found
            .archive_issues
            .iter()
            .any(|issue| matches!(issue, ArchiveIssue::TornLedgerTail { .. })),
        "mid-ledger corruption must never look like a torn tail"
    );
    assert!(matches!(
        repair_manifest(&boxed.root, None),
        Err(CoreError::Archive(ArchiveIssue::UnparseableEntry {
            line: 5
        }))
    ));
    assert_eq!(std::fs::read(boxed.ledger()).expect("ledger"), corrupted);
}

#[test]
fn an_anchored_verify_catches_a_rollback_with_a_rewritten_manifest() {
    let boxed = WorkedBox::seeded("anchor-rollback");
    let head = known_anchor(&boxed.root);
    let second_last = entries(&boxed.root)
        .expect("entries")
        .get(SEEDED - 2)
        .map(|entry| entry.entry_sha256().clone());
    rewrite_ledger(&boxed.root, |mut lines| {
        lines.pop();
        lines
    });
    write_manifest(&boxed.root, 1, second_last.as_ref(), SEEDED - 1);
    assert!(
        boxed.report().ok,
        "an unanchored verify cannot see a rewrite"
    );
    assert_eq!(
        repair_manifest(&boxed.root, None)
            .expect("nothing to repair")
            .ledger_action,
        LedgerRepair::None
    );

    let found = verify(&boxed.root, Some(head.clone())).expect("anchored verify");
    assert!(!found.ok);
    assert_eq!(
        found.archive_issues,
        [ArchiveIssue::AnchorMissing { anchor: head }]
    );
    assert!(found.issues.is_empty());
}

#[test]
fn a_measured_sidecar_outside_raw_is_never_quarantined() {
    let boxed = WorkedBox::seeded("raw-sidecar");
    let profile = boxed.root.join("incoming-profile.icc");
    let sidecar = b"retained-sidecar-payload";
    std::fs::write(&profile, sidecar).expect("sidecar");
    let mut request = ingest(&boxed.root, "new.tif", b"new-bytes", "cap_sidecar_01");
    request.icc_profile = Some(profile.clone());
    ingest_file(&boxed.root, request).expect("ingest with profile");
    remove_asset(&profile);
    assert!(boxed.report().ok);

    let repaired = boxed.repair().expect("repair");
    assert!(repaired.quarantined_assets.is_empty(), "{repaired:?}");
    assert!(boxed.report().ok);
}

#[test]
fn a_referenced_non_content_addressed_plane_is_reported_and_never_quarantined() {
    let boxed = WorkedBox::seeded("plane-addressing");
    std::fs::write(
        boxed.root.join("archive/raw/hand_placed.tif"),
        b"hand bytes",
    )
    .expect("place");
    let mut capture = capture_value("cap_hand_placed", "raw/hand_placed.tif", &boxed.front_sha);
    capture["channel_planes"][0]["path"] = serde_json::json!("raw/hand_placed.tif");
    boxed.seal(LedgerRecord::from_json(&capture.to_string()).expect("capture"));
    let found = boxed.report();
    assert!(found.issues.iter().any(|issue| matches!(
        issue.kind,
        IssueKind::NonContentAddressedAsset { ref path }
            if path.as_str() == "raw/hand_placed.tif"
    )));
    assert!(!found.ok);
    assert!(
        found
            .archive_issues
            .iter()
            .all(|issue| !matches!(issue, ArchiveIssue::OrphanAsset { .. })),
        "a referenced plane is never an orphan: {found:?}"
    );
    assert!(matches!(
        boxed.repair(),
        Err(CoreError::Invariant(VerificationIssue {
            kind: IssueKind::NonContentAddressedAsset { .. },
            ..
        }))
    ));
    assert!(boxed.root.join("archive/raw/hand_placed.tif").is_file());
}

#[test]
fn a_sealed_plane_pointing_at_another_entries_bytes_is_reported() {
    let boxed = WorkedBox::seeded("plane-sealed");
    let mut capture = capture_value(
        "cap_plane_sealed",
        &asset_path(&boxed.back_sha),
        &boxed.front_sha,
    );
    capture["channel_planes"][0]["path"] = serde_json::json!(asset_path(&boxed.back_sha));
    boxed.seal(LedgerRecord::from_json(&capture.to_string()).expect("capture"));
    assert_eq!(
        boxed.report().issues,
        [VerificationIssue::new(
            id("cap_plane_sealed"),
            IssueKind::NonContentAddressedAsset {
                path: path(&asset_path(&boxed.back_sha)),
            },
        )]
    );
}

#[test]
fn every_non_content_addressed_sidecar_is_reported_under_its_own_record() {
    let addressed = [
        (
            "preview-addressing",
            "ren_p1_rev1",
            "preview/ren_p1_rev1",
            (|value: &mut serde_json::Value| {
                value["preview_path"] = serde_json::json!("preview/ren_p1_rev1");
            }) as fn(&mut serde_json::Value),
        ),
        (
            "profile-addressing",
            "cap_front_01",
            "profiles/v850_reflective",
            |value| {
                value["icc_profile_ref"]["path"] = serde_json::json!("profiles/v850_reflective");
            },
        ),
        (
            "payload-addressing",
            "exp_gp_p2_attempt1",
            "export_spool/exp_gp_p2_attempt1",
            |value| {
                value["retained_payload_path"] =
                    serde_json::json!("export_spool/exp_gp_p2_attempt1");
            },
        ),
    ];
    for (label, record_id, relative, mutate) in addressed {
        let boxed = WorkedBox::seeded(label);
        let mut value = record_value(
            &boxed
                .records()
                .into_iter()
                .find(|record| record.id().as_str() == record_id)
                .expect("record"),
        );
        mutate(&mut value);
        value["id"] = serde_json::json!(format!("{record_id}_non_addressed"));
        value["revision"] = serde_json::json!(9);
        boxed.seal(LedgerRecord::from_json(&value.to_string()).expect("record"));
        assert_eq!(
            boxed.report().issues,
            [VerificationIssue::new(
                id(&format!("{record_id}_non_addressed")),
                IssueKind::NonContentAddressedAsset {
                    path: path(relative),
                },
            )],
            "{label}"
        );
        let repaired = boxed.repair();
        assert!(
            matches!(
                repaired,
                Err(CoreError::Invariant(VerificationIssue {
                    kind: IssueKind::NonContentAddressedAsset { .. },
                    ..
                }))
            ),
            "{label}: {repaired:?}"
        );
    }
}

#[test]
fn an_append_only_evaluation_run_is_counted_by_status() {
    let boxed = WorkedBox::seeded("evaluation-only");
    append(&boxed.root, evaluation_record("eval_after"), &[]).expect("append evaluation");
    let summary = boxed.summary();
    assert_eq!(summary.evaluation_runs, 2);
    assert_eq!(summary.capture_count, 2);
    assert!(boxed.report().ok);
}

#[test]
fn append_never_admits_an_unmeasured_capture() {
    let boxed = WorkedBox::seeded("append-assets");
    let absent_digest = digest("b");
    let mut absent = capture_value("cap_absent_01", &asset_path(&absent_digest), &absent_digest);
    absent["channel_planes"][0]["sha256"] = serde_json::json!(absent_digest);
    let wrong_digest = digest("c");
    let mut wrong = capture_value("cap_wrong_01", &asset_path(&wrong_digest), &wrong_digest);
    wrong["channel_planes"][0]["sha256"] = serde_json::json!(wrong_digest);
    let mismatched = boxed.root.join("archive").join(asset_path(&wrong_digest));
    std::fs::write(&mismatched, b"bytes that never hash to their address").expect("stale asset");

    for capture in [absent, wrong] {
        assert!(matches!(
            append(
                &boxed.root,
                LedgerRecord::from_json(&capture.to_string()).expect("capture"),
                &[],
            ),
            Err(CoreError::Invariant(VerificationIssue {
                kind: IssueKind::UnmeasuredCaptureAppend,
                ..
            }))
        ));
    }
    assert_eq!(entry_count(&boxed.root), SEEDED);
    std::fs::remove_file(&mismatched).expect("remove stale asset");
    assert!(boxed.report().ok);
}

#[test]
fn append_rejects_dangling_render_and_assertion_revisions_before_writing() {
    let boxed = WorkedBox::seeded("append-dangling-revs");
    let mut render = record_value(
        &ledger_records(&boxed.root)
            .into_iter()
            .find(|record| matches!(record, LedgerRecord::Render(_)))
            .expect("render"),
    );
    render["id"] = serde_json::json!("ren_p1_rev9");
    render["revision"] = serde_json::json!(9);
    render["immutable_original_ref"]["item_geometry_revision"] = serde_json::json!(42);
    let export = record_value(&platenpus_fixtures::export(
        "exp_gp_p1_attempt9",
        9,
        "item_P1",
        DestinationKind::Immich,
        ReceiptStatus::Queued,
    ));
    let mut dangling_render = export.clone();
    dangling_render["item_revision_refs"]["geometry_rev"] = serde_json::json!(1);
    dangling_render["item_revision_refs"]["render_rev"] = serde_json::json!(42);
    let mut dangling_assertion = export;
    dangling_assertion["item_revision_refs"]["geometry_rev"] = serde_json::json!(1);
    dangling_assertion["item_revision_refs"]["render_rev"] = serde_json::json!(1);
    dangling_assertion["item_revision_refs"]["assertion_revs"] = serde_json::json!([42]);

    for (value, expected) in [
        (
            render,
            (|kind: &IssueKind| matches!(kind, IssueKind::DanglingGeometryRevision { .. }))
                as fn(&IssueKind) -> bool,
        ),
        (dangling_render, |kind| {
            matches!(kind, IssueKind::DanglingRenderRevision { .. })
        }),
        (dangling_assertion, |kind| {
            matches!(kind, IssueKind::DanglingAssertionRevision { .. })
        }),
    ] {
        match append(
            &boxed.root,
            LedgerRecord::from_json(&value.to_string()).expect("record"),
            &[],
        ) {
            Err(CoreError::Invariant(issue)) => assert!(expected(&issue.kind), "{issue:?}"),
            other => panic!("dangling revisions must be refused: {other:?}"),
        }
    }
    assert_eq!(entry_count(&boxed.root), SEEDED);
    assert!(boxed.report().ok);
}

#[test]
fn append_rejects_self_and_non_assertion_conflicts_before_writing() {
    let boxed = WorkedBox::seeded("append-conflicts");
    for conflicting in ["asrt_self", "geom_p1_rev1"] {
        let text = platenpus_fixtures::assertion("asrt_self", 1, "item_P3", None).replace(
            "\"conflicts_with_assertion_ids\":[]",
            &format!("\"conflicts_with_assertion_ids\":[\"{conflicting}\"]"),
        );
        assert!(matches!(
            append_record(&boxed.root, &text),
            Err(CoreError::Invariant(VerificationIssue {
                kind: IssueKind::DanglingConflict { .. },
                ..
            }))
        ));
    }
    assert_eq!(entry_count(&boxed.root), SEEDED);
    assert!(boxed.report().ok);
}

#[test]
fn logical_invalidity_in_an_existing_ledger_fails_reads_fast() {
    let boxed = WorkedBox::seeded("audited-invalid");
    boxed.seal(
        LedgerRecord::from_json(&geometry("geom_p2_rev2", 2, "item_P2", &boxed.front_sha))
            .expect("geometry"),
    );
    assert!(matches!(
        status(&boxed.root),
        Err(CoreError::Invariant(VerificationIssue {
            kind: IssueKind::DuplicateId,
            ..
        }))
    ));
    assert!(matches!(
        entries(&boxed.root),
        Err(CoreError::Invariant(VerificationIssue {
            kind: IssueKind::DuplicateId,
            ..
        }))
    ));
    assert!(matches!(
        append_record(
            &boxed.root,
            &geometry(
                "geom_after_invalid_rev1",
                1,
                "item_after_invalid",
                &boxed.front_sha
            )
        ),
        Err(CoreError::Invariant(VerificationIssue {
            kind: IssueKind::DuplicateId,
            ..
        }))
    ));
    let found = boxed.report();
    assert!(
        found
            .issues
            .iter()
            .any(|issue| issue.kind == IssueKind::DuplicateId),
        "{found:?}"
    );
}

#[test]
fn an_invalid_contract_in_an_existing_ledger_names_its_record_on_every_read() {
    let boxed = WorkedBox::seeded("audited-invalid-contract");
    let mut value = record_value(
        &LedgerRecord::from_json(&geometry("geom_p1_rev9", 9, "item_P1", &boxed.front_sha))
            .expect("geometry"),
    );
    value["front_region"]["polygon_px"] = serde_json::json!([[1.0, 1.0]]);
    boxed.seal(LedgerRecord::from_json(&value.to_string()).expect("geometry"));
    for outcome in [
        status(&boxed.root).map(|_| ()),
        entries(&boxed.root).map(|_| ()),
        append_record(
            &boxed.root,
            &geometry("geom_after_invalid", 1, "item_after", &boxed.front_sha),
        ),
    ] {
        assert!(
            matches!(
                &outcome,
                Err(CoreError::Invariant(VerificationIssue {
                    record_id,
                    kind: IssueKind::InvalidContract(ContractError::FieldValueMismatch(
                        Field::PolygonPx
                    )),
                })) if record_id.as_str() == "geom_p1_rev9"
            ),
            "{outcome:?}"
        );
    }
    assert!(
        boxed.report().issues.iter().any(|issue| {
            issue.record_id.as_str() == "geom_p1_rev9"
                && matches!(issue.kind, IssueKind::InvalidContract(_))
        }),
        "verify must name the same record"
    );
}

#[test]
fn a_deleted_ledger_in_a_live_archive_is_reported_as_missing() {
    let boxed = WorkedBox::seeded("ledger-deleted");
    std::fs::remove_file(boxed.ledger()).expect("remove ledger");
    let found = boxed.report();
    assert_eq!(found.archive_issues, [ArchiveIssue::LedgerMissing]);
    assert!(found.issues.is_empty());
    for result in [
        status(&boxed.root).map(|_| ()),
        entries(&boxed.root).map(|_| ()),
        append_record(
            &boxed.root,
            &geometry("geom_no_ledger_rev1", 1, "item_no_ledger", &boxed.front_sha),
        ),
        ingest_file(
            &boxed.root,
            ingest(&boxed.root, "no-ledger.tif", b"payload", "cap_no_ledger"),
        )
        .map(|_| ()),
        repair_manifest(&boxed.root, None).map(|_| ()),
    ] {
        assert!(matches!(
            result,
            Err(CoreError::Archive(ArchiveIssue::LedgerMissing))
        ));
    }
}

#[test]
fn a_deleted_ledger_with_only_raw_or_preview_remnants_is_still_ledger_missing() {
    let raw = WorkedBox::seeded("ledger-deleted-raw");
    std::fs::remove_file(raw.ledger()).expect("remove ledger");
    std::fs::remove_file(raw.manifest()).expect("remove manifest");
    assert!(matches!(
        status(&raw.root),
        Err(CoreError::Archive(ArchiveIssue::LedgerMissing))
    ));

    let preview = WorkedBox::seeded("ledger-deleted-preview");
    std::fs::remove_file(preview.ledger()).expect("remove ledger");
    std::fs::remove_file(preview.manifest()).expect("remove manifest");
    std::fs::remove_dir_all(preview.root.join("archive/raw")).expect("remove raw");
    std::fs::write(
        preview.root.join("archive/preview/stray.bin"),
        b"no-ledger-no-manifest",
    )
    .expect("stray preview");
    assert_eq!(
        report(&preview.root).archive_issues,
        [ArchiveIssue::LedgerMissing]
    );
    assert!(matches!(
        entries(&preview.root),
        Err(CoreError::Archive(ArchiveIssue::LedgerMissing))
    ));
}

#[test]
fn concurrent_ingests_keep_the_chain_sound() {
    let boxed = WorkedBox::seeded("concurrent");
    let handles: Vec<_> = (0..6)
        .map(|index| {
            let root = boxed.root.clone();
            std::thread::spawn(move || {
                ingest_file(
                    &root,
                    ingest(
                        &root,
                        &format!("scan-{index}.tif"),
                        format!("concurrent-payload-{index}").as_bytes(),
                        &format!("cap_conc_{index}"),
                    ),
                )
            })
        })
        .collect();
    for handle in handles {
        handle.join().expect("join").expect("concurrent ingest");
    }
    assert!(boxed.report().ok);
    assert_eq!(boxed.summary().capture_count, 8);
    assert_eq!(raw_count(&boxed.root), 8);
}

#[test]
fn concurrent_verify_and_ingest_see_no_false_issues() {
    let boxed = WorkedBox::seeded("concurrent-verify");
    let writer = {
        let root = boxed.root.clone();
        std::thread::spawn(move || {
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
        })
    };
    let reader = {
        let root = boxed.root.clone();
        std::thread::spawn(move || {
            for _ in 0..8 {
                let found = report(&root);
                assert!(found.ok, "false issue under lock: {found:?}");
                assert!(found.issues.is_empty() && found.archive_issues.is_empty());
            }
        })
    };
    writer.join().expect("writer");
    reader.join().expect("reader");
    assert!(boxed.report().ok);
    assert_eq!(boxed.summary().capture_count, 6);
}

#[test]
fn an_unterminated_ledger_tail_is_terminated_then_verifies() {
    let boxed = WorkedBox::seeded("unterminated-tail");
    let before = std::fs::read(boxed.ledger()).expect("ledger");
    let stripped = before
        .strip_suffix(b"\n")
        .expect("seeded ledger is terminated");
    std::fs::write(boxed.ledger(), stripped).expect("strip final newline");
    let found = boxed.report();
    assert_eq!(
        found.archive_issues,
        [ArchiveIssue::UnterminatedLedgerTail { line: SEEDED }]
    );
    assert!(!found.ok);
    let repaired = boxed.repair().expect("repair");
    assert_eq!(repaired.ledger_action, LedgerRepair::Terminated);
    assert_eq!(std::fs::read(boxed.ledger()).expect("ledger"), before);
    assert!(boxed.report().ok);
}

#[test]
fn an_ir_plane_carries_its_own_filename_and_an_unknown_order() {
    let boxed = WorkedBox::seeded("ir-truthful");
    let ir_path = boxed.root.join("ir.tif");
    std::fs::write(&ir_path, b"II\x2a\x00\x08\x00\x00\x00truthful_ir_plane").expect("ir source");
    let mut request = ingest(
        &boxed.root,
        "rgb.tif",
        b"truthful-rgb-bytes",
        "cap_ir_truth",
    );
    request.ir_plane = Some(ir_path);
    let record = captured(&ingest_file(&boxed.root, request).expect("ingest with IR"));
    let ir = record
        .channel_planes
        .iter()
        .find(|plane| plane.role == PlaneRole::Ir)
        .expect("ir plane");
    assert_eq!(ir.original_filename.as_str(), "ir.tif");
    assert_eq!(
        ir.path.as_str(),
        asset_path(&digest_of(b"II\x2a\x00\x08\x00\x00\x00truthful_ir_plane"))
    );
    assert_ne!(
        ir.original_filename,
        record.channel_planes[0].original_filename
    );
    assert!(verify(&boxed.root, None).expect("verify").ok);
}

#[test]
fn a_torn_tail_with_a_nested_archive_directory_is_refused_before_any_mutation() {
    let boxed = WorkedBox::seeded("compound-torn-dir");
    rewrite_torn(&boxed.root, b"{\"torn\":true");
    std::fs::create_dir_all(boxed.root.join("archive/raw/nested")).expect("nested");
    let ledger = std::fs::read(boxed.ledger()).expect("ledger");
    let manifest = std::fs::read(boxed.manifest()).expect("manifest");
    assert!(matches!(
        boxed.repair(),
        Err(CoreError::Archive(ArchiveIssue::UnexpectedDirectory { .. }))
    ));
    assert_eq!(std::fs::read(boxed.ledger()).expect("ledger"), ledger);
    assert_eq!(std::fs::read(boxed.manifest()).expect("manifest"), manifest);
}

#[test]
fn a_torn_tail_with_a_logical_violation_is_refused_before_any_mutation() {
    let boxed = WorkedBox::seeded("compound-torn-logical");
    boxed.seal(
        LedgerRecord::from_json(&geometry("geom_p2_rev2", 2, "item_P2", &boxed.front_sha))
            .expect("geometry"),
    );
    rewrite_torn(&boxed.root, b"{\"torn\":true");
    let ledger = std::fs::read(boxed.ledger()).expect("ledger");
    let manifest = std::fs::read(boxed.manifest()).expect("manifest");
    assert!(matches!(
        boxed.repair(),
        Err(CoreError::Invariant(VerificationIssue {
            kind: IssueKind::DuplicateId,
            ..
        }))
    ));
    assert_eq!(std::fs::read(boxed.ledger()).expect("ledger"), ledger);
    assert_eq!(std::fs::read(boxed.manifest()).expect("manifest"), manifest);
}

#[test]
fn a_behind_manifest_with_a_missing_asset_is_refused_before_any_mutation() {
    let boxed = WorkedBox::seeded("compound-behind-missing");
    let hashes: Vec<Sha256Digest> = boxed
        .entries()
        .iter()
        .map(|entry| entry.entry_sha256().clone())
        .collect();
    write_manifest(&boxed.root, 1, hashes.get(SEEDED - 2), SEEDED - 1);
    remove_asset(&boxed.raw(&boxed.back_sha));
    let ledger = std::fs::read(boxed.ledger()).expect("ledger");
    let manifest = std::fs::read(boxed.manifest()).expect("manifest");
    assert!(matches!(
        boxed.repair(),
        Err(CoreError::Asset(AssetIssue {
            fault: AssetFault::Missing,
            ..
        }))
    ));
    assert_eq!(std::fs::read(boxed.ledger()).expect("ledger"), ledger);
    assert_eq!(std::fs::read(boxed.manifest()).expect("manifest"), manifest);
}

#[test]
fn a_behind_manifest_with_a_corrupt_asset_is_refused_before_any_mutation() {
    let boxed = WorkedBox::seeded("compound-behind-corrupt");
    let hashes: Vec<Sha256Digest> = boxed
        .entries()
        .iter()
        .map(|entry| entry.entry_sha256().clone())
        .collect();
    write_manifest(&boxed.root, 1, hashes.get(SEEDED - 2), SEEDED - 1);
    tamper(&boxed.raw(&boxed.front_sha), b"corrupt-payload");
    let ledger = std::fs::read(boxed.ledger()).expect("ledger");
    let manifest = std::fs::read(boxed.manifest()).expect("manifest");
    assert!(matches!(
        boxed.repair(),
        Err(CoreError::Asset(AssetIssue {
            fault: AssetFault::HashMismatch { .. },
            ..
        }))
    ));
    assert_eq!(std::fs::read(boxed.ledger()).expect("ledger"), ledger);
    assert_eq!(std::fs::read(boxed.manifest()).expect("manifest"), manifest);
}

#[test]
fn a_nested_subdirectory_under_a_standard_archive_dir_is_refused_before_any_mutation() {
    for (label, directory, relative) in [
        ("preview-nested", "archive/preview/nested", "preview/nested"),
        (
            "profiles-nested",
            "archive/profiles/nested",
            "profiles/nested",
        ),
        (
            "spool-nested",
            "archive/export_spool/nested",
            "export_spool/nested",
        ),
    ] {
        let boxed = WorkedBox::seeded(label);
        std::fs::create_dir_all(boxed.root.join(directory)).expect("nested");
        std::fs::write(boxed.root.join(directory).join("file.bin"), b"stray").expect("stray");
        assert_eq!(
            boxed.report().archive_issues,
            [ArchiveIssue::UnexpectedDirectory {
                path: path(relative),
            }],
            "{label}"
        );
        let ledger = std::fs::read(boxed.ledger()).expect("ledger");
        let manifest = std::fs::read(boxed.manifest()).expect("manifest");
        assert!(matches!(
            boxed.repair(),
            Err(CoreError::Archive(ArchiveIssue::UnexpectedDirectory { .. }))
        ));
        assert_eq!(
            std::fs::read(boxed.ledger()).expect("ledger"),
            ledger,
            "{label}"
        );
        assert_eq!(
            std::fs::read(boxed.manifest()).expect("manifest"),
            manifest,
            "{label}"
        );
        assert!(
            boxed.root.join(directory).join("file.bin").is_file(),
            "refused repair must never quarantine: {label}"
        );
    }
}

#[test]
fn a_dangling_candidate_alternative_capture_is_reported() {
    let boxed = WorkedBox::seeded("candidate-dangling");
    let text = geometry("geom_p2_rev3", 3, "item_P2", &boxed.front_sha).replace(
        "\"candidate_alternatives\":[]",
        "\"candidate_alternatives\":[{\"capture_id\":\"cap_absent\",\"reason\":\"centroid shift\"}]",
    );
    boxed.seal(LedgerRecord::from_json(&text).expect("geometry"));
    assert_eq!(
        boxed.report().issues,
        [VerificationIssue::new(
            id("geom_p2_rev3"),
            IssueKind::DanglingCapture {
                capture_id: id("cap_absent"),
            },
        )]
    );
}

#[test]
fn concurrent_init_yields_exactly_one_archive() {
    let root = sandbox("concurrent-init");
    let outcomes: Vec<bool> = (0..6)
        .map(|_| {
            let root = root.clone();
            std::thread::spawn(move || init(&root).is_ok())
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|handle| handle.join().expect("join"))
        .collect();
    assert_eq!(outcomes.iter().filter(|ok| **ok).count(), 1);
    assert!(report(&root).ok);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn settled_export_uniqueness_spans_succeeded_and_reconciled() {
    let boxed = WorkedBox::seeded("settled-export");
    assert!(matches!(
        append(
            &boxed.root,
            platenpus_fixtures::export(
                "exp_gp_p2_attempt3_succeeded",
                3,
                "item_P2",
                DestinationKind::GooglePhotos,
                ReceiptStatus::Succeeded,
            ),
            &[],
        ),
        Err(CoreError::Invariant(VerificationIssue {
            kind: IssueKind::DuplicateSettledExport { .. },
            ..
        }))
    ));
    let other_side = record_value(&platenpus_fixtures::export(
        "exp_gp_p2_back",
        3,
        "item_P2",
        DestinationKind::GooglePhotos,
        ReceiptStatus::Succeeded,
    ))
    .to_string()
    .replace("\"front_primary\"", "\"back_secondary\"");
    append(
        &boxed.root,
        LedgerRecord::from_json(&other_side).expect("export"),
        &[],
    )
    .expect("a different side selection settles independently");
    assert!(boxed.report().ok);
}

#[test]
fn a_render_referencing_a_missing_geometry_revision_is_reported() {
    let boxed = WorkedBox::seeded("render-dangling-geom");
    let mut render = record_value(
        &ledger_records(&boxed.root)
            .into_iter()
            .find(|record| matches!(record, LedgerRecord::Render(_)))
            .expect("render"),
    );
    render["id"] = serde_json::json!("ren_p1_rev2");
    render["revision"] = serde_json::json!(2);
    render["immutable_original_ref"]["item_geometry_revision"] = serde_json::json!(7);
    boxed.seal(LedgerRecord::from_json(&render.to_string()).expect("render"));
    assert_eq!(
        boxed.report().issues,
        [VerificationIssue::new(
            id("ren_p1_rev2"),
            IssueKind::DanglingGeometryRevision {
                revision: revision(7),
            },
        )]
    );
}

#[test]
fn file_ingested_raw_originals_link_into_geometry_render_and_export() {
    let boxed = WorkedBox::seeded("ingest-chain");
    let front = captured(
        &ingest_file(
            &boxed.root,
            ingest(
                &boxed.root,
                "front.tif",
                b"pair-front-bytes",
                "cap_paired_front",
            ),
        )
        .expect("ingest front"),
    );
    let back = captured(
        &ingest_file(
            &boxed.root,
            ingest(
                &boxed.root,
                "back.tif",
                b"pair-back-bytes",
                "cap_paired_back",
            ),
        )
        .expect("ingest back"),
    );
    let front_sha = front.channel_planes[0].sha256.clone();
    for record in [
        geometry_record(
            "geom_ingest_rev1",
            1,
            "item_ingest",
            Fact::new("cap_paired_front", &front_sha),
            Some(Fact::new("cap_paired_back", &back.channel_planes[0].sha256)),
        ),
        render_record(
            "ren_ingest_rev1",
            1,
            "item_ingest",
            "cap_paired_front",
            &front_sha,
            1,
        ),
        export_record("exp_ingest_attempt1", 1, "item_ingest", 1, 1, Vec::new()),
    ] {
        append(&boxed.root, record, &[]).expect("ingested originals link through");
    }
    let found = boxed.report();
    assert!(found.ok, "{found:?}");
    assert_eq!(found.logical_items_checked, 4);
}

#[test]
fn multiple_faces_and_adjusted_boxes_keep_their_lineage() {
    let boxed = WorkedBox::seeded("faces");
    let faces = [
        (
            "asrt_p2_face_b",
            "face_b",
            "person_b",
            [100.0, 100.0, 200.0, 200.0],
            None,
        ),
        (
            "asrt_p2_face_c",
            "face_c",
            "person_c",
            [900.0, 700.0, 1200.0, 1100.0],
            None,
        ),
        (
            "asrt_p2_face_mehmet_rev1",
            "face_mehmet",
            "person_mehmet",
            [980.0, 740.0, 1340.0, 1180.0],
            None,
        ),
        (
            "asrt_p2_face_mehmet_rev2",
            "face_mehmet",
            "person_mehmet",
            [990.0, 745.0, 1350.0, 1185.0],
            Some(1),
        ),
    ];
    for (index, (record_id, key, person, box_px, superseded)) in faces.into_iter().enumerate() {
        let text = platenpus_fixtures::person_assertion(
            record_id,
            u32::try_from(index % 2 + 1).expect("revision"),
            "item_P2",
            key,
            person,
            box_px,
            superseded,
        );
        append_record(&boxed.root, &text).expect("append face");
    }
    assert!(boxed.report().ok);
}

#[test]
fn logical_audit_reports_duplicates_dangling_captures_and_hash_mismatches() {
    let boxed = WorkedBox::seeded("references-audit");
    let dangling = geometry("geom_p1_rev3", 3, "item_P1", &boxed.front_sha)
        .replace("cap_front_01", "cap_missing");
    let wrong = digest("9");
    seal_all(
        &boxed,
        [
            LedgerRecord::from_json(&dangling).expect("geometry"),
            LedgerRecord::from_json(&geometry("geom_p2_rev2", 2, "item_P2", &boxed.front_sha))
                .expect("geometry"),
            LedgerRecord::from_json(&geometry("geom_p9_rev1", 1, "item_P9", &wrong))
                .expect("geometry"),
        ],
    );
    assert_eq!(
        boxed.report().issues,
        [
            VerificationIssue::new(
                id("geom_p1_rev3"),
                IssueKind::DanglingCapture {
                    capture_id: id("cap_missing"),
                },
            ),
            VerificationIssue::new(id("geom_p2_rev2"), IssueKind::DuplicateId),
            VerificationIssue::new(
                id("geom_p2_rev2"),
                IssueKind::NonMonotonicRevision {
                    revisions: vec![revision(1), revision(2), revision(2)],
                },
            ),
            VerificationIssue::new(
                id("geom_p9_rev1"),
                IssueKind::CaptureHashMismatch {
                    capture_id: id("cap_front_01"),
                    found: wrong,
                },
            ),
        ]
    );
}

#[test]
fn dangling_supersedes_conflicts_and_export_revisions_are_reported() {
    let supersedes = WorkedBox::seeded("supersedes");
    supersedes.seal(
        LedgerRecord::from_json(&platenpus_fixtures::assertion(
            "asrt_p3_date",
            2,
            "item_P3",
            Some(1),
        ))
        .expect("assertion"),
    );
    assert_eq!(
        report(&supersedes.root).issues,
        [VerificationIssue::new(
            id("asrt_p3_date"),
            IssueKind::DanglingSupersedes {
                previous: revision(1),
            },
        )]
    );

    let conflict = WorkedBox::seeded("conflict-dangling");
    let text = platenpus_fixtures::assertion("asrt_p3_conflict", 1, "item_P3", None).replace(
        "\"conflicts_with_assertion_ids\":[]",
        "\"conflicts_with_assertion_ids\":[\"asrt_absent\"]",
    );
    conflict.seal(LedgerRecord::from_json(&text).expect("assertion"));
    assert!(report(&conflict.root).issues.iter().any(|issue| matches!(
        issue.kind,
        IssueKind::DanglingConflict { ref assertion_id } if assertion_id.as_str() == "asrt_absent"
    )));

    let export = WorkedBox::seeded("export-dangling-rev");
    let receipt = record_value(&platenpus_fixtures::export(
        "exp_gp_p1_attempt1",
        1,
        "item_P1",
        DestinationKind::Immich,
        ReceiptStatus::Queued,
    ))
    .to_string()
    .replace("\"geometry_rev\":2", "\"geometry_rev\":9");
    export.seal(LedgerRecord::from_json(&receipt).expect("export"));
    assert_eq!(
        report(&export.root).issues,
        [VerificationIssue::new(
            id("exp_gp_p1_attempt1"),
            IssueKind::DanglingGeometryRevision {
                revision: revision(9),
            },
        )]
    );
}

#[test]
fn only_a_single_locked_commit_is_ever_a_repairable_manifest_gap() {
    let boxed = WorkedBox::seeded("manifest-behind");
    let manifest = stored_manifest(&boxed.root);
    let hashes: Vec<Sha256Digest> = boxed
        .entries()
        .iter()
        .map(|entry| entry.entry_sha256().clone())
        .collect();

    write_manifest(&boxed.root, 1, hashes.get(SEEDED - 2), SEEDED - 1);
    assert_eq!(
        boxed.report().archive_issues,
        [ArchiveIssue::ManifestBehindLedger {
            manifest_seq: SEEDED - 1,
            ledger_seq: SEEDED,
        }]
    );
    let repaired = boxed.repair().expect("repair");
    assert_eq!(repaired.manifest, manifest);
    assert_eq!(repaired.ledger_action, LedgerRepair::None);
    assert!(repaired.quarantined_assets.is_empty());
    assert_eq!(stored_manifest(&boxed.root), manifest);
    assert_eq!(
        boxed
            .entries()
            .iter()
            .map(|entry| entry.entry_sha256().clone())
            .collect::<Vec<_>>(),
        hashes
    );
    assert!(boxed.ok());

    for count in [SEEDED - 2, 1, 0] {
        let head = count
            .checked_sub(1)
            .and_then(|index| hashes.get(index))
            .cloned();
        write_manifest(&boxed.root, 1, head.as_ref(), count);
        let ledger = std::fs::read(boxed.ledger()).expect("ledger");
        let found = boxed.report();
        assert!(
            found
                .archive_issues
                .iter()
                .any(|issue| matches!(issue, ArchiveIssue::ManifestMismatch { .. })),
            "a {count}-entry manifest must be a mismatch: {found:?}"
        );
        assert!(
            !found
                .archive_issues
                .iter()
                .any(|issue| matches!(issue, ArchiveIssue::ManifestBehindLedger { .. })),
            "only a single locked commit is ever repairable"
        );
        assert!(matches!(
            boxed.repair(),
            Err(CoreError::Archive(ArchiveIssue::ManifestMismatch { .. }))
        ));
        assert_eq!(std::fs::read(boxed.ledger()).expect("ledger"), ledger);
    }
}

#[cfg(unix)]
#[test]
fn a_manifest_write_failure_keeps_the_committed_asset_and_is_repairable() {
    let boxed = WorkedBox::seeded("manifest-fail");
    let archive = boxed.root.join("archive");
    let payload = b"crash-safe-payload";
    let asset_digest = digest_of(payload);
    let asset = boxed.root.join("archive").join(asset_path(&asset_digest));
    let before = std::fs::read_to_string(boxed.ledger())
        .expect("ledger")
        .lines()
        .count();
    set_mode(&archive, 0o555);
    let failed = ingest_file(
        &boxed.root,
        ingest(&boxed.root, "crash.tif", payload, "cap_crash"),
    );
    set_mode(&archive, 0o755);
    match failed {
        Err(CoreError::Io { path, .. }) => {
            assert_eq!(path.parent(), Some(archive.as_path()), "{path:?}");
            assert!(
                path.file_name()
                    .is_some_and(|name| name.to_string_lossy().contains("manifest.json")),
                "the failed write is the manifest or its temp: {path:?}"
            );
        }
        other => panic!("manifest write must fail: {other:?}"),
    }
    assert!(asset.is_file(), "committed asset must survive the failure");
    let after = std::fs::read_to_string(boxed.ledger())
        .expect("ledger")
        .lines()
        .count();
    assert_eq!(
        after,
        before + 1,
        "the sealed line is durable before the manifest"
    );

    assert!(matches!(
        ingest_file(
            &boxed.root,
            ingest(&boxed.root, "crash.tif", payload, "cap_crash")
        ),
        Err(CoreError::Archive(ArchiveIssue::ManifestBehindLedger {
            manifest_seq: 17,
            ledger_seq: 18,
        }))
    ));
    assert_eq!(
        boxed.report().archive_issues,
        [ArchiveIssue::ManifestBehindLedger {
            manifest_seq: 17,
            ledger_seq: 18,
        }]
    );
    boxed.repair().expect("repair");

    let settled = ingest_file(
        &boxed.root,
        ingest(&boxed.root, "crash.tif", payload, "cap_crash"),
    )
    .expect("idempotent retry after repair");
    assert_eq!(settled.sequence, SEEDED + 1);
    assert_eq!(
        settled.entry_sha256,
        boxed.entries()[SEEDED].entry_sha256().clone()
    );
    let found = boxed.report();
    assert!(found.ok, "{found:?}");
    assert_eq!(found.records_checked, SEEDED + 1);
}

#[cfg(unix)]
#[test]
fn a_ledger_write_failure_after_staging_leaves_a_quarantinable_orphan() {
    let boxed = WorkedBox::seeded("fault-injection");
    let payload = b"fault-injected-payload";
    let payload_digest = digest_of(payload);
    let before = std::fs::read(boxed.ledger()).expect("ledger");
    set_mode(&boxed.ledger(), 0o444);
    let failed = ingest_file(
        &boxed.root,
        ingest(&boxed.root, "fault.tif", payload, "cap_fault"),
    );
    set_mode(&boxed.ledger(), 0o644);
    match failed {
        Err(CoreError::Io { path, .. }) => assert_eq!(
            path,
            boxed.ledger(),
            "the ledger append is the failed write"
        ),
        other => panic!("a read-only ledger must refuse the append: {other:?}"),
    }
    assert_eq!(std::fs::read(boxed.ledger()).expect("ledger"), before);

    let orphan = asset_path(&payload_digest);
    assert!(boxed.root.join("archive").join(&orphan).is_file());
    assert_eq!(
        boxed.report().archive_issues,
        [ArchiveIssue::OrphanAsset {
            path: path(&orphan),
        }]
    );

    let repaired = boxed.repair().expect("repair");
    assert_eq!(
        repaired
            .quarantined_assets
            .iter()
            .map(|asset| asset.path.clone())
            .collect::<Vec<_>>(),
        [path(&format!("quarantine/{}", payload_digest.hex()))]
    );
    assert_eq!(repaired.quarantined_assets[0].sha256, digest_of(payload));
    assert!(!boxed.root.join("archive").join(&orphan).exists());
    assert!(boxed.report().ok);
}

#[cfg(unix)]
#[test]
fn an_unreadable_raw_directory_is_reported_separately() {
    let boxed = WorkedBox::seeded("raw-unreadable");
    let raw = boxed.root.join("archive/raw");
    set_mode(&raw, 0o000);
    let found = boxed.report();
    set_mode(&raw, 0o755);
    assert!(
        found
            .archive_issues
            .iter()
            .any(|issue| matches!(issue, ArchiveIssue::ArchiveUnreadable { .. }))
    );
    assert!(!found.archive_issues.iter().any(|issue| matches!(
        issue,
        ArchiveIssue::ManifestUnreadable { .. } | ArchiveIssue::ManifestMissing
    )));
    assert!(boxed.report().ok);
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
    assert_eq!(
        boxed.report().archive_issues,
        [ArchiveIssue::ManifestVersionUnsupported {
            found: 2,
            expected: 1,
        }]
    );
    assert!(matches!(
        repair_manifest(&boxed.root, Some(anchor)),
        Err(CoreError::Archive(
            ArchiveIssue::ManifestVersionUnsupported {
                found: 2,
                expected: 1,
            }
        ))
    ));
    assert_eq!(std::fs::read(boxed.manifest()).expect("manifest"), before);
}

#[test]
fn append_retries_idempotently_and_rejects_a_conflicting_payload() {
    let boxed = WorkedBox::seeded("append-idempotent");
    let text = geometry("geom_idem_rev1", 1, "item_idem", &boxed.front_sha);
    let first = append(
        &boxed.root,
        LedgerRecord::from_json(&text).expect("geometry"),
        &[],
    )
    .expect("append");
    let retried = append(
        &boxed.root,
        LedgerRecord::from_json(&text).expect("geometry"),
        &[],
    )
    .expect("idempotent retry after a lost ack");
    assert_eq!(retried, first);
    assert_eq!(retried.sequence, SEEDED + 1);
    assert!(matches!(
        append_record(
            &boxed.root,
            &geometry("geom_idem_rev1", 1, "item_other", &boxed.front_sha)
        ),
        Err(CoreError::Invariant(VerificationIssue {
            kind: IssueKind::DuplicateId,
            ..
        }))
    ));
    assert_eq!(entry_count(&boxed.root), SEEDED + 1);
    assert!(boxed.report().ok);
}

#[test]
fn same_pid_stale_temp_files_never_brick_writes() {
    let boxed = WorkedBox::seeded("same-pid-temp");
    let pid = std::process::id();
    let payload = b"same-pid-payload";
    let payload_digest = digest_of(payload);
    let asset_name = format!("{}.tif", payload_digest.hex());
    for counter in 0..8 {
        std::fs::write(
            boxed
                .root
                .join("archive")
                .join(format!(".manifest.json.{pid}.{counter}.tmp")),
            b"{partial",
        )
        .expect("stale temp");
        std::fs::write(
            boxed
                .root
                .join("archive/raw")
                .join(format!(".{asset_name}.{pid}.{counter}.tmp")),
            b"{partial",
        )
        .expect("stale asset temp");
    }
    assert!(!boxed.raw(&payload_digest).exists());
    let receipt = ingest_file(
        &boxed.root,
        ingest(&boxed.root, "stale.tif", payload, "cap_stale"),
    )
    .expect("ingest after stale temps");
    assert_eq!(captured(&receipt).channel_planes[0].sha256, payload_digest);
    assert_eq!(
        std::fs::read(boxed.raw(&payload_digest)).expect("asset"),
        payload
    );
    let found = boxed.report();
    assert_eq!(
        found
            .archive_issues
            .iter()
            .filter(|issue| matches!(issue, ArchiveIssue::OrphanAsset { .. }))
            .count(),
        16
    );
    let repaired = boxed.repair().expect("repair");
    assert_eq!(repaired.quarantined_assets.len(), 16);
    assert!(boxed.report().ok);
    assert_eq!(boxed.summary().capture_count, 3);
}

#[test]
fn a_sealed_measured_capture_never_settles_a_differing_file_retry() {
    let boxed = WorkedBox::seeded("settled-pass-index");
    let hardware = serde_json::to_string(&platenpus_fixtures::hardware_capture()).expect("json");
    let capture = hardware.replace("cap_hw", "cap_settled_pass");
    boxed.seal(LedgerRecord::from_json(&capture).expect("capture"));
    let shadow = platenpus_fixtures::ingest(
        &boxed.root,
        "cap_front_01.tif",
        std::fs::read(boxed.raw(&boxed.front_sha))
            .expect("front bytes")
            .as_slice(),
        "cap_settled_pass",
    );
    let mut differing_side = shadow.clone();
    differing_side.side = platenpus_contracts::PhysicalSide::Back;
    assert!(matches!(
        ingest_file(&boxed.root, differing_side),
        Err(CoreError::Invariant(VerificationIssue {
            kind: IssueKind::DuplicateId,
            ..
        }))
    ));
}

#[test]
fn a_file_ingest_can_never_declare_a_pass_index() {
    let boxed = WorkedBox::seeded("file-pass-index");
    let mut capture = capture_value(
        "cap_file_pass",
        &asset_path(&boxed.front_sha),
        &boxed.front_sha,
    );
    capture["pass_index"] = serde_json::json!(1);
    assert!(matches!(
        append(
            &boxed.root,
            LedgerRecord::from_json(&capture.to_string()).expect("capture"),
            &[],
        ),
        Err(CoreError::Contract(ContractError::FieldValueMismatch(
            Field::PassIndex
        )))
    ));
    assert_eq!(entry_count(&boxed.root), SEEDED);
    assert!(boxed.report().ok);
}

#[cfg(unix)]
#[test]
fn a_symlinked_raw_asset_is_rejected_as_not_a_regular_file() {
    use std::os::unix::fs::symlink;

    let boxed = WorkedBox::seeded("asset-symlink");
    let asset = boxed.raw(&boxed.front_sha);
    let external = boxed.root.join("external-copy.tif");
    std::fs::copy(&asset, &external).expect("copy");
    let bytes = std::fs::read(&asset).expect("bytes");
    remove_asset(&asset);
    symlink(&external, &asset).expect("symlink");

    assert_eq!(
        kinds(&boxed.report()),
        [&IssueKind::Asset(AssetIssue {
            path: path(&asset_path(&boxed.front_sha)),
            fault: AssetFault::NotRegularFile,
        })]
    );
    assert_eq!(std::fs::read(&external).expect("external copy"), bytes);
}

#[cfg(unix)]
#[test]
fn an_unreferenced_symlink_is_refused_without_following_or_mutating() {
    use std::os::unix::fs::symlink;

    let boxed = WorkedBox::seeded("raw-symlink");
    let outside = boxed.root.join("outside-secret.bin");
    let secret = b"bytes outside the archive that must never be copied";
    std::fs::write(&outside, secret).expect("external target");
    let dangling_target = boxed.root.join("no-such-target.bin");
    let external_link = boxed.root.join("archive/raw/external_link");
    let dangling_link = boxed.root.join("archive/raw/dangling_link");
    symlink(&outside, &external_link).expect("external symlink");
    symlink(&dangling_target, &dangling_link).expect("dangling symlink");

    let ledger = std::fs::read(boxed.ledger()).expect("ledger");
    let manifest = std::fs::read(boxed.manifest()).expect("manifest");
    let found = boxed.report();
    assert_eq!(
        found.archive_issues,
        [
            ArchiveIssue::UnexpectedEntry {
                path: path("raw/dangling_link"),
            },
            ArchiveIssue::UnexpectedEntry {
                path: path("raw/external_link"),
            },
        ]
    );
    assert!(found.issues.is_empty(), "{found:?}");
    assert!(
        !found
            .archive_issues
            .iter()
            .any(|issue| matches!(issue, ArchiveIssue::OrphanAsset { .. })),
        "a symlink must never be classified as an orphan: {found:?}"
    );

    assert!(matches!(
        boxed.repair(),
        Err(CoreError::Archive(ArchiveIssue::UnexpectedEntry { .. }))
    ));
    assert_eq!(std::fs::read(boxed.ledger()).expect("ledger"), ledger);
    assert_eq!(std::fs::read(boxed.manifest()).expect("manifest"), manifest);
    assert_eq!(std::fs::read(&outside).expect("external target"), secret);
    assert!(
        std::fs::symlink_metadata(&external_link)
            .expect("external symlink")
            .file_type()
            .is_symlink()
    );
    assert!(
        std::fs::symlink_metadata(&dangling_link)
            .expect("dangling symlink")
            .file_type()
            .is_symlink()
    );
    assert!(!boxed.root.join("archive/quarantine").exists());
}

#[cfg(unix)]
fn refuses_symlinked_bookkeeping(outcome: Result<(), CoreError>, name: &str) {
    let found = match &outcome {
        Err(CoreError::Archive(ArchiveIssue::UnexpectedEntry { path })) => path.clone(),
        other => panic!("{name}: expected an unexpected entry, found {other:?}"),
    };
    assert_eq!(found, path(name), "{name}");
}

#[cfg(unix)]
#[test]
fn symlinked_bookkeeping_files_are_refused_without_following_or_mutating() {
    use std::os::unix::fs::symlink;

    for name in ["ledger.jsonl", "manifest.json", ".lock"] {
        let boxed = WorkedBox::seeded(&format!("bookkeeping-symlink-{name}"));
        let live = boxed.root.join("archive").join(name);
        let original = std::fs::read(&live).expect("live bytes");
        let external = boxed.root.join(format!("external-{name}"));
        std::fs::write(&external, &original).expect("external");
        std::fs::remove_file(&live).expect("remove bookkeeping file");
        symlink(&external, &live).expect("bookkeeping symlink");

        refuses_symlinked_bookkeeping(status(&boxed.root).map(|_| ()), name);
        refuses_symlinked_bookkeeping(entries(&boxed.root).map(|_| ()), name);
        refuses_symlinked_bookkeeping(
            ingest_file(
                &boxed.root,
                ingest(&boxed.root, "linked-in.tif", b"linked-bytes", "cap_linked"),
            )
            .map(|_| ()),
            name,
        );
        refuses_symlinked_bookkeeping(
            append(
                &boxed.root,
                evaluation_record("eval_linked"),
                &[Attachment::new(
                    SidecarDir::Preview,
                    platenpus_fixtures::sidecar_source(&boxed.root, "linked.jpg", b"linked"),
                )],
            )
            .map(|_| ()),
            name,
        );
        refuses_symlinked_bookkeeping(verify(&boxed.root, None).map(|_| ()), name);
        assert_eq!(
            std::fs::read(&external).expect("external"),
            original,
            "{name}"
        );
        assert!(
            std::fs::symlink_metadata(&live)
                .expect("bookkeeping link")
                .file_type()
                .is_symlink(),
            "{name}"
        );
    }
}

#[test]
fn an_unparseable_linked_entry_never_counts_as_a_manifest_head() {
    let boxed = WorkedBox::seeded("unparseable-behind");
    let hashes: Vec<Sha256Digest> = boxed
        .entries()
        .iter()
        .map(|entry| entry.entry_sha256().clone())
        .collect();
    let payload = Box::new(serde_json::value::RawValue::from_string(
        r#"{"schema_version":"future.v9"}"#.to_owned(),
    ))
    .expect("raw payload");
    let entry = LedgerEntry::seal_raw(hashes.last().cloned(), payload);
    let mut text = std::fs::read(boxed.ledger()).expect("ledger");
    text.extend_from_slice(serde_json::to_string(&entry).expect("entry").as_bytes());
    text.push(b'\n');
    std::fs::write(boxed.ledger(), &text).expect("sealed ledger");
    write_manifest(&boxed.root, 1, hashes.last(), SEEDED);

    let found = boxed.report();
    assert_eq!(
        found.archive_issues,
        [ArchiveIssue::UnparseableEntry { line: SEEDED + 1 }],
        "{found:?}"
    );
    assert_eq!(found.record_count, SEEDED);
    assert_eq!(found.records_checked, SEEDED);
    assert!(
        !found
            .archive_issues
            .contains(&ArchiveIssue::ChainMismatch { line: SEEDED + 1 }),
        "the forged line must be genuinely hash-linked: {found:?}"
    );
    assert!(matches!(
        boxed.repair(),
        Err(CoreError::Archive(issue)) if matches!(issue, ArchiveIssue::UnparseableEntry { .. })
    ));
}

#[test]
fn an_unterminated_tail_with_a_one_behind_manifest_is_reported_and_repaired() {
    let boxed = WorkedBox::seeded("unterminated-behind");
    let hashes: Vec<Sha256Digest> = boxed
        .entries()
        .iter()
        .map(|entry| entry.entry_sha256().clone())
        .collect();
    assert_eq!(hashes.len(), SEEDED);
    let before = std::fs::read(boxed.ledger()).expect("ledger");
    let stripped = before
        .strip_suffix(b"\n")
        .expect("seeded ledger is terminated");
    std::fs::write(boxed.ledger(), stripped).expect("strip final newline");
    write_manifest(&boxed.root, 1, hashes.get(SEEDED - 2), SEEDED - 1);

    let found = boxed.report();
    assert_eq!(
        found.archive_issues,
        [
            ArchiveIssue::UnterminatedLedgerTail { line: SEEDED },
            ArchiveIssue::ManifestBehindLedger {
                manifest_seq: SEEDED - 1,
                ledger_seq: SEEDED,
            },
        ],
        "a crash before the final newline is a behind manifest, not a mismatch"
    );
    assert!(
        !found
            .archive_issues
            .iter()
            .any(|issue| matches!(issue, ArchiveIssue::ManifestMismatch { .. })),
        "{found:?}"
    );
    assert_eq!(found.records_checked, SEEDED);

    let repaired = boxed.repair().expect("repair");
    assert_eq!(repaired.ledger_action, LedgerRepair::Terminated);
    assert_eq!(stored_manifest(&boxed.root).record_count, SEEDED);
    assert_eq!(std::fs::read(boxed.ledger()).expect("ledger"), before);
    assert!(boxed.report().ok);
}

#[test]
fn an_unpromising_name_never_hides_the_rest_of_the_stray_scan() {
    let boxed = WorkedBox::seeded("non-portable");
    let raw = boxed.root.join("archive/raw");
    std::fs::write(raw.join("orphan.tif"), b"orphan").expect("orphan");
    std::fs::write(boxed.root.join("archive/ leading.tif"), b"leading space")
        .expect("non-portable entry");
    let found = boxed.report();
    assert_eq!(
        found.archive_issues,
        [
            ArchiveIssue::OrphanAsset {
                path: path("raw/orphan.tif"),
            },
            ArchiveIssue::NonPortableEntry {
                path_lossy: " leading.tif".to_owned(),
            },
        ],
        "one unpromising name must never hide the rest of the scan"
    );
    let ledger = std::fs::read(boxed.ledger()).expect("ledger");
    let manifest = std::fs::read(boxed.manifest()).expect("manifest");
    let repaired = boxed.repair();
    assert_eq!(
        std::fs::read(boxed.ledger()).expect("ledger"),
        ledger,
        "a refused repair must never truncate the ledger"
    );
    assert_eq!(std::fs::read(boxed.manifest()).expect("manifest"), manifest);
    assert!(raw.join("orphan.tif").is_file());
    assert!(matches!(
        repaired,
        Err(CoreError::Archive(ArchiveIssue::NonPortableEntry { .. }))
    ));
    assert!(boxed.root.join("archive/ leading.tif").is_file());
}

#[test]
fn a_sidecar_in_the_wrong_directory_is_refused_by_append_and_verify() {
    let boxed = WorkedBox::seeded("cross-directory");
    let render = record_value(
        &boxed
            .records()
            .into_iter()
            .find(|record| matches!(record, LedgerRecord::Render(_)))
            .expect("render"),
    );
    let spoofed = |mut value: serde_json::Value, path: String, id: &str| {
        value["id"] = serde_json::json!(id);
        value["revision"] = serde_json::json!(9);
        value["preview_path"] = serde_json::json!(path);
        value
    };
    let preview_hex = digest_of(platenpus_fixtures::PREVIEW_BYTES)
        .hex()
        .to_owned();
    for (kind, path) in [
        ("preview-in-raw", format!("raw/{preview_hex}")),
        ("preview-in-spool", format!("export_spool/{preview_hex}")),
    ] {
        let value = spoofed(render.clone(), path.clone(), &format!("ren_{kind}"));
        assert!(
            matches!(
                append(
                    &boxed.root,
                    LedgerRecord::from_json(&value.to_string()).expect("render"),
                    &[],
                ),
                Err(CoreError::Invariant(VerificationIssue {
                    kind: IssueKind::NonContentAddressedAsset { .. },
                    ..
                }))
            ),
            "{kind}"
        );
    }

    let capture = platenpus_fixtures::capture_value(
        "cap_spoofed_plane",
        &format!("export_spool/{}", boxed.front_sha.hex()),
        &boxed.front_sha,
    );
    boxed.seal(LedgerRecord::from_json(&capture.to_string()).expect("capture"));
    let found = boxed.report();
    assert!(
        found
            .issues
            .iter()
            .any(|issue| matches!(issue.kind, IssueKind::NonContentAddressedAsset { .. })),
        "{found:?}"
    );
}

#[cfg(unix)]
struct ReadOnly(std::path::PathBuf, std::path::PathBuf);

#[cfg(unix)]
impl ReadOnly {
    fn seal(boxed: &WorkedBox) -> Self {
        let archive = boxed.root.join("archive");
        let lock = archive.join(".lock");
        set_mode(&lock, 0o444);
        set_mode(&archive, 0o555);
        Self(archive, lock)
    }
}

#[cfg(unix)]
impl Drop for ReadOnly {
    fn drop(&mut self) {
        set_mode(&self.0, 0o755);
        set_mode(&self.1, 0o644);
    }
}

#[cfg(unix)]
#[test]
fn a_read_only_archive_still_verifies_and_reports_status() {
    let boxed = WorkedBox::seeded("read-only");
    let guard = ReadOnly::seal(&boxed);
    let found = boxed.report();
    assert!(found.ok, "{found:?}");
    assert_eq!(found.records_checked, SEEDED);
    assert_eq!(boxed.summary().capture_count, 2);
    drop(guard);
    assert!(boxed.root.join("archive/.lock").is_file());
}

#[cfg(unix)]
#[test]
fn a_read_only_archive_without_a_lock_never_creates_one() {
    let boxed = WorkedBox::seeded("read-only-no-lock");
    let archive = boxed.root.join("archive");
    std::fs::remove_file(archive.join(".lock")).expect("remove lock");
    set_mode(&archive, 0o555);
    let found = boxed.report();
    let summary = boxed.summary();
    let refused = ingest_file(
        &boxed.root,
        ingest(&boxed.root, "no-lock.tif", b"no-lock-bytes", "cap_no_lock"),
    );
    let staged = append(
        &boxed.root,
        evaluation_record("eval_no_lock"),
        &[Attachment::new(
            SidecarDir::Preview,
            platenpus_fixtures::sidecar_source(&boxed.root, "no-lock.jpg", b"no-lock"),
        )],
    );
    set_mode(&archive, 0o755);
    assert!(found.ok, "{found:?}");
    assert_eq!(summary.capture_count, 2);
    assert!(
        !archive.join(".lock").exists(),
        "a read-only verify must never create .lock"
    );
    assert!(
        matches!(refused, Err(CoreError::LockMissing(_))),
        "{refused:?}"
    );
    assert!(
        matches!(staged, Err(CoreError::LockMissing(_))),
        "{staged:?}"
    );
    assert_eq!(raw_count(&boxed.root), 2);
    let preview_bytes = std::fs::read(archive.join(&boxed.preview_path)).expect("preview");
    assert_eq!(
        preview_bytes,
        platenpus_fixtures::PREVIEW_BYTES,
        "a stage refused for a missing lock must never install its bytes"
    );
    assert_eq!(
        std::fs::read_dir(archive.join("preview"))
            .expect("preview dir")
            .count(),
        1,
        "a refused append must leave no attachment temp behind"
    );
}

#[test]
fn a_missing_archive_lock_is_recreated_by_repair_manifest() {
    let boxed = WorkedBox::seeded("lock-recovery");
    let lock = boxed.root.join("archive/.lock");
    std::fs::remove_file(&lock).expect("drop lock");
    assert!(matches!(
        ingest_file(
            &boxed.root,
            ingest(&boxed.root, "no-lock.tif", b"no-lock-bytes", "cap_no_lock"),
        ),
        Err(CoreError::LockMissing(_))
    ));
    assert!(!lock.exists(), "a refused ingest must never create .lock");

    let receipt = boxed.repair().expect("repair recreates the lock");
    assert!(receipt.lock_recreated, "{receipt:?}");
    assert_eq!(receipt.ledger_action, LedgerRepair::None);
    assert!(lock.is_file(), "repair must recreate archive/.lock");
    assert_eq!(receipt.manifest.record_count, SEEDED);
    assert!(boxed.report().ok);
    ingest_file(
        &boxed.root,
        ingest(
            &boxed.root,
            "with-lock.tif",
            b"with-lock-bytes",
            "cap_with_lock",
        ),
    )
    .expect("ingest succeeds once the lock is back");
    assert!(boxed.report().ok);

    let second = boxed.repair().expect("second repair");
    assert!(!second.lock_recreated, "a present lock is never recreated");
}

#[test]
fn concurrent_repairs_recreate_one_missing_lock_cleanly() {
    let boxed = WorkedBox::seeded("concurrent-repair-lock");
    let lock = boxed.root.join("archive/.lock");
    std::fs::remove_file(&lock).expect("drop lock");
    let handles: Vec<_> = (0..6)
        .map(|_| {
            let root = boxed.root.clone();
            std::thread::spawn(move || repair_manifest(&root, None))
        })
        .collect();
    let mut recreated = 0;
    for handle in handles {
        let receipt = handle.join().expect("join").expect("concurrent repair");
        recreated += usize::from(receipt.lock_recreated);
    }
    assert_eq!(recreated, 1, "exactly one repair recreates the lost lock");
    assert!(lock.is_file(), "repair must recreate archive/.lock");
    assert!(boxed.report().ok);
}

#[test]
fn a_zero_byte_ledger_with_a_deleted_manifest_demands_an_anchor() {
    let boxed = WorkedBox::seeded("truncated-anchor");
    std::fs::write(boxed.ledger(), b"").expect("zero-byte ledger");
    std::fs::remove_file(boxed.manifest()).expect("remove manifest");
    let survived: Vec<_> = std::fs::read_dir(boxed.root.join("archive/raw"))
        .expect("raw")
        .map(|entry| entry.expect("entry").path())
        .collect();
    assert!(!survived.is_empty());
    assert!(matches!(
        boxed.repair(),
        Err(CoreError::Archive(ArchiveIssue::AnchorRequired))
    ));
    for raw in &survived {
        assert!(raw.is_file(), "no surviving original may be quarantined");
    }
}

#[cfg(unix)]
#[test]
fn a_quarantine_failure_is_recoverable_by_a_second_repair() {
    let boxed = WorkedBox::seeded("quarantine-fault");
    let orphan = boxed.root.join("archive/raw/orphan.tif");
    std::fs::write(&orphan, b"unreferenced").expect("orphan");
    rewrite_torn(&boxed.root, b"{\"torn\":true");
    let quarantine = boxed.root.join("archive/quarantine");
    std::fs::create_dir_all(&quarantine).expect("quarantine");
    set_mode(&quarantine, 0o555);
    let refused = boxed.repair();
    set_mode(&quarantine, 0o755);
    match refused {
        Err(CoreError::Io { path, .. }) => assert!(
            path.starts_with(&quarantine),
            "a read-only quarantine must refuse repair inside quarantine/: {path:?}"
        ),
        other => panic!("a read-only quarantine must refuse repair: {other:?}"),
    }
    assert!(orphan.is_file(), "refused repair must not move the orphan");
    assert!(
        std::fs::read(boxed.ledger())
            .expect("ledger")
            .ends_with(b"{\"torn\":true"),
        "a torn tail is only truncated once its quarantine copy is durable"
    );

    let repaired = boxed.repair().expect("second repair converges");
    assert_eq!(
        repaired
            .quarantined_assets
            .iter()
            .map(|asset| asset.path.clone())
            .collect::<Vec<_>>(),
        [path("quarantine/orphan.tif")]
    );
    assert!(!orphan.exists());
    assert!(boxed.report().ok);
}

fn every_offset_repairs(label: &str, behind: bool) {
    let boxed = WorkedBox::seeded(label);
    let seeded = std::fs::read(boxed.ledger()).expect("ledger");
    let (prefix, line, declared) = match behind {
        true => {
            let start = seeded[..seeded.len() - 1]
                .iter()
                .rposition(|byte| *byte == b'\n')
                .map(|index| index + 1)
                .expect("a final line");
            (
                seeded[..start].to_vec(),
                seeded[start..].to_vec(),
                SEEDED - 1,
            )
        }
        false => {
            let sealed = LedgerEntry::seal(
                Some(known_anchor(&boxed.root)),
                assertion_record("asrt_offset_drill", 1, "item_P1", None),
            )
            .expect("seal");
            let mut line = serde_json::to_vec(&sealed).expect("line");
            line.push(b'\n');
            (seeded.clone(), line, SEEDED)
        }
    };
    let head = boxed
        .entries()
        .get(declared - 1)
        .map(|entry| entry.entry_sha256().clone())
        .expect("declared head");
    write_manifest(&boxed.root, 1, Some(&head), declared);
    let manifest = std::fs::read(boxed.manifest()).expect("manifest");
    let offset = prefix.len() as u64;

    for cut in 1..line.len() {
        std::fs::write(boxed.ledger(), &prefix).expect("restore ledger");
        std::fs::write(boxed.manifest(), &manifest).expect("restore manifest");
        let _ = std::fs::remove_dir_all(boxed.root.join("archive/quarantine"));
        let mut torn = prefix.clone();
        torn.extend_from_slice(&line[..cut]);
        std::fs::write(boxed.ledger(), &torn).expect("torn ledger");

        let found = boxed.report();
        assert!(!found.ok, "{label} offset {cut} must be visible");
        assert!(
            found.archive_issues.iter().any(|issue| match issue {
                ArchiveIssue::UnterminatedLedgerTail { .. } => true,
                ArchiveIssue::TornLedgerTail { byte_offset, .. } => *byte_offset == offset,
                _ => false,
            }),
            "{label} offset {cut}: {:?}",
            found.archive_issues
        );

        let whole = cut + 1 == line.len();
        let repaired = boxed.repair().expect("repair");
        let expected = match whole {
            true => LedgerRepair::Terminated,
            false => LedgerRepair::Truncated {
                byte_offset: offset,
                bytes: cut as u64,
                quarantined: AssetDigestRef {
                    path: path(&format!("quarantine/ledger-tail-{offset}.bin")),
                    sha256: digest_of(&line[..cut]),
                },
            },
        };
        assert_eq!(repaired.ledger_action, expected, "{label} offset {cut}");

        let healed = boxed.report();
        assert!(healed.ok, "{label} offset {cut}: {healed:?}");
        assert_eq!(
            healed.record_count,
            match whole {
                true => declared + 1,
                false => declared,
            },
            "{label} offset {cut}"
        );
        let mut expected_ledger = prefix.clone();
        if whole {
            expected_ledger.extend_from_slice(&line);
        }
        assert_eq!(
            std::fs::read(boxed.ledger()).expect("ledger"),
            expected_ledger,
            "{label} offset {cut}"
        );
    }
}

#[test]
fn every_partial_write_offset_of_a_new_entry_is_repairable() {
    every_offset_repairs("every-offset", false);
}

#[test]
fn every_partial_write_offset_over_a_one_behind_manifest_is_repairable() {
    every_offset_repairs("every-offset-behind", true);
}

#[test]
fn a_read_only_orphan_is_quarantined_portably() {
    let boxed = WorkedBox::seeded("read-only-orphan");
    let orphan = boxed.root.join("archive/raw/orphan.tif");
    std::fs::write(&orphan, b"read-only-orphan-bytes").expect("orphan");
    let mut permissions = std::fs::metadata(&orphan).expect("meta").permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(&orphan, permissions).expect("readonly");
    assert!(
        boxed
            .report()
            .archive_issues
            .contains(&ArchiveIssue::OrphanAsset {
                path: path("raw/orphan.tif"),
            })
    );

    let repaired = boxed
        .repair()
        .expect("repair quarantines a read-only orphan");
    assert_eq!(
        repaired
            .quarantined_assets
            .iter()
            .map(|asset| asset.path.clone())
            .collect::<Vec<_>>(),
        [path("quarantine/orphan.tif")]
    );
    assert_eq!(
        repaired.quarantined_assets[0].sha256,
        digest_of(b"read-only-orphan-bytes")
    );
    assert!(!orphan.exists());
    assert_eq!(
        std::fs::read(boxed.root.join("archive/quarantine/orphan.tif")).expect("quarantined"),
        b"read-only-orphan-bytes"
    );
    assert!(boxed.report().ok);
}

fn export_attachment_value(payload: &Sha256Digest) -> serde_json::Value {
    let mut value = record_value(&export_record(
        "exp_retry_rev1",
        1,
        "item_P1",
        1,
        1,
        Vec::new(),
    ));
    value["payload_sha256"] = serde_json::json!(payload);
    value["retained_payload_path"] = serde_json::json!(format!("export_spool/{}", payload.hex()));
    value["status"] = serde_json::json!("uncertain_lost_ack");
    value["remote_id"] = serde_json::Value::Null;
    value
}

fn export_attachment_record(payload: &Sha256Digest) -> LedgerRecord {
    LedgerRecord::from_json(&export_attachment_value(payload).to_string()).expect("export")
}

#[test]
fn a_settled_attachment_retry_fails_fast_on_missing_mismatched_or_unreferenced_bytes() {
    let boxed = WorkedBox::seeded("settled-attach-retry");
    let payload_sha = digest_of(platenpus_fixtures::PAYLOAD_BYTES);
    let record = export_attachment_record(&payload_sha);
    let payload = platenpus_fixtures::sidecar_source(
        &boxed.root,
        "payload.jpg",
        platenpus_fixtures::PAYLOAD_BYTES,
    );
    let attachment = [Attachment::new(SidecarDir::ExportSpool, &payload)];
    append(&boxed.root, record.clone(), &attachment).expect("first append");
    let settled = append(&boxed.root, record.clone(), &attachment).expect("idempotent retry");
    assert_eq!(
        settled.record_raw().get(),
        record.to_raw().expect("raw").get()
    );
    assert_eq!(entry_count(&boxed.root), SEEDED + 1);

    let missing = boxed.root.join("missing-payload.jpg");
    let retried = append(
        &boxed.root,
        record.clone(),
        &[Attachment::new(SidecarDir::ExportSpool, &missing)],
    );
    assert!(matches!(retried, Err(CoreError::Io { .. })), "{retried:?}");

    let forged_bytes = b"forged-payload-bytes";
    let forged =
        platenpus_fixtures::sidecar_source(&boxed.root, "forged-payload.jpg", forged_bytes);
    let forged_record = export_attachment_record(&digest_of(forged_bytes));
    let retried = append(
        &boxed.root,
        forged_record,
        &[Attachment::new(SidecarDir::ExportSpool, &forged)],
    );
    assert!(
        matches!(
            &retried,
            Err(CoreError::Invariant(VerificationIssue {
                record_id,
                kind: IssueKind::DuplicateId,
            })) if record_id.as_str() == "exp_retry_rev1"
        ),
        "{retried:?}"
    );

    let retried = append(
        &boxed.root,
        record.clone(),
        &[Attachment::new(SidecarDir::Preview, &payload)],
    );
    let unreferenced = format!("preview/{}", payload_sha.hex());
    assert!(
        matches!(
            &retried,
            Err(CoreError::Invariant(VerificationIssue {
                record_id,
                kind: IssueKind::UnreferencedAttachment { path },
            })) if record_id.as_str() == "exp_retry_rev1" && path.as_str() == unreferenced
        ),
        "{retried:?}"
    );

    assert_eq!(entry_count(&boxed.root), SEEDED + 1);
    assert!(boxed.report().ok);
    assert_eq!(
        std::fs::read(
            boxed
                .root
                .join("archive")
                .join(format!("export_spool/{}", payload_sha.hex()))
        )
        .expect("stored"),
        platenpus_fixtures::PAYLOAD_BYTES
    );
}

#[test]
fn an_undecodable_linked_entry_never_counts_as_an_anchor() {
    let boxed = WorkedBox::seeded("undecodable-anchor");
    let future = geometry("geom_future_rev1", 1, "item_P4", &boxed.front_sha)
        .replace("\"item_geometry.v1\"", "\"item_geometry.v9\"");
    let previous = boxed
        .entries()
        .last()
        .map(|entry| entry.entry_sha256().clone());
    let entry = LedgerEntry::seal_raw(
        previous,
        serde_json::value::RawValue::from_string(future).expect("raw"),
    );
    let anchor = entry.entry_sha256().clone();
    boxed.sealed(&entry);

    let found = verify(&boxed.root, Some(anchor)).expect("verify");
    assert_eq!(found.record_count, SEEDED);
    assert_eq!(found.record_count, found.records_checked);
    assert!(!found.anchored, "{found:?}");
    assert!(
        found
            .archive_issues
            .iter()
            .any(|issue| matches!(issue, ArchiveIssue::AnchorMissing { .. })),
        "{found:?}"
    );
    assert!(
        !found
            .archive_issues
            .contains(&ArchiveIssue::ChainMismatch { line: SEEDED + 1 }),
        "the forged line must be genuinely hash-linked: {found:?}"
    );
    assert!(
        found.archive_issues.iter().any(
            |issue| matches!(issue, ArchiveIssue::UnparseableEntry { line } if *line == SEEDED + 1)
        ),
        "{found:?}"
    );
}

#[test]
fn a_squatted_second_destination_aborts_before_any_install() {
    let boxed = WorkedBox::seeded("staged-preflight");
    let profile =
        platenpus_fixtures::sidecar_source(&boxed.root, "staged.icc", b"staged-profile-bytes");
    let squatter = format!("profiles/{}", digest_of(b"staged-profile-bytes").hex());
    std::fs::write(
        boxed.root.join("archive").join(&squatter),
        b"foreign bytes at the content address",
    )
    .expect("squatter");
    let mut request = ingest(&boxed.root, "staged.tif", b"staged-rgb-bytes", "cap_staged");
    request.icc_profile = Some(profile);
    assert!(matches!(
        ingest_file(&boxed.root, request),
        Err(CoreError::Asset(platenpus_core::AssetIssue {
            fault: AssetFault::HashMismatch { .. },
            ..
        }))
    ));
    assert!(
        !boxed.raw(&digest_of(b"staged-rgb-bytes")).exists(),
        "the first destination must never be installed when a later one is squatted"
    );
    assert_eq!(raw_count(&boxed.root), 2);
    assert_eq!(entry_count(&boxed.root), SEEDED);
    let refused = boxed.report();
    assert!(refused.issues.is_empty(), "{refused:?}");
    assert_eq!(
        refused.archive_issues,
        [ArchiveIssue::OrphanAsset {
            path: path(&squatter),
        }],
        "the aborted ingest adds no orphan of its own"
    );

    let repaired = boxed.repair().expect("repair the squatter");
    assert_eq!(
        repaired
            .quarantined_assets
            .iter()
            .map(|asset| (asset.path.clone(), asset.sha256.clone()))
            .collect::<Vec<_>>(),
        [(
            path(&format!(
                "quarantine/{}",
                digest_of(b"staged-profile-bytes").hex()
            )),
            digest_of(b"foreign bytes at the content address"),
        )]
    );
    let found = boxed.report();
    assert!(found.ok, "{found:?}");
    assert_eq!(found.quarantine_inventory.len(), 1);
    assert_eq!(
        found.quarantine_inventory[0].sha256,
        digest_of(b"foreign bytes at the content address")
    );
}

#[test]
fn a_causally_inverted_render_is_refused_and_reported() {
    let boxed = WorkedBox::seeded("causal-inversion");
    seal_all(
        &boxed,
        [
            render_record(
                "ren_inverted_rev1",
                1,
                "item_inverted",
                "cap_front_01",
                &boxed.front_sha,
                1,
            ),
            geometry_record(
                "geom_inverted_rev1",
                1,
                "item_inverted",
                Fact::new("cap_front_01", &boxed.front_sha),
                None,
            ),
        ],
    );
    let found = boxed.report();
    assert_eq!(
        found.issues,
        [VerificationIssue::new(
            id("ren_inverted_rev1"),
            IssueKind::DanglingGeometryRevision {
                revision: revision(1),
            },
        )]
    );
    assert!(!found.ok);
    for result in [
        status(&boxed.root).map(|_| ()),
        entries(&boxed.root).map(|_| ()),
        append_record(
            &boxed.root,
            &geometry(
                "geom_after_inversion_rev1",
                1,
                "item_after",
                &boxed.front_sha,
            ),
        ),
    ] {
        let denied = matches!(
            result,
            Err(CoreError::Invariant(VerificationIssue {
                kind: IssueKind::DanglingGeometryRevision { .. },
                ..
            }))
        );
        assert!(denied, "a causally inverted ledger fails every reader");
    }
    assert_eq!(
        std::fs::read_to_string(boxed.ledger())
            .expect("ledger")
            .lines()
            .count(),
        SEEDED + 2
    );
}

#[test]
fn batch_append_admits_all_records_before_publishing_any() {
    let boxed = WorkedBox::seeded("batch-atomic");
    let ledger = boxed.root.join("archive/ledger.jsonl");
    let manifest = boxed.root.join("archive/manifest.json");
    let before = (
        std::fs::read(&ledger).expect("ledger"),
        std::fs::read(&manifest).expect("manifest"),
    );
    let first = evaluation_record("eval_batch_a");
    let second = evaluation_record("eval_batch_b");
    let invalid = LedgerRecord::from_json(&geometry(
        "geom_batch_bad",
        1,
        "item_batch_bad",
        &digest("f"),
    ))
    .expect("record");
    assert!(platenpus_core::append_batch(&boxed.root, vec![first.clone(), invalid]).is_err());
    assert_eq!(std::fs::read(&ledger).expect("ledger"), before.0);
    assert_eq!(std::fs::read(&manifest).expect("manifest"), before.1);
    let receipts = platenpus_core::append_batch(&boxed.root, vec![first.clone(), second.clone()])
        .expect("batch");
    assert_eq!(
        receipts
            .iter()
            .map(|receipt| receipt.sequence)
            .collect::<Vec<_>>(),
        [SEEDED + 1, SEEDED + 2]
    );
    let replay = platenpus_core::append_batch(&boxed.root, vec![first, second]).expect("replay");
    assert_eq!(receipts, replay);
    assert_eq!(entry_count(&boxed.root), SEEDED + 2);
    assert!(boxed.report().ok);
}

#[test]
fn stale_observed_head_rejects_single_and_batch_appends_without_touching_archive() {
    let boxed = WorkedBox::seeded("stale-head");
    let observed = ledger_head(&boxed.root).expect("head");
    let ledger = boxed.root.join("archive/ledger.jsonl");
    let manifest = boxed.root.join("archive/manifest.json");
    let committed = append_batch_at(
        &boxed.root,
        observed.as_ref(),
        vec![evaluation_record("eval_stale_commit")],
    )
    .expect("batch");
    let before = (
        std::fs::read(&ledger).expect("ledger"),
        std::fs::read(&manifest).expect("manifest"),
    );
    let stale_batch = append_batch_at(
        &boxed.root,
        observed.as_ref(),
        vec![evaluation_record("eval_stale_batch")],
    );
    assert!(matches!(
        stale_batch,
        Err(CoreError::StaleArchiveHead { expected, found })
            if expected == observed
                && found == Some(committed[0].entry_sha256.clone())
    ));
    assert_eq!(std::fs::read(&ledger).expect("ledger"), before.0);
    assert_eq!(std::fs::read(&manifest).expect("manifest"), before.1);
    let stale_single = append_at(
        &boxed.root,
        observed.as_ref(),
        evaluation_record("eval_stale_single"),
        &[],
    );
    assert!(matches!(
        stale_single,
        Err(CoreError::StaleArchiveHead { .. })
    ));
    assert_eq!(std::fs::read(&ledger).expect("ledger"), before.0);
    assert_eq!(std::fs::read(&manifest).expect("manifest"), before.1);
    assert_eq!(
        ledger_head(&boxed.root).expect("head"),
        Some(committed[0].entry_sha256.clone())
    );
    assert!(boxed.report().ok);
}

#[test]
fn a_complete_batch_is_one_repairable_manifest_commit() {
    let boxed = WorkedBox::seeded("batch-recovery");
    let prior = stored_manifest(&boxed.root);
    let receipts = platenpus_core::append_batch(
        &boxed.root,
        vec![
            evaluation_record("eval_batch_1"),
            evaluation_record("eval_batch_2"),
            evaluation_record("eval_batch_3"),
        ],
    )
    .expect("batch");
    let committed = stored_manifest(&boxed.root);
    assert_eq!(committed.record_count, prior.record_count + 3);
    write_manifest(
        &boxed.root,
        1,
        Some(&receipts[0].entry_sha256),
        receipts[0].sequence,
    );
    assert!(matches!(
        boxed.repair(),
        Err(CoreError::Archive(ArchiveIssue::ManifestMismatch { .. }))
    ));
    write_manifest(
        &boxed.root,
        1,
        prior.head_entry_sha256.as_ref(),
        prior.record_count,
    );
    assert_eq!(
        boxed.report().archive_issues,
        [ArchiveIssue::ManifestBehindLedger {
            manifest_seq: prior.record_count,
            ledger_seq: committed.record_count,
        }]
    );
    assert_eq!(boxed.repair().expect("repair").manifest, committed);
    assert!(boxed.report().ok);
}

#[test]
fn the_batch_boundary_is_covered_by_the_ledger_hash() {
    let boxed = WorkedBox::seeded("batch-boundary-hash");
    platenpus_core::append_batch(
        &boxed.root,
        vec![
            evaluation_record("eval_batch_1"),
            evaluation_record("eval_batch_2"),
        ],
    )
    .expect("batch");
    let text = std::fs::read_to_string(boxed.ledger()).expect("ledger");
    assert!(text.contains(r#""batch_record_count":2"#));
    std::fs::write(
        boxed.ledger(),
        text.replace(r#""batch_record_count":2"#, r#""batch_record_count":3"#),
    )
    .expect("tamper");
    assert!(
        boxed
            .report()
            .archive_issues
            .iter()
            .any(|issue| matches!(issue, ArchiveIssue::ChainMismatch { .. }))
    );
}

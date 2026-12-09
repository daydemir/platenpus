mod support;

use platenpus_core::{CoreError, IssueKind, ingest_file, status, verify};
use support::{WorkedBox, ingest};

#[test]
fn status_counts_every_contract() {
    let boxed = WorkedBox::seeded("status");
    let summary = status(&boxed.root).expect("status");
    assert_eq!(summary.capture_count, 2);
    assert_eq!(summary.logical_item_count, 3);
    assert_eq!(summary.preserved_blank_backs, 1);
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
fn tampered_asset_fails_verification() {
    let boxed = WorkedBox::seeded("tamper-asset");
    let asset = boxed.raw(&boxed.back_sha);
    let mut bytes = std::fs::read(&asset).expect("read");
    bytes.push(1);
    std::fs::write(&asset, bytes).expect("write");
    let report = verify(&boxed.root).expect("verify");
    assert!(!report.ok);
    assert_eq!(report.issues.len(), 1);
    assert!(matches!(
        report.issues[0].kind,
        IssueKind::AssetHashMismatch { .. }
    ));
}

#[test]
fn tampered_ledger_line_breaks_the_hash_chain() {
    let boxed = WorkedBox::seeded("tamper-ledger");
    let ledger = boxed.root.join("archive/ledger.jsonl");
    let text = std::fs::read_to_string(&ledger).expect("ledger");
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    lines[2] = lines[2].replace("item_P1", "item_P9");
    std::fs::write(&ledger, format!("{}\n", lines.join("\n"))).expect("write");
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
fn tampered_manifest_head_fails_verification() {
    let boxed = WorkedBox::seeded("tamper-manifest");
    let manifest = boxed.root.join("archive/manifest.json");
    let text = std::fs::read_to_string(&manifest).expect("manifest");
    std::fs::write(
        &manifest,
        text.replace("\"record_count\": 15", "\"record_count\": 14"),
    )
    .expect("write");
    let report = verify(&boxed.root).expect("verify");
    assert!(!report.ok);
    assert_eq!(report.archive_issues.len(), 1);
}

#[test]
fn missing_asset_is_reported() {
    let boxed = WorkedBox::seeded("missing");
    std::fs::remove_file(boxed.raw(&boxed.front_sha)).expect("remove");
    let report = verify(&boxed.root).expect("verify");
    assert!(!report.ok);
    assert!(
        report
            .issues
            .iter()
            .any(|issue| matches!(issue.kind, IssueKind::AssetMissing { .. }))
    );
}

#[test]
fn uninitialized_and_dirty_roots_fail_fast() {
    let root = std::env::temp_dir().join(format!("platenpus-empty-{}", std::process::id()));
    let dirty = std::env::temp_dir().join(format!("platenpus-dirty-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&dirty);
    std::fs::create_dir_all(&root).expect("root");
    assert!(matches!(status(&root), Err(CoreError::NotInitialized(_))));
    std::fs::create_dir_all(dirty.join("archive")).expect("archive");
    std::fs::write(dirty.join("archive/notes.txt"), b"x").expect("stray");
    assert!(matches!(
        platenpus_core::init(&dirty),
        Err(CoreError::DirtyArchive(_))
    ));
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&dirty);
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
fn failed_ingest_never_leaves_an_orphan_asset() {
    let boxed = WorkedBox::seeded("orphan");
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

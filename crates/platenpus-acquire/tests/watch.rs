use platenpus_acquire::{FolderIngestRequest, ingest_folder};
use platenpus_contracts::{BatchId, PhysicalSide, ProducerVersion};
use platenpus_core::{init, status, verify};
use platenpus_fixtures::{Content, Print, render_sheet, sandbox, write_png};

fn request(folder: &std::path::Path) -> FolderIngestRequest {
    FolderIngestRequest {
        folder: folder.to_path_buf(),
        batch_id: BatchId::new("batch_watch").expect("batch"),
        side: PhysicalSide::Front,
        producer_version: ProducerVersion::new("test/1").expect("producer"),
    }
}

fn print(center: [f64; 2]) -> Print {
    Print {
        center,
        size: [200.0, 150.0],
        angle_deg: 4.0,
        content: Content::Stripes { period: 7.0 },
    }
}

#[test]
fn repeated_folder_ingest_is_idempotent_and_skips_archived_bytes() {
    let root = sandbox("acquire-watch-root");
    init(&root).expect("init");
    let folder = sandbox("acquire-watch-folder");
    write_png(
        &folder.join("a.png"),
        &render_sheet(600, 400, &[print([200.0, 200.0])]),
    );
    write_png(
        &folder.join("b.png"),
        &render_sheet(600, 400, &[print([400.0, 200.0])]),
    );
    std::fs::write(folder.join("notes.txt"), b"ignored").expect("notes");

    let first = ingest_folder(&root, &request(&folder)).expect("first");
    assert_eq!(first.ingested.len(), 2);
    assert!(first.skipped_existing.is_empty());
    assert!(first.rejected.is_empty());

    let second = ingest_folder(&root, &request(&folder)).expect("second");
    assert!(second.ingested.is_empty());
    assert_eq!(second.skipped_existing.len(), 2);
    assert_eq!(status(&root).expect("status").capture_count, 2);
    assert!(verify(&root, None).expect("verify").ok);
}

#[test]
fn empty_files_are_rejected_without_blocking_the_batch() {
    let root = sandbox("acquire-watch-empty-root");
    init(&root).expect("init");
    let folder = sandbox("acquire-watch-empty-folder");
    std::fs::write(folder.join("empty.png"), b"").expect("empty");
    write_png(
        &folder.join("good.png"),
        &render_sheet(400, 300, &[print([200.0, 150.0])]),
    );
    let report = ingest_folder(&root, &request(&folder)).expect("ingest");
    assert_eq!(report.ingested.len(), 1);
    assert_eq!(report.rejected.len(), 1);
    assert_eq!(report.rejected[0].file_name(), "empty.png");
}

#[test]
fn duplicate_bytes_inside_one_batch_are_ingested_once() {
    let root = sandbox("acquire-watch-dup-root");
    init(&root).expect("init");
    let folder = sandbox("acquire-watch-dup-folder");
    let image = render_sheet(400, 300, &[print([200.0, 150.0])]);
    write_png(&folder.join("one.png"), &image);
    write_png(&folder.join("two.png"), &image);
    let report = ingest_folder(&root, &request(&folder)).expect("ingest");
    assert_eq!(report.ingested.len(), 1);
    assert_eq!(report.skipped_existing.len(), 1);
}

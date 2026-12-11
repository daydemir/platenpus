use platenpus_acquire::{FolderIngestRequest, FolderReject, WatchOptions, ingest_folder};
use platenpus_contracts::{BatchId, PhysicalSide, ProducerVersion};
use platenpus_core::{init, status, verify};
use platenpus_fixtures::{Content, Print, encode_png, render_sheet, sandbox, write_png};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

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

    let options = WatchOptions::default();
    let first = ingest_folder(&root, &request(&folder), &options).expect("first");
    assert_eq!(first.ingested.len(), 2);
    assert!(first.skipped_existing.is_empty());
    assert!(first.rejected.is_empty());

    let second = ingest_folder(&root, &request(&folder), &options).expect("second");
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
    let report = ingest_folder(&root, &request(&folder), &WatchOptions::default()).expect("ingest");
    assert_eq!(report.ingested.len(), 1);
    assert_eq!(report.rejected.len(), 1);
    assert!(matches!(
        &report.rejected[0],
        FolderReject::Empty { file_name } if file_name == "empty.png"
    ));
}

#[test]
fn undecodable_files_are_rejected_as_corrupt() {
    let root = sandbox("acquire-watch-corrupt-root");
    init(&root).expect("init");
    let folder = sandbox("acquire-watch-corrupt-folder");
    std::fs::write(folder.join("broken.png"), b"not an image").expect("broken");
    write_png(
        &folder.join("good.png"),
        &render_sheet(400, 300, &[print([200.0, 150.0])]),
    );
    let report = ingest_folder(&root, &request(&folder), &WatchOptions::default()).expect("ingest");
    assert_eq!(report.ingested.len(), 1);
    assert!(matches!(
        &report.rejected[0],
        FolderReject::Corrupt { file_name, .. } if file_name == "broken.png"
    ));
    assert_eq!(status(&root).expect("status").capture_count, 1);
}

#[test]
fn files_that_change_during_the_stability_window_are_rejected() {
    let root = sandbox("acquire-watch-unstable-root");
    init(&root).expect("init");
    let folder = sandbox("acquire-watch-unstable-folder");
    let path = folder.join("growing.png");
    std::fs::write(
        &path,
        encode_png(&render_sheet(300, 200, &[print([150.0, 100.0])])),
    )
    .expect("sheet");
    let running = Arc::new(AtomicBool::new(true));
    let writer_flag = Arc::clone(&running);
    let writer_path = path.clone();
    let writer = std::thread::spawn(move || {
        while writer_flag.load(Ordering::SeqCst) {
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&writer_path)
                .expect("append");
            std::io::Write::write_all(&mut file, b"\0").expect("append bytes");
            std::thread::sleep(Duration::from_millis(2));
        }
    });
    let options = WatchOptions {
        stability_window: Duration::from_millis(60),
    };
    let report = ingest_folder(&root, &request(&folder), &options).expect("ingest");
    running.store(false, Ordering::SeqCst);
    writer.join().expect("writer");
    assert_eq!(report.ingested.len(), 0);
    assert!(matches!(
        &report.rejected[0],
        FolderReject::Unstable { file_name } if file_name == "growing.png"
    ));
}

#[test]
fn duplicate_bytes_inside_one_batch_are_ingested_once() {
    let root = sandbox("acquire-watch-dup-root");
    init(&root).expect("init");
    let folder = sandbox("acquire-watch-dup-folder");
    let image = render_sheet(400, 300, &[print([200.0, 150.0])]);
    write_png(&folder.join("one.png"), &image);
    write_png(&folder.join("two.png"), &image);
    let report = ingest_folder(&root, &request(&folder), &WatchOptions::default()).expect("ingest");
    assert_eq!(report.ingested.len(), 1);
    assert_eq!(report.skipped_existing.len(), 1);
}

#[test]
fn watch_ingests_late_files_and_stops_on_cancel() {
    use platenpus_acquire::{CancelToken, watch_folder};
    use std::time::Instant;

    let root = sandbox("acquire-watch-loop-root");
    init(&root).expect("init");
    let folder = sandbox("acquire-watch-loop-folder");
    write_png(
        &folder.join("first.png"),
        &render_sheet(400, 300, &[print([150.0, 150.0])]),
    );
    let token = CancelToken::default();
    let watch_root = root.clone();
    let watch_request = request(&folder);
    let watch_token = token.clone();
    let watcher = std::thread::spawn(move || {
        watch_folder(
            &watch_root,
            &watch_request,
            &WatchOptions::default(),
            Duration::from_millis(20),
            None,
            &watch_token,
        )
    });
    let wait_for_count = |count| {
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(10) {
            if status(&root).is_ok_and(|summary| summary.capture_count == count) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    };
    let first_seen = wait_for_count(1);
    write_png(
        &folder.join("late.png"),
        &render_sheet(400, 300, &[print([250.0, 150.0])]),
    );
    let late_seen = wait_for_count(2);
    token.cancel();
    watcher
        .join()
        .expect("watch thread")
        .expect("cancelled cleanly");
    assert!(first_seen);
    assert!(late_seen);
    assert_eq!(status(&root).expect("status").capture_count, 2);
    assert!(verify(&root, None).expect("verify").ok);
}

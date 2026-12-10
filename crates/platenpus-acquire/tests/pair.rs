use platenpus_acquire::{PairOptions, SplitOptions, pair_captures, split_capture};
use platenpus_contracts::{
    BackStatus, BatchId, FlipModel, PhysicalSide, ProducerVersion, RecordId,
};
use platenpus_core::{IngestRequest, LedgerRecord, entries, ingest_file, init, status, verify};
use platenpus_fixtures::{Content, Print, render_sheet, sandbox, write_png};

fn front_prints() -> Vec<Print> {
    vec![
        Print {
            center: [300.0, 250.0],
            size: [260.0, 200.0],
            angle_deg: 0.0,
            content: Content::Stripes { period: 10.0 },
        },
        Print {
            center: [1000.0, 250.0],
            size: [260.0, 200.0],
            angle_deg: 0.0,
            content: Content::Stripes { period: 8.0 },
        },
        Print {
            center: [300.0, 720.0],
            size: [260.0, 200.0],
            angle_deg: 0.0,
            content: Content::Stripes { period: 12.0 },
        },
        Print {
            center: [1000.0, 720.0],
            size: [260.0, 200.0],
            angle_deg: 0.0,
            content: Content::Stripes { period: 6.0 },
        },
    ]
}

fn back_prints() -> Vec<Print> {
    vec![
        Print {
            center: [300.0, 250.0],
            size: [260.0, 200.0],
            angle_deg: 0.0,
            content: Content::Blank,
        },
        Print {
            center: [1000.0, 250.0],
            size: [260.0, 200.0],
            angle_deg: 0.0,
            content: Content::Stripes { period: 9.0 },
        },
        Print {
            center: [300.0, 720.0],
            size: [260.0, 200.0],
            angle_deg: 0.0,
            content: Content::Blank,
        },
        Print {
            center: [1000.0, 720.0],
            size: [260.0, 200.0],
            angle_deg: 0.0,
            content: Content::Stripes { period: 13.0 },
        },
        Print {
            center: [700.0, 930.0],
            size: [240.0, 100.0],
            angle_deg: 0.0,
            content: Content::Stripes { period: 7.0 },
        },
    ]
}

fn ingest(root: &std::path::Path, name: &str, capture_id: &RecordId, image: &image::RgbImage) {
    let source = root.join(name);
    write_png(&source, image);
    ingest_file(
        root,
        IngestRequest {
            source_path: source,
            icc_profile: None,
            ir_plane: None,
            capture_id: capture_id.clone(),
            batch_id: BatchId::new("batch_pair").expect("batch"),
            side: PhysicalSide::Front,
            producer_version: ProducerVersion::new("test/1").expect("producer"),
        },
    )
    .expect("ingest");
}

#[test]
fn pairing_preserves_every_back_and_pairs_blanks() {
    let root = sandbox("acquire-pair");
    init(&root).expect("init");
    let producer = ProducerVersion::new("test/1").expect("producer");
    let front_capture = RecordId::new("cap_pair_front").expect("front");
    let back_capture = RecordId::new("cap_pair_back").expect("back");
    ingest(
        &root,
        "front.png",
        &front_capture,
        &render_sheet(1400, 1000, &front_prints()),
    );
    ingest(
        &root,
        "back.png",
        &back_capture,
        &render_sheet(1400, 1000, &back_prints()),
    );
    let split = split_capture(
        &root,
        &front_capture,
        None,
        &SplitOptions::default(),
        &producer,
    )
    .expect("split");
    assert_eq!(split.receipts.len(), 4);

    let report = pair_captures(
        &root,
        &front_capture,
        &back_capture,
        &PairOptions {
            flip_model: FlipModel::Duplex,
            ..PairOptions::default()
        },
        &producer,
    )
    .expect("pair");

    assert_eq!(report.assignments.len(), 4);
    let blanks = report
        .assignments
        .iter()
        .filter(|assignment| assignment.status == BackStatus::PairedBlank)
        .count();
    let annotated = report
        .assignments
        .iter()
        .filter(|assignment| assignment.status == BackStatus::PairedAuto)
        .count();
    assert_eq!(blanks, 2);
    assert_eq!(annotated, 2);
    assert_eq!(report.orphan_backs.len(), 1);
    assert!(
        report
            .assignments
            .iter()
            .all(|assignment| assignment.confidence.is_some())
    );

    let summary = status(&root).expect("status");
    assert_eq!(summary.preserved_blank_backs, 2);
    assert_eq!(summary.geometry_revisions_by_item.len(), 5);

    let preserved = entries(&root)
        .expect("entries")
        .into_iter()
        .filter_map(|entry| LedgerRecord::from_json(entry.record_raw().get()).ok())
        .filter_map(|record| match record {
            LedgerRecord::Geometry(geometry) => Some(geometry),
            _ => None,
        })
        .filter(|geometry| {
            geometry
                .back_association
                .capture
                .as_ref()
                .is_some_and(|capture| capture.capture_id == back_capture)
        })
        .count();
    assert_eq!(preserved, 5);

    let report = verify(&root, None).expect("verify");
    assert!(report.ok);
}

#[test]
fn pairing_without_front_geometry_fails_fast() {
    let root = sandbox("acquire-pair-empty");
    init(&root).expect("init");
    let producer = ProducerVersion::new("test/1").expect("producer");
    let front_capture = RecordId::new("cap_pair_front").expect("front");
    let back_capture = RecordId::new("cap_pair_back").expect("back");
    ingest(
        &root,
        "front.png",
        &front_capture,
        &render_sheet(1400, 1000, &front_prints()),
    );
    ingest(
        &root,
        "back.png",
        &back_capture,
        &render_sheet(1400, 1000, &back_prints()),
    );
    assert!(matches!(
        pair_captures(
            &root,
            &front_capture,
            &back_capture,
            &PairOptions::default(),
            &producer,
        ),
        Err(platenpus_acquire::AcquireError::InvalidRequest(_))
    ));
}

use platenpus_acquire::{
    AcquireError, AcquireErrorKind, ConfirmPairRequest, ErrorKind, PairAssociationFault,
    PairConfirmationFault, PairOptions, PairReport, PairSideRole, SplitCut, SplitOptions,
    confirm_pair, pair_captures, split_capture,
};
use platenpus_contracts::{
    BackStatus, BatchId, FlipModel, ItemGeometryRecord, ItemKind, LogicalItemId, PhysicalSide,
    ProducerVersion, RecordId, ReviewState, Revision, Sha256Digest,
};
use platenpus_core::{
    IngestRequest, LedgerRecord, append, entries, geometry_head, ingest_file, init, status, verify,
};
use platenpus_fixtures::{
    Content, Print, fill_gray_rect, render_sheet, sandbox, tilted_card, write_png,
};
use serde_json::Value;
use std::path::PathBuf;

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

fn ingest_capture(
    root: &std::path::Path,
    name: &str,
    capture_id: &RecordId,
    side: PhysicalSide,
    batch_id: &str,
    image: &image::RgbImage,
) {
    let source = root.join(name);
    write_png(&source, image);
    ingest_file(
        root,
        IngestRequest {
            source_path: source,
            icc_profile: None,
            ir_plane: None,
            capture_id: capture_id.clone(),
            batch_id: BatchId::new(batch_id).expect("batch"),
            side,
            producer_version: ProducerVersion::new("test/1").expect("producer"),
        },
    )
    .expect("ingest");
}

fn ingest(
    root: &std::path::Path,
    name: &str,
    capture_id: &RecordId,
    side: PhysicalSide,
    image: &image::RgbImage,
) {
    ingest_capture(root, name, capture_id, side, "batch_pair", image);
}

fn run_pair(
    label: &str,
    flip_model: FlipModel,
    front: &[Print],
    back: &[Print],
) -> (PathBuf, PairReport) {
    run_pair_with_back(label, flip_model, front, &render_sheet(1400, 1000, back))
}

fn run_pair_with_back(
    label: &str,
    flip_model: FlipModel,
    front: &[Print],
    back: &image::RgbImage,
) -> (PathBuf, PairReport) {
    run_pair_images(
        label,
        &render_sheet(1400, 1000, front),
        back,
        &PairOptions {
            flip_model,
            ..PairOptions::default()
        },
    )
}

fn run_pair_images(
    label: &str,
    front: &image::RgbImage,
    back: &image::RgbImage,
    options: &PairOptions,
) -> (PathBuf, PairReport) {
    let root = sandbox(label);
    init(&root).expect("init");
    let producer = ProducerVersion::new("test/1").expect("producer");
    let front_capture = RecordId::new("cap_front").expect("front");
    let back_capture = RecordId::new("cap_back").expect("back");
    ingest(
        &root,
        "front.png",
        &front_capture,
        PhysicalSide::Front,
        front,
    );
    ingest(&root, "back.png", &back_capture, PhysicalSide::Back, back);
    split_capture(
        &root,
        &front_capture,
        None,
        &SplitOptions::default(),
        &producer,
    )
    .expect("split");
    let report =
        pair_captures(&root, &front_capture, &back_capture, options, &producer).expect("pair");
    (root, report)
}

fn receipt_record(report: &PairReport, index: usize) -> Value {
    serde_json::from_str(report.receipts[index].record_raw().get()).expect("record json")
}

#[test]
fn pairing_preserves_every_back_and_pairs_blanks() {
    let (root, report) = run_pair(
        "acquire-pair",
        FlipModel::Duplex,
        &front_prints(),
        &back_prints(),
    );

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

    let back_capture = RecordId::new("cap_back").expect("back");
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
fn a_near_white_blank_back_is_paired_and_preserved() {
    let front = [Print {
        center: [400.0, 400.0],
        size: [260.0, 200.0],
        angle_deg: 0.0,
        content: Content::Stripes { period: 10.0 },
    }];
    let back = [Print {
        center: [400.0, 400.0],
        size: [260.0, 200.0],
        angle_deg: 0.0,
        content: Content::Tone { level: 226.0 },
    }];
    let (root, report) = run_pair("acquire-pair-near-white", FlipModel::Duplex, &front, &back);
    assert_eq!(report.assignments.len(), 1);
    assert_eq!(report.assignments[0].status, BackStatus::PairedBlank);
    assert_eq!(status(&root).expect("status").preserved_blank_backs, 1);
    let record = receipt_record(&report, 0);
    assert_eq!(record["back_association"]["status"], "paired_blank");
    assert_eq!(
        record["back_association"]["capture"]["capture_id"],
        "cap_back"
    );
    assert!(verify(&root, None).expect("verify").ok);
}

#[test]
fn sheet_horizontal_flips_are_mirrored_before_pairing() {
    let front = [Print {
        center: [300.0, 250.0],
        size: [260.0, 200.0],
        angle_deg: 0.0,
        content: Content::Stripes { period: 10.0 },
    }];
    let back = [Print {
        center: [1100.0, 250.0],
        size: [260.0, 200.0],
        angle_deg: 0.0,
        content: Content::Stripes { period: 10.0 },
    }];
    let (_root, report) = run_pair(
        "acquire-pair-horizontal",
        FlipModel::SheetHorizontal,
        &front,
        &back,
    );
    assert_eq!(report.assignments.len(), 1);
    assert_eq!(report.assignments[0].status, BackStatus::PairedAuto);
    assert_eq!(report.assignments[0].back_region_index, Some(0));
}

#[test]
fn sheet_vertical_flips_are_mirrored_before_pairing() {
    let front = [Print {
        center: [300.0, 250.0],
        size: [260.0, 200.0],
        angle_deg: 0.0,
        content: Content::Stripes { period: 10.0 },
    }];
    let back = [Print {
        center: [300.0, 750.0],
        size: [260.0, 200.0],
        angle_deg: 0.0,
        content: Content::Stripes { period: 10.0 },
    }];
    let (_root, report) = run_pair(
        "acquire-pair-vertical",
        FlipModel::SheetVertical,
        &front,
        &back,
    );
    assert_eq!(report.assignments.len(), 1);
    assert_eq!(report.assignments[0].status, BackStatus::PairedAuto);
    assert_eq!(report.assignments[0].back_region_index, Some(0));
}

#[test]
fn equidistant_backs_are_ambiguous_and_list_detected_regions() {
    let front = [Print {
        center: [600.0, 700.0],
        size: [200.0, 140.0],
        angle_deg: 0.0,
        content: Content::Stripes { period: 10.0 },
    }];
    let back = [
        Print {
            center: [250.0, 180.0],
            size: [300.0, 220.0],
            angle_deg: 0.0,
            content: Content::Stripes { period: 11.0 },
        },
        Print {
            center: [500.0, 330.0],
            size: [300.0, 220.0],
            angle_deg: 0.0,
            content: Content::Stripes { period: 7.0 },
        },
        Print {
            center: [450.0, 700.0],
            size: [200.0, 140.0],
            angle_deg: 0.0,
            content: Content::Stripes { period: 9.0 },
        },
        Print {
            center: [750.0, 700.0],
            size: [200.0, 140.0],
            angle_deg: 0.0,
            content: Content::Stripes { period: 9.0 },
        },
    ];
    let (_root, report) = run_pair("acquire-pair-ambiguous", FlipModel::Duplex, &front, &back);
    assert_eq!(report.assignments.len(), 1);
    assert_eq!(report.assignments[0].status, BackStatus::Ambiguous);
    assert_eq!(report.assignments[0].back_region_index, None);
    let record = receipt_record(&report, 0);
    let geometry: platenpus_contracts::ItemGeometryRecord =
        serde_json::from_value(record).expect("geometry");
    let indices = geometry
        .back_association
        .candidate_alternatives
        .iter()
        .map(|alt| alt.back_region_index)
        .collect::<Vec<_>>();
    assert_eq!(indices, [Some(1), Some(2)]);
}

#[test]
fn far_apart_captures_project_a_blank_and_preserve_the_orphan_back() {
    let front = [Print {
        center: [300.0, 250.0],
        size: [260.0, 200.0],
        angle_deg: 0.0,
        content: Content::Stripes { period: 10.0 },
    }];
    let back = [Print {
        center: [1200.0, 900.0],
        size: [160.0, 120.0],
        angle_deg: 0.0,
        content: Content::Stripes { period: 10.0 },
    }];
    let (root, report) = run_pair("acquire-pair-far", FlipModel::Duplex, &front, &back);
    assert_eq!(report.assignments.len(), 1);
    assert_eq!(report.assignments[0].status, BackStatus::PairedBlank);
    assert_eq!(report.orphan_backs, [0]);
    let orphan = receipt_record(&report, report.receipts.len() - 1);
    assert_eq!(orphan["item_kind"], "orphan_back");
    assert_eq!(orphan["back_association"]["status"], "unmatched");
    assert!(verify(&root, None).expect("verify").ok);
}

#[test]
fn pairing_without_front_geometry_fails_fast() {
    let root = sandbox("acquire-pair-empty");
    init(&root).expect("init");
    let producer = ProducerVersion::new("test/1").expect("producer");
    let front_capture = RecordId::new("cap_front").expect("front");
    let back_capture = RecordId::new("cap_back").expect("back");
    ingest(
        &root,
        "front.png",
        &front_capture,
        PhysicalSide::Front,
        &render_sheet(1400, 1000, &front_prints()),
    );
    ingest(
        &root,
        "back.png",
        &back_capture,
        PhysicalSide::Back,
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
        Err(platenpus_acquire::AcquireError::MissingGeometry { .. })
    ));
}

#[test]
fn an_unsegmented_white_back_is_preserved_at_the_mirrored_polygon() {
    let front = [Print {
        center: [300.0, 250.0],
        size: [260.0, 200.0],
        angle_deg: 0.0,
        content: Content::Stripes { period: 10.0 },
    }];
    let back = image::RgbImage::from_pixel(1400, 1000, image::Rgb([255; 3]));
    let (root, report) = run_pair_with_back(
        "acquire-pair-white",
        FlipModel::SheetHorizontal,
        &front,
        &back,
    );
    assert_eq!(report.assignments[0].status, BackStatus::PairedBlank);
    assert_eq!(report.assignments[0].back_region_index, None);
    assert!(report.orphan_backs.is_empty());
    let geometry: platenpus_contracts::ItemGeometryRecord =
        serde_json::from_value(receipt_record(&report, 0)).expect("geometry");
    let polygon = geometry
        .back_association
        .polygon_px
        .expect("projected polygon");
    let front_polygon = geometry.front_region.expect("front region").polygon_px;
    for (front_point, back_point) in front_polygon.iter().zip(polygon) {
        let [fx, fy]: [f64; 2] = (*front_point).into();
        let [bx, by]: [f64; 2] = back_point.into();
        assert!((fx + bx - 1400.0).abs() < 0.01);
        assert!((fy - by).abs() < 0.01);
    }
    assert_eq!(status(&root).expect("status").preserved_blank_backs, 1);
    assert!(verify(&root, None).expect("verify").ok);
}

#[test]
fn unsegmented_nonblank_content_is_retained_as_a_projected_alternative() {
    let front = [Print {
        center: [300.0, 250.0],
        size: [260.0, 200.0],
        angle_deg: 0.0,
        content: Content::Stripes { period: 10.0 },
    }];
    let back = image::RgbImage::from_fn(1400, 1000, |x, y| {
        image::Rgb([120 + ((x + y) % 2) as u8 * 8; 3])
    });
    let (root, report) = run_pair_with_back(
        "acquire-pair-projected-content",
        FlipModel::Duplex,
        &front,
        &back,
    );
    assert_eq!(report.assignments[0].status, BackStatus::Ambiguous);
    assert!(report.orphan_backs.is_empty());
    let geometry: platenpus_contracts::ItemGeometryRecord =
        serde_json::from_value(receipt_record(&report, 0)).expect("geometry");
    let alt = &geometry.back_association.candidate_alternatives[0];
    assert_eq!(alt.capture_id.as_str(), "cap_back");
    assert_eq!(alt.back_region_index, None);
    assert_eq!(
        alt.polygon_px.as_ref(),
        Some(&geometry.front_region.expect("front").polygon_px)
    );
    assert!(verify(&root, None).expect("verify").ok);
}

#[test]
fn mirrored_pairing_scales_centroids_and_extents_when_scan_dimensions_differ() {
    let front = render_sheet(
        1200,
        900,
        &[Print {
            center: [200.0, 650.0],
            size: [300.0, 220.0],
            angle_deg: 0.0,
            content: Content::Stripes { period: 10.0 },
        }],
    );
    let sx = 1220.0 / 1200.0;
    let sy = 910.0 / 900.0;
    let back = render_sheet(
        1220,
        910,
        &[Print {
            center: [1000.0 * sx, 650.0 * sy],
            size: [300.0 * sx, 220.0 * sy],
            angle_deg: 0.0,
            content: Content::Stripes { period: 10.0 },
        }],
    );
    let (root, report) = run_pair_images(
        "acquire-pair-scaled",
        &front,
        &back,
        &PairOptions {
            flip_model: FlipModel::SheetHorizontal,
            max_match_cost: platenpus_contracts::NonNegativeFinite::new(0.005).expect("cost"),
            ..PairOptions::default()
        },
    );
    assert_eq!(report.assignments.len(), 1);
    assert_eq!(report.assignments[0].status, BackStatus::PairedAuto);
    assert_eq!(report.assignments[0].back_region_index, Some(0));
    assert!(report.assignments[0].cost.expect("cost") < 0.005);
    assert!(report.orphan_backs.is_empty());
    assert!(verify(&root, None).expect("verify").ok);
}

#[test]
fn re_pair_supersedes_front_and_orphan_heads_and_retains_backs() {
    let (root, first) = run_pair(
        "acquire-repair",
        FlipModel::Duplex,
        &front_prints(),
        &back_prints(),
    );
    let front = RecordId::new("cap_front").expect("front");
    let back = RecordId::new("cap_back").expect("back");
    let second = pair_captures(
        &root,
        &front,
        &back,
        &PairOptions {
            flip_model: FlipModel::SheetHorizontal,
            ..PairOptions::default()
        },
        &ProducerVersion::new("test/2").expect("producer"),
    )
    .expect("repair");
    assert_eq!(second.assignments.len(), 4);
    assert_eq!(second.orphan_backs, first.orphan_backs);
    assert_eq!(second.receipts.len(), 5);
    for (old, new) in first.receipts.iter().zip(&second.receipts) {
        let old: platenpus_contracts::ItemGeometryRecord =
            serde_json::from_str(old.record_raw().get()).expect("old");
        let new: platenpus_contracts::ItemGeometryRecord =
            serde_json::from_str(new.record_raw().get()).expect("new");
        assert_eq!(new.logical_item_id, old.logical_item_id);
        assert_eq!(new.revision.get(), old.revision.get() + 1);
        assert_ne!(new.id, old.id);
        assert_eq!(new.supersedes, Some(old.id));
        assert_eq!(new.back_association.capture, old.back_association.capture);
        assert_eq!(
            new.back_association.flip_model_used,
            FlipModel::SheetHorizontal
        );
    }
    let covered = |report: &PairReport| {
        report
            .assignments
            .iter()
            .filter_map(|assignment| assignment.back_region_index)
            .chain(report.orphan_backs.iter().copied())
            .collect::<std::collections::BTreeSet<_>>()
    };
    assert_eq!(covered(&first), covered(&second));
    assert_ne!(
        first.assignments[0].back_region_index,
        second.assignments[0].back_region_index
    );
    let summary = status(&root).expect("status");
    assert_eq!(summary.preserved_blank_backs, 2);
    assert_eq!(summary.geometry_revisions_by_item.len(), 5);
    assert!(verify(&root, None).expect("verify").ok);
}

#[test]
fn re_pair_retires_orphan_heads_that_become_paired_and_can_orphan_again() {
    use platenpus_contracts::{ItemGeometryRecord, ItemKind, NonNegativeFinite};
    use platenpus_core::geometry_heads;

    let front = render_sheet(
        600,
        400,
        &[Print {
            center: [250.0, 200.0],
            size: [180.0, 120.0],
            angle_deg: 0.0,
            content: Content::Stripes { period: 10.0 },
        }],
    );
    let back = render_sheet(
        600,
        400,
        &[Print {
            center: [300.0, 200.0],
            size: [180.0, 120.0],
            angle_deg: 0.0,
            content: Content::Stripes { period: 10.0 },
        }],
    );
    let tight = PairOptions {
        flip_model: FlipModel::SheetHorizontal,
        max_match_cost: NonNegativeFinite::new(0.001).expect("cost"),
        ..PairOptions::default()
    };
    let (root, first) = run_pair_images("acquire-retire-orphan", &front, &back, &tight);
    assert_eq!(first.orphan_backs, [0]);
    let original: ItemGeometryRecord =
        serde_json::from_value(receipt_record(&first, 1)).expect("orphan");
    assert_eq!(original.item_kind, ItemKind::OrphanBack);

    let front_id = RecordId::new("cap_front").expect("front");
    let back_id = RecordId::new("cap_back").expect("back");
    let producer = ProducerVersion::new("test/2").expect("producer");
    let relaxed = PairOptions {
        max_match_cost: NonNegativeFinite::new(0.3).expect("cost"),
        ..tight.clone()
    };
    let second = pair_captures(&root, &front_id, &back_id, &relaxed, &producer).expect("repair");
    assert_eq!(second.assignments[0].status, BackStatus::PairedAuto);
    assert!(second.orphan_backs.is_empty());
    assert!(geometry_heads(&root, &back_id).expect("heads").is_empty());
    assert_eq!(second.receipts.len(), 2);
    let retired: ItemGeometryRecord =
        serde_json::from_value(receipt_record(&second, 1)).expect("retired");
    assert_eq!(retired.logical_item_id, original.logical_item_id);
    assert_eq!(retired.supersedes, Some(original.id));
    assert_eq!(retired.revision.get(), original.revision.get() + 1);
    assert_eq!(retired.back_association.status, BackStatus::NoneCaptured);
    assert_eq!(retired.back_association.capture, None);
    assert_eq!(retired.back_association.flip_model_used, FlipModel::None);
    retired.validate().expect("valid retirement");
    assert!(verify(&root, None).expect("verify").ok);

    let repeat = pair_captures(&root, &front_id, &back_id, &relaxed, &producer).expect("repeat");
    assert_eq!(repeat.receipts.len(), 1);
    let third = pair_captures(&root, &front_id, &back_id, &tight, &producer).expect("orphan again");
    assert_eq!(third.orphan_backs, [0]);
    let active = geometry_heads(&root, &back_id).expect("heads");
    assert_eq!(active.len(), 1);
    assert_ne!(active[0].logical_item_id, original.logical_item_id);
    assert!(verify(&root, None).expect("verify").ok);
}

#[test]
fn equidistant_fronts_contesting_one_back_are_both_ambiguous() {
    let front = [
        Print {
            center: [450.0, 500.0],
            size: [200.0, 140.0],
            angle_deg: 0.0,
            content: Content::Stripes { period: 9.0 },
        },
        Print {
            center: [750.0, 500.0],
            size: [200.0, 140.0],
            angle_deg: 0.0,
            content: Content::Stripes { period: 9.0 },
        },
    ];
    let back = [Print {
        center: [600.0, 500.0],
        size: [200.0, 140.0],
        angle_deg: 0.0,
        content: Content::Stripes { period: 9.0 },
    }];
    let (root, report) = run_pair("contested-back", FlipModel::Duplex, &front, &back);
    assert_eq!(report.assignments.len(), 2);
    for assignment in &report.assignments {
        assert_eq!(assignment.status, BackStatus::Ambiguous);
        assert_eq!(assignment.back_region_index, None);
    }
    assert_eq!(report.orphan_backs, vec![0]);
    assert!(platenpus_core::verify(&root, None).expect("verify").ok);
}

fn confirmation_request(
    head: &ItemGeometryRecord,
    producer: &ProducerVersion,
) -> ConfirmPairRequest {
    ConfirmPairRequest {
        logical_item_id: head.logical_item_id.clone(),
        expected_geometry_revision: head.revision,
        back_capture_id: RecordId::new("cap_back").expect("back"),
        back_sha256: head
            .back_association
            .capture
            .as_ref()
            .expect("paired back")
            .sha256
            .clone(),
        producer_version: producer.clone(),
    }
}

#[test]
fn pair_captures_rejects_invalid_inputs_without_touching_the_ledger() {
    let root = sandbox("acquire-pair-preflight");
    init(&root).expect("init");
    let producer = ProducerVersion::new("test/1").expect("producer");
    let front_image = render_sheet(1400, 1000, &front_prints());
    let back_image = render_sheet(1400, 1000, &back_prints());
    let front = RecordId::new("cap_front").expect("front");
    let back = RecordId::new("cap_back").expect("back");
    let wrong_front = RecordId::new("cap_wrong_front").expect("wrong front");
    let cross_back = RecordId::new("cap_cross_back").expect("cross back");
    ingest(
        &root,
        "front.png",
        &front,
        PhysicalSide::Front,
        &front_image,
    );
    ingest(&root, "back.png", &back, PhysicalSide::Back, &back_image);
    ingest(
        &root,
        "wrong.png",
        &wrong_front,
        PhysicalSide::Front,
        &front_image,
    );
    ingest_capture(
        &root,
        "cross.png",
        &cross_back,
        PhysicalSide::Back,
        "batch_other",
        &back_image,
    );
    let before = entries(&root).expect("entries").len();
    let options = PairOptions::default();
    let same = pair_captures(&root, &front, &front, &options, &producer).expect_err("self pair");
    assert!(matches!(same, AcquireError::SameCapturePair { .. }));
    for model in [FlipModel::None, FlipModel::Manual] {
        let refused = pair_captures(
            &root,
            &front,
            &back,
            &PairOptions {
                flip_model: model,
                ..options.clone()
            },
            &producer,
        )
        .expect_err("unsupported flip model");
        assert!(matches!(
            refused,
            AcquireError::UnsupportedFlipModel { flip_model } if flip_model == model
        ));
    }
    let wrong_role =
        pair_captures(&root, &back, &front, &options, &producer).expect_err("back as front");
    assert!(matches!(
        wrong_role,
        AcquireError::InvalidPairSide {
            role: PairSideRole::Front,
            capture_id,
            side: PhysicalSide::Back,
        } if capture_id == back
    ));
    let wrong_side =
        pair_captures(&root, &front, &wrong_front, &options, &producer).expect_err("front as back");
    assert!(matches!(
        wrong_side,
        AcquireError::InvalidPairSide {
            role: PairSideRole::Back,
            capture_id,
            side: PhysicalSide::Front,
        } if capture_id == wrong_front
    ));
    let cross =
        pair_captures(&root, &front, &cross_back, &options, &producer).expect_err("cross batch");
    assert!(matches!(
        cross,
        AcquireError::CrossBatchPair {
            front_capture_id,
            back_capture_id,
            ..
        } if front_capture_id == front && back_capture_id == cross_back
    ));
    assert_eq!(entries(&root).expect("entries").len(), before);
    split_capture(&root, &front, None, &SplitOptions::default(), &producer).expect("split");
    let report = pair_captures(&root, &front, &back, &options, &producer).expect("valid pair");
    assert_eq!(report.assignments.len(), 4);
    assert!(verify(&root, None).expect("verify").ok);
}

#[test]
fn unknown_physical_sides_pair_as_suggested() {
    let root = sandbox("acquire-pair-unknown");
    init(&root).expect("init");
    let producer = ProducerVersion::new("test/1").expect("producer");
    let front = RecordId::new("cap_front").expect("front");
    let back = RecordId::new("cap_back").expect("back");
    ingest(
        &root,
        "front.png",
        &front,
        PhysicalSide::Unknown,
        &render_sheet(1400, 1000, &front_prints()),
    );
    ingest(
        &root,
        "back.png",
        &back,
        PhysicalSide::Unknown,
        &render_sheet(1400, 1000, &back_prints()),
    );
    split_capture(&root, &front, None, &SplitOptions::default(), &producer).expect("split");
    let report =
        pair_captures(&root, &front, &back, &PairOptions::default(), &producer).expect("pair");
    assert_eq!(report.assignments.len(), 4);
    for receipt in &report.receipts {
        let record: Value = serde_json::from_str(receipt.record_raw().get()).expect("record");
        assert_eq!(record["review_state"], "suggested");
    }
    assert!(verify(&root, None).expect("verify").ok);
}

#[test]
fn confirm_pair_approves_the_exact_geometry_and_rejects_stale_or_mismatched_requests() {
    let front = [Print {
        center: [300.0, 250.0],
        size: [260.0, 200.0],
        angle_deg: 0.0,
        content: Content::Stripes { period: 10.0 },
    }];
    let back = [Print {
        center: [300.0, 250.0],
        size: [260.0, 200.0],
        angle_deg: 0.0,
        content: Content::Stripes { period: 9.0 },
    }];
    let (root, report) = run_pair("acquire-confirm", FlipModel::Duplex, &front, &back);
    let producer = ProducerVersion::new("test/2").expect("producer");
    let item = report.assignments[0].logical_item_id.clone();
    let head = geometry_head(&root, &item)
        .expect("head")
        .expect("geometry");
    assert_eq!(head.review_state, ReviewState::Suggested);
    assert_eq!(head.back_association.status, BackStatus::PairedAuto);
    let before = entries(&root).expect("entries").len();
    let base = confirmation_request(&head, &producer);
    let next_revision = Revision::new(head.revision.get() + 1).expect("revision");

    let stale = ConfirmPairRequest {
        expected_geometry_revision: next_revision,
        ..base.clone()
    };
    assert!(matches!(
        confirm_pair(&root, &stale),
        Err(AcquireError::PairConfirmationRejected {
            fault: PairConfirmationFault::StaleGeometryRevision { expected, actual },
        }) if expected == next_revision && actual == head.revision
    ));
    let wrong_capture = ConfirmPairRequest {
        back_capture_id: RecordId::new("cap_other").expect("id"),
        ..base.clone()
    };
    assert!(matches!(
        confirm_pair(&root, &wrong_capture),
        Err(AcquireError::PairConfirmationRejected {
            fault: PairConfirmationFault::BackCaptureMismatch { expected, actual },
        }) if expected == RecordId::new("cap_other").expect("id")
            && actual == RecordId::new("cap_back").expect("back")
    ));
    let wrong_digest = ConfirmPairRequest {
        back_sha256: Sha256Digest::from_hex(&"0".repeat(64)).expect("digest"),
        ..base.clone()
    };
    assert!(matches!(
        confirm_pair(&root, &wrong_digest),
        Err(AcquireError::PairConfirmationRejected {
            fault: PairConfirmationFault::BackDigestMismatch,
        })
    ));
    let front_capture = head
        .front_region
        .as_ref()
        .expect("front")
        .capture
        .capture_id
        .clone();
    let same = ConfirmPairRequest {
        back_capture_id: front_capture.clone(),
        ..base.clone()
    };
    assert!(matches!(
        confirm_pair(&root, &same),
        Err(AcquireError::PairConfirmationRejected {
            fault: PairConfirmationFault::SameCapture { capture_id },
        }) if capture_id == front_capture
    ));
    let missing = ConfirmPairRequest {
        logical_item_id: LogicalItemId::new("item_absent").expect("item"),
        ..base.clone()
    };
    assert!(matches!(
        confirm_pair(&root, &missing),
        Err(AcquireError::PairConfirmationRejected {
            fault: PairConfirmationFault::MissingItem,
        })
    ));
    assert_eq!(entries(&root).expect("entries").len(), before);

    let confirmed = confirm_pair(&root, &base).expect("confirm");
    assert_eq!(confirmed.previous_revision, head.revision);
    assert_eq!(confirmed.confirmed_revision, next_revision);
    assert_eq!(confirmed.status, BackStatus::PairedConfirmed);
    assert_eq!(confirmed.review_state, ReviewState::Confirmed);
    let record: Value = serde_json::from_str(confirmed.receipt.record_raw().get()).expect("record");
    assert_eq!(record["review_state"], "confirmed");
    assert_eq!(record["back_association"]["status"], "paired_confirmed");
    assert_eq!(record["supersedes"], head.id.as_str());
    let latest = geometry_head(&root, &item)
        .expect("head")
        .expect("geometry");
    assert_eq!(latest.revision, next_revision);
    assert_eq!(latest.review_state, ReviewState::Confirmed);
    assert!(matches!(
        confirm_pair(&root, &base),
        Err(AcquireError::PairConfirmationRejected {
            fault: PairConfirmationFault::StaleGeometryRevision { expected, actual },
        }) if expected == head.revision && actual == next_revision
    ));
    assert!(verify(&root, None).expect("verify").ok);
}

#[test]
fn unsafe_out_of_bounds_back_is_never_approved_as_paired_blank() {
    let front = tilted_card(121.0, 233.0, 20.0, true);
    let back = tilted_card(640.0 - 120.0, 233.0, -20.0, false);
    let (root, report) = run_pair_images(
        "acquire-pair-oob-back",
        &front,
        &back,
        &PairOptions {
            flip_model: FlipModel::SheetHorizontal,
            ..PairOptions::default()
        },
    );
    assert_eq!(report.assignments.len(), 1);
    assert_eq!(report.assignments[0].status, BackStatus::Ambiguous);
    let item = report.assignments[0].logical_item_id.clone();
    let head = geometry_head(&root, &item)
        .expect("head")
        .expect("geometry");
    let request = ConfirmPairRequest {
        logical_item_id: item,
        expected_geometry_revision: head.revision,
        back_capture_id: RecordId::new("cap_back").expect("back"),
        back_sha256: Sha256Digest::from_hex(&"1".repeat(64)).expect("digest"),
        producer_version: ProducerVersion::new("test/2").expect("producer"),
    };
    assert!(matches!(
        confirm_pair(&root, &request),
        Err(AcquireError::PairConfirmationRejected {
            fault: PairConfirmationFault::NoPairedBack {
                status: BackStatus::Ambiguous,
            },
        })
    ));
    assert!(verify(&root, None).expect("verify").ok);
}

#[test]
fn confirm_pair_preserves_paired_blank_status() {
    let front = [Print {
        center: [300.0, 250.0],
        size: [260.0, 200.0],
        angle_deg: 0.0,
        content: Content::Stripes { period: 10.0 },
    }];
    let back = [Print {
        center: [300.0, 250.0],
        size: [260.0, 200.0],
        angle_deg: 0.0,
        content: Content::Blank,
    }];
    let (root, report) = run_pair("acquire-confirm-blank", FlipModel::Duplex, &front, &back);
    assert_eq!(report.assignments[0].status, BackStatus::PairedBlank);
    let item = report.assignments[0].logical_item_id.clone();
    let head = geometry_head(&root, &item)
        .expect("head")
        .expect("geometry");
    let request = confirmation_request(&head, &ProducerVersion::new("test/2").expect("producer"));
    let confirmed = confirm_pair(&root, &request).expect("confirm blank");
    assert_eq!(confirmed.status, BackStatus::PairedBlank);
    assert_eq!(confirmed.review_state, ReviewState::Confirmed);
    let latest = geometry_head(&root, &item)
        .expect("head")
        .expect("geometry");
    assert_eq!(latest.back_association.status, BackStatus::PairedBlank);
    assert_eq!(latest.review_state, ReviewState::Confirmed);
    assert!(verify(&root, None).expect("verify").ok);
}

#[test]
fn confirm_pair_rejects_ambiguous_unmatched_and_non_front_items() {
    let root = sandbox("acquire-confirm-ambiguous");
    init(&root).expect("init");
    let producer = ProducerVersion::new("test/2").expect("producer");
    let front_capture = RecordId::new("cap_front").expect("front");
    let back_capture = RecordId::new("cap_back").expect("back");
    let front = render_sheet(
        1400,
        1000,
        &[Print {
            center: [600.0, 700.0],
            size: [200.0, 140.0],
            angle_deg: 0.0,
            content: Content::Stripes { period: 10.0 },
        }],
    );
    let back = render_sheet(
        1400,
        1000,
        &[
            Print {
                center: [250.0, 180.0],
                size: [300.0, 220.0],
                angle_deg: 0.0,
                content: Content::Stripes { period: 11.0 },
            },
            Print {
                center: [500.0, 330.0],
                size: [300.0, 220.0],
                angle_deg: 0.0,
                content: Content::Stripes { period: 7.0 },
            },
            Print {
                center: [450.0, 700.0],
                size: [200.0, 140.0],
                angle_deg: 0.0,
                content: Content::Stripes { period: 9.0 },
            },
            Print {
                center: [750.0, 700.0],
                size: [200.0, 140.0],
                angle_deg: 0.0,
                content: Content::Stripes { period: 9.0 },
            },
        ],
    );
    ingest(
        &root,
        "front.png",
        &front_capture,
        PhysicalSide::Front,
        &front,
    );
    ingest(&root, "back.png", &back_capture, PhysicalSide::Back, &back);
    split_capture(
        &root,
        &front_capture,
        None,
        &SplitOptions::default(),
        &producer,
    )
    .expect("split");
    let report = pair_captures(
        &root,
        &front_capture,
        &back_capture,
        &PairOptions::default(),
        &producer,
    )
    .expect("pair");
    assert_eq!(report.assignments[0].status, BackStatus::Ambiguous);
    let item = report.assignments[0].logical_item_id.clone();
    let head = geometry_head(&root, &item)
        .expect("head")
        .expect("geometry");
    let ambiguous = ConfirmPairRequest {
        logical_item_id: item,
        expected_geometry_revision: head.revision,
        back_capture_id: back_capture.clone(),
        back_sha256: Sha256Digest::from_hex(&"1".repeat(64)).expect("digest"),
        producer_version: producer.clone(),
    };
    assert!(matches!(
        confirm_pair(&root, &ambiguous),
        Err(AcquireError::PairConfirmationRejected {
            fault: PairConfirmationFault::NoPairedBack {
                status: BackStatus::Ambiguous,
            },
        })
    ));
    let orphan = platenpus_core::geometry_heads(&root, &back_capture)
        .expect("heads")
        .into_iter()
        .find(|geometry| geometry.item_kind == ItemKind::OrphanBack)
        .expect("orphan");
    let non_front = ConfirmPairRequest {
        logical_item_id: orphan.logical_item_id.clone(),
        expected_geometry_revision: orphan.revision,
        back_capture_id: back_capture,
        back_sha256: ambiguous.back_sha256.clone(),
        producer_version: producer.clone(),
    };
    assert!(matches!(
        confirm_pair(&root, &non_front),
        Err(AcquireError::PairConfirmationRejected {
            fault: PairConfirmationFault::NotFrontItem,
        })
    ));

    let front = [Print {
        center: [300.0, 250.0],
        size: [260.0, 200.0],
        angle_deg: 0.0,
        content: Content::Stripes { period: 10.0 },
    }];
    let back = [Print {
        center: [300.0, 250.0],
        size: [260.0, 200.0],
        angle_deg: 0.0,
        content: Content::Stripes { period: 9.0 },
    }];
    let (root, report) = run_pair(
        "acquire-confirm-unmatched",
        FlipModel::Duplex,
        &front,
        &back,
    );
    let item = report.assignments[0].logical_item_id.clone();
    let head = geometry_head(&root, &item)
        .expect("head")
        .expect("geometry");
    let next = Revision::new(head.revision.get() + 1).expect("revision");
    let mut unmatched = head.clone();
    unmatched.revision = next;
    unmatched.id =
        RecordId::new(format!("{}-r{}", unmatched.logical_item_id, next.get())).expect("id");
    unmatched.supersedes = Some(head.id.clone());
    unmatched.back_association.status = BackStatus::Unmatched;
    unmatched.back_association.capture = None;
    unmatched.back_association.polygon_px = None;
    unmatched.back_association.rotation_deg = None;
    unmatched.back_association.pair_confidence = None;
    append(&root, LedgerRecord::Geometry(Box::new(unmatched)), &[]).expect("unmatched geometry");
    let request = ConfirmPairRequest {
        logical_item_id: item,
        expected_geometry_revision: next,
        back_capture_id: RecordId::new("cap_back").expect("back"),
        back_sha256: head
            .back_association
            .capture
            .as_ref()
            .expect("back")
            .sha256
            .clone(),
        producer_version: producer,
    };
    assert!(matches!(
        confirm_pair(&root, &request),
        Err(AcquireError::PairConfirmationRejected {
            fault: PairConfirmationFault::NoPairedBack {
                status: BackStatus::Unmatched,
            },
        })
    ));
    assert!(verify(&root, None).expect("verify").ok);
}

fn rect_sheet(width: u32, height: u32, rects: &[(u32, u32, u32, u32)]) -> image::RgbImage {
    let mut image = image::RgbImage::from_pixel(width, height, image::Rgb([242, 242, 242]));
    for &(x0, y0, x1, y1) in rects {
        fill_gray_rect(&mut image, x0, y0, x1, y1, 56);
    }
    image
}

fn textured_sheet(width: u32, height: u32, rects: &[(u32, u32, u32, u32)]) -> image::RgbImage {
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

fn print_at(center: [f64; 2], size: [f64; 2], angle_deg: f64, content: Content) -> Print {
    Print {
        center,
        size,
        angle_deg,
        content,
    }
}

fn assert_existing_associations(fault: PairAssociationFault) {
    assert!(matches!(
        fault,
        PairAssociationFault::ExistingAssociations { count } if count > 0
    ));
}

fn pair_archive_snapshot(root: &std::path::Path) -> (Vec<u8>, Vec<u8>) {
    (
        std::fs::read(root.join("archive/ledger.jsonl")).expect("ledger"),
        std::fs::read(root.join("archive/manifest.json")).expect("manifest"),
    )
}

fn association_fault(error: AcquireError) -> PairAssociationFault {
    assert_eq!(
        error.kind(),
        ErrorKind::Acquire(AcquireErrorKind::PairAssociationRejected)
    );
    match error {
        AcquireError::PairAssociationRejected { fault } => fault,
        other => panic!("unexpected error: {other}"),
    }
}

fn split_options(cut: SplitCut) -> SplitOptions {
    SplitOptions {
        cut: Some(cut),
        ..SplitOptions::DEFAULT
    }
}

fn back_cut_options(flip_model: FlipModel, cut: SplitCut) -> PairOptions {
    PairOptions {
        flip_model,
        split: split_options(cut),
        ..PairOptions::DEFAULT
    }
}

fn geometry_receipts(report: &PairReport) -> Vec<ItemGeometryRecord> {
    (0..report.receipts.len())
        .map(|index| serde_json::from_value(receipt_record(report, index)).expect("geometry"))
        .collect()
}

fn pair_fixture(
    label: &str,
    front: &image::RgbImage,
    back: &image::RgbImage,
    cut: Option<SplitCut>,
) -> (PathBuf, RecordId, RecordId, ProducerVersion) {
    let root = sandbox(label);
    init(&root).expect("init");
    let producer = ProducerVersion::new("test/1").expect("producer");
    let front_id = RecordId::new("cap_front").expect("front");
    let back_id = RecordId::new("cap_back").expect("back");
    ingest(&root, "front.png", &front_id, PhysicalSide::Front, front);
    ingest(&root, "back.png", &back_id, PhysicalSide::Back, back);
    let options = match cut {
        Some(cut) => split_options(cut),
        None => SplitOptions::default(),
    };
    split_capture(&root, &front_id, None, &options, &producer).expect("front split");
    (root, front_id, back_id, producer)
}

fn refused_pair(
    root: &std::path::Path,
    front: &RecordId,
    back: &RecordId,
    options: &PairOptions,
    producer: &ProducerVersion,
) -> PairAssociationFault {
    let before = pair_archive_snapshot(root);
    let error = pair_captures(root, front, back, options, producer).expect_err("pair must refuse");
    assert_eq!(pair_archive_snapshot(root), before);
    association_fault(error)
}

#[test]
fn duplex_touched_back_cut_pairs_two_halves_to_distinct_fronts() {
    let rects = [(100, 100, 250, 300), (250, 100, 430, 300)];
    let (root, front_id, back_id, producer) = pair_fixture(
        "acquire-back-cut-duplex",
        &rect_sheet(600, 400, &rects),
        &textured_sheet(600, 400, &rects),
        Some(SplitCut::Vertical(250)),
    );
    let paired = pair_captures(
        &root,
        &front_id,
        &back_id,
        &back_cut_options(FlipModel::Duplex, SplitCut::Vertical(250)),
        &producer,
    )
    .expect("back cut pair");
    assert_eq!(paired.assignments.len(), 2);
    assert!(paired.orphan_backs.is_empty());
    assert!(
        paired
            .assignments
            .iter()
            .all(|assignment| assignment.status == BackStatus::PairedAuto
                && assignment.back_region_index.is_some())
    );
    let mut indices = paired
        .assignments
        .iter()
        .filter_map(|assignment| assignment.back_region_index)
        .collect::<Vec<_>>();
    indices.sort_unstable();
    assert_eq!(indices, [0, 1]);
    let geometries = geometry_receipts(&paired);
    assert_eq!(geometries.len(), 2);
    assert!(geometries.iter().all(|geometry| {
        geometry.item_kind == ItemKind::Print
            && geometry.review_state == ReviewState::Suggested
            && geometry.back_association.status == BackStatus::PairedAuto
            && geometry
                .back_association
                .capture
                .as_ref()
                .is_some_and(|capture| capture.capture_id == back_id)
    }));
    assert_eq!(status(&root).expect("status").logical_item_ids.len(), 2);
    assert!(verify(&root, None).expect("verify").ok);
}

#[test]
fn horizontal_flip_back_cut_uses_actual_back_sheet_coordinates() {
    let rects = [(100, 100, 250, 300), (250, 100, 430, 300)];
    let (root, front_id, back_id, producer) = pair_fixture(
        "acquire-back-cut-horizontal",
        &rect_sheet(600, 400, &[(355, 100, 495, 300), (180, 100, 340, 300)]),
        &textured_sheet(600, 400, &rects),
        None,
    );
    let paired = pair_captures(
        &root,
        &front_id,
        &back_id,
        &back_cut_options(FlipModel::SheetHorizontal, SplitCut::Vertical(250)),
        &producer,
    )
    .expect("back cut pair");
    assert_eq!(paired.assignments.len(), 2);
    assert!(
        paired
            .assignments
            .iter()
            .all(|assignment| assignment.status == BackStatus::PairedAuto)
    );
    let geometries = geometry_receipts(&paired);
    let mut extents = Vec::new();
    let mut sides = Vec::new();
    for geometry in &geometries {
        let polygon = geometry
            .back_association
            .polygon_px
            .as_deref()
            .expect("back polygon");
        let xs = polygon
            .iter()
            .map(|point| <[f64; 2]>::from(*point)[0])
            .collect::<Vec<_>>();
        let min_x = xs.iter().copied().fold(f64::INFINITY, f64::min);
        let max_x = xs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        extents.push((max_x - min_x).round() as u32);
        sides.push(match max_x <= 250.0 + 1e-6 {
            true => "left",
            false => "right",
        });
    }
    extents.sort_unstable();
    sides.sort_unstable();
    assert_eq!(extents, [150, 180]);
    assert_eq!(sides, ["left", "right"]);
    assert!(verify(&root, None).expect("verify").ok);
}

#[test]
fn back_cut_refuses_unpaired_and_ambiguous_halves_without_appending() {
    let touching = rect_sheet(600, 400, &[(100, 100, 250, 300), (250, 100, 430, 300)]);
    let (unpaired_root, front_id, back_id, producer) = pair_fixture(
        "acquire-back-cut-unpaired",
        &rect_sheet(600, 400, &[(100, 100, 250, 300)]),
        &touching,
        None,
    );
    let unpaired = refused_pair(
        &unpaired_root,
        &front_id,
        &back_id,
        &back_cut_options(FlipModel::Duplex, SplitCut::Vertical(250)),
        &producer,
    );
    assert_eq!(unpaired, PairAssociationFault::UnpairedCutHalf);
    assert!(verify(&unpaired_root, None).expect("verify").ok);

    let (ambiguous_root, front_id, back_id, producer) = pair_fixture(
        "acquire-back-cut-ambiguous",
        &rect_sheet(600, 400, &[(200, 80, 300, 160), (200, 240, 300, 320)]),
        &touching,
        None,
    );
    let ambiguous = refused_pair(
        &ambiguous_root,
        &front_id,
        &back_id,
        &back_cut_options(FlipModel::Duplex, SplitCut::Vertical(250)),
        &producer,
    );
    assert_eq!(ambiguous, PairAssociationFault::AmbiguousCutHalf);
    assert!(verify(&ambiguous_root, None).expect("verify").ok);
}

#[test]
fn back_cut_repeat_ordinary_collapse_and_confirmed_backs_are_protected() {
    let rects = [(100, 100, 250, 300), (250, 100, 430, 300)];
    let (root, front_id, back_id, producer) = pair_fixture(
        "acquire-back-cut-protected",
        &rect_sheet(600, 400, &rects),
        &textured_sheet(600, 400, &rects),
        Some(SplitCut::Vertical(250)),
    );
    let cut_options = back_cut_options(FlipModel::Duplex, SplitCut::Vertical(250));
    let paired =
        pair_captures(&root, &front_id, &back_id, &cut_options, &producer).expect("back cut pair");
    assert_existing_associations(refused_pair(
        &root,
        &front_id,
        &back_id,
        &cut_options,
        &producer,
    ));
    let ordinary = refused_pair(
        &root,
        &front_id,
        &back_id,
        &PairOptions::default(),
        &producer,
    );
    assert!(matches!(
        ordinary,
        PairAssociationFault::CutBackCollapse { count } if count > 0
    ));

    let item = paired.assignments[0].logical_item_id.clone();
    let head = geometry_head(&root, &item)
        .expect("head")
        .expect("geometry");
    let request = confirmation_request(&head, &producer);
    let confirmed = confirm_pair(&root, &request).expect("confirm");
    assert_eq!(confirmed.status, BackStatus::PairedConfirmed);
    assert_eq!(confirmed.review_state, ReviewState::Confirmed);
    let after_confirm = pair_archive_snapshot(&root);
    let retry_confirm = confirm_pair(&root, &request).expect_err("stale confirmation");
    assert!(matches!(
        retry_confirm,
        AcquireError::PairConfirmationRejected {
            fault: PairConfirmationFault::StaleGeometryRevision { .. },
        }
    ));
    assert_eq!(pair_archive_snapshot(&root), after_confirm);
    let protected = refused_pair(
        &root,
        &front_id,
        &back_id,
        &PairOptions::default(),
        &producer,
    );
    assert!(matches!(
        protected,
        PairAssociationFault::ProtectedAssociations { count } if count > 0
    ));
    assert_eq!(pair_archive_snapshot(&root), after_confirm);
    assert_existing_associations(refused_pair(
        &root,
        &front_id,
        &back_id,
        &cut_options,
        &producer,
    ));
    assert_eq!(pair_archive_snapshot(&root), after_confirm);
    assert!(verify(&root, None).expect("verify").ok);
}

#[test]
fn back_cut_refuses_existing_paired_blank_and_orphan_associations() {
    let (blank_root, front_id, back_id, producer) = pair_fixture(
        "acquire-back-cut-blank",
        &render_sheet(
            600,
            400,
            &[print_at(
                [300.0, 200.0],
                [200.0, 150.0],
                0.0,
                Content::Stripes { period: 10.0 },
            )],
        ),
        &render_sheet(
            600,
            400,
            &[print_at(
                [300.0, 200.0],
                [200.0, 150.0],
                0.0,
                Content::Blank,
            )],
        ),
        None,
    );
    let paired = pair_captures(
        &blank_root,
        &front_id,
        &back_id,
        &PairOptions::default(),
        &producer,
    )
    .expect("pair blank");
    assert_eq!(paired.assignments[0].status, BackStatus::PairedBlank);
    assert_existing_associations(refused_pair(
        &blank_root,
        &front_id,
        &back_id,
        &back_cut_options(FlipModel::Duplex, SplitCut::Vertical(300)),
        &producer,
    ));
    assert!(verify(&blank_root, None).expect("verify").ok);

    let (orphan_root, front_id, back_id, producer) = pair_fixture(
        "acquire-back-cut-orphan",
        &render_sheet(
            600,
            400,
            &[print_at(
                [300.0, 250.0],
                [200.0, 150.0],
                0.0,
                Content::Stripes { period: 9.0 },
            )],
        ),
        &render_sheet(
            600,
            400,
            &[
                print_at(
                    [300.0, 250.0],
                    [200.0, 150.0],
                    0.0,
                    Content::Stripes { period: 11.0 },
                ),
                print_at(
                    [520.0, 90.0],
                    [100.0, 70.0],
                    0.0,
                    Content::Stripes { period: 7.0 },
                ),
            ],
        ),
        None,
    );
    let paired = pair_captures(
        &orphan_root,
        &front_id,
        &back_id,
        &PairOptions::default(),
        &producer,
    )
    .expect("pair orphan");
    assert_eq!(paired.orphan_backs.len(), 1);
    assert_existing_associations(refused_pair(
        &orphan_root,
        &front_id,
        &back_id,
        &back_cut_options(FlipModel::Duplex, SplitCut::Vertical(500)),
        &producer,
    ));
    assert!(verify(&orphan_root, None).expect("verify").ok);
}

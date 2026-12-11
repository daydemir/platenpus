use platenpus_acquire::{PairOptions, PairReport, SplitOptions, pair_captures, split_capture};
use platenpus_contracts::{
    BackStatus, BatchId, FlipModel, PhysicalSide, ProducerVersion, RecordId,
};
use platenpus_core::{IngestRequest, LedgerRecord, entries, ingest_file, init, status, verify};
use platenpus_fixtures::{Content, Print, render_sheet, sandbox, write_png};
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
    ingest(&root, "front.png", &front_capture, front);
    ingest(&root, "back.png", &back_capture, back);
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
fn far_apart_captures_leave_a_front_unmatched_and_preserve_the_orphan_back() {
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
    let (root, report) = run_pair("acquire-pair-far", FlipModel::Manual, &front, &back);
    assert_eq!(report.assignments.len(), 1);
    assert_eq!(report.assignments[0].status, BackStatus::Unmatched);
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
        flip_model: FlipModel::Manual,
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

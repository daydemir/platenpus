use platenpus_acquire::{SplitOptions, SplitStatus, detect_regions, split_capture};
use platenpus_contracts::{BatchId, PhysicalSide, ProducerVersion, RecordId};
use platenpus_core::{IngestRequest, entries, ingest_file, init, status, verify};
use platenpus_fixtures::{Content, Print, render_sheet, sandbox, write_png};

fn four_rotated_prints() -> Vec<Print> {
    vec![
        Print {
            center: [380.0, 290.0],
            size: [320.0, 240.0],
            angle_deg: 12.0,
            content: Content::Stripes { period: 14.0 },
        },
        Print {
            center: [1040.0, 290.0],
            size: [320.0, 240.0],
            angle_deg: -8.0,
            content: Content::Stripes { period: 9.0 },
        },
        Print {
            center: [380.0, 760.0],
            size: [320.0, 240.0],
            angle_deg: 12.0,
            content: Content::Stripes { period: 21.0 },
        },
        Print {
            center: [1040.0, 760.0],
            size: [320.0, 240.0],
            angle_deg: -17.0,
            content: Content::Stripes { period: 6.0 },
        },
    ]
}

fn nearest_expected(region_centroid: [f64; 2], prints: &[Print]) -> f64 {
    prints
        .iter()
        .map(|print| {
            let dx = print.center[0] - region_centroid[0];
            let dy = print.center[1] - region_centroid[1];
            (dx * dx + dy * dy).sqrt()
        })
        .fold(f64::INFINITY, f64::min)
}

#[test]
fn four_rotated_prints_are_split_by_edges_only() {
    let prints = four_rotated_prints();
    let sheet = render_sheet(1400, 1000, &prints);
    let regions = detect_regions(&sheet, None, &SplitOptions::default()).expect("split");
    assert_eq!(regions.len(), 4);
    for region in &regions {
        assert_eq!(region.status, SplitStatus::Detected);
        assert_eq!(region.polygon_px.len(), 4);
        let expected = prints
            .iter()
            .min_by(|left, right| {
                let left_distance = distance(left, region.centroid);
                let right_distance = distance(right, region.centroid);
                left_distance.total_cmp(&right_distance)
            })
            .expect("expected print");
        assert!(
            (region.rotation_deg - expected.angle_deg).abs() < 2.0,
            "region rotation {} deviated from print rotation {} for {:?}",
            region.rotation_deg,
            expected.angle_deg,
            region.centroid
        );
        assert!(nearest_expected(region.centroid, &prints) < 60.0);
    }
}

fn distance(print: &Print, centroid: [f64; 2]) -> f64 {
    let dx = print.center[0] - centroid[0];
    let dy = print.center[1] - centroid[1];
    (dx * dx + dy * dy).sqrt()
}

#[test]
fn interior_stripes_do_not_steer_the_deskew_angle() {
    let a = Print {
        center: [350.0, 350.0],
        size: [300.0, 220.0],
        angle_deg: 15.0,
        content: Content::Stripes { period: 11.0 },
    };
    let b = Print {
        center: [950.0, 350.0],
        size: [300.0, 220.0],
        angle_deg: 15.0,
        content: Content::Stripes { period: 4.5 },
    };
    let sheet = render_sheet(1300, 700, &[a, b]);
    let regions = detect_regions(&sheet, None, &SplitOptions::default()).expect("split");
    assert_eq!(regions.len(), 2);
    for region in &regions {
        assert!((region.rotation_deg - 15.0).abs() < 1.5);
    }
}

#[test]
fn touching_prints_are_reported_as_ambiguous_and_never_appended() {
    let a = Print {
        center: [450.0, 500.0],
        size: [300.0, 220.0],
        angle_deg: 0.0,
        content: Content::Stripes { period: 12.0 },
    };
    let b = Print {
        center: [700.0, 620.0],
        size: [300.0, 220.0],
        angle_deg: 0.0,
        content: Content::Stripes { period: 12.0 },
    };
    let sheet = render_sheet(1200, 1000, &[a, b]);
    let root = sandbox("acquire-split-ambiguous");
    init(&root).expect("init");
    let source = root.join("sheet.png");
    write_png(&source, &sheet);
    ingest_file(
        &root,
        IngestRequest {
            source_path: source,
            icc_profile: None,
            ir_plane: None,
            capture_id: RecordId::new("cap_ambiguous").expect("capture"),
            batch_id: BatchId::new("batch_split").expect("batch"),
            side: PhysicalSide::Front,
            producer_version: ProducerVersion::new("test/1").expect("producer"),
        },
    )
    .expect("ingest");
    let report = split_capture(
        &root,
        &RecordId::new("cap_ambiguous").expect("capture"),
        None,
        &SplitOptions::default(),
        &ProducerVersion::new("test/1").expect("producer"),
    )
    .expect("split");
    assert_eq!(report.regions.len(), 1);
    assert_eq!(report.regions[0].status, SplitStatus::Ambiguous);
    assert!(report.receipts.is_empty());
    assert!(
        report.regions[0]
            .reason
            .as_ref()
            .is_some_and(|reason| reason.as_str().contains("touching"))
    );
    assert_eq!(
        status(&root)
            .expect("status")
            .geometry_revisions_by_item
            .len(),
        0
    );
}

#[test]
fn split_appends_one_geometry_revision_per_detected_print() {
    let prints = four_rotated_prints();
    let sheet = render_sheet(1400, 1000, &prints);
    let root = sandbox("acquire-split");
    init(&root).expect("init");
    let source = root.join("sheet.png");
    write_png(&source, &sheet);
    let capture_id = RecordId::new("cap_sheet").expect("capture");
    ingest_file(
        &root,
        IngestRequest {
            source_path: source,
            icc_profile: None,
            ir_plane: None,
            capture_id: capture_id.clone(),
            batch_id: BatchId::new("batch_split").expect("batch"),
            side: PhysicalSide::Front,
            producer_version: ProducerVersion::new("test/1").expect("producer"),
        },
    )
    .expect("ingest");
    let report = split_capture(
        &root,
        &capture_id,
        None,
        &SplitOptions::default(),
        &ProducerVersion::new("test/1").expect("producer"),
    )
    .expect("split");
    assert_eq!(report.receipts.len(), 4);
    let summary = status(&root).expect("status");
    assert_eq!(summary.geometry_revisions_by_item.len(), 4);
    let verify = verify(&root, None).expect("verify");
    assert!(verify.ok);
    assert_eq!(entries(&root).expect("entries").len(), 5);
}

#[test]
fn blank_print_regions_are_still_split() {
    let sheet = render_sheet(
        600,
        400,
        &[Print {
            center: [300.0, 200.0],
            size: [200.0, 150.0],
            angle_deg: 0.0,
            content: Content::Blank,
        }],
    );
    let regions = detect_regions(&sheet, None, &SplitOptions::default()).expect("split");
    assert_eq!(regions.len(), 1);
    assert_eq!(regions[0].status, SplitStatus::Detected);
}

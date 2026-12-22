use platenpus_acquire::{
    AmbiguityReason, ConfirmPairRequest, SplitOptions, SplitStatus, confirm_pair, detect_regions,
    split_capture,
};
use platenpus_contracts::{
    BackAssociation, BackStatus, BatchId, ItemGeometryRecord, PhysicalSide, ProducerVersion,
    RecordId, ReviewState, Revision, Sha256Digest,
};
use platenpus_core::{
    ArchiveManifest, IngestRequest, LedgerEntry, LedgerRecord, entries, geometry_head, ingest_file,
    init, status, verify,
};
use platenpus_fixtures::{Content, Print, render_sheet, sandbox, write_png};
use serde_json::Value;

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

fn distance(print: &Print, centroid: [f64; 2]) -> f64 {
    let dx = print.center[0] - centroid[0];
    let dy = print.center[1] - centroid[1];
    (dx * dx + dy * dy).sqrt()
}

fn ingest_sheet(label: &str, image: &image::RgbImage) -> (std::path::PathBuf, RecordId) {
    let root = sandbox(label);
    init(&root).expect("init");
    let source = root.join("sheet.png");
    write_png(&source, image);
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
    (root, capture_id)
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
fn rotated_rectangular_prints_keep_their_orientation_in_the_canonical_frame() {
    let sheet = render_sheet(
        700,
        500,
        &[Print {
            center: [350.0, 250.0],
            size: [320.0, 240.0],
            angle_deg: 80.0,
            content: Content::Stripes { period: 12.0 },
        }],
    );
    let regions = detect_regions(&sheet, None, &SplitOptions::default()).expect("split");
    assert_eq!(regions.len(), 1);
    let region = &regions[0];
    assert!(region.rotation_deg > -45.0 && region.rotation_deg <= 45.0);
    let [width, height] = region.obb_dimensions_px;
    let mut extent = [width, height];
    extent.sort_unstable();
    assert!(
        (220..=340).contains(&extent[0]) && (300..=340).contains(&extent[1]),
        "canonical extent must keep both sides: {width}x{height}"
    );
    assert_ne!(width, height, "rectangular prints keep distinct extents");

    let (root, capture_id) = ingest_sheet("acquire-split-orientation", &sheet);
    let report = split_capture(
        &root,
        &capture_id,
        None,
        &SplitOptions::default(),
        &ProducerVersion::new("test/1").expect("producer"),
    )
    .expect("split");
    assert_eq!(report.receipts.len(), 1);
    let record: Value =
        serde_json::from_str(report.receipts[0].record_raw().get()).expect("record");
    let front = &record["front_region"];
    assert_eq!(front["output_dimensions_px"]["width"], width);
    assert_eq!(front["output_dimensions_px"]["height"], height);
    let matrix = front["source_to_canonical_3x3"]
        .as_array()
        .expect("matrix")
        .iter()
        .map(|value| value.as_f64().expect("matrix value"))
        .collect::<Vec<_>>();
    let centroid = [region.centroid[0], region.centroid[1]];
    let mapped_x = matrix[0] * centroid[0] + matrix[1] * centroid[1] + matrix[2];
    let mapped_y = matrix[3] * centroid[0] + matrix[4] * centroid[1] + matrix[5];
    assert!((mapped_x - f64::from(width) / 2.0).abs() < 1.0);
    assert!((mapped_y - f64::from(height) / 2.0).abs() < 1.0);

    let corners = region
        .polygon_px
        .iter()
        .map(|point| {
            let [x, y] = <[f64; 2]>::from(*point);
            [
                matrix[0] * x + matrix[1] * y + matrix[2],
                matrix[3] * x + matrix[4] * y + matrix[5],
            ]
        })
        .collect::<Vec<_>>();
    let span = |axis: usize| {
        let values = corners.iter().map(|corner| corner[axis]);
        let (minimum, maximum) = values.fold(
            (f64::INFINITY, f64::NEG_INFINITY),
            |(minimum, maximum), value| (minimum.min(value), maximum.max(value)),
        );
        maximum - minimum
    };
    assert!(
        (span(0) - f64::from(width)).abs() < 2.0,
        "canonical width {width} does not match the mapped print"
    );
    assert!(
        (span(1) - f64::from(height)).abs() < 2.0,
        "canonical height {height} does not match the mapped print"
    );
}

#[test]
fn bright_interior_holes_do_not_break_a_print_apart() {
    let mut sheet = render_sheet(
        700,
        500,
        &[Print {
            center: [350.0, 250.0],
            size: [400.0, 300.0],
            angle_deg: 0.0,
            content: Content::Stripes { period: 14.0 },
        }],
    );
    for y in 200..300 {
        for x in 250..450 {
            sheet.put_pixel(x, y, image::Rgb([255, 255, 255]));
        }
    }
    let regions = detect_regions(&sheet, None, &SplitOptions::default()).expect("split");
    assert_eq!(regions.len(), 1);
    assert_eq!(regions[0].status, SplitStatus::Detected);
    assert!(
        regions[0].fill_ratio > 0.9,
        "interior hole must be filled: {}",
        regions[0].fill_ratio
    );
}

#[test]
fn low_contrast_prints_are_reported_as_ambiguous() {
    let sheet = render_sheet(
        700,
        500,
        &[Print {
            center: [350.0, 250.0],
            size: [400.0, 300.0],
            angle_deg: 0.0,
            content: Content::Tone { level: 234.0 },
        }],
    );
    let regions = detect_regions(&sheet, None, &SplitOptions::default()).expect("split");
    assert_eq!(regions.len(), 1);
    assert_eq!(regions[0].status, SplitStatus::Ambiguous);
    assert!(
        regions[0]
            .reason
            .as_ref()
            .is_some_and(|reason| reason.as_str().contains("contrast"))
    );
}

#[test]
fn flat_field_subtraction_recovers_prints_under_uneven_lighting() {
    let flat = image::RgbImage::from_fn(800, 600, |x, _| {
        let level = (180 + x * 70 / 800) as u8;
        image::Rgb([level, level, level])
    });
    let mut sheet = flat.clone();
    for y in 250..350 {
        for x in 300..500 {
            sheet.put_pixel(x, y, image::Rgb([30, 30, 30]));
        }
    }
    let regions = detect_regions(&sheet, Some(&flat), &SplitOptions::default()).expect("split");
    assert_eq!(regions.len(), 1);
    assert_eq!(regions[0].status, SplitStatus::Detected);
    assert!((regions[0].centroid[0] - 400.0).abs() < 5.0);
    assert!((regions[0].centroid[1] - 300.0).abs() < 5.0);
    assert!(regions[0].obb_dimensions_px[0] < 260);
    assert!(regions[0].obb_dimensions_px[1] < 160);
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
    let (root, capture_id) = ingest_sheet("acquire-split-ambiguous", &sheet);
    let report = split_capture(
        &root,
        &capture_id,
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
    let (root, capture_id) = ingest_sheet("acquire-split", &sheet);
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

#[test]
fn re_split_supersedes_existing_geometry_heads() {
    let sheet = render_sheet(1400, 1000, &four_rotated_prints());
    let (root, capture_id) = ingest_sheet("acquire-resplit", &sheet);
    let producer = ProducerVersion::new("test/1").expect("producer");
    let first = split_capture(
        &root,
        &capture_id,
        None,
        &SplitOptions::default(),
        &producer,
    )
    .expect("split");
    let second = split_capture(
        &root,
        &capture_id,
        None,
        &SplitOptions {
            foreground_threshold: platenpus_contracts::NonNegativeFinite::new(10.0)
                .expect("threshold"),
            ..SplitOptions::default()
        },
        &producer,
    )
    .expect("resplit");
    assert_eq!(first.receipts.len(), 4);
    assert_eq!(second.receipts.len(), first.receipts.len());
    for (old, new) in first.receipts.iter().zip(&second.receipts) {
        let old: platenpus_contracts::ItemGeometryRecord =
            serde_json::from_str(old.record_raw().get()).expect("old");
        let new: platenpus_contracts::ItemGeometryRecord =
            serde_json::from_str(new.record_raw().get()).expect("new");
        assert_eq!(new.revision.get(), 2);
        assert_eq!(new.logical_item_id, old.logical_item_id);
        assert_eq!(new.supersedes, Some(old.id.clone()));
        assert_ne!(new.id, old.id);
    }
    assert_eq!(entries(&root).expect("entries").len(), 9);
    assert!(verify(&root, None).expect("verify").ok);
}

#[test]
fn re_split_keeps_back_associations_on_spatially_matching_prints() {
    use platenpus_acquire::{PairOptions, pair_captures};
    use platenpus_contracts::{BackStatus, ItemGeometryRecord};

    let small = Print {
        center: [100.0, 100.0],
        size: [80.0, 60.0],
        angle_deg: 0.0,
        content: Content::Stripes { period: 5.0 },
    };
    let large = Print {
        center: [350.0, 250.0],
        size: [180.0, 120.0],
        angle_deg: 0.0,
        content: Content::Stripes { period: 10.0 },
    };
    let sheet = render_sheet(600, 400, &[small, large]);
    let (root, capture_id) = ingest_sheet("acquire-resplit-spatial", &sheet);
    let producer = ProducerVersion::new("test/1").expect("producer");
    let options = SplitOptions {
        min_component_area_px: 10_000,
        ..SplitOptions::default()
    };
    let first = split_capture(&root, &capture_id, None, &options, &producer).expect("split");
    assert_eq!(first.receipts.len(), 1);
    let before: ItemGeometryRecord =
        serde_json::from_str(first.receipts[0].record_raw().get()).expect("geometry");
    assert_eq!(before.sequence_index, 0);

    let back_id = RecordId::new("cap_back").expect("back ID");
    let source = root.join("back.png");
    write_png(&source, &render_sheet(600, 400, &[large]));
    ingest_file(
        &root,
        IngestRequest {
            source_path: source,
            icc_profile: None,
            ir_plane: None,
            capture_id: back_id.clone(),
            batch_id: BatchId::new("batch_split").expect("batch"),
            side: PhysicalSide::Back,
            producer_version: producer.clone(),
        },
    )
    .expect("back ingest");
    let pairing = pair_captures(
        &root,
        &capture_id,
        &back_id,
        &PairOptions::default(),
        &producer,
    )
    .expect("pair");
    assert_eq!(pairing.assignments[0].status, BackStatus::PairedAuto);
    let paired: ItemGeometryRecord =
        serde_json::from_str(pairing.receipts[0].record_raw().get()).expect("paired");

    let second = split_capture(
        &root,
        &capture_id,
        None,
        &SplitOptions::default(),
        &producer,
    )
    .expect("resplit");
    assert_eq!(second.receipts.len(), 2);
    let geometries = second
        .receipts
        .iter()
        .map(|receipt| {
            serde_json::from_str::<ItemGeometryRecord>(receipt.record_raw().get())
                .expect("geometry")
        })
        .collect::<Vec<_>>();
    let [new, matched] = geometries.as_slice() else {
        panic!("expected two prints")
    };
    assert_eq!(new.sequence_index, 0);
    assert_eq!(matched.sequence_index, 1);
    assert_ne!(new.logical_item_id, paired.logical_item_id);
    assert_eq!(new.revision.get(), 1);
    assert_eq!(new.back_association.status, BackStatus::NoneCaptured);
    assert_eq!(matched.logical_item_id, paired.logical_item_id);
    assert_eq!(matched.front_region, paired.front_region);
    assert_eq!(matched.back_association, paired.back_association);
    assert_eq!(matched.supersedes, Some(paired.id));
    assert!(verify(&root, None).expect("verify").ok);
}

#[test]
fn re_split_demotes_confirmed_back_to_auto_suggested() {
    let sheet = render_sheet(
        600,
        400,
        &[Print {
            center: [300.0, 200.0],
            size: [200.0, 150.0],
            angle_deg: 0.0,
            content: Content::Stripes { period: 10.0 },
        }],
    );
    let (root, capture_id) = ingest_sheet("acquire-resplit-confirmed", &sheet);
    let producer = ProducerVersion::new("test/1").expect("producer");
    let first = split_capture(
        &root,
        &capture_id,
        None,
        &SplitOptions::default(),
        &producer,
    )
    .expect("split");
    let item = first.receipts[0].record_raw().get();
    let item = serde_json::from_str::<ItemGeometryRecord>(item)
        .expect("geometry")
        .logical_item_id;
    let back_id = RecordId::new("cap_back").expect("back");
    let source = root.join("back.png");
    write_png(
        &source,
        &render_sheet(
            600,
            400,
            &[Print {
                center: [300.0, 200.0],
                size: [200.0, 150.0],
                angle_deg: 0.0,
                content: Content::Stripes { period: 9.0 },
            }],
        ),
    );
    ingest_file(
        &root,
        IngestRequest {
            source_path: source,
            icc_profile: None,
            ir_plane: None,
            capture_id: back_id.clone(),
            batch_id: BatchId::new("batch_split").expect("batch"),
            side: PhysicalSide::Back,
            producer_version: producer.clone(),
        },
    )
    .expect("back ingest");
    let pairing = platenpus_acquire::pair_captures(
        &root,
        &capture_id,
        &back_id,
        &platenpus_acquire::PairOptions::default(),
        &producer,
    )
    .expect("pair");
    assert_eq!(pairing.assignments[0].status, BackStatus::PairedAuto);
    let paired = geometry_head(&root, &item)
        .expect("head")
        .expect("geometry");
    let confirmed = confirm_pair(
        &root,
        &ConfirmPairRequest {
            logical_item_id: item.clone(),
            expected_geometry_revision: paired.revision,
            back_capture_id: back_id,
            back_sha256: paired
                .back_association
                .capture
                .as_ref()
                .expect("back")
                .sha256
                .clone(),
            producer_version: producer.clone(),
        },
    )
    .expect("confirm");
    assert_eq!(confirmed.status, BackStatus::PairedConfirmed);
    let second = split_capture(
        &root,
        &capture_id,
        None,
        &SplitOptions::default(),
        &producer,
    )
    .expect("resplit");
    assert_eq!(second.receipts.len(), 1);
    let geometry: ItemGeometryRecord =
        serde_json::from_str(second.receipts[0].record_raw().get()).expect("geometry");
    assert_eq!(geometry.logical_item_id, item);
    assert_eq!(geometry.review_state, ReviewState::Suggested);
    assert_eq!(geometry.back_association.status, BackStatus::PairedAuto);
    assert!(geometry.back_association.capture.is_some());
    assert!(verify(&root, None).expect("verify").ok);
}

fn seal_geometry(root: &std::path::Path, record: ItemGeometryRecord) -> LedgerEntry {
    let current = entries(root).expect("entries");
    let previous = current.last().map(|entry| entry.entry_sha256().clone());
    let entry =
        LedgerEntry::seal(previous, LedgerRecord::Geometry(Box::new(record))).expect("seal");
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
fn re_split_clears_legacy_self_paired_back_associations() {
    let sheet = render_sheet(
        600,
        400,
        &[Print {
            center: [300.0, 200.0],
            size: [200.0, 150.0],
            angle_deg: 0.0,
            content: Content::Stripes { period: 10.0 },
        }],
    );
    let (root, capture_id) = ingest_sheet("acquire-resplit-legacy-self-pair", &sheet);
    let producer = ProducerVersion::new("test/1").expect("producer");
    let first = split_capture(
        &root,
        &capture_id,
        None,
        &SplitOptions::default(),
        &producer,
    )
    .expect("split");
    assert_eq!(first.receipts.len(), 1);
    let original: ItemGeometryRecord =
        serde_json::from_str(first.receipts[0].record_raw().get()).expect("geometry");
    let mut legacy = original.clone();
    legacy.revision = Revision::new(2).expect("revision");
    legacy.id = RecordId::new(format!("{}-r2", original.logical_item_id)).expect("id");
    legacy.supersedes = Some(original.id.clone());
    legacy.back_association.status = BackStatus::PairedBlank;
    legacy.back_association.capture = original
        .front_region
        .as_ref()
        .map(|region| region.capture.clone());
    legacy.review_state = ReviewState::Confirmed;
    assert!(legacy.is_self_paired());
    assert_eq!(legacy.validate(), Ok(()));
    let legacy_entry = seal_geometry(&root, legacy.clone());
    let before = entries(&root).expect("entries");
    assert!(verify(&root, None).expect("verify legacy").ok);

    let second = split_capture(
        &root,
        &capture_id,
        None,
        &SplitOptions::default(),
        &producer,
    )
    .expect("resplit");
    assert_eq!(second.receipts.len(), 1);
    let geometry: ItemGeometryRecord =
        serde_json::from_str(second.receipts[0].record_raw().get()).expect("geometry");
    assert_eq!(geometry.revision.get(), 3);
    assert_eq!(geometry.supersedes, Some(legacy.id.clone()));
    assert_eq!(geometry.back_association, BackAssociation::none_captured());
    assert_eq!(geometry.review_state, ReviewState::Suggested);
    let after = entries(&root).expect("entries");
    assert_eq!(after.len(), before.len() + 1);
    assert_eq!(&after[..before.len()], before.as_slice());
    assert!(after.iter().any(|entry| entry == &legacy_entry));
    assert!(verify(&root, None).expect("verify resplit").ok);
}

#[test]
fn ambiguous_regions_do_not_leave_sequence_index_gaps() {
    let sheet = render_sheet(
        600,
        400,
        &[
            Print {
                center: [100.0, 100.0],
                size: [100.0, 80.0],
                angle_deg: 0.0,
                content: Content::Tone { level: 234.0 },
            },
            Print {
                center: [350.0, 250.0],
                size: [180.0, 120.0],
                angle_deg: 0.0,
                content: Content::Stripes { period: 10.0 },
            },
        ],
    );
    let (root, capture_id) = ingest_sheet("acquire-split-dense", &sheet);
    let report = split_capture(
        &root,
        &capture_id,
        None,
        &SplitOptions::default(),
        &ProducerVersion::new("test/1").expect("producer"),
    )
    .expect("split");
    assert_eq!(
        report
            .regions
            .iter()
            .map(|region| region.status)
            .collect::<Vec<_>>(),
        [SplitStatus::Ambiguous, SplitStatus::Detected]
    );
    assert_eq!(report.receipts.len(), 1);
    let record: platenpus_contracts::ItemGeometryRecord =
        serde_json::from_str(report.receipts[0].record_raw().get()).expect("geometry");
    assert_eq!(record.sequence_index, 0);
}

fn solid_sheet(width: u32, height: u32, level: u8) -> image::RgbImage {
    image::RgbImage::from_pixel(width, height, image::Rgb([level, level, level]))
}

fn fill_rect(image: &mut image::RgbImage, x0: u32, y0: u32, x1: u32, y1: u32, level: u8) {
    for y in y0..y1 {
        for x in x0..x1 {
            image.put_pixel(x, y, image::Rgb([level, level, level]));
        }
    }
}

fn canonical_matrix_from_report(report: &platenpus_acquire::SplitReport) -> [f64; 9] {
    let record: ItemGeometryRecord =
        serde_json::from_str(report.receipts[0].record_raw().get()).expect("geometry");
    record
        .front_region
        .expect("front region")
        .source_to_canonical_3x3
        .into()
}

fn apply_matrix(matrix: [f64; 9], point: [f64; 2]) -> [f64; 2] {
    [
        matrix[0] * point[0] + matrix[1] * point[1] + matrix[2],
        matrix[3] * point[0] + matrix[4] * point[1] + matrix[5],
    ]
}

#[test]
fn axis_aligned_and_notched_prints_use_pixel_edge_obb_and_geometric_center() {
    let mut full = solid_sheet(640, 480, 242);
    fill_rect(&mut full, 120, 165, 320, 315, 56);
    fill_rect(&mut full, 120, 165, 122, 315, 15);
    let regions = detect_regions(&full, None, &SplitOptions::default()).expect("split");
    assert_eq!(regions.len(), 1);
    let region = &regions[0];
    assert_eq!(region.status, SplitStatus::Detected);
    assert_eq!(region.obb_dimensions_px, [200, 150]);
    assert!(region.fill_ratio.is_finite());
    assert!((region.fill_ratio - 1.0).abs() < 1e-12);
    let mut corners = region
        .polygon_px
        .iter()
        .map(|point| {
            let [x, y] = <[f64; 2]>::from(*point);
            (x, y)
        })
        .collect::<Vec<_>>();
    corners.sort_by(|left, right| {
        left.0
            .total_cmp(&right.0)
            .then_with(|| left.1.total_cmp(&right.1))
    });
    assert_eq!(
        corners,
        vec![
            (120.0, 165.0),
            (120.0, 315.0),
            (320.0, 165.0),
            (320.0, 315.0),
        ]
    );
    let (root, capture_id) = ingest_sheet("acquire-split-pixel-edge-full", &full);
    let report = split_capture(
        &root,
        &capture_id,
        None,
        &SplitOptions::default(),
        &ProducerVersion::new("test/1").expect("producer"),
    )
    .expect("split");
    let mapped = apply_matrix(canonical_matrix_from_report(&report), [220.0, 240.0]);
    assert!((mapped[0] - 100.0).abs() < 1e-9);
    assert!((mapped[1] - 75.0).abs() < 1e-9);

    let mut notched = full.clone();
    fill_rect(&mut notched, 120, 165, 156, 225, 242);
    let regions = detect_regions(&notched, None, &SplitOptions::default()).expect("split");
    assert_eq!(regions.len(), 1);
    let region = &regions[0];
    assert_eq!(region.status, SplitStatus::Detected);
    assert_eq!(region.obb_dimensions_px, [200, 150]);
    assert!(region.fill_ratio.is_finite());
    assert!(region.fill_ratio > 0.0 && region.fill_ratio <= 1.0);
    assert!(region.centroid[0] > 225.0 && region.centroid[1] > 242.0);
    let (root, capture_id) = ingest_sheet("acquire-split-pixel-edge-notched", &notched);
    let report = split_capture(
        &root,
        &capture_id,
        None,
        &SplitOptions::default(),
        &ProducerVersion::new("test/1").expect("producer"),
    )
    .expect("split");
    let mapped = apply_matrix(canonical_matrix_from_report(&report), [220.0, 240.0]);
    assert!((mapped[0] - 100.0).abs() < 1e-6);
    assert!((mapped[1] - 75.0).abs() < 1e-6);
}

fn tilted_card(cx: f64, cy: f64, angle_deg: f64) -> image::RgbImage {
    let rad = angle_deg.to_radians();
    let cos = rad.cos();
    let sin = rad.sin();
    image::RgbImage::from_fn(640, 480, |i, j| {
        let dx = f64::from(i) + 0.5 - cx;
        let dy = f64::from(j) + 0.5 - cy;
        let lx = cos * dx + sin * dy;
        let ly = -sin * dx + cos * dy;
        let level = if (-100.0..100.0).contains(&lx) && (-75.0..75.0).contains(&ly) {
            if (-20.0..20.0).contains(&lx) && (-10.0..10.0).contains(&ly) {
                20
            } else {
                53
            }
        } else {
            242
        };
        image::Rgb([level, level, level])
    })
}

#[test]
fn out_of_bounds_tilted_obbs_are_ambiguous_while_in_bounds_controls_detect() {
    let producer = ProducerVersion::new("test/1").expect("producer");
    for (index, (cx, angle)) in [(120.0, 20.0), (115.0, 14.0), (119.0, 20.0)]
        .into_iter()
        .enumerate()
    {
        let sheet = tilted_card(cx, 233.0, angle);
        let regions = detect_regions(&sheet, None, &SplitOptions::default()).expect("split");
        assert_eq!(regions.len(), 1, "case {cx}/{angle}");
        assert_eq!(regions[0].status, SplitStatus::Ambiguous);
        assert_eq!(regions[0].reason, Some(AmbiguityReason::OutOfBounds));
        assert_eq!(regions[0].polygon_px.len(), 4);
        let (root, capture_id) = ingest_sheet(&format!("acquire-split-oob-{index}"), &sheet);
        let report = split_capture(
            &root,
            &capture_id,
            None,
            &SplitOptions::default(),
            &producer,
        )
        .expect("split");
        assert!(report.receipts.is_empty());
        assert_eq!(report.regions.len(), 1);
        assert_eq!(report.regions[0].status, SplitStatus::Ambiguous);
    }
    for (index, (cx, angle)) in [(100.0, 0.0), (121.0, 20.0)].into_iter().enumerate() {
        let sheet = tilted_card(cx, 233.0, angle);
        let regions = detect_regions(&sheet, None, &SplitOptions::default()).expect("split");
        assert_eq!(regions.len(), 1, "case {cx}/{angle}");
        assert_eq!(regions[0].status, SplitStatus::Detected);
        assert_eq!(regions[0].reason, None);
        assert_eq!(regions[0].polygon_px.len(), 4);
        for point in &regions[0].polygon_px {
            let [x, y] = <[f64; 2]>::from(*point);
            assert!((0.0..=640.0).contains(&x) && (0.0..=480.0).contains(&y));
        }
        let (root, capture_id) = ingest_sheet(&format!("acquire-split-inb-{index}"), &sheet);
        let report = split_capture(
            &root,
            &capture_id,
            None,
            &SplitOptions::default(),
            &producer,
        )
        .expect("split");
        assert_eq!(report.receipts.len(), 1);
    }
}

#[test]
fn edge_touching_zero_and_oblique_prints_keep_bounds_and_finite_unit_fill() {
    let mut touching = solid_sheet(400, 300, 242);
    fill_rect(&mut touching, 0, 0, 150, 200, 56);
    let regions = detect_regions(&touching, None, &SplitOptions::default()).expect("split");
    assert_eq!(regions.len(), 1);
    let region = &regions[0];
    assert_eq!(region.status, SplitStatus::Detected);
    assert_eq!(region.obb_dimensions_px, [150, 200]);
    assert_eq!(region.polygon_px.len(), 4);
    for point in &region.polygon_px {
        let [x, y] = <[f64; 2]>::from(*point);
        assert!((0.0..=400.0).contains(&x) && (0.0..=300.0).contains(&y));
    }
    assert!(region.fill_ratio.is_finite() && region.fill_ratio <= 1.0);

    let oblique = render_sheet(
        640,
        480,
        &[Print {
            center: [320.0, 240.0],
            size: [200.0, 150.0],
            angle_deg: 14.0,
            content: Content::Tone { level: 56.0 },
        }],
    );
    let regions = detect_regions(&oblique, None, &SplitOptions::default()).expect("split");
    assert_eq!(regions.len(), 1);
    let region = &regions[0];
    assert_eq!(region.polygon_px.len(), 4);
    assert!(region.fill_ratio.is_finite());
    assert!(region.fill_ratio > 0.0 && region.fill_ratio <= 1.0);
    assert!((region.rotation_deg - 14.0).abs() < 2.0);
}

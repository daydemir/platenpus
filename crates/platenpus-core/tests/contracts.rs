use platenpus_contracts::{
    AssertionRecord, ContractError, CostAndTime, EvaluationRunRecord, ExportIntentAndReceipt,
    ItemGeometryRecord, RelativeAssetPath, RenderRepairRecord,
};
use platenpus_core::{LedgerRecord, append, entries, ingest_file, verify};
use platenpus_fixtures::{WorkedBox, digest_of, ingest};
use serde::de::DeserializeOwned;
use serde_json::Value;

fn raw(boxed: &WorkedBox, id: &str) -> String {
    entries(&boxed.root)
        .expect("entries")
        .into_iter()
        .find(|entry| entry.parse().is_ok_and(|record| record.id().as_str() == id))
        .map(|entry| entry.record.get().to_owned())
        .expect("record present")
}

fn value(boxed: &WorkedBox, id: &str) -> Value {
    serde_json::from_str(&raw(boxed, id)).expect("record json")
}

fn typed<T: DeserializeOwned>(value: &Value) -> T {
    serde_json::from_value(value.clone()).expect("typed record")
}

#[test]
fn every_archived_record_round_trips_byte_for_byte() {
    let boxed = WorkedBox::seeded("roundtrip");
    let archived = entries(&boxed.root).expect("entries");
    assert_eq!(archived.len(), 17);
    for entry in &archived {
        let parsed = entry.parse().expect("parse");
        let reserialized = parsed.to_raw().expect("raw");
        assert_eq!(reserialized.get(), entry.record.get());
        assert_eq!(
            parsed,
            LedgerRecord::from_json(entry.record.get()).expect("reparse")
        );
        assert_eq!(parsed.validate(), Ok(()));
    }
}

#[test]
fn capture_rejects_non_finite_or_non_positive_requested_dpi() {
    let boxed = WorkedBox::seeded("dpi");
    let mut capture: Value = value(&boxed, "cap_front_01");

    for dpi in [0.0, -1.0] {
        capture["requested_settings"]["dpi"] = serde_json::json!(dpi);
        let typed: platenpus_contracts::CaptureRecord = typed(&capture);
        assert_eq!(
            typed.validate(),
            Err(ContractError::FieldValueMismatch("requested_settings.dpi")),
            "dpi {dpi} must be rejected"
        );
    }

    let mut record: platenpus_contracts::CaptureRecord = typed(&value(&boxed, "cap_front_01"));
    if let Some(settings) = record.requested_settings.as_mut() {
        settings.dpi = f64::NAN;
    }
    assert_eq!(
        record.validate(),
        Err(ContractError::FieldValueMismatch("requested_settings.dpi"))
    );

    let mut record: platenpus_contracts::CaptureRecord = typed(&value(&boxed, "cap_front_01"));
    if let Some(settings) = record.requested_settings.as_mut() {
        settings.exposure_ev = Some(f64::INFINITY);
    }
    assert_eq!(
        record.validate(),
        Err(ContractError::FieldValueMismatch(
            "requested_settings.exposure_ev"
        ))
    );
}

#[test]
fn evaluation_rejects_non_finite_or_negative_cost() {
    let boxed = WorkedBox::seeded("cost");
    let mut run: EvaluationRunRecord = typed(&value(&boxed, "eval_crop_20261208_01"));
    assert_eq!(run.validate(), Ok(()));

    run.cost_and_time = CostAndTime {
        wall_seconds: -1.0,
        council_tokens_cost_units: 0.0,
    };
    assert_eq!(
        run.validate(),
        Err(ContractError::FieldValueMismatch("cost_and_time"))
    );

    run.cost_and_time = CostAndTime {
        wall_seconds: 1.0,
        council_tokens_cost_units: f64::NAN,
    };
    assert_eq!(
        run.validate(),
        Err(ContractError::FieldValueMismatch("cost_and_time"))
    );
}

#[test]
fn geometry_rejects_a_non_finite_back_rotation() {
    let boxed = WorkedBox::seeded("rotation");
    let mut geometry: ItemGeometryRecord = typed(&value(&boxed, "geom_p2_rev2"));
    assert_eq!(geometry.validate(), Ok(()));

    geometry.back_association.rotation_deg = Some(f64::NAN);
    assert_eq!(
        geometry.validate(),
        Err(ContractError::FieldValueMismatch(
            "back_association.rotation_deg"
        ))
    );
}

#[test]
fn assertion_rejects_degenerate_face_boxes() {
    let boxed = WorkedBox::seeded("box");
    let base: AssertionRecord = typed(&value(&boxed, "asrt_p2_face_rev1"));
    assert_eq!(base.validate(), Ok(()));

    for box_px in [
        [10.0, 10.0, 10.0, 20.0],
        [10.0, 10.0, 20.0, 10.0],
        [0.0; 4],
        [f64::NAN, 10.0, 20.0, 20.0],
    ] {
        let mut record = base.clone();
        if let platenpus_contracts::AssertionValue::Person { box_px: slot, .. } = &mut record.value
        {
            *slot = box_px;
        }
        assert_eq!(
            record.validate(),
            Err(ContractError::FieldValueMismatch("box_px")),
            "box {box_px:?} must be rejected"
        );
    }
}

#[test]
fn assertion_rejects_degenerate_evidence_regions() {
    let boxed = WorkedBox::seeded("region");
    let base: AssertionRecord = typed(&value(&boxed, "asrt_p1_date_handwriting"));
    assert_eq!(base.validate(), Ok(()));

    for region in [
        [300.0, 1200.0, 300.0, 1500.0],
        [300.0, 1200.0, 1600.0, 1200.0],
        [f64::INFINITY, 1200.0, 1600.0, 1500.0],
    ] {
        let mut record = base.clone();
        if let Some(evidence) = record.evidence.as_mut() {
            evidence.region_px = Some(region);
        }
        assert_eq!(
            record.validate(),
            Err(ContractError::FieldValueMismatch("region_px")),
            "region {region:?} must be rejected"
        );
    }
}

#[test]
fn export_rejects_blank_remote_ids() {
    let boxed = WorkedBox::seeded("remote");
    let base: ExportIntentAndReceipt = typed(&value(&boxed, "exp_gp_p2_attempt2_reconciled"));
    assert_eq!(base.validate(), Ok(()));

    for blank in ["", "   ", "\t"] {
        let mut receipt = base.clone();
        receipt.remote_id = Some(blank.to_owned());
        assert_eq!(
            receipt.validate(),
            Err(ContractError::FieldValueMismatch("remote_id")),
            "remote id {blank:?} must be rejected"
        );
    }
}

#[test]
fn render_references_its_ir_plane_digest() {
    let boxed = WorkedBox::seeded("ir-digest");
    let ir_bytes = b"II\x2a\x00\x08\x00\x00\x00front_ir_plane";
    let ir_sha = digest_of(ir_bytes);
    std::fs::write(boxed.raw(&ir_sha), ir_bytes).expect("ir asset");
    let ir_text = serde_json::to_string(&serde_json::json!({
        "schema_version": "capture.v1",
        "id": "cap_front_ir_01",
        "revision": 1,
        "producer_version": "platenpus-cli/0.1.0",
        "batch_id": "box_demo_003",
        "physical_side": "front",
        "pass_index": 3,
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
        "channel_planes": [{
            "role": "rgb",
            "channel_order": "rgb",
            "path": platenpus_fixtures::asset_path(&boxed.front_sha),
            "original_filename": "cap_front_01.tif",
            "sha256": boxed.front_sha,
            "original_raw_sha256": boxed.front_sha,
        }, {
            "role": "ir",
            "channel_order": "ir",
            "path": platenpus_fixtures::asset_path(&ir_sha),
            "original_filename": "cap_front_ir_01.tif",
            "sha256": ir_sha,
            "original_raw_sha256": ir_sha,
        }],
        "completion_state": "completed",
        "captured_at_utc": "2026-12-08T10:05:00Z",
    }))
    .expect("ir capture");
    append(
        &boxed.root,
        LedgerRecord::from_json(&ir_text).expect("capture"),
    )
    .expect("append IR capture");

    let mut render: Value = value(&boxed, "ren_p1_rev1");
    render["id"] = serde_json::json!("ren_p1_ir_rev2");
    render["revision"] = serde_json::json!(2);
    render["immutable_original_ref"]["capture_id"] = serde_json::json!("cap_front_ir_01");
    render["immutable_original_ref"]["ir_sha256"] = serde_json::json!(ir_sha);
    append(
        &boxed.root,
        LedgerRecord::from_json(&render.to_string()).expect("render"),
    )
    .expect("IR plane digest is declared");

    let mut rgb_for_ir = render.clone();
    rgb_for_ir["id"] = serde_json::json!("ren_p1_ir_rev3");
    rgb_for_ir["revision"] = serde_json::json!(3);
    rgb_for_ir["immutable_original_ref"]["ir_sha256"] = serde_json::json!(boxed.front_sha);
    assert!(matches!(
        append(
            &boxed.root,
            LedgerRecord::from_json(&rgb_for_ir.to_string()).expect("render"),
        ),
        Err(platenpus_core::CoreError::Invariant(
            platenpus_core::IssueKind::CaptureHashMismatch { .. }
        ))
    ));

    render["id"] = serde_json::json!("ren_p1_ir_rev4");
    render["revision"] = serde_json::json!(4);
    render["immutable_original_ref"]["ir_sha256"] = serde_json::json!(boxed.back_sha);
    assert!(matches!(
        append(
            &boxed.root,
            LedgerRecord::from_json(&render.to_string()).expect("render"),
        ),
        Err(platenpus_core::CoreError::Invariant(
            platenpus_core::IssueKind::CaptureHashMismatch { .. }
        ))
    ));
    assert!(verify(&boxed.root, None).expect("verify").ok);
}

#[test]
fn ingest_records_never_fabricate_unmeasured_metadata() {
    let boxed = WorkedBox::seeded("ingest-none");
    let request = ingest(&boxed.root, "incoming.tif", b"abc", "cap_ingest_01");
    let receipt = ingest_file(&boxed.root, request).expect("ingest");
    assert!(receipt.record.device.is_none());
    assert!(receipt.record.dimensions_px.is_none());
    assert!(receipt.record.actual_settings.is_none());
    assert!(receipt.record.effective_bit_depth.is_none());
    assert!(receipt.record.transfer_function.is_none());
    assert!(
        receipt.record.channel_planes[0]
            .path
            .as_str()
            .starts_with("raw/")
    );
    assert_eq!(
        receipt.record.channel_planes[0].original_filename,
        "incoming.tif"
    );
    assert_eq!(receipt.record.channel_planes[0].sha256, digest_of(b"abc"));
    assert_eq!(receipt.sequence, 18);
    assert!(receipt.entry_sha256.as_str().starts_with("sha256:"));
    let report = verify(&boxed.root, None).expect("verify");
    assert!(report.ok, "{report:?}");
    assert!(report.issues.is_empty());
}

#[test]
fn render_records_survive_a_full_contract_round_trip() {
    let boxed = WorkedBox::seeded("render-roundtrip");
    let render: RenderRepairRecord = typed(&value(&boxed, "ren_p1_rev1"));
    assert_eq!(render.validate(), Ok(()));
    let text = serde_json::to_string(&render).expect("serialize");
    assert_eq!(
        serde_json::from_str::<RenderRepairRecord>(&text).expect("parse"),
        render
    );
}

#[test]
fn relative_asset_paths_reject_every_non_portable_spelling() {
    for valid in ["raw/a.tif", "profiles/v850.icc", "a/b/c.bin"] {
        assert!(
            RelativeAssetPath::new(valid).is_ok(),
            "{valid} must be portable"
        );
    }
    for invalid in [
        r"raw\..\evil",
        "raw/./a.tif",
        concat!("raw", "/", "/a.tif"),
        "/raw/a.tif",
        "raw/a.tif/",
        "..",
        "raw/../a.tif",
        "C:/raw/a.tif",
        "raw/a\u{0}.tif",
        "raw/\na.tif",
    ] {
        assert_eq!(
            RelativeAssetPath::new(invalid),
            Err(ContractError::InvalidRelativePath(invalid.to_owned())),
            "{invalid:?} must be rejected"
        );
    }
}

#[test]
fn capture_rejects_non_finite_level_references() {
    let boxed = WorkedBox::seeded("levels");
    let base: platenpus_contracts::CaptureRecord = typed(&value(&boxed, "cap_front_01"));
    assert_eq!(base.validate(), Ok(()));

    for (field, mutate) in [
        (
            "black_level_ref",
            (|record: &mut platenpus_contracts::CaptureRecord| {
                record.black_level_ref = Some(vec![0.0, f64::NAN]);
            }) as fn(&mut platenpus_contracts::CaptureRecord),
        ),
        (
            "white_level_ref",
            |record: &mut platenpus_contracts::CaptureRecord| {
                record.white_level_ref = Some(vec![f64::INFINITY, 65535.0]);
            },
        ),
    ] {
        let mut record = base.clone();
        mutate(&mut record);
        assert_eq!(
            record.validate(),
            Err(ContractError::FieldValueMismatch(field)),
            "{field} must reject non-finite levels"
        );
    }
}

#[test]
fn ir_registration_rejects_a_non_finite_ghost_correlation() {
    let boxed = WorkedBox::seeded("ghost");
    let base: RenderRepairRecord = typed(&value(&boxed, "ren_p1_rev1"));
    assert_eq!(base.validate(), Ok(()));

    let mut record = base;
    record.ir_registration = Some(platenpus_contracts::IrRegistration {
        applied: true,
        bailout_reason: None,
        row_drift_px: 0.0,
        col_drift_px: 0.0,
        ghost_correlation: Some(f64::NAN),
    });
    assert_eq!(
        record.validate(),
        Err(ContractError::FieldValueMismatch("ir_registration"))
    );
}

#[test]
fn append_and_verify_reject_non_finite_levels_before_writing() {
    let boxed = WorkedBox::seeded("levels-append");
    let before = entries(&boxed.root).expect("entries").len();
    let mut capture: platenpus_contracts::CaptureRecord = typed(&value(&boxed, "cap_front_01"));
    capture.id = platenpus_contracts::RecordId::new("cap_nan_levels").expect("id");
    capture.black_level_ref = Some(vec![0.0, f64::NAN]);
    let record = LedgerRecord::Capture(Box::new(capture));
    assert_eq!(
        record.validate(),
        Err(ContractError::FieldValueMismatch("black_level_ref"))
    );
    assert!(matches!(
        append(&boxed.root, record),
        Err(platenpus_core::CoreError::Contract(
            ContractError::FieldValueMismatch("black_level_ref")
        ))
    ));
    assert_eq!(entries(&boxed.root).expect("entries").len(), before);
    assert!(verify(&boxed.root, None).expect("verify").ok);
}

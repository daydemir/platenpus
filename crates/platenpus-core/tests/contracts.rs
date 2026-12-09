use platenpus_contracts::{
    AssertionRecord, BackStatus, CaptureRecord, ContractError, EvaluationRunRecord, Field,
    IrRegistration, ItemGeometryRecord, PlaneRole, RelativeAssetPath, RenderRepairRecord,
};
use platenpus_core::{
    CoreError, IssueKind, LedgerRecord, VerificationIssue, append, entries, ingest_file, verify,
};
use platenpus_fixtures::{
    WorkedBox, captured, digest_of, hardware_capture, ingest, ledger_records, record_value,
};
use serde::de::DeserializeOwned;
use serde_json::Value;

fn value(boxed: &WorkedBox, id: &str) -> Value {
    record_value(
        &ledger_records(&boxed.root)
            .into_iter()
            .find(|record| record.id().as_str() == id)
            .expect("record present"),
    )
}

fn typed<T: DeserializeOwned>(value: &Value) -> T {
    serde_json::from_value(value.clone()).expect("typed record")
}

fn rejected<T: DeserializeOwned>(value: &Value, reason: &str) {
    let error = match serde_json::from_value::<T>(value.clone()) {
        Ok(_) => panic!("value must be rejected"),
        Err(error) => error,
    };
    assert!(
        error.to_string().contains(reason),
        "expected {reason:?}, found {error}"
    );
}

#[test]
fn every_archived_record_round_trips_byte_for_byte() {
    let boxed = WorkedBox::seeded("roundtrip");
    let archived = entries(&boxed.root).expect("entries");
    assert_eq!(archived.len(), 17);
    let stored = ledger_records(&boxed.root);
    for (entry, record) in archived.iter().zip(&stored) {
        assert_eq!(
            record.to_raw().expect("raw").get(),
            entry.record_raw().get()
        );
        assert_eq!(record.validate(), Ok(()));
        assert_eq!(
            record,
            &LedgerRecord::from_json(entry.record_raw().get()).expect("reparse")
        );
    }
}

#[test]
fn capture_rejects_every_out_of_domain_numeric_field() {
    for (pointer, value) in [
        ("/requested_settings/dpi", serde_json::json!(0.0)),
        ("/requested_settings/dpi", serde_json::json!(-1.0)),
        ("/actual_settings/dpi_x", serde_json::json!(0.0)),
        ("/actual_settings/dpi_y", serde_json::json!(-600.0)),
    ] {
        let mut capture = serde_json::to_value(hardware_capture()).expect("capture json");
        *capture.pointer_mut(pointer).expect("numeric field") = value.clone();
        assert!(
            serde_json::from_value::<CaptureRecord>(capture).is_err(),
            "{pointer} = {value} must never deserialize"
        );
    }
    let mut exposure = serde_json::to_value(hardware_capture()).expect("capture json");
    exposure["requested_settings"]["exposure_ev"] = serde_json::json!("not-a-number");
    assert!(serde_json::from_value::<CaptureRecord>(exposure).is_err());
}

#[test]
fn capture_rejects_non_finite_or_empty_level_references() {
    for (field, values) in [
        ("black_level_ref", serde_json::json!([0.0, null])),
        ("white_level_ref", serde_json::json!([1.0, "NaN"])),
    ] {
        let mut capture = serde_json::to_value(hardware_capture()).expect("capture json");
        capture[field] = values.clone();
        assert!(
            serde_json::from_value::<CaptureRecord>(capture).is_err(),
            "{field} = {values} must never deserialize"
        );
    }
    type Case = (&'static str, fn(&mut CaptureRecord), Field);
    let cases: [Case; 2] = [
        (
            "black_level_ref",
            |record| record.black_level_ref = Some(Vec::new()),
            Field::BlackLevelRef,
        ),
        (
            "white_level_ref",
            |record| record.white_level_ref = Some(Vec::new()),
            Field::WhiteLevelRef,
        ),
    ];
    for (label, mutate, field) in cases {
        let mut capture = hardware_capture();
        mutate(&mut capture);
        assert_eq!(
            capture.validate(),
            Err(ContractError::EmptyField(field)),
            "{label}"
        );
    }
}

#[test]
fn evaluation_rejects_bad_costs_scores_and_host_fields() {
    let boxed = WorkedBox::seeded("cost");
    let run: EvaluationRunRecord = typed(&value(&boxed, "eval_crop_20261208_01"));
    assert_eq!(run.validate(), Ok(()));
    let base = value(&boxed, "eval_crop_20261208_01");
    for (pointer, invalid) in [
        ("/cost_and_time/wall_seconds", serde_json::json!(-1.0)),
        (
            "/cost_and_time/council_tokens_cost_units",
            serde_json::json!("NaN"),
        ),
    ] {
        let mut candidate = base.clone();
        *candidate.pointer_mut(pointer).expect("numeric field") = invalid.clone();
        assert!(
            serde_json::from_value::<EvaluationRunRecord>(candidate).is_err(),
            "{pointer} = {invalid} must never deserialize"
        );
    }
    let mut host = value(&boxed, "eval_crop_20261208_01");
    host["host_environment"]["memory_bytes"] = serde_json::json!(0);
    rejected::<EvaluationRunRecord>(&host, "invalid value: integer `0`");
    host["host_environment"]["memory_bytes"] = serde_json::json!(1024);
    host["host_environment"]["cpu"] = serde_json::json!("  ");
    rejected::<EvaluationRunRecord>(&host, "field must not be empty: text");
    host["host_environment"]["cpu"] = serde_json::json!("Apple M4 Max");
    host["scores"]["ci95_high"] = serde_json::json!(1.0);
    assert_eq!(
        typed::<EvaluationRunRecord>(&host).validate(),
        Err(ContractError::FieldValueMismatch(Field::Scores))
    );
}

#[test]
fn geometry_rejects_a_non_finite_rotation_and_a_back_without_a_capture() {
    let boxed = WorkedBox::seeded("rotation");
    let geometry: ItemGeometryRecord = typed(&value(&boxed, "geom_p2_rev2"));
    assert_eq!(geometry.validate(), Ok(()));
    let mut rotation = value(&boxed, "geom_p2_rev2");
    rotation["back_association"]["rotation_deg"] = serde_json::json!("NaN");
    assert!(
        serde_json::from_value::<ItemGeometryRecord>(rotation).is_err(),
        "a non-finite rotation must never deserialize"
    );

    let mut unpaired: ItemGeometryRecord = typed(&value(&boxed, "geom_p2_rev2"));
    unpaired.back_association.capture = None;
    unpaired.back_association.status = BackStatus::NoneCaptured;
    unpaired.back_association.pair_confidence =
        Some(platenpus_contracts::UnitInterval::new(1.0).expect("confidence"));
    assert_eq!(
        unpaired.validate(),
        Err(ContractError::FieldValueMismatch(Field::CaptureId))
    );
}

#[test]
fn a_candidate_alternative_reason_can_never_be_blank() {
    let boxed = WorkedBox::seeded("reason");
    let mut alternate = value(&boxed, "geom_p2_rev1");
    alternate["back_association"]["candidate_alternatives"] = serde_json::json!([
        { "capture_id": "cap_alt", "reason": "  " }
    ]);
    rejected::<ItemGeometryRecord>(&alternate, "field must not be empty: text");
    alternate["back_association"]["candidate_alternatives"] = serde_json::json!([
        { "capture_id": "cap_alt", "reason": "centroid shift" }
    ]);
    assert_eq!(typed::<ItemGeometryRecord>(&alternate).validate(), Ok(()));
}

#[test]
fn assertion_rejects_every_degenerate_box_and_evidence_region() {
    let boxed = WorkedBox::seeded("box");
    let base: AssertionRecord = typed(&value(&boxed, "asrt_p2_face_rev1"));
    assert_eq!(base.validate(), Ok(()));
    for box_px in [
        [10.0, 10.0, 10.0, 20.0],
        [10.0, 10.0, 20.0, 10.0],
        [0.0; 4],
        [f64::NAN, 10.0, 20.0, 20.0],
    ] {
        let mut record = record_value_as_value(&base);
        record["value"]["box_px"] = serde_json::json!(box_px);
        assert!(
            serde_json::from_value::<AssertionRecord>(record).is_err(),
            "{box_px:?} must never deserialize as a positive box"
        );
    }

    let evidence: AssertionRecord = typed(&value(&boxed, "asrt_p1_date_handwriting"));
    for region in [
        [300.0, 1200.0, 300.0, 1500.0],
        [300.0, 1200.0, 1600.0, 1200.0],
        [f64::INFINITY, 1200.0, 1600.0, 1500.0],
    ] {
        let mut record = record_value_as_value(&evidence);
        record["evidence"]["region_px"] = serde_json::json!(region);
        assert!(
            serde_json::from_value::<AssertionRecord>(record).is_err(),
            "{region:?} must never deserialize as a positive region"
        );
    }
}

fn record_value_as_value(record: &AssertionRecord) -> Value {
    serde_json::to_value(record).expect("json")
}

#[test]
fn a_face_subject_must_match_its_field_and_carry_a_key() {
    let boxed = WorkedBox::seeded("face-subject");
    let mut item_subject: AssertionRecord = typed(&value(&boxed, "asrt_p2_face_rev1"));
    assert_eq!(item_subject.validate(), Ok(()));
    item_subject.subject = platenpus_contracts::AssertionSubject::Item {};
    assert_eq!(
        item_subject.validate(),
        Err(ContractError::FieldValueMismatch(Field::Subject))
    );

    let mut keyed_face = item_subject.clone();
    keyed_face.field_name = platenpus_contracts::FieldName::PersonIdentity;
    keyed_face.subject = platenpus_contracts::AssertionSubject::FaceRegion {
        subject_key: platenpus_contracts::RecordId::new("face_02").expect("key"),
    };
    assert_eq!(keyed_face.validate(), Ok(()));
}

#[test]
fn provenance_evidence_and_iptc_hierarchy_can_never_be_blank() {
    let boxed = WorkedBox::seeded("blank-provenance");
    let mut model = value(&boxed, "asrt_p1_date_labstamp");
    model["provenance"]["model_id"] = serde_json::json!("  ");
    rejected::<AssertionRecord>(&model, "field must not be empty: text");

    let mut transcription = value(&boxed, "asrt_p1_date_labstamp");
    transcription["evidence"]["literal_transcription"] = serde_json::json!(" ");
    rejected::<AssertionRecord>(&transcription, "field must not be empty: text");

    let mut place = value(&boxed, "asrt_p1_place_bodrum");
    place["value"]["iptc_hierarchy"] = serde_json::json!(["Turkey", ""]);
    rejected::<AssertionRecord>(&place, "field must not be empty: text");
}

#[test]
fn a_render_preview_never_equals_its_master_but_may_match_its_icc_profile() {
    let boxed = WorkedBox::seeded("render-physics");
    let mut render: RenderRepairRecord = typed(&value(&boxed, "ren_p1_rev1"));
    assert_eq!(render.validate(), Ok(()));
    render.output_artifacts.preview_srgb_sha256 =
        render.output_artifacts.master_rgb_tiff_sha256.clone();
    assert_eq!(
        render.validate(),
        Err(ContractError::FieldValueMismatch(Field::PreviewSrgbSha256))
    );

    let mut blank_profile = value(&boxed, "ren_p1_rev1");
    blank_profile["output_artifacts"]["master_icc_profile"] = serde_json::json!("   ");
    rejected::<RenderRepairRecord>(&blank_profile, "field must not be empty: text");

    let mut blank_operation = value(&boxed, "ren_p1_rev1");
    blank_operation["operations"][0]["model_or_algo_hash"] = serde_json::json!(" ");
    rejected::<RenderRepairRecord>(&blank_operation, "field must not be empty: text");
}

#[test]
fn ir_registration_can_never_leave_its_correlation_domain() {
    let boxed = WorkedBox::seeded("ghost");
    let base: RenderRepairRecord = typed(&value(&boxed, "ren_p1_rev1"));
    assert_eq!(base.validate(), Ok(()));
    let mut ghost = value(&boxed, "ren_p1_rev1");
    ghost["ir_registration"] = serde_json::json!({
        "applied": true,
        "bailout_reason": null,
        "row_drift_px": 0.0,
        "col_drift_px": 0.0,
        "ghost_correlation": 1.5,
    });
    assert!(
        serde_json::from_value::<RenderRepairRecord>(ghost).is_err(),
        "a correlation outside [-1, 1] must never deserialize"
    );
    let mut record = base;
    record.ir_registration = Some(IrRegistration {
        applied: true,
        bailout_reason: None,
        row_drift_px: platenpus_contracts::Finite::new(0.0).expect("drift"),
        col_drift_px: platenpus_contracts::Finite::new(0.0).expect("drift"),
        ghost_correlation: None,
    });
    assert_eq!(
        record.validate(),
        Err(ContractError::FieldValueMismatch(Field::BailoutReason))
    );
}

#[test]
fn a_changed_fraction_needs_its_measured_mask_and_positive_regions() {
    let boxed = WorkedBox::seeded("repair-safety");
    let mut render: RenderRepairRecord = typed(&value(&boxed, "ren_p1_rev1"));
    assert_eq!(render.validate(), Ok(()));
    render.repair_safety.changed_fraction =
        platenpus_contracts::UnitInterval::new(0.5).expect("changed fraction");
    assert_eq!(
        render.validate(),
        Err(ContractError::FieldValueMismatch(
            Field::ActualChangedMaskSha256
        ))
    );
    render.repair_safety.actual_changed_mask_sha256 = Some(digest_of(b"changed-mask"));
    assert_eq!(render.validate(), Ok(()));
    render.repair_safety.user_protected_regions_px =
        vec![platenpus_contracts::BoundsPx::new([10, 10, 20, 20]).expect("region")];
    assert_eq!(render.validate(), Ok(()));
    let mut json = serde_json::to_value(&render).expect("json");
    json["repair_safety"]["changed_fraction"] = serde_json::json!(1.5);
    assert!(serde_json::from_value::<RenderRepairRecord>(json).is_err());
    let mut json = serde_json::to_value(&render).expect("json");
    json["repair_safety"]["user_protected_regions_px"] = serde_json::json!([[10, 10, 10, 20]]);
    assert!(serde_json::from_value::<RenderRepairRecord>(json).is_err());
}

#[test]
fn relative_asset_paths_reject_every_non_portable_spelling() {
    for valid in ["raw/a.tif", "profiles/v850", "a/b/c.bin"] {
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
    ] {
        assert_eq!(
            RelativeAssetPath::new(invalid),
            Err(ContractError::InvalidRelativePath(invalid.to_owned())),
            "{invalid:?} must be rejected"
        );
    }
    for unprintable in ["raw/a\u{0}.tif", "raw/\na.tif", " raw/a.tif", "raw/a.tif "] {
        assert_eq!(
            RelativeAssetPath::new(unprintable),
            Err(ContractError::InvalidText(Field::Path)),
            "{unprintable:?} must be rejected"
        );
    }
}

#[test]
fn ingest_records_never_fabricate_unmeasured_metadata() {
    let boxed = WorkedBox::seeded("ingest-none");
    let receipt = ingest_file(
        &boxed.root,
        ingest(&boxed.root, "incoming.tif", b"abc", "cap_ingest_01"),
    )
    .expect("ingest");
    let record = captured(&receipt);
    assert!(record.device.is_none());
    assert!(record.dimensions_px.is_none());
    assert!(record.actual_settings.is_none());
    assert!(record.effective_bit_depth.is_none());
    assert!(record.transfer_function.is_none());
    assert!(record.icc_profile_ref.is_none());
    assert!(record.channel_planes[0].path.as_str().starts_with("raw/"));
    assert_eq!(
        record.channel_planes[0].original_filename.as_str(),
        "incoming.tif"
    );
    assert_eq!(record.channel_planes[0].sha256, digest_of(b"abc"));
    assert_eq!(receipt.sequence, 18);
    assert!(receipt.entry_sha256.as_str().starts_with("sha256:"));
    let report = verify(&boxed.root, None).expect("verify");
    assert!(report.ok, "{report:?}");
}

#[test]
fn append_and_verify_reject_non_finite_levels_before_writing() {
    let boxed = WorkedBox::seeded("levels-append");
    let mut capture = value(&boxed, "cap_front_01");
    capture["id"] = serde_json::json!("cap_nan_levels");
    capture["black_level_ref"] = serde_json::json!([0.0, null]);
    assert!(matches!(
        LedgerRecord::from_json(&capture.to_string()),
        Err(CoreError::Json(_))
    ));
    assert_eq!(entries(&boxed.root).expect("entries").len(), 17);
    assert!(verify(&boxed.root, None).expect("verify").ok);
}

#[test]
fn render_references_only_the_ir_plane_it_measured() {
    let boxed = WorkedBox::seeded("ir-digest");
    let ir_path = boxed.root.join("front-ir.tif");
    let ir_bytes = b"II\x2a\x00\x08\x00\x00\x00front_ir_plane";
    std::fs::write(&ir_path, ir_bytes).expect("ir source");
    let ir_sha = digest_of(ir_bytes);
    let mut request = ingest(
        &boxed.root,
        "front.tif",
        b"front-rgb-bytes",
        "cap_front_ir_01",
    );
    request.ir_plane = Some(ir_path.clone());
    let measured = captured(&ingest_file(&boxed.root, request).expect("ingest with IR"));
    assert_eq!(measured.channel_planes.len(), 2);
    assert_eq!(measured.channel_planes[1].role, PlaneRole::Ir);
    assert_eq!(measured.channel_planes[1].sha256, ir_sha);
    std::fs::remove_file(&ir_path).expect("profile source is not the archive copy");

    let mut render = value(&boxed, "ren_p1_rev1");
    render["id"] = serde_json::json!("ren_p1_ir_rev2");
    render["revision"] = serde_json::json!(2);
    render["immutable_original_ref"]["capture_id"] = serde_json::json!("cap_front_ir_01");
    render["immutable_original_ref"]["rgb_sha256"] =
        serde_json::json!(measured.channel_planes[0].sha256);
    render["immutable_original_ref"]["ir_sha256"] = serde_json::json!(ir_sha);
    append(
        &boxed.root,
        LedgerRecord::from_json(&render.to_string()).expect("render"),
        &[],
    )
    .expect("IR plane digest is declared");

    for (revision, digest) in [
        (3, measured.channel_planes[0].sha256.clone()),
        (4, boxed.back_sha.clone()),
    ] {
        let mut wrong = render.clone();
        wrong["id"] = serde_json::json!(format!("ren_p1_ir_rev{revision}"));
        wrong["revision"] = serde_json::json!(revision);
        wrong["immutable_original_ref"]["ir_sha256"] = serde_json::json!(digest);
        assert!(matches!(
            append(
                &boxed.root,
                LedgerRecord::from_json(&wrong.to_string()).expect("render"),
                &[],
            ),
            Err(CoreError::Invariant(VerificationIssue {
                kind: IssueKind::CaptureHashMismatch { .. },
                ..
            }))
        ));
    }
    assert!(verify(&boxed.root, None).expect("verify").ok);
}

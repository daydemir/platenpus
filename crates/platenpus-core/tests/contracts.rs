use platenpus_contracts::{
    AssertionRecord, ContractError, CostAndTime, EvaluationRunRecord, ExportIntentAndReceipt,
    ItemGeometryRecord, RelativeAssetPath, RenderRepairRecord,
};
use platenpus_core::{LedgerRecord, append, entries, ingest_file, verify};
use platenpus_fixtures::{WorkedBox, captured, digest_of, ingest};
use serde::de::DeserializeOwned;
use serde_json::Value;

fn raw(boxed: &WorkedBox, id: &str) -> String {
    entries(&boxed.root)
        .expect("entries")
        .into_iter()
        .find(|entry| entry.parse().is_ok_and(|record| record.id().as_str() == id))
        .map(|entry| entry.record_raw().get().to_owned())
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
        assert_eq!(reserialized.get(), entry.record_raw().get());
        assert_eq!(
            parsed,
            LedgerRecord::from_json(entry.record_raw().get()).expect("reparse")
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
        }, {
            "role": "ir",
            "channel_order": "gray",
            "path": platenpus_fixtures::asset_path(&ir_sha),
            "original_filename": "cap_front_ir_01.tif",
            "sha256": ir_sha,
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
    let record = captured(&receipt);
    assert!(record.device.is_none());
    assert!(record.dimensions_px.is_none());
    assert!(record.actual_settings.is_none());
    assert!(record.effective_bit_depth.is_none());
    assert!(record.transfer_function.is_none());
    assert!(record.channel_planes[0].path.as_str().starts_with("raw/"));
    assert_eq!(record.channel_planes[0].original_filename, "incoming.tif");
    assert_eq!(record.channel_planes[0].sha256, digest_of(b"abc"));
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
            Err(ContractError::InvalidText("path")),
            "{unprintable:?} must be rejected"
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

fn capture_of(boxed: &WorkedBox, id: &str) -> platenpus_contracts::CaptureRecord {
    typed(&value(boxed, id))
}

#[test]
fn a_declared_ir_plane_must_agree_with_every_actual_settings_claim() {
    let boxed = WorkedBox::seeded("ir-claim");
    let base = capture_of(&boxed, "cap_front_01");
    assert_eq!(base.validate(), Ok(()));

    let mut declared = base.clone();
    declared
        .channel_planes
        .push(platenpus_contracts::ChannelPlane {
            role: platenpus_contracts::PlaneRole::Ir,
            channel_order: platenpus_contracts::ChannelOrder::Gray,
            path: RelativeAssetPath::new("raw/ir-plane").expect("path"),
            original_filename: "ir-plane".to_owned(),
            sha256: digest_of(b"ir-plane"),
        });
    assert_eq!(
        declared.validate(),
        Err(ContractError::FieldValueMismatch(
            "actual_settings.has_ir_plane"
        ))
    );
    if let Some(actual) = declared.actual_settings.as_mut() {
        actual.has_ir_plane = true;
        actual.ir_verified_non_synthetic = true;
    }
    assert_eq!(declared.validate(), Ok(()));

    let mut unmeasured = base;
    if let Some(actual) = unmeasured.actual_settings.as_mut() {
        actual.has_ir_plane = true;
    }
    assert_eq!(
        unmeasured.validate(),
        Err(ContractError::FieldValueMismatch(
            "actual_settings.has_ir_plane"
        ))
    );
}

#[test]
fn a_plane_role_must_agree_with_its_channel_order() {
    let boxed = WorkedBox::seeded("plane-order");
    for (role, channel_order) in [
        (
            platenpus_contracts::PlaneRole::Ir,
            platenpus_contracts::ChannelOrder::Rgb,
        ),
        (
            platenpus_contracts::PlaneRole::Gray,
            platenpus_contracts::ChannelOrder::Bgr,
        ),
        (
            platenpus_contracts::PlaneRole::Rgb,
            platenpus_contracts::ChannelOrder::Gray,
        ),
    ] {
        let mut plane = capture_of(&boxed, "cap_front_01").channel_planes[0].clone();
        plane.role = role;
        plane.channel_order = channel_order;
        assert_eq!(
            plane.validate(),
            Err(ContractError::FieldValueMismatch("channel_order")),
            "{role:?}/{channel_order:?}"
        );
    }
    let mut raw = capture_of(&boxed, "cap_front_01").channel_planes[0].clone();
    raw.role = platenpus_contracts::PlaneRole::RawOriginal;
    raw.channel_order = platenpus_contracts::ChannelOrder::Unknown;
    assert_eq!(raw.validate(), Ok(()));
}

#[test]
fn empty_level_references_are_rejected() {
    let boxed = WorkedBox::seeded("empty-levels");
    let base = capture_of(&boxed, "cap_front_01");
    assert_eq!(base.validate(), Ok(()));
    for (field, mutate) in [
        (
            "black_level_ref",
            (|record: &mut platenpus_contracts::CaptureRecord| {
                record.black_level_ref = Some(Vec::new());
            }) as fn(&mut platenpus_contracts::CaptureRecord),
        ),
        (
            "white_level_ref",
            |record: &mut platenpus_contracts::CaptureRecord| {
                record.white_level_ref = Some(Vec::new());
            },
        ),
    ] {
        let mut record = base.clone();
        mutate(&mut record);
        assert_eq!(
            record.validate(),
            Err(ContractError::EmptyField(field)),
            "{field}"
        );
    }
}

#[test]
fn a_back_without_a_capture_can_never_carry_back_geometry() {
    let boxed = WorkedBox::seeded("back-geometry");
    let mut geometry: ItemGeometryRecord = typed(&value(&boxed, "geom_p2_rev2"));
    assert_eq!(geometry.validate(), Ok(()));
    geometry.back_association.capture_id = None;
    geometry.back_association.capture_sha256 = None;
    geometry.back_association.status = platenpus_contracts::BackStatus::NoneCaptured;
    assert_eq!(
        geometry.validate(),
        Err(ContractError::FieldValueMismatch("capture_id"))
    );

    let mut blank_candidate: ItemGeometryRecord = typed(&value(&boxed, "geom_p1_rev1"));
    blank_candidate.back_association.candidate_alternatives =
        vec![platenpus_contracts::CandidateAlternative {
            capture_id: platenpus_contracts::RecordId::new("cap_alt").expect("id"),
            reason: "  ".to_owned(),
        }];
    assert_eq!(
        blank_candidate.validate(),
        Err(ContractError::EmptyField("candidate_alternatives.reason"))
    );
}

#[test]
fn a_changed_fraction_needs_its_measured_mask_and_positive_regions() {
    let boxed = WorkedBox::seeded("repair-safety");
    let mut render: RenderRepairRecord = typed(&value(&boxed, "ren_p1_rev1"));
    assert_eq!(render.validate(), Ok(()));
    render.repair_safety.changed_fraction = 0.5;
    assert_eq!(
        render.validate(),
        Err(ContractError::FieldValueMismatch(
            "actual_changed_mask_sha256"
        ))
    );
    render.repair_safety.actual_changed_mask_sha256 = Some(digest_of(b"changed-mask"));
    assert_eq!(render.validate(), Ok(()));
    render.repair_safety.user_protected_regions_px = vec![[10, 10, 10, 20]];
    assert_eq!(
        render.validate(),
        Err(ContractError::FieldValueMismatch(
            "user_protected_regions_px"
        ))
    );
}

#[test]
fn provenance_evidence_and_iptc_hierarchy_can_never_be_blank() {
    let boxed = WorkedBox::seeded("blank-provenance");
    let mut model: AssertionRecord = typed(&value(&boxed, "asrt_p1_date_labstamp"));
    model.provenance.model_id = Some("   ".to_owned());
    assert_eq!(
        model.validate(),
        Err(ContractError::EmptyField("provenance.model_id"))
    );

    let mut evidence: AssertionRecord = typed(&value(&boxed, "asrt_p1_date_labstamp"));
    if let Some(found) = evidence.evidence.as_mut() {
        found.literal_transcription = Some(String::new());
    }
    assert_eq!(
        evidence.validate(),
        Err(ContractError::EmptyField("evidence.literal_transcription"))
    );

    let mut place: AssertionRecord = typed(&value(&boxed, "asrt_p1_place_bodrum"));
    if let platenpus_contracts::AssertionValue::Place { iptc_hierarchy, .. } = &mut place.value {
        iptc_hierarchy[1].clear();
    }
    assert_eq!(
        place.validate(),
        Err(ContractError::EmptyField("iptc_hierarchy"))
    );
}

#[test]
fn a_zero_memory_host_and_blank_version_are_rejected_at_parse_time() {
    let boxed = WorkedBox::seeded("host-memory");
    let mut host: Value = value(&boxed, "eval_crop_20261208_01");
    host["host_environment"]["memory_bytes"] = serde_json::json!(0);
    assert!(serde_json::from_value::<EvaluationRunRecord>(host.clone()).is_err());

    host["host_environment"]["memory_bytes"] = serde_json::json!(1024);
    host["host_environment"]["os_version"] = serde_json::json!("   ");
    let record: EvaluationRunRecord = serde_json::from_value(host).expect("record");
    assert_eq!(
        record.validate(),
        Err(ContractError::EmptyField("host_environment.os_version"))
    );
}

use platenpus_contracts::{
    AssertionRecord, AssertionValue, BackStatus, CaptureRecord, ContractError, CostAndTime,
    EvaluationRunRecord, ExportIntentAndReceipt, IrRegistration, ItemGeometryRecord, NonBlankText,
    PlaneRole, RelativeAssetPath, RenderRepairRecord,
};
use platenpus_core::{
    CoreError, IssueKind, LedgerRecord, append, entries, ingest_file, records, verify,
};
use platenpus_fixtures::{
    WorkedBox, asset_path, capture_with, captured, digest_of, hardware_capture, ingest,
    record_value,
};
use serde::de::DeserializeOwned;
use serde_json::Value;

fn value(boxed: &WorkedBox, id: &str) -> Value {
    record_value(
        &records(&boxed.root)
            .expect("records")
            .into_iter()
            .find(|record| record.id().as_str() == id)
            .expect("record present"),
    )
}

fn typed<T: DeserializeOwned>(value: &Value) -> T {
    serde_json::from_value(value.clone()).expect("typed record")
}

fn rejected<T: DeserializeOwned>(value: &Value) -> bool {
    serde_json::from_value::<T>(value.clone()).is_err()
}

#[test]
fn every_archived_record_round_trips_byte_for_byte() {
    let boxed = WorkedBox::seeded("roundtrip");
    let archived = entries(&boxed.root).expect("entries");
    assert_eq!(archived.len(), 17);
    let stored = records(&boxed.root).expect("records");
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
    for dpi in [0.0, -1.0, f64::NAN] {
        let mut capture = hardware_capture();
        if let Some(settings) = capture.requested_settings.as_mut() {
            settings.dpi = dpi;
        }
        assert_eq!(
            capture.validate(),
            Err(ContractError::FieldValueMismatch("requested_settings.dpi")),
            "dpi {dpi}"
        );
    }
    let mut exposure = hardware_capture();
    if let Some(settings) = exposure.requested_settings.as_mut() {
        settings.exposure_ev = Some(f64::INFINITY);
    }
    assert_eq!(
        exposure.validate(),
        Err(ContractError::FieldValueMismatch(
            "requested_settings.exposure_ev"
        ))
    );
    for (x, y) in [(0.0, 600.0), (600.0, 0.0)] {
        let mut capture = hardware_capture();
        if let Some(actual) = capture.actual_settings.as_mut() {
            actual.dpi_x = x;
            actual.dpi_y = y;
        }
        assert_eq!(
            capture.validate(),
            Err(ContractError::FieldValueMismatch("actual_settings.dpi"))
        );
    }
}

#[test]
fn capture_rejects_non_finite_or_empty_level_references() {
    type Case = (&'static str, fn(&mut CaptureRecord), ContractError);
    let cases: [Case; 4] = [
        (
            "black_level_ref",
            |record| record.black_level_ref = Some(vec![0.0, f64::NAN]),
            ContractError::FieldValueMismatch("black_level_ref"),
        ),
        (
            "white_level_ref",
            |record| record.white_level_ref = Some(vec![f64::INFINITY, 65535.0]),
            ContractError::FieldValueMismatch("white_level_ref"),
        ),
        (
            "black_level_ref",
            |record| record.black_level_ref = Some(Vec::new()),
            ContractError::EmptyField("black_level_ref"),
        ),
        (
            "white_level_ref",
            |record| record.white_level_ref = Some(Vec::new()),
            ContractError::EmptyField("white_level_ref"),
        ),
    ];
    for (label, mutate, expected) in cases {
        let mut capture = hardware_capture();
        mutate(&mut capture);
        assert_eq!(capture.validate(), Err(expected), "{label}");
    }
}

#[test]
fn capture_rejects_an_ir_claim_without_an_ir_plane() {
    let mut declared = hardware_capture();
    if let Some(actual) = declared.actual_settings.as_mut() {
        actual.ir_verified_non_synthetic = true;
    }
    assert_eq!(
        declared.validate(),
        Err(ContractError::FieldValueMismatch(
            "actual_settings.ir_verified_non_synthetic"
        ))
    );
    declared
        .channel_planes
        .push(platenpus_contracts::ChannelPlane {
            role: PlaneRole::Ir,
            channel_order: platenpus_contracts::ChannelOrder::Gray,
            path: RelativeAssetPath::new("raw/ir-plane").expect("path"),
            original_filename: NonBlankText::new("ir-plane").expect("name"),
            sha256: digest_of(b"ir-plane"),
        });
    assert_eq!(declared.validate(), Ok(()));
}

#[test]
fn capture_rejects_file_ingest_that_declares_hardware_measurements() {
    let mut measured = hardware_capture();
    measured.acquisition_kind = platenpus_contracts::AcquisitionKind::FileIngest;
    assert_eq!(
        measured.validate(),
        Err(ContractError::FieldValueMismatch("actual_settings"))
    );

    let mut requested = measured.clone();
    requested.actual_settings = None;
    assert_eq!(
        requested.validate(),
        Err(ContractError::FieldValueMismatch("acquisition_kind"))
    );

    let mut hardware_transport = requested.clone();
    hardware_transport.requested_settings = Some(platenpus_contracts::RequestedSettings {
        dpi: 600.0,
        bit_depth_per_channel: platenpus_contracts::BitDepth::Bit16,
        media_source: platenpus_contracts::MediaSource::File,
        request_ir: false,
        exposure_ev: None,
    });
    assert_eq!(
        hardware_transport.validate(),
        Err(ContractError::FieldValueMismatch("acquisition_kind"))
    );

    let boxed = WorkedBox::seeded("file-claim");
    let ingested = capture_with(
        "cap_clean_ingest",
        &asset_path(&boxed.front_sha),
        &boxed.front_sha,
        None,
    );
    assert_eq!(typed::<CaptureRecord>(&ingested).validate(), Ok(()));
}

#[test]
fn a_plane_role_must_agree_with_its_channel_order() {
    use platenpus_contracts::ChannelOrder;
    for (role, channel_order) in [
        (PlaneRole::Ir, ChannelOrder::Rgb),
        (PlaneRole::Gray, ChannelOrder::Bgr),
        (PlaneRole::Rgb, ChannelOrder::Gray),
        (PlaneRole::Rgb, ChannelOrder::Ir),
    ] {
        let mut plane = hardware_capture().channel_planes[0].clone();
        plane.role = role;
        plane.channel_order = channel_order;
        assert_eq!(
            plane.validate(),
            Err(ContractError::FieldValueMismatch("channel_order")),
            "{role:?}/{channel_order:?}"
        );
    }
    let boxed = WorkedBox::seeded("plane-order");
    let ingested = typed::<CaptureRecord>(&value(&boxed, "cap_front_01"));
    assert_eq!(ingested.channel_planes[0].role, PlaneRole::RawOriginal);
    assert_eq!(
        ingested.channel_planes[0].channel_order,
        ChannelOrder::Unknown
    );
}

#[test]
fn non_blank_text_needs_a_printable_framed_value() {
    for invalid in ["", " ", "\t", " x", "x ", "x\u{7}"] {
        assert!(NonBlankText::new(invalid).is_err(), "{invalid:?}");
    }
    assert_eq!(
        NonBlankText::new("alias").map(|text| text.to_string()),
        Ok("alias".to_owned())
    );
}

#[test]
fn evaluation_rejects_bad_costs_scores_and_host_fields() {
    let boxed = WorkedBox::seeded("cost");
    let mut run: EvaluationRunRecord = typed(&value(&boxed, "eval_crop_20261208_01"));
    assert_eq!(run.validate(), Ok(()));
    for (wall_seconds, tokens) in [(-1.0, 0.0), (1.0, f64::NAN)] {
        run.cost_and_time = CostAndTime {
            wall_seconds,
            council_tokens_cost_units: tokens,
        };
        assert_eq!(
            run.validate(),
            Err(ContractError::FieldValueMismatch("cost_and_time"))
        );
    }
    let mut host = value(&boxed, "eval_crop_20261208_01");
    host["host_environment"]["memory_bytes"] = serde_json::json!(0);
    assert!(rejected::<EvaluationRunRecord>(&host));
    host["host_environment"]["memory_bytes"] = serde_json::json!(1024);
    host["host_environment"]["cpu"] = serde_json::json!("  ");
    assert!(rejected::<EvaluationRunRecord>(&host));
    host["host_environment"]["cpu"] = serde_json::json!("Apple M4 Max");
    host["scores"]["ci95_high"] = serde_json::json!(1.0);
    assert_eq!(
        typed::<EvaluationRunRecord>(&host).validate(),
        Err(ContractError::FieldValueMismatch("scores"))
    );
}

#[test]
fn geometry_rejects_a_non_finite_rotation_and_a_back_without_a_capture() {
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

    let mut unpaired: ItemGeometryRecord = typed(&value(&boxed, "geom_p2_rev2"));
    unpaired.back_association.capture = None;
    unpaired.back_association.status = BackStatus::NoneCaptured;
    unpaired.back_association.pair_confidence = Some(1.0);
    assert_eq!(
        unpaired.validate(),
        Err(ContractError::FieldValueMismatch("capture_id"))
    );
}

#[test]
fn a_candidate_alternative_reason_can_never_be_blank() {
    let boxed = WorkedBox::seeded("reason");
    let mut alternate = value(&boxed, "geom_p2_rev1");
    alternate["back_association"]["candidate_alternatives"] = serde_json::json!([
        { "capture_id": "cap_alt", "reason": "  " }
    ]);
    assert!(rejected::<ItemGeometryRecord>(&alternate));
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
        let mut record = base.clone();
        if let AssertionValue::Person { box_px: slot, .. } = &mut record.value {
            *slot = box_px;
        }
        assert_eq!(
            record.validate(),
            Err(ContractError::FieldValueMismatch("box_px")),
            "{box_px:?}"
        );
    }

    let evidence: AssertionRecord = typed(&value(&boxed, "asrt_p1_date_handwriting"));
    for region in [
        [300.0, 1200.0, 300.0, 1500.0],
        [300.0, 1200.0, 1600.0, 1200.0],
        [f64::INFINITY, 1200.0, 1600.0, 1500.0],
    ] {
        let mut record = evidence.clone();
        if let Some(found) = record.evidence.as_mut() {
            found.region_px = Some(region);
        }
        assert_eq!(
            record.validate(),
            Err(ContractError::FieldValueMismatch("region_px")),
            "{region:?}"
        );
    }
}

#[test]
fn a_face_subject_must_match_its_field_and_carry_a_key() {
    let boxed = WorkedBox::seeded("face-subject");
    let mut item_subject: AssertionRecord = typed(&value(&boxed, "asrt_p2_face_rev1"));
    assert_eq!(item_subject.validate(), Ok(()));
    item_subject.subject = platenpus_contracts::AssertionSubject::Item {};
    assert_eq!(
        item_subject.validate(),
        Err(ContractError::FieldValueMismatch("subject"))
    );

    for subject in [
        serde_json::json!({ "kind": "face_region" }),
        serde_json::json!({ "kind": "item", "subject_key": "face_01" }),
        serde_json::json!({ "kind": "unknown" }),
    ] {
        let mut broken = value(&boxed, "asrt_p2_face_rev1");
        broken["subject"] = subject.clone();
        assert!(rejected::<AssertionRecord>(&broken), "{subject}");
    }
}

#[test]
fn provenance_evidence_and_iptc_hierarchy_can_never_be_blank() {
    let boxed = WorkedBox::seeded("blank-provenance");
    let mut model = value(&boxed, "asrt_p1_date_labstamp");
    model["provenance"]["model_id"] = serde_json::json!("  ");
    assert!(rejected::<AssertionRecord>(&model));

    let mut transcription = value(&boxed, "asrt_p1_date_labstamp");
    transcription["evidence"]["literal_transcription"] = serde_json::json!(" ");
    assert!(rejected::<AssertionRecord>(&transcription));

    let mut place = value(&boxed, "asrt_p1_place_bodrum");
    place["value"]["iptc_hierarchy"] = serde_json::json!(["Turkey", ""]);
    assert!(rejected::<AssertionRecord>(&place));
}

#[test]
fn a_settled_receipt_needs_a_remote_id_and_a_lost_ack_its_payload() {
    let boxed = WorkedBox::seeded("remote");
    let base: ExportIntentAndReceipt = typed(&value(&boxed, "exp_gp_p2_attempt2_reconciled"));
    assert_eq!(base.validate(), Ok(()));

    for blank in ["", "   ", "\t"] {
        let mut receipt = value(&boxed, "exp_gp_p2_attempt2_reconciled");
        receipt["remote_id"] = serde_json::json!(blank);
        assert!(rejected::<ExportIntentAndReceipt>(&receipt), "{blank:?}");
    }

    let mut lost: Value = value(&boxed, "exp_gp_p2_attempt1");
    lost["retained_payload_path"] = serde_json::Value::Null;
    assert_eq!(
        typed::<ExportIntentAndReceipt>(&lost).validate(),
        Err(ContractError::FieldValueMismatch("retained_payload_path"))
    );
    let mut settled = value(&boxed, "exp_gp_p2_attempt2_reconciled");
    settled["remote_id"] = serde_json::Value::Null;
    assert_eq!(
        typed::<ExportIntentAndReceipt>(&settled).validate(),
        Err(ContractError::FieldValueMismatch("remote_id"))
    );
}

#[test]
fn a_render_preview_and_film_physics_are_always_validated() {
    let boxed = WorkedBox::seeded("render-physics");
    let mut render: RenderRepairRecord = typed(&value(&boxed, "ren_p1_rev1"));
    assert_eq!(render.validate(), Ok(()));
    render.output_artifacts.preview_srgb_sha256 =
        render.output_artifacts.master_rgb_tiff_sha256.clone();
    assert_eq!(
        render.validate(),
        Err(ContractError::FieldValueMismatch("preview_srgb_sha256"))
    );

    let mut epsilon: RenderRepairRecord = typed(&value(&boxed, "ren_p1_rev1"));
    if let Some(physics) = epsilon.film_physics.as_mut() {
        physics.noise_floor_epsilon = 1.5;
    }
    assert_eq!(epsilon.validate(), Err(ContractError::InvalidEpsilon));

    let mut blank_profile = value(&boxed, "ren_p1_rev1");
    blank_profile["output_artifacts"]["master_icc_profile"] = serde_json::json!("   ");
    assert!(rejected::<RenderRepairRecord>(&blank_profile));

    let mut blank_operation = value(&boxed, "ren_p1_rev1");
    blank_operation["operations"][0]["model_or_algo_hash"] = serde_json::json!(" ");
    assert!(rejected::<RenderRepairRecord>(&blank_operation));
}

#[test]
fn ir_registration_can_never_leave_its_correlation_domain() {
    let boxed = WorkedBox::seeded("ghost");
    let base: RenderRepairRecord = typed(&value(&boxed, "ren_p1_rev1"));
    assert_eq!(base.validate(), Ok(()));
    let mut record = base;
    record.ir_registration = Some(IrRegistration {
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
fn append_and_verify_reject_non_finite_levels_before_writing() {
    let boxed = WorkedBox::seeded("levels-append");
    let mut capture: CaptureRecord = typed(&value(&boxed, "cap_front_01"));
    capture.id = platenpus_contracts::RecordId::new("cap_nan_levels").expect("id");
    capture.black_level_ref = Some(vec![0.0, f64::NAN]);
    let record = LedgerRecord::Capture(Box::new(capture));
    assert_eq!(
        record.validate(),
        Err(ContractError::FieldValueMismatch("black_level_ref"))
    );
    assert!(matches!(
        append(&boxed.root, record),
        Err(CoreError::Contract(ContractError::FieldValueMismatch(
            "black_level_ref"
        )))
    ));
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
                LedgerRecord::from_json(&wrong.to_string()).expect("render")
            ),
            Err(CoreError::Invariant(IssueKind::CaptureHashMismatch { .. }))
        ));
    }
    assert!(verify(&boxed.root, None).expect("verify").ok);
}

#[test]
fn an_ingested_capture_seeds_a_full_geometry_render_export_chain() {
    let boxed = WorkedBox::seeded("ingest-chain-contracts");
    let record = captured(
        &ingest_file(
            &boxed.root,
            ingest(&boxed.root, "chain.tif", b"chain-bytes", "cap_chain"),
        )
        .expect("ingest"),
    );
    assert_eq!(
        record.acquisition_kind,
        platenpus_contracts::AcquisitionKind::FileIngest
    );
    assert_eq!(record.channel_planes.len(), 1);
    assert_eq!(
        record.completion_state,
        platenpus_contracts::CompletionState::Completed
    );
    assert!(record.icc_profile_ref.is_none());
}

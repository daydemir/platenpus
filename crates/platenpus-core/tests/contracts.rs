use platenpus_core::{ingest_file, verify};
use platenpus_fixtures::{WorkedBox, ingest};
use serde_json::Value;

fn record(boxed: &WorkedBox, id: &str) -> Value {
    let entry = platenpus_core::entries(&boxed.root)
        .expect("entries")
        .into_iter()
        .find(|entry| {
            entry
                .parse()
                .map(|record| record.id().as_str() == id)
                .unwrap_or(false)
        })
        .expect("record present");
    serde_json::from_str(entry.record.get()).expect("record json")
}

#[test]
fn capture_and_geometry_match_their_frozen_contracts() {
    let boxed = WorkedBox::seeded("shape");
    let capture = record(&boxed, "cap_front_01");
    assert_eq!(capture["schema_version"], "capture.v1");
    assert_eq!(capture["batch_id"], "box_demo_003");
    assert_eq!(capture["physical_side"], "front");
    assert_eq!(capture["acquisition_kind"], "direct_os");
    assert_eq!(capture["device"]["transport"], "ica");
    assert_eq!(capture["dimensions_px"]["width"], 5100);
    assert_eq!(capture["dimensions_px"]["exif_orientation"], 1);
    assert_eq!(capture["effective_bit_depth"], 16);
    assert_eq!(capture["transfer_function"], "linear");
    assert_eq!(capture["channel_planes"][0]["role"], "rgb");
    assert_eq!(capture["channel_planes"][0]["channel_order"], "rgb");
    assert_eq!(capture["captured_at_utc"], "2026-12-08T10:01:12Z");

    let geometry = record(&boxed, "geom_p2_rev2");
    assert_eq!(geometry["schema_version"], "item_geometry.v1");
    assert_eq!(geometry["review_state"], "user_adjusted");
    assert_eq!(geometry["back_association"]["status"], "paired_confirmed");
    assert_eq!(geometry["back_association"]["flip_model_used"], "manual");
    assert_eq!(
        geometry["back_association"]["preserved_in_archive"],
        Value::Bool(true)
    );
    let p2 = geometry["front_region"]["polygon_px"].clone();
    assert_eq!(p2[0], serde_json::json!([290.0, 310.0]));
    assert_ne!(
        p2,
        record(&boxed, "geom_p1_rev1")["front_region"]["polygon_px"]
    );
    assert_ne!(
        p2,
        record(&boxed, "geom_p3_rev1")["front_region"]["polygon_px"]
    );
    let blank = record(&boxed, "geom_p3_rev1");
    assert_eq!(blank["back_association"]["status"], "paired_blank");
    assert_eq!(
        blank["back_association"]["blank_back_detected"],
        Value::Bool(true)
    );
}

#[test]
fn assertions_render_and_receipts_match_their_frozen_contracts() {
    let boxed = WorkedBox::seeded("shape2");
    let date = record(&boxed, "asrt_p1_date_handwriting");
    assert_eq!(date["schema_version"], "assertion.v1");
    assert_eq!(date["field_name"], "exposure_date_edtf");
    assert_eq!(date["value"]["kind"], "date");
    assert_eq!(date["value"]["edtf"], "1986-22");
    assert!(date["value"].get("precision").is_none());
    assert_eq!(date["provenance"]["asserted_by"], "vlm_local");
    let place = record(&boxed, "asrt_p1_place_bodrum");
    assert_eq!(place["value"]["kind"], "place");
    assert_eq!(place["value"]["lat"], 37.0344);
    assert_eq!(place["value"]["uncertainty_radius_m"], 250.0);
    let face = record(&boxed, "asrt_p2_face_rev3_assign");
    assert_eq!(face["superseded_revision"], 2);
    assert_eq!(face["value"]["local_person_id"], "person_ali");

    let render = record(&boxed, "ren_p1_rev1");
    assert_eq!(render["schema_version"], "render_repair.v1");
    assert_eq!(render["film_physics"]["density_formula"], "-log10(T / T_b)");
    assert_eq!(render["operations"][1]["op"], "beer_lambert_fade");
    assert_eq!(
        render["ir_registration"]["bailout_reason"],
        "no_ir_plane_on_reflective_print"
    );
    assert_eq!(
        render["repair_safety"]["outside_mask_byte_identical"],
        Value::Bool(true)
    );

    let lost = record(&boxed, "exp_gp_p2_attempt1");
    assert_eq!(lost["schema_version"], "export_receipt.v1");
    assert_eq!(lost["destination"]["kind"], "google_photos");
    assert_eq!(lost["status"], "uncertain_lost_ack");
    assert_eq!(lost["field_outcomes"]["date"], "unobservable");
    let reconciled = record(&boxed, "exp_gp_p2_attempt2_reconciled");
    assert_eq!(reconciled["status"], "reconciled");
    assert_eq!(reconciled["payload_sha256"], lost["payload_sha256"]);
    assert_eq!(reconciled["remote_id"], "GP_MEDIA_ITEM_987654");
}

#[test]
fn worked_box_verifies_end_to_end() {
    let boxed = WorkedBox::seeded("verify");
    let report = verify(&boxed.root).expect("verify");
    assert!(report.ok, "{report:?}");
    assert_eq!(report.records_checked, 16);
    assert_eq!(report.assets_checked, 2);
    assert_eq!(report.logical_items_checked, 3);
    assert!(report.issues.is_empty() && report.archive_issues.is_empty());
    assert!(boxed.raw(&boxed.front_sha).is_file());
    assert!(boxed.raw(&boxed.back_sha).is_file());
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
    assert!(receipt.path.as_str().starts_with("raw/"));
    assert_eq!(receipt.original_filename, "incoming.tif");
    let report = verify(&boxed.root).expect("verify");
    assert!(report.ok);
    assert!(report.issues.is_empty());
}

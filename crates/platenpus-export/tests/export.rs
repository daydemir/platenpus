use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use platenpus_contracts::{
    AttemptId, BackHandling, DestinationKind, EdtfDate, FieldOutcome, FieldProjectionPolicy,
    FieldTarget, LogicalItemId, NonBlankText, ReceiptStatus, SideSelection, TzInferenceRule,
};
use platenpus_core::{
    ArchiveManifest, Attachment, IngestRequest, LedgerEntry, LedgerRecord, SidecarDir, append,
    entries, hash_bytes, ingest_file, init, verify,
};
use platenpus_export::{
    ApiToken, ExportDestination, ExportError, ExportErrorKind, ExportRequest, HttpEndpoint,
    XmpMetadata, export_item, field_outcomes_for, list_receipts, parse_xmp,
};
use serde_json::{Value, json};

const FRONT: &[u8] = b"II*\0 original front";
const BACK: &[u8] = b"II*\0 retained original back";
const PREVIEW: &[u8] = b"\x89PNG\r\n\x1a\n rendered image";
const SECRET: &str = "s3cr3t-runtime-credential_2026";
const UPLOAD_TOKEN: &str = "s3cr3t-upload-token_2026";

fn text(value: &str) -> NonBlankText {
    NonBlankText::new(value).expect("text")
}

fn evidence(side: &str, capture_id: &str) -> Value {
    json!({
        "side": side,
        "capture_id": capture_id,
        "literal_transcription": null,
        "region_px": null,
        "coordinate_space": "source_raw"
    })
}

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let fixture = Self::with_back(BACK);
        fixture.add_item(
            "item",
            1,
            BACK,
            json!(null),
            None,
            [1, 0, 0, 0, 1, 0, 0, 0, 1],
        );
        fixture
    }

    fn with_back(back: &[u8]) -> Self {
        Self::with_sides(back, "front", "back")
    }

    fn with_sides(back: &[u8], front_side: &str, back_side: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "platenpus-export-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir(&root).expect("scratch directory");
        let fixture = Self { root };
        init(&fixture.root).expect("archive");
        for (name, bytes, side) in [("front", FRONT, front_side), ("back", back, back_side)] {
            let source_path = fixture.root.join(name);
            fs::write(&source_path, bytes).expect("source");
            ingest_file(
                &fixture.root,
                IngestRequest {
                    source_path,
                    icc_profile: None,
                    ir_plane: None,
                    capture_id: name.parse().expect("capture id"),
                    batch_id: "scans".parse().expect("batch"),
                    side: serde_json::from_value(json!(side)).expect("side"),
                    producer_version: "test/1".parse().expect("producer"),
                },
            )
            .expect("ingest");
        }
        fixture
    }

    fn seal_legacy(&self, value: Value) {
        let record = LedgerRecord::from_json(&value.to_string()).expect("record");
        let current = entries(&self.root).expect("entries");
        let previous = current.last().map(|entry| entry.entry_sha256().clone());
        let entry = LedgerEntry::seal(previous, record).expect("seal");
        let hashes: Vec<_> = current
            .iter()
            .map(|entry| entry.entry_sha256().clone())
            .chain(std::iter::once(entry.entry_sha256().clone()))
            .collect();
        let ledger_path = self.root.join("archive/ledger.jsonl");
        let mut ledger = fs::read(&ledger_path).expect("ledger");
        ledger.extend_from_slice(serde_json::to_string(&entry).expect("entry").as_bytes());
        ledger.push(b'\n');
        fs::write(&ledger_path, ledger).expect("ledger");
        fs::write(
            self.root.join("archive/manifest.json"),
            serde_json::to_vec(&ArchiveManifest::from_hashes(&hashes)).expect("manifest"),
        )
        .expect("manifest");
    }

    fn seal_legacy_geometry(&self, item: &str, review_state: &str, status: &str) {
        self.seal_legacy(json!({
            "schema_version": "item_geometry.v1", "id": format!("geometry_{item}"), "revision": 1,
            "producer_version": "test/1", "logical_item_id": item, "item_kind": "print",
            "sequence_index": 1, "review_state": review_state,
            "front_region": {
                "capture": {"capture_id": "front", "sha256": hash_bytes(FRONT)},
                "coordinate_space": "source_raw", "polygon_px": [[0,0],[100,0],[100,80],[0,80]],
                "rotation_deg": 0, "source_to_canonical_3x3": [1,0,0,0,1,0,0,0,1],
                "retained_border_intent": "tight_content", "output_dimensions_px": {"width":100,"height":80}
            },
            "back_association": {
                "status": status,
                "capture": {"capture_id": "front", "sha256": hash_bytes(FRONT)},
                "polygon_px": null, "rotation_deg": null, "pair_confidence": null,
                "flip_model_used": "manual", "candidate_alternatives": []
            }
        }));
    }

    fn add_item(
        &self,
        item: &str,
        sequence: u32,
        back: &[u8],
        polygon: Value,
        rotation: Option<f64>,
        transform: [i32; 9],
    ) {
        self.append(json!({
            "schema_version": "item_geometry.v1", "id": format!("geometry_{item}"), "revision": 1,
            "producer_version": "test/1", "logical_item_id": item, "item_kind": "print",
            "sequence_index": sequence, "review_state": "confirmed",
            "front_region": {
                "capture": {"capture_id": "front", "sha256": hash_bytes(FRONT)},
                "coordinate_space": "source_raw", "polygon_px": [[0,0],[100,0],[100,80],[0,80]],
                "rotation_deg": 0, "source_to_canonical_3x3": transform,
                "retained_border_intent": "tight_content", "output_dimensions_px": {"width":100,"height":80}
            },
            "back_association": {
                "status": "paired_confirmed", "capture": {"capture_id":"back","sha256":hash_bytes(back)},
                "polygon_px": polygon, "rotation_deg": rotation, "pair_confidence": null,
                "flip_model_used": "manual", "candidate_alternatives": []
            }
        }), &[]);
        let preview = hash_bytes(PREVIEW);
        self.append(json!({
            "schema_version": "render_repair.v1", "id": format!("render_{item}"), "revision": 1,
            "producer_version": "test/1", "logical_item_id": item,
            "immutable_original_ref": {
                "capture_id": "front", "item_geometry_revision": 1, "rgb_sha256": hash_bytes(FRONT),
                "ir_sha256": null
            },
            "working_space": "linear_srgb", "film_physics": null, "ir_registration": null,
            "operations": [],
            "repair_safety": {
                "candidate_mask_sha256": null, "actual_changed_mask_sha256": null,
                "changed_fraction": 0, "user_protected_regions_px": [], "user_overrides": []
            },
            "output_artifacts": {
                "master_rgb_tiff_sha256": hash_bytes(b"master"), "master_ir_tiff_sha256": null,
                "master_icc_profile": "sRGB", "preview_srgb_sha256": preview
            },
            "preview_path": format!("preview/{}", preview.hex())
        }), &[Attachment::from_bytes(SidecarDir::Preview, PREVIEW.to_vec())]);
    }

    fn append(&self, value: Value, attachments: &[Attachment]) {
        let record = LedgerRecord::from_json(&value.to_string()).expect("record");
        append(&self.root, record, attachments).expect("append");
    }

    fn append_geometry_revision(
        &self,
        item: &str,
        revision: u32,
        status: &str,
        review_state: &str,
    ) {
        let id = match revision {
            1 => format!("geometry_{item}"),
            value => format!("geometry_{item}_r{value}"),
        };
        let supersedes = match revision {
            1 => Value::Null,
            value => json!(match value {
                2 => format!("geometry_{item}"),
                other => format!("geometry_{item}_r{}", other - 1),
            }),
        };
        let capture = match status {
            "paired_auto" | "paired_confirmed" | "paired_blank" => {
                json!({"capture_id": "back", "sha256": hash_bytes(BACK)})
            }
            _ => Value::Null,
        };
        self.append(
            json!({
                "schema_version": "item_geometry.v1", "id": id, "revision": revision,
                "producer_version": "test/1", "logical_item_id": item, "item_kind": "print",
                "sequence_index": 1, "supersedes": supersedes, "review_state": review_state,
                "front_region": {
                    "capture": {"capture_id": "front", "sha256": hash_bytes(FRONT)},
                    "coordinate_space": "source_raw", "polygon_px": [[0,0],[100,0],[100,80],[0,80]],
                    "rotation_deg": 0, "source_to_canonical_3x3": [1,0,0,0,1,0,0,0,1],
                    "retained_border_intent": "tight_content", "output_dimensions_px": {"width":100,"height":80}
                },
                "back_association": {
                    "status": status, "capture": capture,
                    "polygon_px": null, "rotation_deg": null, "pair_confidence": null,
                    "flip_model_used": "sheet_horizontal", "candidate_alternatives": []
                }
            }),
            &[],
        );
    }

    fn append_render_revision(&self, item: &str, revision: u32, geometry_revision: u32) {
        let id = match revision {
            1 => format!("render_{item}"),
            value => format!("render_{item}_r{value}"),
        };
        let preview = hash_bytes(PREVIEW);
        self.append(
            json!({
                "schema_version": "render_repair.v1", "id": id, "revision": revision,
                "producer_version": "test/1", "logical_item_id": item,
                "immutable_original_ref": {
                    "capture_id": "front", "item_geometry_revision": geometry_revision,
                    "rgb_sha256": hash_bytes(FRONT), "ir_sha256": null
                },
                "working_space": "linear_srgb", "film_physics": null, "ir_registration": null,
                "operations": [],
                "repair_safety": {
                    "candidate_mask_sha256": null, "actual_changed_mask_sha256": null,
                    "changed_fraction": 0, "user_protected_regions_px": [], "user_overrides": []
                },
                "output_artifacts": {
                    "master_rgb_tiff_sha256": hash_bytes(b"master"), "master_ir_tiff_sha256": null,
                    "master_icc_profile": "sRGB", "preview_srgb_sha256": preview
                },
                "preview_path": format!("preview/{}", preview.hex())
            }),
            &[Attachment::from_bytes(
                SidecarDir::Preview,
                PREVIEW.to_vec(),
            )],
        );
    }

    fn assertion_with_evidence(&self, id: &str, field: &str, value: Value, evidence: Value) {
        self.append(
            json!({
                "schema_version": "assertion.v1", "id": id, "revision": 1,
                "producer_version": "test/1", "logical_item_id": "item",
                "subject": {"kind":"item"}, "field_name": field, "value": value,
                "state": "confirmed",
                "provenance": {"asserted_by":"user","model_id":null,"confidence":1},
                "evidence": evidence, "superseded_revision": null,
                "conflicts_with_assertion_ids": []
            }),
            &[],
        );
    }

    fn assertion(&self, field: &str, subject: Value, value: Value, state: &str, revision: u32) {
        let id = subject["subject_key"].as_str().unwrap_or(field);
        self.append(json!({
            "schema_version": "assertion.v1", "id": id, "revision": revision,
            "producer_version": "test/1", "logical_item_id": "item",
            "subject": subject, "field_name": field, "value": value, "state": state,
            "provenance": {"asserted_by":"user","model_id":null,"confidence":1},
            "evidence": null, "superseded_revision": revision.checked_sub(1).filter(|&value| value != 0),
            "conflicts_with_assertion_ids": []
        }), &[]);
    }

    fn person(&self, region: &str, person: &str, name: &str, bounds: [u32; 4], space: &str) {
        self.assertion(
            "person_identity",
            json!({"kind":"face_region","subject_key":region}),
            json!({
                "kind":"person","local_person_id":person,"display_name":name,"box_px":bounds,
                "coordinate_space":space,
            }),
            "confirmed",
            1,
        );
    }

    fn confirmed_date(&self, edtf: &str) {
        self.assertion(
            "exposure_date_edtf",
            json!({"kind":"item"}),
            json!({"kind":"date","edtf":edtf,"human_label":edtf}),
            "confirmed",
            1,
        );
    }

    fn confirmed_caption(&self, caption: &str, revision: u32) {
        self.assertion(
            "caption_text",
            json!({"kind":"item"}),
            json!({"kind":"text","text":caption}),
            "confirmed",
            revision,
        );
    }

    fn projection() -> FieldProjectionPolicy {
        FieldProjectionPolicy {
            edtf_display_anchor_used: None,
            person_tags_to_keywords: false,
            back_handling: BackHandling::ArchiveOnlyCaptionRef,
            tz_inference_rule: TzInferenceRule::FloatingLocalNone,
        }
    }

    fn request(destination: ExportDestination) -> ExportRequest {
        ExportRequest {
            logical_item_id: LogicalItemId::new("item").expect("item"),
            attempt_id: AttemptId::new("attempt_1").expect("attempt"),
            destination,
            side_selection: SideSelection::FrontPrimary,
            field_projection_policy: Self::projection(),
            producer_version: "export-test/1".parse().expect("producer"),
        }
    }

    fn assert_clean(&self) {
        let report = verify(&self.root, None).expect("verify");
        assert!(report.ok, "{report:?}");
        let mut paths = vec![self.root.join("archive")];
        while let Some(path) = paths.pop() {
            if path.is_dir() {
                paths.extend(
                    fs::read_dir(path)
                        .expect("directory")
                        .map(|entry| entry.expect("entry").path()),
                );
            } else {
                let bytes = fs::read(path).expect("archived file");
                for secret in [SECRET, UPLOAD_TOKEN] {
                    assert!(
                        !bytes
                            .windows(secret.len())
                            .any(|window| window == secret.as_bytes())
                    );
                }
            }
        }
    }
}

#[cfg(windows)]
fn set_readonly(path: &Path, readonly: bool) -> std::io::Result<()> {
    let mut permissions = fs::metadata(path)?.permissions();
    permissions.set_readonly(readonly);
    fs::set_permissions(path, permissions)
}

impl Drop for Fixture {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            let mut files = vec![self.root.clone()];
            while let Some(path) = files.pop() {
                if path.is_dir() {
                    if let Ok(list) = fs::read_dir(&path) {
                        files.extend(list.flatten().map(|entry| entry.path()));
                    }
                } else {
                    let _ = set_readonly(&path, false);
                }
            }
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn xmp_round_trip() {
    let fixture = Fixture::new();
    let item = json!({"kind":"item"});
    let caption = "  Ali & Deniz <1986>\r\nçok güzel \"Bodrum\"  ";
    let back = "1452 Elm St. > office & Annex";
    fixture.confirmed_caption(caption, 1);
    fixture.assertion(
        "back_address_text",
        item.clone(),
        json!({"kind":"text","text":back}),
        "confirmed",
        1,
    );
    fixture.assertion(
        "exposure_date_edtf",
        item.clone(),
        json!({"kind":"date","edtf":"1986-22?","human_label":"Summer 1986?"}),
        "confirmed",
        1,
    );
    fixture.assertion(
        "lab_processing_date_edtf",
        item.clone(),
        json!({"kind":"date","edtf":"1991-03-04","human_label":"Unreviewed lab date"}),
        "suggested",
        1,
    );
    fixture.assertion("depicted_place", item, json!({
        "kind": "place", "place_label": "Bodrum & Bay", "lat": 37.03445678909876,
        "lon": -27.43123456789012, "uncertainty_radius_m": 150, "iptc_hierarchy": ["Türkiye", "Bodrum"]
    }), "confirmed", 1);
    for (id, name, state, revision) in [
        ("region_one", "Ali & Deniz", "confirmed", 1),
        ("region_two", "Suggested Person", "suggested", 1),
        ("region_three", "Rejected Person", "suggested", 1),
        ("region_three", "Rejected Person", "rejected", 2),
    ] {
        fixture.assertion("person_identity", json!({"kind":"face_region","subject_key":id}), json!({
            "kind":"person","local_person_id":id,"display_name":name,"box_px":[20,10,40,30],"coordinate_space":"canonical_oriented"
        }), state, revision);
    }
    let directory = fixture.root.join("exported");
    let mut request = Fixture::request(ExportDestination::ArchivalFolder {
        directory: directory.clone(),
    });
    request.side_selection = SideSelection::BothSeparateAssets;
    request.field_projection_policy.person_tags_to_keywords = true;
    let report = export_item(&fixture.root, request.clone()).expect("export");
    assert_eq!(report.receipt.status, ReceiptStatus::Succeeded);
    assert_eq!(report.receipt.item_revision_refs.assertion_revs.len(), 5);
    let media = directory.join(report.receipt.remote_id.as_ref().expect("file id").as_str());
    assert_eq!(fs::read(&media).expect("copy"), PREVIEW);
    let sidecar = media.with_extension("xmp");
    let xml = fs::read_to_string(sidecar).expect("sidecar");
    assert!(xml.contains("Bodrum &amp; Bay") && xml.contains("stArea:unit=\"normalized\""));
    assert!(!xml.contains("CreateDate") && !xml.contains("DateTimeOriginal"));
    for excluded in ["1991-03-04", "Suggested Person", "Rejected Person"] {
        assert!(!xml.contains(excluded));
    }
    let parsed = parse_xmp(&xml).expect("parse");
    assert_eq!(parsed.edtf.expect("edtf").as_str(), "1986-22?");
    let gps = parsed.gps.expect("gps");
    assert_eq!(gps.lat.get(), 37.03445678909876);
    assert_eq!(gps.lon.get(), -27.43123456789012);
    assert_eq!(gps.location.as_str(), "Bodrum & Bay");
    assert_eq!(gps.city, Some(text("Bodrum")));
    assert_eq!(gps.country, Some(text("Türkiye")));
    assert_eq!(parsed.description.expect("caption").as_str(), caption);
    assert_eq!(parsed.back_transcription.expect("back").as_str(), back);
    assert_eq!(parsed.keywords, vec![text("Ali & Deniz")]);
    let dimensions = parsed.face_dimensions.expect("dimensions");
    assert_eq!((dimensions.width.get(), dimensions.height.get()), (100, 80));
    let [face] = parsed.face_regions.as_slice() else {
        panic!("single confirmed face");
    };
    assert_eq!(face.name.as_str(), "Ali & Deniz");
    assert_eq!(
        [
            face.x.get(),
            face.y.get(),
            face.width.get(),
            face.height.get()
        ],
        [0.3, 0.25, 0.2, 0.25]
    );
    let stem = media.file_stem().expect("stem").to_str().expect("name");
    let back_file = format!("{stem}_back.tiff");
    assert!(xml.contains(&back_file));
    assert_eq!(
        fs::read(directory.join(back_file)).expect("back image"),
        BACK
    );
    let back_xml =
        fs::read_to_string(directory.join(format!("{stem}_back.xmp"))).expect("back xmp");
    assert!(back_xml.contains(&format!("{stem}.png")));
    let back_data = parse_xmp(&back_xml).expect("back parse");
    assert!(back_data.description.is_none());
    assert_eq!(
        back_data.back_transcription.expect("literal").as_str(),
        back
    );
    assert_eq!(
        export_item(&fixture.root, request).expect("same attempt"),
        report
    );
    assert_eq!(
        list_receipts(&fixture.root, None).expect("receipts"),
        [report.receipt]
    );
    fixture.assert_clean();
}

#[test]
fn suggested_and_ambiguous_backs_are_never_exported_until_confirmed() {
    for (index, (status, review_state)) in [
        ("paired_auto", "suggested"),
        ("paired_blank", "suggested"),
        ("ambiguous", "suggested"),
    ]
    .into_iter()
    .enumerate()
    {
        let fixture = Fixture::new();
        fixture.append_geometry_revision("item", 2, status, review_state);
        fixture.append_render_revision("item", 2, 2);
        let directory = fixture.root.join("exported");
        for (case, (side_selection, back_handling)) in [
            (
                SideSelection::BothSeparateAssets,
                BackHandling::ArchiveOnlyCaptionRef,
            ),
            (
                SideSelection::BackSecondary,
                BackHandling::ArchiveOnlyCaptionRef,
            ),
            (
                SideSelection::FrontPrimary,
                BackHandling::SeparateLinkedAsset,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let mut request = Fixture::request(ExportDestination::ArchivalFolder {
                directory: directory.clone(),
            });
            request.attempt_id = format!("attempt_{index}_{case}").parse().expect("attempt");
            request.side_selection = side_selection;
            request.field_projection_policy.back_handling = back_handling;
            let error = export_item(&fixture.root, request).expect_err("unconfirmed back");
            assert_eq!(
                error.kind(),
                ExportErrorKind::UnconfirmedBackAssociation,
                "{status}/{review_state}/{side_selection:?}/{back_handling:?}"
            );
        }
        fixture.assert_clean();
    }
}

#[test]
fn legacy_self_paired_back_never_projects_and_never_leaks_metadata() {
    for (label, review_state, status) in [
        ("suggested", "suggested", "paired_auto"),
        ("confirmed", "confirmed", "paired_confirmed"),
    ] {
        let fixture = Fixture::with_back(BACK);
        fixture.seal_legacy_geometry("item", review_state, status);
        fixture.append_render_revision("item", 1, 1);
        if label == "confirmed" {
            fixture.confirmed_caption("Kept front caption", 1);
            fixture.assertion_with_evidence(
                "back_address_text",
                "back_address_text",
                json!({"kind":"text","text":"Leaked back address"}),
                evidence("back", "front"),
            );
            fixture.assertion_with_evidence(
                "exposure_date_edtf",
                "exposure_date_edtf",
                json!({"kind":"date","edtf":"1986-22","human_label":"Back-sourced date"}),
                evidence("back", "front"),
            );
        }
        let directory = fixture.root.join("exported");
        for (case, (side_selection, back_handling)) in [
            (
                SideSelection::BothSeparateAssets,
                BackHandling::ArchiveOnlyCaptionRef,
            ),
            (
                SideSelection::BackSecondary,
                BackHandling::ArchiveOnlyCaptionRef,
            ),
            (
                SideSelection::FrontPrimary,
                BackHandling::SeparateLinkedAsset,
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let mut request = Fixture::request(ExportDestination::ArchivalFolder {
                directory: directory.clone(),
            });
            request.attempt_id = format!("attempt_{label}_{case}").parse().expect("attempt");
            request.side_selection = side_selection;
            request.field_projection_policy.back_handling = back_handling;
            let error = export_item(&fixture.root, request).expect_err("self-pair invalid");
            assert!(
                matches!(error, ExportError::InvalidProjection),
                "{label}/{side_selection:?}/{back_handling:?}: {error:?}"
            );
        }
        if label == "confirmed" {
            let mut request = Fixture::request(ExportDestination::ArchivalFolder {
                directory: directory.clone(),
            });
            request.attempt_id = "attempt_front_only".parse().expect("attempt");
            request.side_selection = SideSelection::FrontPrimary;
            request.field_projection_policy.back_handling = BackHandling::ArchiveOnlyCaptionRef;
            let receipt = export_item(&fixture.root, request)
                .expect("front-only export")
                .receipt;
            let xml = fs::read_to_string(
                directory
                    .join(receipt.remote_id.expect("media").as_str())
                    .with_extension("xmp"),
            )
            .expect("xmp");
            let parsed = parse_xmp(&xml).expect("parse");
            assert_eq!(
                parsed.description.expect("caption").as_str(),
                "Kept front caption"
            );
            assert!(parsed.edtf.is_none());
            assert!(parsed.back_transcription.is_none());
            assert!(!xml.contains("Leaked back address"));
        }
        fixture.assert_clean();
    }
}

#[test]
fn unknown_side_reviewed_back_still_exports_cleanly() {
    let fixture = Fixture::with_sides(BACK, "front", "unknown");
    fixture.add_item(
        "item",
        1,
        BACK,
        Value::Null,
        None,
        [1, 0, 0, 0, 1, 0, 0, 0, 1],
    );
    fixture.assertion_with_evidence(
        "back_address_text",
        "back_address_text",
        json!({"kind":"text","text":"Unknown side address"}),
        evidence("back", "back"),
    );
    let directory = fixture.root.join("exported");
    let mut request = Fixture::request(ExportDestination::ArchivalFolder {
        directory: directory.clone(),
    });
    request.side_selection = SideSelection::BothSeparateAssets;
    let receipt = export_item(&fixture.root, request)
        .expect("unknown-side back export")
        .receipt;
    assert_eq!(receipt.status, ReceiptStatus::Succeeded);
    let asset = receipt.remote_id.expect("media");
    let xml =
        fs::read_to_string(directory.join(asset.as_str()).with_extension("xmp")).expect("xmp");
    let parsed = parse_xmp(&xml).expect("parse");
    assert_eq!(
        parsed
            .back_transcription
            .expect("back transcription")
            .as_str(),
        "Unknown side address"
    );
    assert_eq!(fs::read_dir(&directory).expect("artifacts").count(), 4);
    fixture.assert_clean();
}

#[test]
fn front_primary_archive_only_suppresses_unconfirmed_and_stale_back_metadata() {
    let fixture = Fixture::new();
    fixture.confirmed_caption("Kept caption", 1);
    fixture.assertion_with_evidence(
        "back_address_text",
        "back_address_text",
        json!({"kind":"text","text":"Leaked back"}),
        evidence("back", "back"),
    );
    fixture.assertion_with_evidence(
        "exposure_date_edtf",
        "exposure_date_edtf",
        json!({"kind":"date","edtf":"1986-22?","human_label":"Summer 1986?"}),
        evidence("back", "back"),
    );
    fixture.append_geometry_revision("item", 2, "paired_auto", "suggested");
    fixture.append_render_revision("item", 2, 2);
    let directory = fixture.root.join("exported");
    let request = Fixture::request(ExportDestination::ArchivalFolder {
        directory: directory.clone(),
    });
    let receipt = export_item(&fixture.root, request)
        .expect("front export")
        .receipt;
    let xml = fs::read_to_string(
        directory
            .join(receipt.remote_id.expect("media").as_str())
            .with_extension("xmp"),
    )
    .expect("xmp");
    let parsed = parse_xmp(&xml).expect("parse");
    assert_eq!(
        parsed.description.expect("caption").as_str(),
        "Kept caption"
    );
    assert!(parsed.edtf.is_none());
    assert!(parsed.back_transcription.is_none());
    fixture.assert_clean();

    let fixture = Fixture::new();
    fixture.confirmed_caption("Kept caption", 1);
    fixture.assertion_with_evidence(
        "back_address_text",
        "back_address_text",
        json!({"kind":"text","text":"Stale back"}),
        evidence("back", "front"),
    );
    fixture.assertion_with_evidence(
        "exposure_date_edtf",
        "exposure_date_edtf",
        json!({"kind":"date","edtf":"1986-22?","human_label":"Summer 1986?"}),
        evidence("back", "back"),
    );
    let directory = fixture.root.join("exported");
    let request = Fixture::request(ExportDestination::ArchivalFolder {
        directory: directory.clone(),
    });
    let receipt = export_item(&fixture.root, request)
        .expect("confirmed export")
        .receipt;
    let xml = fs::read_to_string(
        directory
            .join(receipt.remote_id.expect("media").as_str())
            .with_extension("xmp"),
    )
    .expect("xmp");
    let parsed = parse_xmp(&xml).expect("parse");
    assert_eq!(
        parsed.description.expect("caption").as_str(),
        "Kept caption"
    );
    assert_eq!(
        parsed.edtf.expect("confirmed back date").as_str(),
        "1986-22?"
    );
    assert!(parsed.back_transcription.is_none());
    fixture.assert_clean();
}

#[test]
fn confirming_after_render_still_requires_a_new_render() {
    let fixture = Fixture::new();
    fixture.append_geometry_revision("item", 2, "paired_auto", "suggested");
    fixture.append_render_revision("item", 2, 2);
    fixture.append_geometry_revision("item", 3, "paired_confirmed", "confirmed");
    let directory = fixture.root.join("exported");
    let mut request = Fixture::request(ExportDestination::ArchivalFolder {
        directory: directory.clone(),
    });
    request.side_selection = SideSelection::BothSeparateAssets;
    let missing = export_item(&fixture.root, request.clone()).expect_err("stale render");
    assert_eq!(missing.kind(), ExportErrorKind::MissingRender);
    fixture.append_render_revision("item", 3, 3);
    export_item(&fixture.root, request).expect("re-rendered export");
    fixture.assert_clean();
}

#[test]
fn settled_export_retry_replays_after_back_becomes_unconfirmed() {
    let fixture = Fixture::new();
    let directory = fixture.root.join("exported");
    let mut request = Fixture::request(ExportDestination::ArchivalFolder { directory });
    request.side_selection = SideSelection::BothSeparateAssets;
    let first = export_item(&fixture.root, request.clone()).expect("initial export");
    fixture.append_geometry_revision("item", 2, "paired_auto", "suggested");
    let replay = export_item(&fixture.root, request).expect("settled retry");
    assert_eq!(replay, first);
    fixture.assert_clean();
}

struct HttpRequest {
    line: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

fn read_request(socket: &TcpStream, secret_header: &str, credential: &str) -> HttpRequest {
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("timeout");
    let mut reader = BufReader::new(socket);
    let mut line = String::new();
    reader.read_line(&mut line).expect("request line");
    let mut headers = BTreeMap::new();
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).expect("header");
        if header == "\r\n" {
            break;
        }
        let (key, value) = header.split_once(':').expect("header structure");
        headers.insert(key.to_ascii_lowercase(), value.trim().to_owned());
    }
    let mut body = vec![0; headers["content-length"].parse().expect("content length")];
    reader.read_exact(&mut body).expect("body");
    assert!(
        headers
            .get(secret_header)
            .is_some_and(|header| header == credential)
    );
    HttpRequest {
        line,
        headers,
        body,
    }
}

fn accept(listener: &TcpListener) -> TcpStream {
    let start = Instant::now();
    loop {
        match listener.accept() {
            Ok((socket, _)) => {
                socket.set_nonblocking(false).expect("blocking connection");
                return socket;
            }
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock
                    && start.elapsed() < Duration::from_secs(15) =>
            {
                thread::sleep(Duration::from_millis(5));
            }
            Err(error) => panic!("missing HTTP request: {error}"),
        }
    }
}

fn reply(mut socket: TcpStream, status: u16, body: &str) {
    let response = format!(
        "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    socket.write_all(response.as_bytes()).expect("response");
}

fn listened() -> (TcpListener, HttpEndpoint) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("listen");
    listener.set_nonblocking(true).expect("nonblocking");
    let endpoint = format!("http://{}", listener.local_addr().expect("address"))
        .parse()
        .expect("endpoint");
    (listener, endpoint)
}

fn form_field<'a>(body: &'a str, field: &str) -> &'a str {
    body.split_once(&format!("name=\"{field}\"\r\n\r\n"))
        .expect("multipart field")
        .1
        .split_once("\r\n")
        .expect("multipart value")
        .0
}

#[derive(Clone, Copy)]
enum Remote {
    Immich,
    Google,
}

impl Remote {
    fn destination(self, endpoint: HttpEndpoint) -> ExportDestination {
        let token = ApiToken::new(SECRET).expect("token");
        match self {
            Self::Immich => ExportDestination::Immich {
                endpoint,
                target_id: text("library"),
                api_key: token,
            },
            Self::Google => ExportDestination::GooglePhotos {
                endpoint,
                target_id: text("album"),
                token,
            },
        }
    }

    fn read(self, socket: &TcpStream) -> HttpRequest {
        match self {
            Self::Immich => read_request(socket, "x-api-key", SECRET),
            Self::Google => read_request(socket, "authorization", &format!("Bearer {SECRET}")),
        }
    }

    fn listen_for_lost_ack(self, listener: TcpListener, present: bool) -> usize {
        let upload = accept(&listener);
        let original = self.read(&upload);
        let mut upload_count = 1;
        let (identity, query, success) = match self {
            Self::Immich => {
                assert!(original.line.starts_with("POST /api/assets "));
                let body = String::from_utf8_lossy(&original.body);
                let attempt = form_field(&body, "deviceAssetId");
                assert_eq!(attempt, "attempt_1");
                assert!(
                    original
                        .body
                        .windows(PREVIEW.len())
                        .any(|window| window == PREVIEW)
                );
                let device = form_field(&body, "deviceId");
                drop(upload);
                (
                    json!({"id": "remote_1", "deviceAssetId": attempt, "deviceId": device}),
                    format!("GET /api/assets?deviceAssetId=attempt_1&deviceId={device} "),
                    json!({"id": "remote_1"}),
                )
            }
            Self::Google => {
                assert!(original.line.starts_with("POST /v1/uploads "));
                assert_eq!(original.body, PREVIEW);
                reply(upload, 200, UPLOAD_TOKEN);
                let create = accept(&listener);
                let request = self.read(&create);
                assert!(request.line.starts_with("POST /v1/mediaItems:batchCreate "));
                assert_eq!(request.headers["x-platenpus-client-id"], "attempt_1");
                let payload: Value = serde_json::from_slice(&request.body).expect("create body");
                let simple = &payload["newMediaItems"][0]["simpleMediaItem"];
                assert_eq!(simple["uploadToken"], UPLOAD_TOKEN);
                assert_eq!(payload["albumId"], "album");
                drop(create);
                (
                    json!({"id": "remote_1", "filename": simple["fileName"]}),
                    "GET /v1/mediaItems?pageSize=100&client_id=attempt_1 ".to_owned(),
                    json!({"newMediaItemResults":[{"status":{"code":0},"mediaItem":{"id":"remote_1"}}]}),
                )
            }
        };
        let list = accept(&listener);
        let request = self.read(&list);
        assert_eq!(request.line, format!("{query}HTTP/1.1\r\n"));
        let assets = if present { vec![identity] } else { Vec::new() };
        let list_result = match self {
            Self::Immich => json!(assets),
            Self::Google => json!({"mediaItems": assets}),
        };
        reply(list, 200, &list_result.to_string());
        if !present {
            let retry = accept(&listener);
            let request = self.read(&retry);
            assert_eq!(original.line, request.line);
            assert_eq!(original.body, request.body);
            upload_count += 1;
            match self {
                Self::Immich => reply(retry, 201, &success.to_string()),
                Self::Google => {
                    reply(retry, 200, UPLOAD_TOKEN);
                    let create = accept(&listener);
                    assert!(
                        self.read(&create)
                            .line
                            .starts_with("POST /v1/mediaItems:batchCreate ")
                    );
                    reply(create, 200, &success.to_string());
                }
            }
        }
        upload_count
    }
}

#[test]
fn lost_ack_idempotent() {
    for (remote, present) in [
        (Remote::Immich, true),
        (Remote::Immich, false),
        (Remote::Google, true),
        (Remote::Google, false),
    ] {
        let fixture = Fixture::new();
        let (listener, endpoint) = listened();
        let worker = thread::spawn(move || remote.listen_for_lost_ack(listener, present));
        let request = Fixture::request(remote.destination(endpoint));
        assert!(!format!("{request:?}").contains(SECRET));

        let first = export_item(&fixture.root, request.clone()).expect("retain lost ack");
        assert_eq!(first.receipt.status, ReceiptStatus::UncertainLostAck);
        let retained = first
            .receipt
            .retained_payload_path
            .as_ref()
            .expect("spooled");
        assert!(
            fs::metadata(fixture.root.join("archive").join(retained.as_str()))
                .expect("payload")
                .len()
                > 0
        );
        assert_eq!(first.receipt.field_outcomes.len(), 9);
        fixture.assert_clean();

        let (different_listener, different_endpoint) = listened();
        let different_request = Fixture::request(remote.destination(different_endpoint));
        assert_eq!(
            export_item(&fixture.root, different_request.clone())
                .expect_err("backend changed while pending")
                .kind(),
            ExportErrorKind::DestinationConflict,
        );

        let retry = export_item(&fixture.root, request.clone()).expect("retry");
        assert_eq!(
            retry.receipt.status,
            if present {
                ReceiptStatus::Reconciled
            } else {
                ReceiptStatus::Succeeded
            }
        );
        assert_eq!(retry.receipt.remote_id, Some(text("remote_1")));
        assert_eq!(
            retry.receipt.revision.get(),
            first.receipt.revision.get()
                + if matches!(remote, Remote::Immich) {
                    2
                } else {
                    1
                }
        );
        assert_eq!(retry.receipt.payload_sha256, first.receipt.payload_sha256);
        assert_eq!(
            retry.receipt.retained_payload_path,
            first.receipt.retained_payload_path
        );
        assert_eq!(worker.join().expect("mock"), if present { 1 } else { 2 });
        assert_eq!(
            export_item(&fixture.root, request).expect("settled attempt"),
            retry
        );
        assert_eq!(
            export_item(&fixture.root, different_request)
                .expect_err("backend changed after settlement")
                .kind(),
            ExportErrorKind::DestinationConflict,
        );
        assert_eq!(
            different_listener
                .accept()
                .expect_err("no alternate backend request")
                .kind(),
            std::io::ErrorKind::WouldBlock
        );
        fixture.assert_clean();
    }
}

#[test]
fn field_accounting() {
    use FieldOutcome::*;
    let metadata = XmpMetadata {
        edtf: Some(platenpus_contracts::EdtfDate::parse("1986-22").expect("date")),
        gps: Some(platenpus_export::Gps {
            lat: 1.0_f64.try_into().expect("latitude"),
            lon: 3.0_f64.try_into().expect("longitude"),
            location: text("Place"),
            city: None,
            country: None,
        }),
        description: Some("caption".parse().expect("caption")),
        keywords: vec![text("Person")],
        face_regions: vec![platenpus_export::FaceRegion {
            name: text("Person"),
            local_person_id: Some("person".parse().expect("person id")),
            x: 0.4_f64.try_into().expect("x"),
            y: 0.4_f64.try_into().expect("y"),
            width: 0.2_f64.try_into().expect("width"),
            height: 0.2_f64.try_into().expect("height"),
        }],
        ..XmpMetadata::default()
    };
    let mut policy = Fixture::projection();
    policy.person_tags_to_keywords = true;
    let v = VisibleSearchable;
    let cases = [
        (
            DestinationKind::ArchivalFolder,
            [v, Recoverable, v, v, Unsupported, v, v, v, v],
        ),
        (
            DestinationKind::GooglePhotos,
            [
                Accepted,
                Unobservable,
                Dropped,
                Accepted,
                Unsupported,
                Unsupported,
                Normalized,
                Accepted,
                Unsupported,
            ],
        ),
        (
            DestinationKind::Immich,
            [
                Accepted,
                Unobservable,
                Accepted,
                Accepted,
                Unsupported,
                Unsupported,
                Accepted,
                Accepted,
                Accepted,
            ],
        ),
        (
            DestinationKind::ApplePhotos,
            [
                Accepted,
                Unobservable,
                Accepted,
                Normalized,
                Unsupported,
                Accepted,
                Accepted,
                Accepted,
                Unsupported,
            ],
        ),
    ];
    for (kind, expected) in cases {
        let fields = platenpus_export::accounting::FIELD_TARGETS
            .into_iter()
            .zip(expected)
            .collect();
        assert_eq!(
            field_outcomes_for(kind, &metadata, &policy, SideSelection::FrontPrimary),
            fields
        );
        let empty = field_outcomes_for(
            kind,
            &XmpMetadata::default(),
            &policy,
            SideSelection::BackSecondary,
        );
        assert_eq!(empty.len(), 9);
        assert_eq!(empty[&FieldTarget::Date], Unobservable);
        assert_eq!(empty[&FieldTarget::Description], Unobservable);
        assert_eq!(empty[&FieldTarget::Orientation], Unobservable);
    }
    for (date, anchor, expected) in [
        ("1986-07-01", None, Normalized),
        ("1986-07", None, Unobservable),
        ("1986-22?", None, Unobservable),
        ("1986-22?", Some("1986-07-01"), Normalized),
    ] {
        let mut metadata = metadata.clone();
        metadata.edtf = Some(EdtfDate::parse(date).expect("date"));
        policy.edtf_display_anchor_used = anchor.map(|date| EdtfDate::parse(date).expect("anchor"));
        for (kind, date_outcome) in [
            (DestinationKind::Immich, expected),
            (DestinationKind::GooglePhotos, Unobservable),
        ] {
            let fields = field_outcomes_for(kind, &metadata, &policy, SideSelection::FrontPrimary);
            assert_eq!(fields[&FieldTarget::Date], date_outcome);
        }
    }
    let fixture = Fixture::new();
    let (_, endpoint) = listened();
    let mut request = Fixture::request(Remote::Immich.destination(endpoint));
    request.attempt_id = SECRET.parse().expect("id");
    let error = export_item(&fixture.root, request).expect_err("secret in intent");
    assert_eq!(error.kind(), ExportErrorKind::InvalidCredential);
    assert!(!format!("{error:?} {error}").contains(SECRET));
    assert!(
        list_receipts(&fixture.root, None)
            .expect("receipts")
            .is_empty()
    );
    fixture.assert_clean();
}

#[test]
fn google_appendonly_denied_lookup_keeps_the_attempt_pending() {
    let fixture = Fixture::new();
    let (listener, endpoint) = listened();
    let worker = thread::spawn(move || {
        let upload = accept(&listener);
        assert!(
            Remote::Google
                .read(&upload)
                .line
                .starts_with("POST /v1/uploads ")
        );
        reply(upload, 200, UPLOAD_TOKEN);
        let create = accept(&listener);
        assert!(
            Remote::Google
                .read(&create)
                .line
                .starts_with("POST /v1/mediaItems:batchCreate ")
        );
        drop(create);
        let lookup = accept(&listener);
        assert!(
            Remote::Google
                .read(&lookup)
                .line
                .starts_with("GET /v1/mediaItems?")
        );
        reply(lookup, 403, &format!("insufficient scope {SECRET}"));
    });
    let request = Fixture::request(Remote::Google.destination(endpoint));
    let first = export_item(&fixture.root, request.clone()).expect("lost ack");
    assert_eq!(first.receipt.status, ReceiptStatus::UncertainLostAck);
    let denied = export_item(&fixture.root, request).expect_err("read authorization is separate");
    assert_eq!(denied.kind(), ExportErrorKind::ReconciliationUnavailable);
    assert!(!format!("{denied:?} {denied}").contains(SECRET));
    assert_eq!(
        list_receipts(&fixture.root, None).expect("heads"),
        [first.receipt]
    );
    worker.join().expect("mock");
    fixture.assert_clean();
}

fn receive_immich(listener: &TcpListener, prefix: &str) -> (TcpStream, HttpRequest) {
    let socket = accept(listener);
    let request = Remote::Immich.read(&socket);
    assert!(request.line.starts_with(prefix), "{}", request.line);
    (socket, request)
}

fn create_person(listener: &TcpListener, remote: &str) -> String {
    let (people, _) = receive_immich(listener, "GET /api/people?page=1 ");
    reply(people, 200, r#"{"people":[],"hasNextPage":false}"#);
    let (person, request) = receive_immich(listener, "POST /api/people ");
    let value: Value = serde_json::from_slice(&request.body).expect("person");
    let marker = value["name"].as_str().expect("binding marker").to_owned();
    assert!(marker.starts_with("platenpus-"));
    reply(person, 201, &json!({"id": remote}).to_string());
    let (rename, request) = receive_immich(listener, &format!("PUT /api/people/{remote} "));
    assert_eq!(
        serde_json::from_slice::<Value>(&request.body).expect("display name"),
        json!({"name":"Ali"})
    );
    reply(rename, 200, "{}");
    marker
}

#[test]
fn immich_reconciles_face_assignment_using_one_import_path() {
    let fixture = Fixture::new();
    fixture.confirmed_caption("One caption", 1);
    fixture.person(
        "region",
        "person",
        "Ali",
        [20, 10, 40, 30],
        "canonical_oriented",
    );
    let (listener, endpoint) = listened();
    let worker = thread::spawn(move || {
        let (upload, request) = receive_immich(&listener, "POST /api/assets ");
        let body = String::from_utf8_lossy(&request.body);
        assert!(!body.contains("xmp") && !body.contains("Ali"));
        reply(upload, 201, r#"{"id":"remote_1"}"#);
        let patch_caption = || {
            let (metadata, request) = receive_immich(&listener, "PUT /api/assets/remote_1 ");
            let data: Value = serde_json::from_slice(&request.body).expect("metadata");
            assert_eq!(data, json!({"description":"One caption"}));
            reply(metadata, 200, "{}");
        };
        patch_caption();
        let (faces, _) = receive_immich(&listener, "GET /api/faces?id=remote_1 ");
        reply(faces, 200, "[]");
        create_person(&listener, "person_1");
        let (face, request) = receive_immich(&listener, "POST /api/faces ");
        let data: Value = serde_json::from_slice(&request.body).expect("face");
        assert_eq!(
            data,
            json!({
                "assetId":"remote_1", "personId":"person_1", "imageWidth":100,"imageHeight":80,
                "x":20,"y":10,"width":20,"height":20,
            })
        );
        drop(face);
        patch_caption();
        let (faces, _) = receive_immich(&listener, "GET /api/faces?id=remote_1 ");
        reply(
            faces,
            200,
            &json!([{
                "person":{"id":"person_1"},"boundingBoxX1":20,"boundingBoxY1":10,
                "boundingBoxX2":40,"boundingBoxY2":30,
            }])
            .to_string(),
        );
        let (person, _) = receive_immich(&listener, "GET /api/people/person_1 ");
        reply(person, 200, r#"{"id":"person_1","name":"Ali"}"#);
    });
    let request = Fixture::request(Remote::Immich.destination(endpoint));
    let pending = export_item(&fixture.root, request.clone()).expect("face response lost");
    assert_eq!(pending.receipt.status, ReceiptStatus::UncertainLostAck);
    assert_eq!(pending.receipt.remote_id, Some(text("remote_1")));
    let completed = export_item(&fixture.root, request).expect("read back the assigned face");
    assert_eq!(completed.receipt.status, ReceiptStatus::Reconciled);
    assert_eq!(
        completed.receipt.field_outcomes[&FieldTarget::MwgFaces],
        FieldOutcome::Accepted
    );
    assert_eq!(
        completed.receipt.field_outcomes[&FieldTarget::Caption],
        FieldOutcome::Accepted
    );
    worker.join().expect("mock");
    fixture.assert_clean();
}

#[test]
fn immich_binds_people_with_the_same_display_name_to_distinct_local_ids() {
    let fixture = Fixture::new();
    fixture.person(
        "region_1",
        "local_1",
        "Ali",
        [10, 10, 20, 20],
        "canonical_oriented",
    );
    fixture.person(
        "region_2",
        "local_2",
        "Ali",
        [60, 10, 70, 20],
        "canonical_oriented",
    );
    let (listener, endpoint) = listened();
    let worker = thread::spawn(move || {
        let (upload, _) = receive_immich(&listener, "POST /api/assets ");
        reply(upload, 201, r#"{"id":"remote_1"}"#);
        let (faces, _) = receive_immich(&listener, "GET /api/faces?id=remote_1 ");
        reply(faces, 200, "[]");
        let mut markers = Vec::new();
        for (person, x) in [("person_1", 10), ("person_2", 60)] {
            markers.push(create_person(&listener, person));
            let (face, request) = receive_immich(&listener, "POST /api/faces ");
            let data: Value = serde_json::from_slice(&request.body).expect("face");
            assert_eq!(data["personId"], person);
            assert_eq!(data["x"], x);
            reply(face, 201, "{}");
        }
        assert_ne!(markers[0], markers[1]);
    });
    let request = Fixture::request(Remote::Immich.destination(endpoint));
    let completed = export_item(&fixture.root, request).expect("import both people");
    assert_eq!(completed.receipt.status, ReceiptStatus::Succeeded);
    worker.join().expect("mock");
    assert_eq!(
        fs::read_dir(fixture.root.join(".immich-people"))
            .expect("bindings")
            .count(),
        2
    );
    fixture.assert_clean();
}

#[test]
fn edtf_display_anchor_used() {
    let fixture = Fixture::new();
    fixture.confirmed_date("1986-22?");
    let anchor = EdtfDate::parse("1986-07-01").expect("display anchor");
    let directory = fixture.root.join("exported");
    let mut folder = Fixture::request(ExportDestination::ArchivalFolder {
        directory: directory.clone(),
    });
    folder.field_projection_policy.edtf_display_anchor_used = Some(anchor.clone());
    let receipt = export_item(&fixture.root, folder)
        .expect("folder export")
        .receipt;
    assert_eq!(
        receipt.field_outcomes[&FieldTarget::Date],
        FieldOutcome::Normalized
    );
    let xml = fs::read_to_string(
        directory
            .join(receipt.remote_id.expect("exported media").as_str())
            .with_extension("xmp"),
    )
    .expect("XMP");
    assert!(xml.contains("<xmp:CreateDate>1986-07-01</xmp:CreateDate>"));
    assert!(xml.contains("<exif:DateTimeOriginal>1986-07-01</exif:DateTimeOriginal>"));
    assert_eq!(
        parse_xmp(&xml)
            .expect("parse")
            .edtf
            .expect("original EDTF")
            .as_str(),
        "1986-22?"
    );

    let (listener, endpoint) = listened();
    let worker = thread::spawn(move || {
        let (upload, _) = receive_immich(&listener, "POST /api/assets ");
        reply(upload, 201, r#"{"id":"remote_1"}"#);
        for status in [503, 200] {
            let (metadata, request) = receive_immich(&listener, "PUT /api/assets/remote_1 ");
            let data: Value = serde_json::from_slice(&request.body).expect("metadata");
            assert_eq!(data, json!({"dateTimeOriginal":"1986-07-01"}));
            reply(metadata, status, "{}");
        }
    });
    let mut request = Fixture::request(Remote::Immich.destination(endpoint));
    request.field_projection_policy.edtf_display_anchor_used = Some(anchor);
    assert_eq!(
        export_item(&fixture.root, request.clone())
            .expect_err("metadata rejected")
            .kind(),
        ExportErrorKind::Rejected,
    );
    let [checkpoint] = list_receipts(&fixture.root, None)
        .expect("receipts")
        .into_iter()
        .filter(|receipt| receipt.destination.kind == DestinationKind::Immich)
        .collect::<Vec<_>>()
        .try_into()
        .expect("Immich checkpoint");
    assert_eq!(checkpoint.status, ReceiptStatus::Submitted);
    assert_eq!(checkpoint.remote_id, Some(text("remote_1")));
    let finished = export_item(&fixture.root, request)
        .expect("resume known asset")
        .receipt;
    assert_eq!(finished.status, ReceiptStatus::Reconciled);
    assert_eq!(
        finished.field_outcomes[&FieldTarget::Date],
        FieldOutcome::Normalized
    );
    worker.join().expect("mock");
    fixture.assert_clean();
}

#[test]
fn definitive_upload_failures_are_recorded() {
    for (remote, http_status, expected) in [
        (Remote::Immich, 400, ReceiptStatus::FailedTerminal),
        (Remote::Google, 503, ReceiptStatus::FailedRetryable),
    ] {
        let fixture = Fixture::new();
        let (listener, endpoint) = listened();
        let worker = thread::spawn(move || {
            let upload = accept(&listener);
            assert!(remote.read(&upload).line.starts_with("POST "));
            reply(upload, http_status, SECRET);
            if expected == ReceiptStatus::FailedRetryable {
                let retry = accept(&listener);
                assert!(remote.read(&retry).line.starts_with("POST /v1/uploads "));
                reply(retry, 200, UPLOAD_TOKEN);
                let create = accept(&listener);
                assert!(
                    remote
                        .read(&create)
                        .line
                        .starts_with("POST /v1/mediaItems:batchCreate ")
                );
                reply(
                    create,
                    200,
                    r#"{"newMediaItemResults":[{"status":{"code":0},"mediaItem":{"id":"remote_1"}}]}"#,
                );
            }
        });
        let request = Fixture::request(remote.destination(endpoint));
        let error = export_item(&fixture.root, request.clone()).expect_err("upload rejected");
        assert!(
            matches!(error, platenpus_export::ExportError::Rejected(status) if status == http_status)
        );
        let receipts = list_receipts(&fixture.root, None).expect("receipts");
        assert_eq!(receipts[0].status, expected);
        assert_eq!(receipts[0].remote_id, None);
        match expected {
            ReceiptStatus::FailedRetryable => assert_eq!(
                export_item(&fixture.root, request)
                    .expect("retry")
                    .receipt
                    .status,
                ReceiptStatus::Succeeded,
            ),
            _ => assert_eq!(
                export_item(&fixture.root, request)
                    .expect_err("terminal attempt")
                    .kind(),
                ExportErrorKind::AttemptConflict,
            ),
        }
        worker.join().expect("mock");
        fixture.assert_clean();
    }
}

#[test]
fn apple_requires_a_bridge_and_refuses_multipage_backs() {
    let fixture = Fixture::new();
    let mut request = Fixture::request(ExportDestination::ApplePhotos {
        bridge: fixture.root.join("missing-photokit-bridge"),
        target_id: text("photos_library"),
    });
    let error = export_item(&fixture.root, request.clone()).expect_err("bridge unavailable");
    assert_eq!(error.kind(), ExportErrorKind::BackendUnavailable);
    request.field_projection_policy.back_handling = BackHandling::MultiPageTiffOnly;
    let error = export_item(&fixture.root, request)
        .expect_err("back cannot become a resource of the front");
    assert_eq!(error.kind(), ExportErrorKind::InvalidProjection);
    assert!(
        list_receipts(&fixture.root, None)
            .expect("receipts")
            .is_empty()
    );
    fixture.assert_clean();
}

#[test]
fn back_secondary_and_both_separate_assets_crop_their_own_region() {
    let red = image::Rgb([230, 40, 20]);
    let blue = image::Rgb([20, 40, 230]);
    let scan = image::RgbImage::from_fn(16, 8, |x, _| if x < 8 { red } else { blue });
    let back = platenpus_fixtures::encode_png(&scan);
    let fixture = Fixture::with_back(&back);
    let matrix = [1, 0, 0, 0, 1, 0, 0, 0, 1];
    fixture.add_item(
        "item",
        1,
        &back,
        json!([[0, 1], [8, 1], [8, 7], [0, 7]]),
        None,
        matrix,
    );
    fixture.add_item(
        "second",
        2,
        &back,
        json!([[8, 1], [16, 1], [16, 7], [8, 7]]),
        Some(90.0),
        matrix,
    );
    let directory = fixture.root.join("exported");
    let mut request = Fixture::request(ExportDestination::ArchivalFolder {
        directory: directory.clone(),
    });
    for (item, sides, dimensions, color) in [
        ("item", SideSelection::BothSeparateAssets, (8, 6), red),
        ("second", SideSelection::BackSecondary, (6, 8), blue),
    ] {
        request.logical_item_id = item.parse().expect("item");
        request.side_selection = sides;
        let receipt = export_item(&fixture.root, request.clone())
            .expect("crop")
            .receipt;
        let asset = receipt.remote_id.expect("exported asset");
        let path = back_path(&directory, asset.as_str(), sides);
        let pixels = image::open(&path).expect("back image").into_rgb8();
        assert_eq!(pixels.dimensions(), dimensions);
        assert!(pixels.pixels().all(|pixel| *pixel == color));
        let xml = fs::read_to_string(path.with_extension("xmp")).expect("back sidecar");
        assert!(!xml.contains("tiff:Orientation"));
        if sides == SideSelection::BackSecondary {
            assert_eq!(
                receipt.field_outcomes[&FieldTarget::Orientation],
                FieldOutcome::Unobservable
            );
            assert!(!xml.contains("RelatedAsset"));
        } else {
            assert_eq!(
                receipt.field_outcomes[&FieldTarget::Orientation],
                FieldOutcome::VisibleSearchable
            );
            assert!(xml.contains(asset.as_str()));
        }
    }
    assert_eq!(fs::read_dir(directory).expect("six artifacts").count(), 6);
    fixture.assert_clean();
}

#[test]
fn back_projection_masks_outside_nonrectangular_polygon_and_keeps_tilted_interior() {
    let color = image::Rgb([180, 120, 60]);
    let scan = image::RgbImage::from_pixel(32, 32, color);
    let back = platenpus_fixtures::encode_png(&scan);
    let fixture = Fixture::with_back(&back);
    fixture.add_item(
        "item",
        1,
        &back,
        json!([[16, 4], [28, 16], [16, 28], [4, 16]]),
        None,
        [1, 0, 0, 0, 1, 0, 0, 0, 1],
    );
    let directory = fixture.root.join("exported");
    let mut request = Fixture::request(ExportDestination::ArchivalFolder {
        directory: directory.clone(),
    });
    request.side_selection = SideSelection::BothSeparateAssets;
    let receipt = export_item(&fixture.root, request)
        .expect("diamond back")
        .receipt;
    let asset = receipt.remote_id.expect("exported asset");
    let path = back_path(
        &directory,
        asset.as_str(),
        SideSelection::BothSeparateAssets,
    );
    let pixels = image::open(&path).expect("back image").into_rgb8();
    assert_eq!(pixels.dimensions(), (24, 24));
    for corner in [(0, 0), (23, 0), (0, 23), (23, 23)] {
        assert_eq!(*pixels.get_pixel(corner.0, corner.1), image::Rgb([0, 0, 0]));
    }
    assert_eq!(*pixels.get_pixel(12, 12), color);
    fixture.assert_clean();
}

fn back_path(directory: &Path, file: &str, sides: SideSelection) -> PathBuf {
    if sides == SideSelection::BackSecondary {
        return directory.join(file);
    }
    let stem = Path::new(file)
        .file_stem()
        .and_then(|name| name.to_str())
        .expect("stem");
    directory.join(format!("{stem}_back.png"))
}

#[test]
fn source_raw_faces_use_the_geometry_affine_transform() {
    let fixture = Fixture::with_back(BACK);
    fixture.add_item(
        "item",
        1,
        BACK,
        Value::Null,
        None,
        [0, -2, 100, 1, 1, 5, 0, 0, 1],
    );
    fixture.person("region", "person", "Ali", [5, 10, 15, 20], "source_raw");
    let directory = fixture.root.join("exported");
    let request = Fixture::request(ExportDestination::ArchivalFolder {
        directory: directory.clone(),
    });
    let receipt = export_item(&fixture.root, request)
        .expect("export affine face")
        .receipt;
    let xml = fs::read_to_string(
        directory
            .join(receipt.remote_id.expect("media").as_str())
            .with_extension("xmp"),
    )
    .expect("XMP");
    let metadata = parse_xmp(&xml).expect("face region");
    let face = &metadata.face_regions[0];
    assert_eq!(
        [
            face.x.get(),
            face.y.get(),
            face.width.get(),
            face.height.get()
        ],
        [0.7, 0.375, 0.2, 0.25]
    );
}

#[test]
fn attempt_conflict_rejects_changed_projection_and_attempt_id() {
    let fixture = Fixture::new();
    let request = Fixture::request(ExportDestination::ArchivalFolder {
        directory: fixture.root.join("exported"),
    });
    let first = export_item(&fixture.root, request.clone()).expect("initial export");
    let mut changed = request.clone();
    changed.field_projection_policy.person_tags_to_keywords = true;
    let mut new_attempt = request;
    new_attempt.attempt_id = "attempt_2".parse().expect("attempt");
    for conflict in [changed, new_attempt] {
        assert_eq!(
            export_item(&fixture.root, conflict)
                .expect_err("attempt conflict")
                .kind(),
            ExportErrorKind::AttemptConflict,
        );
    }
    assert_eq!(
        list_receipts(&fixture.root, None).expect("original receipt"),
        [first.receipt]
    );
}

#[test]
fn xmp_parses_single_quotes_and_rejects_malformed_xml() {
    let metadata = XmpMetadata {
        face_regions: vec![platenpus_export::FaceRegion {
            name: text("Ali's region"),
            local_person_id: None,
            x: 0.4_f64.try_into().expect("x"),
            y: 0.4_f64.try_into().expect("y"),
            width: 0.2_f64.try_into().expect("width"),
            height: 0.2_f64.try_into().expect("height"),
        }],
        face_dimensions: Some(
            platenpus_contracts::OutputDimensions::new(100, 80).expect("dimensions"),
        ),
        ..XmpMetadata::default()
    };
    let xml = platenpus_export::render_xmp(&metadata)
        .expect("XMP")
        .replace('"', "'");
    assert_eq!(parse_xmp(&xml).expect("single quotes"), metadata);
    let quoted = xml.replace("rdf:about=''", "rdf:about = 'value with > and spaces'");
    assert_eq!(parse_xmp(&quoted).expect("quoted delimiter"), metadata);
    for malformed in [
        xml.replace("stDim:w='100'", "stDim:w='100\""),
        xml.replace("stDim:w='100'", "stDim:w=100"),
        xml.replace("stDim:w='100'", "stDim:w='100' stDim:w='100'"),
        xml.replace("Ali&apos;s region", "Ali&bogus;s region"),
        xml.replace("</rdf:RDF>", ""),
        format!("{xml}<extra/>"),
        format!("garbage{xml}"),
    ] {
        assert_eq!(
            parse_xmp(&malformed).expect_err("malformed XML").kind(),
            ExportErrorKind::InvalidXmp
        );
    }
}

#[test]
fn apple_bridge_submits_and_reconciles_separate_linked_assets() {
    let helper = platenpus_fixtures::built_binary("virtual-apple");
    for (library_id, lost_ack) in [("library", false), ("lost_ack", true)] {
        let fixture = Fixture::new();
        let executable = fixture
            .root
            .join(helper.file_name().expect("bridge executable"));
        fs::copy(&helper, &executable).expect("install mock bridge");
        let mut request = Fixture::request(ExportDestination::ApplePhotos {
            bridge: executable.clone(),
            target_id: text(library_id),
        });
        request.side_selection = SideSelection::BothSeparateAssets;
        request.field_projection_policy.back_handling = BackHandling::SeparateLinkedAsset;
        let first = export_item(&fixture.root, request.clone()).expect("submit");
        assert_eq!(
            first.receipt.status,
            if lost_ack {
                ReceiptStatus::UncertainLostAck
            } else {
                ReceiptStatus::Succeeded
            },
        );
        let state = executable.with_extension("submission.json");
        let body: Value =
            serde_json::from_slice(&fs::read(state).expect("accepted bridge request"))
                .expect("bridge request");
        let assets = body["assets"].as_array().expect("assets");
        assert_eq!(assets.len(), 2);
        assert_eq!(assets[0]["side"], "front");
        assert_eq!(assets[1]["side"], "back");
        assert_eq!(assets[0]["related_asset_id"], assets[1]["id"]);
        assert_eq!(assets[1]["related_asset_id"], assets[0]["id"]);
        assert_eq!(body["payload"]["front"]["bytes"], json!(PREVIEW));
        assert_eq!(body["payload"]["back"]["bytes"], json!(BACK));
        assert_eq!(assets[0]["orientation"], 1);
        assert!(assets[1]["orientation"].is_null());
        for asset in assets {
            assert_eq!(asset["resource_type"], "photo");
        }
        let settled = export_item(&fixture.root, request.clone()).expect("reconcile");
        assert_eq!(
            settled.receipt.status,
            if lost_ack {
                ReceiptStatus::Reconciled
            } else {
                ReceiptStatus::Succeeded
            },
        );
        assert_eq!(settled.receipt.remote_id, Some(text("apple_front")));
        request.destination = ExportDestination::ApplePhotos {
            bridge: fixture.root.join("different-bridge"),
            target_id: text(library_id),
        };
        assert_eq!(
            export_item(&fixture.root, request)
                .expect_err("bridge changed")
                .kind(),
            ExportErrorKind::DestinationConflict
        );
        fixture.assert_clean();
    }
}

#[test]
fn google_batch_item_rejection_is_terminal() {
    let fixture = Fixture::new();
    let (listener, endpoint) = listened();
    let worker = thread::spawn(move || {
        let upload = accept(&listener);
        assert!(
            Remote::Google
                .read(&upload)
                .line
                .starts_with("POST /v1/uploads ")
        );
        reply(upload, 200, UPLOAD_TOKEN);
        let create = accept(&listener);
        assert!(
            Remote::Google
                .read(&create)
                .line
                .starts_with("POST /v1/mediaItems:batchCreate ")
        );
        reply(
            create,
            200,
            r#"{"newMediaItemResults":[{"status":{"code":3}}]}"#,
        );
    });
    let request = Fixture::request(Remote::Google.destination(endpoint));
    let error = export_item(&fixture.root, request).expect_err("item rejected");
    assert!(matches!(
        error,
        platenpus_export::ExportError::RejectedItem(3)
    ));
    let receipts = list_receipts(&fixture.root, None).expect("receipts");
    assert_eq!(receipts[0].status, ReceiptStatus::FailedTerminal);
    assert_eq!(receipts[0].remote_id, None);
    worker.join().expect("mock");
    fixture.assert_clean();
}

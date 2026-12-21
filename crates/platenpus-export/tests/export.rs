use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use platenpus_contracts::{
    AttemptId, BackHandling, DestinationKind, FieldOutcome, FieldProjectionPolicy, FieldTarget,
    LogicalItemId, NonBlankText, ReceiptStatus, SideSelection, TzInferenceRule,
};
use platenpus_core::{
    Attachment, IngestRequest, LedgerRecord, SidecarDir, append, hash_bytes, ingest_file, init,
    verify,
};
use platenpus_export::{
    ApiToken, ExportDestination, ExportErrorKind, ExportRequest, HttpEndpoint, XmpMetadata,
    export_item, field_outcomes_for, list_receipts, parse_xmp,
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

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "platenpus-export-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir(&root).expect("scratch directory");
        let fixture = Self { root };
        init(&fixture.root).expect("archive");
        for (name, bytes) in [("front", FRONT), ("back", BACK)] {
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
                    side: serde_json::from_value(json!(name)).expect("side"),
                    producer_version: "test/1".parse().expect("producer"),
                },
            )
            .expect("ingest");
        }
        fixture.append(json!({
            "schema_version": "item_geometry.v1", "id": "geometry", "revision": 1,
            "producer_version": "test/1", "logical_item_id": "item", "item_kind": "print",
            "sequence_index": 1, "review_state": "confirmed",
            "front_region": {
                "capture": {"capture_id": "front", "sha256": hash_bytes(FRONT)},
                "coordinate_space": "source_raw", "polygon_px": [[0,0],[100,0],[100,80],[0,80]],
                "rotation_deg": 0, "source_to_canonical_3x3": [1,0,0,0,1,0,0,0,1],
                "retained_border_intent": "tight_content", "output_dimensions_px": {"width":100,"height":80}
            },
            "back_association": {
                "status": "paired_confirmed", "capture": {"capture_id":"back","sha256":hash_bytes(BACK)},
                "polygon_px": null, "rotation_deg": null, "pair_confidence": null,
                "flip_model_used": "manual", "candidate_alternatives": []
            }
        }), &[]);
        let preview = hash_bytes(PREVIEW);
        fixture.append(json!({
            "schema_version": "render_repair.v1", "id": "render", "revision": 1,
            "producer_version": "test/1", "logical_item_id": "item",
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
        fixture
    }

    fn append(&self, value: Value, attachments: &[Attachment]) {
        let record = LedgerRecord::from_json(&value.to_string()).expect("record");
        append(&self.root, record, attachments).expect("append");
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

impl Drop for Fixture {
    fn drop(&mut self) {
        let mut files = vec![self.root.clone()];
        while let Some(path) = files.pop() {
            if path.is_dir() {
                if let Ok(list) = fs::read_dir(&path) {
                    files.extend(list.flatten().map(|entry| entry.path()));
                }
            } else if let Ok(metadata) = fs::metadata(&path) {
                #[cfg(windows)]
                {
                    let mut permissions = metadata.permissions();
                    permissions.set_readonly(false);
                    let _ = fs::set_permissions(path, permissions);
                }
                #[cfg(not(windows))]
                let _ = metadata;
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
    write!(
        socket,
        "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .expect("response");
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
            reply(retry, 201, &success.to_string());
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
            first.receipt.revision.get() + 1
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
            [v, v, v, v, Unsupported, v, v, v, v],
        ),
        (
            DestinationKind::GooglePhotos,
            [
                Accepted,
                Normalized,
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
            [v, v, v, v, Unsupported, Unsupported, v, v, v],
        ),
        (
            DestinationKind::ApplePhotos,
            [v, v, v, Normalized, Unsupported, v, v, v, Unsupported],
        ),
    ];
    for (kind, expected) in cases {
        let fields = platenpus_export::accounting::FIELD_TARGETS
            .into_iter()
            .zip(expected)
            .collect();
        assert_eq!(field_outcomes_for(kind, &metadata, &policy), fields);
        let empty = field_outcomes_for(kind, &XmpMetadata::default(), &policy);
        assert_eq!(empty.len(), 9);
        assert_eq!(empty[&FieldTarget::Date], Unobservable);
        assert_eq!(empty[&FieldTarget::Description], Unobservable);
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

#[test]
fn immich_reconciles_face_assignment_using_one_import_path() {
    let fixture = Fixture::new();
    fixture.confirmed_caption("One caption", 1);
    fixture.assertion("person_identity", json!({"kind":"face_region","subject_key":"region"}), json!({
        "kind":"person","local_person_id":"person","display_name":"Ali","box_px":[20,10,40,30],"coordinate_space":"canonical_oriented",
    }), "confirmed", 1);
    let (listener, endpoint) = listened();
    let worker = thread::spawn(move || {
        let receive = |prefix: &str| {
            let socket = accept(&listener);
            let request = Remote::Immich.read(&socket);
            assert!(request.line.starts_with(prefix), "{}", request.line);
            (socket, request)
        };
        let (upload, request) = receive("POST /api/assets ");
        let body = String::from_utf8_lossy(&request.body);
        let device = form_field(&body, "deviceId");
        assert!(!body.contains("xmp") && !body.contains("Ali"));
        reply(upload, 201, r#"{"id":"remote_1"}"#);
        let patch_caption = || {
            let (metadata, request) = receive("PUT /api/assets/remote_1 ");
            let data: Value = serde_json::from_slice(&request.body).expect("metadata");
            assert_eq!(data, json!({"description":"One caption"}));
            reply(metadata, 200, "{}");
        };
        patch_caption();
        let (faces, _) = receive("GET /api/faces?id=remote_1 ");
        reply(faces, 200, "[]");
        let (people, _) = receive("GET /api/people?page=1 ");
        reply(people, 200, r#"{"people":[],"hasNextPage":false}"#);
        let (person, request) = receive("POST /api/people ");
        assert_eq!(
            serde_json::from_slice::<Value>(&request.body).expect("person"),
            json!({"name":"Ali"})
        );
        reply(person, 201, r#"{"id":"person_1"}"#);
        let (face, request) = receive("POST /api/faces ");
        let data: Value = serde_json::from_slice(&request.body).expect("face");
        assert_eq!(
            data,
            json!({
                "assetId":"remote_1", "personId":"person_1", "imageWidth":100,"imageHeight":80,
                "x":20,"y":10,"width":20,"height":20,
            })
        );
        drop(face);
        let (query, _) = receive("GET /api/assets?deviceAssetId=attempt_1&");
        reply(
            query,
            200,
            &json!([{"id":"remote_1","deviceAssetId":"attempt_1","deviceId":device}]).to_string(),
        );
        patch_caption();
        let (faces, _) = receive("GET /api/faces?id=remote_1 ");
        reply(
            faces,
            200,
            &json!([{
                "person":{"id":"person_1"},"boundingBoxX1":20,"boundingBoxY1":10,
                "boundingBoxX2":40,"boundingBoxY2":30,
            }])
            .to_string(),
        );
        let (people, _) = receive("GET /api/people?page=1 ");
        reply(
            people,
            200,
            r#"{"people":[{"id":"person_1","name":"Ali"}],"hasNextPage":false}"#,
        );
    });
    let request = Fixture::request(Remote::Immich.destination(endpoint));
    let pending = export_item(&fixture.root, request.clone()).expect("face response lost");
    assert_eq!(pending.receipt.status, ReceiptStatus::UncertainLostAck);
    let completed = export_item(&fixture.root, request).expect("read back the assigned face");
    assert_eq!(completed.receipt.status, ReceiptStatus::Reconciled);
    assert_eq!(
        completed.receipt.field_outcomes[&FieldTarget::MwgFaces],
        FieldOutcome::VisibleSearchable
    );
    assert_eq!(
        completed.receipt.field_outcomes[&FieldTarget::Caption],
        FieldOutcome::VisibleSearchable
    );
    worker.join().expect("mock");
    fixture.assert_clean();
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

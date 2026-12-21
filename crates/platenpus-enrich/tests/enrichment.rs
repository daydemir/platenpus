use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use platenpus_contracts::*;
use platenpus_core::{
    IngestRequest, LedgerRecord, append, entries, hash_bytes, ingest_file, init, verify,
};
use platenpus_enrich::assertions::{
    AssertionProposal, ReviewDecision, list_assertions, propose_assertion, review_assertion,
};
use platenpus_enrich::edtf::{
    BackTranscription, TranscriptionKind, parse_fuzzy_date, transcribe_back,
};
use platenpus_enrich::faces::{ClusterOptions, FaceDetection, cluster_faces};
use platenpus_enrich::models::{
    ALLOWED_MODELS, LocalModelSpec, ModelRole, SpdxLicense, registered_model, validate_model_spec,
};
use platenpus_enrich::places::{LocationPreset, apply_location_preset, preview_location_preset};
use platenpus_enrich::{EnrichError, EnrichErrorKind};

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn item(name: &str) -> LogicalItemId {
    LogicalItemId::new(name).expect("item")
}

fn id(name: &str) -> RecordId {
    RecordId::new(name).expect("id")
}

fn text(value: &str) -> NonBlankText {
    NonBlankText::new(value).expect("text")
}

fn literal(value: &str) -> LiteralText {
    LiteralText::new(value).expect("literal")
}

fn producer() -> ProducerVersion {
    ProducerVersion::new("enrichment-test/1").expect("producer")
}

fn embedder() -> LocalModelSpec {
    registered_model(text("fal/AuraFace-v1"), SpdxLicense::Apache2).expect("embedder")
}

struct Archive(PathBuf);

impl Archive {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "platenpus-enrich-{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed),
        ));
        std::fs::create_dir(&path).expect("local archive directory");
        let archive = Self(path);
        init(archive.root()).expect("init");
        let capture = |name: &str, side| {
            let source_path = archive.root().join(format!("{name}.tif"));
            std::fs::write(&source_path, name.as_bytes()).expect("scan");
            let capture_id = id(name);
            ingest_file(
                archive.root(),
                IngestRequest {
                    source_path,
                    icc_profile: None,
                    ir_plane: None,
                    capture_id: capture_id.clone(),
                    batch_id: BatchId::new("batch").expect("batch"),
                    side,
                    producer_version: producer(),
                },
            )
            .expect("ingest");
            CaptureDigestRef {
                capture_id,
                sha256: hash_bytes(name.as_bytes()),
            }
        };
        let front = capture("front", PhysicalSide::Front);
        let back = capture("back", PhysicalSide::Back);
        let other_back = capture("other_back", PhysicalSide::Back);
        let candidate = capture("candidate_back", PhysicalSide::Back);

        for (name, back, candidate_alternatives) in [
            ("first", back, Vec::new()),
            (
                "second",
                other_back,
                vec![CandidateAlternative {
                    capture_id: candidate.capture_id,
                    reason: text("alternate pairing"),
                    back_region_index: None,
                    polygon_px: None,
                }],
            ),
        ] {
            let geometry = ItemGeometryRecord {
                schema_version: ItemGeometryRecord::SCHEMA,
                id: id(&format!("geometry_{name}")),
                revision: Revision::FIRST,
                producer_version: producer(),
                logical_item_id: item(name),
                item_kind: ItemKind::Print,
                sequence_index: 0,
                supersedes: None,
                front_region: Some(FrontRegion {
                    capture: front.clone(),
                    coordinate_space: CoordinateSpace::SourceRaw,
                    polygon_px: [[0., 0.], [40., 0.], [40., 40.], [0., 40.]]
                        .map(|p| PointPx::try_from(p).expect("point"))
                        .to_vec(),
                    rotation_deg: Finite::new(0.0).expect("angle"),
                    source_to_canonical_3x3: Matrix3x3::new([1., 0., 0., 0., 1., 0., 0., 0., 1.])
                        .expect("identity"),
                    retained_border_intent: RetainedBorderIntent::TightContent,
                    output_dimensions_px: Some(OutputDimensions::new(40, 40).expect("dimensions")),
                }),
                back_association: BackAssociation {
                    status: BackStatus::PairedConfirmed,
                    capture: Some(back),
                    candidate_alternatives,
                    ..BackAssociation::none_captured()
                },
                review_state: ReviewState::Confirmed,
            };
            append(
                archive.root(),
                LedgerRecord::Geometry(Box::new(geometry)),
                &[],
            )
            .expect("geometry");
        }
        archive
    }

    fn root(&self) -> &Path {
        &self.0
    }

    fn head_count(&self) -> usize {
        entries(self.root()).expect("ledger").len()
    }
}

#[cfg(windows)]
fn set_readonly(path: &std::path::Path, readonly: bool) {
    if let Ok(metadata) = std::fs::metadata(path) {
        let mut permissions = metadata.permissions();
        permissions.set_readonly(readonly);
        let _ = std::fs::set_permissions(path, permissions);
    }
}

impl Drop for Archive {
    fn drop(&mut self) {
        #[cfg(windows)]
        if let Ok(raw) = std::fs::read_dir(self.0.join("archive").join("raw")) {
            for file in raw.flatten() {
                set_readonly(&file.path(), false);
            }
        }
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn back_transcription(value: &str) -> BackTranscription {
    BackTranscription {
        logical_item_id: item("first"),
        back_capture_id: id("back"),
        text: literal(value),
        region_px: Some(RectF64::new([1., 2., 30., 10.]).expect("text region")),
        coordinate_space: CoordinateSpace::SourceRaw,
        kind: TranscriptionKind::Caption,
        confidence: UnitInterval::ratio::<4, 5>(),
    }
}

fn face(item_name: &str, subject: &str, embedding: &[f32]) -> FaceDetection {
    FaceDetection {
        subject_key: id(subject),
        logical_item_id: item(item_name),
        capture_id: id("front"),
        box_px: RectF64::new([2., 4., 12., 14.]).expect("box"),
        coordinate_space: CoordinateSpace::CanonicalOriented,
        embedding: embedding.to_vec(),
    }
}

fn preset(label: &str) -> LocationPreset {
    LocationPreset {
        place_label: text(label),
        lat: Latitude::new(37.03).expect("latitude"),
        lon: Longitude::new(27.43).expect("longitude"),
        uncertainty_radius_m: NonNegativeFinite::new(250.0).expect("radius"),
        iptc_hierarchy: vec![text("Türkiye"), text("Muğla")],
    }
}

fn person(record: &AssertionRecord) -> &PersonId {
    match &record.value {
        AssertionValue::Person {
            local_person_id, ..
        } => local_person_id,
        other => panic!("expected person, got {other:?}"),
    }
}

#[test]
fn offline_enrichment() {
    let cargo = Command::new(env!("CARGO"))
        .args([
            "tree",
            "--offline",
            "--locked",
            "-p",
            "platenpus-enrich",
            "--edges",
            "normal,build",
            "--prefix",
            "depth",
            "--format",
            "{p}",
        ])
        .output()
        .expect("offline dependency tree");
    assert!(cargo.status.success(), "{:?}", cargo);
    let tree = String::from_utf8(cargo.stdout).expect("dependency tree");
    let mut direct = std::collections::BTreeSet::new();
    let audited = [
        "block-buffer",
        "cfg-if",
        "cpufeatures",
        "crypto-common",
        "deranged",
        "digest",
        "generic-array",
        "itoa",
        "libc",
        "memchr",
        "num-conv",
        "platenpus-contracts",
        "platenpus-core",
        "platenpus-enrich",
        "powerfmt",
        "proc-macro2",
        "quote",
        "serde",
        "serde_core",
        "serde_derive",
        "serde_json",
        "sha2",
        "syn",
        "thiserror",
        "thiserror-impl",
        "time",
        "time-core",
        "typenum",
        "unicode-ident",
        "version_check",
        "zmij",
    ];
    for line in tree.lines() {
        if let Some(first) = line.split_whitespace().next()
            && let Some(index) = first.find(|ch: char| !ch.is_ascii_digit())
        {
            let name = &first[index..];
            assert!(audited.contains(&name), "unaudited dependency: {line}");
            if &first[..index] == "1" {
                direct.insert(name);
            }
        }
    }
    assert_eq!(
        direct,
        [
            "platenpus-contracts",
            "platenpus-core",
            "serde",
            "serde_json",
            "thiserror"
        ]
        .into()
    );
    for source in
        std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("src")).expect("source")
    {
        let code =
            std::fs::read_to_string(source.expect("source entry").path()).expect("Rust source");
        for term in [
            "net::",
            "::net",
            "process::",
            "::process",
            "TcpStream",
            "UdpSocket",
            "Command::new",
        ] {
            assert!(!code.contains(term), "network or process API: {term}");
        }
    }

    let archive = Archive::new();
    let root = archive.root();
    let transcript = transcribe_back(root, back_transcription("PROCESSED AUG 86"), producer())
        .expect("transcribe");
    assert_eq!(transcript.len(), 2);
    let place = preset("Bodrum");
    let items = [item("first"), item("second")];
    let before = archive.head_count();
    let preview =
        preview_location_preset(root, &items, &place, AssertedBy::RuleInference, producer())
            .expect("preview");
    assert_eq!(archive.head_count(), before);
    assert!(
        preview
            .changes
            .iter()
            .all(|change| change.previous.is_none())
    );
    assert_eq!(preview.changes.len(), 2);
    let invalid = apply_location_preset(
        root,
        &[item("first"), item("absent")],
        &place,
        AssertedBy::User,
        producer(),
    )
    .expect_err("one missing item");
    assert_eq!(invalid.kind(), EnrichErrorKind::ItemNotFound);
    assert_eq!(archive.head_count(), before);

    let suggestions =
        apply_location_preset(root, &items, &place, AssertedBy::RuleInference, producer())
            .expect("bulk place");
    assert!(suggestions.skipped.is_empty());
    let suggestions = suggestions.applied;
    assert_eq!(
        suggestions,
        preview
            .changes
            .into_iter()
            .map(|change| change.proposed)
            .collect::<Vec<_>>()
    );
    assert!(
        suggestions
            .iter()
            .all(|record| record.state == AssertionState::Suggested && record.evidence.is_some())
    );
    let new_place = preset("Gümbet");
    let preview = preview_location_preset(root, &items, &new_place, AssertedBy::User, producer())
        .expect("reapply preview");
    let updated = apply_location_preset(root, &items, &new_place, AssertedBy::User, producer())
        .expect("reapply");
    assert!(updated.skipped.is_empty());
    let updated = updated.applied;
    for ((previous, current), change) in suggestions.iter().zip(&updated).zip(&preview.changes) {
        assert_eq!(change.previous.as_ref(), Some(previous));
        assert_eq!(&change.proposed, current);
        assert_eq!(previous.id, current.id);
        assert_eq!(current.superseded_revision, Some(previous.revision));
        assert_eq!(current.state, AssertionState::Confirmed);
    }

    let f = [
        face("first", "one", &[1., 0.]),
        face("second", "two", &[5., 2.]),
    ];
    let faces = cluster_faces(root, &f, &embedder(), ClusterOptions::default(), producer())
        .expect("cluster");
    assert_eq!(faces.len(), 2);
    assert_eq!(person(&faces[0]), person(&faces[1]));
    assert!(
        faces
            .iter()
            .all(|record| record.state == AssertionState::Suggested && record.evidence.is_some())
    );
    let confirmed = review_assertion(root, &transcript[0].id, ReviewDecision::Confirm, producer())
        .expect("confirm");
    assert_eq!(confirmed.state, AssertionState::Confirmed);
    let heads = list_assertions(root, Some(&item("first"))).expect("heads");
    assert_eq!(heads.len(), 4);
    assert!(heads.contains(&confirmed));
    assert!(verify(root, None).expect("verify").ok);
}

#[test]
fn rule_location_preset_skips_reviewed_places() {
    let archive = Archive::new();
    let root = archive.root();
    let items = [item("first"), item("second")];
    let confirmed = apply_location_preset(
        root,
        &items[..1],
        &preset("Bodrum"),
        AssertedBy::User,
        producer(),
    )
    .expect("user place")
    .applied
    .remove(0);
    assert_eq!(confirmed.state, AssertionState::Confirmed);
    let different_place = preset("Gümbet");
    let preview = preview_location_preset(
        root,
        &items,
        &different_place,
        AssertedBy::RuleInference,
        producer(),
    )
    .expect("preview with reviewed place");
    assert_eq!(preview.skipped, std::slice::from_ref(&confirmed));
    assert_eq!(preview.changes.len(), 1);
    assert_eq!(preview.changes[0].proposed.logical_item_id, items[1]);

    let report = apply_location_preset(
        root,
        &items,
        &different_place,
        AssertedBy::RuleInference,
        producer(),
    )
    .expect("apply with reviewed place");
    assert_eq!(report.skipped, std::slice::from_ref(&confirmed));
    assert_eq!(
        report.applied,
        std::slice::from_ref(&preview.changes[0].proposed)
    );
    assert_eq!(
        list_assertions(root, Some(&items[0])).expect("confirmed head"),
        std::slice::from_ref(&confirmed)
    );

    let rejected = review_assertion(
        root,
        &report.applied[0].id,
        ReviewDecision::Reject,
        producer(),
    )
    .expect("reject");
    let count = archive.head_count();
    let report = apply_location_preset(
        root,
        &items,
        &preset("Muğla"),
        AssertedBy::RuleInference,
        producer(),
    )
    .expect("skip both");
    assert!(report.applied.is_empty());
    assert_eq!(report.skipped, [confirmed.clone(), rejected.clone()]);
    assert_eq!(
        list_assertions(root, None).expect("heads"),
        [confirmed, rejected]
    );
    assert_eq!(archive.head_count(), count);
}

#[test]
fn model_licenses() {
    let mut spec = LocalModelSpec {
        id: text("offline-engine"),
        role: ModelRole::BackVlm,
        license: SpdxLicense::Apache2,
        sha256: hash_bytes(b"offline engine"),
        local_only: true,
    };
    for license in [
        SpdxLicense::Apache2,
        SpdxLicense::Mit,
        SpdxLicense::Bsd3Clause,
    ] {
        spec.license = license;
        license
            .validate_permissive(&spec.id)
            .expect("permissive license");
        assert_eq!(
            validate_model_spec(&spec)
                .expect_err("unknown model")
                .kind(),
            EnrichErrorKind::UnknownModel
        );
    }
    for (name, license) in [
        ("InsightFace", SpdxLicense::CcByNc),
        ("closed-model", SpdxLicense::Proprietary),
        ("unlicensed-model", SpdxLicense::Unknown),
    ] {
        spec.id = text(name);
        spec.license = license;
        assert_eq!(
            license
                .validate_permissive(&spec.id)
                .expect_err("license")
                .kind(),
            EnrichErrorKind::DisallowedModelLicense
        );
        assert_eq!(
            validate_model_spec(&spec)
                .expect_err("unknown model")
                .kind(),
            EnrichErrorKind::UnknownModel
        );
        assert_eq!(
            registered_model(spec.id.clone(), spec.license)
                .expect_err("unknown model")
                .kind(),
            EnrichErrorKind::UnknownModel
        );
    }
    let mut remote_model = embedder();
    remote_model.local_only = false;
    assert_eq!(
        validate_model_spec(&remote_model)
            .expect_err("network")
            .kind(),
        EnrichErrorKind::NetworkModelForbidden
    );

    for entry in ALLOWED_MODELS {
        let mut model = registered_model(text(entry.id), entry.license).expect("registered model");
        assert_eq!(model.role, entry.role);
        assert!(model.local_only);
        assert_eq!(model.sha256.hex(), entry.sha256_hex);
        model.sha256 = hash_bytes(b"wrong model");
        assert_eq!(
            validate_model_spec(&model).expect_err("digest").kind(),
            EnrichErrorKind::ModelMismatch
        );
    }
    assert_eq!(
        registered_model(text("fal/AuraFace-v1"), SpdxLicense::Mit)
            .expect_err("wrong license")
            .kind(),
        EnrichErrorKind::DisallowedModelLicense
    );
    assert_eq!(
        registered_model(text("not-registered"), SpdxLicense::Mit)
            .expect_err("unknown model")
            .kind(),
        EnrichErrorKind::UnknownModel
    );
}

#[test]
fn no_auto_confirm() {
    let proposal = |asserted_by, state, evidence| AssertionProposal {
        producer_version: producer(),
        logical_item_id: item("first"),
        subject: AssertionSubject::Item {},
        field_name: FieldName::CaptionText,
        value: AssertionValue::Text {
            text: literal("A summer holiday"),
        },
        evidence,
        provenance: Provenance {
            asserted_by,
            model_id: None,
            confidence: UnitInterval::ratio::<1, 2>(),
        },
        state,
        conflicts_with_assertion_ids: Vec::new(),
    };
    let evidence = Some(Evidence {
        side: EvidenceSide::Back,
        capture_id: id("back"),
        literal_transcription: Some(literal("A summer holiday")),
        region_px: None,
        coordinate_space: CoordinateSpace::SourceRaw,
    });
    for actor in [
        AssertedBy::VlmLocal,
        AssertedBy::OcrLocal,
        AssertedBy::FaceCluster,
        AssertedBy::RuleInference,
        AssertedBy::ExifOriginal,
    ] {
        let archive = Archive::new();
        let root = archive.root();
        let before = archive.head_count();
        for state in [AssertionState::Confirmed, AssertionState::Rejected] {
            let err = propose_assertion(root, proposal(actor, state, evidence.clone()))
                .expect_err("machine review");
            assert_eq!(err.kind(), EnrichErrorKind::AutoConfirmForbidden);
        }
        assert_eq!(
            propose_assertion(root, proposal(actor, AssertionState::Suggested, None),)
                .expect_err("evidence")
                .kind(),
            EnrichErrorKind::MissingEvidence
        );
        assert_eq!(archive.head_count(), before);
        let suggestion = propose_assertion(
            root,
            proposal(actor, AssertionState::Suggested, evidence.clone()),
        )
        .expect("suggest");
        assert_eq!(suggestion.state, AssertionState::Suggested);
        assert_eq!(suggestion.evidence, evidence);
        let mut previous = suggestion;
        for (decision, state) in [
            (ReviewDecision::Confirm, AssertionState::Confirmed),
            (ReviewDecision::Reject, AssertionState::Rejected),
        ] {
            let review =
                review_assertion(root, &previous.id, decision, producer()).expect("review");
            assert_eq!(review.state, state);
            assert_eq!(review.id, previous.id);
            assert_eq!(review.revision.get(), previous.revision.get() + 1);
            assert_eq!(review.superseded_revision, Some(previous.revision));
            assert_eq!(review.provenance.asserted_by, AssertedBy::User);
            assert_eq!(review.evidence, previous.evidence);
            assert!(matches!(
                propose_assertion(root, proposal(actor, AssertionState::Suggested, evidence.clone())),
                Err(EnrichError::ConfirmedHead { assertion_id }) if assertion_id == review.id
            ));
            previous = review;
        }
        assert_eq!(
            list_assertions(root, Some(&item("first"))).expect("head"),
            [previous]
        );
    }
    let archive = Archive::new();
    let root = archive.root();
    let anchors = [
        face("first", "left", &[1., 0.]),
        face("second", "right", &[0., 1.]),
    ];
    let left = cluster_faces(
        root,
        &anchors,
        &embedder(),
        ClusterOptions::default(),
        producer(),
    )
    .expect("anchor suggestions");
    let confirmed: Vec<_> = left
        .iter()
        .map(|record| {
            review_assertion(root, &record.id, ReviewDecision::Confirm, producer())
                .expect("user identity")
        })
        .collect();
    assert_ne!(person(&confirmed[0]), person(&confirmed[1]));
    let mut detections = anchors.to_vec();
    let near_both = face("second", "middle", &[1., 1.]);
    detections.push(near_both.clone());
    detections.push(face("first", "match-left", &[1., 0.05]));
    let new = cluster_faces(
        root,
        &detections,
        &embedder(),
        ClusterOptions {
            min_similarity: UnitInterval::ratio::<7, 10>(),
            ambiguity_band: UnitInterval::ratio::<5, 100>(),
        },
        producer(),
    )
    .expect("cluster with confirmed identities");
    assert_eq!(new.len(), 2);
    let ambiguous = new
        .iter()
        .find(|record| {
            record.subject
                == AssertionSubject::FaceRegion {
                    subject_key: near_both.subject_key.clone(),
                }
        })
        .expect("ambiguous");
    let mut conflicts: Vec<_> = confirmed.iter().map(|record| record.id.clone()).collect();
    conflicts.sort();
    assert_eq!(ambiguous.conflicts_with_assertion_ids, conflicts);
    assert!(
        !confirmed
            .iter()
            .any(|record| person(record) == person(ambiguous))
    );
    let identified = new
        .iter()
        .find(|record| record != &ambiguous)
        .expect("unambiguous");
    assert_eq!(person(identified), person(&confirmed[0]));
    for suggestion in new {
        assert_eq!(suggestion.state, AssertionState::Suggested);
        assert_eq!(suggestion.provenance.asserted_by, AssertedBy::FaceCluster);
        let evidence = suggestion.evidence.expect("face evidence");
        assert_eq!(evidence.side, EvidenceSide::Front);
        assert_eq!(evidence.region_px, Some(near_both.box_px));
        assert_eq!(evidence.capture_id, id("front"));
    }
    let again = cluster_faces(
        root,
        &detections,
        &embedder(),
        ClusterOptions::default(),
        producer(),
    )
    .expect("within the default ambiguity band");
    let ambiguous = again
        .iter()
        .find(|record| {
            record.subject
                == AssertionSubject::FaceRegion {
                    subject_key: near_both.subject_key.clone(),
                }
        })
        .expect("borderline matches");
    assert_eq!(ambiguous.conflicts_with_assertion_ids, conflicts);
    let heads = list_assertions(root, None).expect("heads");
    assert!(confirmed.iter().all(|record| heads.contains(record)));
    assert!(verify(root, None).expect("verify").ok);
}

#[test]
fn dates_and_literal_transcription_are_separate() {
    for (label, canonical) in [
        ("Summer 1986", "1986-22"),
        ("July 1986?", "1986-07?"),
        ("c. 1984", "1984~"),
        ("1980s", "198X"),
        ("1986-07-14", "1986-07-14"),
        ("14 July 1986?", "1986-07-14?"),
        ("Aug 14, 1986", "1986-08-14"),
        ("Aug 1979", "1979-08"),
        ("Winter 1992", "1992-24"),
        ("1982..1985", "1982/1985"),
        ("circa June 1986?", "1986-06%"),
    ] {
        let interpreted = parse_fuzzy_date(label).expect("valid fuzzy date");
        assert_eq!(interpreted.edtf.as_str(), canonical);
        assert_eq!(interpreted.human_label.as_str(), label);
    }
    for bad in ["1986-02-29?", "1985..1982", "unknown", "May 79"] {
        assert!(parse_fuzzy_date(bad).is_err(), "{bad}");
    }

    let archive = Archive::new();
    let value = "  July 1986? Bodrum - Ali & Deniz\nPROCESSED AUG 86  ";
    let input = back_transcription(value);
    let assertions =
        transcribe_back(archive.root(), input.clone(), producer()).expect("caption and dates");
    assert_eq!(assertions.len(), 3);
    for record in assertions {
        let evidence = record.evidence.expect("evidence");
        assert_eq!(evidence.literal_transcription, Some(literal(value)));
        assert_eq!(evidence.capture_id, input.back_capture_id);
        assert_eq!(evidence.side, EvidenceSide::Back);
        assert_eq!(evidence.region_px, input.region_px);
        assert_eq!(evidence.coordinate_space, input.coordinate_space);
        assert_eq!(record.state, AssertionState::Suggested);
        assert_eq!(record.provenance.model_id, None);
        let actor = if record.field_name == FieldName::CaptionText {
            AssertedBy::User
        } else {
            AssertedBy::RuleInference
        };
        assert_eq!(record.provenance.asserted_by, actor);
        match (record.field_name, record.value) {
            (FieldName::CaptionText, AssertionValue::Text { text }) => {
                assert_eq!(text.as_str(), value)
            }
            (FieldName::ExposureDateEdtf, AssertionValue::Date { edtf, .. }) => {
                assert_eq!(edtf.as_str(), "1986-07?")
            }
            (FieldName::LabProcessingDateEdtf, AssertionValue::Date { edtf, .. }) => {
                assert_eq!(edtf.as_str(), "1986-08")
            }
            other => panic!("unexpected assertion {other:?}"),
        }
    }
    for text in ["1452 Elm Street", "1986 Elm Street"] {
        let mut address = back_transcription(text);
        address.kind = TranscriptionKind::BackAddress;
        let address = transcribe_back(archive.root(), address, producer()).expect("address");
        assert_eq!(address.len(), 1);
        assert_eq!(address[0].field_name, FieldName::BackAddressText);
        assert_eq!(address[0].provenance.asserted_by, AssertedBy::User);
    }

    for (index, text) in ["1985 or 1986", "1452 Elm Street", "1825", "2101"]
        .into_iter()
        .enumerate()
    {
        let unresolved = transcribe_back(archive.root(), back_transcription(text), producer())
            .expect("caption without a unique plausible year");
        assert_eq!(unresolved[0].field_name, FieldName::CaptionText);
        if index == 0 {
            assert_eq!(unresolved.len(), 3);
            for date in &unresolved[1..] {
                assert_eq!(date.state, AssertionState::Rejected);
                assert_eq!(date.superseded_revision, Some(Revision::FIRST));
                assert_eq!(
                    date.evidence
                        .as_ref()
                        .and_then(|evidence| evidence.literal_transcription.as_ref())
                        .map(LiteralText::as_str),
                    Some(value)
                );
            }
        } else {
            assert_eq!(unresolved.len(), 1);
        }
    }
    for (text, field, expected) in [
        ("1826", FieldName::ExposureDateEdtf, "1826"),
        ("2100", FieldName::ExposureDateEdtf, "2100"),
        ("1986 on Kodak film", FieldName::ExposureDateEdtf, "1986"),
        (
            "KODAK SEP 04 86",
            FieldName::LabProcessingDateEdtf,
            "1986-09-04",
        ),
        (
            "FUJI SEP 04 86",
            FieldName::LabProcessingDateEdtf,
            "1986-09-04",
        ),
        (
            "PROCESSED SEP 04 86",
            FieldName::LabProcessingDateEdtf,
            "1986-09-04",
        ),
    ] {
        let records = transcribe_back(archive.root(), back_transcription(text), producer())
            .expect("caption and date");
        let date = records
            .iter()
            .find(|record| record.field_name == field)
            .expect("date");
        assert_eq!(date.state, AssertionState::Suggested);
        assert!(
            matches!(&date.value, AssertionValue::Date { edtf, .. } if edtf.as_str() == expected)
        );
    }
}

#[test]
fn transcribe_back_requires_an_associated_capture() {
    let archive = Archive::new();
    let mut transcription = back_transcription("Summer 1986");
    transcription.back_capture_id = id("other_back");
    let before = archive.head_count();
    assert!(matches!(
        transcribe_back(archive.root(), transcription.clone(), producer()),
        Err(EnrichError::InvalidEvidenceCapture(capture)) if capture == transcription.back_capture_id
    ));
    assert_eq!(archive.head_count(), before);

    transcription.logical_item_id = item("second");
    transcription.back_capture_id = id("candidate_back");
    let result =
        transcribe_back(archive.root(), transcription, producer()).expect("candidate back");
    assert_eq!(result.len(), 2);
}

#[test]
fn clustering_rejects_invalid_embeddings_and_uses_complete_linkage() {
    let archive = Archive::new();
    let root = archive.root();
    let before = archive.head_count();
    for embedding in [
        vec![],
        vec![1.],
        vec![0., 0.],
        vec![f32::NAN, 1.],
        vec![f32::INFINITY, 1.],
    ] {
        let invalid = [
            face("first", "valid", &[1., 0.]),
            face("second", "invalid", &embedding),
        ];
        let err = cluster_faces(
            root,
            &invalid,
            &embedder(),
            ClusterOptions::default(),
            producer(),
        )
        .expect_err("invalid embedding");
        assert_eq!(err.kind(), EnrichErrorKind::InvalidEmbedding);
        assert_eq!(archive.head_count(), before);
    }
    let faces = [
        face("first", "a", &[1., 0.]),
        face("first", "b", &[0.8, 0.6]),
        face("second", "c", &[0.4, 0.92]),
    ];
    let result = cluster_faces(
        root,
        &faces,
        &embedder(),
        ClusterOptions::default(),
        producer(),
    )
    .expect("chained faces");
    assert_eq!(result.len(), 3);
    assert_eq!(
        result
            .iter()
            .map(person)
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        2
    );
    let other = Archive::new();
    let mut reversed = faces.to_vec();
    reversed.reverse();
    assert_eq!(
        cluster_faces(
            other.root(),
            &reversed,
            &embedder(),
            ClusterOptions::default(),
            producer()
        )
        .expect("order independent"),
        result
    );
}

#[test]
fn assertion_revisions_keep_their_identity_and_reject_stale_writes() {
    let archive = Archive::new();
    let root = archive.root();
    let before = transcribe_back(root, back_transcription("Bodrum"), producer())
        .expect("original caption")
        .remove(0);
    let confirmed = review_assertion(root, &before.id, ReviewDecision::Confirm, producer())
        .expect("confirmation");
    let count = archive.head_count();
    let retry = LedgerRecord::Assertion(Box::new(confirmed.clone()));
    append(root, retry, &[]).expect("exact retry is settled");
    assert_eq!(archive.head_count(), count);

    let mut stale = confirmed.clone();
    stale.state = AssertionState::Rejected;
    assert!(append(root, LedgerRecord::Assertion(Box::new(stale)), &[]).is_err());
    let mut different_key = confirmed.clone();
    different_key.logical_item_id = item("second");
    different_key.revision = Revision::new(3).expect("revision");
    different_key.superseded_revision = Some(confirmed.revision);
    assert!(append(root, LedgerRecord::Assertion(Box::new(different_key)), &[]).is_err());
    assert_eq!(archive.head_count(), count);
    assert_eq!(list_assertions(root, None).expect("current"), [confirmed]);
    assert!(verify(root, None).expect("verify").ok);
}

#[test]
fn direct_assertion_proposals_require_item_owned_evidence() {
    let archive = Archive::new();
    let source_path = archive.root().join("other-front.tif");
    std::fs::write(&source_path, b"another item's front").expect("front bytes");
    let foreign_id = id("foreign_front");
    ingest_file(
        archive.root(),
        IngestRequest {
            source_path,
            icc_profile: None,
            ir_plane: None,
            capture_id: foreign_id.clone(),
            batch_id: BatchId::new("batch").expect("batch"),
            side: PhysicalSide::Front,
            producer_version: producer(),
        },
    )
    .expect("ingest");
    let mut geometry = platenpus_core::geometry_heads(archive.root(), &id("front"))
        .expect("geometry heads")
        .into_iter()
        .find(|geometry| geometry.logical_item_id == item("second"))
        .expect("second geometry");
    geometry.logical_item_id = item("foreign");
    geometry.id = id("foreign_geometry");
    geometry.back_association = BackAssociation::none_captured();
    geometry.front_region.as_mut().expect("front").capture = CaptureDigestRef {
        capture_id: foreign_id.clone(),
        sha256: hash_bytes(b"another item's front"),
    };
    append(
        archive.root(),
        LedgerRecord::Geometry(Box::new(geometry)),
        &[],
    )
    .expect("foreign geometry");

    let proposal = |side, capture_id| AssertionProposal {
        producer_version: producer(),
        logical_item_id: item("first"),
        subject: AssertionSubject::Item {},
        field_name: FieldName::CaptionText,
        value: AssertionValue::Text {
            text: literal("Inscription"),
        },
        evidence: Some(Evidence {
            side,
            capture_id,
            literal_transcription: Some(literal("Inscription")),
            region_px: None,
            coordinate_space: CoordinateSpace::SourceRaw,
        }),
        provenance: Provenance {
            asserted_by: AssertedBy::User,
            model_id: None,
            confidence: UnitInterval::new(1.0).expect("confidence"),
        },
        state: AssertionState::Confirmed,
        conflicts_with_assertion_ids: Vec::new(),
    };
    for (side, capture) in [
        (EvidenceSide::Front, foreign_id),
        (EvidenceSide::Back, id("other_back")),
    ] {
        assert!(matches!(
            propose_assertion(archive.root(), proposal(side, capture.clone())),
            Err(EnrichError::InvalidEvidenceCapture(evidence)) if evidence == capture
        ));
    }
    for (side, capture) in [
        (EvidenceSide::Front, id("front")),
        (EvidenceSide::Back, id("back")),
    ] {
        propose_assertion(archive.root(), proposal(side, capture)).expect("associated capture");
    }
}

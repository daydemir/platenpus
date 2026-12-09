use platenpus_contracts::{
    AcquisitionKind, ActualSettings, AffineMatrix, AssertedBy, AssertionRecord, AssertionState,
    AssertionValue, BackAssociation, BackHandling, BackStatus, Backend, BatchId, BitDepth,
    CandidateAlternative, CaptureRecord, ChannelPlane, CompletionState, ContainerBitDepth,
    CoordinateSpace, DensityFormula, Destination, DestinationKind, Device, DimensionsPx, EdtfDate,
    Evidence, EvidenceSide, ExifOrientation, ExportIntentAndReceipt, FieldName, FieldOutcome,
    FieldProjectionPolicy, FieldTarget, FilmPhysics, FlipModel, FrontRegion, ImmutableOriginalRef,
    ItemGeometryRecord, ItemKind, ItemRevisionRefs, LogicalItemId, MediaSource, Operation,
    OutputArtifacts, PhysicalSide, PlaneRole, PointPx, Polarity, PreservedInArchive,
    ProducerVersion, Provenance, ReceiptStatus, RecordId, RenderRepairRecord, RepairSafety,
    RequestedSettings, RetainedBorderIntent, ReviewState, Revision, SchemaVersion, Sha256Digest,
    SideSelection, StockMedium, SubjectKind, TransferFunction, Transport, TzInferenceRule,
    WorkingSpace,
};
use serde_json::json;
use std::collections::BTreeMap;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::CoreError;

use super::BATCH_ID;
use super::bytes::{BACK_FILE, FRONT_FILE};

fn id(value: &str) -> Result<RecordId, CoreError> {
    RecordId::new(value).map_err(CoreError::Contract)
}

fn item(value: &str) -> Result<LogicalItemId, CoreError> {
    LogicalItemId::new(value).map_err(CoreError::Contract)
}

fn producer(value: &str) -> Result<ProducerVersion, CoreError> {
    ProducerVersion::new(value).map_err(CoreError::Contract)
}

fn revision(value: u32) -> Result<Revision, CoreError> {
    Revision::new(value).map_err(CoreError::Contract)
}

fn edtf(value: &str) -> Result<EdtfDate, CoreError> {
    EdtfDate::parse(value).map_err(CoreError::Contract)
}

fn timestamp(value: &str) -> Result<OffsetDateTime, CoreError> {
    OffsetDateTime::parse(value, &Rfc3339).map_err(|error| {
        CoreError::Contract(platenpus_contracts::ContractError::InvalidEdtf(
            error.to_string(),
        ))
    })
}

fn dimensions(width: u32, height: u32) -> Result<DimensionsPx, CoreError> {
    DimensionsPx::new(width, height, ExifOrientation::Normal).map_err(CoreError::Contract)
}

fn device() -> Device {
    Device {
        manufacturer: "Epson".to_owned(),
        model: "Perfection V850 Pro".to_owned(),
        transport: Transport::Ica,
        serial_hash: None,
    }
}

fn backend(version: &str) -> Backend {
    Backend {
        name: "imagecapturecore".to_owned(),
        version: version.to_owned(),
    }
}

fn requested() -> RequestedSettings {
    RequestedSettings {
        dpi: 600.0,
        bit_depth_per_channel: BitDepth::Bit16,
        media_source: MediaSource::Platen,
        request_ir: false,
        exposure_ev: None,
    }
}

fn actual() -> ActualSettings {
    ActualSettings {
        dpi_x: 600.0,
        dpi_y: 600.0,
        bit_depth_per_channel: BitDepth::Bit16,
        effective_bit_depth_verified: true,
        has_ir_plane: false,
        ir_verified_non_synthetic: false,
    }
}

fn capture_record(
    capture_id: &str,
    side: PhysicalSide,
    pass: u32,
    sha: &Sha256Digest,
    file: &str,
    time: &str,
    dimensions: DimensionsPx,
) -> Result<CaptureRecord, CoreError> {
    let record = CaptureRecord {
        schema_version: SchemaVersion::of(CaptureRecord::SCHEMA),
        id: id(capture_id)?,
        revision: revision(1)?,
        producer_version: producer("platenpus-cli/0.1.0")?,
        batch_id: BatchId::new(BATCH_ID).map_err(CoreError::Contract)?,
        physical_side: side,
        pass_index: pass,
        acquisition_kind: AcquisitionKind::DirectOs,
        device: device(),
        backend: backend("macOS-15.4"),
        requested_settings: requested(),
        actual_settings: actual(),
        dimensions_px: dimensions,
        effective_bit_depth: BitDepth::Bit16,
        container_bit_depth: ContainerBitDepth::Bit16,
        transfer_function: TransferFunction::Linear,
        icc_profile_ref: Some("archive/profiles/v850_reflective.icc".to_owned()),
        black_level_ref: Some(vec![0.0, 0.0, 0.0]),
        white_level_ref: Some(vec![65535.0, 65535.0, 65535.0]),
        channel_planes: vec![ChannelPlane {
            role: PlaneRole::Rgb,
            channel_order: "RGB".to_owned(),
            path: format!("archive/raw/{file}"),
            sha256: sha.clone(),
            original_raw_sha256: sha.clone(),
        }],
        completion_state: CompletionState::Completed,
        captured_at_utc: timestamp(time)?,
    };
    record.validate().map_err(CoreError::Contract)?;
    Ok(record)
}

pub fn capture_records(
    front: &Sha256Digest,
    back: &Sha256Digest,
) -> Result<Vec<CaptureRecord>, CoreError> {
    Ok(vec![
        capture_record(
            "cap_front_01",
            PhysicalSide::Front,
            1,
            front,
            FRONT_FILE,
            "2026-12-08T10:01:12Z",
            dimensions(5100, 7020)?,
        )?,
        capture_record(
            "cap_back_01",
            PhysicalSide::Back,
            2,
            back,
            BACK_FILE,
            "2026-12-08T10:02:05Z",
            dimensions(5100, 7020)?,
        )?,
    ])
}

struct GeometryParts<'a> {
    record_id: &'a str,
    revision: u32,
    logical_item_id: &'a str,
    sequence_index: u32,
    front_sha: &'a Sha256Digest,
    back_sha: Option<&'a Sha256Digest>,
    status: BackStatus,
    flip: FlipModel,
    confidence: f64,
    blank: bool,
    review: ReviewState,
    border: RetainedBorderIntent,
    polygon: [[f64; 2]; 4],
    output: (u32, u32),
    alternatives: Vec<CandidateAlternative>,
}

fn geometry_record(parts: GeometryParts<'_>) -> Result<ItemGeometryRecord, CoreError> {
    let polygon = [
        PointPx::new(parts.polygon[0][0], parts.polygon[0][1])?,
        PointPx::new(parts.polygon[1][0], parts.polygon[1][1])?,
        PointPx::new(parts.polygon[2][0], parts.polygon[2][1])?,
        PointPx::new(parts.polygon[3][0], parts.polygon[3][1])?,
    ];
    let record = ItemGeometryRecord {
        schema_version: SchemaVersion::of(ItemGeometryRecord::SCHEMA),
        id: id(parts.record_id)?,
        revision: revision(parts.revision)?,
        producer_version: producer("platenpus-crop/0.1.0")?,
        logical_item_id: item(parts.logical_item_id)?,
        item_kind: ItemKind::Print,
        sequence_index: parts.sequence_index,
        front_region: Some(FrontRegion {
            capture_id: id("cap_front_01")?,
            capture_sha256: parts.front_sha.clone(),
            coordinate_space: CoordinateSpace::SourceRaw,
            polygon_px: vec![
                PointPx::new(120.0, 140.0)?,
                PointPx::new(2520.0, 145.0)?,
                PointPx::new(2512.0, 3745.0)?,
                PointPx::new(112.0, 3740.0)?,
            ],
            rotation_deg: -0.15,
            source_to_canonical_3x3: AffineMatrix::new([
                1.0, 0.0026, -120.0, -0.0026, 1.0, -140.0, 0.0, 0.0, 1.0,
            ])?,
            retained_border_intent: parts.border,
            output_dimensions_px: Some(platenpus_contracts::OutputDimensions {
                width: parts.output.0,
                height: parts.output.1,
            }),
        }),
        back_association: BackAssociation {
            status: parts.status,
            capture_id: Some(id("cap_back_01")?),
            capture_sha256: parts.back_sha.cloned(),
            polygon_px: Some(polygon.to_vec()),
            rotation_deg: Some(0.0),
            pair_confidence: Some(parts.confidence),
            flip_model_used: parts.flip,
            blank_back_detected: parts.blank,
            preserved_in_archive: PreservedInArchive::True,
            candidate_alternatives: parts.alternatives,
        },
        review_state: parts.review,
    };
    record.validate().map_err(CoreError::Contract)?;
    Ok(record)
}

pub fn geometry_records(
    front: &Sha256Digest,
    back: &Sha256Digest,
) -> Result<Vec<ItemGeometryRecord>, CoreError> {
    let p1 = [
        [120.0, 140.0],
        [2520.0, 145.0],
        [2512.0, 3745.0],
        [112.0, 3740.0],
    ];
    let p2_shifted = [
        [290.0, 310.0],
        [2619.0, 891.0],
        [1748.0, 4384.0],
        [-581.0, 3803.0],
    ];
    let p3 = [
        [140.0, 3920.0],
        [2540.0, 3920.0],
        [2540.0, 6900.0],
        [140.0, 6900.0],
    ];
    vec![
        geometry_record(GeometryParts {
            record_id: "geom_p1_rev1",
            revision: 1,
            logical_item_id: "item_P1",
            sequence_index: 1,
            front_sha: front,
            back_sha: Some(back),
            status: BackStatus::PairedAuto,
            flip: FlipModel::SheetHorizontal,
            confidence: 0.99,
            blank: false,
            review: ReviewState::Confirmed,
            border: RetainedBorderIntent::KeepPrintBorder,
            polygon: p1,
            output: (2400, 3600),
            alternatives: vec![],
        })?,
        geometry_record(GeometryParts {
            record_id: "geom_p2_rev1",
            revision: 1,
            logical_item_id: "item_P2",
            sequence_index: 2,
            front_sha: front,
            back_sha: Some(back),
            status: BackStatus::Ambiguous,
            flip: FlipModel::SheetHorizontal,
            confidence: 0.42,
            blank: false,
            review: ReviewState::Suggested,
            border: RetainedBorderIntent::TightContent,
            polygon: p2_shifted,
            output: (2400, 3600),
            alternatives: vec![CandidateAlternative {
                capture_id: id("cap_back_01")?,
                reason: "centroid_shift_gt_25mm_after_flip".to_owned(),
            }],
        })?,
        geometry_record(GeometryParts {
            record_id: "geom_p2_rev2",
            revision: 2,
            logical_item_id: "item_P2",
            sequence_index: 2,
            front_sha: front,
            back_sha: Some(back),
            status: BackStatus::PairedConfirmed,
            flip: FlipModel::Manual,
            confidence: 1.0,
            blank: false,
            review: ReviewState::UserAdjusted,
            border: RetainedBorderIntent::TightContent,
            polygon: p2_shifted,
            output: (2400, 3600),
            alternatives: vec![],
        })?,
        geometry_record(GeometryParts {
            record_id: "geom_p3_rev1",
            revision: 1,
            logical_item_id: "item_P3",
            sequence_index: 3,
            front_sha: front,
            back_sha: Some(back),
            status: BackStatus::PairedBlank,
            flip: FlipModel::SheetHorizontal,
            confidence: 0.98,
            blank: true,
            review: ReviewState::Confirmed,
            border: RetainedBorderIntent::KeepPolaroidMount,
            polygon: p3,
            output: (2400, 2980),
            alternatives: vec![],
        })?,
    ]
    .into_iter()
    .map(|record| {
        record.validate().map_err(CoreError::Contract)?;
        Ok(record)
    })
    .collect()
}

pub fn render_records() -> Result<Vec<RenderRepairRecord>, CoreError> {
    let record = RenderRepairRecord {
        schema_version: SchemaVersion::of(RenderRepairRecord::SCHEMA),
        id: id("ren_p1_rev1")?,
        revision: revision(1)?,
        producer_version: producer("platenpus-color/0.1.0")?,
        logical_item_id: item("item_P1")?,
        immutable_original_ref: ImmutableOriginalRef {
            capture_id: id("cap_front_01")?,
            item_geometry_revision: revision(1)?,
            rgb_sha256: digest("33")?,
            ir_sha256: None,
        },
        working_space: WorkingSpace::LinearDisplayP3,
        film_physics: Some(FilmPhysics {
            polarity: Polarity::Positive,
            stock_medium: StockMedium::PrintReflective,
            film_base_tb: [0.96, 0.94, 0.87],
            density_formula: DensityFormula::RelativeToBase,
            noise_floor_epsilon: 0.0001,
            crosstalk_3x3: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
        }),
        ir_registration: None,
        operations: vec![Operation {
            op_name: "icc_transform_to_linear_p3".to_owned(),
            enabled: true,
            params: json!({"intent": "relative_colorimetric"}),
            model_or_algo_hash: "lcms2:2.16".to_owned(),
        }],
        repair_safety: RepairSafety {
            candidate_mask_sha256: None,
            actual_changed_mask_sha256: None,
            changed_fraction: 1.0,
            outside_mask_byte_identical: true,
            user_protected_regions_px: vec![],
            user_overrides: vec![],
        },
        output_artifacts: OutputArtifacts {
            master_rgb_tiff_sha256: digest("44")?,
            master_ir_tiff_sha256: None,
            master_icc_profile: "Display P3".to_owned(),
            preview_srgb_sha256: digest("55")?,
        },
    };
    record.validate().map_err(CoreError::Contract)?;
    Ok(vec![record])
}

fn digest(pair: &str) -> Result<Sha256Digest, CoreError> {
    Sha256Digest::from_hex(&pair.repeat(32)).map_err(CoreError::Contract)
}

fn date_assertion(parts: DateAssertionParts<'_>) -> Result<AssertionRecord, CoreError> {
    let record = AssertionRecord {
        schema_version: SchemaVersion::of(AssertionRecord::SCHEMA),
        id: id(parts.record_id)?,
        revision: revision(parts.record_revision)?,
        producer_version: producer(parts.record_producer)?,
        logical_item_id: item(parts.logical_item_id)?,
        subject_kind: SubjectKind::Item,
        field_name: parts.field,
        value: AssertionValue::Date {
            edtf: edtf(parts.date)?,
            precision: edtf(parts.date)?.precision(),
            human_label: parts.label.to_owned(),
        },
        evidence: Some(Evidence {
            side: EvidenceSide::Back,
            capture_id: id("cap_back_01")?,
            literal_transcription: Some(parts.transcription.to_owned()),
            region_px: Some(parts.region),
            coordinate_space: CoordinateSpace::CanonicalOriented,
        }),
        provenance: Provenance {
            asserted_by: parts.asserted_by,
            model_id: Some(parts.model.to_owned()),
            confidence: parts.confidence,
        },
        state: AssertionState::Confirmed,
        superseded_revision: None,
        conflicts_with_assertion_ids: parts
            .conflicts
            .iter()
            .map(|value| id(value))
            .collect::<Result<Vec<_>, CoreError>>()?,
    };
    record.validate().map_err(CoreError::Contract)?;
    Ok(record)
}

struct DateAssertionParts<'a> {
    record_id: &'a str,
    record_revision: u32,
    logical_item_id: &'a str,
    record_producer: &'a str,
    field: FieldName,
    date: &'a str,
    label: &'a str,
    transcription: &'a str,
    region: [f64; 4],
    asserted_by: AssertedBy,
    model: &'a str,
    confidence: f64,
    conflicts: Vec<&'a str>,
}

pub fn assertion_records() -> Result<Vec<AssertionRecord>, CoreError> {
    let mut records = vec![
        date_assertion(DateAssertionParts {
            record_id: "asrt_p1_date_handwriting",
            record_revision: 1,
            logical_item_id: "item_P1",
            record_producer: "platenpus-enrich/0.1.0",
            field: FieldName::ExposureDateEdtf,
            date: "1986-22",
            label: "Summer 1986",
            transcription: "Summer 1986, Bodrum - Grandpa & Deniz",
            region: [340.0, 1210.0, 1620.0, 1480.0],
            asserted_by: AssertedBy::VlmLocal,
            model: "qwen3-vl-4b-instruct-q4",
            confidence: 0.93,
            conflicts: vec!["asrt_p1_date_labstamp"],
        })?,
        date_assertion(DateAssertionParts {
            record_id: "asrt_p1_date_labstamp",
            record_revision: 1,
            logical_item_id: "item_P1",
            record_producer: "platenpus-enrich/0.1.0",
            field: FieldName::LabProcessingDateEdtf,
            date: "1986-09-04",
            label: "1986-09-04 (Lab print stamp)",
            transcription: "KODAK SEP 04 86",
            region: [1850.0, 2900.0, 2240.0, 3040.0],
            asserted_by: AssertedBy::OcrLocal,
            model: "apple-vision-accurate",
            confidence: 0.96,
            conflicts: vec!["asrt_p1_date_handwriting"],
        })?,
    ];
    records.extend(face_assertions()?);
    Ok(records)
}

struct FaceParts<'a> {
    record_id: &'a str,
    record_revision: u32,
    producer: &'a str,
    person: &'a str,
    display: &'a str,
    asserted_by: AssertedBy,
    model: Option<&'a str>,
    confidence: f64,
    state: AssertionState,
    superseded: Option<u32>,
    with_evidence: bool,
}

fn face_assertion(parts: FaceParts<'_>) -> Result<AssertionRecord, CoreError> {
    let record = AssertionRecord {
        schema_version: SchemaVersion::of(AssertionRecord::SCHEMA),
        id: id(parts.record_id)?,
        revision: revision(parts.record_revision)?,
        producer_version: producer(parts.producer)?,
        logical_item_id: item("item_P2")?,
        subject_kind: SubjectKind::FaceRegion,
        field_name: FieldName::PersonIdentity,
        value: AssertionValue::Person {
            local_person_id: platenpus_contracts::PersonId::new(parts.person)
                .map_err(CoreError::Contract)?,
            display_name: parts.display.to_owned(),
            box_px: [980.0, 740.0, 1340.0, 1180.0],
            coordinate_space: CoordinateSpace::CanonicalOriented,
        },
        evidence: if parts.with_evidence {
            Some(Evidence {
                side: EvidenceSide::Front,
                capture_id: id("cap_front_01")?,
                literal_transcription: None,
                region_px: Some([980.0, 740.0, 1340.0, 1180.0]),
                coordinate_space: CoordinateSpace::CanonicalOriented,
            })
        } else {
            None
        },
        provenance: Provenance {
            asserted_by: parts.asserted_by,
            model_id: parts.model.map(str::to_owned),
            confidence: parts.confidence,
        },
        state: parts.state,
        superseded_revision: parts.superseded.map(revision).transpose()?,
        conflicts_with_assertion_ids: vec![],
    };
    record.validate().map_err(CoreError::Contract)?;
    Ok(record)
}

fn face_assertions() -> Result<Vec<AssertionRecord>, CoreError> {
    Ok(vec![
        face_assertion(FaceParts {
            record_id: "asrt_p2_face_rev1",
            record_revision: 1,
            producer: "platenpus-enrich/0.1.0",
            person: "person_mehmet",
            display: "Mehmet Aydemir",
            asserted_by: AssertedBy::FaceCluster,
            model: Some("aurafaces-v1-onnx"),
            confidence: 0.64,
            state: AssertionState::Suggested,
            superseded: None,
            with_evidence: true,
        })?,
        face_assertion(FaceParts {
            record_id: "asrt_p2_face_rev2_reject",
            record_revision: 2,
            producer: "platenpus-cli/0.1.0",
            person: "person_mehmet",
            display: "Mehmet Aydemir",
            asserted_by: AssertedBy::User,
            model: None,
            confidence: 1.0,
            state: AssertionState::Rejected,
            superseded: Some(1),
            with_evidence: false,
        })?,
        face_assertion(FaceParts {
            record_id: "asrt_p2_face_rev3_assign",
            record_revision: 3,
            producer: "platenpus-cli/0.1.0",
            person: "person_ali",
            display: "Ali Aydemir",
            asserted_by: AssertedBy::User,
            model: None,
            confidence: 1.0,
            state: AssertionState::Confirmed,
            superseded: Some(2),
            with_evidence: false,
        })?,
    ])
}

fn destination() -> Result<Destination, CoreError> {
    Ok(Destination {
        kind: DestinationKind::GooglePhotos,
        target_id: "album_bodrum_1986".to_owned(),
        contract_version: "gphotos_v1_2026".to_owned(),
    })
}

fn policy() -> FieldProjectionPolicy {
    FieldProjectionPolicy {
        edtf_display_anchor_used: None,
        person_tags_to_keywords: false,
        back_handling: BackHandling::SeparateLinkedAsset,
        tz_inference_rule: TzInferenceRule::LocationDerivedDisclosed,
    }
}

fn refs() -> Result<ItemRevisionRefs, CoreError> {
    Ok(ItemRevisionRefs {
        geometry_rev: revision(2)?,
        render_rev: revision(1)?,
        assertion_revs: vec![revision(3)?],
    })
}

fn outcomes(pairs: &[(FieldTarget, FieldOutcome)]) -> BTreeMap<FieldTarget, FieldOutcome> {
    pairs.iter().copied().collect()
}

pub fn export_records() -> Result<Vec<ExportIntentAndReceipt>, CoreError> {
    let payload = digest("66")?;
    let lost = ExportIntentAndReceipt {
        schema_version: SchemaVersion::of(ExportIntentAndReceipt::SCHEMA),
        id: id("exp_gp_p2_attempt1")?,
        revision: revision(1)?,
        producer_version: producer("platenpus-export/0.1.0")?,
        attempt_id: "batch_exp_20261208_01".to_owned(),
        destination: destination()?,
        logical_item_id: item("item_P2")?,
        item_revision_refs: refs()?,
        field_projection_policy: policy(),
        side_selection: SideSelection::FrontPrimary,
        payload_sha256: payload.clone(),
        retained_payload_path: Some("archive/export_spool/exp_gp_p2_attempt1.jpg".to_owned()),
        status: ReceiptStatus::UncertainLostAck,
        remote_id: None,
        field_outcomes: outcomes(&[
            (FieldTarget::MediaBytes, FieldOutcome::Submitted),
            (FieldTarget::Date, FieldOutcome::Unobservable),
            (FieldTarget::Gps, FieldOutcome::Unobservable),
            (FieldTarget::MwgFaces, FieldOutcome::Unsupported),
        ]),
    };
    let reconciled = ExportIntentAndReceipt {
        schema_version: SchemaVersion::of(ExportIntentAndReceipt::SCHEMA),
        id: id("exp_gp_p2_attempt2_reconciled")?,
        revision: revision(2)?,
        producer_version: producer("platenpus-export/0.1.0")?,
        attempt_id: "batch_exp_20261208_02".to_owned(),
        destination: destination()?,
        logical_item_id: item("item_P2")?,
        item_revision_refs: refs()?,
        field_projection_policy: policy(),
        side_selection: SideSelection::FrontPrimary,
        payload_sha256: payload,
        retained_payload_path: Some("archive/export_spool/exp_gp_p2_attempt1.jpg".to_owned()),
        status: ReceiptStatus::Reconciled,
        remote_id: Some("GP_MEDIA_ITEM_987654".to_owned()),
        field_outcomes: outcomes(&[
            (FieldTarget::MediaBytes, FieldOutcome::Accepted),
            (FieldTarget::Date, FieldOutcome::VisibleSearchable),
            (FieldTarget::Gps, FieldOutcome::VisibleSearchable),
            (FieldTarget::Description, FieldOutcome::Accepted),
            (FieldTarget::MwgFaces, FieldOutcome::Unsupported),
        ]),
    };
    lost.validate().map_err(CoreError::Contract)?;
    reconciled.validate().map_err(CoreError::Contract)?;
    Ok(vec![lost, reconciled])
}

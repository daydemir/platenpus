use std::collections::{BTreeMap, BTreeSet};
use std::fs::OpenOptions;
use std::path::Path;

use platenpus_contracts::{
    AssertionRecord, AssertionState, AssertionValue, AttemptId, BackHandling, BackStatus,
    CaptureDigestRef, CaptureRecord, CoordinateSpace, Destination, DestinationKind,
    ExportIntentAndReceipt, FieldName, FieldOutcome, FieldProjectionPolicy, FieldTarget,
    FrontRegion, ItemGeometryRecord, ItemRevisionRefs, LogicalItemId, NonBlankText,
    OutputDimensions, PersonId, ProducerVersion, ReceiptStatus, RecordId, RectF64,
    RelativeAssetPath, RenderRepairRecord, Revision, Sha256Digest, SideSelection, UnitInterval,
    UtcTimestamp,
};
use platenpus_core::{
    Attachment, LedgerRecord, SidecarDir, append, hash_bytes, read_capture_plane, read_sidecar,
    records,
};
use serde::{Deserialize, Serialize};

use crate::accounting::{FIELD_TARGETS, field_outcomes_for};
use crate::back::project_back;
use crate::http::Exchange;
use crate::xmp::{FaceRegion, Gps, XmpMetadata, iso_date, render_xmp};
use crate::{ExportDestination, ExportError};

#[derive(Debug, Clone)]
pub struct ExportRequest {
    pub logical_item_id: LogicalItemId,
    pub attempt_id: AttemptId,
    pub destination: ExportDestination,
    pub side_selection: SideSelection,
    pub field_projection_policy: FieldProjectionPolicy,
    pub producer_version: ProducerVersion,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ExportReport {
    pub receipt: ExportIntentAndReceipt,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub(crate) enum MediaFormat {
    Png,
    Tiff,
    Jpeg,
}

impl MediaFormat {
    fn identify(bytes: &[u8]) -> Result<Self, ExportError> {
        match bytes {
            [137, b'P', b'N', b'G', 13, 10, 26, 10, ..] => Ok(Self::Png),
            [b'I', b'I', 42 | 43, 0, ..] | [b'M', b'M', 0, 42 | 43, ..] => Ok(Self::Tiff),
            [255, 216, 255, ..] => Ok(Self::Jpeg),
            _ => Err(ExportError::InvalidPayload),
        }
    }

    pub(crate) const fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Tiff => "tiff",
            Self::Jpeg => "jpg",
        }
    }

    pub(crate) const fn mime(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Tiff => "image/tiff",
            Self::Jpeg => "image/jpeg",
        }
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Media {
    pub format: MediaFormat,
    pub bytes: Vec<u8>,
    pub captured_at: UtcTimestamp,
}

impl Media {
    fn new(bytes: Vec<u8>, captured_at: UtcTimestamp) -> Result<Self, ExportError> {
        Ok(Self {
            format: MediaFormat::identify(&bytes)?,
            bytes,
            captured_at,
        })
    }
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Payload {
    pub backend: Sha256Digest,
    pub front: Option<Media>,
    pub back: Option<Media>,
    pub metadata: XmpMetadata,
}

impl Payload {
    pub(crate) fn primary(&self) -> Result<&Media, ExportError> {
        self.front
            .as_ref()
            .or(self.back.as_ref())
            .ok_or(ExportError::InvalidPayload)
    }
}

pub fn list_receipts(
    root: &Path,
    item: Option<&LogicalItemId>,
) -> Result<Vec<ExportIntentAndReceipt>, ExportError> {
    Ok(receipt_heads(records(root)?.iter(), item)
        .into_values()
        .collect())
}

type AttemptKey = (LogicalItemId, DestinationKind, NonBlankText, AttemptId);

fn receipt_heads<'a>(
    records: impl Iterator<Item = &'a LedgerRecord>,
    item: Option<&LogicalItemId>,
) -> BTreeMap<AttemptKey, ExportIntentAndReceipt> {
    records
        .filter_map(|record| match record {
            LedgerRecord::Export(receipt)
                if item.is_none_or(|item| item == &receipt.logical_item_id) =>
            {
                let key = (
                    receipt.logical_item_id.clone(),
                    receipt.destination.kind,
                    receipt.destination.target_id.clone(),
                    receipt.attempt_id.clone(),
                );
                Some((key, receipt.as_ref().clone()))
            }
            _ => None,
        })
        .collect()
}

pub(crate) fn artifact_stem(receipt: &ExportIntentAndReceipt) -> Result<String, ExportError> {
    let key = serde_json::to_vec(&(
        &receipt.attempt_id,
        &receipt.destination,
        &receipt.logical_item_id,
    ))
    .map_err(|_| ExportError::InvalidPayload)?;
    Ok(format!("export_{}", hash_bytes(&key).hex()))
}

fn revision_id(receipt: &ExportIntentAndReceipt) -> Result<RecordId, ExportError> {
    Ok(RecordId::new(format!(
        "{}_r{}",
        artifact_stem(receipt)?,
        receipt.revision.get()
    ))?)
}

fn next_revision(revision: Revision) -> Result<Revision, ExportError> {
    Ok(Revision::new(
        revision
            .get()
            .checked_add(1)
            .ok_or(ExportError::AttemptConflict)?,
    )?)
}

fn commit(
    root: &Path,
    receipt: &ExportIntentAndReceipt,
    attachments: &[Attachment],
) -> Result<(), ExportError> {
    append(
        root,
        LedgerRecord::Export(Box::new(receipt.clone())),
        attachments,
    )?;
    Ok(())
}

pub fn export_item(root: &Path, mut request: ExportRequest) -> Result<ExportReport, ExportError> {
    request.destination.resolve(root)?;
    let destination = &request.destination;
    let contract = destination.contract()?;
    destination.check_data(
        &serde_json::to_vec(&(
            &contract,
            &request.logical_item_id,
            &request.attempt_id,
            &request.producer_version,
            &request.field_projection_policy,
        ))
        .map_err(|_| ExportError::InvalidPayload)?,
    )?;

    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(root.join(".export.lock"))?;
    lock.lock()?;

    let archive = records(root)?;
    let receipts = receipt_heads(archive.iter(), Some(&request.logical_item_id));
    let same_target = |receipt: &&ExportIntentAndReceipt| {
        receipt.destination.kind == contract.kind
            && receipt.destination.target_id == contract.target_id
    };
    let previous = receipts
        .values()
        .filter(same_target)
        .find(|receipt| receipt.attempt_id == request.attempt_id);
    let (mut receipt, payload) = if let Some(previous) = previous {
        let path = previous
            .retained_payload_path
            .as_ref()
            .ok_or(ExportError::InvalidPayload)?;
        let bytes = read_sidecar(
            root,
            SidecarDir::ExportSpool,
            path,
            &previous.payload_sha256,
        )?;
        let payload: Payload =
            serde_json::from_slice(&bytes).map_err(|_| ExportError::InvalidPayload)?;
        if payload.backend != destination.identity() {
            return Err(ExportError::DestinationConflict);
        }
        destination.check_data(&bytes)?;
        if previous.side_selection != request.side_selection
            || previous.field_projection_policy != request.field_projection_policy
            || previous.destination != contract
        {
            return Err(ExportError::AttemptConflict);
        }
        if previous.status.is_settled() {
            destination.check_receipt(previous)?;
            return Ok(ExportReport {
                receipt: previous.clone(),
            });
        }
        if !matches!(
            previous.status,
            ReceiptStatus::Submitted
                | ReceiptStatus::UncertainLostAck
                | ReceiptStatus::FailedRetryable
        ) {
            return Err(ExportError::AttemptConflict);
        }
        destination.validate(
            previous.side_selection,
            previous.field_projection_policy.back_handling,
        )?;
        (previous.clone(), payload)
    } else {
        let prior_projection = receipts
            .values()
            .filter(same_target)
            .any(|receipt| receipt.side_selection == request.side_selection);
        if prior_projection {
            return Err(ExportError::AttemptConflict);
        }
        destination.validate(
            request.side_selection,
            request.field_projection_policy.back_handling,
        )?;
        let source = Source::load(archive, &request.logical_item_id)?;
        let payload = source.project(root, &request, destination.identity())?;
        let bytes = serde_json::to_vec(&payload).map_err(|_| ExportError::InvalidPayload)?;
        destination.check_data(&bytes)?;
        for media in payload.front.iter().chain(&payload.back) {
            destination.check_data(&media.bytes)?;
        }
        let receipt = intent(&request, contract, &source, &bytes)?;
        destination.check_receipt(&receipt)?;
        commit(
            root,
            &receipt,
            &[Attachment::from_bytes(SidecarDir::ExportSpool, bytes)],
        )?;
        (receipt, payload)
    };

    let found = match &receipt.remote_id {
        Some(id) => Some(id.clone()),
        None if previous.is_some() && receipt.status != ReceiptStatus::FailedRetryable => {
            destination.reconcile(&receipt, &payload)?
        }
        None => None,
    };
    let (ack, status) = if let Some(id) = found {
        (Exchange::Ack(id), ReceiptStatus::Reconciled)
    } else {
        let ack = match destination.submit(&receipt, &payload) {
            Err(
                error @ (ExportError::Rejected(_)
                | ExportError::RejectedItem(_)
                | ExportError::Transport),
            ) => {
                receipt.status = match error {
                    ExportError::Rejected(408 | 425 | 429 | 500..=599)
                    | ExportError::RejectedItem(4 | 8 | 10 | 13 | 14)
                    | ExportError::Transport => ReceiptStatus::FailedRetryable,
                    _ => ReceiptStatus::FailedTerminal,
                };
                advance(root, destination, &mut receipt)?;
                return Err(error);
            }
            result => result?,
        };
        (ack, ReceiptStatus::Succeeded)
    };

    let ack = match ack {
        Exchange::Ack(id) => {
            if receipt.destination.kind == DestinationKind::Immich && receipt.remote_id.is_none() {
                receipt.remote_id = Some(id.clone());
                receipt.status = ReceiptStatus::Submitted;
                receipt
                    .field_outcomes
                    .insert(FieldTarget::MediaBytes, FieldOutcome::Accepted);
                advance(root, destination, &mut receipt)?;
            }
            destination.finish(root, &id, &receipt, &payload)?
        }
        Exchange::LostAck => Exchange::LostAck,
    };
    match ack {
        Exchange::Ack(id) => {
            receipt.status = status;
            receipt.remote_id = Some(id);
            receipt.field_outcomes = field_outcomes_for(
                receipt.destination.kind,
                &payload.metadata,
                &receipt.field_projection_policy,
                receipt.side_selection,
            );
        }
        Exchange::LostAck if receipt.status == ReceiptStatus::UncertainLostAck => {
            return Ok(ExportReport { receipt });
        }
        Exchange::LostAck => receipt.status = ReceiptStatus::UncertainLostAck,
    }
    advance(root, destination, &mut receipt)?;
    Ok(ExportReport { receipt })
}

fn advance(
    root: &Path,
    destination: &ExportDestination,
    receipt: &mut ExportIntentAndReceipt,
) -> Result<(), ExportError> {
    receipt.revision = next_revision(receipt.revision)?;
    receipt.id = revision_id(receipt)?;
    destination.check_receipt(receipt)?;
    commit(root, receipt, &[])
}

fn intent(
    request: &ExportRequest,
    destination: Destination,
    source: &Source,
    bytes: &[u8],
) -> Result<ExportIntentAndReceipt, ExportError> {
    let payload_sha256 = hash_bytes(bytes);
    let retained_payload_path = RelativeAssetPath::new(format!(
        "{}/{}",
        SidecarDir::ExportSpool.name(),
        payload_sha256.hex()
    ))?;
    let mut receipt = ExportIntentAndReceipt {
        schema_version: ExportIntentAndReceipt::SCHEMA,
        id: RecordId::new("export")?,
        revision: Revision::FIRST,
        producer_version: request.producer_version.clone(),
        attempt_id: request.attempt_id.clone(),
        destination,
        logical_item_id: request.logical_item_id.clone(),
        item_revision_refs: ItemRevisionRefs {
            geometry_rev: source.geometry.revision,
            render_rev: source.render.revision,
            assertion_revs: source.assertions.iter().map(|head| head.revision).collect(),
        },
        field_projection_policy: request.field_projection_policy.clone(),
        side_selection: request.side_selection,
        payload_sha256,
        retained_payload_path: Some(retained_payload_path),
        status: ReceiptStatus::Submitted,
        remote_id: None,
        field_outcomes: FIELD_TARGETS
            .into_iter()
            .map(|field| {
                let outcome = if field == FieldTarget::MediaBytes {
                    FieldOutcome::Submitted
                } else {
                    FieldOutcome::Unobservable
                };
                (field, outcome)
            })
            .collect(),
    };
    receipt.id = revision_id(&receipt)?;
    Ok(receipt)
}

struct Source {
    geometry: ItemGeometryRecord,
    render: RenderRepairRecord,
    assertions: Vec<AssertionRecord>,
    captures: BTreeMap<RecordId, Box<CaptureRecord>>,
}

impl Source {
    fn load(records: Vec<LedgerRecord>, item: &LogicalItemId) -> Result<Self, ExportError> {
        let mut geometry = None;
        let mut render = None;
        let mut assertions = BTreeMap::new();
        let mut captures = BTreeMap::new();
        for record in records {
            match record {
                LedgerRecord::Geometry(record) if &record.logical_item_id == item => {
                    geometry = Some(*record)
                }
                LedgerRecord::Render(record) if &record.logical_item_id == item => {
                    render = Some(*record)
                }
                LedgerRecord::Assertion(record) if &record.logical_item_id == item => {
                    assertions.insert(record.key(), *record);
                }
                LedgerRecord::Capture(record) => {
                    captures.insert(record.id.clone(), record);
                }
                _ => {}
            }
        }
        let geometry = geometry.ok_or(ExportError::MissingRender)?;
        let render = render
            .filter(|render| {
                render.immutable_original_ref.item_geometry_revision == geometry.revision
            })
            .ok_or(ExportError::MissingRender)?;
        let assertions = assertions
            .into_values()
            .filter(|head| head.state == AssertionState::Confirmed)
            .collect();
        Ok(Self {
            geometry,
            render,
            assertions,
            captures,
        })
    }

    fn capture(&self, id: &RecordId) -> Result<&CaptureRecord, ExportError> {
        self.captures
            .get(id)
            .map(Box::as_ref)
            .ok_or(ExportError::InvalidPayload)
    }

    fn back_association_invalid(&self) -> bool {
        self.geometry.is_self_paired()
            || self
                .geometry
                .back_association
                .capture
                .as_ref()
                .is_some_and(|back| {
                    self.captures
                        .get(&back.capture_id)
                        .is_some_and(|capture| !capture.physical_side.allows_back())
                })
    }

    fn valid_confirmed_back(&self) -> Option<&CaptureDigestRef> {
        (!self.back_association_invalid())
            .then(|| self.geometry.confirmed_back_capture())
            .flatten()
    }

    fn project(
        &self,
        root: &Path,
        request: &ExportRequest,
        backend: Sha256Digest,
    ) -> Result<Payload, ExportError> {
        let explicit_back = matches!(
            request.side_selection,
            SideSelection::BothSeparateAssets | SideSelection::BackSecondary
        );
        let back_only = request.side_selection == SideSelection::BackSecondary;
        let projects_back = explicit_back
            || request.field_projection_policy.back_handling == BackHandling::SeparateLinkedAsset;
        let back = if projects_back {
            if self.back_association_invalid() {
                return Err(ExportError::InvalidProjection);
            }
            match self.valid_confirmed_back() {
                Some(reference) => {
                    let capture = self.capture(&reference.capture_id)?;
                    let plane = capture
                        .channel_planes
                        .iter()
                        .find(|plane| plane.role.is_primary() && plane.sha256 == reference.sha256)
                        .ok_or(ExportError::InvalidPayload)?;
                    let association = &self.geometry.back_association;
                    let bytes = project_back(
                        read_capture_plane(root, plane)?,
                        association.polygon_px.as_deref(),
                        association.rotation_deg.map(|angle| angle.get()),
                    )?;
                    Some(Media::new(bytes, capture.captured_at_utc)?)
                }
                None => {
                    if self.geometry.back_association.capture.is_some()
                        || self.geometry.back_association.status == BackStatus::Ambiguous
                    {
                        return Err(ExportError::UnconfirmedBackAssociation);
                    }
                    if explicit_back {
                        return Err(ExportError::InvalidProjection);
                    }
                    None
                }
            }
        } else {
            None
        };
        let front = if back_only {
            None
        } else {
            let front = self
                .geometry
                .front_region
                .as_ref()
                .ok_or(ExportError::MissingRender)?;
            if front.capture.capture_id != self.render.immutable_original_ref.capture_id
                || front.capture.sha256 != self.render.immutable_original_ref.rgb_sha256
            {
                return Err(ExportError::MissingRender);
            }
            let path = self
                .render
                .preview_path
                .as_ref()
                .ok_or(ExportError::MissingRender)?;
            let bytes = read_sidecar(
                root,
                SidecarDir::Preview,
                path,
                &self.render.output_artifacts.preview_srgb_sha256,
            )?;
            Some(Media::new(
                bytes,
                self.capture(&front.capture.capture_id)?.captured_at_utc,
            )?)
        };
        let metadata = self.metadata(front.is_some(), &request.field_projection_policy)?;
        render_xmp(&metadata)?;
        Ok(Payload {
            backend,
            front,
            back,
            metadata,
        })
    }

    fn metadata(
        &self,
        front: bool,
        policy: &FieldProjectionPolicy,
    ) -> Result<XmpMetadata, ExportError> {
        let mut metadata = XmpMetadata::default();
        let mut keywords = BTreeSet::new();
        let confirmed_back = self.valid_confirmed_back();
        for record in &self.assertions {
            let back_sourced = record.field_name == FieldName::BackAddressText
                || record.evidence.as_ref().is_some_and(|evidence| {
                    evidence.side == platenpus_contracts::EvidenceSide::Back
                });
            if back_sourced {
                let allowed = confirmed_back.is_some_and(|back| {
                    record
                        .evidence
                        .as_ref()
                        .is_none_or(|evidence| evidence.capture_id == back.capture_id)
                });
                if !allowed {
                    continue;
                }
            }
            match (record.field_name, &record.value) {
                (FieldName::ExposureDateEdtf, AssertionValue::Date { edtf, .. }) if front => {
                    metadata.edtf = Some(edtf.clone());
                }
                (
                    FieldName::DepictedPlace,
                    AssertionValue::Place {
                        place_label,
                        lat,
                        lon,
                        iptc_hierarchy,
                        ..
                    },
                ) if front => {
                    metadata.gps = Some(Gps {
                        lat: *lat,
                        lon: *lon,
                        location: place_label.clone(),
                        country: iptc_hierarchy.first().cloned(),
                        city: iptc_hierarchy
                            .last()
                            .filter(|_| iptc_hierarchy.len() > 1)
                            .cloned(),
                    });
                }
                (FieldName::CaptionText, AssertionValue::Text { text }) if front => {
                    metadata.description = Some(text.clone());
                }
                (FieldName::BackAddressText, AssertionValue::Text { text }) => {
                    metadata.back_transcription = Some(text.clone());
                }
                (
                    FieldName::PersonIdentity,
                    AssertionValue::Person {
                        display_name,
                        local_person_id,
                        box_px,
                        coordinate_space,
                        ..
                    },
                ) if front
                    && record.evidence.as_ref().is_none_or(|evidence| {
                        evidence.side == platenpus_contracts::EvidenceSide::Front
                    }) =>
                {
                    let region = self
                        .geometry
                        .front_region
                        .as_ref()
                        .ok_or(ExportError::InvalidProjection)?;
                    let dimensions = region
                        .output_dimensions_px
                        .ok_or(ExportError::InvalidProjection)?;
                    metadata.face_regions.push(face_region(
                        display_name,
                        local_person_id,
                        *box_px,
                        *coordinate_space,
                        region,
                        dimensions,
                    )?);
                    metadata.face_dimensions = Some(dimensions);
                    if policy.person_tags_to_keywords {
                        keywords.insert(display_name.clone());
                    }
                }
                _ => {}
            }
        }
        if let Some(anchor) = &policy.edtf_display_anchor_used
            && (iso_date(anchor).is_none()
                || metadata
                    .edtf
                    .as_ref()
                    .is_none_or(|date| iso_date(date).is_some()))
        {
            return Err(ExportError::InvalidProjection);
        }
        metadata.keywords = keywords.into_iter().collect();
        Ok(metadata)
    }
}

fn face_region(
    name: &NonBlankText,
    local_person_id: &PersonId,
    bounds: RectF64,
    space: CoordinateSpace,
    region: &FrontRegion,
    dimensions: OutputDimensions,
) -> Result<FaceRegion, ExportError> {
    let [mut x0, mut y0, mut x1, mut y1] = bounds.into();
    if space == CoordinateSpace::SourceRaw {
        let [a, b, c, d, e, f, g, h, i] = region.source_to_canonical_3x3.into();
        if [g, h, i] != [0.0, 0.0, 1.0] {
            return Err(ExportError::InvalidProjection);
        }
        let mapped = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
            .map(|(x, y)| (a * x + b * y + c, d * x + e * y + f));
        x0 = mapped
            .iter()
            .map(|point| point.0)
            .fold(f64::INFINITY, f64::min);
        y0 = mapped
            .iter()
            .map(|point| point.1)
            .fold(f64::INFINITY, f64::min);
        x1 = mapped
            .iter()
            .map(|point| point.0)
            .fold(f64::NEG_INFINITY, f64::max);
        y1 = mapped
            .iter()
            .map(|point| point.1)
            .fold(f64::NEG_INFINITY, f64::max);
    }
    let (w, h) = (
        f64::from(dimensions.width.get()),
        f64::from(dimensions.height.get()),
    );
    if x0 < 0.0 || y0 < 0.0 || x1 > w || y1 > h || x0 >= x1 || y0 >= y1 {
        return Err(ExportError::InvalidProjection);
    }
    Ok(FaceRegion {
        name: name.clone(),
        local_person_id: Some(local_person_id.clone()),
        x: UnitInterval::new((x0 + x1) / (2.0 * w))?,
        y: UnitInterval::new((y0 + y1) / (2.0 * h))?,
        width: UnitInterval::new((x1 - x0) / w)?,
        height: UnitInterval::new((y1 - y0) / h)?,
    })
}

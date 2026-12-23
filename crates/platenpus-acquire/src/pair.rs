use image::RgbImage;
use platenpus_contracts::{
    BackAssociation, BackStatus, CandidateAlternative, CaptureDigestRef, Finite, FlipModel,
    FrontRegion, ItemGeometryRecord, ItemKind, LogicalItemId, NonBlankText, NonNegativeFinite,
    PointPx, ProducerVersion, RecordId, ReviewState, Revision, Sha256Digest, UnitInterval,
};
use platenpus_core::{
    LedgerRecord, SealedReceipt, append_at, append_batch_at, back_geometry_heads, capture_asset,
    geometry_head, geometry_heads, ledger_head, status,
};
use serde::Serialize;
use std::collections::BTreeSet;
use std::path::Path;

use crate::error::{AcquireError, PairAssociationFault, PairConfirmationFault, PairSideRole};
use crate::split::{
    AmbiguityReason, RegionCandidate, SplitOptions, SplitStatus, bounding_box_iou, decode_rgb,
    detect_regions, unique_overlaps,
};

#[derive(Debug, Clone, PartialEq)]
pub struct PairOptions {
    pub flip_model: FlipModel,
    pub split: SplitOptions,
    pub max_match_cost: NonNegativeFinite,
    pub ambiguity_margin: NonNegativeFinite,
    pub blank_std_threshold: NonNegativeFinite,
    pub blank_edge_threshold: NonNegativeFinite,
}

impl PairOptions {
    pub const DEFAULT: Self = Self {
        flip_model: FlipModel::Duplex,
        split: SplitOptions::DEFAULT,
        max_match_cost: NonNegativeFinite::ratio::<3, 10>(),
        ambiguity_margin: NonNegativeFinite::ratio::<3, 100>(),
        blank_std_threshold: NonNegativeFinite::ratio::<4, 1>(),
        blank_edge_threshold: NonNegativeFinite::ratio::<3, 1>(),
    };
}

impl Default for PairOptions {
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PairAssignment {
    pub logical_item_id: LogicalItemId,
    pub superseded_id: RecordId,
    pub superseded_revision: Revision,
    pub status: BackStatus,
    pub back_region_index: Option<usize>,
    pub cost: Option<f64>,
    pub confidence: Option<UnitInterval>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PairReport {
    pub flip_model: FlipModel,
    pub assignments: Vec<PairAssignment>,
    pub orphan_backs: Vec<usize>,
    pub receipts: Vec<SealedReceipt>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfirmPairRequest {
    pub logical_item_id: LogicalItemId,
    pub expected_geometry_revision: Revision,
    pub back_capture_id: RecordId,
    pub back_sha256: Sha256Digest,
    pub producer_version: ProducerVersion,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ConfirmPairReport {
    pub logical_item_id: LogicalItemId,
    pub previous_revision: Revision,
    pub confirmed_revision: Revision,
    pub back_capture_id: RecordId,
    pub back_sha256: Sha256Digest,
    pub status: BackStatus,
    pub review_state: ReviewState,
    pub receipt: SealedReceipt,
}

pub fn pair_captures(
    root: &Path,
    front_capture_id: &RecordId,
    back_capture_id: &RecordId,
    options: &PairOptions,
    producer_version: &ProducerVersion,
) -> Result<PairReport, AcquireError> {
    if front_capture_id == back_capture_id {
        return Err(AcquireError::SameCapturePair {
            capture_id: front_capture_id.clone(),
        });
    }
    if matches!(options.flip_model, FlipModel::None | FlipModel::Manual) {
        return Err(AcquireError::UnsupportedFlipModel {
            flip_model: options.flip_model,
        });
    }
    let observed_head = ledger_head(root)?;
    let front_asset = capture_asset(root, front_capture_id)?;
    let back_asset = capture_asset(root, back_capture_id)?;
    if !front_asset.record.physical_side.allows_front() {
        return Err(AcquireError::InvalidPairSide {
            role: PairSideRole::Front,
            capture_id: front_capture_id.clone(),
            side: front_asset.record.physical_side,
        });
    }
    if !back_asset.record.physical_side.allows_back() {
        return Err(AcquireError::InvalidPairSide {
            role: PairSideRole::Back,
            capture_id: back_capture_id.clone(),
            side: back_asset.record.physical_side,
        });
    }
    if front_asset.record.batch_id != back_asset.record.batch_id {
        return Err(AcquireError::CrossBatchPair {
            front_capture_id: front_capture_id.clone(),
            front_batch_id: front_asset.record.batch_id.clone(),
            back_capture_id: back_capture_id.clone(),
            back_batch_id: back_asset.record.batch_id.clone(),
        });
    }
    let fronts = geometry_heads(root, front_capture_id)?;
    if fronts.iter().all(|record| record.front_region.is_none()) {
        return Err(AcquireError::MissingGeometry {
            capture_id: front_capture_id.clone(),
        });
    }
    let back_heads = back_geometry_heads(root, back_capture_id)?;
    let cut = options.split.cut;
    match cut {
        Some(_) => {
            let count = existing_cut_associations(&fronts, &back_heads);
            if count > 0 {
                return Err(PairAssociationFault::ExistingAssociations { count }.into());
            }
        }
        None => {
            let count = protected_associations(&fronts, &back_heads);
            if count > 0 {
                return Err(PairAssociationFault::ProtectedAssociations { count }.into());
            }
        }
    }
    let front_image = decode_rgb(&front_asset.bytes)?;
    let back_image = decode_rgb(&back_asset.bytes)?;
    let back_regions = detect_regions(&back_image, None, &options.split)?;
    if cut.is_none() {
        let existing = back_heads
            .iter()
            .filter(|head| {
                head.back_association
                    .capture
                    .as_ref()
                    .is_some_and(|capture| &capture.capture_id == back_capture_id)
            })
            .filter_map(|head| head.back_association.polygon_px.as_deref())
            .collect::<Vec<_>>();
        let count = collapsed_back_regions(&back_regions, &existing);
        if count > 0 {
            return Err(PairAssociationFault::CutBackCollapse { count }.into());
        }
    }
    let back_capture = CaptureDigestRef {
        capture_id: back_capture_id.clone(),
        sha256: back_asset.digest.clone(),
    };
    let detected = back_regions
        .iter()
        .enumerate()
        .filter(|(_, region)| region.status == SplitStatus::Detected)
        .collect::<Vec<_>>();
    let templates = fronts
        .iter()
        .filter_map(|record| record.front_region.as_ref().map(|region| (record, region)))
        .collect::<Vec<_>>();
    let diagonal = f64::from(back_image.width())
        .hypot(f64::from(back_image.height()))
        .max(1.0);
    let scale_x = f64::from(back_image.width()) / f64::from(front_image.width());
    let scale_y = f64::from(back_image.height()) / f64::from(front_image.height());
    let project = |point| {
        let [x, y] = mirror(
            options.flip_model,
            f64::from(front_image.width()),
            f64::from(front_image.height()),
            point,
        );
        [x * scale_x, y * scale_y]
    };
    let costs = templates
        .iter()
        .map(|(_, region)| {
            let mirrored = project(polygon_centroid(&region.polygon_px));
            let extent = front_extent(region) * (scale_x * scale_y).sqrt();
            detected
                .iter()
                .map(|(_, candidate)| pair_cost(mirrored, extent, candidate, diagonal))
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let matched = assign(&costs);
    let decisions = (0..templates.len())
        .map(|row| decide(row, &costs, &matched, options))
        .collect::<Vec<_>>();
    if cut.is_some() {
        let cut_columns = detected
            .iter()
            .enumerate()
            .filter(|(_, (_, region))| region.from_cut)
            .map(|(column, _)| column)
            .collect::<Vec<_>>();
        let [first, second] = cut_columns.as_slice() else {
            return Err(PairAssociationFault::UnpairedCutHalf.into());
        };
        let ambiguous = decisions.iter().any(|decision| match decision {
            Decision::Ambiguous { columns } => columns.contains(first) || columns.contains(second),
            _ => false,
        });
        if ambiguous {
            return Err(PairAssociationFault::AmbiguousCutHalf.into());
        }
        let matched_columns = decisions
            .iter()
            .filter_map(|decision| match decision {
                Decision::Matched { column, .. } => Some(*column),
                _ => None,
            })
            .collect::<Vec<_>>();
        let paired = [*first, *second]
            .iter()
            .all(|cut_column| matched_columns.contains(cut_column));
        if !paired {
            return Err(PairAssociationFault::UnpairedCutHalf.into());
        }
    }
    let mut used = vec![false; back_regions.len()];
    let mut records = Vec::new();
    let mut assignments = Vec::new();
    for (row, decision) in decisions.into_iter().enumerate() {
        let (record, region) = templates[row];
        let mut back_association = BackAssociation {
            status: BackStatus::Unmatched,
            capture: None,
            polygon_px: None,
            rotation_deg: None,
            pair_confidence: None,
            flip_model_used: options.flip_model,
            candidate_alternatives: Vec::new(),
        };
        let mut region_index = None;
        let mut match_cost = None;
        match decision {
            Decision::Matched { column, cost } => {
                let index = detected[column].0;
                let candidate = &back_regions[index];
                used[index] = true;
                region_index = Some(index);
                match_cost = Some(cost);
                back_association.status = if is_blank(&back_image, &candidate.polygon_px, options) {
                    BackStatus::PairedBlank
                } else {
                    BackStatus::PairedAuto
                };
                back_association.capture = Some(back_capture.clone());
                back_association.polygon_px = Some(candidate.polygon_px.clone());
                back_association.rotation_deg = Some(Finite::new(candidate.rotation_deg)?);
                back_association.pair_confidence = Some(confidence(cost)?);
            }
            Decision::Ambiguous { columns } => {
                back_association.status = BackStatus::Ambiguous;
                back_association.candidate_alternatives =
                    alternatives(&back_capture, &detected, &columns)?;
            }
            Decision::NoCandidate
                if matches!(
                    options.flip_model,
                    FlipModel::SheetHorizontal
                        | FlipModel::SheetVertical
                        | FlipModel::IndividualInPlace
                        | FlipModel::Duplex
                ) =>
            {
                let polygon = region
                    .polygon_px
                    .iter()
                    .map(|point| PointPx::try_from(project((*point).into())))
                    .collect::<Result<Vec<_>, _>>()?;
                if !crate::split::polygon_within_bounds(
                    &polygon,
                    back_image.width(),
                    back_image.height(),
                ) {
                    back_association.status = BackStatus::Ambiguous;
                    back_association
                        .candidate_alternatives
                        .push(CandidateAlternative {
                            capture_id: back_capture.capture_id.clone(),
                            reason: NonBlankText::new(
                                "projected front region extends outside back capture bounds",
                            )?,
                            back_region_index: None,
                            polygon_px: Some(polygon),
                        });
                } else if let Some((index, candidate)) =
                    back_regions.iter().enumerate().find(|(_, candidate)| {
                        candidate.status == SplitStatus::Ambiguous
                            && bounding_box_iou(&polygon, &candidate.polygon_px) > 0.0
                    })
                {
                    back_association.status = BackStatus::Ambiguous;
                    back_association.candidate_alternatives.push(CandidateAlternative {
                        capture_id: back_capture.capture_id.clone(),
                        reason: NonBlankText::new(format!(
                            "ambiguous back region {index} ({}) overlaps projected front region",
                            candidate.reason.map_or("ambiguous", AmbiguityReason::as_str)
                        ))?,
                        back_region_index: Some(index),
                        polygon_px: Some(candidate.polygon_px.clone()),
                    });
                } else if is_blank(&back_image, &polygon, options) {
                    back_association.status = BackStatus::PairedBlank;
                    back_association.capture = Some(back_capture.clone());
                    back_association.polygon_px = Some(polygon);
                } else {
                    back_association.status = BackStatus::Ambiguous;
                    back_association.candidate_alternatives.push(CandidateAlternative {
                        capture_id: back_capture.capture_id.clone(),
                        reason: NonBlankText::new("content in projected front region without segmented back candidate")?,
                        back_region_index: None,
                        polygon_px: Some(polygon),
                    });
                }
            }
            Decision::NoCandidate => {}
        }
        let assignment = PairAssignment {
            logical_item_id: record.logical_item_id.clone(),
            superseded_id: record.id.clone(),
            superseded_revision: record.revision,
            status: back_association.status,
            back_region_index: region_index,
            cost: match_cost,
            confidence: back_association.pair_confidence,
        };
        let revised = revised_record(record, back_association, producer_version)?;
        records.push(LedgerRecord::Geometry(Box::new(revised)));
        assignments.push(assignment);
    }
    let orphan_heads = back_heads
        .into_iter()
        .filter(|head| head.item_kind == ItemKind::OrphanBack)
        .collect::<Vec<_>>();
    let prior = orphan_heads
        .iter()
        .map(|head| {
            head.back_association
                .polygon_px
                .as_deref()
                .unwrap_or_default()
        })
        .collect::<Vec<_>>();
    let matches = unique_overlaps(
        back_regions
            .iter()
            .map(|region| region.polygon_px.as_slice()),
        &prior,
    );
    let mut retained = vec![false; orphan_heads.len()];
    let mut taken = status(root)?.logical_item_ids.into_iter().collect();
    let mut orphan_backs = Vec::new();
    for (index, (candidate, matched)) in back_regions.iter().zip(matches).enumerate() {
        if used[index] {
            continue;
        }
        let logical_item_id = match matched {
            Some(previous) => {
                retained[previous] = true;
                orphan_heads[previous].logical_item_id.clone()
            }
            None => crate::fresh_item_id(&format!("{}-orphan", back_capture_id), &mut taken)?,
        };
        let mut orphan = orphan_record(
            index,
            logical_item_id,
            candidate,
            &back_capture,
            options,
            producer_version,
        )?;
        if let Some(previous) = matched {
            orphan = crate::supersede_geometry(orphan, &orphan_heads[previous])?;
        }
        records.push(LedgerRecord::Geometry(Box::new(orphan)));
        orphan_backs.push(index);
    }
    for (head, retained) in orphan_heads.iter().zip(retained) {
        if !retained {
            let retired = revised_record(head, BackAssociation::none_captured(), producer_version)?;
            records.push(LedgerRecord::Geometry(Box::new(retired)));
        }
    }
    Ok(PairReport {
        flip_model: options.flip_model,
        assignments,
        orphan_backs,
        receipts: append_batch_at(root, observed_head.as_ref(), records)?,
    })
}

fn existing_cut_associations(
    fronts: &[ItemGeometryRecord],
    back_heads: &[ItemGeometryRecord],
) -> usize {
    let mut ids = BTreeSet::new();
    for head in fronts {
        if head.back_association != BackAssociation::none_captured()
            || head.review_state != ReviewState::Suggested
        {
            ids.insert(head.logical_item_id.clone());
        }
    }
    for head in back_heads {
        ids.insert(head.logical_item_id.clone());
    }
    ids.len()
}

fn protected_associations(
    fronts: &[ItemGeometryRecord],
    back_heads: &[ItemGeometryRecord],
) -> usize {
    let mut ids = BTreeSet::new();
    for head in fronts.iter().chain(back_heads) {
        if head.review_state != ReviewState::Suggested
            || head.back_association.status == BackStatus::PairedConfirmed
        {
            ids.insert(head.logical_item_id.clone());
        }
    }
    ids.len()
}

fn collapsed_back_regions(back_regions: &[RegionCandidate], existing: &[&[PointPx]]) -> usize {
    if existing.len() < 2 {
        return 0;
    }
    back_regions
        .iter()
        .filter(|region| {
            existing
                .iter()
                .filter(|polygon| bounding_box_iou(&region.polygon_px, polygon) > 0.0)
                .count()
                > 1
        })
        .count()
}

pub fn confirm_pair(
    root: &Path,
    request: &ConfirmPairRequest,
) -> Result<ConfirmPairReport, AcquireError> {
    let rejected = |fault| AcquireError::PairConfirmationRejected { fault };
    let observed_head = ledger_head(root)?;
    let head = geometry_head(root, &request.logical_item_id)?
        .ok_or_else(|| rejected(PairConfirmationFault::MissingItem))?;
    if head.revision != request.expected_geometry_revision {
        return Err(rejected(PairConfirmationFault::StaleGeometryRevision {
            expected: request.expected_geometry_revision,
            actual: head.revision,
        }));
    }
    let front = head
        .front_region
        .as_ref()
        .ok_or_else(|| rejected(PairConfirmationFault::NotFrontItem))?;
    if front.capture.capture_id == request.back_capture_id {
        return Err(rejected(PairConfirmationFault::SameCapture {
            capture_id: request.back_capture_id.clone(),
        }));
    }
    let paired = head
        .back_association
        .capture
        .as_ref()
        .filter(|_| head.back_association.status.pairs_a_front())
        .ok_or_else(|| {
            rejected(PairConfirmationFault::NoPairedBack {
                status: head.back_association.status,
            })
        })?;
    if paired.capture_id != request.back_capture_id {
        return Err(rejected(PairConfirmationFault::BackCaptureMismatch {
            expected: request.back_capture_id.clone(),
            actual: paired.capture_id.clone(),
        }));
    }
    if paired.sha256 != request.back_sha256 {
        return Err(rejected(PairConfirmationFault::BackDigestMismatch));
    }
    let front_asset = capture_asset(root, &front.capture.capture_id)?;
    let back_asset = capture_asset(root, &request.back_capture_id)?;
    if !front_asset.record.physical_side.allows_front() {
        return Err(AcquireError::InvalidPairSide {
            role: PairSideRole::Front,
            capture_id: front.capture.capture_id.clone(),
            side: front_asset.record.physical_side,
        });
    }
    if !back_asset.record.physical_side.allows_back() {
        return Err(AcquireError::InvalidPairSide {
            role: PairSideRole::Back,
            capture_id: request.back_capture_id.clone(),
            side: back_asset.record.physical_side,
        });
    }
    if back_asset.digest != request.back_sha256 {
        return Err(rejected(PairConfirmationFault::BackDigestMismatch));
    }
    let mut revised = head.clone();
    revised.producer_version = request.producer_version.clone();
    revised.review_state = ReviewState::Confirmed;
    revised.back_association.status = match revised.back_association.status {
        BackStatus::PairedAuto => BackStatus::PairedConfirmed,
        other => other,
    };
    let revised = crate::supersede_geometry(revised, &head)?;
    let confirmed_revision = revised.revision;
    let status = revised.back_association.status;
    let review_state = revised.review_state;
    let receipt = append_at(
        root,
        observed_head.as_ref(),
        LedgerRecord::Geometry(Box::new(revised)),
        &[],
    )?;
    Ok(ConfirmPairReport {
        logical_item_id: head.logical_item_id,
        previous_revision: head.revision,
        confirmed_revision,
        back_capture_id: request.back_capture_id.clone(),
        back_sha256: request.back_sha256.clone(),
        status,
        review_state,
        receipt,
    })
}

enum Decision {
    Matched { column: usize, cost: f64 },
    Ambiguous { columns: Vec<usize> },
    NoCandidate,
}

fn decide(
    row: usize,
    costs: &[Vec<f64>],
    matched: &[Option<usize>],
    options: &PairOptions,
) -> Decision {
    let row_costs = &costs[row];
    let within_threshold = |cost: f64| cost <= options.max_match_cost.get();
    let threshold_columns = row_costs
        .iter()
        .enumerate()
        .filter(|(_, cost)| within_threshold(**cost))
        .map(|(column, _)| column)
        .collect::<Vec<_>>();
    let chosen = matched[row].filter(|column| within_threshold(row_costs[*column]));
    match chosen {
        Some(column) => {
            let cost = row_costs[column];
            let contests = |other_cost: f64| {
                within_threshold(other_cost)
                    && (other_cost < cost || other_cost - cost < options.ambiguity_margin.get())
            };
            let contested = row_costs
                .iter()
                .enumerate()
                .any(|(other, other_cost)| other != column && contests(*other_cost))
                || costs
                    .iter()
                    .enumerate()
                    .any(|(other, row_costs)| other != row && contests(row_costs[column]));
            match contested {
                true => Decision::Ambiguous {
                    columns: threshold_columns,
                },
                false => Decision::Matched { column, cost },
            }
        }
        None => match threshold_columns.is_empty() {
            true => Decision::NoCandidate,
            false => Decision::Ambiguous {
                columns: threshold_columns,
            },
        },
    }
}

fn alternatives(
    back_capture: &CaptureDigestRef,
    detected: &[(usize, &RegionCandidate)],
    columns: &[usize],
) -> Result<Vec<CandidateAlternative>, AcquireError> {
    columns
        .iter()
        .filter_map(|column| detected.get(*column).copied())
        .map(|(index, region)| {
            Ok(CandidateAlternative {
                capture_id: back_capture.capture_id.clone(),
                reason: NonBlankText::new(format!(
                    "back region {index} at ({:.1}, {:.1})",
                    region.centroid[0], region.centroid[1]
                ))?,
                back_region_index: Some(index),
                polygon_px: Some(region.polygon_px.clone()),
            })
        })
        .collect()
}

fn revised_record(
    previous: &ItemGeometryRecord,
    back_association: BackAssociation,
    producer_version: &ProducerVersion,
) -> Result<ItemGeometryRecord, AcquireError> {
    let mut record = previous.clone();
    record.producer_version = producer_version.clone();
    record.back_association = back_association;
    record.review_state = ReviewState::Suggested;
    crate::supersede_geometry(record, previous)
}

fn orphan_record(
    index: usize,
    logical_item_id: LogicalItemId,
    candidate: &RegionCandidate,
    back_capture: &CaptureDigestRef,
    options: &PairOptions,
    producer_version: &ProducerVersion,
) -> Result<ItemGeometryRecord, AcquireError> {
    let status = match candidate.status {
        SplitStatus::Detected => BackStatus::Unmatched,
        SplitStatus::Ambiguous => BackStatus::Ambiguous,
    };
    let record = ItemGeometryRecord {
        schema_version: ItemGeometryRecord::SCHEMA,
        id: RecordId::new(format!("{logical_item_id}-r1"))?,
        revision: Revision::FIRST,
        producer_version: producer_version.clone(),
        logical_item_id,
        item_kind: ItemKind::OrphanBack,
        sequence_index: index as u32 + 1,
        supersedes: None,
        front_region: None,
        back_association: BackAssociation {
            status,
            capture: Some(back_capture.clone()),
            polygon_px: Some(candidate.polygon_px.clone()),
            rotation_deg: Some(Finite::new(candidate.rotation_deg)?),
            pair_confidence: None,
            flip_model_used: options.flip_model,
            candidate_alternatives: Vec::new(),
        },
        review_state: ReviewState::Suggested,
    };
    record.validate()?;
    Ok(record)
}

fn confidence(cost: f64) -> Result<UnitInterval, AcquireError> {
    Ok(UnitInterval::new((1.0 - cost).clamp(0.0, 1.0))?)
}

fn pair_cost(
    mirrored_centroid: [f64; 2],
    front_extent: f64,
    candidate: &RegionCandidate,
    diagonal: f64,
) -> f64 {
    let delta_x = mirrored_centroid[0] - candidate.centroid[0];
    let delta_y = mirrored_centroid[1] - candidate.centroid[1];
    let distance = (delta_x * delta_x + delta_y * delta_y).sqrt() / diagonal;
    let back_extent = region_extent_values(candidate);
    let size_difference =
        (front_extent - back_extent).abs() / front_extent.max(back_extent).max(1.0);
    0.7 * distance + 0.3 * size_difference
}

fn front_extent(region: &FrontRegion) -> f64 {
    match region.output_dimensions_px {
        Some(dimensions) => {
            (f64::from(dimensions.width.get()) * f64::from(dimensions.height.get())).sqrt()
        }
        None => polygon_area(&region.polygon_px).sqrt(),
    }
}

fn region_extent_values(candidate: &RegionCandidate) -> f64 {
    (f64::from(candidate.obb_dimensions_px[0]) * f64::from(candidate.obb_dimensions_px[1])).sqrt()
}

fn polygon_area(polygon: &[PointPx]) -> f64 {
    let points = polygon
        .iter()
        .map(|point| <[f64; 2]>::from(*point))
        .collect::<Vec<_>>();
    let mut area = 0.0;
    for index in 0..points.len() {
        let current = points[index];
        let next = points[(index + 1) % points.len()];
        area += current[0] * next[1] - next[0] * current[1];
    }
    area.abs() / 2.0
}

fn polygon_centroid(polygon: &[PointPx]) -> [f64; 2] {
    let points = polygon
        .iter()
        .map(|point| <[f64; 2]>::from(*point))
        .collect::<Vec<_>>();
    let (sum_x, sum_y) = points
        .iter()
        .fold((0.0, 0.0), |(x, y), point| (x + point[0], y + point[1]));
    let count = points.len().max(1) as f64;
    [sum_x / count, sum_y / count]
}

fn mirror(model: FlipModel, width: f64, height: f64, point: [f64; 2]) -> [f64; 2] {
    match model {
        FlipModel::SheetHorizontal => [width - point[0], point[1]],
        FlipModel::SheetVertical => [point[0], height - point[1]],
        FlipModel::Duplex | FlipModel::IndividualInPlace | FlipModel::Manual | FlipModel::None => {
            point
        }
    }
}

fn is_blank(image: &RgbImage, polygon: &[PointPx], options: &PairOptions) -> bool {
    content_stats(image, polygon).is_some_and(|stats| {
        stats.std <= options.blank_std_threshold.get()
            && stats.edge_energy <= options.blank_edge_threshold.get()
    })
}

struct ContentStats {
    std: f64,
    edge_energy: f64,
}

fn content_stats(image: &RgbImage, polygon: &[PointPx]) -> Option<ContentStats> {
    let points = polygon
        .iter()
        .map(|point| <[f64; 2]>::from(*point))
        .collect::<Vec<_>>();
    if points.len() < 3 {
        return None;
    }
    let width = image.width();
    let height = image.height();
    let min_x = points
        .iter()
        .map(|point| point[0])
        .fold(f64::INFINITY, f64::min)
        .max(0.0) as u32;
    let min_y = points
        .iter()
        .map(|point| point[1])
        .fold(f64::INFINITY, f64::min)
        .max(0.0) as u32;
    let max_x = (points
        .iter()
        .map(|point| point[0])
        .fold(f64::NEG_INFINITY, f64::max) as u32)
        .min(width.saturating_sub(1));
    let max_y = (points
        .iter()
        .map(|point| point[1])
        .fold(f64::NEG_INFINITY, f64::max) as u32)
        .min(height.saturating_sub(1));
    if max_x < min_x || max_y < min_y {
        return None;
    }
    let columns = (max_x - min_x + 1) as usize;
    let rows = (max_y - min_y + 1) as usize;
    let mut mask = vec![false; columns * rows];
    for (row, y) in (min_y..=max_y).enumerate() {
        for (column, x) in (min_x..=max_x).enumerate() {
            mask[row * columns + column] = pixel_inside(&points, x, y);
        }
    }
    let mut count = 0u64;
    let mut sum = 0.0;
    let mut sum_squares = 0.0;
    let mut edge_sum = 0.0;
    let mut edge_count = 0u64;
    for row in 0..rows {
        for column in 0..columns {
            if !mask[row * columns + column] {
                continue;
            }
            let x = min_x + column as u32;
            let y = min_y + row as u32;
            let value = luma(image.get_pixel(x, y).0);
            count += 1;
            sum += value;
            sum_squares += value * value;
            if column + 1 < columns && mask[row * columns + column + 1] {
                edge_sum += (value - luma(image.get_pixel(x + 1, y).0)).abs();
                edge_count += 1;
            }
            if row + 1 < rows && mask[(row + 1) * columns + column] {
                edge_sum += (value - luma(image.get_pixel(x, y + 1).0)).abs();
                edge_count += 1;
            }
        }
    }
    if count == 0 {
        return None;
    }
    let mean = sum / count as f64;
    let variance = (sum_squares / count as f64 - mean * mean).max(0.0);
    Some(ContentStats {
        std: variance.sqrt(),
        edge_energy: match edge_count {
            0 => 0.0,
            _ => edge_sum / edge_count as f64,
        },
    })
}

fn pixel_inside(polygon: &[[f64; 2]], x: u32, y: u32) -> bool {
    let sample = f64::from(x) + 0.5;
    let vertical = f64::from(y) + 0.5;
    point_in_polygon(polygon, sample, vertical)
        && (1..=2).all(|offset| {
            point_in_polygon(polygon, sample - f64::from(offset), vertical)
                && point_in_polygon(polygon, sample + f64::from(offset), vertical)
                && point_in_polygon(polygon, sample, vertical - f64::from(offset))
                && point_in_polygon(polygon, sample, vertical + f64::from(offset))
        })
}

fn luma(pixel: [u8; 3]) -> f64 {
    0.299 * f64::from(pixel[0]) + 0.587 * f64::from(pixel[1]) + 0.114 * f64::from(pixel[2])
}

fn point_in_polygon(polygon: &[[f64; 2]], x: f64, y: f64) -> bool {
    let mut inside = false;
    let mut previous = polygon.len() - 1;
    for current in 0..polygon.len() {
        let (xi, yi) = (polygon[current][0], polygon[current][1]);
        let (xj, yj) = (polygon[previous][0], polygon[previous][1]);
        if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
            inside = !inside;
        }
        previous = current;
    }
    inside
}

fn assign(costs: &[Vec<f64>]) -> Vec<Option<usize>> {
    let rows = costs.len();
    let columns = costs.first().map_or(0, Vec::len);
    if rows == 0 || columns == 0 {
        return vec![None; rows];
    }
    if rows <= columns {
        return hungarian(costs);
    }
    let transposed = (0..columns)
        .map(|column| (0..rows).map(|row| costs[row][column]).collect::<Vec<_>>())
        .collect::<Vec<_>>();
    let transposed_assignment = hungarian(&transposed);
    let mut assignment = vec![None; rows];
    for (column, row) in transposed_assignment.iter().enumerate() {
        if let Some(row) = row {
            assignment[*row] = Some(column);
        }
    }
    assignment
}

fn hungarian(costs: &[Vec<f64>]) -> Vec<Option<usize>> {
    let rows = costs.len();
    let columns = costs[0].len();
    let mut potential_row = vec![0.0; rows + 1];
    let mut potential_column = vec![0.0; columns + 1];
    let mut matched_row = vec![0usize; columns + 1];
    let mut previous_column = vec![0usize; columns + 1];
    for row in 1..=rows {
        matched_row[0] = row;
        let mut column = 0usize;
        let mut minimum = vec![f64::INFINITY; columns + 1];
        let mut used = vec![false; columns + 1];
        loop {
            used[column] = true;
            let current_row = matched_row[column];
            let mut delta = f64::INFINITY;
            let mut next_column = 0usize;
            for candidate in 1..=columns {
                if used[candidate] {
                    continue;
                }
                let reduced = costs[current_row - 1][candidate - 1]
                    - potential_row[current_row]
                    - potential_column[candidate];
                if reduced < minimum[candidate] {
                    minimum[candidate] = reduced;
                    previous_column[candidate] = column;
                }
                if minimum[candidate] < delta {
                    delta = minimum[candidate];
                    next_column = candidate;
                }
            }
            for candidate in 0..=columns {
                if used[candidate] {
                    potential_row[matched_row[candidate]] += delta;
                    potential_column[candidate] -= delta;
                } else {
                    minimum[candidate] -= delta;
                }
            }
            column = next_column;
            if matched_row[column] == 0 {
                break;
            }
        }
        loop {
            let next = previous_column[column];
            matched_row[column] = matched_row[next];
            column = next;
            if column == 0 {
                break;
            }
        }
    }
    let mut assignment = vec![None; rows];
    for column in 1..=columns {
        if matched_row[column] != 0 {
            assignment[matched_row[column] - 1] = Some(column - 1);
        }
    }
    assignment
}

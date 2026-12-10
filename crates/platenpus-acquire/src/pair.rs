use image::RgbImage;
use platenpus_contracts::{
    BackAssociation, BackStatus, CandidateAlternative, CaptureDigestRef, Finite, FlipModel,
    FrontRegion, ItemGeometryRecord, ItemKind, LogicalItemId, NonBlankText, PointPx,
    ProducerVersion, RecordId, ReviewState, Revision, UnitInterval,
};
use platenpus_core::{LedgerRecord, SealedReceipt, append, capture_asset, geometry_heads};
use serde::Serialize;
use std::path::Path;

use crate::error::AcquireError;
use crate::split::{RegionCandidate, SplitOptions, SplitStatus, decode_rgb, detect_regions};

#[derive(Debug, Clone, PartialEq)]
pub struct PairOptions {
    pub flip_model: FlipModel,
    pub split: SplitOptions,
    pub max_match_cost: f64,
    pub ambiguity_margin: f64,
    pub blank_std_threshold: f64,
    pub blank_edge_threshold: f64,
}

impl Default for PairOptions {
    fn default() -> Self {
        Self {
            flip_model: FlipModel::Duplex,
            split: SplitOptions::default(),
            max_match_cost: 0.3,
            ambiguity_margin: 0.03,
            blank_std_threshold: 4.0,
            blank_edge_threshold: 3.0,
        }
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
    pub blank_measured: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PairReport {
    pub flip_model: FlipModel,
    pub assignments: Vec<PairAssignment>,
    pub orphan_backs: Vec<usize>,
    pub receipts: Vec<SealedReceipt>,
}

pub fn pair_captures(
    root: &Path,
    front_capture_id: &RecordId,
    back_capture_id: &RecordId,
    options: &PairOptions,
    producer_version: &ProducerVersion,
) -> Result<PairReport, AcquireError> {
    let front_asset = capture_asset(root, front_capture_id)?;
    let back_asset = capture_asset(root, back_capture_id)?;
    let fronts = geometry_heads(root, front_capture_id)?;
    if fronts.is_empty() {
        return Err(AcquireError::InvalidRequest(format!(
            "front capture {front_capture_id} has no geometry; run split first"
        )));
    }
    let front_image = decode_rgb(&front_asset.bytes)?;
    let back_image = decode_rgb(&back_asset.bytes)?;
    let back_regions = detect_regions(&back_image, None, &options.split)?;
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
    let diagonal = (f64::from(front_image.width()).powi(2)
        + f64::from(front_image.height()).powi(2))
    .sqrt()
    .max(1.0);
    let costs = templates
        .iter()
        .map(|(_, region)| {
            let mirrored = mirror(
                options.flip_model,
                f64::from(front_image.width()),
                f64::from(front_image.height()),
                polygon_centroid(&region.polygon_px),
            );
            let extent = front_extent(region);
            detected
                .iter()
                .map(|(_, candidate)| pair_cost(mirrored, extent, candidate, diagonal))
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let matched = assign(&costs);
    let mut used = vec![false; back_regions.len()];
    let mut receipts = Vec::new();
    let mut assignments = Vec::new();
    for (row, (record, region)) in templates.iter().enumerate() {
        let (back_association, assignment) = match decide(row, &costs, &matched, &detected, options)
        {
            Decision::Matched { column, cost } => {
                let region_index = detected[column].0;
                let candidate = &back_regions[region_index];
                let blank = is_blank(&back_image, candidate, options)?;
                used[region_index] = true;
                let status = match blank {
                    true => BackStatus::PairedBlank,
                    false => BackStatus::PairedAuto,
                };
                let confidence = confidence(cost)?;
                (
                    BackAssociation {
                        status,
                        capture: Some(back_capture.clone()),
                        polygon_px: Some(candidate.polygon_px.clone()),
                        rotation_deg: Some(Finite::new(candidate.rotation_deg)?),
                        pair_confidence: Some(confidence),
                        flip_model_used: options.flip_model,
                        candidate_alternatives: Vec::new(),
                    },
                    PairAssignment {
                        logical_item_id: record.logical_item_id.clone(),
                        superseded_id: record.id.clone(),
                        superseded_revision: record.revision,
                        status,
                        back_region_index: Some(region_index),
                        cost: Some(cost),
                        confidence: Some(confidence),
                        blank_measured: Some(blank),
                    },
                )
            }
            Decision::Ambiguous { columns } => (
                BackAssociation {
                    status: BackStatus::Ambiguous,
                    capture: None,
                    polygon_px: None,
                    rotation_deg: None,
                    pair_confidence: None,
                    flip_model_used: options.flip_model,
                    candidate_alternatives: alternatives(&back_capture, &back_regions, &columns)?,
                },
                PairAssignment {
                    logical_item_id: record.logical_item_id.clone(),
                    superseded_id: record.id.clone(),
                    superseded_revision: record.revision,
                    status: BackStatus::Ambiguous,
                    back_region_index: None,
                    cost: None,
                    confidence: None,
                    blank_measured: None,
                },
            ),
            Decision::NoCandidate => (
                BackAssociation {
                    status: BackStatus::NoneCaptured,
                    capture: None,
                    polygon_px: None,
                    rotation_deg: None,
                    pair_confidence: None,
                    flip_model_used: options.flip_model,
                    candidate_alternatives: Vec::new(),
                },
                PairAssignment {
                    logical_item_id: record.logical_item_id.clone(),
                    superseded_id: record.id.clone(),
                    superseded_revision: record.revision,
                    status: BackStatus::NoneCaptured,
                    back_region_index: None,
                    cost: None,
                    confidence: None,
                    blank_measured: None,
                },
            ),
        };
        let revised = revised_record(record, region, back_association, producer_version)?;
        receipts.push(append(
            root,
            LedgerRecord::Geometry(Box::new(revised)),
            &[],
        )?);
        assignments.push(assignment);
    }
    let mut orphan_backs = Vec::new();
    for (index, candidate) in back_regions.iter().enumerate() {
        if used[index] {
            continue;
        }
        let orphan = orphan_record(index, candidate, &back_capture, options, producer_version)?;
        receipts.push(append(root, LedgerRecord::Geometry(Box::new(orphan)), &[])?);
        orphan_backs.push(index);
    }
    Ok(PairReport {
        flip_model: options.flip_model,
        assignments,
        orphan_backs,
        receipts,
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
    detected: &[(usize, &RegionCandidate)],
    options: &PairOptions,
) -> Decision {
    let Some(row_costs) = costs.get(row) else {
        return Decision::NoCandidate;
    };
    if detected.is_empty() || row_costs.is_empty() {
        return Decision::NoCandidate;
    }
    let mut ranked = row_costs
        .iter()
        .copied()
        .enumerate()
        .collect::<Vec<(usize, f64)>>();
    ranked.sort_by(|left, right| left.1.total_cmp(&right.1));
    let (best_column, best_cost) = ranked[0];
    let runner_up = ranked.get(1).copied();
    let chosen = matched.get(row).copied().flatten();
    if let Some(column) = chosen
        && row_costs[column] <= options.max_match_cost
    {
        let cost = row_costs[column];
        if let Some((second_column, second_cost)) = runner_up
            && second_column != column
            && second_cost <= options.max_match_cost
            && second_cost - cost < options.ambiguity_margin
        {
            return Decision::Ambiguous {
                columns: vec![column, second_column],
            };
        }
        return Decision::Matched { column, cost };
    }
    match best_cost <= options.max_match_cost {
        true => Decision::NoCandidate,
        false => Decision::Ambiguous {
            columns: match runner_up {
                Some((second_column, _)) if second_column != best_column => {
                    vec![best_column, second_column]
                }
                _ => vec![best_column],
            },
        },
    }
}

fn alternatives(
    back_capture: &CaptureDigestRef,
    regions: &[RegionCandidate],
    columns: &[usize],
) -> Result<Vec<CandidateAlternative>, AcquireError> {
    columns
        .iter()
        .filter_map(|column| regions.get(*column).map(|region| (*column, region)))
        .map(|(index, region)| {
            Ok(CandidateAlternative {
                capture_id: back_capture.capture_id.clone(),
                reason: NonBlankText::new(format!(
                    "back region {index} at ({:.1}, {:.1})",
                    region.centroid[0], region.centroid[1]
                ))?,
            })
        })
        .collect()
}

fn revised_record(
    previous: &ItemGeometryRecord,
    region: &FrontRegion,
    back_association: BackAssociation,
    producer_version: &ProducerVersion,
) -> Result<ItemGeometryRecord, AcquireError> {
    let revision = Revision::new(previous.revision.get() + 1)?;
    let record = ItemGeometryRecord {
        schema_version: ItemGeometryRecord::SCHEMA,
        id: RecordId::new(format!("{}-r{}", previous.id, revision.get()))?,
        revision,
        producer_version: producer_version.clone(),
        logical_item_id: previous.logical_item_id.clone(),
        item_kind: previous.item_kind,
        sequence_index: previous.sequence_index,
        supersedes: Some(previous.id.clone()),
        front_region: Some(region.clone()),
        back_association,
        review_state: ReviewState::Suggested,
    };
    record.validate()?;
    Ok(record)
}

fn orphan_record(
    index: usize,
    candidate: &RegionCandidate,
    back_capture: &CaptureDigestRef,
    options: &PairOptions,
    producer_version: &ProducerVersion,
) -> Result<ItemGeometryRecord, AcquireError> {
    let status = match candidate.status {
        SplitStatus::Detected => BackStatus::Unmatched,
        SplitStatus::Ambiguous => BackStatus::Ambiguous,
    };
    let identifier = format!("{}-orphan-{}", back_capture.capture_id, index + 1);
    let record = ItemGeometryRecord {
        schema_version: ItemGeometryRecord::SCHEMA,
        id: RecordId::new(identifier.clone())?,
        revision: Revision::FIRST,
        producer_version: producer_version.clone(),
        logical_item_id: LogicalItemId::new(identifier)?,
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
        None => polygon_area(&region.polygon_px),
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

fn is_blank(
    image: &RgbImage,
    candidate: &RegionCandidate,
    options: &PairOptions,
) -> Result<bool, AcquireError> {
    let stats = content_stats(image, &candidate.polygon_px);
    Ok(stats.std <= options.blank_std_threshold
        && stats.edge_energy <= options.blank_edge_threshold)
}

struct ContentStats {
    std: f64,
    edge_energy: f64,
}

fn content_stats(image: &RgbImage, polygon: &[PointPx]) -> ContentStats {
    let points = polygon
        .iter()
        .map(|point| <[f64; 2]>::from(*point))
        .collect::<Vec<_>>();
    if points.len() < 3 {
        return ContentStats {
            std: 0.0,
            edge_energy: 0.0,
        };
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
    let inside = |x: u32, y: u32| {
        let sample = f64::from(x) + 0.5;
        let vertical = f64::from(y) + 0.5;
        (1..=2).all(|offset| {
            point_in_polygon(&points, sample, vertical)
                && point_in_polygon(&points, sample - f64::from(offset), vertical)
                && point_in_polygon(&points, sample + f64::from(offset), vertical)
                && point_in_polygon(&points, sample, vertical - f64::from(offset))
                && point_in_polygon(&points, sample, vertical + f64::from(offset))
        })
    };
    let mut count = 0u64;
    let mut sum = 0.0;
    let mut sum_squares = 0.0;
    for y in min_y..=max_y {
        for x in min_x..=max_x {
            if inside(x, y) {
                let value = luma(image.get_pixel(x, y).0);
                count += 1;
                sum += value;
                sum_squares += value * value;
            }
        }
    }
    if count == 0 {
        return ContentStats {
            std: 0.0,
            edge_energy: 0.0,
        };
    }
    let mean = sum / count as f64;
    let variance = (sum_squares / count as f64 - mean * mean).max(0.0);
    let mut edge_sum = 0.0;
    let mut edge_count = 0u64;
    for y in min_y..=max_y {
        for x in min_x..=max_x {
            if !inside(x, y) {
                continue;
            }
            let value = luma(image.get_pixel(x, y).0);
            if x < max_x && inside(x + 1, y) {
                edge_sum += (value - luma(image.get_pixel(x + 1, y).0)).abs();
                edge_count += 1;
            }
            if y < max_y && inside(x, y + 1) {
                edge_sum += (value - luma(image.get_pixel(x, y + 1).0)).abs();
                edge_count += 1;
            }
        }
    }
    ContentStats {
        std: variance.sqrt(),
        edge_energy: match edge_count {
            0 => 0.0,
            _ => edge_sum / edge_count as f64,
        },
    }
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

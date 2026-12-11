use image::RgbImage;
use platenpus_contracts::{
    BackAssociation, BackStatus, CaptureDigestRef, CoordinateSpace, Finite, FlipModel, FrontRegion,
    ItemGeometryRecord, ItemKind, LogicalItemId, Matrix3x3, NonNegativeFinite, OutputDimensions,
    PointPx, ProducerVersion, RecordId, RetainedBorderIntent, ReviewState, Revision, UnitInterval,
};
use platenpus_core::{LedgerRecord, SealedReceipt, append_batch, capture_asset, geometry_heads};
use serde::Serialize;
use std::path::Path;

use crate::error::AcquireError;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SplitOptions {
    pub foreground_threshold: NonNegativeFinite,
    pub min_component_area_px: u32,
    pub min_fill_ratio: UnitInterval,
    pub min_border_contrast: NonNegativeFinite,
}

impl SplitOptions {
    pub const DEFAULT: Self = Self {
        foreground_threshold: NonNegativeFinite::ratio::<8, 1>(),
        min_component_area_px: 400,
        min_fill_ratio: UnitInterval::ratio::<78, 100>(),
        min_border_contrast: NonNegativeFinite::ratio::<12, 1>(),
    };
}

impl Default for SplitOptions {
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AmbiguityReason {
    TouchingOrOverlapping,
    LowBorderContrast,
}

impl AmbiguityReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TouchingOrOverlapping => "touching_or_overlapping",
            Self::LowBorderContrast => "low_border_contrast",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SplitStatus {
    Detected,
    Ambiguous,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RegionCandidate {
    pub status: SplitStatus,
    pub reason: Option<AmbiguityReason>,
    pub polygon_px: Vec<PointPx>,
    pub rotation_deg: f64,
    pub centroid: [f64; 2],
    pub area_px: f64,
    pub fill_ratio: f64,
    pub obb_dimensions_px: [u32; 2],
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SplitReport {
    pub capture_id: RecordId,
    pub regions: Vec<RegionCandidate>,
    pub receipts: Vec<SealedReceipt>,
}

pub fn split_capture(
    root: &Path,
    capture_id: &RecordId,
    flat_field: Option<&Path>,
    options: &SplitOptions,
    producer_version: &ProducerVersion,
) -> Result<SplitReport, AcquireError> {
    let asset = capture_asset(root, capture_id)?;
    let image = decode_rgb(&asset.bytes)?;
    let flat = flat_field.map(load_flat_field).transpose()?;
    let regions = detect_regions(&image, flat.as_ref(), options)?;
    let capture = CaptureDigestRef {
        capture_id: capture_id.clone(),
        sha256: asset.digest.clone(),
    };
    let heads = geometry_heads(root, capture_id)?;
    let mut records = Vec::new();
    for (position, region) in regions.iter().enumerate() {
        if region.status != SplitStatus::Detected {
            continue;
        }
        let mut record = geometry_record(position, region, &capture, producer_version)?;
        if let Some(previous) = heads
            .iter()
            .find(|head| head.logical_item_id == record.logical_item_id)
        {
            record.back_association = previous.back_association.clone();
            record = crate::supersede_geometry(record, previous)?;
        }
        records.push(LedgerRecord::Geometry(Box::new(record)));
    }
    Ok(SplitReport {
        capture_id: capture_id.clone(),
        regions,
        receipts: append_batch(root, records)?,
    })
}

pub(crate) fn decode_rgb(bytes: &[u8]) -> Result<RgbImage, AcquireError> {
    Ok(image::load_from_memory(bytes)?.to_rgb8())
}

fn load_flat_field(path: &Path) -> Result<RgbImage, AcquireError> {
    let bytes = std::fs::read(path).map_err(|source| AcquireError::io(path, source))?;
    decode_rgb(&bytes)
}

pub fn detect_regions(
    image: &RgbImage,
    flat_field: Option<&RgbImage>,
    options: &SplitOptions,
) -> Result<Vec<RegionCandidate>, AcquireError> {
    if let Some(flat) = flat_field
        && flat.dimensions() != image.dimensions()
    {
        return Err(AcquireError::FlatFieldMismatch {
            capture: [image.width(), image.height()],
            reference: [flat.width(), flat.height()],
        });
    }
    let width = image.width() as usize;
    let height = image.height() as usize;
    if width == 0 || height == 0 {
        return Err(AcquireError::EmptyImage);
    }
    let border = border_median(image);
    let mut distance = Vec::with_capacity(width * height);
    let mut mask = Vec::with_capacity(width * height);
    for y in 0..height {
        for x in 0..width {
            let pixel = image.get_pixel(x as u32, y as u32).0;
            let reference = match flat_field {
                Some(flat) => flat.get_pixel(x as u32, y as u32).0,
                None => border,
            };
            let value = colour_distance(pixel, reference);
            distance.push(value);
            mask.push(value > options.foreground_threshold.get());
        }
    }
    fill_interior_holes(&mut mask, width, height);
    Ok(components(&mask, &distance, width, height, options))
}

fn fill_interior_holes(mask: &mut [bool], width: usize, height: usize) {
    let mut exterior = vec![false; mask.len()];
    let mut stack = Vec::new();
    let seed = |index: usize, stack: &mut Vec<usize>, exterior: &mut [bool]| {
        if !mask[index] && !exterior[index] {
            exterior[index] = true;
            stack.push(index);
        }
    };
    for x in 0..width {
        seed(x, &mut stack, &mut exterior);
        if height > 1 {
            seed((height - 1) * width + x, &mut stack, &mut exterior);
        }
    }
    for y in 0..height {
        seed(y * width, &mut stack, &mut exterior);
        if width > 1 {
            seed(y * width + width - 1, &mut stack, &mut exterior);
        }
    }
    while let Some(index) = stack.pop() {
        let x = index % width;
        let y = index / width;
        for (dx, dy) in [(-1i64, 0i64), (1, 0), (0, -1), (0, 1)] {
            let nx = x as i64 + dx;
            let ny = y as i64 + dy;
            let within = nx >= 0 && ny >= 0 && (nx as usize) < width && (ny as usize) < height;
            if within {
                seed(ny as usize * width + nx as usize, &mut stack, &mut exterior);
            }
        }
    }
    for (hole, filled) in mask.iter_mut().zip(exterior) {
        if !*hole && !filled {
            *hole = true;
        }
    }
}

fn colour_distance(pixel: [u8; 3], reference: [u8; 3]) -> f64 {
    let red = f64::from(pixel[0]) - f64::from(reference[0]);
    let green = f64::from(pixel[1]) - f64::from(reference[1]);
    let blue = f64::from(pixel[2]) - f64::from(reference[2]);
    ((red * red + green * green + blue * blue) / 3.0).sqrt()
}

fn border_median(image: &RgbImage) -> [u8; 3] {
    let width = image.width();
    let height = image.height();
    let mut channels: [Vec<u8>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    let mut push = |pixel: &image::Rgb<u8>| {
        for (index, channel) in channels.iter_mut().enumerate() {
            channel.push(pixel.0[index]);
        }
    };
    for x in 0..width {
        push(image.get_pixel(x, 0));
        if height > 1 {
            push(image.get_pixel(x, height - 1));
        }
    }
    for y in 0..height {
        push(image.get_pixel(0, y));
        if width > 1 {
            push(image.get_pixel(width - 1, y));
        }
    }
    channels.map(|mut values| {
        values.sort_unstable();
        values[values.len() / 2]
    })
}

#[derive(Debug)]
struct Component {
    area: u32,
    sum_x: f64,
    sum_y: f64,
    boundary: Vec<(f64, f64)>,
    boundary_distance: f64,
}

fn components(
    mask: &[bool],
    distance: &[f64],
    width: usize,
    height: usize,
    options: &SplitOptions,
) -> Vec<RegionCandidate> {
    let mut labels = vec![u32::MAX; width * height];
    let mut found: Vec<Component> = Vec::new();
    let mut stack: Vec<usize> = Vec::new();
    for start in 0..mask.len() {
        if !mask[start] || labels[start] != u32::MAX {
            continue;
        }
        let label = found.len() as u32;
        let mut component = Component {
            area: 0,
            sum_x: 0.0,
            sum_y: 0.0,
            boundary: Vec::new(),
            boundary_distance: 0.0,
        };
        stack.push(start);
        while let Some(index) = stack.pop() {
            if labels[index] != u32::MAX {
                continue;
            }
            labels[index] = label;
            let x = index % width;
            let y = index / width;
            component.area += 1;
            component.sum_x += x as f64 + 0.5;
            component.sum_y += y as f64 + 0.5;
            let mut boundary = false;
            for (dx, dy) in [(-1i64, 0i64), (1, 0), (0, -1), (0, 1)] {
                let nx = x as i64 + dx;
                let ny = y as i64 + dy;
                let inside = nx >= 0 && ny >= 0 && (nx as usize) < width && (ny as usize) < height;
                match inside && mask[ny as usize * width + nx as usize] {
                    true => stack.push(ny as usize * width + nx as usize),
                    false => boundary = true,
                }
            }
            if boundary {
                component.boundary.push((x as f64 + 0.5, y as f64 + 0.5));
                component.boundary_distance += distance[index];
            }
        }
        if component.area >= options.min_component_area_px {
            found.push(component);
        }
    }
    found
        .into_iter()
        .filter_map(|component| candidate(component, options))
        .collect()
}

fn candidate(component: Component, options: &SplitOptions) -> Option<RegionCandidate> {
    let boundary_count = component.boundary.len() as f64;
    let hull = convex_hull(component.boundary);
    let obb = min_area_rect(&hull)?;
    let area = f64::from(component.area);
    let obb_area = obb.width * obb.height;
    let fill_ratio = match obb_area > 0.0 {
        true => area / obb_area,
        false => 0.0,
    };
    let contrast = match boundary_count > 0.0 {
        true => component.boundary_distance / boundary_count,
        false => 0.0,
    };
    let reason = match (
        fill_ratio < options.min_fill_ratio.get(),
        contrast < options.min_border_contrast.get(),
    ) {
        (true, _) => Some(AmbiguityReason::TouchingOrOverlapping),
        (false, true) => Some(AmbiguityReason::LowBorderContrast),
        (false, false) => None,
    };
    let polygon = obb
        .corners
        .iter()
        .filter_map(|corner| PointPx::try_from([corner.0, corner.1]).ok())
        .collect::<Vec<_>>();
    let (rotation_deg, swapped) = normalize_rotation(obb.angle_deg);
    let (obb_width, obb_height) = match swapped {
        true => (obb.height, obb.width),
        false => (obb.width, obb.height),
    };
    Some(RegionCandidate {
        status: match reason {
            Some(_) => SplitStatus::Ambiguous,
            None => SplitStatus::Detected,
        },
        reason,
        polygon_px: polygon,
        rotation_deg,
        centroid: [
            component.sum_x / area.max(1.0),
            component.sum_y / area.max(1.0),
        ],
        area_px: area,
        fill_ratio,
        obb_dimensions_px: [
            obb_width.round().max(1.0) as u32,
            obb_height.round().max(1.0) as u32,
        ],
    })
}

#[derive(Debug)]
struct Obb {
    corners: [(f64, f64); 4],
    width: f64,
    height: f64,
    angle_deg: f64,
}

fn convex_hull(mut points: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    points.sort_by(|left, right| {
        left.0
            .total_cmp(&right.0)
            .then_with(|| left.1.total_cmp(&right.1))
    });
    points.dedup_by(|left, right| left == right);
    if points.len() < 3 {
        return points;
    }
    let mut lower: Vec<(f64, f64)> = Vec::new();
    for point in &points {
        while lower.len() >= 2
            && cross(lower[lower.len() - 2], lower[lower.len() - 1], *point) <= 0.0
        {
            lower.pop();
        }
        lower.push(*point);
    }
    let mut upper: Vec<(f64, f64)> = Vec::new();
    for point in points.iter().rev() {
        while upper.len() >= 2
            && cross(upper[upper.len() - 2], upper[upper.len() - 1], *point) <= 0.0
        {
            upper.pop();
        }
        upper.push(*point);
    }
    lower.pop();
    upper.pop();
    lower.extend(upper);
    lower
}

fn cross(origin: (f64, f64), first: (f64, f64), second: (f64, f64)) -> f64 {
    (first.0 - origin.0) * (second.1 - origin.1) - (first.1 - origin.1) * (second.0 - origin.0)
}

fn min_area_rect(hull: &[(f64, f64)]) -> Option<Obb> {
    if hull.len() < 3 {
        return None;
    }
    let mut best: Option<(f64, Obb)> = None;
    for index in 0..hull.len() {
        let start = hull[index];
        let end = hull[(index + 1) % hull.len()];
        let delta = (end.0 - start.0, end.1 - start.1);
        let length = (delta.0 * delta.0 + delta.1 * delta.1).sqrt();
        if length <= f64::EPSILON {
            continue;
        }
        let axis = (delta.0 / length, delta.1 / length);
        let normal = (-axis.1, axis.0);
        let mut min_axis = f64::INFINITY;
        let mut max_axis = f64::NEG_INFINITY;
        let mut min_normal = f64::INFINITY;
        let mut max_normal = f64::NEG_INFINITY;
        for point in hull {
            let axis_projection = point.0 * axis.0 + point.1 * axis.1;
            let normal_projection = point.0 * normal.0 + point.1 * normal.1;
            min_axis = min_axis.min(axis_projection);
            max_axis = max_axis.max(axis_projection);
            min_normal = min_normal.min(normal_projection);
            max_normal = max_normal.max(normal_projection);
        }
        let width = max_axis - min_axis;
        let height = max_normal - min_normal;
        let area = width * height;
        if best.as_ref().is_none_or(|(best_area, _)| area < *best_area) {
            let corner = |axis_value: f64, normal_value: f64| {
                (
                    axis_value * axis.0 + normal_value * normal.0,
                    axis_value * axis.1 + normal_value * normal.1,
                )
            };
            best = Some((
                area,
                Obb {
                    corners: [
                        corner(min_axis, min_normal),
                        corner(max_axis, min_normal),
                        corner(max_axis, max_normal),
                        corner(min_axis, max_normal),
                    ],
                    width,
                    height,
                    angle_deg: axis.1.atan2(axis.0).to_degrees(),
                },
            ));
        }
    }
    best.map(|(_, obb)| obb)
}

fn normalize_rotation(mut angle: f64) -> (f64, bool) {
    let mut quarter_turns = 0i64;
    while angle <= -45.0 {
        angle += 90.0;
        quarter_turns += 1;
    }
    while angle > 45.0 {
        angle -= 90.0;
        quarter_turns -= 1;
    }
    (angle, quarter_turns % 2 != 0)
}

pub(crate) fn geometry_record(
    position: usize,
    region: &RegionCandidate,
    capture: &CaptureDigestRef,
    producer_version: &ProducerVersion,
) -> Result<ItemGeometryRecord, AcquireError> {
    let index = position as u32 + 1;
    let prefix = capture.capture_id.as_str();
    let output_dimensions =
        OutputDimensions::new(region.obb_dimensions_px[0], region.obb_dimensions_px[1])?;
    let matrix = canonical_matrix(
        region.centroid,
        region.rotation_deg,
        region.obb_dimensions_px,
    )?;
    let record = ItemGeometryRecord {
        schema_version: ItemGeometryRecord::SCHEMA,
        id: RecordId::new(format!("{prefix}-geom-{index}"))?,
        revision: Revision::FIRST,
        producer_version: producer_version.clone(),
        logical_item_id: LogicalItemId::new(format!("{prefix}-item-{index}"))?,
        item_kind: ItemKind::Print,
        sequence_index: index,
        supersedes: None,
        front_region: Some(FrontRegion {
            capture: capture.clone(),
            coordinate_space: CoordinateSpace::SourceRaw,
            polygon_px: region.polygon_px.clone(),
            rotation_deg: Finite::new(region.rotation_deg)?,
            source_to_canonical_3x3: matrix,
            retained_border_intent: RetainedBorderIntent::TightContent,
            output_dimensions_px: Some(output_dimensions),
        }),
        back_association: BackAssociation {
            status: BackStatus::NoneCaptured,
            capture: None,
            polygon_px: None,
            rotation_deg: None,
            pair_confidence: None,
            flip_model_used: FlipModel::None,
            candidate_alternatives: Vec::new(),
        },
        review_state: ReviewState::Suggested,
    };
    record.validate()?;
    Ok(record)
}

pub(crate) fn canonical_matrix(
    centroid: [f64; 2],
    rotation_deg: f64,
    output: [u32; 2],
) -> Result<Matrix3x3, AcquireError> {
    let theta = -rotation_deg.to_radians();
    let (sin, cos) = theta.sin_cos();
    let half_width = f64::from(output[0]) / 2.0;
    let half_height = f64::from(output[1]) / 2.0;
    let translate_x = half_width - (cos * centroid[0] - sin * centroid[1]);
    let translate_y = half_height - (sin * centroid[0] + cos * centroid[1]);
    Ok(Matrix3x3::new([
        cos,
        -sin,
        translate_x,
        sin,
        cos,
        translate_y,
        0.0,
        0.0,
        1.0,
    ])?)
}

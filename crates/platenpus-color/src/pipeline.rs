use image::{DynamicImage, ImageBuffer, Pixel};
use platenpus_contracts::{
    AcquisitionKind, BoundsPx, CaptureRecord, CoordinateSpace, FrontRegion, ImmutableOriginalRef,
    IrRegistration, ItemGeometryRecord, LogicalItemId, NonBlankText, Operation, OutputArtifacts,
    PlaneRole, Polarity, ProducerVersion, RecordId, RelativeAssetPath, RenderRepairRecord,
    RepairSafety, Revision, Sha256Digest, TransferFunction, WorkingSpace,
};
use platenpus_core::{
    Attachment, LedgerRecord, SealedReceipt, SidecarDir, append, capture_asset, entries,
    read_capture_plane,
};
use serde::Serialize;
use std::path::{Path, PathBuf};

use crate::{ColorError, FilmPhysicsInput, Ir16Image, IrOptions, Rgb16Image, digest, ir, physics};

const PRODUCER: &str = concat!(env!("CARGO_PKG_NAME"), "/", env!("CARGO_PKG_VERSION"));

#[derive(Debug, Clone, PartialEq)]
pub struct RenderRequest {
    pub logical_item_id: LogicalItemId,
    pub working_space: WorkingSpace,
    pub input_transfer: Option<TransferFunction>,
    pub film_physics: FilmPhysicsInput,
    pub operations: Vec<Operation>,
    pub user_protected_regions_px: Vec<BoundsPx>,
    pub ir_options: Option<IrOptions>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RenderReport {
    pub receipt: SealedReceipt,
    pub record: RenderRepairRecord,
    pub preview_path: PathBuf,
    pub master_rgb_sha256: Sha256Digest,
    pub ir_registration: Option<IrRegistration>,
    pub repair_safety: RepairSafety,
    #[serde(skip)]
    pub master_rgb_tiff: Vec<u8>,
    #[serde(skip)]
    pub master_ir_tiff: Option<Vec<u8>>,
}

fn render_head(
    root: &Path,
    item: &LogicalItemId,
) -> Result<(ItemGeometryRecord, Revision), ColorError> {
    let mut geometry = None::<ItemGeometryRecord>;
    let mut render_revision = 0;
    for entry in entries(root)? {
        match LedgerRecord::from_json(entry.record_raw().get())? {
            LedgerRecord::Geometry(record) if &record.logical_item_id == item => {
                if geometry
                    .as_ref()
                    .is_none_or(|head| head.revision < record.revision)
                {
                    geometry = Some(*record);
                }
            }
            LedgerRecord::Render(record) if &record.logical_item_id == item => {
                render_revision = render_revision.max(record.revision.get());
            }
            _ => {}
        }
    }
    Ok((
        geometry.ok_or_else(|| ColorError::MissingGeometry(item.clone()))?,
        Revision::new(
            render_revision
                .checked_add(1)
                .ok_or(platenpus_contracts::ContractError::InvalidRevision)?,
        )?,
    ))
}

struct CanonicalMapping {
    width: u32,
    height: u32,
    inverse: [f64; 6],
}

impl CanonicalMapping {
    fn new(region: &FrontRegion) -> Result<Self, ColorError> {
        let dimensions = region
            .output_dimensions_px
            .ok_or(ColorError::InvalidGeometry)?;
        let [a, b, c, d, e, f, g, h, i] = region.source_to_canonical_3x3.into();
        let det = a * e - b * d;
        if region.coordinate_space != CoordinateSpace::SourceRaw
            || [g, h, i] != [0.0, 0.0, 1.0]
            || !det.is_finite()
            || det.abs() < 1e-12
        {
            return Err(ColorError::InvalidGeometry);
        }
        let inverse = [
            e / det,
            -b / det,
            (b * f - e * c) / det,
            -d / det,
            a / det,
            (d * c - a * f) / det,
        ];
        if !inverse.iter().all(|value| value.is_finite()) {
            return Err(ColorError::InvalidGeometry);
        }
        Ok(Self {
            width: dimensions.width.get(),
            height: dimensions.height.get(),
            inverse,
        })
    }

    fn warp<P: Pixel<Subpixel = u16> + 'static>(
        &self,
        source: &ImageBuffer<P, Vec<u16>>,
    ) -> Result<ImageBuffer<P, Vec<u16>>, ColorError> {
        if source.width() == 0 || source.height() == 0 {
            return Err(ColorError::InvalidDimensions);
        }
        let count = (self.width as usize)
            .checked_mul(self.height as usize)
            .and_then(|count| count.checked_mul(P::CHANNEL_COUNT as usize))
            .ok_or(ColorError::InvalidDimensions)?;
        let mut samples = Vec::new();
        samples
            .try_reserve_exact(count)
            .map_err(|_| ColorError::InvalidDimensions)?;
        let [a, b, c, d, e, f] = self.inverse;
        for y in 0..self.height {
            for x in 0..self.width {
                let (x, y) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
                let (sx, sy) = (a * x + b * y + c, d * x + e * y + f);
                if !sx.is_finite()
                    || !sy.is_finite()
                    || sx < -0.5
                    || sy < -0.5
                    || sx > f64::from(source.width()) + 0.5
                    || sy > f64::from(source.height()) + 0.5
                {
                    return Err(ColorError::InvalidGeometry);
                }
                let sx = (sx - 0.5).clamp(0.0, f64::from(source.width() - 1));
                let sy = (sy - 0.5).clamp(0.0, f64::from(source.height() - 1));
                let (x0, y0) = (sx.floor() as u32, sy.floor() as u32);
                let (x1, y1) = (
                    (x0 + 1).min(source.width() - 1),
                    (y0 + 1).min(source.height() - 1),
                );
                let (fx, fy) = (sx - f64::from(x0), sy - f64::from(y0));
                for ch in 0..P::CHANNEL_COUNT as usize {
                    let top = f64::from(source.get_pixel(x0, y0).channels()[ch]) * (1.0 - fx)
                        + f64::from(source.get_pixel(x1, y0).channels()[ch]) * fx;
                    let bottom = f64::from(source.get_pixel(x0, y1).channels()[ch]) * (1.0 - fx)
                        + f64::from(source.get_pixel(x1, y1).channels()[ch]) * fx;
                    samples.push((top * (1.0 - fy) + bottom * fy).round() as u16);
                }
            }
        }
        ImageBuffer::from_raw(self.width, self.height, samples).ok_or(ColorError::InvalidDimensions)
    }
}

fn input_transfer(
    capture: &CaptureRecord,
    declaration: Option<TransferFunction>,
) -> Result<Option<TransferFunction>, ColorError> {
    if let Some(declared) = declaration {
        if capture.acquisition_kind != AcquisitionKind::FileIngest
            || !matches!(
                capture.transfer_function,
                None | Some(TransferFunction::Unknown)
            )
            || declared == TransferFunction::Unknown
        {
            return Err(ColorError::InvalidInputTransfer);
        }
        Ok(Some(declared))
    } else {
        Ok(capture.transfer_function)
    }
}

fn decode_linear(
    bytes: &[u8],
    transfer: Option<TransferFunction>,
    polarity: Polarity,
) -> Result<Rgb16Image, ColorError> {
    let decode: Option<fn(f64) -> f64> = match (polarity, transfer) {
        (_, Some(TransferFunction::Linear)) => None,
        (Polarity::Negative, _) => return Err(ColorError::NonlinearNegative),
        (Polarity::Positive, Some(TransferFunction::Srgb)) => Some(physics::srgb_eotf),
        (Polarity::Positive, Some(TransferFunction::Gamma22)) => Some(|encoded| encoded.powf(2.2)),
        (Polarity::Positive, None | Some(TransferFunction::Unknown)) => {
            return Err(ColorError::UnknownTransfer);
        }
    };
    let mut rgb = image::load_from_memory(bytes)?.into_rgb16();
    if let Some(decode) = decode {
        for sample in rgb.as_mut() {
            *sample = physics::quantize_16(decode(f64::from(*sample) / 65535.0));
        }
    }
    Ok(rgb)
}

fn decode_ir(bytes: &[u8]) -> Result<Ir16Image, ColorError> {
    let decoded = image::load_from_memory(bytes)?;
    match decoded {
        DynamicImage::ImageLuma16(image) => Ok(image),
        DynamicImage::ImageLuma8(_) => Ok(decoded.into_luma16()),
        _ => Err(ColorError::InvalidIrPlane),
    }
}

pub fn render_item(root: &Path, request: RenderRequest) -> Result<RenderReport, ColorError> {
    let (geometry, revision) = render_head(root, &request.logical_item_id)?;
    let region = geometry
        .front_region
        .as_ref()
        .ok_or_else(|| ColorError::MissingGeometry(request.logical_item_id.clone()))?;
    let mapping = CanonicalMapping::new(region)?;
    let capture = capture_asset(root, &region.capture.capture_id)?;
    let source = decode_linear(
        &capture.bytes,
        input_transfer(&capture.record, request.input_transfer)?,
        request.film_physics.polarity(),
    )?;
    let raw_rgb = mapping.warp(&source)?;
    let film_physics = request.film_physics.resolve(&raw_rgb)?;
    let ir_plane = capture
        .record
        .channel_planes
        .iter()
        .find(|plane| plane.role == PlaneRole::Ir);
    let raw_ir = ir::verified_ir(&capture.record)
        .map(|plane| {
            let bytes = read_capture_plane(root, plane)?;
            let decoded = decode_ir(&bytes)?;
            if decoded.dimensions() != source.dimensions() {
                return Err(ColorError::InvalidDimensions);
            }
            mapping.warp(&decoded)
        })
        .transpose()?;
    drop(source);
    let restored = physics::restore_rgb(&raw_rgb, &film_physics, &request.operations)?;
    let (master, ir_registration, repair_safety) = match request.ir_options {
        Some(options) => {
            let result = ir::repair_ir(
                &restored,
                &raw_rgb,
                raw_ir.as_ref(),
                &capture.record,
                film_physics.stock_medium,
                &request.user_protected_regions_px,
                options,
            )?;
            (result.image, Some(result.registration), result.safety)
        }
        None => {
            ir::validate_protected(&restored, &request.user_protected_regions_px)?;
            (
                restored,
                None,
                ir::safety(&request.user_protected_regions_px, None)?,
            )
        }
    };
    let master = physics::convert_working_space(master, request.working_space);
    let master_rgb_tiff = physics::encode_master(&master, request.working_space)?;
    let master_ir_tiff = raw_ir.map(physics::encode_ir_master).transpose()?;
    let preview = physics::encode_preview(&master, request.working_space)?;
    let preview_sha = digest(&preview);
    let relative = RelativeAssetPath::new(format!("preview/{}", preview_sha.hex()))?;
    let master_rgb_sha256 = digest(&master_rgb_tiff);
    let record = RenderRepairRecord {
        schema_version: RenderRepairRecord::SCHEMA,
        id: RecordId::new(format!(
            "render-{}-r{}",
            request.logical_item_id,
            revision.get()
        ))?,
        revision,
        producer_version: ProducerVersion::new(PRODUCER)?,
        logical_item_id: request.logical_item_id,
        immutable_original_ref: ImmutableOriginalRef {
            capture_id: capture.record.id,
            item_geometry_revision: geometry.revision,
            rgb_sha256: capture.digest,
            ir_sha256: ir_plane.map(|plane| plane.sha256.clone()),
        },
        working_space: request.working_space,
        film_physics: Some(film_physics),
        ir_registration: ir_registration.clone(),
        operations: request.operations,
        repair_safety: repair_safety.clone(),
        output_artifacts: OutputArtifacts {
            master_rgb_tiff_sha256: master_rgb_sha256.clone(),
            master_ir_tiff_sha256: master_ir_tiff.as_ref().map(|bytes| digest(bytes)),
            master_icc_profile: NonBlankText::new(physics::working_space_name(
                request.working_space,
            ))?,
            preview_srgb_sha256: preview_sha,
        },
        preview_path: Some(relative.clone()),
    };
    record.validate()?;
    let receipt = append(
        root,
        LedgerRecord::Render(Box::new(record.clone())),
        &[Attachment::from_bytes(SidecarDir::Preview, preview)],
    )?;
    Ok(RenderReport {
        receipt,
        record,
        preview_path: root.join("archive").join(relative.as_str()),
        master_rgb_sha256,
        ir_registration,
        repair_safety,
        master_rgb_tiff,
        master_ir_tiff,
    })
}

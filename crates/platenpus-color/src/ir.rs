use image::Rgb;
use platenpus_contracts::{
    BoundsPx, CaptureRecord, ChannelPlane, Correlation, Finite, IrBailoutReason, IrRegistration,
    PlaneRole, RepairSafety, StockMedium, UnitInterval, UserOverrideKind,
};

use crate::{ColorError, Ir16Image, Rgb16Image, digest};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IrOptions {
    pub min_ghost_correlation: UnitInterval,
}

impl Default for IrOptions {
    fn default() -> Self {
        Self {
            min_ghost_correlation: UnitInterval::ratio::<15, 100>(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct IrRepair {
    pub image: Rgb16Image,
    pub registration: IrRegistration,
    pub safety: RepairSafety,
    pub candidate_mask: Vec<u8>,
    pub effective_mask: Vec<u8>,
    pub actual_changed_mask: Vec<u8>,
}

pub(crate) fn safety(
    protected: &[BoundsPx],
    masks: Option<(&[u8], &[u8])>,
) -> Result<RepairSafety, ColorError> {
    let (candidate_mask_sha256, actual_changed_mask_sha256, changed_fraction) = match masks {
        Some((candidate, changed)) => (
            Some(digest(candidate)),
            Some(digest(changed)),
            changed.iter().filter(|&&value| value != 0).count() as f64 / changed.len() as f64,
        ),
        None => (None, None, 0.0),
    };
    Ok(RepairSafety {
        candidate_mask_sha256,
        actual_changed_mask_sha256,
        changed_fraction: UnitInterval::new(changed_fraction)?,
        user_protected_regions_px: protected.to_vec(),
        user_overrides: if protected.is_empty() {
            vec![]
        } else {
            vec![UserOverrideKind::ProtectRegion]
        },
    })
}

#[derive(Debug, Clone, Copy)]
struct Drift {
    row: i32,
    col: i32,
    correlation: f64,
}

impl Drift {
    fn registration(self, reason: Option<IrBailoutReason>) -> Result<IrRegistration, ColorError> {
        Ok(IrRegistration {
            applied: reason.is_none(),
            bailout_reason: reason,
            row_drift_px: Finite::new(f64::from(self.row))?,
            col_drift_px: Finite::new(f64::from(self.col))?,
            ghost_correlation: Some(Correlation::new(self.correlation)?),
        })
    }
}

fn bailout(reason: IrBailoutReason) -> Result<IrRegistration, ColorError> {
    Ok(IrRegistration {
        applied: false,
        bailout_reason: Some(reason),
        row_drift_px: Finite::new(0.0)?,
        col_drift_px: Finite::new(0.0)?,
        ghost_correlation: None,
    })
}

pub(crate) fn verified_ir(capture: &CaptureRecord) -> Option<&ChannelPlane> {
    if capture.acquisition_kind.measures_hardware()
        && capture
            .actual_settings
            .as_ref()
            .is_some_and(|settings| settings.ir_verified_non_synthetic)
    {
        capture
            .channel_planes
            .iter()
            .find(|plane| plane.role == PlaneRole::Ir)
    } else {
        None
    }
}

fn policy(
    capture: &CaptureRecord,
    stock: StockMedium,
    ir: Option<&Ir16Image>,
) -> Option<IrBailoutReason> {
    if stock == StockMedium::PrintReflective {
        return Some(IrBailoutReason::NoIrPlaneOnReflectivePrint);
    }
    if ir.is_none() || verified_ir(capture).is_none() {
        return Some(IrBailoutReason::IrPlaneSynthetic);
    }
    if matches!(stock, StockMedium::SilverBw | StockMedium::Kodachrome) {
        return Some(IrBailoutReason::SilverBwDyeAbsorption);
    }
    None
}

pub(crate) fn validate_protected(
    image: &Rgb16Image,
    protected: &[BoundsPx],
) -> Result<(), ColorError> {
    if protected.iter().any(|&bounds| {
        let [_, _, x1, y1] = bounds.into();
        x1 > image.width() || y1 > image.height()
    }) {
        Err(ColorError::InvalidProtectedRegion)
    } else {
        Ok(())
    }
}

pub fn repair_ir(
    before: &Rgb16Image,
    registration_rgb: &Rgb16Image,
    ir: Option<&Ir16Image>,
    capture: &CaptureRecord,
    stock: StockMedium,
    protected: &[BoundsPx],
    options: IrOptions,
) -> Result<IrRepair, ColorError> {
    if before.width() == 0
        || before.height() == 0
        || before.dimensions() != registration_rgb.dimensions()
    {
        return Err(ColorError::InvalidDimensions);
    }
    if options.min_ghost_correlation.get() <= 0.0 {
        return Err(ColorError::InvalidCorrelationFloor);
    }
    validate_protected(before, protected)?;
    let unchanged = |registration| -> Result<IrRepair, ColorError> {
        let len = before.as_raw().len() / 3;
        Ok(IrRepair {
            image: before.clone(),
            registration,
            safety: safety(protected, None)?,
            candidate_mask: vec![0; len],
            effective_mask: vec![0; len],
            actual_changed_mask: vec![0; len],
        })
    };
    if let Some(reason) = policy(capture, stock, ir) {
        return unchanged(bailout(reason)?);
    }
    let ir = ir.ok_or(ColorError::InvalidIrPlane)?;
    if ir.dimensions() != before.dimensions() {
        return Err(ColorError::InvalidDimensions);
    }
    let (drift, sample_count) = register(registration_rgb, ir);
    let Some(drift) = drift else {
        return unchanged(bailout(IrBailoutReason::GhostCorrelationBelowFloor)?);
    };
    let statistical_floor = 4.0 / (sample_count as f64).sqrt();
    if drift.correlation < options.min_ghost_correlation.get().max(statistical_floor) {
        return unchanged(drift.registration(Some(IrBailoutReason::GhostCorrelationBelowFloor))?);
    }
    let candidate_mask = candidates(ir, drift);
    let mut effective_mask = candidate_mask.clone();
    let width = before.width() as usize;
    for &region in protected {
        let [x0, y0, x1, y1] = region.into();
        for y in y0 as usize..y1 as usize {
            effective_mask[y * width + x0 as usize..y * width + x1 as usize].fill(0);
        }
    }
    let mut image = before.clone();
    for (index, &selected) in effective_mask.iter().enumerate() {
        if selected != 0 {
            let x = (index % width) as u32;
            let y = (index / width) as u32;
            if let Some(pixel) = replacement(before, &candidate_mask, x, y) {
                image.put_pixel(x, y, pixel);
            }
        }
    }
    let actual_changed_mask = image
        .pixels()
        .zip(before.pixels())
        .map(|(after, before)| u8::from(after != before))
        .collect::<Vec<_>>();
    Ok(IrRepair {
        image,
        registration: drift.registration(None)?,
        safety: safety(protected, Some((&candidate_mask, &actual_changed_mask)))?,
        candidate_mask,
        effective_mask,
        actual_changed_mask,
    })
}

#[derive(Default)]
struct Pearson {
    count: f64,
    mean_x: f64,
    mean_y: f64,
    variance_x: f64,
    variance_y: f64,
    covariance: f64,
}

impl Pearson {
    fn add(&mut self, x: f64, y: f64) {
        self.count += 1.0;
        let dx = x - self.mean_x;
        let dy = y - self.mean_y;
        self.mean_x += dx / self.count;
        self.mean_y += dy / self.count;
        self.variance_x += dx * (x - self.mean_x);
        self.variance_y += dy * (y - self.mean_y);
        self.covariance += dx * (y - self.mean_y);
    }

    fn correlation(&self) -> Option<f64> {
        if self.count < 64.0 || self.variance_x <= 0.0 || self.variance_y <= 0.0 {
            None
        } else {
            Some((self.covariance / (self.variance_x * self.variance_y).sqrt()).clamp(-1.0, 1.0))
        }
    }
}

fn register(rgb: &Rgb16Image, ir: &Ir16Image) -> (Option<Drift>, usize) {
    let (width, height) = rgb.dimensions();
    let radius = 8u32.min(width / 4).min(height / 4);
    let area = f64::from(width - 2 * radius) * f64::from(height - 2 * radius);
    let stride = (area / 65536.0).sqrt().ceil().max(1.0) as usize;
    let samples = (radius..height - radius)
        .step_by(stride)
        .flat_map(|y| {
            (radius..width - radius).step_by(stride).map(move |x| {
                let [r, g, b] = rgb.get_pixel(x, y).0.map(f64::from);
                (x, y, 0.2126 * r + 0.7152 * g + 0.0722 * b)
            })
        })
        .collect::<Vec<_>>();
    let mut best: Option<Drift> = None;
    for row in -(radius as i32)..=radius as i32 {
        for col in -(radius as i32)..=radius as i32 {
            let mut pearson = Pearson::default();
            for &(x, y, luminance) in &samples {
                let aligned_x = (i64::from(x) + i64::from(col)) as u32;
                let aligned_y = (i64::from(y) + i64::from(row)) as u32;
                pearson.add(
                    luminance,
                    f64::from(ir.get_pixel(aligned_x, aligned_y).0[0]),
                );
            }
            if let Some(correlation) = pearson.correlation()
                && best.is_none_or(|best| {
                    correlation > best.correlation + 1e-12
                        || ((correlation - best.correlation).abs() <= 1e-12
                            && row.abs() + col.abs() < best.row.abs() + best.col.abs())
                })
            {
                best = Some(Drift {
                    row,
                    col,
                    correlation,
                });
            }
        }
    }
    (best, samples.len())
}

fn candidates(ir: &Ir16Image, drift: Drift) -> Vec<u8> {
    let (width, height) = ir.dimensions();
    let mut mask = vec![0; ir.as_raw().len()];
    for (x, y, _) in ir.enumerate_pixels() {
        let ix = i64::from(x) + i64::from(drift.col);
        let iy = i64::from(y) + i64::from(drift.row);
        if ix < 2 || iy < 2 || ix + 2 >= i64::from(width) || iy + 2 >= i64::from(height) {
            continue;
        }
        let mut neighborhood = [0u16; 25];
        let mut i = 0;
        for ny in iy - 2..=iy + 2 {
            for nx in ix - 2..=ix + 2 {
                neighborhood[i] = ir.get_pixel(nx as u32, ny as u32).0[0];
                i += 1;
            }
        }
        let median = *neighborhood.select_nth_unstable(12).1;
        let center = ir.get_pixel(ix as u32, iy as u32).0[0];
        if u32::from(center) * 100 < u32::from(median) * 65 && median.saturating_sub(center) >= 2048
        {
            mask[y as usize * width as usize + x as usize] = 1;
        }
    }
    mask
}

fn replacement(rgb: &Rgb16Image, candidate: &[u8], x: u32, y: u32) -> Option<Rgb<u16>> {
    let mut channels = [[0u16; 25]; 3];
    let mut count = 0;
    for ny in y.saturating_sub(2)..=y.saturating_add(2).min(rgb.height() - 1) {
        for nx in x.saturating_sub(2)..=x.saturating_add(2).min(rgb.width() - 1) {
            if candidate[ny as usize * rgb.width() as usize + nx as usize] == 0 {
                for (channel, value) in rgb.get_pixel(nx, ny).0.into_iter().enumerate() {
                    channels[channel][count] = value;
                }
                count += 1;
            }
        }
    }
    if count == 0 {
        None
    } else {
        Some(Rgb(channels.map(|mut channel| {
            *channel[..count].select_nth_unstable(count / 2).1
        })))
    }
}

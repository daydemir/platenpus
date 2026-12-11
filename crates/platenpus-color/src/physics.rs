use image::{DynamicImage, ExtendedColorType, ImageEncoder, Rgb, RgbImage};
use moxcms::{CmsError, ColorProfile, LocalizableString, ProfileText, ToneReprCurve};
use platenpus_contracts::{
    DensityFormula, FilmPhysics, Finite, Matrix3x3, NonBlankText, OpenUnitInterval, Operation,
    Polarity, StockMedium, UnitInterval, WorkingSpace, relative_optical_density,
};
use std::io::Cursor;

use crate::{ColorError, Ir16Image, Rgb16Image};

const IDENTITY: [f64; 9] = [1., 0., 0., 0., 1., 0., 0., 0., 1.];
const C41_CROSSTALK: [f64; 9] = [1.08, -0.06, -0.02, -0.04, 1.07, -0.03, -0.02, -0.05, 1.07];
const CROSSTALK_MODEL: &str = "platenpus-color/density-matrix-v1";
const PRINT_MODEL: &str = "platenpus-color/smoothstep-v1";
const FADE_MODEL: &str = "platenpus-color/beer-lambert-v1";

#[derive(Debug, Clone, PartialEq)]
pub enum FilmPhysicsInput {
    Explicit(FilmPhysics),
    Estimate {
        polarity: Polarity,
        stock_medium: StockMedium,
        crosstalk_3x3: Matrix3x3,
    },
}

impl From<FilmPhysics> for FilmPhysicsInput {
    fn from(value: FilmPhysics) -> Self {
        Self::Explicit(value)
    }
}

impl FilmPhysicsInput {
    pub fn from_parameters(
        polarity: Polarity,
        stock_medium: StockMedium,
        base: Option<[OpenUnitInterval; 3]>,
        crosstalk: Option<Matrix3x3>,
    ) -> Result<Self, ColorError> {
        let crosstalk_3x3 = match crosstalk {
            Some(matrix) => matrix,
            None => Matrix3x3::new(match stock_medium {
                StockMedium::C41 => C41_CROSSTALK,
                _ => IDENTITY,
            })?,
        };
        match base {
            Some(base) => Ok(Self::Explicit(default_physics(
                polarity,
                stock_medium,
                base,
                crosstalk_3x3,
            )?)),
            None => Ok(Self::Estimate {
                polarity,
                stock_medium,
                crosstalk_3x3,
            }),
        }
    }

    pub fn resolve(self, image: &Rgb16Image) -> Result<FilmPhysics, ColorError> {
        match self {
            Self::Explicit(physics) => Ok(physics),
            Self::Estimate {
                polarity,
                stock_medium,
                crosstalk_3x3,
            } => default_physics(polarity, stock_medium, estimate_base(image)?, crosstalk_3x3),
        }
    }

    pub fn render_operations(
        &self,
        survival: Option<[UnitInterval; 3]>,
    ) -> Result<Vec<Operation>, ColorError> {
        self.render_operations_with_curve(survival, None, None)
    }

    pub fn render_operations_with_curve(
        &self,
        survival: Option<[UnitInterval; 3]>,
        toe: Option<Finite>,
        shoulder: Option<Finite>,
    ) -> Result<Vec<Operation>, ColorError> {
        let matrix = match self {
            Self::Explicit(physics) => physics.crosstalk_3x3,
            Self::Estimate { crosstalk_3x3, .. } => *crosstalk_3x3,
        };
        let mut operations = Vec::new();
        if <[f64; 9]>::from(matrix) != IDENTITY {
            operations.push(Operation::CrosstalkUnmix {
                enabled: true,
                model_or_algo_hash: NonBlankText::new(CROSSTALK_MODEL)?,
            });
        }
        if let Some(survival_rgb) = survival {
            validate_survival(survival_rgb.map(UnitInterval::get))?;
            operations.push(Operation::BeerLambertFade {
                enabled: true,
                survival_rgb,
                model_or_algo_hash: NonBlankText::new(FADE_MODEL)?,
            });
        }
        if self.polarity() == Polarity::Negative {
            let toe = toe.unwrap_or(Finite::new(0.0)?);
            let shoulder = shoulder.unwrap_or(Finite::new(2.5)?);
            validate_curve(toe.get(), shoulder.get())?;
            operations.push(Operation::HdPrintCurve {
                enabled: true,
                toe,
                shoulder,
                model_or_algo_hash: NonBlankText::new(PRINT_MODEL)?,
            });
        } else if toe.is_some() || shoulder.is_some() {
            return Err(ColorError::UnsupportedPrintCurve);
        }
        Ok(operations)
    }

    pub fn polarity(&self) -> Polarity {
        match self {
            Self::Explicit(physics) => physics.polarity,
            Self::Estimate { polarity, .. } => *polarity,
        }
    }
}

fn default_physics(
    polarity: Polarity,
    stock_medium: StockMedium,
    film_base_tb: [OpenUnitInterval; 3],
    crosstalk_3x3: Matrix3x3,
) -> Result<FilmPhysics, ColorError> {
    Ok(FilmPhysics {
        polarity,
        stock_medium,
        film_base_tb,
        density_formula: DensityFormula::RelativeToBase,
        noise_floor_epsilon: OpenUnitInterval::new(1.0 / 65535.0)?,
        crosstalk_3x3,
    })
}

fn estimate_base(image: &Rgb16Image) -> Result<[OpenUnitInterval; 3], ColorError> {
    let count = u64::from(image.width()) * u64::from(image.height());
    if count == 0 {
        return Err(ColorError::InvalidDimensions);
    }
    let mut bins = vec![[0u64; 3]; 65536];
    for pixel in image.pixels() {
        for (channel, sample) in pixel.0.into_iter().enumerate() {
            bins[usize::from(sample)][channel] += 1;
        }
    }
    let highlight_rank = count - count / 100;
    let estimate = |channel: usize| {
        let mut cumulative = 0;
        for (sample, bin) in bins.iter().enumerate() {
            cumulative += bin[channel];
            if cumulative >= highlight_rank {
                return OpenUnitInterval::new(sample as f64 / 65535.0);
            }
        }
        Err(platenpus_contracts::ContractError::InvalidOpenUnitInterval)
    };
    Ok([estimate(0)?, estimate(1)?, estimate(2)?])
}

pub fn density_rgb(rgb: [u16; 3], physics: &FilmPhysics) -> Result<[f64; 3], ColorError> {
    let density = |channel: usize| {
        Ok::<_, ColorError>(relative_optical_density(
            UnitInterval::new(f64::from(rgb[channel]) / 65535.0)?,
            physics.film_base_tb[channel],
            physics.noise_floor_epsilon,
        ))
    };
    Ok([density(0)?, density(1)?, density(2)?])
}

fn multiply(matrix: [f64; 9], rgb: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|row| (0..3).map(|col| matrix[row * 3 + col] * rgb[col]).sum())
}

pub fn unmix_density(density: [f64; 3], matrix: Matrix3x3) -> [f64; 3] {
    multiply(matrix.into(), density)
}

pub fn hd_print_curve(density: f64, toe: f64, shoulder: f64) -> Result<f64, ColorError> {
    validate_curve(toe, shoulder)?;
    Ok(smoothstep(density, toe, shoulder))
}

fn validate_curve(toe: f64, shoulder: f64) -> Result<(), ColorError> {
    if !toe.is_finite() || !shoulder.is_finite() || toe < 0.0 || shoulder <= toe {
        return Err(ColorError::InvalidPrintCurve);
    }
    Ok(())
}

fn smoothstep(density: f64, toe: f64, shoulder: f64) -> f64 {
    let position = ((density - toe) / (shoulder - toe)).clamp(0.0, 1.0);
    position * position * (3.0 - 2.0 * position)
}

pub fn beer_lambert_recover(
    density: [f64; 3],
    survival: [UnitInterval; 3],
) -> Result<[f64; 3], ColorError> {
    let survival = survival.map(UnitInterval::get);
    validate_survival(survival)?;
    Ok(recover_density(density, survival).map(transmittance))
}

fn validate_survival(survival: [f64; 3]) -> Result<(), ColorError> {
    if survival.iter().any(|&value| value <= 0.0) {
        return Err(ColorError::ZeroSurvival);
    }
    Ok(())
}

fn recover_density(density: [f64; 3], survival: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|channel| density[channel] / survival[channel])
}

fn transmittance(density: f64) -> f64 {
    10f64.powf(-density).clamp(0.0, 1.0)
}

enum ToneModel {
    Positive,
    Negative { toe: f64, shoulder: f64 },
}

struct EnabledOperations {
    unmix: bool,
    tone: ToneModel,
    fade: Option<[f64; 3]>,
}

impl EnabledOperations {
    fn parse(operations: &[Operation], polarity: Polarity) -> Result<Self, ColorError> {
        let mut unmix = false;
        let mut tone = match polarity {
            Polarity::Positive => Some(ToneModel::Positive),
            Polarity::Negative => None,
        };
        let mut fade = None;
        for operation in operations {
            match operation {
                Operation::IccTransform { enabled: true, .. } => {
                    return Err(ColorError::UnsupportedIccTransform);
                }
                Operation::CrosstalkUnmix { enabled: true, .. } => {
                    if unmix {
                        return Err(ColorError::DuplicateOperation);
                    }
                    if fade.is_some() || matches!(tone, Some(ToneModel::Negative { .. })) {
                        return Err(ColorError::OperationOrder);
                    }
                    unmix = true;
                }
                Operation::HdPrintCurve {
                    enabled: true,
                    toe,
                    shoulder,
                    ..
                } => {
                    if polarity == Polarity::Positive {
                        return Err(ColorError::UnsupportedPrintCurve);
                    }
                    validate_curve(toe.get(), shoulder.get())?;
                    if tone
                        .replace(ToneModel::Negative {
                            toe: toe.get(),
                            shoulder: shoulder.get(),
                        })
                        .is_some()
                    {
                        return Err(ColorError::DuplicateOperation);
                    }
                }
                Operation::BeerLambertFade {
                    enabled: true,
                    survival_rgb,
                    ..
                } => {
                    if matches!(tone, Some(ToneModel::Negative { .. })) {
                        return Err(ColorError::OperationOrder);
                    }
                    let survival = survival_rgb.map(UnitInterval::get);
                    validate_survival(survival)?;
                    if fade.replace(survival).is_some() {
                        return Err(ColorError::DuplicateOperation);
                    }
                }
                _ => {}
            }
        }
        Ok(Self {
            unmix,
            tone: tone.ok_or(ColorError::MissingPrintCurve)?,
            fade,
        })
    }

    fn restore(
        &self,
        mut density: [f64; 3],
        physics: &FilmPhysics,
    ) -> Result<[u16; 3], ColorError> {
        if self.unmix {
            density = unmix_density(density, physics.crosstalk_3x3);
        }
        if let Some(survival) = self.fade {
            density = recover_density(density, survival);
        }
        if !density.iter().all(|value| value.is_finite()) {
            return Err(platenpus_contracts::ContractError::InvalidFinite.into());
        }
        let linear = match self.tone {
            ToneModel::Positive => density.map(transmittance),
            ToneModel::Negative { toe, shoulder } => {
                density.map(|value| smoothstep(value, toe, shoulder))
            }
        };
        Ok(linear.map(quantize_16))
    }
}

pub(crate) fn quantize_16(value: f64) -> u16 {
    (value.clamp(0.0, 1.0) * 65535.0).round() as u16
}

pub fn restore_rgb(
    image: &Rgb16Image,
    physics: &FilmPhysics,
    operations: &[Operation],
) -> Result<Rgb16Image, ColorError> {
    let enabled = EnabledOperations::parse(operations, physics.polarity)?;
    let mut restored = image.clone();
    for pixel in restored.pixels_mut() {
        *pixel = Rgb(enabled.restore(density_rgb(pixel.0, physics)?, physics)?);
    }
    Ok(restored)
}

pub fn srgb_oetf(linear: f64) -> f64 {
    let linear = linear.clamp(0.0, 1.0);
    if linear <= 0.0031308 {
        12.92 * linear
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    }
}

pub(crate) fn srgb_eotf(encoded: f64) -> f64 {
    if encoded <= 0.04045 {
        encoded / 12.92
    } else {
        ((encoded + 0.055) / 1.055).powf(2.4)
    }
}

pub fn working_space_name(space: WorkingSpace) -> &'static str {
    match space {
        WorkingSpace::LinearSrgb => "Linear sRGB",
        WorkingSpace::LinearAdobeRgb => "Linear Adobe RGB 1998",
        WorkingSpace::LinearDisplayP3 => "Linear Display P3",
        WorkingSpace::LinearProphotoRgb => "Linear ProPhoto RGB",
    }
}

fn linear_profile(space: WorkingSpace) -> ColorProfile {
    let mut profile = match space {
        WorkingSpace::LinearSrgb => ColorProfile::new_srgb(),
        WorkingSpace::LinearAdobeRgb => ColorProfile::new_adobe_rgb(),
        WorkingSpace::LinearDisplayP3 => ColorProfile::new_display_p3(),
        WorkingSpace::LinearProphotoRgb => ColorProfile::new_pro_photo_rgb(),
    };
    let linear = Some(ToneReprCurve::Parametric(vec![1.0]));
    profile.red_trc = linear.clone();
    profile.green_trc = linear.clone();
    profile.blue_trc = linear;
    profile.cicp = None;
    profile.description = Some(ProfileText::Localizable(vec![LocalizableString::new(
        "en".to_owned(),
        "US".to_owned(),
        working_space_name(space).to_owned(),
    )]));
    profile
}

fn encode_profile(profile: ColorProfile) -> Result<Vec<u8>, CmsError> {
    const ICC_CREATION_DATE: std::ops::Range<usize> = 24..36;
    let mut encoded = profile.encode()?;
    let fixed_date = [2000_u16, 1, 1, 0, 0, 0].map(u16::to_be_bytes);
    encoded
        .get_mut(ICC_CREATION_DATE)
        .ok_or(CmsError::InvalidProfile)?
        .copy_from_slice(fixed_date.as_flattened());
    Ok(encoded)
}

fn primaries_matrix(source: WorkingSpace, destination: WorkingSpace) -> [f64; 9] {
    if source == destination {
        return IDENTITY;
    }
    let matrix = linear_profile(source)
        .transform_matrix(&linear_profile(destination))
        .v;
    std::array::from_fn(|i| matrix[i / 3][i % 3])
}

fn transform_pixel(pixel: [u16; 3], matrix: [f64; 9]) -> [f64; 3] {
    multiply(matrix, pixel.map(|sample| f64::from(sample) / 65535.0))
}

pub fn convert_working_space(mut image: Rgb16Image, destination: WorkingSpace) -> Rgb16Image {
    if destination != WorkingSpace::LinearSrgb {
        let matrix = primaries_matrix(WorkingSpace::LinearSrgb, destination);
        for pixel in image.pixels_mut() {
            *pixel = Rgb(transform_pixel(pixel.0, matrix).map(quantize_16));
        }
    }
    image
}

pub fn preview_rgb(image: &Rgb16Image, space: WorkingSpace) -> RgbImage {
    let matrix = primaries_matrix(space, WorkingSpace::LinearSrgb);
    RgbImage::from_fn(image.width(), image.height(), |x, y| {
        let srgb = transform_pixel(image.get_pixel(x, y).0, matrix);
        Rgb(srgb.map(|value| (srgb_oetf(value) * 255.0).round() as u8))
    })
}

pub fn encode_preview(image: &Rgb16Image, space: WorkingSpace) -> Result<Vec<u8>, ColorError> {
    let preview = preview_rgb(image, space);
    let mut bytes = Vec::new();
    let mut encoder = image::codecs::png::PngEncoder::new(&mut bytes);
    encoder
        .set_icc_profile(encode_profile(ColorProfile::new_srgb())?)
        .map_err(image::ImageError::Unsupported)?;
    encoder.write_image(
        preview.as_raw(),
        preview.width(),
        preview.height(),
        ExtendedColorType::Rgb8,
    )?;
    Ok(bytes)
}

pub fn encode_master(image: &Rgb16Image, space: WorkingSpace) -> Result<Vec<u8>, ColorError> {
    let mut bytes = Cursor::new(Vec::new());
    let mut encoder = image::codecs::tiff::TiffEncoder::new(&mut bytes);
    encoder
        .set_icc_profile(encode_profile(linear_profile(space))?)
        .map_err(image::ImageError::Unsupported)?;
    let native_bytes = image
        .as_raw()
        .iter()
        .flat_map(|sample| sample.to_ne_bytes())
        .collect::<Vec<_>>();
    encoder.write_image(
        &native_bytes,
        image.width(),
        image.height(),
        ExtendedColorType::Rgb16,
    )?;
    Ok(bytes.into_inner())
}

pub fn encode_ir_master(image: Ir16Image) -> Result<Vec<u8>, ColorError> {
    let mut bytes = Cursor::new(Vec::new());
    DynamicImage::ImageLuma16(image).write_to(&mut bytes, image::ImageFormat::Tiff)?;
    Ok(bytes.into_inner())
}

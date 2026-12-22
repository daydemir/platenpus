use std::io::Cursor;

use image::{DynamicImage, ImageBuffer, ImageFormat, Pixel};
use platenpus_contracts::PointPx;

use crate::ExportError;

pub(crate) fn project_back(
    bytes: Vec<u8>,
    polygon: Option<&[PointPx]>,
    rotation: Option<f64>,
) -> Result<Vec<u8>, ExportError> {
    if polygon.is_none() && rotation.is_none_or(|angle| angle == 0.0) {
        return Ok(bytes);
    }
    let source = image::load_from_memory(&bytes).map_err(|_| ExportError::InvalidPayload)?;
    let (w, h) = (f64::from(source.width()), f64::from(source.height()));
    let polygon = polygon.map_or_else(
        || vec![[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]],
        |points| points.iter().copied().map(Into::into).collect(),
    );
    if polygon
        .iter()
        .any(|&[x, y]| x < 0.0 || y < 0.0 || x > w || y > h)
    {
        return Err(ExportError::InvalidProjection);
    }
    let mapping = BackMapping::new(&polygon, rotation.unwrap_or_default())?;
    let projected = match source {
        DynamicImage::ImageLuma8(image) => mapping.warp(&image)?.into(),
        DynamicImage::ImageLumaA8(image) => mapping.warp(&image)?.into(),
        DynamicImage::ImageRgb8(image) => mapping.warp(&image)?.into(),
        DynamicImage::ImageRgba8(image) => mapping.warp(&image)?.into(),
        DynamicImage::ImageLuma16(image) => mapping.warp(&image)?.into(),
        DynamicImage::ImageLumaA16(image) => mapping.warp(&image)?.into(),
        DynamicImage::ImageRgb16(image) => mapping.warp(&image)?.into(),
        DynamicImage::ImageRgba16(image) => mapping.warp(&image)?.into(),
        DynamicImage::ImageRgb32F(image) => mapping.warp(&image)?.into(),
        DynamicImage::ImageRgba32F(image) => mapping.warp(&image)?.into(),
        _ => return Err(ExportError::InvalidPayload),
    };
    let format = match projected {
        DynamicImage::ImageRgb32F(_) | DynamicImage::ImageRgba32F(_) => ImageFormat::Tiff,
        _ => ImageFormat::Png,
    };
    let mut output = Cursor::new(Vec::new());
    DynamicImage::write_to(&projected, &mut output, format)
        .map_err(|_| ExportError::InvalidPayload)?;
    Ok(output.into_inner())
}

struct BackMapping<'a> {
    polygon: &'a [[f64; 2]],
    width: u32,
    height: u32,
    center: [f64; 2],
    sin: f64,
    cos: f64,
}

impl<'a> BackMapping<'a> {
    fn new(polygon: &'a [[f64; 2]], rotation: f64) -> Result<Self, ExportError> {
        let (sin, cos) = rotation.to_radians().sin_cos();
        let mut min = [f64::INFINITY; 2];
        let mut max = [f64::NEG_INFINITY; 2];
        for &[x, y] in polygon {
            let aligned = [cos * x + sin * y, -sin * x + cos * y];
            for (axis, value) in aligned.into_iter().enumerate() {
                min[axis] = min[axis].min(value);
                max[axis] = max[axis].max(value);
            }
        }
        let size = [max[0] - min[0], max[1] - min[1]].map(f64::round);
        if size
            .iter()
            .any(|&axis| !(1.0..=f64::from(u32::MAX)).contains(&axis))
        {
            return Err(ExportError::InvalidProjection);
        }
        Ok(Self {
            polygon,
            width: size[0] as u32,
            height: size[1] as u32,
            center: [(min[0] + max[0]) / 2.0, (min[1] + max[1]) / 2.0],
            sin,
            cos,
        })
    }

    fn warp<P: Pixel + 'static>(
        &self,
        source: &ImageBuffer<P, Vec<P::Subpixel>>,
    ) -> Result<ImageBuffer<P, Vec<P::Subpixel>>, ExportError>
    where
        P::Subpixel: Default,
    {
        let len = (self.width as usize)
            .checked_mul(self.height as usize)
            .and_then(|count| count.checked_mul(usize::from(P::CHANNEL_COUNT)))
            .ok_or(ExportError::InvalidProjection)?;
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(len)
            .map_err(|_| ExportError::InvalidProjection)?;
        pixels.resize(len, P::Subpixel::default());
        let mut output = ImageBuffer::from_raw(self.width, self.height, pixels)
            .ok_or(ExportError::InvalidProjection)?;
        for (x, y, pixel) in output.enumerate_pixels_mut() {
            let x = self.center[0] + f64::from(x) + 0.5 - f64::from(self.width) / 2.0;
            let y = self.center[1] + f64::from(y) + 0.5 - f64::from(self.height) / 2.0;
            let (source_x, source_y) = (self.cos * x - self.sin * y, self.sin * x + self.cos * y);
            if source_x.is_finite()
                && source_y.is_finite()
                && source_x >= 0.0
                && source_y >= 0.0
                && source_x < f64::from(source.width())
                && source_y < f64::from(source.height())
                && self.contains(source_x, source_y)
                && let Some(sample) =
                    source.get_pixel_checked(source_x.floor() as u32, source_y.floor() as u32)
            {
                *pixel = *sample;
            }
        }
        Ok(output)
    }

    fn contains(&self, x: f64, y: f64) -> bool {
        self.polygon
            .iter()
            .zip(self.polygon.iter().cycle().skip(1))
            .fold(false, |inside, (&[x1, y1], &[x2, y2])| {
                inside ^ ((y1 > y) != (y2 > y) && x < x1 + (x2 - x1) * (y - y1) / (y2 - y1))
            })
    }
}

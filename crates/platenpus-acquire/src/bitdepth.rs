use image::{ImageDecoder, ImageFormat};
use platenpus_contracts::{
    BitDepth, ChannelOrder, ContainerBitDepth, DimensionsPx, ExifOrientation, PositiveFinite,
};
use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;
use std::path::Path;

use crate::error::AcquireError;

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct MeasuredDpi {
    pub x: PositiveFinite,
    pub y: PositiveFinite,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DepthVerdict {
    Native { bits: BitDepth },
    Padded { bits: BitDepth },
    RightAligned { max_bits: u32 },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ImageInspection {
    #[serde(skip)]
    format: ImageFormat,
    dimensions: DimensionsPx,
    container_bit_depth: ContainerBitDepth,
    depth_verdict: DepthVerdict,
    channel_order: ChannelOrder,
    has_alpha: bool,
    dpi: Option<MeasuredDpi>,
}

impl ImageInspection {
    pub const fn format(&self) -> ImageFormat {
        self.format
    }

    pub const fn dimensions(&self) -> DimensionsPx {
        self.dimensions
    }

    pub const fn container_bit_depth(&self) -> ContainerBitDepth {
        self.container_bit_depth
    }

    pub const fn depth_verdict(&self) -> DepthVerdict {
        self.depth_verdict
    }

    pub const fn channel_order(&self) -> ChannelOrder {
        self.channel_order
    }

    pub const fn has_alpha(&self) -> bool {
        self.has_alpha
    }

    pub const fn dpi(&self) -> Option<MeasuredDpi> {
        self.dpi
    }
}

pub fn inspect_file(path: &Path) -> Result<ImageInspection, AcquireError> {
    let bytes = std::fs::read(path).map_err(|source| AcquireError::io(path, source))?;
    inspect_bytes(&bytes)
}

pub fn inspect_bytes(bytes: &[u8]) -> Result<ImageInspection, AcquireError> {
    let format = image::guess_format(bytes)?;
    let mut decoder =
        image::ImageReader::with_format(std::io::Cursor::new(bytes), format).into_decoder()?;
    let orientation = ExifOrientation::try_from(decoder.orientation()?.to_exif())?;
    let decoded = image::DynamicImage::from_decoder(decoder)?;
    let mut inspection = inspect_dynamic(&decoded, orientation, format)?;
    inspection.dpi = image_dpi(bytes);
    Ok(inspection)
}

fn image_dpi(bytes: &[u8]) -> Option<MeasuredDpi> {
    match bytes {
        [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, ..] => png_dpi(bytes),
        [b'I', b'I', 42, 0, ..] | [b'M', b'M', 0, 42, ..] => tiff_dpi(bytes),
        [0xff, 0xd8, ..] => jpeg_dpi(bytes),
        _ => None,
    }
}

fn measured_dpi(x: f64, y: f64) -> Option<MeasuredDpi> {
    Some(MeasuredDpi {
        x: PositiveFinite::new(x).ok()?,
        y: PositiveFinite::new(y).ok()?,
    })
}

fn png_dpi(bytes: &[u8]) -> Option<MeasuredDpi> {
    let mut cursor = 8usize;
    while cursor + 8 <= bytes.len() {
        let length = u32::from_be_bytes(bytes.get(cursor..cursor + 4)?.try_into().ok()?) as usize;
        let kind = bytes.get(cursor + 4..cursor + 8)?;
        let start = cursor + 8;
        let end = start.checked_add(length)?;
        if end.checked_add(4)? > bytes.len() {
            return None;
        }
        if kind == b"pHYs" && length >= 9 {
            let x = u32::from_be_bytes(bytes.get(start..start + 4)?.try_into().ok()?);
            let y = u32::from_be_bytes(bytes.get(start + 4..start + 8)?.try_into().ok()?);
            return match bytes[start + 8] {
                1 => measured_dpi(f64::from(x) * 0.0254, f64::from(y) * 0.0254),
                _ => None,
            };
        }
        cursor = end + 4;
    }
    None
}

fn jpeg_dpi(bytes: &[u8]) -> Option<MeasuredDpi> {
    let mut rest = bytes.get(2..)?;
    while let [0xff, ..] = rest {
        rest = rest.get(1..)?;
        while rest.first() == Some(&0xff) {
            rest = rest.get(1..)?;
        }
        let marker = *rest.first()?;
        rest = rest.get(1..)?;
        match marker {
            0xd9 | 0xda => return None,
            0x01 | 0xd0..=0xd7 => continue,
            _ => {}
        }
        let length = usize::from(u16::from_be_bytes(rest.get(..2)?.try_into().ok()?));
        let segment = rest.get(2..length)?;
        if marker == 0xe0 && segment.starts_with(b"JFIF\0") {
            let scale = match *segment.get(7)? {
                1 => 1.0,
                2 => 2.54,
                _ => return None,
            };
            let x = u16::from_be_bytes(segment.get(8..10)?.try_into().ok()?);
            let y = u16::from_be_bytes(segment.get(10..12)?.try_into().ok()?);
            return measured_dpi(f64::from(x) * scale, f64::from(y) * scale);
        }
        rest = rest.get(length..)?;
    }
    None
}

fn tiff_dpi(bytes: &[u8]) -> Option<MeasuredDpi> {
    let little = match bytes.get(..4)? {
        [b'I', b'I', 42, 0] => true,
        [b'M', b'M', 0, 42] => false,
        _ => return None,
    };
    let read_u16 = |offset: usize| -> Option<u16> {
        let value = bytes.get(offset..offset + 2)?;
        Some(match little {
            true => u16::from_le_bytes([value[0], value[1]]),
            false => u16::from_be_bytes([value[0], value[1]]),
        })
    };
    let read_u32 = |offset| tiff_u32(bytes, offset, little);
    let ifd = read_u32(4)? as usize;
    let entries = read_u16(ifd)? as usize;
    let mut x_resolution = None;
    let mut y_resolution = None;
    let mut unit = None;
    for index in 0..entries {
        let entry = ifd + 2 + index * 12;
        let tag = read_u16(entry)?;
        let value_type = read_u16(entry + 2)?;
        let value = read_u32(entry + 8)? as usize;
        match (tag, value_type) {
            (282, 5) => x_resolution = rational(bytes, value, little),
            (283, 5) => y_resolution = rational(bytes, value, little),
            (296, 3) => unit = read_u16(entry + 8),
            _ => {}
        }
    }
    let scale = match unit.unwrap_or(2) {
        2 => 1.0,
        3 => 2.54,
        _ => return None,
    };
    measured_dpi(x_resolution? * scale, y_resolution? * scale)
}

fn tiff_u32(bytes: &[u8], offset: usize, little: bool) -> Option<u32> {
    let value = bytes.get(offset..offset.checked_add(4)?)?.try_into().ok()?;
    Some(if little {
        u32::from_le_bytes(value)
    } else {
        u32::from_be_bytes(value)
    })
}

fn rational(bytes: &[u8], offset: usize, little: bool) -> Option<f64> {
    let numerator = tiff_u32(bytes, offset, little)?;
    let denominator = tiff_u32(bytes, offset.checked_add(4)?, little)?;
    match denominator {
        0 => None,
        _ => Some(f64::from(numerator) / f64::from(denominator)),
    }
}

#[derive(Debug, Clone, Copy)]
enum SampleView<'a> {
    Bytes {
        samples: &'a [u8],
        channels: usize,
        color_channels: usize,
    },
    Words {
        samples: &'a [u16],
        channels: usize,
        color_channels: usize,
    },
    Floats {
        samples: &'a [f32],
        channels: usize,
        color_channels: usize,
    },
}

impl SampleView<'_> {
    const fn container(self) -> ContainerBitDepth {
        match self {
            Self::Bytes { .. } => ContainerBitDepth::Bit8,
            Self::Words { .. } => ContainerBitDepth::Bit16,
            Self::Floats { .. } => ContainerBitDepth::Bit32,
        }
    }

    fn for_each_color(self, mut sink: impl FnMut(u16)) {
        let (channels, color_channels) = match self {
            Self::Bytes {
                channels,
                color_channels,
                ..
            }
            | Self::Words {
                channels,
                color_channels,
                ..
            }
            | Self::Floats {
                channels,
                color_channels,
                ..
            } => (channels, color_channels),
        };
        match self {
            Self::Bytes { samples, .. } => samples
                .chunks_exact(channels)
                .flat_map(|pixel| &pixel[..color_channels])
                .for_each(|sample| sink(u16::from(*sample))),
            Self::Words { samples, .. } => samples
                .chunks_exact(channels)
                .flat_map(|pixel| &pixel[..color_channels])
                .for_each(|sample| sink(*sample)),
            Self::Floats { samples, .. } => samples
                .chunks_exact(channels)
                .flat_map(|pixel| &pixel[..color_channels])
                .for_each(|sample| sink(float_sample(*sample))),
        }
    }
}

fn float_sample(value: f32) -> u16 {
    let clamped = value.clamp(0.0, 1.0);
    (clamped * 65535.0).round() as u16
}

fn inspect_dynamic(
    decoded: &image::DynamicImage,
    orientation: ExifOrientation,
    format: ImageFormat,
) -> Result<ImageInspection, AcquireError> {
    let (view, channel_order, has_alpha) = sample_view(decoded)?;
    let width = NonZeroU32::new(decoded.width()).ok_or(AcquireError::EmptyImage)?;
    let height = NonZeroU32::new(decoded.height()).ok_or(AcquireError::EmptyImage)?;
    let container = view.container();
    let depth_verdict = quantized(view);
    Ok(ImageInspection {
        format,
        dimensions: DimensionsPx {
            width,
            height,
            exif_orientation: orientation,
        },
        container_bit_depth: container,
        depth_verdict,
        channel_order,
        has_alpha,
        dpi: None,
    })
}

fn sample_view(
    decoded: &image::DynamicImage,
) -> Result<(SampleView<'_>, ChannelOrder, bool), AcquireError> {
    Ok(match decoded {
        image::DynamicImage::ImageLuma8(buffer) => (
            SampleView::Bytes {
                samples: buffer.as_raw(),
                channels: 1,
                color_channels: 1,
            },
            ChannelOrder::Gray,
            false,
        ),
        image::DynamicImage::ImageLumaA8(buffer) => (
            SampleView::Bytes {
                samples: buffer.as_raw(),
                channels: 2,
                color_channels: 1,
            },
            ChannelOrder::Gray,
            true,
        ),
        image::DynamicImage::ImageRgb8(buffer) => (
            SampleView::Bytes {
                samples: buffer.as_raw(),
                channels: 3,
                color_channels: 3,
            },
            ChannelOrder::Rgb,
            false,
        ),
        image::DynamicImage::ImageRgba8(buffer) => (
            SampleView::Bytes {
                samples: buffer.as_raw(),
                channels: 4,
                color_channels: 3,
            },
            ChannelOrder::Rgb,
            true,
        ),
        image::DynamicImage::ImageLuma16(buffer) => (
            SampleView::Words {
                samples: buffer.as_raw(),
                channels: 1,
                color_channels: 1,
            },
            ChannelOrder::Gray,
            false,
        ),
        image::DynamicImage::ImageLumaA16(buffer) => (
            SampleView::Words {
                samples: buffer.as_raw(),
                channels: 2,
                color_channels: 1,
            },
            ChannelOrder::Gray,
            true,
        ),
        image::DynamicImage::ImageRgb16(buffer) => (
            SampleView::Words {
                samples: buffer.as_raw(),
                channels: 3,
                color_channels: 3,
            },
            ChannelOrder::Rgb,
            false,
        ),
        image::DynamicImage::ImageRgba16(buffer) => (
            SampleView::Words {
                samples: buffer.as_raw(),
                channels: 4,
                color_channels: 3,
            },
            ChannelOrder::Rgb,
            true,
        ),
        image::DynamicImage::ImageRgb32F(buffer) => (
            SampleView::Floats {
                samples: buffer.as_raw(),
                channels: 3,
                color_channels: 3,
            },
            ChannelOrder::Rgb,
            false,
        ),
        image::DynamicImage::ImageRgba32F(buffer) => (
            SampleView::Floats {
                samples: buffer.as_raw(),
                channels: 4,
                color_channels: 3,
            },
            ChannelOrder::Rgb,
            true,
        ),
        _ => return Err(AcquireError::UnsupportedPixelLayout),
    })
}

const PRECISIONS: [(u32, BitDepth); 4] = [
    (8, BitDepth::Bit8),
    (10, BitDepth::Bit10),
    (12, BitDepth::Bit12),
    (14, BitDepth::Bit14),
];

struct Measurements {
    distinct: bool,
    max_sample: u16,
    replicated: [bool; 4],
    aligned: [bool; 4],
}

fn measure(view: SampleView<'_>) -> Measurements {
    let mut first = None;
    let mut measured = Measurements {
        distinct: false,
        max_sample: 0,
        replicated: [true; 4],
        aligned: [true; 4],
    };
    view.for_each_color(|sample| {
        measured.max_sample = measured.max_sample.max(sample);
        measured.distinct |= *first.get_or_insert(sample) != sample;
        for (index, (bits, _)) in PRECISIONS.iter().enumerate() {
            let shift = 16 - bits;
            if measured.replicated[index] {
                let top = sample >> shift;
                measured.replicated[index] = sample == (top << shift) | (top >> (bits - shift));
            }
            if measured.aligned[index] {
                measured.aligned[index] = sample & ((1u16 << shift) - 1) == 0;
            }
        }
    });
    measured
}

fn quantized(view: SampleView<'_>) -> DepthVerdict {
    match view.container() {
        ContainerBitDepth::Bit16 => classify_sixteen(measure(view)),
        ContainerBitDepth::Bit32 => {
            let mut union = 0u16;
            view.for_each_color(|sample| union |= sample);
            DepthVerdict::Native {
                bits: depth_for_bits(16 - union.trailing_zeros().min(16)),
            }
        }
        ContainerBitDepth::Bit1 | ContainerBitDepth::Bit8 => DepthVerdict::Native {
            bits: BitDepth::Bit8,
        },
    }
}

fn classify_sixteen(measurements: Measurements) -> DepthVerdict {
    if measurements.distinct {
        if measurements.max_sample <= u16::from(u8::MAX) {
            return DepthVerdict::Padded {
                bits: BitDepth::Bit8,
            };
        }
        for (index, (_, bits)) in PRECISIONS.iter().enumerate() {
            if measurements.replicated[index] || measurements.aligned[index] {
                return DepthVerdict::Padded { bits: *bits };
            }
        }
        let max_bits = 16 - measurements.max_sample.leading_zeros();
        if max_bits < 16 {
            return DepthVerdict::RightAligned { max_bits };
        }
    }
    DepthVerdict::Native {
        bits: BitDepth::Bit16,
    }
}

const fn depth_for_bits(bits: u32) -> BitDepth {
    match bits {
        0..=8 => BitDepth::Bit8,
        9..=10 => BitDepth::Bit10,
        11..=12 => BitDepth::Bit12,
        13..=14 => BitDepth::Bit14,
        _ => BitDepth::Bit16,
    }
}

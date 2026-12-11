use image::ImageDecoder;
use platenpus_contracts::{
    BitDepth, ChannelOrder, ContainerBitDepth, DimensionsPx, ExifOrientation, PositiveFinite,
};
use serde::Serialize;
use std::num::NonZeroU32;
use std::path::Path;

use crate::error::AcquireError;

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct MeasuredDpi {
    pub x: PositiveFinite,
    pub y: PositiveFinite,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ImageInspection {
    dimensions: DimensionsPx,
    container_bit_depth: ContainerBitDepth,
    effective_bit_depth: BitDepth,
    padded_bit_depth: bool,
    ambiguous_right_aligned: bool,
    channel_order: ChannelOrder,
    has_alpha: bool,
    dpi: Option<MeasuredDpi>,
}

impl ImageInspection {
    pub const fn dimensions(&self) -> DimensionsPx {
        self.dimensions
    }

    pub const fn container_bit_depth(&self) -> ContainerBitDepth {
        self.container_bit_depth
    }

    pub const fn effective_bit_depth(&self) -> BitDepth {
        self.effective_bit_depth
    }

    pub const fn padded_bit_depth(&self) -> bool {
        self.padded_bit_depth
    }

    pub const fn is_ambiguous_right_aligned(&self) -> bool {
        self.ambiguous_right_aligned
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
    let mut decoder =
        image::ImageReader::with_format(std::io::Cursor::new(bytes), image::guess_format(bytes)?)
            .into_decoder()?;
    let orientation = ExifOrientation::try_from(decoder.orientation()?.to_exif())?;
    let decoded = image::DynamicImage::from_decoder(decoder)?;
    let mut inspection = inspect_dynamic(&decoded, orientation)?;
    inspection.dpi = image_dpi(bytes);
    Ok(inspection)
}

fn image_dpi(bytes: &[u8]) -> Option<MeasuredDpi> {
    match bytes {
        [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, ..] => png_dpi(bytes),
        [b'I', b'I', 42, 0, ..] | [b'M', b'M', 0, 42, ..] => tiff_dpi(bytes),
        _ => None,
    }
}

fn measured_dpi(x: f64, y: f64) -> Option<MeasuredDpi> {
    if x.is_finite() && x > 0.0 && y.is_finite() && y > 0.0 {
        Some(MeasuredDpi {
            x: PositiveFinite::new(x).ok()?,
            y: PositiveFinite::new(y).ok()?,
        })
    } else {
        None
    }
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
    let read_u32 = |offset: usize| -> Option<u32> {
        let value = bytes.get(offset..offset + 4)?;
        Some(match little {
            true => u32::from_le_bytes([value[0], value[1], value[2], value[3]]),
            false => u32::from_be_bytes([value[0], value[1], value[2], value[3]]),
        })
    };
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

fn rational(bytes: &[u8], offset: usize, little: bool) -> Option<f64> {
    let read = |start: usize| -> Option<u32> {
        let value = bytes.get(start..start + 4)?;
        Some(match little {
            true => u32::from_le_bytes([value[0], value[1], value[2], value[3]]),
            false => u32::from_be_bytes([value[0], value[1], value[2], value[3]]),
        })
    };
    let numerator = read(offset)?;
    let denominator = read(offset + 4)?;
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
) -> Result<ImageInspection, AcquireError> {
    let (view, channel_order, has_alpha) = sample_view(decoded)?;
    let width = NonZeroU32::new(decoded.width()).ok_or(AcquireError::EmptyImage)?;
    let height = NonZeroU32::new(decoded.height()).ok_or(AcquireError::EmptyImage)?;
    let container = view.container();
    let (effective_bit_depth, padded_bit_depth, ambiguous_right_aligned) = quantized(view);
    Ok(ImageInspection {
        dimensions: DimensionsPx {
            width,
            height,
            exif_orientation: orientation,
        },
        container_bit_depth: container,
        effective_bit_depth,
        padded_bit_depth,
        ambiguous_right_aligned,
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

fn quantized(view: SampleView<'_>) -> (BitDepth, bool, bool) {
    match view.container() {
        ContainerBitDepth::Bit16 => classify_sixteen(measure(view)),
        ContainerBitDepth::Bit32 => {
            let mut union = 0u16;
            view.for_each_color(|sample| union |= sample);
            (
                depth_for_bits(16 - union.trailing_zeros().min(16)),
                false,
                false,
            )
        }
        ContainerBitDepth::Bit1 | ContainerBitDepth::Bit8 => (BitDepth::Bit8, false, false),
    }
}

fn classify_sixteen(measurements: Measurements) -> (BitDepth, bool, bool) {
    if !measurements.distinct {
        return (BitDepth::Bit16, false, false);
    }
    if measurements.max_sample <= u16::from(u8::MAX) {
        return (BitDepth::Bit8, true, false);
    }
    for (index, (_, depth)) in PRECISIONS.iter().enumerate() {
        if measurements.replicated[index] || measurements.aligned[index] {
            return (*depth, true, false);
        }
    }
    (BitDepth::Bit16, false, measurements.max_sample < 4096)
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

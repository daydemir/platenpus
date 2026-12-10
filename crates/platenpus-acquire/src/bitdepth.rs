use platenpus_contracts::{
    BitDepth, ChannelOrder, ContainerBitDepth, DimensionsPx, ExifOrientation,
};
use serde::Serialize;
use std::num::NonZeroU32;
use std::path::Path;

use crate::error::AcquireError;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ImageInspection {
    pub dimensions: DimensionsPx,
    pub container_bit_depth: ContainerBitDepth,
    pub effective_bit_depth: BitDepth,
    pub padded_bit_depth: bool,
    pub channel_order: ChannelOrder,
    pub has_alpha: bool,
}

pub fn inspect_file(path: &Path) -> Result<ImageInspection, AcquireError> {
    inspect_file_with(path, false)
}

pub fn inspect_file_with(
    path: &Path,
    require_true_16bit: bool,
) -> Result<ImageInspection, AcquireError> {
    let bytes = std::fs::read(path).map_err(|source| AcquireError::io(path, source))?;
    inspect_bytes_with(&bytes, require_true_16bit)
}

pub fn inspect_bytes(bytes: &[u8]) -> Result<ImageInspection, AcquireError> {
    inspect_bytes_with(bytes, false)
}

pub fn inspect_bytes_with(
    bytes: &[u8],
    require_true_16bit: bool,
) -> Result<ImageInspection, AcquireError> {
    let decoded = image::load_from_memory(bytes)?;
    let inspection = inspect_dynamic(&decoded)?;
    match require_true_16bit && inspection.padded_bit_depth {
        true => Err(AcquireError::PaddedBitDepth {
            container: inspection.container_bit_depth,
            effective: inspection.effective_bit_depth,
        }),
        false => Ok(inspection),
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

fn inspect_dynamic(decoded: &image::DynamicImage) -> Result<ImageInspection, AcquireError> {
    let (view, channel_order, has_alpha) = sample_view(decoded);
    let width = NonZeroU32::new(decoded.width()).ok_or(AcquireError::EmptyImage)?;
    let height = NonZeroU32::new(decoded.height()).ok_or(AcquireError::EmptyImage)?;
    let container = view.container();
    let measurements = measure(view);
    Ok(ImageInspection {
        dimensions: DimensionsPx {
            width,
            height,
            exif_orientation: ExifOrientation::Normal,
        },
        container_bit_depth: container,
        effective_bit_depth: effective_bit_depth(measurements, container),
        padded_bit_depth: padded_16bit(measurements, container),
        channel_order,
        has_alpha,
    })
}

fn sample_view(decoded: &image::DynamicImage) -> (SampleView<'_>, ChannelOrder, bool) {
    match decoded {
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
        _ => (
            SampleView::Bytes {
                samples: &[],
                channels: 1,
                color_channels: 1,
            },
            ChannelOrder::Unknown,
            false,
        ),
    }
}

#[derive(Debug, Clone, Copy)]
struct Measurements {
    distinct: bool,
    all_multiples_of_257: bool,
    all_low_byte_zero: bool,
    used_bits: u16,
    trailing_zero_bits: u16,
}

fn measure(view: SampleView<'_>) -> Measurements {
    let mut first: Option<u16> = None;
    let mut distinct = false;
    let mut all_multiples_of_257 = true;
    let mut all_low_byte_zero = true;
    let mut used = 0u16;
    view.for_each_color(|sample| {
        used |= sample;
        match first {
            None => first = Some(sample),
            Some(previous) if previous != sample => distinct = true,
            Some(_) => {}
        }
        if sample % 257 != 0 {
            all_multiples_of_257 = false;
        }
        if sample & 0x00FF != 0 {
            all_low_byte_zero = false;
        }
    });
    Measurements {
        distinct,
        all_multiples_of_257,
        all_low_byte_zero,
        used_bits: 16 - used.leading_zeros() as u16,
        trailing_zero_bits: used.trailing_zeros() as u16,
    }
}

fn padded_16bit(measurements: Measurements, container: ContainerBitDepth) -> bool {
    container == ContainerBitDepth::Bit16
        && measurements.distinct
        && (measurements.all_multiples_of_257 || measurements.all_low_byte_zero)
}

fn effective_bit_depth(measurements: Measurements, container: ContainerBitDepth) -> BitDepth {
    if container == ContainerBitDepth::Bit8 {
        return BitDepth::Bit8;
    }
    if measurements.distinct && measurements.all_multiples_of_257 {
        return BitDepth::Bit8;
    }
    let shifted = measurements
        .used_bits
        .saturating_sub(measurements.trailing_zero_bits);
    match shifted {
        10 => BitDepth::Bit10,
        12 => BitDepth::Bit12,
        14 => BitDepth::Bit14,
        _ => depth_for_bits(measurements.used_bits),
    }
}

const fn depth_for_bits(bits: u16) -> BitDepth {
    match bits {
        0..=8 => BitDepth::Bit8,
        9..=10 => BitDepth::Bit10,
        11..=12 => BitDepth::Bit12,
        13..=14 => BitDepth::Bit14,
        _ => BitDepth::Bit16,
    }
}

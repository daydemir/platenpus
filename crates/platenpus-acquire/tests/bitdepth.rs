use image::{DynamicImage, ImageBuffer, ImageFormat, Rgb, RgbImage};
use platenpus_acquire::{AcquireError, DepthVerdict, HardwareScan, ImageInspection, inspect_bytes};
use platenpus_contracts::{
    Backend, BitDepth, ChannelOrder, ContainerBitDepth, Device, ExifOrientation, MediaSource,
    NonBlankText, PositiveFinite, RequestedSettings, TransferFunction, Transport,
};
use platenpus_fixtures::png_with_dpi;

fn encode(dynamic: &DynamicImage, format: ImageFormat) -> Vec<u8> {
    let mut buffer = std::io::Cursor::new(Vec::new());
    dynamic.write_to(&mut buffer, format).expect("encode");
    buffer.into_inner()
}

fn true_16bit() -> DynamicImage {
    DynamicImage::ImageRgb16(ImageBuffer::from_fn(96, 64, |x, y| {
        let value = 1024 + ((x * 613 + y * 977) % 60_000) as u16;
        Rgb([value, value.wrapping_add(7), value.wrapping_add(13)])
    }))
}

fn dark_16bit() -> DynamicImage {
    DynamicImage::ImageRgb16(ImageBuffer::from_fn(96, 64, |x, y| {
        let value = 300 + ((x * 37 + y * 79) % 4700) as u16;
        Rgb([value, value + 1, value + 3])
    }))
}

fn high_byte_padded_sixteen() -> DynamicImage {
    DynamicImage::ImageRgb16(ImageBuffer::from_fn(96, 64, |x, y| {
        let value = ((x * 7 + y * 3) % 256) as u16 * 257;
        Rgb([value, value, value])
    }))
}

fn low_byte_zero_sixteen() -> DynamicImage {
    DynamicImage::ImageRgb16(ImageBuffer::from_fn(96, 64, |x, y| {
        let value = ((x * 5 + y * 11) % 256) as u16;
        Rgb([value << 8, value << 8, value << 8])
    }))
}

fn unshifted_eight_in_sixteen() -> DynamicImage {
    DynamicImage::ImageRgb16(ImageBuffer::from_fn(96, 64, |x, y| {
        let value = ((x * 5 + y * 11) % 256) as u16;
        Rgb([value, value / 2, value / 3])
    }))
}

fn eight_bit() -> DynamicImage {
    DynamicImage::ImageRgb8(RgbImage::from_fn(96, 64, |x, y| {
        let value = ((x * 5 + y * 11) % 256) as u8;
        Rgb([value, value / 2, value / 3])
    }))
}

fn right_aligned_twelve_bit() -> DynamicImage {
    DynamicImage::ImageRgb16(ImageBuffer::from_fn(64, 48, |x, y| {
        let value = ((x * 97 + y * 31) % 4096) as u16;
        Rgb([value, value, value])
    }))
}

fn assert_true16(inspection: &ImageInspection) {
    assert_eq!(inspection.container_bit_depth(), ContainerBitDepth::Bit16);
    assert_eq!(
        inspection.depth_verdict(),
        DepthVerdict::Native {
            bits: BitDepth::Bit16
        }
    );
    assert_eq!(inspection.channel_order(), ChannelOrder::Rgb);
}

#[test]
fn true_16_bit_png_and_tiff_keep_full_precision() {
    for format in [ImageFormat::Png, ImageFormat::Tiff] {
        let bytes = encode(&true_16bit(), format);
        assert_true16(&inspect_bytes(&bytes).expect("inspect"));
    }
}

#[test]
fn dark_samples_without_high_bits_are_ambiguous() {
    let bytes = png_with_dpi(&encode(&dark_16bit(), ImageFormat::Png), 300);
    assert_eq!(
        inspect_bytes(&bytes).expect("inspect").depth_verdict(),
        DepthVerdict::RightAligned { max_bits: 13 }
    );
    assert!(matches!(
        measured(bytes, BitDepth::Bit16),
        Err(AcquireError::AmbiguousBitDepth)
    ));
}

#[test]
fn eight_bit_samples_padded_into_sixteen_bit_are_rejected() {
    let bytes = encode(&high_byte_padded_sixteen(), ImageFormat::Png);
    let inspection = inspect_bytes(&bytes).expect("inspect");
    assert_eq!(inspection.container_bit_depth(), ContainerBitDepth::Bit16);
    assert_eq!(
        inspection.depth_verdict(),
        DepthVerdict::Padded {
            bits: BitDepth::Bit8
        }
    );
}

#[test]
fn left_shifted_samples_with_a_zero_low_byte_are_padded() {
    let bytes = encode(&low_byte_zero_sixteen(), ImageFormat::Png);
    let inspection = inspect_bytes(&bytes).expect("inspect");
    assert_eq!(
        inspection.depth_verdict(),
        DepthVerdict::Padded {
            bits: BitDepth::Bit8
        }
    );
}

#[test]
fn unshifted_eight_bit_samples_in_a_sixteen_bit_container_are_padded() {
    let bytes = encode(&unshifted_eight_in_sixteen(), ImageFormat::Png);
    let inspection = inspect_bytes(&bytes).expect("inspect");
    assert_eq!(inspection.container_bit_depth(), ContainerBitDepth::Bit16);
    assert_eq!(
        inspection.depth_verdict(),
        DepthVerdict::Padded {
            bits: BitDepth::Bit8
        }
    );
}

#[test]
fn eight_bit_containers_are_reported_without_padding() {
    let bytes = encode(&eight_bit(), ImageFormat::Png);
    let inspection = inspect_bytes(&bytes).expect("inspect");
    assert_eq!(inspection.container_bit_depth(), ContainerBitDepth::Bit8);
    assert_eq!(
        inspection.depth_verdict(),
        DepthVerdict::Native {
            bits: BitDepth::Bit8
        }
    );
}

#[test]
fn left_aligned_twelve_bit_samples_report_twelve_bits() {
    let dynamic = DynamicImage::ImageRgb16(ImageBuffer::from_fn(64, 48, |x, y| {
        let value = (((x * 97 + y * 31) % 4096) as u16) << 4;
        Rgb([value, value, value])
    }));
    let bytes = encode(&dynamic, ImageFormat::Png);
    let inspection = inspect_bytes(&bytes).expect("inspect");
    assert_eq!(inspection.container_bit_depth(), ContainerBitDepth::Bit16);
    assert_eq!(
        inspection.depth_verdict(),
        DepthVerdict::Padded {
            bits: BitDepth::Bit12
        }
    );
}

fn measured(bytes: Vec<u8>, requested_depth: BitDepth) -> Result<HardwareScan, AcquireError> {
    let inspection = inspect_bytes(&bytes)?;
    HardwareScan::measured(
        Device {
            manufacturer: NonBlankText::new("Test")?,
            model: NonBlankText::new("Scanner")?,
            transport: Transport::Sane,
            serial_hash: None,
        },
        Backend {
            name: NonBlankText::new("test")?,
            version: NonBlankText::new("1")?,
        },
        &RequestedSettings {
            dpi: PositiveFinite::new(300.0)?,
            bit_depth_per_channel: requested_depth,
            media_source: MediaSource::Platen,
            request_ir: false,
            exposure_ev: None,
        },
        TransferFunction::Unknown,
        inspection,
        bytes,
    )
}

#[test]
fn right_aligned_twelve_bit_samples_are_ambiguous() {
    let bytes = png_with_dpi(&encode(&right_aligned_twelve_bit(), ImageFormat::Png), 300);
    let inspection = inspect_bytes(&bytes).expect("inspect");
    assert_eq!(inspection.container_bit_depth(), ContainerBitDepth::Bit16);
    assert_eq!(
        inspection.depth_verdict(),
        DepthVerdict::RightAligned { max_bits: 12 }
    );
    for depth in [BitDepth::Bit8, BitDepth::Bit12, BitDepth::Bit16] {
        assert!(matches!(
            measured(bytes.clone(), depth),
            Err(AcquireError::AmbiguousBitDepth)
        ));
    }
}

#[test]
fn replicated_samples_are_detected_at_each_precision() {
    for (bits, depth) in [
        (8, BitDepth::Bit8),
        (10, BitDepth::Bit10),
        (12, BitDepth::Bit12),
        (14, BitDepth::Bit14),
    ] {
        let image = DynamicImage::ImageRgb16(ImageBuffer::from_fn(64, 48, |x, y| {
            let v = ((x * 97 + y * 31) % (1 << bits)) as u16;
            let value = (v << (16 - bits)) | (v >> (2 * bits - 16));
            Rgb([value; 3])
        }));
        let bytes = encode(&image, ImageFormat::Png);
        let inspection = inspect_bytes(&bytes).expect("inspect");
        assert_eq!(
            inspection.depth_verdict(),
            DepthVerdict::Padded { bits: depth }
        );
    }
}

#[test]
fn alpha_is_measured_but_excluded_from_the_colour_sample_stream() {
    let dynamic = DynamicImage::ImageRgba16(ImageBuffer::<image::Rgba<u16>, Vec<u16>>::from_fn(
        32,
        32,
        |x, y| {
            let value = 3000 + ((x * 211 + y * 97) % 50_000) as u16;
            image::Rgba([value, value.wrapping_mul(3), value.wrapping_mul(5), 65_535])
        },
    ));
    let bytes = encode(&dynamic, ImageFormat::Tiff);
    let inspection = inspect_bytes(&bytes).expect("inspect");
    assert!(inspection.has_alpha());
    assert_eq!(inspection.channel_order(), ChannelOrder::Rgb);
    assert_eq!(
        inspection.depth_verdict(),
        DepthVerdict::Native {
            bits: BitDepth::Bit16
        }
    );
}

#[test]
fn png_physical_resolution_becomes_measured_dpi() {
    let bytes = png_with_dpi(&encode(&true_16bit(), ImageFormat::Png), 600);
    let inspection = inspect_bytes(&bytes).expect("inspect");
    let dpi = inspection.dpi().expect("dpi");
    assert!((dpi.x.get() - 600.0).abs() < 0.01);
    assert!((dpi.y.get() - 600.0).abs() < 0.01);
}

#[test]
fn tiff_resolution_tags_become_measured_dpi() {
    let image = ImageBuffer::from_fn(32, 24, |x, y| {
        let value = 2000 + ((x * 211 + y * 97) % 50_000) as u16;
        Rgb([value, value.wrapping_mul(3), value.wrapping_mul(5)])
    });
    let bytes = platenpus_fixtures::encode_tiff_rgb16(&image, 1200);
    let inspection = inspect_bytes(&bytes).expect("inspect");
    let dpi = inspection.dpi().expect("dpi");
    assert_eq!(dpi.x.get(), 1200.0);
    assert_eq!(dpi.y.get(), 1200.0);
}

#[test]
fn images_without_resolution_metadata_have_no_measured_dpi() {
    let bytes = encode(&true_16bit(), ImageFormat::Png);
    assert!(inspect_bytes(&bytes).expect("inspect").dpi().is_none());
}

#[test]
fn corrupt_bytes_fail_fast_instead_of_guessing() {
    assert!(matches!(
        inspect_bytes(b"not an image"),
        Err(AcquireError::Decode(_))
    ));
}

#[test]
fn tiff_without_resolution_unit_defaults_to_inches_and_reads_orientation() {
    let image = ImageBuffer::from_fn(32, 24, |x, y| Rgb([(x * 211 + y * 97) as u16; 3]));
    let mut bytes = platenpus_fixtures::encode_tiff_rgb16(&image, 1200);
    let last_entry = 10 + 12 * 12;
    assert_eq!(&bytes[last_entry..last_entry + 2], &296u16.to_le_bytes());
    bytes[last_entry..last_entry + 2].copy_from_slice(&274u16.to_le_bytes());
    bytes[last_entry + 8..last_entry + 12].copy_from_slice(&6u32.to_le_bytes());
    bytes[10 + 6 * 12..last_entry + 12].rotate_right(12);
    let inspection = inspect_bytes(&bytes).expect("inspect");
    let dpi = inspection.dpi().expect("dpi");
    assert_eq!(dpi.x.get(), 1200.0);
    assert_eq!(dpi.y.get(), 1200.0);
    assert_eq!(
        inspection.dimensions().exif_orientation,
        ExifOrientation::Rotate90
    );
}

#[test]
fn right_aligned_samples_at_each_precision_are_ambiguous() {
    for max_bits in [10, 12, 13, 14, 15] {
        let dynamic = DynamicImage::ImageLuma16(ImageBuffer::from_fn(1 << max_bits, 1, |x, _| {
            image::Luma([x as u16])
        }));
        let bytes = png_with_dpi(&encode(&dynamic, ImageFormat::Png), 300);
        assert_eq!(
            inspect_bytes(&bytes).expect("inspect").depth_verdict(),
            DepthVerdict::RightAligned { max_bits }
        );
        assert!(matches!(
            measured(bytes, BitDepth::Bit16),
            Err(AcquireError::AmbiguousBitDepth)
        ));
    }
}

#[test]
fn native_eight_bit_samples_are_insufficient_for_sixteen_bit_requests() {
    let bytes = png_with_dpi(&encode(&eight_bit(), ImageFormat::Png), 300);
    assert!(matches!(
        measured(bytes, BitDepth::Bit16),
        Err(AcquireError::InsufficientBitDepth {
            requested: BitDepth::Bit16,
            effective: BitDepth::Bit8
        })
    ));
}

#[test]
fn jpeg_jfif_densities_in_inches_and_centimeters_are_measured() {
    for (unit, scale) in [(1, 1.0), (2, 2.54)] {
        let jpeg = encode(&eight_bit(), ImageFormat::Jpeg);
        let mut bytes = jpeg[..2].to_vec();
        bytes.extend([0xff, 0xe0, 0, 16]);
        bytes.extend(b"JFIF\0");
        bytes.extend([1, 2, unit]);
        bytes.extend(100u16.to_be_bytes());
        bytes.extend(200u16.to_be_bytes());
        bytes.extend([0, 0]);
        bytes.extend(&jpeg[2..]);
        let dpi = inspect_bytes(&bytes).expect("inspect").dpi().expect("dpi");
        assert_eq!(dpi.x.get(), 100.0 * scale);
        assert_eq!(dpi.y.get(), 200.0 * scale);
    }
}

#[test]
fn big_endian_tiff_centimeter_densities_are_measured() {
    let image = ImageBuffer::from_pixel(4, 4, Rgb([40000u16, 41001, 51003]));
    let mut bytes = platenpus_fixtures::encode_tiff_rgb16(&image, 100);
    bytes[..2].copy_from_slice(b"MM");
    bytes[2..4].reverse();
    bytes[4..8].reverse();
    bytes[8..10].reverse();
    for (index, entry) in bytes[10..166]
        .as_chunks_mut::<12>()
        .0
        .iter_mut()
        .enumerate()
    {
        let short = entry[2..4] == 3u16.to_le_bytes() && entry[4..8] == 1u32.to_le_bytes();
        entry[..2].reverse();
        entry[2..4].reverse();
        entry[4..8].reverse();
        if index == 12 {
            entry[8..10].copy_from_slice(&3u16.to_be_bytes());
        } else if short {
            entry[8..10].reverse();
        } else {
            entry[8..12].reverse();
        }
    }
    for word in bytes[170..176].as_chunks_mut::<2>().0 {
        word.reverse();
    }
    for word in bytes[176..192].as_chunks_mut::<4>().0 {
        word.reverse();
    }
    for word in bytes[192..].as_chunks_mut::<2>().0 {
        word.reverse();
    }
    let dpi = inspect_bytes(&bytes).expect("inspect").dpi().expect("dpi");
    assert_eq!(dpi.x.get(), 254.0);
    assert_eq!(dpi.y.get(), 254.0);
}

#[test]
fn uniform_samples_are_indeterminate_and_never_verified() {
    for value in [0, 257, 4095, 65535] {
        let uniform = DynamicImage::ImageRgb16(ImageBuffer::from_pixel(32, 24, Rgb([value; 3])));
        let bytes = png_with_dpi(&encode(&uniform, ImageFormat::Png), 300);
        assert_eq!(
            inspect_bytes(&bytes).expect("inspect").depth_verdict(),
            DepthVerdict::Indeterminate
        );
        let scan = measured(bytes, BitDepth::Bit16).expect("scan");
        assert_eq!(scan.actual().bit_depth_per_channel, BitDepth::Bit16);
        assert!(!scan.actual().effective_bit_depth_verified);
    }

    let uniform = DynamicImage::ImageRgb8(ImageBuffer::from_pixel(32, 24, Rgb([255; 3])));
    let bytes = png_with_dpi(&encode(&uniform, ImageFormat::Png), 300);
    let scan = measured(bytes, BitDepth::Bit16).expect("scan");
    assert_eq!(scan.actual().bit_depth_per_channel, BitDepth::Bit8);
    assert!(!scan.actual().effective_bit_depth_verified);
}

#[test]
fn floating_point_tiff_samples_use_the_same_precision_measurement_as_sixteen_bit() {
    let padded = DynamicImage::ImageRgb32F(ImageBuffer::from_fn(256, 4, |x, y| {
        let value = ((x + 7 * y) % 256) as f32 / 255.0;
        Rgb([value; 3])
    }));
    let gradient = DynamicImage::ImageRgb32F(ImageBuffer::from_fn(256, 256, |x, y| {
        let value = (x + y * 256) as f32 / 65535.0;
        Rgb([value; 3])
    }));
    for (dynamic, expected) in [
        (
            padded,
            DepthVerdict::Padded {
                bits: BitDepth::Bit8,
            },
        ),
        (
            gradient,
            DepthVerdict::Native {
                bits: BitDepth::Bit16,
            },
        ),
    ] {
        let inspection = inspect_bytes(&encode(&dynamic, ImageFormat::Tiff)).expect("inspect");
        assert_eq!(inspection.container_bit_depth(), ContainerBitDepth::Bit32);
        assert_eq!(inspection.depth_verdict(), expected);
    }
}

use image::{DynamicImage, ImageBuffer, ImageFormat, Rgb, RgbImage};
use platenpus_acquire::{AcquireError, ImageInspection, inspect_bytes, inspect_bytes_with};
use platenpus_contracts::{BitDepth, ChannelOrder, ContainerBitDepth};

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

fn padded_16bit() -> DynamicImage {
    DynamicImage::ImageRgb16(ImageBuffer::from_fn(96, 64, |x, y| {
        let value = ((x * 7 + y * 3) % 256) as u16 * 257;
        Rgb([value, value, value])
    }))
}

fn eight_bit() -> DynamicImage {
    DynamicImage::ImageRgb8(RgbImage::from_fn(96, 64, |x, y| {
        let value = ((x * 5 + y * 11) % 256) as u8;
        Rgb([value, value / 2, value / 3])
    }))
}

fn assert_true16(inspection: &ImageInspection) {
    assert_eq!(inspection.container_bit_depth, ContainerBitDepth::Bit16);
    assert_eq!(inspection.effective_bit_depth, BitDepth::Bit16);
    assert!(!inspection.padded_bit_depth);
    assert_eq!(inspection.channel_order, ChannelOrder::Rgb);
}

#[test]
fn true_16_bit_png_and_tiff_keep_full_precision() {
    for format in [ImageFormat::Png, ImageFormat::Tiff] {
        let bytes = encode(&true_16bit(), format);
        assert_true16(&inspect_bytes(&bytes).expect("inspect"));
        assert_true16(&inspect_bytes_with(&bytes, true).expect("strict inspect"));
    }
}

#[test]
fn eight_bit_samples_padded_into_sixteen_bit_are_rejected() {
    let bytes = encode(&padded_16bit(), ImageFormat::Png);
    let inspection = inspect_bytes(&bytes).expect("inspect");
    assert_eq!(inspection.container_bit_depth, ContainerBitDepth::Bit16);
    assert_eq!(inspection.effective_bit_depth, BitDepth::Bit8);
    assert!(inspection.padded_bit_depth);
    assert!(matches!(
        inspect_bytes_with(&bytes, true),
        Err(AcquireError::PaddedBitDepth { .. })
    ));
}

#[test]
fn eight_bit_containers_are_reported_without_padding() {
    let bytes = encode(&eight_bit(), ImageFormat::Png);
    let inspection = inspect_bytes(&bytes).expect("inspect");
    assert_eq!(inspection.container_bit_depth, ContainerBitDepth::Bit8);
    assert_eq!(inspection.effective_bit_depth, BitDepth::Bit8);
    assert!(!inspection.padded_bit_depth);
}

#[test]
fn left_aligned_twelve_bit_samples_report_twelve_bits() {
    let dynamic = DynamicImage::ImageRgb16(ImageBuffer::from_fn(64, 48, |x, y| {
        let value = (((x * 97 + y * 31) % 4096) as u16) << 4;
        Rgb([value, value, value])
    }));
    let bytes = encode(&dynamic, ImageFormat::Png);
    let inspection = inspect_bytes(&bytes).expect("inspect");
    assert_eq!(inspection.container_bit_depth, ContainerBitDepth::Bit16);
    assert_eq!(inspection.effective_bit_depth, BitDepth::Bit12);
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
    assert!(inspection.has_alpha);
    assert_eq!(inspection.channel_order, ChannelOrder::Rgb);
    assert_eq!(inspection.effective_bit_depth, BitDepth::Bit16);
}

#[test]
fn corrupt_bytes_fail_fast_instead_of_guessing() {
    assert!(matches!(
        inspect_bytes(b"not an image"),
        Err(AcquireError::Decode(_))
    ));
}

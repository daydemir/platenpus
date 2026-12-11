use image::{DynamicImage, ImageDecoder, Luma, Rgb};
use platenpus_color::{
    ColorError, ColorErrorKind, FilmPhysicsInput, Ir16Image, IrOptions, RenderRequest, Rgb16Image,
    physics::{
        beer_lambert_recover, density_rgb, encode_ir_master, encode_master, hd_print_curve,
        preview_rgb, restore_rgb, srgb_oetf, unmix_density,
    },
    render_item, repair_ir,
};
use platenpus_contracts::*;
use platenpus_core::{
    HardwareIngestRequest, HardwareIrPlane, LedgerRecord, append, capture_asset, geometry_heads,
    ingest_hardware_capture, init, verify,
};
use platenpus_fixtures::{digest_of, hardware_capture};
use std::io::Cursor;
use std::path::Path;

const WIDTH: u32 = 96;
const HEIGHT: u32 = 80;
const DUST: [(u32, u32); 2] = [(30, 32), (55, 42)];

fn stock_physics(polarity: Polarity, stock: StockMedium, base: [f64; 3]) -> FilmPhysics {
    FilmPhysics {
        polarity,
        stock_medium: stock,
        film_base_tb: base.map(|value| OpenUnitInterval::new(value).expect("base")),
        density_formula: DensityFormula::RelativeToBase,
        noise_floor_epsilon: OpenUnitInterval::new(1e-5).expect("epsilon"),
        crosstalk_3x3: Matrix3x3::new([1., 0., 0., 0., 1., 0., 0., 0., 1.]).expect("matrix"),
    }
}

fn texture(x: u32, y: u32) -> u16 {
    39000 + ((x * 871 + y * 1517 + (x * y * 127) % 3771) % 18000) as u16
}

fn scan(row: i32, col: i32) -> (Rgb16Image, Ir16Image) {
    let rgb = Rgb16Image::from_fn(WIDTH, HEIGHT, |x, y| {
        let value = if DUST.contains(&(x, y)) {
            1500
        } else {
            texture(x, y)
        };
        Rgb([value, value - 200, value + 200])
    });
    let mut noise = 0x9e3779b9u32;
    let ir = Ir16Image::from_fn(WIDTH, HEIGHT, |x, y| {
        noise ^= noise << 13;
        noise ^= noise >> 17;
        noise ^= noise << 5;
        let variation = (noise % 4001) as i32 - 2000;
        let sx = i64::from(x) - i64::from(col);
        let sy = i64::from(y) - i64::from(row);
        let sample = if sx < 0 || sy < 0 || sx >= i64::from(WIDTH) || sy >= i64::from(HEIGHT) {
            (55000 + variation) as u16
        } else if DUST.contains(&(sx as u32, sy as u32)) {
            500
        } else {
            let ghost = (i32::from(texture(sx as u32, sy as u32)) - 48000) / 20;
            (55000 + variation + ghost) as u16
        };
        Luma([sample])
    });
    (rgb, ir)
}

fn measured_capture() -> CaptureRecord {
    let mut capture = hardware_capture();
    capture
        .actual_settings
        .as_mut()
        .expect("actual")
        .ir_verified_non_synthetic = true;
    let digest = digest_of(b"test_ir");
    capture.channel_planes.push(ChannelPlane {
        role: PlaneRole::Ir,
        channel_order: ChannelOrder::Gray,
        path: RelativeAssetPath::new(format!("raw/{}", digest.hex())).expect("path"),
        original_filename: NonBlankText::new("ir.tiff").expect("filename"),
        sha256: digest,
    });
    capture.validate().expect("capture");
    capture
}

fn protected() -> Vec<BoundsPx> {
    vec![BoundsPx::new([54, 41, 57, 44]).expect("protected region")]
}

#[test]
fn outside_mask_identity() {
    let (before, ir) = scan(2, -3);
    let capture = measured_capture();
    let result = repair_ir(
        &before,
        &before,
        Some(&ir),
        &capture,
        StockMedium::C41,
        &protected(),
        IrOptions::default(),
    )
    .expect("repair");
    assert!(result.registration.applied);
    assert_eq!(result.registration.row_drift_px.get(), 2.0);
    assert_eq!(result.registration.col_drift_px.get(), -3.0);
    let correlation = result
        .registration
        .ghost_correlation
        .expect("correlation")
        .get();
    assert!((0.15..0.35).contains(&correlation), "{correlation}");
    let index = |(x, y): (u32, u32)| (y * WIDTH + x) as usize;
    assert_eq!(result.candidate_mask[index(DUST[0])], 1);
    assert_eq!(result.candidate_mask[index(DUST[1])], 1);
    assert_eq!(result.effective_mask[index(DUST[1])], 0);
    assert_eq!(result.actual_changed_mask[index(DUST[0])], 1);
    assert_eq!(result.actual_changed_mask[index(DUST[1])], 0);
    assert!(result.image.get_pixel(DUST[0].0, DUST[0].1).0[0] > 39000);
    for (i, (original, restored)) in before.pixels().zip(result.image.pixels()).enumerate() {
        assert_eq!(
            result.actual_changed_mask[i],
            u8::from(original != restored)
        );
        if result.effective_mask[i] == 0 || result.actual_changed_mask[i] == 0 {
            assert_eq!(original, restored, "pixel {i}");
        }
        let x = i as u32 % WIDTH;
        let y = i as u32 / WIDTH;
        if (54..57).contains(&x) && (41..44).contains(&y) {
            assert_eq!(original, restored);
        }
    }
    assert_eq!(
        result.safety.candidate_mask_sha256,
        Some(digest_of(&result.candidate_mask))
    );
    assert_eq!(
        result.safety.actual_changed_mask_sha256,
        Some(digest_of(&result.actual_changed_mask))
    );
    assert_eq!(
        result.safety.changed_fraction.get(),
        1.0 / f64::from(WIDTH * HEIGHT)
    );
    result.safety.validate().expect("safety");
}

#[test]
fn unvalidated_ir_disabled() {
    let (rgb, ir) = scan(0, 0);
    let verified = measured_capture();
    let mut unverified = verified.clone();
    unverified
        .actual_settings
        .as_mut()
        .expect("settings")
        .ir_verified_non_synthetic = false;
    let mut file = unverified.clone();
    file.acquisition_kind = AcquisitionKind::FileIngest;
    file.device = None;
    file.backend = None;
    file.actual_settings = None;
    file.requested_settings = None;
    file.pass_index = None;
    file.validate().expect("file capture");
    let mut state = 0x8e891234u32;
    let random_ir = Ir16Image::from_fn(WIDTH, HEIGHT, |_, _| {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        Luma([(state >> 16) as u16])
    });
    let constant_ir = Ir16Image::from_pixel(WIDTH, HEIGHT, Luma([40000]));
    for (stock, plane, capture, reason) in [
        (
            StockMedium::PrintReflective,
            Some(&ir),
            &verified,
            IrBailoutReason::NoIrPlaneOnReflectivePrint,
        ),
        (
            StockMedium::C41,
            None,
            &verified,
            IrBailoutReason::IrPlaneSynthetic,
        ),
        (
            StockMedium::C41,
            Some(&ir),
            &unverified,
            IrBailoutReason::IrPlaneSynthetic,
        ),
        (
            StockMedium::C41,
            Some(&ir),
            &file,
            IrBailoutReason::IrPlaneSynthetic,
        ),
        (
            StockMedium::SilverBw,
            Some(&ir),
            &verified,
            IrBailoutReason::SilverBwDyeAbsorption,
        ),
        (
            StockMedium::Kodachrome,
            Some(&ir),
            &verified,
            IrBailoutReason::SilverBwDyeAbsorption,
        ),
        (
            StockMedium::C41,
            Some(&random_ir),
            &verified,
            IrBailoutReason::GhostCorrelationBelowFloor,
        ),
        (
            StockMedium::C41,
            Some(&constant_ir),
            &verified,
            IrBailoutReason::GhostCorrelationBelowFloor,
        ),
    ] {
        let result = repair_ir(&rgb, &rgb, plane, capture, stock, &[], IrOptions::default())
            .expect("bailout");
        assert!(!result.registration.applied, "{stock:?}");
        assert_eq!(result.registration.bailout_reason, Some(reason));
        if plane == Some(&constant_ir) {
            assert!(result.registration.ghost_correlation.is_none());
        }
        assert_eq!(result.image.as_raw(), rgb.as_raw());
        assert_eq!(result.safety.changed_fraction.get(), 0.0);
        assert!(result.safety.actual_changed_mask_sha256.is_none());
        assert!(result.actual_changed_mask.iter().all(|&value| value == 0));
        result.registration.validate().expect("registration");
    }
}

fn archive_scan(
    root: &Path,
    rgb: &Rgb16Image,
    ir: &Ir16Image,
    transfer_function: TransferFunction,
) -> LogicalItemId {
    archive_scan_with_ir(
        root,
        rgb,
        encode_ir_master(ir.clone()).expect("raw IR"),
        transfer_function,
    )
}

fn archive_scan_with_ir(
    root: &Path,
    rgb: &Rgb16Image,
    ir_bytes: Vec<u8>,
    transfer_function: TransferFunction,
) -> LogicalItemId {
    init(root).expect("init");
    let template = measured_capture();
    let capture_id = RecordId::new("cap_render").expect("capture");
    let receipt = ingest_hardware_capture(
        root,
        HardwareIngestRequest {
            bytes: encode_master(rgb, WorkingSpace::LinearSrgb).expect("raw RGB"),
            ir_plane: Some(HardwareIrPlane {
                bytes: ir_bytes,
                original_filename: NonBlankText::new("ir.tiff").expect("name"),
            }),
            original_filename: NonBlankText::new("rgb.tiff").expect("name"),
            capture_id: capture_id.clone(),
            batch_id: template.batch_id,
            side: PhysicalSide::Front,
            producer_version: template.producer_version.clone(),
            device: template.device.expect("device"),
            backend: template.backend.expect("backend"),
            requested_settings: template.requested_settings.expect("requested"),
            actual_settings: template.actual_settings.expect("actual"),
            dimensions_px: DimensionsPx {
                width: WIDTH.try_into().expect("width"),
                height: HEIGHT.try_into().expect("height"),
                exif_orientation: ExifOrientation::Normal,
            },
            effective_bit_depth: BitDepth::Bit16,
            container_bit_depth: ContainerBitDepth::Bit16,
            transfer_function,
            channel_order: ChannelOrder::Rgb,
        },
    )
    .expect("hardware ingest");
    assert_eq!(receipt.sequence, 1);
    let asset = capture_asset(root, &capture_id).expect("capture");
    let item = LogicalItemId::new("item_render").expect("item");
    let mut geometry = ItemGeometryRecord {
        schema_version: ItemGeometryRecord::SCHEMA,
        id: RecordId::new("geo_render_r1").expect("geometry id"),
        revision: Revision::FIRST,
        producer_version: template.producer_version,
        logical_item_id: item.clone(),
        item_kind: ItemKind::FilmFrame,
        sequence_index: 0,
        supersedes: None,
        front_region: Some(FrontRegion {
            capture: CaptureDigestRef {
                capture_id,
                sha256: asset.digest,
            },
            coordinate_space: CoordinateSpace::SourceRaw,
            polygon_px: [
                [0., 0.],
                [f64::from(WIDTH), 0.],
                [f64::from(WIDTH), f64::from(HEIGHT)],
                [0., f64::from(HEIGHT)],
            ]
            .map(|point| PointPx::try_from(point).expect("point"))
            .to_vec(),
            rotation_deg: Finite::new(0.0).expect("rotation"),
            source_to_canonical_3x3: Matrix3x3::new([1., 0., 0., 0., 1., 0., 0., 0., 1.])
                .expect("matrix"),
            retained_border_intent: RetainedBorderIntent::KeepFilmRebate,
            output_dimensions_px: Some(OutputDimensions::new(WIDTH, HEIGHT).expect("dimensions")),
        }),
        back_association: BackAssociation::none_captured(),
        review_state: ReviewState::Confirmed,
    };
    append(
        root,
        LedgerRecord::Geometry(Box::new(geometry.clone())),
        &[],
    )
    .expect("geometry");
    geometry.id = RecordId::new("geo_render_r2").expect("id");
    geometry.revision = Revision::new(2).expect("revision");
    geometry.supersedes = Some(RecordId::new("geo_render_r1").expect("previous id"));
    let region = geometry.front_region.as_mut().expect("region");
    region.source_to_canonical_3x3 =
        Matrix3x3::new([1., 0., -1., 0., 1., -1., 0., 0., 1.]).expect("matrix");
    region.polygon_px = [
        [1., 1.],
        [f64::from(WIDTH - 1), 1.],
        [f64::from(WIDTH - 1), f64::from(HEIGHT - 1)],
        [1., f64::from(HEIGHT - 1)],
    ]
    .map(|point| PointPx::try_from(point).expect("point"))
    .to_vec();
    region.output_dimensions_px = Some(OutputDimensions::new(WIDTH - 2, HEIGHT - 2).expect("crop"));
    append(root, LedgerRecord::Geometry(Box::new(geometry)), &[]).expect("updated geometry");
    item
}

#[test]
fn deterministic_render() {
    let root = tempfile::tempdir().expect("root");
    let (rgb, ir) = scan(0, 0);
    let item = archive_scan(root.path(), &rgb, &ir, TransferFunction::Linear);
    let request = RenderRequest {
        logical_item_id: item,
        working_space: WorkingSpace::LinearSrgb,
        input_transfer: None,
        film_physics: stock_physics(Polarity::Positive, StockMedium::C41, [1.; 3]).into(),
        operations: vec![],
        user_protected_regions_px: vec![BoundsPx::new([53, 40, 56, 43]).expect("bounds")],
        ir_options: Some(IrOptions::default()),
    };
    let first = render_item(root.path(), request.clone()).expect("render 1");
    let second = render_item(root.path(), request).expect("render 2");
    assert!(first.ir_registration.as_ref().expect("IR").applied);
    assert!(first.repair_safety.changed_fraction.get() > 0.0);
    assert!(first.repair_safety.actual_changed_mask_sha256.is_some());
    assert_eq!(first.repair_safety, second.repair_safety);
    assert_eq!(first.master_rgb_tiff, second.master_rgb_tiff);
    assert_eq!(first.master_ir_tiff, second.master_ir_tiff);
    assert_eq!(
        first.record.output_artifacts,
        second.record.output_artifacts
    );
    assert_ne!(
        first.record.output_artifacts.preview_srgb_sha256,
        first.master_rgb_sha256
    );
    assert_eq!(first.master_rgb_sha256, digest_of(&first.master_rgb_tiff));
    assert_eq!(
        first
            .record
            .immutable_original_ref
            .item_geometry_revision
            .get(),
        2
    );
    assert_eq!(second.record.revision.get(), 2);
    assert_eq!(first.preview_path, second.preview_path);
    let preview = std::fs::read(&first.preview_path).expect("preview");
    assert_eq!(
        digest_of(&preview),
        first.record.output_artifacts.preview_srgb_sha256
    );
    assert!(matches!(
        image::load_from_memory(&preview).expect("PNG"),
        DynamicImage::ImageRgb8(_)
    ));
    let master = image::load_from_memory(&first.master_rgb_tiff).expect("TIFF");
    let DynamicImage::ImageRgb16(master) = master else {
        panic!("master is not RGB16");
    };
    assert_eq!(master.dimensions(), (WIDTH - 2, HEIGHT - 2));
    assert_eq!(master.get_pixel(0, 0), rgb.get_pixel(1, 1));
    assert_eq!(master.get_pixel(54, 41), rgb.get_pixel(55, 42));
    assert_ne!(master.get_pixel(29, 31), rgb.get_pixel(30, 32));
    let mut tiff = image::codecs::tiff::TiffDecoder::new(Cursor::new(&first.master_rgb_tiff))
        .expect("master TIFF");
    let profile = tiff.icc_profile().expect("ICC").expect("embedded ICC");
    let profile = moxcms::ColorProfile::new_from_slice(&profile).expect("profile");
    let mut png = image::codecs::png::PngDecoder::new(Cursor::new(&preview)).expect("preview PNG");
    let preview_profile = png.icc_profile().expect("ICC").expect("embedded ICC");
    let preview_profile =
        moxcms::ColorProfile::new_from_slice(&preview_profile).expect("preview profile");
    assert_eq!(
        profile.creation_date_time,
        moxcms::ColorDateTime {
            year: 2000,
            month: 1,
            day_of_the_month: 1,
            hours: 0,
            minutes: 0,
            seconds: 0,
        }
    );
    assert_eq!(
        preview_profile.creation_date_time,
        profile.creation_date_time
    );
    assert_eq!(
        profile.red_trc,
        Some(moxcms::ToneReprCurve::Parametric(vec![1.0]))
    );
    assert!(verify(root.path(), None).expect("verify").ok);
}

#[test]
fn c41_density_and_crosstalk_and_hd_curve() {
    let mut physics = stock_physics(Polarity::Negative, StockMedium::C41, [0.8, 0.6, 0.4]);
    let raw = [5243, 3932, 2621];
    let density = density_rgb(raw, &physics).expect("densities");
    for value in density {
        assert!((value - 1.).abs() < 0.0002);
    }
    physics.crosstalk_3x3 =
        Matrix3x3::new([1., -0.2, 0., 0., 1., 0.3, 0.1, 0., 1.]).expect("unmix");
    let unmixed = unmix_density([1., 2., 3.], physics.crosstalk_3x3);
    for (actual, expected) in unmixed.into_iter().zip([0.6, 2.9, 3.1]) {
        assert!((actual - expected).abs() < 1e-12);
    }
    let curve = |d| hd_print_curve(d, 0.1, 2.5).expect("curve");
    assert_eq!(curve(0.), 0.);
    assert_eq!(curve(2.5), 1.);
    assert!((curve(1.3) - 0.5).abs() < 1e-12);
    for step in 0..100 {
        assert!(curve(f64::from(step) / 40.) <= curve(f64::from(step + 1) / 40.));
    }
    let image = Rgb16Image::from_fn(2, 1, |x, _| {
        Rgb(if x == 0 { [52428, 39321, 26214] } else { raw })
    });
    let ops = [
        Operation::CrosstalkUnmix {
            enabled: true,
            model_or_algo_hash: NonBlankText::new("test").expect("algorithm"),
        },
        Operation::HdPrintCurve {
            enabled: true,
            toe: Finite::new(0.).expect("toe"),
            shoulder: Finite::new(2.).expect("shoulder"),
            model_or_algo_hash: NonBlankText::new("test").expect("algorithm"),
        },
    ];
    let output = restore_rgb(&image, &physics, &ops).expect("invert");
    assert_eq!(output.get_pixel(0, 0).0, [0; 3]);
    let [r, g, b] = output.get_pixel(1, 0).0;
    assert!(g > b && b > r && r > 0);
    assert!(
        density_rgb([0; 3], &physics)
            .expect("epsilon")
            .iter()
            .all(|density| density.is_finite())
    );
}

#[test]
fn faded_print_recovery_preserves_positive_polarity() {
    let survival = [0.5, 0.8, 1.0].map(|v| UnitInterval::new(v).expect("survival"));
    let faded = [0.5, 0.8, 1.0].map(|d| (10f64.powf(-d) * 65535.).round() as u16);
    let recovered = beer_lambert_recover([0.5, 0.8, 1.0], survival).expect("recovery");
    assert!(
        recovered
            .iter()
            .all(|channel| (channel - 0.1).abs() < 1e-12)
    );
    let physics = stock_physics(Polarity::Positive, StockMedium::PrintReflective, [1.; 3]);
    let image = Rgb16Image::from_pixel(1, 1, Rgb(faded));
    let fade = |survival_rgb| Operation::BeerLambertFade {
        enabled: true,
        survival_rgb,
        model_or_algo_hash: NonBlankText::new("test").expect("algorithm"),
    };
    let result = restore_rgb(&image, &physics, &[fade(survival)]).expect("fade");
    for channel in result.get_pixel(0, 0).0 {
        assert!((i32::from(channel) - 6554).abs() <= 2);
    }
    assert!(matches!(
        restore_rgb(
            &image,
            &physics,
            &[fade([UnitInterval::ratio::<0, 1>(); 3])]
        ),
        Err(ColorError::ZeroSurvival)
    ));
    assert_eq!(restore_rgb(&image, &physics, &[]).expect("positive"), image);
}

#[test]
fn srgb_preview_uses_the_iec_curve_and_working_space_primaries() {
    assert_eq!(srgb_oetf(0.0), 0.0);
    assert!((srgb_oetf(0.0031308) - 0.040449936).abs() < 1e-10);
    assert!((srgb_oetf(0.5) - 0.7353569830524495).abs() < 1e-12);
    let root = tempfile::tempdir().expect("root");
    let master = Rgb16Image::from_fn(WIDTH, HEIGHT, |x, y| {
        Rgb(match x % 8 {
            0 | 2 => [32768; 3],
            1 => [32768, 16384, 8192],
            3 => [65535, 1, 1],
            4 => [1, 65535, 1],
            5 => [1, 1, 65535],
            6 => [1, 150, 300],
            _ => [((u64::from(y) * 65535 / u64::from(HEIGHT - 1)) as u16).max(1); 3],
        })
    });
    let ir = Ir16Image::from_pixel(WIDTH, HEIGHT, Luma([55000]));
    let item = archive_scan(root.path(), &master, &ir, TransferFunction::Linear);
    let cropped = image::imageops::crop_imm(&master, 1, 1, WIDTH - 2, HEIGHT - 2).to_image();
    let srgb = preview_rgb(&cropped, WorkingSpace::LinearSrgb);
    assert_eq!(srgb.get_pixel(1, 0).0, [188; 3]);
    for (space, profile) in [
        (WorkingSpace::LinearSrgb, moxcms::ColorProfile::new_srgb()),
        (
            WorkingSpace::LinearAdobeRgb,
            moxcms::ColorProfile::new_adobe_rgb(),
        ),
        (
            WorkingSpace::LinearDisplayP3,
            moxcms::ColorProfile::new_display_p3(),
        ),
        (
            WorkingSpace::LinearProphotoRgb,
            moxcms::ColorProfile::new_pro_photo_rgb(),
        ),
    ] {
        let report = render_item(
            root.path(),
            RenderRequest {
                logical_item_id: item.clone(),
                working_space: space,
                input_transfer: None,
                film_physics: stock_physics(Polarity::Positive, StockMedium::Unknown, [1.; 3])
                    .into(),
                operations: vec![],
                user_protected_regions_px: vec![],
                ir_options: None,
            },
        )
        .expect("render");
        let tiff = image::load_from_memory(&report.master_rgb_tiff)
            .expect("TIFF")
            .into_rgb16();
        let matrix = moxcms::ColorProfile::new_srgb()
            .transform_matrix(&profile)
            .v;
        for (source, actual) in cropped.pixels().zip(tiff.pixels()) {
            let expected: [u16; 3] = std::array::from_fn(|row| {
                let transformed: f64 = (0..3)
                    .map(|col| matrix[row][col] * f64::from(source.0[col]))
                    .sum();
                transformed.clamp(0.0, 65535.0).round() as u16
            });
            assert_eq!(actual.0, expected, "{space:?}");
        }
        if space != WorkingSpace::LinearSrgb {
            assert_ne!(tiff.get_pixel(0, 0), cropped.get_pixel(0, 0));
        }
        let preview =
            image::load_from_memory(&std::fs::read(&report.preview_path).expect("preview bytes"))
                .expect("preview")
                .into_rgb8();
        assert_eq!(preview.dimensions(), srgb.dimensions());
        for (actual, expected) in preview.as_raw().iter().zip(srgb.as_raw()) {
            assert!(
                actual.abs_diff(*expected) <= 1,
                "{space:?}: {actual} vs {expected}"
            );
        }
    }
    assert!(verify(root.path(), None).expect("verify").ok);
    let inferred =
        FilmPhysicsInput::from_parameters(Polarity::Positive, StockMedium::Unknown, None, None)
            .expect("input")
            .resolve(&master)
            .expect("base");
    assert_eq!(inferred.film_base_tb.map(OpenUnitInterval::get), [1.; 3]);
}

fn negative_physics() -> FilmPhysicsInput {
    FilmPhysicsInput::from_parameters(
        Polarity::Negative,
        StockMedium::C41,
        Some([1.0, 0.95, 0.9].map(|v| OpenUnitInterval::new(v).expect("base"))),
        None,
    )
    .expect("C41")
}

fn request(item: LogicalItemId, polarity: Polarity) -> RenderRequest {
    let film_physics = stock_physics(polarity, StockMedium::C41, [1.; 3]).into();
    let operations = FilmPhysicsInput::render_operations(&film_physics, None).expect("operations");
    RenderRequest {
        logical_item_id: item,
        working_space: WorkingSpace::LinearSrgb,
        input_transfer: None,
        film_physics,
        operations,
        user_protected_regions_px: vec![],
        ir_options: None,
    }
}

#[test]
fn negative_render_unmixes_and_recovers_density_before_printing_and_ir_repair() {
    let root = tempfile::tempdir().expect("root");
    let (rgb, ir) = scan(2, -3);
    let item = archive_scan(root.path(), &rgb, &ir, TransferFunction::Linear);
    let film_physics = negative_physics();
    let survival = [0.5, 0.8, 0.9].map(|v| UnitInterval::new(v).expect("survival"));
    let operations = film_physics
        .render_operations(Some(survival))
        .expect("operations");
    assert!(matches!(
        operations.as_slice(),
        [
            Operation::CrosstalkUnmix { enabled: true, .. },
            Operation::BeerLambertFade { enabled: true, .. },
            Operation::HdPrintCurve { enabled: true, .. }
        ]
    ));
    let mut request = RenderRequest {
        film_physics,
        operations,
        user_protected_regions_px: vec![BoundsPx::new([53, 40, 56, 43]).expect("bounds")],
        ..request(item, Polarity::Negative)
    };
    let baseline = render_item(root.path(), request.clone()).expect("baseline");
    request.ir_options = Some(IrOptions::default());
    let repaired = render_item(root.path(), request).expect("negative render");
    let registration = repaired.ir_registration.as_ref().expect("registration");
    assert!(registration.applied);
    assert_eq!(registration.row_drift_px.get(), 2.);
    assert_eq!(registration.col_drift_px.get(), -3.);
    let physics = repaired.record.film_physics.as_ref().expect("physics");
    assert_eq!(physics.polarity, Polarity::Negative);
    let matrix = <[f64; 9]>::from(physics.crosstalk_3x3);
    assert_eq!(
        matrix,
        [1.08, -0.06, -0.02, -0.04, 1.07, -0.03, -0.02, -0.05, 1.07]
    );
    let before = image::load_from_memory(&baseline.master_rgb_tiff)
        .expect("baseline TIFF")
        .into_rgb16();
    let after = image::load_from_memory(&repaired.master_rgb_tiff)
        .expect("repaired TIFF")
        .into_rgb16();
    let mut candidate = vec![0; (before.width() * before.height()) as usize];
    let mut changed = candidate.clone();
    for (x, y, pixel) in before.enumerate_pixels() {
        let sample = rgb.get_pixel(x + 1, y + 1).0;
        let density: [f64; 3] = std::array::from_fn(|ch| {
            -(f64::from(sample[ch]) / 65535. / [1.0, 0.95, 0.9][ch]).log10()
        });
        let expected: [u16; 3] = std::array::from_fn(|row| {
            let unmixed: f64 = (0..3).map(|col| matrix[row * 3 + col] * density[col]).sum();
            let position = (unmixed / survival[row].get() / 2.5).clamp(0.0, 1.0);
            (65535. * position * position * (3.0 - 2.0 * position)).round() as u16
        });
        assert_eq!(pixel.0, expected);
        let index = (y * before.width() + x) as usize;
        if DUST.contains(&(x + 1, y + 1)) {
            candidate[index] = 1;
        }
        if (x + 1, y + 1) == DUST[0] {
            changed[index] = 1;
            assert!(after.get_pixel(x, y).0[0] < pixel.0[0]);
        } else {
            assert_eq!(
                after.get_pixel(x, y),
                pixel,
                "outside the effective mask: {x}, {y}"
            );
        }
    }
    assert_eq!(
        repaired.repair_safety.candidate_mask_sha256,
        Some(digest_of(&candidate))
    );
    assert_eq!(
        repaired.repair_safety.actual_changed_mask_sha256,
        Some(digest_of(&changed))
    );
    assert_eq!(
        repaired.repair_safety.changed_fraction.get(),
        1. / f64::from(before.width() * before.height())
    );
    assert_eq!(repaired.master_ir_tiff, baseline.master_ir_tiff);
    assert!(verify(root.path(), None).expect("verify").ok);
}

#[test]
fn stock_operations_only_enable_nonidentity_crosstalk() {
    let identity = Matrix3x3::new([1., 0., 0., 0., 1., 0., 0., 0., 1.]).expect("identity");
    let custom = Matrix3x3::new([1.1, -0.1, 0., 0., 1., 0., 0., 0., 1.]).expect("custom");
    let image = Rgb16Image::from_pixel(1, 1, Rgb([50000; 3]));
    for (stock, override_matrix, expected) in [
        (StockMedium::C41, None, true),
        (StockMedium::C41, Some(identity), false),
        (StockMedium::E6, None, false),
        (StockMedium::E6, Some(custom), true),
    ] {
        for base in [None, Some([OpenUnitInterval::new(1.).expect("base"); 3])] {
            let input =
                FilmPhysicsInput::from_parameters(Polarity::Positive, stock, base, override_matrix)
                    .expect("input");
            let operations = input.render_operations(None).expect("ops");
            assert_eq!(operations.len(), usize::from(expected));
            assert_eq!(
                operations.first().is_some_and(|op| matches!(
                    op,
                    Operation::CrosstalkUnmix { enabled: true, .. }
                )),
                expected
            );
            let physics = input.resolve(&image).expect("resolved");
            assert_eq!(physics.crosstalk_3x3 != identity, expected);
            if let Some(matrix) = override_matrix {
                assert_eq!(physics.crosstalk_3x3, matrix);
            }
        }
    }
}

#[test]
fn render_rejects_unmeasured_or_nonlinear_hardware_transfer() {
    for transfer in [
        TransferFunction::Unknown,
        TransferFunction::Srgb,
        TransferFunction::Gamma22,
    ] {
        let root = tempfile::tempdir().expect("root");
        let (rgb, ir) = scan(0, 0);
        let item = archive_scan(root.path(), &rgb, &ir, transfer);
        let baseline = platenpus_core::entries(root.path()).expect("entries").len();
        let negative = request(item.clone(), Polarity::Negative);
        assert_eq!(
            render_item(root.path(), negative.clone())
                .expect_err("nonlinear negative")
                .kind(),
            ColorErrorKind::NonlinearNegative
        );
        let mut override_request = negative;
        override_request.input_transfer = Some(TransferFunction::Linear);
        assert_eq!(
            render_item(root.path(), override_request)
                .expect_err("override measured source")
                .kind(),
            ColorErrorKind::InvalidInputTransfer
        );
        if transfer == TransferFunction::Unknown {
            assert_eq!(
                render_item(root.path(), request(item.clone(), Polarity::Positive))
                    .expect_err("unknown positive")
                    .kind(),
                ColorErrorKind::UnknownTransfer
            );
        }
        assert_eq!(
            platenpus_core::entries(root.path()).expect("entries").len(),
            baseline
        );
        assert!(verify(root.path(), None).expect("verify").ok);
    }
}

#[test]
fn render_rejects_invalid_geometry_and_protection_without_sealing() {
    let root = tempfile::tempdir().expect("root");
    let (rgb, ir) = scan(0, 0);
    let item = archive_scan(root.path(), &rgb, &ir, TransferFunction::Linear);
    let mut bad = request(
        LogicalItemId::new("absent").expect("item"),
        Polarity::Positive,
    );
    assert_eq!(
        render_item(root.path(), bad.clone())
            .expect_err("missing geometry")
            .kind(),
        ColorErrorKind::MissingGeometry
    );
    bad.logical_item_id = item.clone();
    bad.user_protected_regions_px =
        vec![BoundsPx::new([0, 0, WIDTH, HEIGHT]).expect("outside canonical crop")];
    for options in [None, Some(IrOptions::default())] {
        bad.ir_options = options;
        assert_eq!(
            render_item(root.path(), bad.clone())
                .expect_err("invalid region")
                .kind(),
            ColorErrorKind::InvalidProtectedRegion
        );
    }
    bad.user_protected_regions_px.clear();
    bad.ir_options = Some(IrOptions {
        min_ghost_correlation: UnitInterval::ratio::<0, 1>(),
    });
    assert_eq!(
        render_item(root.path(), bad)
            .expect_err("invalid correlation")
            .kind(),
        ColorErrorKind::InvalidCorrelationFloor
    );
    assert_eq!(
        platenpus_core::entries(root.path()).expect("entries").len(),
        3
    );
    let mut geometry = geometry_heads(root.path(), &RecordId::new("cap_render").expect("capture"))
        .expect("heads")
        .remove(0);
    geometry.supersedes = Some(geometry.id.clone());
    geometry.id = RecordId::new("geo_render_r3").expect("id");
    geometry.revision = Revision::new(3).expect("revision");
    geometry
        .front_region
        .as_mut()
        .expect("front")
        .source_to_canonical_3x3 =
        Matrix3x3::new([0., 0., 0., 0., 0., 0., 0., 0., 1.]).expect("singular matrix");
    append(root.path(), LedgerRecord::Geometry(Box::new(geometry)), &[])
        .expect("singular geometry");
    assert_eq!(
        render_item(root.path(), request(item, Polarity::Positive))
            .expect_err("invalid geometry")
            .kind(),
        ColorErrorKind::InvalidGeometry
    );
    assert_eq!(
        platenpus_core::entries(root.path()).expect("entries").len(),
        4
    );
    assert!(verify(root.path(), None).expect("verify").ok);
}

#[test]
fn render_rejects_a_non_grayscale_ir_payload() {
    let root = tempfile::tempdir().expect("root");
    let (rgb, _) = scan(0, 0);
    let ir_bytes = encode_master(&rgb, WorkingSpace::LinearSrgb).expect("RGB encoded as IR");
    let item = archive_scan_with_ir(root.path(), &rgb, ir_bytes, TransferFunction::Linear);
    assert_eq!(
        render_item(root.path(), request(item, Polarity::Positive))
            .expect_err("color IR payload")
            .kind(),
        ColorErrorKind::InvalidIrPlane
    );
    assert_eq!(
        platenpus_core::entries(root.path()).expect("ledger").len(),
        3
    );
}

#[test]
fn render_rejects_mismatched_rgb_and_ir_dimensions() {
    let root = tempfile::tempdir().expect("root");
    let (rgb, _) = scan(0, 0);
    let ir = Ir16Image::new(WIDTH - 1, HEIGHT);
    let item = archive_scan(root.path(), &rgb, &ir, TransferFunction::Linear);
    assert_eq!(
        render_item(root.path(), request(item, Polarity::Positive))
            .expect_err("mismatched dimensions")
            .kind(),
        ColorErrorKind::InvalidDimensions
    );
    assert_eq!(
        platenpus_core::entries(root.path()).expect("ledger").len(),
        3
    );
}

#[test]
fn render_rejects_an_affine_warp_outside_the_source() {
    let root = tempfile::tempdir().expect("root");
    let (rgb, ir) = scan(0, 0);
    let item = archive_scan(root.path(), &rgb, &ir, TransferFunction::Linear);
    let mut geometry = geometry_heads(root.path(), &RecordId::new("cap_render").expect("capture"))
        .expect("heads")
        .remove(0);
    geometry.supersedes = Some(geometry.id.clone());
    geometry.id = RecordId::new("geo_render_r3").expect("id");
    geometry.revision = Revision::new(3).expect("revision");
    geometry
        .front_region
        .as_mut()
        .expect("front")
        .source_to_canonical_3x3 =
        Matrix3x3::new([1., 0., -f64::from(WIDTH), 0., 1., 0., 0., 0., 1.]).expect("translation");
    append(root.path(), LedgerRecord::Geometry(Box::new(geometry)), &[]).expect("geometry");
    assert_eq!(
        render_item(root.path(), request(item, Polarity::Positive))
            .expect_err("out-of-bounds warp")
            .kind(),
        ColorErrorKind::InvalidGeometry
    );
    assert_eq!(
        platenpus_core::entries(root.path()).expect("ledger").len(),
        4
    );
}

#[test]
fn invalid_operation_models_fail_before_processing_pixels() {
    let image = Rgb16Image::new(0, 0);
    let positive = stock_physics(Polarity::Positive, StockMedium::C41, [1.; 3]);
    let negative = stock_physics(Polarity::Negative, StockMedium::C41, [1.; 3]);
    let curve = |toe, shoulder, enabled| Operation::HdPrintCurve {
        enabled,
        toe: Finite::new(toe).expect("toe"),
        shoulder: Finite::new(shoulder).expect("shoulder"),
        model_or_algo_hash: NonBlankText::new("test").expect("algorithm"),
    };
    let fade = Operation::BeerLambertFade {
        enabled: true,
        survival_rgb: [UnitInterval::ratio::<1, 2>(); 3],
        model_or_algo_hash: NonBlankText::new("test").expect("algorithm"),
    };
    let crosstalk = Operation::CrosstalkUnmix {
        enabled: true,
        model_or_algo_hash: NonBlankText::new("test").expect("algorithm"),
    };
    for (physics, operations, kind) in [
        (&negative, vec![], ColorErrorKind::MissingPrintCurve),
        (
            &negative,
            vec![curve(0., 2.5, false)],
            ColorErrorKind::MissingPrintCurve,
        ),
        (
            &positive,
            vec![curve(0., 2.5, true)],
            ColorErrorKind::UnsupportedPrintCurve,
        ),
        (
            &positive,
            vec![curve(1., 1., true)],
            ColorErrorKind::UnsupportedPrintCurve,
        ),
        (
            &negative,
            vec![curve(1., 1., true)],
            ColorErrorKind::InvalidPrintCurve,
        ),
        (
            &negative,
            vec![curve(2., 1., true)],
            ColorErrorKind::InvalidPrintCurve,
        ),
        (
            &negative,
            vec![curve(-0.1, 1., true)],
            ColorErrorKind::InvalidPrintCurve,
        ),
        (
            &negative,
            vec![curve(0., 2.5, true), curve(0., 2.5, true)],
            ColorErrorKind::DuplicateOperation,
        ),
        (
            &positive,
            vec![fade.clone(), fade.clone()],
            ColorErrorKind::DuplicateOperation,
        ),
        (
            &positive,
            vec![crosstalk.clone(), crosstalk.clone()],
            ColorErrorKind::DuplicateOperation,
        ),
        (
            &positive,
            vec![fade.clone(), crosstalk.clone()],
            ColorErrorKind::OperationOrder,
        ),
        (
            &negative,
            vec![curve(0., 2.5, true), fade],
            ColorErrorKind::OperationOrder,
        ),
        (
            &negative,
            vec![curve(0., 2.5, true), crosstalk],
            ColorErrorKind::OperationOrder,
        ),
        (
            &positive,
            vec![Operation::IccTransform {
                enabled: true,
                intent: ColorimetricIntent::RelativeColorimetric,
                model_or_algo_hash: NonBlankText::new("test").expect("algorithm"),
            }],
            ColorErrorKind::UnsupportedIccTransform,
        ),
        (
            &positive,
            vec![Operation::BeerLambertFade {
                enabled: true,
                survival_rgb: [UnitInterval::ratio::<0, 1>(); 3],
                model_or_algo_hash: NonBlankText::new("test").expect("algorithm"),
            }],
            ColorErrorKind::ZeroSurvival,
        ),
    ] {
        assert_eq!(
            restore_rgb(&image, physics, &operations)
                .expect_err("invalid operation model")
                .kind(),
            kind
        );
    }
    assert_eq!(
        restore_rgb(&image, &positive, &[curve(0., 2.5, false)]).expect("disabled curve"),
        image
    );
}

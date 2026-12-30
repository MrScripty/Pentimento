use crate::{ColorSpace, exr_to_acescg, has_profile, into_acescg};
use exr::meta::attribute::Chromaticities;
use glam::Vec3;
use image::{DynamicImage, ImageEncoder};
use moxcms::ColorProfile;
use std::io::Cursor;

const P3_RED: Vec3 = Vec3::new(0.7357979, 0.0471799, 0.0035637);
const SRGB_RED: Vec3 = Vec3::new(0.6130974, 0.0701937, 0.0206156);

fn png(icc: Option<Vec<u8>>, chunks: &[([u8; 4], &[u8])], data: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut info = png::Info::with_size(1, 1);
    info.color_type = png::ColorType::Rgba;
    info.bit_depth = if data.len() == 8 {
        png::BitDepth::Sixteen
    } else {
        png::BitDepth::Eight
    };
    info.icc_profile = icc.map(Into::into);
    let mut writer = png::Encoder::with_info(&mut bytes, info)
        .unwrap()
        .write_header()
        .unwrap();
    for &(name, payload) in chunks {
        writer
            .write_chunk(png::chunk::ChunkType(name), payload)
            .unwrap();
    }
    writer.write_image_data(data).unwrap();
    writer.finish().unwrap();
    bytes
}

fn sample(bytes: &[u8]) -> [f32; 4] {
    let pixels = image::load_from_memory(bytes).unwrap();
    into_acescg(bytes, &pixels)
        .unwrap()
        .unwrap()
        .get_pixel(0, 0)
        .0
}

#[test]
fn untagged_and_explicit_srgb8_can_keep_their_pixels() {
    for (bytes, tagged) in [
        (png(None, &[], &[21, 0, 0, 128]), false),
        (png(None, &[(*b"sRGB", &[0])], &[21, 0, 0, 128]), true),
        (
            png(None, &[(*b"cICP", &[1, 13, 0, 1])], &[21, 0, 0, 128]),
            true,
        ),
    ] {
        assert_eq!(has_profile(&bytes).unwrap(), tagged);
        let pixels = image::load_from_memory(&bytes).unwrap();
        assert!(into_acescg(&bytes, &pixels).unwrap().is_none());
    }
}

#[test]
fn png_gamma_and_primaries_preserve_sixteen_bit_precision() {
    // Encode exact PNG xy integers so fixture construction cannot truncate
    // a primary at the five-decimal boundary.
    let p3 = [31270u32, 32900, 68000, 32000, 26500, 69000, 15000, 6000]
        .map(u32::to_be_bytes)
        .as_flattened()
        .to_vec();
    let gamma = 50000u32.to_be_bytes();
    let bytes = png(
        None,
        &[(*b"gAMA", &gamma), (*b"cHRM", &p3)],
        &[128, 7, 0, 0, 0, 0, 128, 1],
    );
    let rgba = sample(&bytes);
    let expected = P3_RED * (32775_f32 / 65535.).powi(2);
    assert!(
        Vec3::from_slice(&rgba).abs_diff_eq(expected, 2e-6),
        "{rgba:?}"
    );
    assert!((rgba[3] - 32769. / 65535.).abs() < 1e-7);
    let srgb = sample(&png(None, &[], &[128, 0, 0, 0, 0, 0, 0, 0]));
    assert!(Vec3::from_slice(&srgb).abs_diff_eq(SRGB_RED * 0.2140482, 2e-6));
}

#[test]
fn cicp_overrides_icc_and_gamma_and_handles_hdr() {
    let icc = ColorProfile::new_srgb().encode().unwrap();
    let bytes = png(
        Some(icc),
        &[
            (*b"cICP", &[12, 8, 0, 1]),
            (*b"gAMA", &50000u32.to_be_bytes()),
        ],
        &[128, 0, 0, 15],
    );
    let rgba = sample(&bytes);
    assert!(
        Vec3::from_slice(&rgba).abs_diff_eq(P3_RED * (128. / 255.), 2e-6),
        "{rgba:?}"
    );
    assert!((rgba[3] - 15. / 255.).abs() < 1e-7);
    let pq = sample(&png(
        None,
        &[(*b"cICP", &[9, 16, 0, 1])],
        &[255, 255, 255, 255],
    ));
    assert!((pq[0] - 10000. / 203.).abs() < 2e-5);
    let rec2020 = sample(&png(None, &[(*b"cICP", &[9, 18, 0, 1])], &[255, 0, 0, 255]));
    assert!(Vec3::from_slice(&rec2020).abs_diff_eq(Vec3::new(0.974895, 0.002180, 0.004797), 2e-6));
}

#[test]
fn profile_colorants_override_png_fallback_and_keep_alpha() {
    let p3 = ColorProfile::new_display_p3().encode().unwrap();
    let bytes = png(
        Some(p3),
        &[(*b"gAMA", &100000u32.to_be_bytes())],
        &[128, 0, 0, 80],
    );
    let rgba = sample(&bytes);
    let expected = P3_RED * 0.2158605;
    assert!(
        Vec3::from_slice(&rgba).abs_diff_eq(expected, 2e-4),
        "{rgba:?}"
    );
    assert!((rgba[3] - 80. / 255.).abs() < 1e-7);
    let wide = ColorProfile::new_pro_photo_rgb().encode().unwrap();
    let red = sample(&png(Some(wide), &[], &[255, 0, 0, 255]));
    assert!(red[0] > 1. && red[1].min(red[2]) < 0., "{red:?}");
}

#[test]
fn webp_and_jpeg_apply_the_embedded_profile() {
    let profile = ColorProfile::new_display_p3().encode().unwrap();
    let mut webp = Vec::new();
    let mut encoder = image::codecs::webp::WebPEncoder::new_lossless(&mut webp);
    encoder.set_icc_profile(profile.clone()).unwrap();
    encoder
        .write_image(&[255, 0, 0], 1, 1, image::ExtendedColorType::Rgb8)
        .unwrap();
    assert!(Vec3::from_slice(&sample(&webp)).abs_diff_eq(P3_RED, 5e-4));
    let mut jpeg = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 100);
    encoder.set_icc_profile(profile).unwrap();
    encoder
        .write_image(&[255, 0, 0], 1, 1, image::ExtendedColorType::Rgb8)
        .unwrap();
    assert!(Vec3::from_slice(&sample(&jpeg)).abs_diff_eq(P3_RED, 0.015));
}

fn exr(tag: Option<Chromaticities>) -> Vec<u8> {
    use exr::prelude::{Encoding, Image, SpecificChannels, WritableImage};
    let channels =
        SpecificChannels::rgba(|_: exr::math::Vec2<usize>| (4_f32, -0.5_f32, 1_f32, 0.25_f32));
    let mut image = Image::from_encoded_channels((1, 1), Encoding::SMALL_LOSSLESS, channels);
    image.attributes.chromaticities = tag;
    let mut bytes = Cursor::new(Vec::new());
    image.write().to_buffered(&mut bytes).unwrap();
    bytes.into_inner()
}

#[test]
fn exr_preserves_signed_floats_with_custom_and_builtin_primaries() {
    use exr::math::Vec2;
    let ap1 = exr(Some(ColorSpace::AcesCg.chromaticities()));
    assert_eq!(sample(&ap1), [4., -0.5, 1., 0.25]);
    let p3 = exr(Some(Chromaticities {
        red: Vec2(0.68, 0.32),
        green: Vec2(0.265, 0.69),
        ..ColorSpace::Rec709.chromaticities()
    }));
    let matrix = exr_to_acescg(&p3).unwrap();
    assert!((matrix * Vec3::X).abs_diff_eq(P3_RED, 2e-6));
    let untagged = exr(None);
    assert!(!has_profile(&untagged).unwrap());
    assert_eq!(
        exr_to_acescg(&untagged).unwrap(),
        ColorSpace::AcesCg.from_rec709()
    );
    let mut bad = ColorSpace::Rec709.chromaticities();
    bad.green = bad.red;
    assert!(exr_to_acescg(&exr(Some(bad))).is_err());
}

#[test]
fn invalid_profiles_are_not_silently_reinterpreted_as_srgb() {
    for bytes in [
        png(Some(vec![5; 136]), &[], &[0; 4]),
        png(None, &[(*b"cICP", &[111, 8, 0, 1])], &[0; 4]),
        png(None, &[(*b"cICP", &[1, 13, 0, 0])], &[0; 4]),
        png(None, &[(*b"iCCP", b"broken")], &[0; 4]),
        png(None, &[(*b"cHRM", &[0; 32])], &[0; 4]),
        png(None, &[(*b"gAMA", &[0; 4])], &[0; 4]),
        png(None, &[(*b"sRGB", &[99])], &[0; 4]),
        b"\xff\xd8\xff\xe2\0\x10ICC_PROFILE\0\x01\x02".to_vec(),
    ] {
        assert!(into_acescg(&bytes, &DynamicImage::new_rgba8(1, 1)).is_err());
    }
}

#[test]
fn unassociation_preserves_zero_alpha_emission_and_hdr() {
    let mut pixels = image::Rgba32FImage::from_raw(
        3,
        1,
        vec![2., -0.5, 0.125, 0.25, 3., -1., 4., 0., 1., 2., 3., 1.],
    )
    .unwrap();
    crate::unassociate(&mut pixels);
    assert_eq!(pixels.get_pixel(0, 0).0, [8., -2., 0.5, 0.25]);
    assert_eq!(pixels.get_pixel(1, 0).0, [3., -1., 4., 0.]);
    assert_eq!(pixels.get_pixel(2, 0).0, [1., 2., 3., 1.]);
}

#[test]
fn explicit_assignments_override_metadata_and_use_the_named_transfer() {
    use crate::{
        SourceSpace::{self, *},
        assigned_acescg,
    };
    let decoded = DynamicImage::ImageRgba32F(image::Rgba32FImage::from_pixel(
        1,
        1,
        image::Rgba([0.5, 0., 0., 0.25]),
    ));
    let bt2020_red = Vec3::new(0.974895, 0.002180, 0.004797);
    let adobe_red = Vec3::new(0.8573283, 0.0981558, 0.02882793);
    let ap0_red = Vec3::new(1.4514393, -0.0765538, 0.0083161);
    for (space, name, expected) in [
        (Srgb, "srgb", SRGB_RED * 0.21404114),
        (LinearRec709, "lin_rec709", SRGB_RED * 0.5),
        (DisplayP3, "display-p3", P3_RED * 0.21404114),
        (LinearP3, "lin_p3", P3_RED * 0.5),
        (Rec2020, "rec2020", bt2020_red * 0.2595894),
        (LinearRec2020, "lin_rec2020", bt2020_red * 0.5),
        (AdobeRgb, "adobergb", adobe_red * 0.21775553),
        (LinearAdobeRgb, "lin_adobergb", adobe_red * 0.5),
        (AcesCg, "acescg", Vec3::X * 0.5),
        (Aces2065_1, "aces2065-1", ap0_red * 0.5),
    ] {
        assert_eq!(name.parse::<SourceSpace>(), Ok(space));
        assert_eq!(serde_json::to_value(space).unwrap(), name);
        assert!(space.to_acescg(Vec3::X * 0.5).abs_diff_eq(expected, 2e-6));
        let linear = assigned_acescg(space, &decoded).unwrap().unwrap();
        let rgba = linear.get_pixel(0, 0).0;
        assert!(
            Vec3::from_slice(&rgba).abs_diff_eq(expected, 2e-6),
            "{name} {rgba:?}"
        );
        assert_eq!(rgba[3], 0.25);
    }
    let tagged_p3 = png(None, &[(*b"cICP", &[12, 13, 0, 1])], &[255, 0, 0, 255]);
    let pixels = image::load_from_memory(&tagged_p3).unwrap();
    assert!(into_acescg(&tagged_p3, &pixels).unwrap().is_some());
    assert!(assigned_acescg(Srgb, &pixels).unwrap().is_none());
    assert!("unknown".parse::<SourceSpace>().is_err());
}

#[test]
fn profiled_inputs_retain_the_untagged_and_encoded_srgb_distinction() {
    use crate::{ProfiledImage, profiled_acescg};
    let decode = |bytes: Vec<u8>| {
        let pixels = image::load_from_memory(&bytes).unwrap();
        profiled_acescg(&bytes, &pixels).unwrap()
    };
    let red = [255, 0, 0, 255];
    assert!(matches!(
        decode(png(None, &[], &red)),
        ProfiledImage::Untagged
    ));
    assert!(matches!(
        decode(png(None, &[(*b"sRGB", &[0])], &red)),
        ProfiledImage::Srgb8
    ));
    let p3 = decode(png(None, &[(*b"cICP", &[12, 13, 0, 1])], &red));
    let ProfiledImage::AcesCg(image) = p3 else {
        panic!("expected converted P3 samples")
    };
    assert!(Vec3::from_slice(&image.get_pixel(0, 0).0).abs_diff_eq(P3_RED, 2e-6));
}

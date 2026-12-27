use super::*;
use std::io::Cursor;

fn limits() -> DecodeLimits {
    DecodeLimits {
        source_bytes: 16 << 20,
        codec_bytes: 64 << 20,
        dimension: 32768,
    }
}
fn pixels(source: &SourceImage) -> Vec<u8> {
    super::test_support::rows(source).concat()
}

#[test]
#[ignore = "Google gallery files and independent libwebp RGBA in LAYER_WEBP_REFERENCES"]
fn external_webp_reference_samples() {
    let directory = std::path::PathBuf::from(std::env::var_os("LAYER_WEBP_REFERENCES").expect("WebP reference directory"));
    for (name, extent, lossless) in [
        ("1_webp_ll.webp", [400, 301], true),
        ("1_webp_a.webp", [400, 301], false),
        ("2_webp_a.webp", [386, 395], false),
    ] {
        let encoded = std::fs::read(directory.join(name)).unwrap();
        let reference = std::fs::read(directory.join(format!("{name}.rgba"))).unwrap();
        let photo = read_photo_detailed(Cursor::new(&encoded), limits()).unwrap();
        assert!(!photo.first_frame);
        assert_eq!(photo.source.extent, extent);
        assert_eq!(photo.source.interpretation.channels, SourceChannels::Rgba);
        assert_eq!(photo.source.interpretation.depth, SampleDepth::U8);
        assert!(photo.source.interpretation.profile_assumed);
        let actual = pixels(&photo.source);
        assert_eq!(actual.len(), reference.len());
        let mut maximum = 0;
        let mut total = 0u64;
        let mut partial = 0;
        for (a, b) in actual.as_chunks::<4>().0.iter().zip(reference.as_chunks::<4>().0.iter()) {
            assert_eq!(a[3], b[3], "{name}: alpha, including compressed ALPH, must be exact");
            partial += usize::from(a[3] > 0 && a[3] < 255);
            for c in 0..3 {
                let difference = a[c].abs_diff(b[c]);
                maximum = maximum.max(difference);
                total += u64::from(difference);
            }
        }
        let mean = total as f64 / (extent[0] * extent[1] * 3) as f64;
        eprintln!("{name}: RGB max={maximum}, mean={mean:.6}, partial-alpha pixels={partial}");
        assert!(partial > 1000, "reference must exercise transparency edges");
        if lossless {
            assert!(actual == reference, "lossless samples, including hidden RGB, match libwebp");
        } else {
            // Independent VP8 RGB conversion may differ by one rounding level.
            assert!(maximum <= 1, "{name}: unexpected VP8 RGB deviation");
        }
    }
}
fn put32(bytes: &mut [u8], at: usize, value: u32) {
    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}
fn bmp_v5(profile: &[u8]) -> Vec<u8> {
    let mut file = vec![0; 14 + 124 + 8 + profile.len()];
    file[..2].copy_from_slice(b"BM");
    let length = file.len() as u32;
    put32(&mut file, 2, length);
    put32(&mut file, 10, 138);
    let header = &mut file[14..138];
    put32(header, 0, 124);
    put32(header, 4, 2);
    put32(header, 8, 1);
    header[12..14].copy_from_slice(&1u16.to_le_bytes());
    header[14..16].copy_from_slice(&32u16.to_le_bytes());
    put32(header, 16, 3);
    put32(header, 20, 8);
    put32(header, 24, 3780);
    put32(header, 28, 7560);
    for (at, value) in [(40, 0xff0000), (44, 0xff00), (48, 0xff), (52, 0xff000000)] {
        put32(header, at, value);
    }
    put32(
        header,
        56,
        if profile.is_empty() {
            0x73524742
        } else {
            0x4d424544
        },
    );
    put32(header, 112, 132);
    put32(header, 116, profile.len() as u32);
    file[138..146].copy_from_slice(&[30, 20, 10, 128, 90, 80, 70, 0]);
    file[146..].copy_from_slice(profile);
    file
}

#[test]
fn bmp_v5_and_dib_preserve_profile_alpha_hidden_rgb_and_density() {
    let profile = profile_bytes(&ColorProfile::Builtin(RgbSpace::DisplayP3)).unwrap();
    let file = bmp_v5(&profile);
    for bytes in [&file[..], &file[14..]] {
        let photo = read_photo_detailed(Cursor::new(bytes), limits()).unwrap();
        assert!(!photo.first_frame);
        assert_eq!(photo.source.extent, [2, 1]);
        assert_eq!(
            photo.source.interpretation.profile,
            ColorProfile::Icc(profile.clone().into())
        );
        assert_eq!(photo.source.interpretation.depth, SampleDepth::U8);
        assert_eq!(pixels(&photo.source), [10, 20, 30, 128, 70, 80, 90, 0]);
        assert_eq!(
            photo.source.resolution.unwrap().density,
            [[3780, 1], [7560, 1]]
        );
    }
}

#[test]
fn bmp_palette_bottom_up_and_top_down_have_identical_pixels() {
    let mut file = vec![0; 14 + 40 + 8 + 8];
    file[..2].copy_from_slice(b"BM");
    let length = file.len() as u32;
    put32(&mut file, 2, length);
    put32(&mut file, 10, 62);
    put32(&mut file, 14, 40);
    put32(&mut file, 18, 2);
    put32(&mut file, 22, 2);
    file[26..28].copy_from_slice(&1u16.to_le_bytes());
    file[28..30].copy_from_slice(&8u16.to_le_bytes());
    put32(&mut file, 46, 2);
    file[54..62].copy_from_slice(&[0, 0, 255, 0, 255, 0, 0, 0]); // red, blue
    file[62..].copy_from_slice(&[1, 0, 0, 0, 0, 1, 0, 0]);
    let a = read_photo(Cursor::new(&file), limits()).unwrap();
    assert_eq!(pixels(&a), [255, 0, 0, 0, 0, 255, 0, 0, 255, 255, 0, 0]);
    put32(&mut file, 22, (-2i32) as u32);
    file[62..].copy_from_slice(&[0, 1, 0, 0, 1, 0, 0, 0]);
    let b = read_photo(Cursor::new(&file), limits()).unwrap();
    assert_eq!(pixels(&a), pixels(&b));
    assert!(b.interpretation.profile_assumed);
}

#[test]
fn bmp_calibration_becomes_a_profile_and_bad_declarations_do_not_become_srgb() {
    let mut file = bmp_v5(&[]);
    put32(&mut file, 14 + 56, 0);
    let matrix = RgbSpace::AdobeRgb.to_xyz();
    for (c, _) in matrix[0].iter().enumerate() {
        for (i, row) in matrix.iter().enumerate() {
            put32(
                &mut file,
                14 + 60 + c * 12 + i * 4,
                (row[c] * (1u64 << 30) as f64).round() as i32 as u32,
            );
        }
        put32(&mut file, 14 + 96 + c * 4, (2.2 * 65536.) as u32);
    }
    let source = read_photo(Cursor::new(&file), limits()).unwrap();
    assert!(!source.interpretation.profile_assumed);
    assert_eq!(
        profile_channels(&source.interpretation.profile).unwrap(),
        ProfileChannels::Rgb
    );
    assert_eq!(
        crate::suggested_working_space(&source.interpretation.profile, Default::default()).unwrap(),
        Some(RgbSpace::AdobeRgb)
    );
    assert_eq!(pixels(&source), [10, 20, 30, 128, 70, 80, 90, 0]);
    put32(&mut file, 14 + 96, 0);
    assert!(
        read_photo(Cursor::new(&file), limits())
            .unwrap_err()
            .contains("gamma")
    );
    put32(&mut file, 14 + 56, 0x4c494e4b);
    assert!(
        read_photo(Cursor::new(&file), limits())
            .unwrap_err()
            .contains("linked ICC")
    );
    put32(&mut file, 14 + 56, 0x4d424544);
    put32(&mut file, 14 + 112, u32::MAX);
    assert!(
        read_photo(Cursor::new(&file), limits())
            .unwrap_err()
            .contains("profile range")
    );
}

fn gif_file(animation: bool, transparent: bool, profile: Option<&[u8]>) -> Vec<u8> {
    let mut frames: Vec<GifTestFrame<'_>> = vec![(
        1, 1, 2, 1, None, transparent.then_some(0), gif::DisposalMethod::Any, false, vec![1, 0],
    )];
    if animation {
        frames.push((0, 0, 4, 2, None, None, gif::DisposalMethod::Any, false, vec![0; 8]));
    }
    encode_gif_frames(4, 2, &[0, 0, 255, 255, 0, 0], profile, &frames)
}

#[test]
fn gif_profile_first_frame_offset_transparency_background_and_notice() {
    let icc = profile_bytes(&ColorProfile::Builtin(RgbSpace::DisplayP3)).unwrap();
    for animated in [false, true] {
        for transparent in [false, true] {
            let file = gif_file(animated, transparent, Some(&icc));
            let photo = read_photo_detailed(Cursor::new(&file), limits()).unwrap();
            let layered = read_photo_layers(Cursor::new(&file), limits(), &std::sync::atomic::AtomicBool::new(false)).unwrap();
            assert_eq!(pixels(&layered.frames[0].source), pixels(&photo.source));
            assert_eq!(photo.first_frame, animated);
            let long_name = photo.display_name(&"a".repeat(200));
            assert_eq!(long_name.chars().count(), 128);
            assert_eq!(long_name.ends_with(" (first frame)"), animated);
            assert_eq!(
                photo.display_name("Photo"),
                if animated {
                    "Photo (first frame)"
                } else {
                    "Photo"
                }
            );
            assert_eq!(photo.source.extent, [4, 2]);
            assert_eq!(
                photo.source.interpretation.profile,
                ColorProfile::Icc(icc.clone().into())
            );
            let actual = pixels(&photo.source);
            assert_eq!(&actual[20..24], &[255, 0, 0, 255]);
            assert_eq!(&actual[24..28], &[0, 0, 255, if transparent { 0 } else { 255 }]);
            assert_eq!(
                &actual[..4],
                if transparent {
                    &[0, 0, 0, 0]
                } else {
                    &[0, 0, 255, 255]
                }
            );
        }
    }
}

fn webp_file(icc: Option<&[u8]>, exif: Option<&[u8]>) -> Vec<u8> {
    let mut file = Vec::new();
    let mut encoder = image_webp::WebPEncoder::new(&mut file);
    if let Some(icc) = icc {
        encoder.set_icc_profile(icc.to_vec());
    }
    if let Some(exif) = exif {
        encoder.set_exif_metadata(exif.to_vec());
    }
    encoder
        .encode(
            &[10, 20, 30, 255, 40, 50, 60, 128],
            2,
            1,
            image_webp::ColorType::Rgba8,
        )
        .unwrap();
    file
}

#[test]
fn webp_retains_profile_and_normalizes_exif_once_including_density_axes() {
    let icc = profile_bytes(&ColorProfile::Builtin(RgbSpace::DisplayP3)).unwrap();
    let resolution = layer_core::ImageResolution {
        unit: layer_core::ResolutionUnit::Inch,
        density: [[72, 1], [144, 1]],
    };
    let mut exif = super::test_support::exif_output(resolution).unwrap();
    // The existing EXIF writer emits orientation first in IFD0.
    exif[24..26].copy_from_slice(&6u16.to_le_bytes());
    let file = webp_file(Some(&icc), Some(&exif));
    let photo = read_photo_detailed(Cursor::new(file), limits()).unwrap();
    assert!(!photo.first_frame);
    assert_eq!(photo.source.extent, [1, 2]);
    assert_eq!(pixels(&photo.source), [10, 20, 30, 255, 40, 50, 60, 128]);
    assert_eq!(
        photo.source.interpretation.profile,
        ColorProfile::Icc(icc.into())
    );
    assert_eq!(
        photo.source.resolution.unwrap().density,
        [[144, 1], [72, 1]]
    );
    let mut png = Vec::new();
    write_png(&mut png, &photo.source).unwrap();
    let reopened = read_photo(Cursor::new(png), limits()).unwrap();
    assert_eq!(reopened.extent, photo.source.extent);
    assert_eq!(pixels(&reopened), pixels(&photo.source));
}

fn chunk(file: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    file.extend_from_slice(kind);
    file.extend_from_slice(&(data.len() as u32).to_le_bytes());
    file.extend_from_slice(data);
    if data.len() & 1 != 0 {
        file.push(0);
    }
}
fn animated_webp() -> Vec<u8> {
    let still = webp_file(None, None);
    let mut file = b"RIFF\0\0\0\0WEBP".to_vec();
    // Alpha, animation; 4x2 canvas, first 2x1 image at (2,0).
    chunk(&mut file, b"VP8X", &[0x12, 0, 0, 0, 3, 0, 0, 1, 0, 0]);
    chunk(&mut file, b"ANIM", &[90, 80, 70, 128, 0, 0]);
    let mut frame = vec![1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 100, 0, 0, 2];
    frame.extend_from_slice(&still[12..]);
    chunk(&mut file, b"ANMF", &frame);
    chunk(&mut file, b"ANMF", &frame);
    let length = file.len() as u32 - 8;
    put32(&mut file, 4, length);
    file
}

#[test]
fn webp_animation_first_frame_composes_on_declared_background() {
    let photo = read_photo_detailed(Cursor::new(animated_webp()), limits()).unwrap();
    assert!(photo.first_frame);
    assert_eq!(photo.source.extent, [4, 2]);
    let actual = pixels(&photo.source);
    assert_eq!(&actual[..4], &[70, 80, 90, 128]);
    assert_eq!(&actual[8..16], &[10, 20, 30, 255, 40, 50, 60, 128]);
    assert_eq!(&actual[16..20], &[70, 80, 90, 128]);
}

#[test]
fn webp_entropy_tables_obey_the_decoder_budget() {
    let file = webp_file(None, None);
    let mut decoder = image_webp::WebPDecoder::new(Cursor::new(&file)).unwrap();
    decoder.set_memory_limit(1);
    let mut decoded = vec![0; decoder.output_buffer_size().unwrap()];
    assert!(matches!(
        decoder.read_image(&mut decoded),
        Err(image_webp::DecodingError::MemoryLimitExceeded)
    ));
    let mut decoder = image_webp::WebPDecoder::new(Cursor::new(file)).unwrap();
    decoder.set_memory_limit(1 << 20);
    decoder.read_image(&mut decoded).unwrap();
    assert_eq!(decoded, [10, 20, 30, 255, 40, 50, 60, 128]);
}

#[test]
#[ignore = "emit codec fixtures for the native GTK file/clipboard workflow"]
fn write_native_raster_fixtures() {
    let directory = std::path::PathBuf::from(
        std::env::var_os("LAYER_RASTER_FIXTURES").expect("fixture output directory"),
    );
    std::fs::create_dir_all(&directory).unwrap();
    let icc = profile_bytes(&ColorProfile::Builtin(RgbSpace::DisplayP3)).unwrap();
    for (name, bytes) in [
        ("Profiled.bmp", bmp_v5(&icc)),
        ("Animation.gif", gif_file(true, true, Some(&icc))),
        ("Profiled.webp", webp_file(Some(&icc), None)),
    ] {
        std::fs::write(directory.join(name), bytes).unwrap();
    }
}

#[test]
fn new_raster_formats_reject_corruption_budgets_and_cancelled_io() {
    for file in [
        bmp_v5(&[]),
        gif_file(true, true, None),
        webp_file(None, None),
    ] {
        for size in 0..file.len() {
            // GIF's optional later frames are part of the structural validation.
            assert!(
                read_photo(Cursor::new(&file[..size]), limits()).is_err(),
                "truncated at {size}/{}",
                file.len()
            );
        }
        let budget = DecodeLimits {
            codec_bytes: 100,
            ..limits()
        };
        assert_eq!(
            read_photo(Cursor::new(&file), budget)
                .unwrap_err(),
            layer_core::DRAWING_MEMORY_EXCEEDED,
        );
        let budget = DecodeLimits {
            source_bytes: 1,
            ..limits()
        };
        assert!(read_photo(Cursor::new(&file), budget).is_err());
        let budget = DecodeLimits {
            dimension: 1,
            ..limits()
        };
        assert!(
            read_photo(Cursor::new(&file), budget)
                .unwrap_err()
                .contains("dimension")
        );
        // Decoders see an image-relative origin, including their absolute seeks.
        let mut prefixed = b"prefix".to_vec();
        prefixed.extend_from_slice(&file);
        let mut input = Cursor::new(prefixed);
        input.set_position(6);
        assert_eq!(
            pixels(&read_photo(input, limits()).unwrap()),
            pixels(&read_photo(Cursor::new(&file), limits()).unwrap())
        );
        struct Cancel(Cursor<Vec<u8>>);
        impl Read for Cancel {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("Image import cancelled"))
            }
        }
        impl Seek for Cancel {
            fn seek(&mut self, from: std::io::SeekFrom) -> std::io::Result<u64> {
                self.0.seek(from)
            }
        }
        assert!(
            read_photo(std::io::BufReader::new(Cancel(Cursor::new(file))), limits())
                .unwrap_err()
                .contains("cancelled")
        );
    }
    let mut bmp = bmp_v5(&[]);
    put32(&mut bmp, 18, 32768);
    put32(&mut bmp, 22, 32768);
    assert_eq!(
        read_photo(Cursor::new(bmp), limits())
            .unwrap_err(),
        layer_core::DRAWING_MEMORY_EXCEEDED,
    );
    let mut webp = animated_webp();
    webp[20] |= 0x20;
    assert!(
        read_photo(Cursor::new(&webp), limits())
            .unwrap_err()
            .contains("ICC")
    );
    webp[20] &= !0x20;
    webp[24] = 1; // Outer width 2 while first frame reaches x=4.
    assert!(
        read_photo(Cursor::new(webp), limits())
            .unwrap_err()
            .contains("outside")
    );
}

struct CancelAfter {
    inner: Cursor<Vec<u8>>,
    reads: usize,
    rewinds: usize,
    min_rewinds: usize,
    cancel_at: usize,
    chunk: usize,
    cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
}
impl Read for CancelAfter {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.rewinds >= self.min_rewinds {
            self.reads += 1;
            if self.reads == self.cancel_at {
                self.cancelled.store(true, std::sync::atomic::Ordering::Release);
            }
        }
        let cap = buf.len().min(self.chunk);
        self.inner.read(&mut buf[..cap])
    }
}
impl Seek for CancelAfter {
    fn seek(&mut self, from: std::io::SeekFrom) -> std::io::Result<u64> {
        if matches!(from, std::io::SeekFrom::Start(0)) {
            self.rewinds += 1;
        }
        self.inner.seek(from)
    }
}

type GifTestFrame<'a> = (u16, u16, u16, u16, Option<&'a [u8]>, Option<u8>, gif::DisposalMethod, bool, Vec<u8>);

fn encode_gif_frames(
    width: u16,
    height: u16,
    global_palette: &[u8],
    icc: Option<&[u8]>,
    frames: &[GifTestFrame<'_>],
) -> Vec<u8> {
    let mut file = Vec::new();
    {
        let mut enc = gif::Encoder::new(&mut file, width, height, global_palette).unwrap();
        if let Some(profile) = icc {
            let mut blocks = vec![b"ICCRGBG1012".as_slice()];
            blocks.extend(profile.chunks(255));
            enc.write_raw_extension(gif::Extension::Application.into(), &blocks).unwrap();
        }
        for (left, top, fw, fh, local, trans, dispose, interlaced, data) in frames {
            let mut frame = gif::Frame::from_indexed_pixels(*fw, *fh, data.clone(), *trans);
            frame.left = *left;
            frame.top = *top;
            frame.palette = local.map(|p| p.to_vec());
            frame.dispose = *dispose;
            frame.interlaced = *interlaced;
            enc.write_frame(&frame).unwrap();
        }
    }
    file
}

fn noisy_indices(seed: &mut u64, len: usize, mask: u8) -> Vec<u8> {
    let mut px = vec![0u8; len];
    for b in &mut px {
        *seed ^= *seed << 13;
        *seed ^= *seed >> 7;
        *seed ^= *seed << 17;
        *b = (*seed as u8) & mask;
    }
    px
}

#[test]
fn gif_multiframe_compositing_disposal_local_palettes_offsets_and_single_frame_routes() {
    use gif::DisposalMethod as D;
    let icc = profile_bytes(&ColorProfile::Builtin(RgbSpace::DisplayP3)).unwrap();
    let global = [0, 0, 0, 200, 10, 20, 10, 200, 20, 10, 20, 200];
    let local = [0, 0, 0, 240, 220, 30, 180, 40, 210, 0, 0, 0];
    let gif = encode_gif_frames(
        4, 3, &global, Some(&icc),
        &[
            (1, 0, 2, 2, None, Some(0), D::Keep, false, vec![1, 0, 0, 2]),
            (0, 1, 3, 2, Some(&local), Some(0), D::Previous, false, vec![1, 0, 0, 2, 1, 0]),
            (2, 1, 2, 2, None, Some(0), D::Background, false, vec![0, 3, 3, 0]),
            (0, 0, 1, 1, None, None, D::Keep, false, vec![1]),
        ],
    );
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let mut prefixed = b"prefix".to_vec();
    prefixed.extend_from_slice(&gif);
    let mut cursor = Cursor::new(prefixed);
    cursor.set_position(6);
    let layered = read_photo_layers(cursor, limits(), &cancel).unwrap();
    assert_eq!(layered.extent, [4, 3]);
    assert_eq!(layered.frames.len(), 4);
    assert_eq!(layered.omissions, vec![PhotoOmission::AnimationTimingLost]);
    for frame in &layered.frames {
        assert_eq!(frame.offset, [0, 0]);
        assert_eq!(frame.source.interpretation.profile, ColorProfile::Icc(icc.clone().into()));
    }
    let (z, r, g, b, y, p) = ([0, 0, 0, 0], [200, 10, 20, 255], [10, 200, 20, 255], [10, 20, 200, 255], [240, 220, 30, 255], [180, 40, 210, 255]);
    let expected = [
        [z, r, z, z, z, z, g, z, z, z, z, z],
        [z, r, z, z, y, z, g, z, p, y, z, z],
        [z, r, z, z, z, z, g, b, z, z, b, z],
        [r, r, z, z, z, z, z, z, z, z, z, z],
    ];
    for (i, want) in expected.iter().enumerate() {
        assert_eq!(pixels(&layered.frames[i].source), want.concat(), "frame {i}");
    }
    let single = read_photo_detailed(Cursor::new(&gif), limits()).unwrap();
    assert!(single.first_frame);
    assert_eq!(pixels(&single.source), expected[0].concat());
    let preview = read_photo_preview(Cursor::new(&gif), limits(), 512, &cancel).unwrap();
    let expected_preview = source_preview(&single.source, 512, &cancel).unwrap();
    assert_eq!((preview.extent, preview.rgba), (expected_preview.extent, expected_preview.rgba));

    let blue_screen = [0, 0, 255, 255, 0, 0, 0, 255, 0, 255, 255, 0];
    let (blue, red, green) = ([0, 0, 255, 255], [255, 0, 0, 255], [0, 255, 0, 255]);
    for dispose in [D::Background, D::Previous] {
        let seq = [
            (0, 0, 1, 1, None, None, dispose, false, vec![1]),
            (1, 0, 1, 1, None, None, D::Keep, false, vec![2]),
            (0, 0, 1, 1, None, Some(0), D::Keep, false, vec![0]),
        ];
        let two = encode_gif_frames(2, 1, &blue_screen, None, &seq[..2]);
        let three = encode_gif_frames(2, 1, &blue_screen, None, &seq);
        let two_dec = read_photo_layers(Cursor::new(&two), limits(), &cancel).unwrap();
        let three_dec = read_photo_layers(Cursor::new(&three), limits(), &cancel).unwrap();
        assert_eq!(pixels(&two_dec.frames[0].source), [red, blue].concat(), "{dispose:?} 2f f0");
        assert_eq!(pixels(&two_dec.frames[1].source), [blue, green].concat(), "{dispose:?} 2f f1");
        assert_eq!(pixels(&three_dec.frames[0].source), [red, blue].concat(), "{dispose:?} 3f f0");
        assert_eq!(pixels(&three_dec.frames[1].source), [blue, green].concat(), "{dispose:?} 3f f1");
        assert_eq!(pixels(&three_dec.frames[2].source), [blue, green].concat(), "{dispose:?} 3f f2");
        assert_eq!(pixels(&read_photo_detailed(Cursor::new(&two), limits()).unwrap().source), pixels(&two_dec.frames[0].source));
        assert_eq!(pixels(&read_photo_detailed(Cursor::new(&three), limits()).unwrap().source), pixels(&three_dec.frames[0].source));
    }

    let prev_first = encode_gif_frames(
        2, 1, &[0, 0, 0, 255, 0, 0], None,
        &[
            (0, 0, 1, 1, None, Some(0), D::Previous, false, vec![1]),
            (1, 0, 1, 1, None, Some(0), D::Keep, false, vec![1]),
        ],
    );
    let pf = read_photo_layers(Cursor::new(&prev_first), limits(), &cancel).unwrap();
    assert_eq!(pixels(&pf.frames[0].source), [red, z].concat());
    assert_eq!(pixels(&pf.frames[1].source), [z, red].concat());
    assert_eq!(pixels(&read_photo_detailed(Cursor::new(&prev_first), limits()).unwrap().source), pixels(&pf.frames[0].source));

    let il_3x2_still = encode_gif_frames(3, 2, &blue_screen, None, &[(0, 0, 3, 2, None, None, D::Keep, true, vec![1; 6])]);
    let il_3x2_pair = encode_gif_frames(
        3, 2, &blue_screen, None,
        &[
            (0, 0, 3, 2, None, None, D::Keep, false, vec![2; 6]),
            (0, 0, 3, 2, None, None, D::Keep, true, vec![1; 6]),
        ],
    );
    let il_still = read_photo_layers(Cursor::new(&il_3x2_still), limits(), &cancel).unwrap();
    assert_eq!(pixels(&il_still.frames[0].source), red.repeat(6));
    assert_eq!(pixels(&read_photo_detailed(Cursor::new(&il_3x2_still), limits()).unwrap().source), pixels(&il_still.frames[0].source));
    let il_pair = read_photo_layers(Cursor::new(&il_3x2_pair), limits(), &cancel).unwrap();
    assert_eq!(pixels(&il_pair.frames[0].source), pixels(&read_photo_detailed(Cursor::new(&il_3x2_pair), limits()).unwrap().source));
    assert_eq!(pixels(&il_pair.frames[1].source), red.repeat(6));

    let row_varying: Vec<u8> = [0u8, 8, 4, 2, 6, 1, 3, 5, 7].into_iter().flat_map(|y| [y % 4; 4]).collect();
    let il_rows = encode_gif_frames(4, 9, &blue_screen, None, &[(0, 0, 4, 9, None, None, D::Keep, true, row_varying)]);
    let il_dec = read_photo_layers(Cursor::new(&il_rows), limits(), &cancel).unwrap();
    let palette_rgba = [blue, red, green, [255, 255, 0, 255]];
    let want_rows: Vec<u8> = (0..9usize).flat_map(|y| palette_rgba[y % 4].repeat(4)).collect();
    assert_eq!(pixels(&il_dec.frames[0].source), want_rows);
    assert_eq!(pixels(&read_photo_detailed(Cursor::new(&il_rows), limits()).unwrap().source), want_rows);

    let roomy = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts { override_bytes: Some(64 << 20), ..Default::default() });

    let base_two = encode_gif_frames(
        2, 1, &blue_screen, None,
        &[
            (0, 0, 1, 1, None, None, D::Keep, false, vec![1]),
            (1, 0, 1, 1, None, None, D::Keep, false, vec![2]),
        ],
    );
    let mut trailing_zero = base_two.clone();
    trailing_zero.push(0);
    let mut trailing_gif = base_two.clone();
    trailing_gif.extend_from_slice(&base_two);
    let mut trailing_pixels = b"GIF89a\x02\0\x01\0\x91\0\0".to_vec();
    trailing_pixels.extend_from_slice(&blue_screen);
    trailing_pixels.extend_from_slice(&[0x2c, 0, 0, 0, 0, 1, 0, 1, 0, 0, 3, 2, 0x18, 0x90, 0]);
    trailing_pixels.extend_from_slice(&[0x2c, 1, 0, 0, 0, 1, 0, 1, 0, 0, 3, 2, 0x28, 0x09, 0, 0x3b]);
    for tolerant in [&trailing_zero, &trailing_gif, &trailing_pixels] {
        let single_t = read_photo_detailed(Cursor::new(tolerant), limits()).unwrap();
        assert!(single_t.first_frame);
        let layered_t = read_photo_layers_reserved(Cursor::new(tolerant), limits(), &cancel, &roomy).unwrap();
        assert_eq!(layered_t.frames.len(), 2);
        assert_eq!(pixels(&layered_t.frames[0].source), pixels(&single_t.source));
        assert_eq!(pixels(&layered_t.frames[0].source), [red, blue].concat());
        assert_eq!(pixels(&layered_t.frames[1].source), [red, green].concat());
        drop(layered_t);
        assert_eq!(roomy.snapshot().reserved_bytes, 0);
        assert_eq!(read_photo_preview(Cursor::new(tolerant), limits(), 512, &cancel).unwrap().extent, [2, 1]);
    }

    let still_bytes = gif_file(false, true, None);
    let still = read_photo_layers(Cursor::new(&still_bytes), limits(), &cancel).unwrap();
    assert_eq!(still.frames.len(), 1);
    assert!(still.omissions.is_empty());
    assert_eq!(pixels(&still.frames[0].source), pixels(&read_photo_detailed(Cursor::new(&still_bytes), limits()).unwrap().source));

    let webp = read_photo_layers(Cursor::new(animated_webp()), limits(), &cancel).unwrap();
    assert_eq!(webp.frames.len(), 2);
    assert_eq!(webp.omissions, vec![PhotoOmission::AnimationTimingLost]);
}

#[test]
fn gif_multiframe_admission_caps_budgets_corruption_and_cancellation() {
    use gif::DisposalMethod as D;
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let make_count = |count: usize| {
        let frames: Vec<GifTestFrame<'_>> = (0..count)
            .map(|i| ((i % 4) as u16, ((i / 4) % 4) as u16, 1, 1, None, None, D::Any, false, vec![(i & 1) as u8]))
            .collect();
        encode_gif_frames(4, 4, &[0, 0, 0, 255, 0, 0], None, &frames)
    };
    let at_cap = make_count(MAX_ANIMATION_FRAMES);
    let decoded = read_photo_layers(Cursor::new(&at_cap), limits(), &cancel).unwrap();
    assert_eq!(decoded.frames.len(), MAX_ANIMATION_FRAMES);
    assert_eq!(decoded.omissions, vec![PhotoOmission::AnimationTimingLost]);

    let over_cap = make_count(MAX_ANIMATION_FRAMES + 1);
    let err = read_photo_layers(Cursor::new(&over_cap), limits(), &cancel).err().unwrap();
    assert!(err.contains("512"), "{err}");
    assert!(read_photo_detailed(Cursor::new(&over_cap), limits()).unwrap().first_frame);
    assert_eq!(read_photo_preview(Cursor::new(&over_cap), limits(), 512, &cancel).unwrap().extent, [4, 4]);

    assert_eq!(gif_io::check_save_slots([4097, 4097], 503).unwrap(), (289, 145_635));
    assert_eq!(gif_io::check_save_slots([4097, 4097], 504).unwrap_err(), layer_core::SAVE_CAPACITY_EXCEEDED);
    let slot_frames: Vec<GifTestFrame<'_>> = (0..64).map(|_| (0, 0, 1, 1, None, None, D::Any, false, vec![1])).collect();
    let slot_overflow = encode_gif_frames(16384, 16384, &[0, 0, 0, 255, 0, 0], None, &slot_frames);
    assert_eq!(read_photo_layers(Cursor::new(&slot_overflow), limits(), &cancel).err().unwrap(), layer_core::SAVE_CAPACITY_EXCEEDED);

    let prev_tight = DecodeLimits { codec_bytes: 3840 << 10, ..limits() };
    let solid_256 = vec![1u8; 256 * 256];
    let lone_keep = encode_gif_frames(256, 256, &[0, 0, 0, 255, 0, 0], None, &[(0, 0, 256, 256, None, None, D::Keep, false, solid_256.clone())]);
    let lone_prev = encode_gif_frames(256, 256, &[0, 0, 0, 255, 0, 0], None, &[(0, 0, 256, 256, None, None, D::Previous, false, solid_256.clone())]);
    let trailing_prev = encode_gif_frames(
        256, 256, &[0, 0, 0, 255, 0, 0], None,
        &[(0, 0, 1, 1, None, None, D::Keep, false, vec![1]), (0, 0, 256, 256, None, None, D::Previous, false, solid_256.clone())],
    );
    let active_prev = encode_gif_frames(
        256, 256, &[0, 0, 0, 255, 0, 0], None,
        &[(0, 0, 256, 256, None, None, D::Previous, false, solid_256), (0, 0, 1, 1, None, None, D::Keep, false, vec![1])],
    );
    assert_eq!(read_photo_layers(Cursor::new(&lone_keep), prev_tight, &cancel).unwrap().frames.len(), 1);
    assert_eq!(read_photo_layers(Cursor::new(&lone_prev), prev_tight, &cancel).unwrap().frames.len(), 1);
    assert_eq!(read_photo_layers(Cursor::new(&trailing_prev), prev_tight, &cancel).unwrap().frames.len(), 2);
    assert_eq!(read_photo_layers(Cursor::new(&active_prev), prev_tight, &cancel).err().unwrap(), layer_core::DRAWING_MEMORY_EXCEEDED);

    let thumb_limits = DecodeLimits { source_bytes: 256 << 20, codec_bytes: 256 << 20, dimension: 16_384 };
    let wide_3200 = encode_gif_frames(3200, 3200, &[0, 0, 255, 255, 0, 0], None, &[(0, 0, 3200, 3200, None, None, D::Keep, false, vec![1; 3200 * 3200])]);
    assert_eq!(read_photo_detailed(Cursor::new(&wide_3200), thumb_limits).unwrap().source.extent, [3200, 3200]);
    assert_eq!(read_photo_preview(Cursor::new(&wide_3200), thumb_limits, 512, &cancel).unwrap().extent, [512, 512]);
    let tiny_still = encode_gif_frames(2, 1, &[0, 0, 255, 255, 0, 0], None, &[(0, 0, 2, 1, None, None, D::Keep, false, vec![1, 1])]);
    let exact_tile_bytes = read_photo_detailed(Cursor::new(&tiny_still), limits()).unwrap().source.resident_bytes();
    let exact_limits = DecodeLimits { source_bytes: exact_tile_bytes, ..limits() };
    assert_eq!(read_photo_detailed(Cursor::new(&tiny_still), exact_limits).unwrap().source.extent, [2, 1]);
    assert_eq!(read_photo_preview(Cursor::new(&tiny_still), exact_limits, 512, &cancel).unwrap().extent, [2, 1]);
    let small_both = DecodeLimits { source_bytes: 1_572_864, codec_bytes: 1_572_864, dimension: 32_768 };
    assert_eq!(read_photo_detailed(Cursor::new(&tiny_still), small_both).unwrap().source.extent, [2, 1]);
    assert_eq!(read_photo_preview(Cursor::new(&tiny_still), small_both, 512, &cancel).unwrap().extent, [2, 1]);
    let lz4_tight = DecodeLimits { source_bytes: exact_tile_bytes, codec_bytes: 1_657_734, dimension: 32_768 };
    assert!(read_photo_detailed(Cursor::new(&tiny_still), lz4_tight).is_err());
    assert!(read_photo_preview(Cursor::new(&tiny_still), lz4_tight, 512, &cancel).is_err());
    let lz4_budget = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts { override_bytes: Some(384 << 20), ..Default::default() });
    let lz4_held_bytes = lz4_budget.import_headroom_bytes() - (1_657_734 / 3 + exact_tile_bytes as u64);
    let lz4_held = lz4_budget.admit_import(lz4_held_bytes).unwrap();
    assert!(read_photo_reserved(Cursor::new(&tiny_still), lz4_tight, &cancel, &lz4_budget).is_err());
    assert_eq!(lz4_budget.snapshot().reserved_bytes, lz4_held_bytes);
    drop(lz4_held);
    let lz4_ok = DecodeLimits { source_bytes: exact_tile_bytes, codec_bytes: 1_710_000, dimension: 32_768 };
    assert_eq!(read_photo_detailed(Cursor::new(&tiny_still), lz4_ok).unwrap().source.extent, [2, 1]);

    let roomy = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts { override_bytes: Some(64 << 20), ..Default::default() });
    let growing = encode_gif_frames(
        257, 256, &[0, 0, 0, 255, 0, 0], None,
        &[
            (0, 0, 256, 256, None, None, D::Keep, false, vec![1; 256 * 256]),
            (0, 0, 257, 256, None, None, D::Keep, false, vec![1; 257 * 256]),
        ],
    );
    let growing_work = gif_io::layered_working_bytes([257, 256], 257 * 256, 0, growing.len() as u64).unwrap();
    let growing_only_rgba_diff = 257 * 256 * 3;
    assert!(growing_work < 1300 * 1024 && growing_work + growing_only_rgba_diff > 1300 * 1024);
    let growing_limits = DecodeLimits { codec_bytes: 3900 << 10, ..limits() };
    let growing_res = read_photo_layers_reserved(Cursor::new(&growing), growing_limits, &cancel, &roomy).unwrap();
    assert_eq!(growing_res.frames.len(), 2);
    drop(growing_res);
    assert_eq!(roomy.snapshot().reserved_bytes, 0);

    let mut palette = Vec::with_capacity(256 * 3);
    for i in 0..=255u8 {
        palette.extend_from_slice(&[i, i.wrapping_mul(3), i.wrapping_mul(7)]);
    }
    let icc = profile_bytes(&ColorProfile::Builtin(RgbSpace::DisplayP3)).unwrap();
    let mut seed = 0x1234_5678_9abc_def0_u64;
    let multi_tile_frames: Vec<GifTestFrame<'_>> = (0..3)
        .map(|_| (0, 0, 257, 257, None, None, D::Keep, false, noisy_indices(&mut seed, 257 * 257, 0xff)))
        .collect();
    let identical_multi_frames: Vec<GifTestFrame<'_>> = (0..3)
        .map(|_| (0, 0, 257, 257, None, None, D::Keep, false, vec![1; 257 * 257]))
        .collect();
    for frames in [&multi_tile_frames, &identical_multi_frames] {
        let gif = encode_gif_frames(257, 257, &palette, Some(&icc), frames);
        let res = read_photo_layers_reserved(Cursor::new(&gif), limits(), &cancel, &roomy).unwrap();
        let tile_sum: usize = res.frames.iter().flat_map(|f| f.source.tiles.values()).map(|t| t.resident_bytes()).sum();
        let expected_total = 3 * layer_core::color::source::source_index_bytes(4) + icc.len() + tile_sum;
        assert_eq!(roomy.snapshot().reserved_bytes, expected_total as u64);
        drop(res);
        assert_eq!(roomy.snapshot().reserved_bytes, 0);
    }

    let mut allowance_seed = 0x1234_5678_9abc_def0_u64;
    let mut allowance_frames: Vec<GifTestFrame<'_>> = vec![
        (0, 0, 256, 256, None, None, D::Keep, false, noisy_indices(&mut allowance_seed, 256 * 256, 3)),
    ];
    for _ in 0..79 {
        allowance_frames.push((0, 0, 1, 1, None, None, D::Keep, false, vec![1]));
    }
    let allowance_gif = encode_gif_frames(256, 256, &palette, None, &allowance_frames);
    let baseline = read_photo_layers(Cursor::new(&allowance_gif), limits(), &cancel).unwrap();
    let retained_only = layer_core::color::source::resident_source_bytes(baseline.frames.iter().map(|f| &f.source));
    let exact_allowance = DecodeLimits::from_memory_budget(PhotoMemoryBudget::from_limit(retained_only as u64));
    assert_eq!(
        read_photo_layers(Cursor::new(&allowance_gif), exact_allowance, &cancel).err().unwrap(),
        layer_core::MEMORY_BUDGET_EXCEEDED
    );
    let tight_budget = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts { override_bytes: Some(384 << 20), ..Default::default() });
    let held_bytes = tight_budget.import_headroom_bytes() - retained_only as u64;
    let held = tight_budget.admit_import(held_bytes).unwrap();
    assert_eq!(
        read_photo_layers_reserved(Cursor::new(&allowance_gif), exact_allowance, &cancel, &tight_budget).err().unwrap(),
        layer_core::MEMORY_BUDGET_EXCEEDED
    );
    assert_eq!(tight_budget.snapshot().reserved_bytes, held_bytes);
    drop(held);
    assert_eq!(tight_budget.snapshot().reserved_bytes, 0);

    let mut missing_eoi = encode_gif_frames(
        2, 1, &[0, 0, 0, 255, 0, 0], None,
        &[(0, 0, 1, 1, None, None, D::Keep, false, vec![1]), (1, 0, 1, 1, None, None, D::Keep, false, vec![1])],
    );
    let last_img = missing_eoi.iter().rposition(|&b| b == 0x2c).unwrap();
    missing_eoi.truncate(last_img + 11);
    let mut truncated_frame2 = missing_eoi.clone();
    truncated_frame2.extend_from_slice(&[1, 0x2c, 0, 0x3b]);
    assert!(read_photo_layers(Cursor::new(&truncated_frame2), limits(), &cancel).is_err());
    assert!(read_photo_detailed(Cursor::new(&truncated_frame2), limits()).unwrap().first_frame);
    assert_eq!(read_photo_preview(Cursor::new(&truncated_frame2), limits(), 512, &cancel).unwrap().extent, [2, 1]);
    missing_eoi.extend_from_slice(&[1, 0x0c, 0, 0x3b]);
    let no_eoi_layered = read_photo_layers(Cursor::new(&missing_eoi), limits(), &cancel).unwrap();
    assert_eq!(no_eoi_layered.frames.len(), 2);
    assert_eq!(pixels(&no_eoi_layered.frames[0].source), pixels(&read_photo_detailed(Cursor::new(&missing_eoi), limits()).unwrap().source));

    let mut corrupt_mid = encode_gif_frames(
        4, 4, &[0, 0, 0, 255, 0, 0], None,
        &[
            (0, 0, 4, 4, None, None, D::Keep, false, vec![1; 16]),
            (0, 0, 4, 4, None, None, D::Keep, false, vec![0; 16]),
            (0, 0, 4, 4, None, None, D::Keep, false, vec![1; 16]),
        ],
    );
    let img_positions: Vec<usize> = corrupt_mid.iter().enumerate().filter_map(|(i, &b)| (b == 0x2c).then_some(i)).collect();
    assert_eq!(img_positions.len(), 3);
    let mid_data_len_pos = img_positions[1] + 11;
    let mid_sub_len = corrupt_mid[mid_data_len_pos] as usize;
    corrupt_mid[mid_data_len_pos + 1..mid_data_len_pos + 1 + mid_sub_len].fill(0xff);
    assert!(read_photo_layers_reserved(Cursor::new(&corrupt_mid), limits(), &cancel, &roomy).is_err());
    assert_eq!(roomy.snapshot().reserved_bytes, 0);
    assert!(read_photo_detailed(Cursor::new(&corrupt_mid), limits()).unwrap().first_frame);

    let large_one = encode_gif_frames(256, 256, &palette, None, &[(0, 0, 256, 256, None, None, D::Keep, false, noisy_indices(&mut seed, 256 * 256, 0xff))]);
    assert!(large_one.len() > 64 * 1024);
    let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut mid_frame_reader = std::io::BufReader::with_capacity(
        4096,
        CancelAfter { inner: Cursor::new(large_one), reads: 0, rewinds: 0, min_rewinds: 3, cancel_at: 4, chunk: 4096, cancelled: flag.clone() },
    );
    assert!(read_photo_layers(&mut mid_frame_reader, limits(), &flag).err().unwrap().contains("cancelled"));
    let inner = mid_frame_reader.into_inner();
    assert_eq!(inner.rewinds, 3);
    assert!(inner.reads <= 5, "mid-frame cancel reads={}", inner.reads);

    assert!(gif_io::allocate_cancellable(usize::MAX / 2, &std::sync::atomic::AtomicBool::new(true)).unwrap_err().contains("cancelled"));
    assert!(gif_io::allocate_cancellable(usize::MAX / 2, &cancel).unwrap_err().contains("allocation"));
    let header_cancel_gif = encode_gif_frames(
        1024, 1024, &[0, 0, 0, 255, 0, 0], Some(b"bad!"),
        &[(0, 0, 1024, 1024, None, None, D::Previous, false, vec![1; 1024 * 1024]), (0, 0, 1, 1, None, None, D::Keep, false, vec![1])],
    );
    let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut header_reader = std::io::BufReader::with_capacity(
        64,
        CancelAfter { inner: Cursor::new(header_cancel_gif), reads: 0, rewinds: 0, min_rewinds: 3, cancel_at: 1, chunk: 64, cancelled: flag.clone() },
    );
    assert!(read_photo_layers_reserved(&mut header_reader, limits(), &flag, &roomy).err().unwrap().contains("cancelled"));
    assert_eq!(header_reader.into_inner().reads, 1);
    assert_eq!(roomy.snapshot().reserved_bytes, 0);

    let many = make_count(80);
    for mode in 0..3 {
        let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut reader = std::io::BufReader::with_capacity(
            64,
            CancelAfter { inner: Cursor::new(many.clone()), reads: 0, rewinds: 0, min_rewinds: 0, cancel_at: 3, chunk: 64, cancelled: flag.clone() },
        );
        let err = match mode {
            0 => read_photo_detailed_with_cancel(&mut reader, limits(), &flag).err().unwrap(),
            1 => read_photo_preview(&mut reader, limits(), 512, &flag).err().unwrap(),
            _ => read_photo_layers(&mut reader, limits(), &flag).err().unwrap(),
        };
        assert!(err.contains("cancelled"), "mode={mode}: {err}");
        let reads = reader.into_inner().reads;
        assert!(reads <= 6, "mode={mode}: cancel did not stop GIF inspect promptly: reads={reads}");
    }

    let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mut decode_reader = std::io::BufReader::with_capacity(
        64,
        CancelAfter { inner: Cursor::new(many), reads: 0, rewinds: 0, min_rewinds: 3, cancel_at: 3, chunk: 64, cancelled: flag.clone() },
    );
    assert!(read_photo_layers_reserved(&mut decode_reader, limits(), &flag, &roomy).err().unwrap().contains("cancelled"));
    assert_eq!(roomy.snapshot().reserved_bytes, 0);
}

#[test]
fn gif_out_of_range_palette_index_acts_like_transparent() {
    use gif::DisposalMethod as D;
    let palette = [255, 0, 0, 0, 255, 0];
    let (red, green, clear) = ([255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 0, 0]);
    let cancel = std::sync::atomic::AtomicBool::new(false);

    let two_frame = encode_gif_frames(
        2, 1, &palette, None,
        &[
            (0, 0, 2, 1, None, Some(3), D::Keep, false, vec![0, 3]),
            (0, 0, 2, 1, None, None, D::Keep, false, vec![3, 1]),
        ],
    );
    let single = read_photo_detailed(Cursor::new(&two_frame), limits()).unwrap();
    assert!(single.first_frame);
    assert_eq!(pixels(&single.source), [red, clear].concat());
    let layered = read_photo_layers(Cursor::new(&two_frame), limits(), &cancel).unwrap();
    assert_eq!(layered.frames.len(), 2);
    assert_eq!(pixels(&layered.frames[0].source), [red, clear].concat());
    assert_eq!(pixels(&layered.frames[1].source), [red, green].concat());

    let local_oob = encode_gif_frames(
        2, 1, &palette, None,
        &[
            (0, 0, 2, 1, None, None, D::Keep, false, vec![0, 0]),
            (0, 0, 2, 1, Some(&[0, 0, 255, 0, 255, 0]), None, D::Keep, false, vec![1, 2]),
        ],
    );
    let local_layered = read_photo_layers(Cursor::new(&local_oob), limits(), &cancel).unwrap();
    assert_eq!(pixels(&local_layered.frames[0].source), [red, red].concat());
    assert_eq!(pixels(&local_layered.frames[0].source), pixels(&read_photo_detailed(Cursor::new(&local_oob), limits()).unwrap().source));
    assert_eq!(pixels(&local_layered.frames[1].source), [green, red].concat());

    let opaque_bg = encode_gif_frames(
        2, 1, &palette, None,
        &[(0, 0, 2, 1, None, None, D::Keep, false, vec![0, 3])],
    );
    let single_opaque = read_photo_detailed(Cursor::new(&opaque_bg), limits()).unwrap();
    assert_eq!(pixels(&single_opaque.source), [red, clear].concat());
    let layered_opaque = read_photo_layers(Cursor::new(&opaque_bg), limits(), &cancel).unwrap();
    assert_eq!(pixels(&layered_opaque.frames[0].source), pixels(&single_opaque.source));
}

fn encode_webp_frame_payload(w: u32, h: u32, rgba: &[u8], color: image_webp::ColorType) -> Vec<u8> {
    let mut still = Vec::new();
    image_webp::WebPEncoder::new(&mut still).encode(rgba, w, h, color).unwrap();
    still[12..].to_vec()
}

#[allow(clippy::too_many_arguments)]
fn encode_animated_webp(
    extent: [u32; 2],
    bg_rgba: [u8; 4],
    has_alpha: bool,
    icc: Option<&[u8]>,
    exif: Option<&[u8]>,
    frames: &[([u32; 4], bool, bool, Vec<u8>)],
) -> Vec<u8> {
    let mut file = b"RIFF\0\0\0\0WEBP".to_vec();
    let mut vp8x = [0u8; 10];
    vp8x[0] = 0x02 | if has_alpha { 0x10 } else { 0 } | if icc.is_some() { 0x20 } else { 0 } | if exif.is_some() { 0x08 } else { 0 };
    vp8x[4..7].copy_from_slice(&(extent[0] - 1).to_le_bytes()[..3]);
    vp8x[7..10].copy_from_slice(&(extent[1] - 1).to_le_bytes()[..3]);
    chunk(&mut file, b"VP8X", &vp8x);
    if let Some(icc) = icc {
        chunk(&mut file, b"ICCP", icc);
    }
    chunk(&mut file, b"ANIM", &[bg_rgba[2], bg_rgba[1], bg_rgba[0], bg_rgba[3], 0, 0]);
    for ([x, y, w, h], blend, dispose, payload) in frames {
        let mut anmf = Vec::with_capacity(16 + payload.len());
        anmf.extend_from_slice(&(x / 2).to_le_bytes()[..3]);
        anmf.extend_from_slice(&(y / 2).to_le_bytes()[..3]);
        anmf.extend_from_slice(&(w - 1).to_le_bytes()[..3]);
        anmf.extend_from_slice(&(h - 1).to_le_bytes()[..3]);
        anmf.extend_from_slice(&[50, 0, 0, if *blend { 0 } else { 2 } | u8::from(*dispose)]);
        anmf.extend_from_slice(payload);
        chunk(&mut file, b"ANMF", &anmf);
    }
    if let Some(exif) = exif {
        chunk(&mut file, b"EXIF", exif);
    }
    let length = file.len() as u32 - 8;
    put32(&mut file, 4, length);
    file
}

#[test]
fn webp_multiframe_compositing_disposal_alpha_limits_and_single_parity() {
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let roomy = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts {
        total_bytes: Some(256 << 20), available_bytes: Some(128 << 20), ..Default::default()
    });
    let bg = [10, 20, 30, 128];
    let red = [255, 0, 0, 255];
    let green_half = [0, 255, 0, 128];
    let blue = [0, 0, 255, 255];

    let f0 = encode_webp_frame_payload(2, 1, &[red, red].concat(), image_webp::ColorType::Rgba8);
    let f1 = encode_webp_frame_payload(2, 1, &[green_half, blue].concat(), image_webp::ColorType::Rgba8);
    let f2 = encode_webp_frame_payload(2, 1, &[blue, blue].concat(), image_webp::ColorType::Rgba8);
    let anim = encode_animated_webp(
        [4, 2],
        bg,
        true,
        None,
        None,
        &[
            ([0, 0, 2, 1], false, false, f0.clone()),
            ([0, 0, 2, 1], true, true, f1),
            ([2, 0, 2, 1], false, false, f2),
        ],
    );
    let single = read_photo_detailed(Cursor::new(&anim), limits()).unwrap();
    assert!(single.first_frame);
    let layered = read_photo_layers_reserved(Cursor::new(&anim), limits(), &cancel, &roomy).unwrap();
    assert_eq!(layered.frames.len(), 3);
    assert_eq!(layered.omissions, vec![PhotoOmission::AnimationTimingLost]);
    assert_eq!(pixels(&layered.frames[0].source), pixels(&single.source));
    let p0 = pixels(&layered.frames[0].source);
    assert_eq!(&p0[..8], &[red, red].concat()[..]);
    assert_eq!(&p0[8..12], &bg);
    let p1 = pixels(&layered.frames[1].source);
    assert_eq!(&p1[..4], &[127, 128, 0, 255]);
    assert_eq!(&p1[4..8], &blue);
    let p2 = pixels(&layered.frames[2].source);
    assert_eq!(&p2[..8], &[bg, bg].concat()[..]);
    assert_eq!(&p2[8..16], &[blue, blue].concat()[..]);
    drop(layered);
    assert_eq!(roomy.snapshot().reserved_bytes, 0);

    let opaque_f0 = encode_webp_frame_payload(2, 1, &[255, 0, 0, 0, 255, 0], image_webp::ColorType::Rgb8);
    let opaque_f1 = encode_webp_frame_payload(2, 1, &[0, 0, 255, 255, 255, 0], image_webp::ColorType::Rgb8);
    let mut odd_f0 = opaque_f0.clone();
    let sub_len = u32::from_le_bytes(odd_f0[4..8].try_into().unwrap()) as usize;
    odd_f0.truncate(8 + sub_len);
    let odd_anim = encode_animated_webp(
        [4, 1],
        bg,
        false,
        None,
        None,
        &[([0, 0, 2, 1], false, true, odd_f0), ([2, 0, 2, 1], false, false, opaque_f1.clone())],
    );
    assert_eq!(read_photo_layers(Cursor::new(&odd_anim), limits(), &cancel).unwrap().frames.len(), 2);

    let opaque_anim = encode_animated_webp(
        [4, 1],
        bg,
        false,
        None,
        None,
        &[([0, 0, 2, 1], false, true, opaque_f0), ([2, 0, 2, 1], false, false, opaque_f1)],
    );
    let opaque_single = read_photo_detailed(Cursor::new(&opaque_anim), limits()).unwrap();
    let opaque_layered = read_photo_layers(Cursor::new(&opaque_anim), limits(), &cancel).unwrap();
    assert_eq!(pixels(&opaque_layered.frames[0].source), pixels(&opaque_single.source));
    assert_eq!(&pixels(&opaque_layered.frames[0].source)[..16], &[255, 0, 0, 255, 0, 255, 0, 255, 10, 20, 30, 128, 10, 20, 30, 128]);
    assert_eq!(&pixels(&opaque_layered.frames[1].source)[..16], &[10, 20, 30, 128, 10, 20, 30, 128, 0, 0, 255, 255, 255, 255, 0, 255]);

    let icc = profile_bytes(&ColorProfile::Builtin(RgbSpace::DisplayP3)).unwrap();
    let resolution = layer_core::ImageResolution { unit: layer_core::ResolutionUnit::Inch, density: [[72, 1], [144, 1]] };
    let mut exif = super::test_support::exif_output(resolution).unwrap();
    exif[24..26].copy_from_slice(&6u16.to_le_bytes());
    let oriented = encode_animated_webp([2, 1], bg, true, Some(&icc), Some(&exif), &[([0, 0, 2, 1], false, false, f0.clone()), ([0, 0, 2, 1], false, false, f0.clone())]);
    let oriented_single = read_photo_detailed(Cursor::new(&oriented), limits()).unwrap();
    let oriented_layered = read_photo_layers(Cursor::new(&oriented), limits(), &cancel).unwrap();
    assert_eq!(oriented_layered.extent, [1, 2]);
    assert_eq!(pixels(&oriented_layered.frames[0].source), pixels(&oriented_single.source));
    assert_eq!(oriented_layered.frames[0].source.resolution.unwrap().density, [[144, 1], [72, 1]]);
    assert_eq!(oriented_layered.frames[0].source.interpretation.profile, ColorProfile::Icc(icc.into()));

    let single_anim = encode_animated_webp([2, 1], bg, true, None, None, &[([0, 0, 2, 1], false, false, f0.clone())]);
    let sa_single = read_photo_detailed(Cursor::new(&single_anim), limits()).unwrap();
    let sa_layered = read_photo_layers(Cursor::new(&single_anim), limits(), &cancel).unwrap();
    assert!(!sa_single.first_frame);
    assert_eq!(sa_layered.frames.len(), 1);
    assert!(sa_layered.omissions.is_empty());
    assert_eq!(pixels(&sa_layered.frames[0].source), pixels(&sa_single.source));

    let tiny = encode_webp_frame_payload(1, 1, &[255, 0, 0, 255], image_webp::ColorType::Rgba8);
    let at_cap = encode_animated_webp([2, 2], [0, 0, 0, 0], true, None, None, &vec![([0, 0, 1, 1], false, false, tiny.clone()); MAX_ANIMATION_FRAMES]);
    assert_eq!(read_photo_layers(Cursor::new(&at_cap), limits(), &cancel).unwrap().frames.len(), MAX_ANIMATION_FRAMES);
    let over_cap = encode_animated_webp([2, 2], [0, 0, 0, 0], true, None, None, &vec![([0, 0, 1, 1], false, false, tiny.clone()); MAX_ANIMATION_FRAMES + 1]);
    assert!(read_photo_layers(Cursor::new(&over_cap), limits(), &cancel).err().unwrap().contains("512"));
    assert!(read_photo_detailed(Cursor::new(&over_cap), limits()).unwrap().first_frame);
    assert_eq!(read_photo_preview(Cursor::new(&over_cap), limits(), 512, &cancel).unwrap().extent, [2, 2]);

    let slot_overflow = encode_animated_webp([16384, 16384], [0, 0, 0, 0], true, None, None, &vec![([0, 0, 1, 1], false, false, tiny); 64]);
    assert_eq!(read_photo_layers(Cursor::new(&slot_overflow), limits(), &cancel).err().unwrap(), layer_core::SAVE_CAPACITY_EXCEEDED);
    assert!(read_photo_layers(Cursor::new(&anim), limits(), &std::sync::atomic::AtomicBool::new(true)).err().unwrap().contains("cancelled"));
}

#[allow(clippy::too_many_arguments)]
fn encode_apng(
    extent: [u32; 2],
    color: png::ColorType,
    depth: png::BitDepth,
    icc: Option<&[u8]>,
    default_idat: Option<&[u8]>,
    frames: &[([u32; 4], png::DisposeOp, png::BlendOp, Vec<u8>)],
) -> Vec<u8> {
    let mut out = Vec::new();
    let mut info = png::Info::with_size(extent[0], extent[1]);
    info.color_type = color;
    info.bit_depth = depth;
    info.pixel_dims = Some(png::PixelDimensions { xppu: 2835, yppu: 2835, unit: png::Unit::Meter });
    if let Some(icc) = icc {
        info.icc_profile = Some(icc.to_vec().into());
    }
    let mut encoder = png::Encoder::with_info(&mut out, info).unwrap();
    encoder.set_animated(frames.len() as u32, 0).unwrap();
    if default_idat.is_some() {
        encoder.set_sep_def_img(true).unwrap();
    }
    let mut writer = encoder.write_header().unwrap();
    if let Some(def) = default_idat {
        writer.write_image_data(def).unwrap();
    }
    for ([x, y, w, h], dispose, blend, data) in frames {
        writer.set_frame_position(0, 0).unwrap();
        writer.set_frame_dimension(*w, *h).unwrap();
        writer.set_frame_position(*x, *y).unwrap();
        writer.set_dispose_op(*dispose).unwrap();
        writer.set_blend_op(*blend).unwrap();
        writer.write_image_data(data).unwrap();
    }
    writer.finish().unwrap();
    out
}

#[test]
fn apng_multiframe_compositing_disposal_depths_default_idat_limits_and_single_parity() {
    use png::{BlendOp as B, ColorType as C, DisposeOp as D};
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let roomy = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts {
        total_bytes: Some(256 << 20), available_bytes: Some(128 << 20), ..Default::default()
    });
    let (red, green, blue, clear) = ([255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [0, 0, 0, 0]);

    for (dispose, expected_f2) in [(D::Background, clear), (D::Previous, blue), (D::None, red)] {
        let apng = encode_apng(
            [2, 1],
            C::Rgba,
            png::BitDepth::Eight,
            None,
            None,
            &[
                ([0, 0, 2, 1], D::None, B::Source, [blue, blue].concat()),
                ([0, 0, 1, 1], dispose, B::Source, red.to_vec()),
                ([1, 0, 1, 1], D::None, B::Over, [0, 255, 0, 128].to_vec()),
            ],
        );
        let single = read_photo_detailed(Cursor::new(&apng), limits()).unwrap();
        assert!(single.first_frame);
        let layered = read_photo_layers_reserved(Cursor::new(&apng), limits(), &cancel, &roomy).unwrap();
        assert_eq!(layered.frames.len(), 3);
        assert_eq!(layered.omissions, vec![PhotoOmission::AnimationTimingLost]);
        assert_eq!(pixels(&layered.frames[0].source), pixels(&single.source));
        assert_eq!(pixels(&layered.frames[0].source), [blue, blue].concat());
        assert_eq!(pixels(&layered.frames[1].source), [red, blue].concat());
        assert_eq!(pixels(&layered.frames[2].source), [expected_f2, [0, 128, 127, 255]].concat());
        assert_eq!(layered.frames[0].source.resolution.unwrap().density, [[2835, 1], [2835, 1]]);
        drop(layered);
        assert_eq!(roomy.snapshot().reserved_bytes, 0);
    }

    let u16_px = |r: u16, g: u16, b: u16, a: u16| -> Vec<u8> {
        [r, g, b, a].into_iter().flat_map(u16::to_be_bytes).collect()
    };
    let apng16 = encode_apng(
        [2, 1],
        C::Rgba,
        png::BitDepth::Sixteen,
        None,
        None,
        &[
            ([0, 0, 2, 1], D::None, B::Source, [u16_px(65535, 0, 0, 65535), u16_px(0, 0, 0, 0)].concat()),
            ([0, 0, 2, 1], D::None, B::Over, [u16_px(0, 65535, 0, 32768), u16_px(0, 0, 65535, 65535)].concat()),
        ],
    );
    let single16 = read_photo_detailed(Cursor::new(&apng16), limits()).unwrap();
    let layered16 = read_photo_layers(Cursor::new(&apng16), limits(), &cancel).unwrap();
    assert_eq!(layered16.frames[0].source.interpretation.depth, SampleDepth::U16);
    assert_eq!(pixels(&layered16.frames[0].source), pixels(&single16.source));
    let f1_16 = pixels(&layered16.frames[1].source);
    let r = u16::from_le_bytes([f1_16[0], f1_16[1]]);
    let g = u16::from_le_bytes([f1_16[2], f1_16[3]]);
    let b2 = u16::from_le_bytes([f1_16[12], f1_16[13]]);
    assert!((32766..=32769).contains(&r) && (32767..=32769).contains(&g) && b2 == 65535);

    let gray_icc = profile_bytes(&crate::gray_profile(RgbSpace::DisplayP3).unwrap()).unwrap();
    let gray_apng = encode_apng(
        [2, 1],
        C::Grayscale,
        png::BitDepth::Eight,
        Some(&gray_icc),
        Some(&[0, 0]),
        &[([0, 0, 1, 1], D::Background, B::Source, vec![200]), ([1, 0, 1, 1], D::None, B::Source, vec![100])],
    );
    let gray_single = read_photo_detailed(Cursor::new(&gray_apng), limits()).unwrap();
    let gray_layered = read_photo_layers(Cursor::new(&gray_apng), limits(), &cancel).unwrap();
    assert_eq!(gray_layered.frames[0].source.interpretation.channels, SourceChannels::GrayAlpha);
    assert_eq!(pixels(&gray_layered.frames[0].source), pixels(&gray_single.source));
    assert_eq!(pixels(&gray_layered.frames[0].source), [200, 255, 0, 0]);
    assert_eq!(pixels(&gray_layered.frames[1].source), [0, 0, 100, 255]);

    let sep_apng = encode_apng(
        [1, 1],
        C::Rgba,
        png::BitDepth::Eight,
        None,
        Some(&red),
        &[([0, 0, 1, 1], D::None, B::Source, green.to_vec()), ([0, 0, 1, 1], D::None, B::Source, blue.to_vec())],
    );
    let sep_single = read_photo_detailed(Cursor::new(&sep_apng), limits()).unwrap();
    let sep_layered = read_photo_layers(Cursor::new(&sep_apng), limits(), &cancel).unwrap();
    let sep_preview = read_photo_preview(Cursor::new(&sep_apng), limits(), 512, &cancel).unwrap();
    assert_eq!(pixels(&sep_single.source), green);
    assert_eq!(pixels(&sep_layered.frames[0].source), green);
    assert_eq!(pixels(&sep_layered.frames[1].source), blue);
    assert_eq!(sep_preview.rgba, green);

    let mut hdr_apng = Vec::new();
    let mut info = png::Info::with_size(1, 1);
    info.color_type = C::Rgba;
    info.bit_depth = png::BitDepth::Eight;
    let mut enc = png::Encoder::with_info(&mut hdr_apng, info).unwrap();
    enc.set_animated(2, 0).unwrap();
    let mut w = enc.write_header().unwrap();
    w.write_chunk(png::chunk::cICP, &[9, 16, 0, 1]).unwrap();
    w.write_image_data(&red).unwrap();
    w.write_image_data(&green).unwrap();
    w.finish().unwrap();
    assert!(read_photo_detailed(Cursor::new(&hdr_apng), limits()).err().unwrap().contains("HDR"));
    assert!(read_photo_layers(Cursor::new(&hdr_apng), limits(), &cancel).err().unwrap().contains("HDR"));

    let at_cap = encode_apng([2, 2], C::Rgba, png::BitDepth::Eight, None, Some(&[0; 16]), &vec![([0, 0, 1, 1], D::None, B::Source, red.to_vec()); MAX_ANIMATION_FRAMES]);
    assert_eq!(read_photo_layers(Cursor::new(&at_cap), limits(), &cancel).unwrap().frames.len(), MAX_ANIMATION_FRAMES);
    let over_cap = encode_apng([2, 2], C::Rgba, png::BitDepth::Eight, None, Some(&[0; 16]), &vec![([0, 0, 1, 1], D::None, B::Source, red.to_vec()); MAX_ANIMATION_FRAMES + 1]);
    assert!(read_photo_layers(Cursor::new(&over_cap), limits(), &cancel).err().unwrap().contains("512"));
    assert!(read_photo_detailed(Cursor::new(&over_cap), limits()).unwrap().first_frame);
    assert_eq!(read_photo_preview(Cursor::new(&over_cap), limits(), 512, &cancel).unwrap().extent, [2, 2]);
    let mut s_raw = b"\x89PNG\r\n\x1a\n".to_vec();
    let push_png = |out: &mut Vec<u8>, tag: &[u8; 4], body: &[u8]| {
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(tag);
        out.extend_from_slice(body);
        let mut crc = 0xffff_ffffu32;
        for &b in tag.iter().chain(body) {
            crc ^= u32::from(b);
            for _ in 0..8 { crc = if crc & 1 != 0 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 }; }
        }
        out.extend_from_slice(&(!crc).to_be_bytes());
    };
    push_png(&mut s_raw, b"IHDR", &[0, 0, 64, 0, 0, 0, 64, 0, 8, 6, 0, 0, 0]);
    push_png(&mut s_raw, b"acTL", &[0, 0, 0, 64, 0, 0, 0, 0]);
    push_png(&mut s_raw, b"IDAT", &[0]);
    for seq in 0..64u32 {
        let mut fc = [0u8; 26];
        fc[0..4].copy_from_slice(&seq.to_be_bytes());
        fc[7] = 1; fc[11] = 1; fc[21] = 1; fc[23] = 10;
        push_png(&mut s_raw, b"fcTL", &fc);
    }
    push_png(&mut s_raw, b"IEND", &[]);
    assert_eq!(read_photo_layers(Cursor::new(&s_raw), limits(), &cancel).err().unwrap(), layer_core::SAVE_CAPACITY_EXCEEDED);
    assert!(read_photo_layers(Cursor::new(&sep_apng), limits(), &std::sync::atomic::AtomicBool::new(true)).err().unwrap().contains("cancelled"));
}

#[allow(clippy::too_many_arguments)]
fn build_tga(
    id: &[u8],
    cmap_type: u8,
    img_type: u8,
    cmap_origin: u16,
    cmap_len: u16,
    cmap_bits: u8,
    width: u16,
    height: u16,
    bpp: u8,
    desc: u8,
    cmap: &[u8],
    pixels: &[u8],
    attr_type: Option<u8>,
) -> Vec<u8> {
    let mut out = Vec::new();
    out.push(id.len() as u8);
    out.push(cmap_type);
    out.push(img_type);
    out.extend_from_slice(&cmap_origin.to_le_bytes());
    out.extend_from_slice(&cmap_len.to_le_bytes());
    out.push(cmap_bits);
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.push(bpp);
    out.push(desc);
    out.extend_from_slice(id);
    out.extend_from_slice(cmap);
    out.extend_from_slice(pixels);
    if let Some(attr) = attr_type {
        let ext_off = out.len() as u32;
        let mut ext = vec![0u8; 495];
        ext[0..2].copy_from_slice(&495u16.to_le_bytes());
        ext[494] = attr;
        out.extend_from_slice(&ext);
        out.extend_from_slice(&ext_off.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(b"TRUEVISION-XFILE.\0");
    }
    out
}

#[test]
fn tga_variants_rle_alpha_origins_footer_limits_and_non_tga_error() {
    let cancel = std::sync::atomic::AtomicBool::new(false);
    assert!(extensions().any(|e| e == "tga"));
    assert!(format_names().contains("TGA"));

    let tl = [255, 0, 0, 255];
    let tr = [0, 255, 0, 128];
    let bl = [0, 0, 255, 64];
    let br = [255, 255, 0, 255];
    let expected_rgba = [tl, tr, bl, br].concat();
    let to_bgra = |p: [u8; 4]| [p[2], p[1], p[0], p[3]];

    let top_left = build_tga(b"capy", 0, 2, 0, 0, 0, 2, 2, 32, 0x28, &[], &[to_bgra(tl), to_bgra(tr), to_bgra(bl), to_bgra(br)].concat(), None);
    let bottom_left = build_tga(&[], 0, 2, 0, 0, 0, 2, 2, 32, 0x08, &[], &[to_bgra(bl), to_bgra(br), to_bgra(tl), to_bgra(tr)].concat(), None);
    let top_right = build_tga(&[], 0, 2, 0, 0, 0, 2, 2, 32, 0x38, &[], &[to_bgra(tr), to_bgra(tl), to_bgra(br), to_bgra(bl)].concat(), None);
    for raw in [&top_left, &bottom_left, &top_right] {
        let src = read_photo(Cursor::new(raw), limits()).unwrap();
        assert_eq!(src.extent, [2, 2]);
        assert_eq!(src.interpretation.channels, SourceChannels::Rgba);
        assert_eq!(pixels(&src), expected_rgba);
    }

    let opaque32 = build_tga(&[], 0, 2, 0, 0, 0, 1, 1, 32, 0x20, &[], &[30, 20, 10, 0], None);
    let src_opaque32 = read_photo(Cursor::new(&opaque32), limits()).unwrap();
    assert_eq!(src_opaque32.interpretation.channels, SourceChannels::Rgb);
    assert_eq!(pixels(&src_opaque32), [10, 20, 30]);

    let rgb24 = build_tga(&[], 0, 2, 0, 0, 0, 2, 1, 24, 0x20, &[], &[30, 20, 10, 60, 50, 40], None);
    let src24 = read_photo(Cursor::new(&rgb24), limits()).unwrap();
    assert_eq!(src24.interpretation.channels, SourceChannels::Rgb);
    assert_eq!(pixels(&src24), [10, 20, 30, 40, 50, 60]);

    let px16_a1 = (0x8000u16 | (31 << 10)).to_le_bytes();
    let px16_a0 = (31u16 << 5).to_le_bytes();
    let tga16 = build_tga(&[], 0, 2, 0, 0, 0, 2, 1, 16, 0x21, &[], &[px16_a1, px16_a0].concat(), None);
    let src16 = read_photo(Cursor::new(&tga16), limits()).unwrap();
    assert_eq!(src16.interpretation.channels, SourceChannels::Rgba);
    assert_eq!(pixels(&src16), [255, 0, 0, 255, 0, 255, 0, 0]);

    let gray8 = build_tga(&[], 0, 3, 0, 0, 0, 2, 1, 8, 0x20, &[], &[42, 200], None);
    let src_g8 = read_photo(Cursor::new(&gray8), limits()).unwrap();
    assert_eq!(src_g8.interpretation.channels, SourceChannels::Gray);
    assert_eq!(pixels(&src_g8), [42, 200]);

    let gray16 = build_tga(&[], 0, 3, 0, 0, 0, 2, 1, 16, 0x28, &[], &[120, 255, 80, 128], None);
    let src_g16 = read_photo(Cursor::new(&gray16), limits()).unwrap();
    assert_eq!(src_g16.interpretation.channels, SourceChannels::GrayAlpha);
    assert_eq!(pixels(&src_g16), [120, 255, 80, 128]);

    let pal = [0, 0, 255, 255, 0, 255, 0, 128];
    let indexed = build_tga(&[], 1, 1, 5, 2, 32, 2, 1, 8, 0x28, &pal, &[5, 6], None);
    let src_idx = read_photo(Cursor::new(&indexed), limits()).unwrap();
    assert_eq!(src_idx.interpretation.channels, SourceChannels::Rgba);
    assert_eq!(pixels(&src_idx), [255, 0, 0, 255, 0, 255, 0, 128]);
    let bad_idx = build_tga(&[], 1, 1, 5, 2, 32, 1, 1, 8, 0x28, &pal, &[7], None);
    assert!(read_photo(Cursor::new(&bad_idx), limits()).is_err());

    let rle_data = [0x82, 0, 0, 255, 0x00, 255, 0, 0];
    let rle_rgb = build_tga(&[], 0, 10, 0, 0, 0, 2, 2, 24, 0x20, &[], &rle_data, None);
    assert_eq!(pixels(&read_photo(Cursor::new(&rle_rgb), limits()).unwrap()), [255, 0, 0, 255, 0, 0, 255, 0, 0, 0, 0, 255]);
    let rle_overflow = build_tga(&[], 0, 10, 0, 0, 0, 2, 1, 24, 0x20, &[], &[0x82, 0, 0, 255], None);
    assert!(read_photo(Cursor::new(&rle_overflow), limits()).is_err());

    let premul = build_tga(&[], 0, 2, 0, 0, 0, 1, 1, 32, 0x28, &[], &[0, 64, 128, 128], Some(4));
    assert_eq!(pixels(&read_photo(Cursor::new(&premul), limits()).unwrap()), [255, 128, 0, 128]);
    let footer_opaque = build_tga(&[], 0, 2, 0, 0, 0, 1, 1, 32, 0x28, &[], &[30, 20, 10, 0], Some(0));
    assert_eq!(read_photo(Cursor::new(&footer_opaque), limits()).unwrap().interpretation.channels, SourceChannels::Rgb);

    let prev = read_photo_preview(Cursor::new(&top_left), limits(), 512, &cancel).unwrap();
    assert_eq!(prev.extent, [2, 2]);
    assert!(read_photo_detailed_with_cancel(Cursor::new(&top_left), limits(), &std::sync::atomic::AtomicBool::new(true)).err().unwrap().contains("cancelled"));
    assert!(read_photo(Cursor::new(&top_left), DecodeLimits { dimension: 1, ..limits() }).is_err());

    let err_non_tga = read_photo(Cursor::new(b"not a valid photo file at all"), limits()).unwrap_err();
    assert!(err_non_tga.starts_with("Supported photo formats:"), "{err_non_tga}");
    let err_jxl = read_photo(Cursor::new(b"\xFF\x0A\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00"), limits()).unwrap_err();
    assert!(err_jxl.starts_with("Supported photo formats:"), "{err_jxl}");
}

#[test]
fn indexed_tga_keeps_palette_alpha_with_eight_bit_indices() {
    let palette = [0, 0, 0, 0, 0, 0, 255, 255, 0, 255, 0, 128];
    let raw = build_tga(&[], 1, 1, 0, 3, 32, 4, 2, 8, 0x20, &palette, &[1, 2, 0, 0, 0, 0, 0, 0], None);
    let rle = build_tga(&[], 1, 9, 0, 3, 32, 4, 2, 8, 0x20, &palette, &[3, 1, 2, 0, 0, 0x83, 0], None);
    let expected = [&[255, 0, 0, 255, 0, 255, 0, 128][..], &[0; 24]].concat();
    let cancel = std::sync::atomic::AtomicBool::new(false);
    for file in [&raw, &rle] {
        let image = read_photo(Cursor::new(file), limits()).unwrap();
        assert_eq!(image.interpretation.channels, SourceChannels::Rgba);
        assert_eq!(pixels(&image), expected);
        let preview = read_photo_preview(Cursor::new(file), limits(), 512, &cancel).unwrap();
        assert_eq!([preview.rgba[3], preview.rgba[7], preview.rgba[11]], [255, 128, 0]);
    }
    for attr in 0..=2 {
        let opaque = build_tga(&[], 1, 1, 0, 3, 32, 4, 2, 8, 0x20, &palette, &[1, 2, 0, 0, 0, 0, 0, 0], Some(attr));
        let image = read_photo(Cursor::new(opaque), limits()).unwrap();
        assert_eq!(image.interpretation.channels, SourceChannels::Rgb);
    }
}

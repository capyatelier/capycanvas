use super::test_support::rows;
use super::*;
use std::io::Cursor;

fn pattern(channels: SourceChannels, space: RgbSpace) -> SourceImage {
    let mut builder = SourceBuilder::new(
        [257, 17],
        SourceInterpretation {
            channels,
            depth: SampleDepth::U8,
            profile: ColorProfile::Builtin(space),
            profile_assumed: false,
        },
        8 * 1024 * 1024,
    )
    .unwrap();
    for y in 0..17 {
        let row: Vec<_> = (0..257)
            .flat_map(|x| {
                [32 + x / 2, 16 + y * 7, 192 - x / 3, 0][..channels.count()]
                    .iter()
                    .map(|v| *v as u8)
                    .collect::<Vec<_>>()
            })
            .collect();
        builder.push_row(&row).unwrap();
    }
    builder.finish().unwrap()
}

#[test]
fn camera_mpf_preview_does_not_replace_primary_pixels_or_profile() {
    let source = pattern(SourceChannels::Rgb, RgbSpace::DisplayP3);
    let mut jpeg = Vec::new();
    write_jpeg(&mut jpeg, &source, crate::photo::JpegEncodeOptions::from_memory_budget(100, crate::photo::PhotoMemoryBudget::from_limit(1 << 30))).unwrap();
    let expected = read_photo(Cursor::new(&jpeg), DecodeLimits::from_memory_budget(PhotoMemoryBudget::from_limit(1 << 30))).unwrap();
    for little in [false, true] {
        let directory = super::jpeg_mpf::tests::directory(little, 0x010002);
        let mut camera = jpeg[..2].to_vec();
        camera.extend([0xff, 0xe2]);
        camera.extend(((directory.len() + 2) as u16).to_be_bytes());
        camera.extend(directory);
        camera.extend_from_slice(&jpeg[2..]);
        let preview = pattern(SourceChannels::Gray, RgbSpace::Srgb);
        write_jpeg(&mut camera, &preview, crate::photo::JpegEncodeOptions::from_memory_budget(90, crate::photo::PhotoMemoryBudget::from_limit(1 << 30))).unwrap();
        let actual = read_photo(Cursor::new(camera), DecodeLimits::from_memory_budget(PhotoMemoryBudget::from_limit(1 << 30))).unwrap();
        assert_eq!(actual.extent, expected.extent);
        assert_eq!(actual.interpretation, expected.interpretation);
        assert_eq!(rows(&actual), rows(&expected));
    }
}

fn attach_mpf_secondary(primary: &[u8], secondary: &[u8], little: bool, kind: u32) -> Vec<u8> {
    let primary_len = primary.len() + 78;
    let mpf = super::jpeg_mpf::tests::directory_with_layout(
        little,
        primary_len as u32,
        kind,
        secondary.len() as u32,
        (primary_len - 10) as u32,
    );
    assert_eq!(mpf.len(), 74);
    let mut out = primary[..2].to_vec();
    out.extend([0xff, 0xe2]);
    out.extend(((mpf.len() + 2) as u16).to_be_bytes());
    out.extend(mpf);
    out.extend_from_slice(&primary[2..]);
    out.extend_from_slice(secondary);
    out
}

#[test]
fn auxiliary_mpf_apple_gain_map_and_disparity_import_primary_picture() {
    let source = pattern(SourceChannels::Rgb, RgbSpace::DisplayP3);
    let mut primary = Vec::new();
    write_jpeg(
        &mut primary,
        &source,
        JpegEncodeOptions::from_memory_budget(100, PhotoMemoryBudget::from_limit(1 << 30)),
    )
    .unwrap();
    let expected = read_photo(
        Cursor::new(&primary),
        DecodeLimits::from_memory_budget(PhotoMemoryBudget::from_limit(1 << 30)),
    )
    .unwrap();
    let apple_xmp = concat!(
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">",
        "<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">",
        "<rdf:Description xmlns:HDRGainMap=\"http://ns.apple.com/HDRGainMap/1.0/\" ",
        "xmlns:apdi=\"http://ns.apple.com/pixeldatainfo/1.0/\">",
        "<HDRGainMap:HDRGainMapVersion>65536</HDRGainMap:HDRGainMapVersion>",
        "<apdi:AuxiliaryImageType>urn:com:apple:photo:2020:aux:hdrgainmap</apdi:AuxiliaryImageType>",
        "</rdf:Description></rdf:RDF></x:xmpmeta>",
    );
    let secondary = libjpeg_turbo_rs::Encoder::new(
        &[128; 16 * 16],
        16,
        16,
        libjpeg_turbo_rs::PixelFormat::Grayscale,
    )
    .quality(90)
    .xmp_data(apple_xmp.as_bytes())
    .encode()
    .unwrap();
    let limits = DecodeLimits::from_memory_budget(PhotoMemoryBudget::from_limit(1 << 30));
    let budget = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts {
        available_bytes: Some(1 << 30),
        ..Default::default()
    });
    for little in [false, true] {
        for kind in [0x000000, 0x020002, 0x050000] {
            let file = attach_mpf_secondary(&primary, &secondary, little, kind);
            assert!(jpeg_codec::plain_need(&mut Cursor::new(&file)).unwrap().is_some());
            let actual = read_photo(Cursor::new(&file), limits).unwrap();
            assert_eq!(actual.extent, expected.extent);
            assert_eq!(actual.interpretation, expected.interpretation);
            assert_eq!(rows(&actual), rows(&expected));
            let reserved = read_photo_reserved(
                Cursor::new(&file),
                limits,
                &std::sync::atomic::AtomicBool::new(false),
                &budget,
            )
            .unwrap();
            assert_eq!(reserved.source.extent, expected.extent);
            assert_eq!(reserved.source.interpretation, expected.interpretation);
        }
        for kind in [0x020001, 0x020003, 0x030000] {
            let file = attach_mpf_secondary(&primary, &secondary, little, kind);
            let error = read_photo(Cursor::new(&file), limits).unwrap_err();
            assert!(error.contains("Multiple-picture JPEG"), "{kind:#x}: {error}");
        }
    }
}

#[test]
fn profiled_rgb_gray_jpeg_rows_preserve_interpretation_and_archive_decoded_samples() {
    for space in RgbSpace::ALL {
        for channels in [SourceChannels::Rgb, SourceChannels::Gray] {
            let source = pattern(channels, space);
            for quality in [90, 100] {
                let mut bytes = Vec::new();
                write_jpeg(&mut bytes, &source, crate::photo::JpegEncodeOptions::from_memory_budget(quality, crate::photo::PhotoMemoryBudget::from_limit(1 << 30))).unwrap();
                let decoded = read_photo(Cursor::new(&bytes), DecodeLimits::from_memory_budget(PhotoMemoryBudget::from_limit(1 << 30))).unwrap();
                assert_eq!(decoded.extent, source.extent);
                assert_eq!(decoded.interpretation.channels, channels);
                assert_eq!(decoded.interpretation.depth, SampleDepth::U8);
                assert!(!decoded.interpretation.profile_assumed);
                let profile = if channels == SourceChannels::Gray {
                    crate::gray_profile(space).unwrap()
                } else {
                    source.interpretation.profile.clone()
                };
                assert_eq!(
                    profile_bytes(&decoded.interpretation.profile).unwrap(),
                    profile_bytes(&profile).unwrap()
                );
                let max = rows(&source)
                    .concat()
                    .iter()
                    .zip(rows(&decoded).concat())
                    .map(|(a, b)| a.abs_diff(b))
                    .max()
                    .unwrap();
                assert!(
                    max <= if quality == 100 { 3 } else { 8 },
                    "{channels:?} {space:?} q={quality}, max={max}"
                );
                use layer_core::{authored::{PortableId, SourceTarget}, package::{codec::{PreparedPackage, OpenOutcome}, ImmutableBacking}};
                use std::sync::{Arc, atomic::AtomicBool};
                let mut document = layer_core::Document::new(PortableId::random(), 257, 17, layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
                let SourceTarget::Paint(handle)=document.working.target.unwrap() else {unreachable!()};
                document.artwork.paint.get_mut(handle).unwrap().base=Some(layer_core::authored::PaintBase::new(Arc::new(decoded).into()));
                let cancelled=AtomicBool::new(false);
                let capture=layer_core::Editor::new(document.clone()).capture(0,Default::default()).unwrap();
                let prepared=PreparedPackage::prepare(&capture,None,&cancelled).unwrap();
                let mut archive=Vec::new(); prepared.write(&mut archive,&cancelled).unwrap();
                let chunks=archive.chunks(layer_core::package::MAX_RANGE_BYTES).map(Arc::<[u8]>::from).collect();
                let backing=ImmutableBacking::new(Arc::new(layer_core::package::transport::ChunkedBytes::new(chunks).unwrap())).unwrap();
                let OpenOutcome::Candidate {artwork,..}=layer_core::package::codec::open(backing,Default::default(),&cancelled).unwrap() else {panic!("JPEG master must reopen as editable")};
                let reopened=layer_core::Document::from_artwork(artwork).unwrap();
                let source=reopened.artwork.paint.iter().find_map(|(_,_,paint)|paint.base.as_ref()).unwrap();
                assert_eq!(source,document.artwork.paint.get(handle).unwrap().base.as_ref().unwrap());
                let reopened_capture=layer_core::Editor::new(reopened).capture(0,Default::default()).unwrap();
                let rewritten=PreparedPackage::prepare(&reopened_capture,None,&cancelled).unwrap();
                assert_eq!(rewritten.manifest(),prepared.manifest());
            }
        }
    }
}

#[test]
fn jpeg_validation_provider_failure_and_truncation_do_not_publish_fake_success() {
    let source = pattern(SourceChannels::Rgb, RgbSpace::Srgb);
    for (depth, channels, quality) in [
        (SampleDepth::U16, SourceChannels::Rgb, 90),
        (SampleDepth::U8, SourceChannels::Rgba, 90),
        (SampleDepth::U8, SourceChannels::Rgb, 0),
        (SampleDepth::U8, SourceChannels::Rgb, 101),
    ] {
        let target = SourceInterpretation {
            depth,
            channels,
            ..source.interpretation.clone()
        };
        let mut bytes = Vec::new();
        assert!(
            write_jpeg_rows(
                &mut bytes,
                source.extent,
                &target,
                &Default::default(),
                JpegEncodeOptions::from_memory_budget(quality, PhotoMemoryBudget::from_limit(1 << 30)),
                |_, _| panic!("invalid output requested pixels")
            )
            .is_err()
        );
        assert!(bytes.is_empty());
    }
    let mut bytes = Vec::new();
    super::test_support::assert_provider_failure("cancelled row provider", |provider| {
        write_jpeg_rows(
            &mut bytes, source.extent, &source.interpretation, &Default::default(),
            JpegEncodeOptions::from_memory_budget(90, PhotoMemoryBudget::from_limit(1 << 30)), provider,
        )
    });
    assert!(read_photo(Cursor::new(bytes), DecodeLimits::from_memory_budget(PhotoMemoryBudget::from_limit(1 << 30))).is_err());
    let mut bytes = Vec::new();
    write_jpeg(&mut bytes, &source, crate::photo::JpegEncodeOptions::from_memory_budget(100, crate::photo::PhotoMemoryBudget::from_limit(1 << 30))).unwrap();
    for length in [0, 1, 10, bytes.len() / 2, bytes.len() - 2] {
        assert!(read_photo(Cursor::new(&bytes[..length]), DecodeLimits::from_memory_budget(PhotoMemoryBudget::from_limit(1 << 30))).is_err());
    }
    let mut prefixed = Cursor::new([b"prefix".as_slice(), &bytes].concat());
    prefixed.set_position(6);
    assert_eq!(
        read_photo(prefixed, DecodeLimits::from_memory_budget(PhotoMemoryBudget::from_limit(1 << 30))).unwrap().extent,
        source.extent
    );
}

#[test]
fn baseline_60mp_jpeg_checks_full_image_memory_before_decoding() {
    let extent = [8192, 7324];
    let interpretation = SourceInterpretation {
        channels: SourceChannels::Rgb,
        depth: SampleDepth::U8,
        profile: ColorProfile::default(),
        profile_assumed: false,
    };
    let mut bytes = Vec::new();
    write_jpeg_rows(
        &mut bytes,
        extent,
        &interpretation,
        &Default::default(),
        JpegEncodeOptions {
            quality: 100,
            codec_bytes: 2 * 1024 * 1024 * 1024,
        },
        |_, row| {
            for p in row.as_chunks_mut::<3>().0.iter_mut() {
                p.copy_from_slice(&[40, 100, 170]);
            }
            Ok(())
        },
    )
    .unwrap();
    let error = read_photo(
        Cursor::new(&bytes),
        DecodeLimits {
            codec_bytes: 8 * 1024 * 1024,
            ..crate::photo::DecodeLimits::from_memory_budget(crate::photo::PhotoMemoryBudget::from_limit(1 << 30))
        },
    )
    .unwrap_err();
    assert!(error.contains("codec memory budget"), "{error}");
    let source = read_photo(
        Cursor::new(bytes),
        DecodeLimits {
            source_bytes: 16 * 1024 * 1024,
            codec_bytes: 512 * 1024 * 1024,
            dimension: 32768,
        },
    )
    .unwrap();
    assert_eq!(source.extent, extent);
    let mut rows = source.rows();
    let mut row = vec![0; source.row_bytes()];
    for y in [0, 1, 255, 256, extent[1] - 1] {
        rows.read(y, &mut row).unwrap();
        for p in row.as_chunks::<3>().0.iter() {
            for (a, b) in p.iter().zip([40u8, 100, 170]) {
                assert!(a.abs_diff(b) <= 2);
            }
        }
    }
}

#[test]
#[ignore = "requires independently produced CMYK and YCCK fixtures"]
fn external_cmyk_jpeg_variants_match_reference_ink_samples() {
    let dir = std::path::PathBuf::from(
        std::env::var("LAYER_TEST_JPEG_FIXTURES").expect("fixture directory"),
    );
    for name in ["cmyk", "ycck"] {
        let expected = std::fs::read(dir.join(format!("{name}.raw"))).unwrap();
        let decoded = read_photo(
            std::io::BufReader::new(std::fs::File::open(dir.join(format!("{name}.jpg"))).unwrap()),
            DecodeLimits::from_memory_budget(PhotoMemoryBudget::from_limit(1 << 30)),
        )
        .unwrap();
        assert_eq!(decoded.interpretation.channels, SourceChannels::Cmyk);
        let actual = rows(&decoded).concat();
        assert_eq!(actual.len(), expected.len());
        assert!(
            actual
                .iter()
                .zip(&expected)
                .all(|(a, b)| a.abs_diff(*b) <= 1),
            "{name}: ink values changed"
        );
        let mut output = Vec::new();
        write_jpeg(&mut output, &decoded, crate::photo::JpegEncodeOptions::from_memory_budget(100, crate::photo::PhotoMemoryBudget::from_limit(1 << 30))).unwrap();
        std::fs::write(dir.join(format!("capy-{name}.jpg")), &output).unwrap();
        let restored = read_photo(Cursor::new(output), DecodeLimits::from_memory_budget(PhotoMemoryBudget::from_limit(1 << 30))).unwrap();
        assert_eq!(
            restored.interpretation.profile,
            decoded.interpretation.profile
        );
        assert_eq!(restored.extent, decoded.extent);
    }
}

#[test]
#[ignore = "requires Pillow progressive and EXIF-oriented JPEG fixtures"]
fn external_progressive_and_oriented_jpeg_match_reference_samples_and_budget() {
    let dir = std::path::PathBuf::from(
        std::env::var("LAYER_TEST_JPEG_FIXTURES").expect("fixture directory"),
    );
    for (name, extent, channels, assumed) in [
        ("progressive", [513, 259], SourceChannels::Rgb, false),
        ("progressive-gray", [513, 259], SourceChannels::Gray, true),
        ("oriented", [259, 513], SourceChannels::Rgb, false),
    ] {
        let bytes = std::fs::read(dir.join(format!("{name}.jpg"))).unwrap();
        let decoded = read_photo(Cursor::new(&bytes), DecodeLimits::from_memory_budget(PhotoMemoryBudget::from_limit(1 << 30))).unwrap();
        assert_eq!(decoded.extent, extent);
        assert_eq!(decoded.interpretation.channels, channels);
        assert_eq!(decoded.interpretation.profile_assumed, assumed);
        let expected = std::fs::read(dir.join(format!("{name}.raw"))).unwrap();
        assert_eq!(expected.len(), decoded.row_bytes() * extent[1] as usize);
        let maximum = rows(&decoded)
            .concat()
            .iter()
            .zip(&expected)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        assert!(maximum <= 1, "{name}: maximum code difference {maximum}");
        let error = read_photo(
            Cursor::new(&bytes),
            DecodeLimits {
                codec_bytes: 1024,
                ..crate::photo::DecodeLimits::from_memory_budget(crate::photo::PhotoMemoryBudget::from_limit(1 << 30))
            },
        )
        .unwrap_err();
        assert!(error.contains("codec memory budget"), "{name}: {error}");
    }
    let file =
        || std::io::BufReader::new(std::fs::File::open(dir.join("progressive-60mp.jpg")).unwrap());
    let error = read_photo(
        file(),
        DecodeLimits {
            codec_bytes: 512 * 1024 * 1024,
            ..crate::photo::DecodeLimits::from_memory_budget(crate::photo::PhotoMemoryBudget::from_limit(1 << 30))
        },
    )
    .unwrap_err();
    assert!(error.contains("codec memory budget"), "{error}");
    let source = read_photo(
        file(),
        DecodeLimits {
            source_bytes: 16 * 1024 * 1024,
            codec_bytes: 768 * 1024 * 1024,
            ..crate::photo::DecodeLimits::from_memory_budget(crate::photo::PhotoMemoryBudget::from_limit(1 << 30))
        },
    )
    .unwrap();
    assert_eq!(source.extent, [8192, 7324]);
    let mut rows = source.rows();
    let mut row = vec![0; source.row_bytes()];
    for y in [0, 255, 256, 7323] {
        rows.read(y, &mut row).unwrap();
        assert!(row.as_chunks::<3>().0.iter().all(|p| {
            p.iter()
                .zip([40u8, 100, 170])
                .all(|(a, b)| a.abs_diff(b) <= 2)
        }));
    }
}

#[test]
fn export_budget_rejects_before_requesting_rows_or_writing_output() {
    let source = pattern(SourceChannels::Rgb, RgbSpace::Srgb);
    let options =
        JpegEncodeOptions::from_memory_budget(100, PhotoMemoryBudget::from_limit(1024));
    let mut output = Vec::new();
    let error = write_jpeg_rows(
        &mut output,
        source.extent,
        &source.interpretation,
        &Default::default(),
        options,
        |_, _| panic!("over-budget export requested pixels"),
    )
    .unwrap_err();
    assert!(error.contains("codec memory budget"));
    assert!(output.is_empty());
    jpeg_codec::admit([8, 8], 3, 0, 3 * 1024 * 1024).unwrap();
    assert!(
        jpeg_codec::admit([8, 8], 3, 512 * 1024, 3 * 1024 * 1024)
            .unwrap_err()
            .contains("codec memory budget")
    );
}

fn encoded_jpeg(extent: [u32; 2], settings: impl FnOnce(libjpeg_turbo_rs::Encoder<'_>) -> libjpeg_turbo_rs::Encoder<'_>) -> Vec<u8> {
    let pixels: Vec<u8> = (0..extent[1])
        .flat_map(|y| (0..extent[0]).flat_map(move |x| [(x / 8) as u8, (y / 8) as u8, ((x * 7) ^ (y * 5)) as u8]))
        .collect();
    let encoder = libjpeg_turbo_rs::Encoder::new(&pixels, extent[0] as usize, extent[1] as usize, libjpeg_turbo_rs::PixelFormat::Rgb).quality(90);
    settings(encoder).encode().unwrap()
}

fn working_set(bytes: &[u8]) -> DecodeLimits {
    let need = jpeg_codec::plain_need(&mut Cursor::new(bytes)).unwrap().unwrap();
    DecodeLimits { source_bytes: need, codec_bytes: need, dimension: JPEG_MAX_DIMENSION }
}

#[test]
fn every_jpeg_layout_opens_and_previews_in_the_memory_it_asks_for() {
    use libjpeg_turbo_rs::Subsampling::{S420, S422, S444};
    const SIDEWAYS: &[u8] = b"II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
    let extent = [1100, 700];
    for bytes in [
        encoded_jpeg(extent, |encoder| encoder.subsampling(S420)),
        encoded_jpeg(extent, |encoder| encoder.subsampling(S422)),
        encoded_jpeg(extent, |encoder| encoder.subsampling(S444)),
        encoded_jpeg(extent, |encoder| encoder.subsampling(S420).exif_data(SIDEWAYS)),
        encoded_jpeg(extent, |encoder| encoder.subsampling(S420).progressive(true)),
        encoded_jpeg(extent, |encoder| encoder.grayscale_from_color(true)),
    ] {
        let limits = working_set(&bytes);
        read_photo(Cursor::new(&bytes), limits).unwrap();
        for bound in [128, 512, 1024] {
            read_photo_preview(Cursor::new(&bytes), limits, bound, &Default::default()).unwrap();
        }
    }
}

#[test]
fn row_decoding_gives_the_samples_of_a_whole_decode() {
    use libjpeg_turbo_rs::Subsampling::{S420, S444};
    for extent in [[1, 1], [5, 3], [17, 33], [519, 259]] {
        for subsampling in [S420, S444] {
            let bytes = encoded_jpeg(extent, |encoder| encoder.subsampling(subsampling));
            assert!(jpeg_codec::decodes_in_rows(&bytes));
            let source = read_photo(Cursor::new(&bytes), working_set(&bytes)).unwrap();
            assert_eq!(rows(&source).concat(), libjpeg_turbo_rs::decompress(&bytes).unwrap().data, "{extent:?} {subsampling:?}");
        }
    }
}

#[test]
fn a_large_baseline_jpeg_opens_without_room_for_two_copies_of_its_pixels() {
    let extent = [2048, 2048];
    let bytes = encoded_jpeg(extent, |encoder| encoder.subsampling(libjpeg_turbo_rs::Subsampling::S420));
    let pixels = extent[0] as usize * extent[1] as usize * 3;
    let headroom = bytes.len() + pixels * 4 / 3;
    let source = read_photo(
        Cursor::new(&bytes),
        DecodeLimits::from_memory_budget(PhotoMemoryBudget::from_limit(headroom as u64)),
    )
    .unwrap();
    assert_eq!(source.extent, extent);
}

#[test]
fn a_jpeg_beyond_the_headroom_is_refused_before_decoding() {
    let bytes = encoded_jpeg([2048, 2048], |encoder| encoder.subsampling(libjpeg_turbo_rs::Subsampling::S420));
    let budget = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts {
        total_bytes: Some(4 << 30), available_bytes: Some(2 << 30), ..Default::default()
    });
    let limits = DecodeLimits::from_memory_budget(PhotoMemoryBudget::from_limit(12 << 20));
    let error = admit_decode(&mut Cursor::new(&bytes), limits, &budget).err().unwrap();
    assert!(error.contains("codec memory budget"), "{error}");
}

#[test]
fn untagged_and_empty_icc_cmyk_jpeg_open_with_default_profile_while_invalid_stay_refused() {
    let limits = DecodeLimits::from_memory_budget(PhotoMemoryBudget::from_limit(1 << 30));
    let inverted_ink = [255u8 - 20, 255 - 180, 255 - 160, 255 - 10].repeat(16);
    let untagged = libjpeg_turbo_rs::Encoder::new(&inverted_ink, 4, 4, libjpeg_turbo_rs::PixelFormat::Cmyk)
        .quality(100)
        .encode()
        .unwrap();

    let with_icc = |payload: &[u8]| {
        let mut marker = Vec::new();
        marker.extend_from_slice(&[0xff, 0xe2]);
        let seg_len = (2 + 12 + 2 + payload.len()) as u16;
        marker.extend_from_slice(&seg_len.to_be_bytes());
        marker.extend_from_slice(b"ICC_PROFILE\0");
        marker.extend_from_slice(&[1, 1]);
        marker.extend_from_slice(payload);
        [&untagged[..2], &marker, &untagged[2..]].concat()
    };

    for bytes in [untagged.clone(), with_icc(&[])] {
        let source = read_photo(Cursor::new(&bytes), limits).unwrap();
        assert_eq!(source.interpretation.channels, SourceChannels::Cmyk);
        assert_eq!(source.interpretation.depth, SampleDepth::U8);
        assert_eq!(source.interpretation.profile, crate::default_cmyk_profile());
        assert!(source.interpretation.profile_assumed);
        let first = &rows(&source)[0][..4];
        for (actual, expected) in first.iter().zip([20u8, 180, 160, 10]) {
            assert!(actual.abs_diff(expected) <= 4, "{first:?}");
        }
    }

    assert!(read_photo(Cursor::new(with_icc(b"not an icc")), limits).is_err());
    let srgb_icc = crate::profile_bytes(&ColorProfile::Builtin(RgbSpace::Srgb)).unwrap();
    assert!(read_photo(Cursor::new(with_icc(&srgb_icc)), limits).is_err());
}

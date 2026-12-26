//! The supported interchange subset is deliberate; unsupported layouts fail
//! before pixel adoption instead of being partially decoded as another image.
use super::test_support::rows;
use super::*;
use std::io::Cursor;
use tiff::{
    encoder::{Compression, TiffEncoder, colortype},
    tags::Tag,
};

#[test]
fn classic_and_big_tiff_interleaved_strips_decode_all_lossless_codec_variants() {
    let values: Vec<u16> = (0..33 * 17 * 3).map(|i| (i * 137) as u16).collect();
    let profile = profile_bytes(&ColorProfile::Builtin(RgbSpace::AdobeRgb)).unwrap();
    for big in [false, true] {
        for compression in [
            Compression::Uncompressed,
            Compression::Lzw,
            Compression::Deflate(Default::default()),
            Compression::Packbits,
        ] {
            let mut file = Cursor::new(Vec::new());
            macro_rules! encode {
                ($encoder:expr) => {{
                    let mut encoder = $encoder.unwrap().with_compression(compression);
                    let mut image = encoder.new_image::<colortype::RGB16>(33, 17).unwrap();
                    image
                        .encoder()
                        .write_tag(Tag::IccProfile, profile.as_slice())
                        .unwrap();
                    image.rows_per_strip(3).unwrap();
                    // The pinned encoder enables compression in write_data;
                    // direct write_strip only writes raw data despite the tag.
                    image.write_data(&values).unwrap();
                }};
            }
            if big {
                encode!(TiffEncoder::new_big(&mut file));
            } else {
                encode!(TiffEncoder::new(&mut file));
            }
            let name = match compression {
                Compression::Uncompressed => "raw",
                Compression::Lzw => "lzw",
                Compression::Deflate(_) => "zip",
                Compression::Packbits => "packbits",
            };
            let source = read_photo(Cursor::new(file.into_inner()), crate::photo::DecodeLimits::from_memory_budget(crate::photo::PhotoMemoryBudget::from_limit(1 << 30)))
                .unwrap_or_else(|e| panic!("big={big} codec={name}: {e}"));
            assert_eq!(source.extent, [33, 17]);
            assert_eq!(source.interpretation.depth, SampleDepth::U16);
            assert_eq!(
                source.interpretation.profile,
                ColorProfile::Icc(profile.clone().into())
            );
            let decoded: Vec<_> = rows(&source)
                .concat()
                .as_chunks::<2>().0.iter()
                .map(|v| u16::from_le_bytes(*v))
                .collect();
            assert_eq!(decoded, values);
        }
    }
}

#[test]
fn jpeg_compressed_gray_alpha_is_refused_instead_of_misdecoded() {
    let bytes = include_bytes!("../../tests/fixtures/tiff/jpeg-gray-alpha.tif");
    assert!(read_photo(Cursor::new(bytes.as_slice()), crate::photo::DecodeLimits::from_memory_budget(crate::photo::PhotoMemoryBudget::from_limit(1 << 30))).is_err());
}

#[test]
fn unsupported_tiff_layouts_and_classic_output_overflow_fail_explicitly() {
    // Minimal valid planar RGB TIFF: three four-byte planes, each in one strip.
    let mut planar = b"II*\0\x08\0\0\0".to_vec();
    planar.extend_from_slice(&10u16.to_le_bytes());
    for (tag, ty, count, value) in [
        (256u16, 4u16, 1u32, 2u32),
        (257, 4, 1, 2),
        (258, 3, 3, 134),
        (259, 3, 1, 1),
        (262, 3, 1, 2),
        (273, 4, 3, 140),
        (277, 3, 1, 3),
        (278, 4, 1, 2),
        (279, 4, 3, 152),
        (284, 3, 1, 2),
    ] {
        planar.extend_from_slice(&tag.to_le_bytes());
        planar.extend_from_slice(&ty.to_le_bytes());
        planar.extend_from_slice(&count.to_le_bytes());
        planar.extend_from_slice(&value.to_le_bytes());
    }
    planar.extend_from_slice(&0u32.to_le_bytes());
    for v in [8u16; 3] {
        planar.extend_from_slice(&v.to_le_bytes());
    }
    for v in [164u32, 168, 172, 4, 4, 4] {
        planar.extend_from_slice(&v.to_le_bytes());
    }
    planar.extend_from_slice(&[127; 12]);
    assert!(
        read_photo(Cursor::new(planar), crate::photo::DecodeLimits::from_memory_budget(crate::photo::PhotoMemoryBudget::from_limit(1 << 30)))
            .unwrap_err()
            .contains("Planar TIFF")
    );
    for (samples, extra) in [(5u16, &[1u16][..]), (5, &[2]), (6, &[1, 0]), (6, &[2, 0])] {
        let bytes = build_extra_samples_tiff(
            false,
            false,
            2,
            2,
            8,
            5,
            samples,
            Some(extra),
            false,
            false,
            None,
            &vec![100u8; 4 * usize::from(samples)],
        );
        let error = read_photo(
            Cursor::new(bytes),
            crate::photo::DecodeLimits::from_memory_budget(
                crate::photo::PhotoMemoryBudget::from_limit(1 << 30),
            ),
        )
        .unwrap_err();
        assert!(error.contains("CMYK TIFF with transparency"), "samples={samples} extra={extra:?}: {error}");
    }
    let mut file = Cursor::new(Vec::new());
    {
        let mut encoder = TiffEncoder::new(&mut file).unwrap();
        for _ in 0..2 {
            encoder
                .write_image::<colortype::RGB8>(2, 2, &[100; 12])
                .unwrap();
        }
    }
    assert!(
        read_photo(Cursor::new(file.into_inner()), crate::photo::DecodeLimits::from_memory_budget(crate::photo::PhotoMemoryBudget::from_limit(1 << 30)))
            .unwrap_err()
            .contains("Multi-page TIFF")
    );
    let mut file = Cursor::new(Vec::new());
    TiffEncoder::new(&mut file)
        .unwrap()
        .write_image::<colortype::RGB32Float>(2, 2, &[2.; 12])
        .unwrap();
    assert!(
        read_photo(Cursor::new(file.into_inner()), crate::photo::DecodeLimits::from_memory_budget(crate::photo::PhotoMemoryBudget::from_limit(1 << 30)))
            .unwrap_err()
            .contains("unsigned integer")
    );
    let interpretation = SourceInterpretation {
        channels: SourceChannels::Rgba,
        depth: SampleDepth::U16,
        profile: Default::default(),
        profile_assumed: false,
    };
    let mut output = Cursor::new(Vec::new());
    let error = write_tiff_rows(
        &mut output,
        [32768, 32768],
        &interpretation,
        &Default::default(),
        |_, _| panic!("overflow requested pixels"),
    )
    .unwrap_err();
    assert!(error.contains("4 GiB"));
    assert!(output.into_inner().is_empty());
}

struct TiffBuilder {
    big: bool,
    be: bool,
    buf: Vec<u8>,
}

impl TiffBuilder {
    fn new(big: bool, be: bool) -> Self {
        let buf = match (big, be) {
            (false, false) => b"II*\x00\x00\x00\x00\x00".to_vec(),
            (false, true) => b"MM\x00*\x00\x00\x00\x00".to_vec(),
            (true, false) => b"II+\x00\x08\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00".to_vec(),
            (true, true) => b"MM\x00+\x00\x08\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00".to_vec(),
        };
        Self { big, be, buf }
    }

    fn u16_bytes(&self, v: u16) -> [u8; 2] { if self.be { v.to_be_bytes() } else { v.to_le_bytes() } }
    fn u32_bytes(&self, v: u32) -> [u8; 4] { if self.be { v.to_be_bytes() } else { v.to_le_bytes() } }
    fn u64_bytes(&self, v: u64) -> [u8; 8] { if self.be { v.to_be_bytes() } else { v.to_le_bytes() } }

    fn inline_u16(&self, v: u16) -> [u8; 8] {
        let mut out = [0u8; 8];
        out[..2].copy_from_slice(&self.u16_bytes(v));
        out
    }

    fn inline_u16_pair(&self, a: u16, b: u16) -> [u8; 8] {
        let mut out = [0u8; 8];
        out[..2].copy_from_slice(&self.u16_bytes(a));
        out[2..4].copy_from_slice(&self.u16_bytes(b));
        out
    }

    fn inline_u32(&self, v: u32) -> [u8; 8] {
        let mut out = [0u8; 8];
        out[..4].copy_from_slice(&self.u32_bytes(v));
        out
    }

    fn inline_offset(&self, v: u64) -> [u8; 8] {
        let mut out = [0u8; 8];
        if self.big {
            out.copy_from_slice(&self.u64_bytes(v));
        } else {
            out[..4].copy_from_slice(&self.u32_bytes(v as u32));
        }
        out
    }

    fn inline_bytes4(&self, b: [u8; 4]) -> [u8; 8] {
        let mut out = [0u8; 8];
        out[..4].copy_from_slice(&b);
        out
    }

    fn patch_first_ifd(&mut self, offset: u64) {
        if self.big {
            let b = self.u64_bytes(offset);
            self.buf[8..16].copy_from_slice(&b);
        } else {
            let b = self.u32_bytes(offset as u32);
            self.buf[4..8].copy_from_slice(&b);
        }
    }

    fn push_data(&mut self, bytes: &[u8]) -> u64 {
        let offset = self.buf.len() as u64;
        self.buf.extend_from_slice(bytes);
        offset
    }

    fn push_offsets(&mut self, offsets: &[u64]) -> u64 {
        let pos = self.buf.len() as u64;
        for &offset in offsets {
            if self.big {
                self.buf.extend_from_slice(&self.u64_bytes(offset));
            } else {
                self.buf.extend_from_slice(&self.u32_bytes(offset as u32));
            }
        }
        pos
    }

    fn push_ifd(&mut self, entries: &[(u16, u16, u64, [u8; 8])], next: u64) -> u64 {
        let offset = self.buf.len() as u64;
        if self.big {
            self.buf.extend_from_slice(&self.u64_bytes(entries.len() as u64));
        } else {
            self.buf.extend_from_slice(&self.u16_bytes(entries.len() as u16));
        }
        for &(tag, ty, count, val) in entries {
            self.buf.extend_from_slice(&self.u16_bytes(tag));
            self.buf.extend_from_slice(&self.u16_bytes(ty));
            if self.big {
                self.buf.extend_from_slice(&self.u64_bytes(count));
                self.buf.extend_from_slice(&val);
            } else {
                self.buf.extend_from_slice(&self.u32_bytes(count as u32));
                self.buf.extend_from_slice(&val[..4]);
            }
        }
        if self.big {
            self.buf.extend_from_slice(&self.u64_bytes(next));
        } else {
            self.buf.extend_from_slice(&self.u32_bytes(next as u32));
        }
        offset
    }

    fn gray4x2_entries(&self, strip: u64, reduced: bool) -> Vec<(u16, u16, u64, [u8; 8])> {
        let mut entries = Vec::with_capacity(9);
        if reduced {
            entries.push((254, 4, 1, self.inline_offset(1)));
        }
        entries.extend([
            (256, 4, 1, self.inline_offset(4)),
            (257, 4, 1, self.inline_offset(2)),
            (258, 3, 1, self.inline_u16(8)),
            (259, 3, 1, self.inline_u16(1)),
            (262, 3, 1, self.inline_u16(1)),
            (273, 4, 1, self.inline_offset(strip)),
            (278, 4, 1, self.inline_offset(2)),
            (279, 4, 1, self.inline_offset(8)),
        ]);
        entries
    }

    fn subifd_entry(&mut self, children: &[u64]) -> (u16, u16, u64, [u8; 8]) {
        let ty = if self.big { 18 } else { 13 };
        let val = if children.len() == 1 {
            self.inline_offset(children[0])
        } else {
            let table = self.push_offsets(children);
            self.inline_offset(table)
        };
        (0x014A, ty, children.len() as u64, val)
    }

    fn into_vec(self) -> Vec<u8> { self.buf }
}

fn gray_root_with_children(
    big: bool,
    be: bool,
    build: impl FnOnce(&mut TiffBuilder) -> Vec<u64>,
) -> Vec<u8> {
    let mut t = TiffBuilder::new(big, be);
    let strip = t.push_data(&[90u8; 8]);
    let children = build(&mut t);
    let mut entries = t.gray4x2_entries(strip, true);
    if !children.is_empty() {
        entries.push(t.subifd_entry(&children));
    }
    entries.sort_by_key(|e| e.0);
    let root = t.push_ifd(&entries, 0);
    t.patch_first_ifd(root);
    t.into_vec()
}

fn cfa_ifd(t: &mut TiffBuilder, photometric: u16, next: u64) -> u64 {
    let entry = (262, 3, 1, t.inline_u16(photometric));
    t.push_ifd(&[entry], next)
}

fn build_subifd_array_boundary(count: usize) -> Vec<u8> {
    gray_root_with_children(false, false, |t| {
        (0..count)
            .map(|i| cfa_ifd(t, if i + 1 == count { 32803 } else { 1 }, 0))
            .collect()
    })
}

fn build_nested_subifd_boundary(depth: usize) -> Vec<u8> {
    gray_root_with_children(false, false, |t| {
        let mut cur = cfa_ifd(t, 32803, 0);
        for _ in 1..depth {
            let link = t.subifd_entry(&[cur]);
            cur = t.push_ifd(&[link], 0);
        }
        vec![cur]
    })
}

fn build_subifd_chain_boundary(total_dirs: usize) -> Vec<u8> {
    gray_root_with_children(false, false, |t| {
        let mut next = cfa_ifd(t, 32803, 0);
        for _ in 2..total_dirs {
            let entry = (262, 3, 1, t.inline_u16(1));
            next = t.push_ifd(&[entry], next);
        }
        vec![next]
    })
}

fn build_bigtiff_walk_budget_boundary(children: usize) -> Vec<u8> {
    let mut t = TiffBuilder::new(true, false);
    let strip = t.push_data(&[90u8; 8]);
    let root_entries_len = 10u64;
    let root_offset = t.buf.len() as u64;
    let first_child_offset = root_offset + 8 + root_entries_len * 20 + 8;
    let mut entries = t.gray4x2_entries(strip, true);
    entries.push(t.subifd_entry(&[first_child_offset]));
    entries.sort_by_key(|e| e.0);
    assert_eq!(entries.len() as u64, root_entries_len);
    let root = t.push_ifd(&entries, 0);
    assert_eq!(root, root_offset);
    t.patch_first_ifd(root);
    let child_size = 8u64 + 1024 * 20 + 8;
    for i in 0..children {
        let next = if i + 1 < children { first_child_offset + (i as u64 + 1) * child_size } else { 0 };
        let mut child = vec![(262u16, 3u16, 1u64, t.inline_u16(if i + 1 == children { 32803 } else { 1 }))];
        for k in 1..1024u16 {
            child.push((0x9000 + k, 4, 1, t.inline_offset(0)));
        }
        let actual = t.push_ifd(&child, next);
        assert_eq!(actual, first_child_offset + i as u64 * child_size);
    }
    t.into_vec()
}

fn build_entry_limit_boundary(total_entries: usize) -> Vec<u8> {
    let mut t = TiffBuilder::new(false, false);
    let strip = t.push_data(&[90u8; 8]);
    let mut entries = t.gray4x2_entries(strip, true);
    entries.push((0xC612, 1, 4, t.inline_bytes4([1, 4, 0, 0])));
    let mut tag = 0x8000u16;
    while entries.len() < total_entries {
        if tag != 0xC612 {
            entries.push((tag, 4, 1, t.inline_offset(0)));
        }
        tag = tag.wrapping_add(1);
    }
    entries.sort_by_key(|e| e.0);
    let root = t.push_ifd(&entries, 0);
    t.patch_first_ifd(root);
    t.into_vec()
}

fn build_srw_image(be: bool) -> Vec<u8> {
    gray_root_with_children(false, be, |t| {
        let raw_strip = t.push_data(&[0u8; 16]);
        let entries = [
            (256u16, 4u16, 1u64, t.inline_offset(4)),
            (257, 4, 1, t.inline_offset(2)),
            (258, 3, 1, t.inline_u16(12)),
            (273, 4, 1, t.inline_offset(raw_strip)),
            (279, 4, 1, t.inline_offset(16)),
            (33421, 3, 2, t.inline_u16_pair(2, 2)),
            (33422, 1, 4, t.inline_bytes4([0, 1, 1, 2])),
        ];
        vec![t.push_ifd(&entries, 0)]
    })
}

fn build_rendered_rgb_with_cfa_metadata() -> Vec<u8> {
    let mut t = TiffBuilder::new(false, false);
    let bps = t.push_data(&[8, 0, 8, 0, 8, 0]);
    let strip = t.push_data(&[42u8; 4 * 2 * 3]);
    let entries = [
        (256u16, 4u16, 1u64, t.inline_offset(4)),
        (257, 4, 1, t.inline_offset(2)),
        (258, 3, 3, t.inline_offset(bps)),
        (259, 3, 1, t.inline_u16(1)),
        (262, 3, 1, t.inline_u16(2)),
        (273, 4, 1, t.inline_offset(strip)),
        (277, 3, 1, t.inline_u16(3)),
        (278, 4, 1, t.inline_offset(2)),
        (279, 4, 1, t.inline_offset(24)),
        (33421, 3, 2, t.inline_u16_pair(2, 2)),
        (33422, 1, 4, t.inline_bytes4([0, 1, 1, 2])),
    ];
    let root = t.push_ifd(&entries, 0);
    t.patch_first_ifd(root);
    t.into_vec()
}

fn build_cr2_chain() -> Vec<u8> {
    let mut t = TiffBuilder::new(false, false);
    let strip = t.push_data(&[90u8; 8]);
    let slices = t.push_data(&[1, 0, 2, 0, 2, 0]);
    let ifd3_entries = [
        (259u16, 3u16, 1u64, t.inline_u16(6)),
        (273, 4, 1, t.inline_offset(strip)),
        (279, 4, 1, t.inline_offset(8)),
        (0xC5D8, 4, 1, t.inline_offset(1)),
        (0xC5E0, 4, 1, t.inline_offset(1)),
        (0xC640, 3, 3, t.inline_offset(slices)),
    ];
    let ifd3 = t.push_ifd(&ifd3_entries, 0);
    let ifd2_entries = t.gray4x2_entries(strip, true);
    let ifd2 = t.push_ifd(&ifd2_entries, ifd3);
    let ifd1 = t.push_ifd(&[(0x0201, 4, 1, t.inline_offset(strip))], ifd2);
    let ifd0_entries = t.gray4x2_entries(strip, false);
    let ifd0 = t.push_ifd(&ifd0_entries, ifd1);
    t.patch_first_ifd(ifd0);
    t.into_vec()
}

fn build_plain_multipage_tiff(pages: usize) -> Vec<u8> {
    let mut t = TiffBuilder::new(false, false);
    let strip = t.push_data(&[90u8; 8]);
    let mut next = 0u64;
    for _ in 0..pages {
        let entries = t.gray4x2_entries(strip, false);
        next = t.push_ifd(&entries, next);
    }
    t.patch_first_ifd(next);
    t.into_vec()
}

fn build_duplicate_subifd_storm() -> Vec<u8> {
    let mut t = TiffBuilder::new(false, false);
    let strip = t.push_data(&[90u8; 8]);
    let target = cfa_ifd(&mut t, 1, 0);
    let table = t.push_offsets(&[target, target]);
    let mut next = 0u64;
    for i in 0..64 {
        let mut entries = if i == 63 { t.gray4x2_entries(strip, true) } else { Vec::new() };
        while entries.len() < 1024 {
            entries.push((0x014A, 13, 2, t.inline_offset(table)));
        }
        next = t.push_ifd(&entries, next);
    }
    t.patch_first_ifd(next);
    t.into_vec()
}

struct CountingReader<R> {
    inner: R,
    reads: usize,
    seeks: usize,
    bytes: usize,
    max_chunk: Option<usize>,
    fail_on_offset: Option<u64>,
    cancel_on_read: Option<(usize, std::sync::Arc<std::sync::atomic::AtomicBool>)>,
}

impl<R: std::io::Read + std::io::Seek> std::io::Read for CountingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.reads += 1;
        if let Some((at, flag)) = &self.cancel_on_read
            && self.reads == *at
        {
            flag.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        let len = self.max_chunk.map_or(buf.len(), |limit| buf.len().min(limit));
        if let Some(fail_at) = self.fail_on_offset {
            let pos = self.inner.stream_position()?;
            if pos <= fail_at && fail_at < pos + len as u64 {
                return Err(std::io::Error::other("injected read failure"));
            }
        }
        let n = self.inner.read(&mut buf[..len])?;
        self.bytes += n;
        Ok(n)
    }
}

impl<R: std::io::Seek> std::io::Seek for CountingReader<R> {
    fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
        self.seeks += 1;
        self.inner.seek(pos)
    }
}

#[test]
fn dng_and_camera_raw_tiffs_are_refused_before_generic_tiff_decode() {
    let limits = crate::photo::DecodeLimits::from_memory_budget(
        crate::photo::PhotoMemoryBudget::from_limit(1 << 30),
    );
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let assert_both_raw = |label: &str, bytes: &[u8]| {
        assert_eq!(read_photo(Cursor::new(bytes), limits).unwrap_err(), CAMERA_RAW_UNSUPPORTED, "{label}: read_photo");
        assert_eq!(read_photo_preview(Cursor::new(bytes), limits, 512, &cancel).unwrap_err(), CAMERA_RAW_UNSUPPORTED, "{label}: read_photo_preview");
    };
    let assert_both_inconclusive = |label: &str, bytes: &[u8]| {
        assert_eq!(
            read_photo(Cursor::new(bytes), limits).err().as_deref(),
            Some(TIFF_STRUCTURE_UNVERIFIED),
            "{label}: read_photo"
        );
        assert_eq!(
            read_photo_preview(Cursor::new(bytes), limits, 512, &cancel).err().as_deref(),
            Some(TIFF_STRUCTURE_UNVERIFIED),
            "{label}: read_photo_preview"
        );
    };

    let dng_version_only = {
        let mut t = TiffBuilder::new(false, false);
        let strip = t.push_data(&[90u8; 8]);
        let mut entries = t.gray4x2_entries(strip, true);
        entries.push((0xC612, 1, 4, t.inline_bytes4([1, 4, 0, 0])));
        let root = t.push_ifd(&entries, 0);
        t.patch_first_ifd(root);
        t.into_vec()
    };

    for (label, bytes) in [
        ("dng-version-only", dng_version_only),
        ("le-cfa-subifd", gray_root_with_children(false, false, |t| vec![cfa_ifd(t, 32803, 0)])),
        ("be-linear-raw-subifd", gray_root_with_children(false, true, |t| vec![cfa_ifd(t, 34892, 0)])),
        ("le-bigtiff-cfa-subifd", gray_root_with_children(true, false, |t| vec![cfa_ifd(t, 32803, 0)])),
        ("be-bigtiff-cfa-subifd", gray_root_with_children(true, true, |t| vec![cfa_ifd(t, 32803, 0)])),
        ("le-srw-no-photometric", build_srw_image(false)),
        ("be-srw-no-photometric", build_srw_image(true)),
        ("cr2-chain", build_cr2_chain()),
        ("cr3-ftyp", b"\x00\x00\x00\x18ftypcrx \x00\x00\x00\x01".to_vec()),
        ("raf-magic", b"FUJIFILMCCD-RAW 0201".to_vec()),
        ("orf-iiro", b"IIRO\x08\x00\x00\x00\x00\x00\x00\x00".to_vec()),
        ("orf-mmor", b"MMOR\x00\x00\x00\x08\x00\x00\x00\x00".to_vec()),
        ("rw2-magic", b"II\x55\x00\x08\x00\x00\x00\x00\x00\x00\x00".to_vec()),
        ("mrw-magic", b"\x00MRM\x00\x00\x00\x00".to_vec()),
        ("x3f-magic", b"FOVb\x00\x00\x00\x00".to_vec()),
        ("crw-magic", b"II\x1a\x00\x00\x00HEAPCCDR".to_vec()),
    ] {
        assert_both_raw(label, &bytes);
    }
    assert!(has_camera_raw_signature(b"MMOR\x00\x00\x00\x08"));

    assert_both_raw("subifd-32", &build_subifd_array_boundary(32));
    assert_both_inconclusive("subifd-33", &build_subifd_array_boundary(33));
    assert_both_raw("depth-4", &build_nested_subifd_boundary(4));
    assert_both_inconclusive("depth-5", &build_nested_subifd_boundary(5));
    assert_both_raw("chain-64", &build_subifd_chain_boundary(64));
    assert_both_inconclusive("chain-65", &build_subifd_chain_boundary(65));
    let big51 = build_bigtiff_walk_budget_boundary(51);
    assert_both_raw("bigtiff-51-children", &big51);
    assert_both_inconclusive("bigtiff-52-children", &build_bigtiff_walk_budget_boundary(52));
    assert_both_raw("entries-1024", &build_entry_limit_boundary(1024));
    assert_both_inconclusive("entries-1025", &build_entry_limit_boundary(1025));

    for preview in [false, true] {
        let mut big51_reader = std::io::BufReader::new(CountingReader {
            inner: Cursor::new(&big51),
            reads: 0,
            seeks: 0,
            bytes: 0,
            max_chunk: None,
            fail_on_offset: None,
            cancel_on_read: None,
        });
        let err = if preview {
            read_photo_preview(&mut big51_reader, limits, 512, &cancel).err()
        } else {
            read_photo(&mut big51_reader, limits).err()
        };
        assert_eq!(err.as_deref(), Some(CAMERA_RAW_UNSUPPORTED), "big51 preview={preview}");
        let big51_bytes = big51_reader.into_inner().bytes;
        assert!(big51_bytes <= (1 << 20) + 16_384, "bigtiff-51 preview={preview} transferred too many bytes: {big51_bytes}");
    }

    let (single_child_cfa, child_offset) = {
        let mut t = TiffBuilder::new(false, false);
        let strip = t.push_data(&[90u8; 8]);
        let mut entries = t.gray4x2_entries(strip, true);
        let child_pos = t.buf.len() as u64 + 16_384;
        entries.push(t.subifd_entry(&[child_pos]));
        entries.sort_by_key(|e| e.0);
        let root = t.push_ifd(&entries, 0);
        t.patch_first_ifd(root);
        t.buf.resize(child_pos as usize, 0);
        assert_eq!(cfa_ifd(&mut t, 32803, 0), child_pos);
        (t.into_vec(), child_pos)
    };
    for preview in [false, true] {
        let reader = CountingReader {
            inner: Cursor::new(&single_child_cfa),
            reads: 0,
            seeks: 0,
            bytes: 0,
            max_chunk: None,
            fail_on_offset: Some(child_offset),
            cancel_on_read: None,
        };
        let err = if preview {
            read_photo_preview(std::io::BufReader::new(reader), limits, 512, &cancel).err()
        } else {
            read_photo(std::io::BufReader::new(reader), limits).err()
        }
        .unwrap_or_else(|| panic!("io error on child preview={preview} must not open 4x2"));
        assert!(err.contains("injected read failure"), "preview={preview}: {err}");
    }

    for pages in [2, 70] {
        let multi = build_plain_multipage_tiff(pages);
        assert!(read_photo(Cursor::new(&multi), limits).unwrap_err().contains("Multi-page TIFF"), "pages={pages}");
        assert!(read_photo_preview(Cursor::new(&multi), limits, 512, &cancel).unwrap_err().contains("Multi-page TIFF"), "pages={pages}");
    }

    let rendered_rgb_cfa = build_rendered_rgb_with_cfa_metadata();
    assert_eq!(read_photo(Cursor::new(&rendered_rgb_cfa), limits).unwrap().extent, [4, 2]);
    assert_eq!(read_photo_preview(Cursor::new(&rendered_rgb_cfa), limits, 512, &cancel).unwrap().extent, [4, 2]);

    let cr2_strip_with_thumb_subifd = {
        let mut t = TiffBuilder::new(false, false);
        let strip = t.push_data(b"CR\x02\x00\x00\x00\x00\x00");
        assert_eq!(strip, 8);
        let root_pos = 16u64;
        let thumb_pos = root_pos + 2 + 9 * 12 + 4;
        let mut entries = t.gray4x2_entries(strip, false);
        entries.push(t.subifd_entry(&[thumb_pos]));
        entries.sort_by_key(|e| e.0);
        let root = t.push_ifd(&entries, 0);
        assert_eq!(root, root_pos);
        let thumb_entries = t.gray4x2_entries(strip, true);
        let thumb = t.push_ifd(&thumb_entries, 0);
        assert_eq!(thumb, thumb_pos);
        t.patch_first_ifd(root);
        let thumb_bytes = t.u32_bytes(thumb as u32);
        t.buf[12..16].copy_from_slice(&thumb_bytes);
        t.into_vec()
    };
    assert_eq!(read_photo(Cursor::new(&cr2_strip_with_thumb_subifd), limits).unwrap().extent, [4, 2]);
    assert_eq!(read_photo_preview(Cursor::new(&cr2_strip_with_thumb_subifd), limits, 512, &cancel).unwrap().extent, [4, 2]);

    let bad_dng_shape = {
        let mut t = TiffBuilder::new(false, false);
        let strip = t.push_data(&[90u8; 8]);
        let mut entries = t.gray4x2_entries(strip, false);
        entries.push((0xC612, 3, 1, t.inline_u16(0)));
        let root = t.push_ifd(&entries, 0);
        t.patch_first_ifd(root);
        t.into_vec()
    };
    assert_eq!(read_photo(Cursor::new(&bad_dng_shape), limits).unwrap().extent, [4, 2]);

    let self_loop = {
        let mut t = TiffBuilder::new(false, false);
        let strip = t.push_data(&[90u8; 8]);
        let root_pos = t.buf.len() as u64;
        let mut entries = t.gray4x2_entries(strip, false);
        entries.push((0x014A, 13, 1, t.inline_offset(root_pos)));
        let root = t.push_ifd(&entries, 0);
        assert_eq!(root, root_pos);
        t.patch_first_ifd(root);
        t.into_vec()
    };
    assert_eq!(read_photo(Cursor::new(&self_loop), limits).unwrap().extent, [4, 2]);

    let storm = build_duplicate_subifd_storm();
    let mut reader = std::io::BufReader::new(CountingReader {
        inner: Cursor::new(&storm),
        reads: 0,
        seeks: 0,
        bytes: 0,
        max_chunk: None,
        fail_on_offset: None,
        cancel_on_read: None,
    });
    assert_eq!(read_photo(&mut reader, limits).err().as_deref(), Some(TIFF_STRUCTURE_UNVERIFIED));
    let inner = reader.into_inner();
    assert!(inner.reads <= 16 && inner.seeks <= 16 && inner.bytes <= 64 * 1024,
        "storm work not bounded: reads={} seeks={} bytes={}", inner.reads, inner.seeks, inner.bytes);

    for preview in [false, true] {
        let cancel_flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut reader = std::io::BufReader::new(CountingReader {
            inner: Cursor::new(&storm),
            reads: 0,
            seeks: 0,
            bytes: 0,
            max_chunk: Some(64),
            fail_on_offset: None,
            cancel_on_read: Some((4, std::sync::Arc::clone(&cancel_flag))),
        });
        let err = if preview {
            read_photo_preview(&mut reader, limits, 512, &cancel_flag).err()
        } else {
            read_photo_detailed_with_cancel(&mut reader, limits, &cancel_flag).err()
        };
        assert_eq!(err.as_deref(), Some("Image operation cancelled"), "short-read cancel preview={preview}");
        let reads = reader.into_inner().reads;
        assert!(reads <= 6, "short-read cancel preview={preview} took {reads} reads");
    }

    let chain64 = build_subifd_chain_boundary(64);
    let mut chain_reader = std::io::BufReader::new(CountingReader {
        inner: Cursor::new(&chain64),
        reads: 0,
        seeks: 0,
        bytes: 0,
        max_chunk: None,
        fail_on_offset: None,
        cancel_on_read: None,
    });
    assert_eq!(read_photo(&mut chain_reader, limits).unwrap_err(), CAMERA_RAW_UNSUPPORTED);
    let chain_inner = chain_reader.into_inner();
    assert!(chain_inner.reads <= 4 && chain_inner.seeks <= 4,
        "64-dir chain did too much I/O: reads={} seeks={} bytes={}",
        chain_inner.reads, chain_inner.seeks, chain_inner.bytes);
}

#[test]
fn single_page_tiff_skips_preview_and_mask_ifds_while_refusing_real_multipage() {
    let limits = DecodeLimits::from_memory_budget(PhotoMemoryBudget::from_limit(1 << 30));
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let push = |t: &mut TiffBuilder, w: u32, h: u32, px: u8, photo: u16, comp: u16, extra: &[(u16, u16, u64, [u8; 8])], next: u64| {
        let strip = t.push_data(&vec![px; (w * h) as usize]);
        let mut e = vec![
            (256u16, 4u16, 1u64, t.inline_u32(w)), (257, 4, 1, t.inline_u32(h)),
            (258, 3, 1, t.inline_u16(8)), (259, 3, 1, t.inline_u16(comp)),
            (262, 3, 1, t.inline_u16(photo)), (273, 4, 1, t.inline_u32(strip as u32)),
            (278, 4, 1, t.inline_u32(h)), (279, 4, 1, t.inline_u32(w * h)),
        ];
        e.extend_from_slice(extra);
        e.sort_by_key(|x| x.0);
        t.push_ifd(&e, next)
    };
    let build = |big: bool, be: bool, f: &dyn Fn(&mut TiffBuilder) -> u64| {
        let mut t = TiffBuilder::new(big, be);
        let root = f(&mut t);
        t.patch_first_ifd(root);
        t.into_vec()
    };
    let check_opens = |label: &str, bytes: &[u8], px: u8| {
        let photo = read_photo_detailed(Cursor::new(bytes), limits).unwrap_or_else(|e| panic!("{label}: read_photo: {e}"));
        assert_eq!((photo.source.extent, rows(&photo.source)[0][0]), ([6, 4], px), "{label}");
        let preview = read_photo_preview(Cursor::new(bytes), limits, 512, &cancel).unwrap_or_else(|e| panic!("{label}: preview: {e}"));
        assert_eq!(preview.extent, [6, 4], "{label}: preview");
        photo
    };

    let main_then_aux = build(false, false, &|t| {
        let mask = push(t, 6, 4, 255, 4, 1, &[(254, 4, 1, t.inline_u32(4))], 0);
        let thumb = push(t, 2, 1, 10, 1, 1, &[(254, 4, 1, t.inline_u32(1))], mask);
        push(t, 6, 4, 200, 1, 1, &[(254, 4, 1, t.inline_u32(0))], thumb)
    });
    check_opens("main-then-thumb-and-mask", &main_then_aux, 200);

    for (big, be) in [(false, false), (false, true), (true, false), (true, true)] {
        let bytes = build(big, be, &|t| {
            let sw = t.push_data(b"ThumbMeta\0");
            let main = push(t, 6, 4, 180, 1, 1, &[], 0);
            let mut extra = vec![(254, 4, 1, t.inline_u32(1))];
            if !big { extra.push((305, 2, 10, t.inline_offset(sw))); }
            push(t, 2, 1, 10, 1, 6, &extra, main)
        });
        let photo = check_opens(&format!("thumb-first-big={big}-be={be}"), &bytes, 180);
        if !big {
            assert_eq!(photo.metadata.exif.as_deref().and_then(exif_software).as_deref(), Some("ThumbMeta"));
        }
    }

    let legacy_and_mask = build(false, false, &|t| {
        let mask = push(t, 6, 4, 255, 4, 1, &[], 0);
        let old_thumb = push(t, 2, 1, 10, 1, 1, &[(255, 3, 1, t.inline_u16(2))], mask);
        push(t, 6, 4, 160, 1, 1, &[(255, 3, 1, t.inline_u16(1))], old_thumb)
    });
    check_opens("legacy-subfiletype-and-mask", &legacy_and_mask, 160);

    for (label, bytes) in [
        ("reduced-only", build(false, false, &|t| push(t, 4, 2, 90, 1, 1, &[(254, 4, 1, t.inline_u32(1))], 0))),
        ("reduced-root-subifd-only", gray_root_with_children(false, false, |t| vec![push(t, 6, 4, 150, 1, 1, &[], 0)])),
        ("mask-only", build(false, false, &|t| push(t, 4, 2, 255, 4, 1, &[(254, 4, 1, t.inline_u32(4))], 0))),
        ("one-real-65-thumbs", build(false, false, &|t| {
            let mut next = 0;
            for _ in 0..65 { next = push(t, 2, 1, 10, 1, 1, &[(254, 4, 1, t.inline_u32(1))], next); }
            push(t, 6, 4, 200, 1, 1, &[], next)
        })),
    ] {
        assert_eq!(read_photo(Cursor::new(&bytes), limits).err().as_deref(), Some(TIFF_STRUCTURE_UNVERIFIED), "{label}");
        assert_eq!(read_photo_preview(Cursor::new(&bytes), limits, 512, &cancel).err().as_deref(), Some(TIFF_STRUCTURE_UNVERIFIED), "{label}: preview");
    }

    let two_real_and_aux = build(false, false, &|t| {
        let thumb = push(t, 2, 1, 10, 1, 1, &[(254, 4, 1, t.inline_u32(1))], 0);
        let p2 = push(t, 6, 4, 120, 1, 1, &[(254, 4, 1, t.inline_u32(2))], thumb);
        push(t, 6, 4, 200, 1, 1, &[(254, 4, 1, t.inline_u32(2))], p2)
    });
    assert!(read_photo(Cursor::new(&two_real_and_aux), limits).unwrap_err().contains("Multi-page TIFF"));
    assert!(read_photo_preview(Cursor::new(&two_real_and_aux), limits, 512, &cancel).unwrap_err().contains("Multi-page TIFF"));

    let two_real_plus_raw = build(false, false, &|t| {
        let raw = cfa_ifd(t, 32803, 0);
        let sub = t.subifd_entry(&[raw]);
        let p2 = push(t, 6, 4, 120, 1, 1, &[sub], 0);
        push(t, 6, 4, 200, 1, 1, &[], p2)
    });
    assert_eq!(read_photo(Cursor::new(&two_real_plus_raw), limits).unwrap_err(), CAMERA_RAW_UNSUPPORTED);
    assert_eq!(read_photo_preview(Cursor::new(&two_real_plus_raw), limits, 512, &cancel).unwrap_err(), CAMERA_RAW_UNSUPPORTED);
}

#[allow(clippy::too_many_arguments)]
fn build_extra_samples_tiff(
    big: bool,
    be: bool,
    w: u32,
    h: u32,
    bits: u16,
    photometric: u16,
    samples: u16,
    extra: Option<&[u16]>,
    tiled: bool,
    predictor_deflate: bool,
    icc: Option<&[u8]>,
    raw_pixels: &[u8],
) -> Vec<u8> {
    let mut t = TiffBuilder::new(big, be);
    let sample_bytes = usize::from(bits / 8);
    let pixel_bytes = usize::from(samples) * sample_bytes;
    let encode_chunk = |chunk: &[u8], cw: usize, ch: usize| -> Vec<u8> {
        if !predictor_deflate {
            return chunk.to_vec();
        }
        let row_bytes = cw * pixel_bytes;
        let mut pred = Vec::with_capacity(chunk.len());
        for y in 0..ch {
            let row = &chunk[y * row_bytes..(y + 1) * row_bytes];
            if bits == 8 {
                for i in 0..row.len() {
                    let prev = if i >= usize::from(samples) { row[i - usize::from(samples)] } else { 0 };
                    pred.push(row[i].wrapping_sub(prev));
                }
            } else {
                let vals: Vec<u16> = row
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|b| if be { u16::from_be_bytes(*b) } else { u16::from_le_bytes(*b) })
                    .collect();
                for i in 0..vals.len() {
                    let prev = if i >= usize::from(samples) { vals[i - usize::from(samples)] } else { 0 };
                    let diff = vals[i].wrapping_sub(prev);
                    pred.extend_from_slice(&if be { diff.to_be_bytes() } else { diff.to_le_bytes() });
                }
            }
        }
        let mut zlib = vec![0x78u8, 0x01, 0x01];
        let len = pred.len() as u16;
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(&pred);
        let (mut a, mut b) = (1u32, 0u32);
        for &byte in &pred {
            a = (a + u32::from(byte)) % 65521;
            b = (b + a) % 65521;
        }
        zlib.extend_from_slice(&((b << 16) | a).to_be_bytes());
        zlib
    };

    let mut entries: Vec<(u16, u16, u64, [u8; 8])> = vec![
        (256, 4, 1, t.inline_u32(w)),
        (257, 4, 1, t.inline_u32(h)),
        (259, 3, 1, t.inline_u16(if predictor_deflate { 8 } else { 1 })),
        (262, 3, 1, t.inline_u16(photometric)),
        (277, 3, 1, t.inline_u16(samples)),
    ];
    if predictor_deflate {
        entries.push((317, 3, 1, t.inline_u16(2)));
    }
    let push_u16_tag = |t: &mut TiffBuilder, tag: u16, vals: &[u16]| -> (u16, u16, u64, [u8; 8]) {
        let inline_cap = if t.big { 4 } else { 2 };
        if vals.len() <= inline_cap {
            let mut out = [0u8; 8];
            for (i, &v) in vals.iter().enumerate() {
                out[i * 2..i * 2 + 2].copy_from_slice(&t.u16_bytes(v));
            }
            (tag, 3, vals.len() as u64, out)
        } else {
            let mut raw = Vec::with_capacity(vals.len() * 2);
            for &v in vals {
                raw.extend_from_slice(&t.u16_bytes(v));
            }
            let off = t.push_data(&raw);
            (tag, 3, vals.len() as u64, t.inline_offset(off))
        }
    };
    entries.push(push_u16_tag(&mut t, 258, &vec![bits; usize::from(samples)]));
    if let Some(ex) = extra {
        entries.push(push_u16_tag(&mut t, 338, ex));
    }
    if let Some(profile) = icc {
        let off = t.push_data(profile);
        entries.push((34675, 7, profile.len() as u64, t.inline_offset(off)));
    }

    if tiled {
        let (tw, th) = (4u32, 2u32);
        let cols = w.div_ceil(tw);
        let rows_tiles = h.div_ceil(th);
        let mut offsets = Vec::new();
        let mut counts = Vec::new();
        for ty in 0..rows_tiles {
            for tx in 0..cols {
                let mut tile = vec![0u8; (tw * th) as usize * pixel_bytes];
                for y in 0..th {
                    let sy = ty * th + y;
                    if sy >= h {
                        continue;
                    }
                    for x in 0..tw {
                        let sx = tx * tw + x;
                        if sx >= w {
                            continue;
                        }
                        let src = ((sy * w + sx) as usize) * pixel_bytes;
                        let dst = ((y * tw + x) as usize) * pixel_bytes;
                        tile[dst..dst + pixel_bytes].copy_from_slice(&raw_pixels[src..src + pixel_bytes]);
                    }
                }
                let data = encode_chunk(&tile, tw as usize, th as usize);
                offsets.push(t.push_data(&data));
                counts.push(data.len() as u64);
            }
        }
        entries.push((322, 4, 1, t.inline_u32(tw)));
        entries.push((323, 4, 1, t.inline_u32(th)));
        if offsets.len() == 1 {
            entries.push((324, if big { 16 } else { 4 }, 1, t.inline_offset(offsets[0])));
            entries.push((325, if big { 16 } else { 4 }, 1, t.inline_offset(counts[0])));
        } else {
            let o = t.push_offsets(&offsets);
            let c = t.push_offsets(&counts);
            let ty = if big { 16 } else { 4 };
            entries.push((324, ty, offsets.len() as u64, t.inline_offset(o)));
            entries.push((325, ty, counts.len() as u64, t.inline_offset(c)));
        }
    } else {
        let data = encode_chunk(raw_pixels, w as usize, h as usize);
        let strip = t.push_data(&data);
        let ty = if big { 16 } else { 4 };
        entries.push((273, ty, 1, t.inline_offset(strip)));
        entries.push((278, 4, 1, t.inline_u32(h)));
        entries.push((279, ty, 1, t.inline_offset(data.len() as u64)));
    }
    entries.sort_by_key(|e| e.0);
    let root = t.push_ifd(&entries, 0);
    t.patch_first_ifd(root);
    t.into_vec()
}

#[test]
fn tiff_extra_samples_and_premultiplied_alpha_follow_spec() {
    let limits = DecodeLimits::from_memory_budget(PhotoMemoryBudget::from_limit(1 << 30));
    let u16_bytes = |be: bool, vals: &[u16]| -> Vec<u8> {
        vals.iter()
            .flat_map(|v| if be { v.to_be_bytes() } else { v.to_le_bytes() })
            .collect()
    };
    let read_u16_pixels = |src: &SourceImage| -> Vec<u16> {
        rows(src)
            .concat()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u16::from_le_bytes(*b))
            .collect()
    };

    let premul_rgb8 = [
        64u8, 32, 1, 128,
        200, 100, 50, 100,
        90, 80, 70, 0,
        12, 34, 56, 255,
    ];
    let expected_rgb8 = vec![
        128u8, 64, 2, 128,
        255, 255, 128, 100,
        0, 0, 0, 0,
        12, 34, 56, 255,
    ];
    for (big, be, tiled, pred) in [
        (false, false, false, false),
        (false, true, true, false),
        (true, false, false, true),
        (true, true, true, true),
    ] {
        let mut six = Vec::new();
        for px in premul_rgb8.as_chunks::<4>().0 {
            six.extend_from_slice(px);
            six.extend_from_slice(&[77, 88]);
        }
        let bytes = build_extra_samples_tiff(big, be, 4, 1, 8, 2, 6, Some(&[1, 0, 2]), tiled, pred, None, &six);
        let src = read_photo(Cursor::new(&bytes), limits)
            .unwrap_or_else(|e| panic!("rgb8 premul+extra big={big} be={be} tiled={tiled} pred={pred}: {e}"));
        assert_eq!(src.interpretation.channels, SourceChannels::Rgba);
        assert_eq!(rows(&src).concat(), expected_rgb8);
    }

    let premul_rgb16 = [
        16384u16, 8192, 1, 32768,
        40000, 20000, 10000, 20000,
        5000, 4000, 3000, 0,
        1234, 5678, 9012, 65535,
    ];
    let expected_rgb16 = vec![
        32768u16, 16384, 2, 32768,
        65535, 65535, 32768, 20000,
        0, 0, 0, 0,
        1234, 5678, 9012, 65535,
    ];
    for (be, tiled, pred) in [(false, false, false), (true, true, true)] {
        let mut five = Vec::new();
        for px in premul_rgb16.as_chunks::<4>().0 {
            five.extend_from_slice(px);
            five.push(4242);
        }
        let raw = u16_bytes(be, &five);
        let bytes = build_extra_samples_tiff(false, be, 4, 1, 16, 2, 5, Some(&[1, 0]), tiled, pred, None, &raw);
        let src = read_photo(Cursor::new(&bytes), limits).unwrap();
        assert_eq!(src.interpretation.channels, SourceChannels::Rgba);
        assert_eq!(src.interpretation.depth, SampleDepth::U16);
        assert_eq!(read_u16_pixels(&src), expected_rgb16);
    }

    for (extra, tiled, pred) in [
        (Some(&[0u16, 0, 0][..]), false, false),
        (Some(&[0, 2, 1]), true, true),
        (Some(&[99, 2, 1]), false, false),
        (None, true, false),
    ] {
        let mut raw8 = Vec::new();
        let mut exp8 = Vec::new();
        for y in 0..3u8 {
            for x in 0..5u8 {
                let rgb = [x * 40 + 10, y * 70 + 20, x * 20 + y * 30];
                raw8.extend_from_slice(&rgb);
                raw8.extend_from_slice(&[0, 128, 255]);
                exp8.extend_from_slice(&rgb);
            }
        }
        let bytes = build_extra_samples_tiff(false, false, 5, 3, 8, 2, 6, extra, tiled, pred, None, &raw8);
        let src = read_photo(Cursor::new(&bytes), limits)
            .unwrap_or_else(|e| panic!("rgb8 opaque extra={extra:?} tiled={tiled} pred={pred}: {e}"));
        assert_eq!(src.interpretation.channels, SourceChannels::Rgb);
        assert_eq!(rows(&src).concat(), exp8);
    }

    let straight_rgb8 = [10u8, 20, 30, 128, 200, 40, 50, 60, 0, 100];
    let straight_bytes = build_extra_samples_tiff(false, false, 2, 1, 8, 2, 5, Some(&[2, 1]), false, true, None, &straight_rgb8);
    let straight = read_photo(Cursor::new(&straight_bytes), limits).unwrap();
    assert_eq!(straight.interpretation.channels, SourceChannels::Rgba);
    assert_eq!(rows(&straight).concat(), vec![10, 20, 30, 128, 40, 50, 60, 0]);

    for (photometric, g0, g1, g2) in [(1u16, 64u8, 90u8, 12u8), (0, 255 - 64, 255 - 90, 255 - 12)] {
        let premul_g8 = [g0, 128, 55, g1, 0, 66, g2, 255, 77];
        let b = build_extra_samples_tiff(false, false, 3, 1, 8, photometric, 3, Some(&[1, 0]), false, false, None, &premul_g8);
        let s = read_photo(Cursor::new(&b), limits).unwrap();
        assert_eq!(s.interpretation.channels, SourceChannels::GrayAlpha);
        assert_eq!(rows(&s).concat(), vec![128, 128, 0, 0, 12, 255]);

        let op_g8 = [g0, 0, 99, g2, 128, 11];
        let b = build_extra_samples_tiff(false, false, 2, 1, 8, photometric, 3, Some(&[0, 2]), true, false, None, &op_g8);
        let s = read_photo(Cursor::new(&b), limits).unwrap();
        assert_eq!(s.interpretation.channels, SourceChannels::Gray);
        assert_eq!(rows(&s).concat(), vec![64, 12]);
    }

    let premul_g16 = u16_bytes(false, &[16384, 32768, 999, 5000, 0, 888, 40000, 20000, 777]);
    let b = build_extra_samples_tiff(false, false, 3, 1, 16, 1, 3, Some(&[1, 0]), false, true, None, &premul_g16);
    let s = read_photo(Cursor::new(&b), limits).unwrap();
    assert_eq!(s.interpretation.channels, SourceChannels::GrayAlpha);
    assert_eq!(read_u16_pixels(&s), vec![32768, 32768, 0, 0, 65535, 20000]);

    let op_g16 = u16_bytes(true, &[1111, 2222, 3333, 4444]);
    let b = build_extra_samples_tiff(false, true, 2, 1, 16, 1, 2, None, true, false, None, &op_g16);
    let s = read_photo(Cursor::new(&b), limits).unwrap();
    assert_eq!(s.interpretation.channels, SourceChannels::Gray);
    assert_eq!(read_u16_pixels(&s), vec![1111, 3333]);

    let mut cmyk = moxcms::ColorProfile::default();
    cmyk.color_space = moxcms::DataColorSpace::Cmyk;
    cmyk.pcs = moxcms::DataColorSpace::Xyz;
    cmyk.profile_class = moxcms::ProfileClass::OutputDevice;
    cmyk.lut_a_to_b_perceptual = Some(moxcms::LutWarehouse::Lut(moxcms::LutDataType {
        num_input_channels: 4,
        num_output_channels: 3,
        num_clut_grid_points: 2,
        matrix: moxcms::Matrix3d::IDENTITY,
        num_input_table_entries: 2,
        num_output_table_entries: 2,
        input_table: moxcms::LutStore::Store16([0, u16::MAX].repeat(4)),
        clut_table: moxcms::LutStore::Store16(vec![0; 16 * 3]),
        output_table: moxcms::LutStore::Store16([0, u16::MAX].repeat(3)),
        lut_type: moxcms::LutType::Lut16,
    }));
    let cmyk_icc = cmyk.encode().unwrap();

    for (bits, extra, tiled) in [
        (8u16, Some(&[0u16, 2][..]), false),
        (8, None, true),
        (16, Some(&[0, 0]), true),
        (16, Some(&[99]), false),
    ] {
        let samples = if extra.is_some_and(|e| e.len() == 2) { 6u16 } else { 5 };
        if bits == 8 {
            let mut raw = vec![10u8, 20, 30, 40];
            raw.resize(usize::from(samples), 255);
            raw.extend_from_slice(&[50, 60, 70, 80]);
            raw.resize(2 * usize::from(samples), 0);
            let b = build_extra_samples_tiff(false, false, 2, 1, 8, 5, samples, extra, tiled, true, Some(&cmyk_icc), &raw);
            let s = read_photo(Cursor::new(&b), limits).unwrap();
            assert_eq!(s.interpretation.channels, SourceChannels::Cmyk);
            assert_eq!(rows(&s).concat(), vec![10, 20, 30, 40, 50, 60, 70, 80]);
        } else {
            let mut vals = vec![100u16, 200, 300, 400];
            vals.resize(usize::from(samples), 65535);
            vals.extend_from_slice(&[500, 600, 700, 800]);
            vals.resize(2 * usize::from(samples), 0);
            let raw = u16_bytes(false, &vals);
            let b = build_extra_samples_tiff(false, false, 2, 1, 16, 5, samples, extra, tiled, false, Some(&cmyk_icc), &raw);
            let s = read_photo(Cursor::new(&b), limits).unwrap();
            assert_eq!(s.interpretation.channels, SourceChannels::Cmyk);
            assert_eq!(read_u16_pixels(&s), vec![100, 200, 300, 400, 500, 600, 700, 800]);
        }
    }

    let stray_extra = build_extra_samples_tiff(false, false, 2, 1, 8, 2, 3, Some(&[2]), false, false, None, &[10, 20, 30, 40, 50, 60]);
    let stray = read_photo(Cursor::new(&stray_extra), limits).unwrap();
    assert_eq!(stray.interpretation.channels, SourceChannels::Rgb);
    assert_eq!(rows(&stray).concat(), vec![10, 20, 30, 40, 50, 60]);

    let plain_rgb = build_extra_samples_tiff(false, false, 32, 32, 8, 2, 3, None, false, false, None, &[42u8; 32 * 32 * 3]);
    let exact_strip = DecodeLimits { codec_bytes: 32 * 32 * 3 * 3, ..limits };
    assert_eq!(read_photo(Cursor::new(&plain_rgb), exact_strip).unwrap().interpretation.channels, SourceChannels::Rgb);

    let wide = build_extra_samples_tiff(false, false, 32, 32, 16, 2, 8, Some(&[0; 5]), false, false, None, &vec![1u8; 32 * 32 * 8 * 2]);
    let over_out_under_in = DecodeLimits { codec_bytes: 30_000, ..limits };
    assert!(read_photo(Cursor::new(&wide), over_out_under_in).is_err());
    let enough = DecodeLimits { codec_bytes: 60_000, ..limits };
    assert_eq!(read_photo(Cursor::new(&wide), enough).unwrap().interpretation.channels, SourceChannels::Rgb);
}

#[test]
fn untagged_and_empty_icc_cmyk_tiff_open_with_default_profile_while_invalid_stay_refused() {
    let limits = DecodeLimits::from_memory_budget(PhotoMemoryBudget::from_limit(1 << 30));
    let u8_samples = [0u8, 200, 200, 0, 100, 0, 0, 50];
    let u16_samples: Vec<u8> = [0u16, 50000, 50000, 0, 25000, 0, 0, 12000]
        .into_iter()
        .flat_map(u16::to_le_bytes)
        .collect();

    for (bits, raw, expected_depth) in [
        (8u16, u8_samples.as_slice(), SampleDepth::U8),
        (16u16, u16_samples.as_slice(), SampleDepth::U16),
    ] {
        for icc in [None, Some([].as_slice())] {
            let bytes = build_extra_samples_tiff(false, false, 2, 1, bits, 5, 4, None, false, false, icc, raw);
            let source = read_photo(Cursor::new(&bytes), limits).unwrap();
            assert_eq!(source.interpretation.channels, SourceChannels::Cmyk);
            assert_eq!(source.interpretation.depth, expected_depth);
            assert_eq!(source.interpretation.profile, crate::default_cmyk_profile());
            assert!(source.interpretation.profile_assumed);
            assert_eq!(
                crate::profile_description(&source.interpretation.profile).unwrap(),
                crate::DEFAULT_CMYK_PROFILE_NAME
            );
            let doc = crate::photo_project(source, Default::default(), "Print".into(), expected_depth).unwrap();
            assert_eq!(doc.composition().color.space, RgbSpace::ProPhoto);
            let inspected = crate::DocumentInfo::capture(&doc).inspect().unwrap();
            assert_eq!(inspected.sources.len(), 1);
            assert_eq!(
                inspected.sources[0].profile_description.as_deref(),
                Some(crate::DEFAULT_CMYK_PROFILE_NAME)
            );
            assert!(inspected.sources[0].profile_assumed);
            assert!(!inspected.sources[0].embedded);
        }
    }

    let corrupt = build_extra_samples_tiff(false, false, 2, 1, 8, 5, 4, None, false, false, Some(b"not an icc"), &u8_samples);
    assert!(read_photo(Cursor::new(&corrupt), limits).is_err());

    let srgb_icc = crate::profile_bytes(&ColorProfile::Builtin(RgbSpace::Srgb)).unwrap();
    let wrong_space = build_extra_samples_tiff(false, false, 2, 1, 8, 5, 4, None, false, false, Some(&srgb_icc), &u8_samples);
    assert!(read_photo(Cursor::new(&wrong_space), limits).is_err());

    let cmyk_1bit = build_extra_samples_tiff(false, false, 2, 1, 1, 5, 4, None, false, false, None, &[0xff]);
    assert!(read_photo(Cursor::new(&cmyk_1bit), limits).is_err());

    let cmyk_32bit = build_extra_samples_tiff(false, false, 2, 1, 32, 5, 4, None, false, false, None, &[0u8; 32]);
    assert!(read_photo(Cursor::new(&cmyk_32bit), limits).is_err());
}

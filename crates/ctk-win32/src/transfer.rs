const DROPFILES_WIDE_OFFSET: usize = 16;

fn units(bytes: &[u8]) -> impl Iterator<Item = u16> + '_ {
    bytes.as_chunks::<2>().0.iter().map(|pair| u16::from_le_bytes(*pair))
}

pub(crate) fn text_bytes(text: &str) -> Vec<u8> {
    text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

pub(crate) fn text(bytes: &[u8]) -> String {
    let units: Vec<u16> = units(bytes).take_while(|unit| *unit != 0).collect();
    String::from_utf16_lossy(&units)
}

pub(crate) fn dropfiles(paths: &[Vec<u16>]) -> Vec<u8> {
    const HEADER: usize = DROPFILES_WIDE_OFFSET + 4;
    let mut bytes = vec![0u8; HEADER];
    bytes[..4].copy_from_slice(&(HEADER as u32).to_le_bytes());
    bytes[DROPFILES_WIDE_OFFSET..].copy_from_slice(&1u32.to_le_bytes());
    bytes.extend(paths.iter().flat_map(|path| path.iter().copied().chain([0])).chain([0]).flat_map(u16::to_le_bytes));
    bytes
}

pub(crate) fn bottom_up_dib(width: u32, height: u32, bgra: &[u8]) -> Vec<u8> {
    const HEADER: u32 = 40;
    let row = width as usize * 4;
    let mut dib = Vec::with_capacity(HEADER as usize + bgra.len());
    for (value, size) in [(HEADER, 4), (width, 4), (height, 4), (1, 2), (32, 2), (0, 4), (bgra.len() as u32, 4), (0, 4), (0, 4), (0, 4), (0, 4)] {
        dib.extend_from_slice(&value.to_le_bytes()[..size]);
    }
    dib.extend(bgra.chunks_exact(row.max(1)).rev().flatten());
    dib
}

pub(crate) fn dib_to_bmp(dib: &[u8]) -> Option<Vec<u8>> {
    const FILE_HEADER: usize = 14;
    const BI_BITFIELDS: u32 = 3;
    let u16_at = |offset: usize| dib.get(offset..offset + 2).map(|b| u16::from_le_bytes(b.try_into().unwrap()));
    let u32_at = |offset: usize| dib.get(offset..offset + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
    let i32_at = |offset: usize| dib.get(offset..offset + 4).map(|b| i32::from_le_bytes(b.try_into().unwrap()));

    let header_size = u32_at(0)? as usize;
    if !matches!(header_size, 12 | 40 | 52 | 56 | 64 | 108 | 124) || dib.len() < header_size {
        return None;
    }
    let (bits, masks, palette_bytes) = if header_size == 12 {
        let (width, height, planes, bits) = (u16_at(4)?, u16_at(6)?, u16_at(8)?, u16_at(10)?);
        if width == 0 || height == 0 || planes != 1 {
            return None;
        }
        let colors = if matches!(bits, 1 | 4 | 8) { 1usize << bits } else { 0 };
        (bits, 0usize, colors.checked_mul(3)?)
    } else {
        let (width, height, planes, bits) = (i32_at(4)?, i32_at(8)?, u16_at(12)?, u16_at(14)?);
        if width <= 0 || height == 0 || height == i32::MIN || planes != 1 {
            return None;
        }
        let compression = u32_at(16)?;
        let clr_used = u32_at(32)? as usize;
        let colors = if clr_used != 0 {
            clr_used
        } else if matches!(bits, 1 | 4 | 8) {
            1usize << bits
        } else {
            0
        };
        let masks = if header_size == 40 && compression == BI_BITFIELDS { 12 } else { 0 };
        (bits, masks, colors.checked_mul(4)?)
    };
    if !matches!(bits, 1 | 4 | 8 | 16 | 24 | 32) {
        return None;
    }
    let dib_pixels = header_size.checked_add(masks)?.checked_add(palette_bytes)?;
    if dib_pixels >= dib.len() {
        return None;
    }
    let file_size = u32::try_from(FILE_HEADER.checked_add(dib.len())?).ok()?;
    let pixel_offset = u32::try_from(FILE_HEADER.checked_add(dib_pixels)?).ok()?;
    let mut bmp = Vec::with_capacity(file_size as usize);
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&file_size.to_le_bytes());
    bmp.extend_from_slice(&0u32.to_le_bytes());
    bmp.extend_from_slice(&pixel_offset.to_le_bytes());
    bmp.extend_from_slice(dib);
    Some(bmp)
}

pub(crate) fn dropped_paths(dropfiles: &[u8]) -> Vec<Vec<u16>> {
    let field = |offset: usize| dropfiles.get(offset..offset + 4).map(|bytes| u32::from_le_bytes(bytes.try_into().unwrap()));
    let (Some(start), Some(1..)) = (field(0), field(DROPFILES_WIDE_OFFSET)) else { return Vec::new() };
    let list: Vec<u16> = units(dropfiles.get(start as usize..).unwrap_or_default()).collect();
    multi_string(&list).map(<[u16]>::to_vec).collect()
}

fn multi_string(list: &[u16]) -> impl Iterator<Item = &[u16]> {
    list.split(|unit| *unit == 0).take_while(|item| !item.is_empty())
}

pub(crate) fn language_list(list: &[u16]) -> Vec<String> {
    multi_string(list).map(String::from_utf16_lossy).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dropfiles_for(paths: &[&str]) -> Vec<u8> {
        let mut header = vec![0u8; 20];
        header[..4].copy_from_slice(&20u32.to_le_bytes());
        header[16..].copy_from_slice(&1u32.to_le_bytes());
        header.extend(paths.iter().flat_map(|path| text_bytes(path)));
        header.extend([0, 0]);
        header
    }

    #[test]
    fn unicode_text_round_trips_and_stops_at_its_terminator() {
        assert_eq!(text(&text_bytes("Layer 2 ✓")), "Layer 2 ✓");
        assert_eq!(text(&[b'A', 0, 0, 0, b'B', 0]), "A");
    }

    #[test]
    fn preferred_ui_language_lists_read_every_tag_in_order() {
        let list: Vec<u16> = "ja-JP\0zh-Hant-TW\0en-US\0\0".encode_utf16().collect();
        assert_eq!(language_list(&list), ["ja-JP", "zh-Hant-TW", "en-US"]);
        assert!(language_list(&[0, 0]).is_empty());
    }

    #[test]
    fn win2_copied_files_and_images_write_the_formats_other_windows_apps_paste() {
        let paths: Vec<Vec<u16>> = ["C:\\Art\\one.capy", "D:\\Photos\\two.png"].iter().map(|path| path.encode_utf16().collect()).collect();
        let written = dropfiles(&paths);
        assert_eq!(written, dropfiles_for(&["C:\\Art\\one.capy", "D:\\Photos\\two.png"]));
        assert_eq!(dropped_paths(&written), paths);

        let top_down = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16];
        let dib = bottom_up_dib(2, 2, &top_down);
        let field = |offset: usize, size: usize| dib[offset..offset + size].iter().rev().fold(0u32, |value, byte| value << 8 | u32::from(*byte));
        assert_eq!([field(0, 4), field(4, 4), field(8, 4), field(12, 2), field(14, 2), field(16, 4), field(20, 4)], [40, 2, 2, 1, 32, 0, 16]);
        assert_eq!(&dib[40..], [9, 10, 11, 12, 13, 14, 15, 16, 1, 2, 3, 4, 5, 6, 7, 8]);
    }

    #[test]
    fn dropped_file_lists_read_every_wide_path() {
        let paths = dropped_paths(&dropfiles_for(&["C:\\Art\\one.capy", "D:\\Photos\\two.png"]));
        assert_eq!(paths.iter().map(|path| String::from_utf16_lossy(path)).collect::<Vec<_>>(), ["C:\\Art\\one.capy", "D:\\Photos\\two.png"]);
        let mut from_dot_net = dropfiles_for(&["C:\\Art\\one.capy", "D:\\Photos\\two.png"]);
        from_dot_net[16..20].fill(0xff);
        assert_eq!(dropped_paths(&from_dot_net), paths);
        let mut narrow = dropfiles_for(&["C:\\one.capy"]);
        narrow[16] = 0;
        assert!(dropped_paths(&narrow).is_empty());
    }

    fn info_header(size: u32, width: i32, height: i32, bits: u16, compression: u32, clr_used: u32) -> Vec<u8> {
        let mut dib = vec![0u8; size as usize];
        dib[0..4].copy_from_slice(&size.to_le_bytes());
        dib[4..8].copy_from_slice(&width.to_le_bytes());
        dib[8..12].copy_from_slice(&height.to_le_bytes());
        dib[12..14].copy_from_slice(&1u16.to_le_bytes());
        dib[14..16].copy_from_slice(&bits.to_le_bytes());
        dib[16..20].copy_from_slice(&compression.to_le_bytes());
        dib[32..36].copy_from_slice(&clr_used.to_le_bytes());
        dib
    }

    fn decode_bmp(bmp: &[u8]) -> ((u32, u32), image::ColorType, Vec<u8>) {
        use image::{ImageDecoder, codecs::bmp::BmpDecoder};
        let decoder = BmpDecoder::new(std::io::Cursor::new(bmp)).unwrap();
        let dims = decoder.dimensions();
        let color = decoder.color_type();
        let mut pixels = vec![0u8; decoder.total_bytes() as usize];
        decoder.read_image(&mut pixels).unwrap();
        (dims, color, pixels)
    }

    #[test]
    fn dib_to_bmp_wraps_supported_bitmaps_and_rejects_damaged_headers() {
        let bgra = [
            30, 20, 10, 0,   60, 50, 40, 128,
            90, 80, 70, 255, 120, 110, 100, 17,
        ];
        let expected_rgb = [
            10, 20, 30, 40, 50, 60,
            70, 80, 90, 100, 110, 120,
        ];

        let round_trip = dib_to_bmp(&bottom_up_dib(2, 2, &bgra)).unwrap();
        assert_eq!(decode_bmp(&round_trip), ((2, 2), image::ColorType::Rgb8, expected_rgb.to_vec()));

        let mut top_down = info_header(40, 2, -2, 32, 0, 0);
        top_down.extend_from_slice(&bgra);
        assert_eq!(decode_bmp(&dib_to_bmp(&top_down).unwrap()), ((2, 2), image::ColorType::Rgb8, expected_rgb.to_vec()));

        let mut rgb24 = info_header(40, 3, 2, 24, 0, 0);
        rgb24.extend_from_slice(&[
            6, 5, 4, 9, 8, 7, 12, 11, 10, 0xaa, 0xbb, 0xcc,
            3, 2, 1, 6, 5, 4, 9, 8, 7, 0xdd, 0xee, 0xff,
        ]);
        assert_eq!(
            decode_bmp(&dib_to_bmp(&rgb24).unwrap()),
            ((3, 2), image::ColorType::Rgb8, vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 4, 5, 6, 7, 8, 9, 10, 11, 12])
        );

        let mut pal8 = info_header(40, 2, 2, 8, 0, 2);
        pal8.extend_from_slice(&[0, 0, 255, 0, 255, 0, 0, 0]);
        pal8.extend_from_slice(&[1, 0, 0, 0, 0, 1, 0, 0]);
        assert_eq!(
            decode_bmp(&dib_to_bmp(&pal8).unwrap()),
            ((2, 2), image::ColorType::Rgb8, vec![255, 0, 0, 0, 0, 255, 0, 0, 255, 255, 0, 0])
        );

        let mut pal8_default = info_header(40, 1, 1, 8, 0, 0);
        pal8_default.resize(40 + 256 * 4, 0);
        pal8_default[40..44].copy_from_slice(&[10, 200, 30, 0]);
        pal8_default.extend_from_slice(&[0, 0, 0, 0]);
        assert_eq!(
            decode_bmp(&dib_to_bmp(&pal8_default).unwrap()),
            ((1, 1), image::ColorType::Rgb8, vec![30, 200, 10])
        );

        let mut rgb565 = info_header(40, 2, 1, 16, 3, 0);
        for mask in [0x0000_F800u32, 0x0000_07E0, 0x0000_001F] {
            rgb565.extend_from_slice(&mask.to_le_bytes());
        }
        rgb565.extend_from_slice(&0xF800u16.to_le_bytes());
        rgb565.extend_from_slice(&0x07E0u16.to_le_bytes());
        assert_eq!(
            decode_bmp(&dib_to_bmp(&rgb565).unwrap()),
            ((2, 1), image::ColorType::Rgb8, vec![255, 0, 0, 0, 255, 0])
        );

        let mut v5 = info_header(124, 2, 2, 32, 0, 0);
        v5[56..60].copy_from_slice(&0x7352_4742u32.to_le_bytes());
        v5.extend_from_slice(&bottom_up_dib(2, 2, &bgra)[40..]);
        assert_eq!(decode_bmp(&dib_to_bmp(&v5).unwrap()), ((2, 2), image::ColorType::Rgb8, expected_rgb.to_vec()));

        let mut v5_bf = info_header(124, 2, 1, 32, 3, 0);
        for (at, mask) in [(40, 0x00FF_0000u32), (44, 0x0000_FF00), (48, 0x0000_00FF), (52, 0xFF00_0000)] {
            v5_bf[at..at + 4].copy_from_slice(&mask.to_le_bytes());
        }
        v5_bf[56..60].copy_from_slice(&0x7352_4742u32.to_le_bytes());
        v5_bf.extend_from_slice(&[30, 20, 10, 128, 90, 80, 70, 0]);
        let v5_bf_bmp = dib_to_bmp(&v5_bf).unwrap();
        assert_eq!(u32::from_le_bytes(v5_bf_bmp[10..14].try_into().unwrap()), 138);
        assert_eq!(
            decode_bmp(&v5_bf_bmp),
            ((2, 1), image::ColorType::Rgba8, vec![10, 20, 30, 128, 70, 80, 90, 0])
        );

        assert!(dib_to_bmp(&[]).is_none());
        assert!(dib_to_bmp(&info_header(40, 2, 2, 32, 0, 0)[..20]).is_none());
        assert!(dib_to_bmp(&info_header(124, 2, 2, 32, 0, 0)[..80]).is_none());
        assert!(dib_to_bmp(&info_header(40, 2, 2, 8, 0, 256)).is_none());
        assert!(dib_to_bmp(&info_header(40, 2, 2, 8, 0, u32::MAX)).is_none());
        assert!(dib_to_bmp(&info_header(40, 2, 2, 16, 3, 0)).is_none());
        assert!(dib_to_bmp(&info_header(40, 0, 2, 32, 0, 0)).is_none());
        assert!(dib_to_bmp(&info_header(40, 2, i32::MIN, 32, 0, 0)).is_none());
    }
}

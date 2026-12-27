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
}

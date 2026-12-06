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

pub(crate) fn dropped_paths(dropfiles: &[u8]) -> Vec<Vec<u16>> {
    let field = |offset: usize| dropfiles.get(offset..offset + 4).map(|bytes| u32::from_le_bytes(bytes.try_into().unwrap()));
    let (Some(start), Some(1)) = (field(0), field(DROPFILES_WIDE_OFFSET)) else { return Vec::new() };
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

    fn dropfiles(paths: &[&str]) -> Vec<u8> {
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
    fn dropped_file_lists_read_every_wide_path() {
        let paths = dropped_paths(&dropfiles(&["C:\\Art\\one.capy", "D:\\Photos\\two.png"]));
        assert_eq!(paths.iter().map(|path| String::from_utf16_lossy(path)).collect::<Vec<_>>(), ["C:\\Art\\one.capy", "D:\\Photos\\two.png"]);
        let mut narrow = dropfiles(&["C:\\one.capy"]);
        narrow[16] = 0;
        assert!(dropped_paths(&narrow).is_empty());
    }
}

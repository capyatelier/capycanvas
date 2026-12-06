use std::sync::Arc;

pub(crate) fn pen_id_key(guid: u128) -> Option<Arc<str>> {
    (guid != 0).then(|| {
        format!(
            "{{{:08x}-{:04x}-{:04x}-{:04x}-{:012x}}}",
            guid >> 96,
            (guid >> 80) & 0xffff,
            (guid >> 64) & 0xffff,
            (guid >> 48) & 0xffff,
            guid & 0xffff_ffff_ffff,
        )
        .into()
    })
}

#[cfg(target_os = "windows")]
pub(crate) fn pointer_pen_id_key(pointer_id: u32) -> Option<Arc<str>> {
    let pen = windows::Devices::Input::PenDevice::GetFromPointerId(pointer_id).ok()?;
    pen_id_key(pen.PenId().ok()?.to_u128())
}

#[cfg(test)]
mod tests {
    use super::pen_id_key;

    #[test]
    fn win1_pen_id_guids_read_as_braced_lowercase_text() {
        assert_eq!(
            pen_id_key(0x4b1e7c5a_09d2_4f6e_8a3b_1c2d3e4f5a6b).as_deref(),
            Some("{4b1e7c5a-09d2-4f6e-8a3b-1c2d3e4f5a6b}")
        );
        assert_eq!(pen_id_key(0x0000000a_000b_000c_0d0e_00000000000f).as_deref(), Some("{0000000a-000b-000c-0d0e-00000000000f}"));
        assert_eq!(pen_id_key(0), None);
    }
}

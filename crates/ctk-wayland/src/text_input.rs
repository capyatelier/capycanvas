use ctk::TextFieldKind;
use wayland_protocols::wp::text_input::zv3::client::zwp_text_input_v3::{ContentHint, ContentPurpose};
use xkbcommon::xkb;

const SURROUNDING_LIMIT: usize = 3800;

pub(crate) fn done_after_fence(serial: u32, fence: u32) -> bool {
    serial.wrapping_sub(fence) < 0x8000_0000
}

pub(crate) fn content_type(purpose: TextFieldKind) -> (ContentHint, ContentPurpose) {
    match purpose {
        TextFieldKind::Text | TextFieldKind::Search => (ContentHint::None, ContentPurpose::Normal),
        TextFieldKind::Multiline => (ContentHint::Multiline, ContentPurpose::Normal),
        TextFieldKind::Number => (ContentHint::None, ContentPurpose::Number),
    }
}

pub(crate) fn surrounding_window(text: &str, cursor: usize, anchor: usize) -> (&str, i32, i32) {
    let floor = |mut at: usize| {
        at = at.min(text.len());
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        at
    };
    let (cursor, anchor) = (floor(cursor), floor(anchor));
    let start = if text.len() <= SURROUNDING_LIMIT {
        0
    } else {
        floor(cursor.saturating_sub(SURROUNDING_LIMIT / 2).min(text.len() - SURROUNDING_LIMIT))
    };
    let end = floor(start + SURROUNDING_LIMIT);
    let inside = |at: usize| (at.clamp(start, end) - start) as i32;
    (&text[start..end], inside(cursor), inside(anchor))
}

pub(crate) struct Compose(Option<xkb::compose::State>);

impl Compose {
    pub(crate) fn from_locale(context: &xkb::Context) -> Self {
        let locale = ["LC_ALL", "LC_CTYPE", "LANG"].iter().find_map(|name| std::env::var_os(name).filter(|value| !value.is_empty()))
            .unwrap_or_else(|| "C".into());
        Self::from_table(xkb::compose::Table::new_from_locale(context, &locale, xkb::compose::COMPILE_NO_FLAGS).ok())
    }

    pub(crate) fn from_table(table: Option<xkb::compose::Table>) -> Self {
        Self(table.map(|table| xkb::compose::State::new(&table, xkb::compose::STATE_NO_FLAGS)))
    }

    pub(crate) fn reset(&mut self) {
        if let Some(state) = self.0.as_mut() {
            state.reset();
        }
    }

    pub(crate) fn key(&mut self, keysym: u32, utf8: String) -> Option<(u32, String)> {
        let Some(state) = self.0.as_mut() else { return Some((keysym, utf8)) };
        if state.feed(xkb::Keysym::new(keysym)) == xkb::compose::FeedResult::Ignored {
            return Some((keysym, utf8));
        }
        match state.status() {
            xkb::compose::Status::Composing => None,
            xkb::compose::Status::Composed => {
                let composed = (state.keysym().map_or(keysym, u32::from), state.utf8().unwrap_or_default());
                state.reset();
                Some(composed)
            }
            xkb::compose::Status::Cancelled => {
                state.reset();
                None
            }
            xkb::compose::Status::Nothing => Some((keysym, utf8)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t9_surrounding_text_keeps_a_window_around_the_caret() {
        assert_eq!(surrounding_window("héllo", 3, 1), ("héllo", 3, 1));
        let long = "a".repeat(5000) + "é" + &"b".repeat(5000);
        let (window, cursor, anchor) = surrounding_window(&long, 5002, 4990);
        assert!(window.len() <= SURROUNDING_LIMIT);
        assert_eq!(&window[cursor as usize - 2..cursor as usize + 1], "éb");
        assert_eq!(cursor - anchor, 12);
        let (tail, end, _) = surrounding_window(&long, long.len(), long.len());
        assert_eq!((tail.len(), end as usize), (SURROUNDING_LIMIT, SURROUNDING_LIMIT));
    }

    #[test]
    fn t12_dead_keys_compose_through_the_xkb_compose_table() {
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let table = xkb::compose::Table::new_from_buffer(&context, "<dead_acute> <e> : \"é\" eacute\n", "C",
            xkb::compose::FORMAT_TEXT_V1, xkb::compose::COMPILE_NO_FLAGS).ok();
        let mut compose = Compose::from_table(table);
        assert_eq!(compose.key(0xfe51, String::new()), None);
        assert_eq!(compose.key(0x65, "e".into()), Some((0xe9, "é".into())));
        assert_eq!(compose.key(0x65, "e".into()), Some((0x65, "e".into())));
        assert_eq!(compose.key(0xfe51, String::new()), None);
        assert_eq!(compose.key(0x71, "q".into()), None);
        assert_eq!(compose.key(0x71, "q".into()), Some((0x71, "q".into())));
        assert_eq!(Compose::from_table(None).key(0xfe51, String::new()), Some((0xfe51, String::new())));
    }

    #[test]
    fn t14_wayland_number_fields_ask_for_a_number_keyboard() {
        assert_eq!(content_type(TextFieldKind::Number).1, ContentPurpose::Number);
        assert_eq!(content_type(TextFieldKind::Search).1, ContentPurpose::Normal);
        assert_eq!(content_type(TextFieldKind::Multiline), (ContentHint::Multiline, ContentPurpose::Normal));
    }

    #[test]
    fn wayland_done_serial_fence_drops_pre_reset_events_and_handles_wrap() {
        assert!(!done_after_fence(4, 5));
        assert!(done_after_fence(5, 5));
        assert!(done_after_fence(6, 5));
        assert!(!done_after_fence(u32::MAX, 0));
        assert!(done_after_fence(0, 0));
        assert!(done_after_fence(1, u32::MAX));
    }
}

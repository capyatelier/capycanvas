use crate::{KeyPress, ScrollAreaKey, ScrollView};
use crate::text_edit::{KEYSYM_DOWN, KEYSYM_END, KEYSYM_ESCAPE, KEYSYM_HOME, KEYSYM_LEFT, KEYSYM_RIGHT, KEYSYM_UP, activation_key};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InlineMenuKey {
    Focus(usize),
    Activate(Option<usize>),
    Open(Option<usize>),
    Back,
    Ignored,
}

#[derive(Debug)]
pub struct InlineMenuNav {
    page: u64,
    scroll: ScrollView,
}

impl InlineMenuNav {
    pub fn new(key: ScrollAreaKey) -> Self { Self { page: 0, scroll: ScrollView::new(key) } }

    pub fn scroll(&self) -> &ScrollView { &self.scroll }
    pub fn scroll_mut(&mut self) -> &mut ScrollView { &mut self.scroll }

    pub fn show_page(&mut self, page: u64) {
        if std::mem::replace(&mut self.page, page) != page { self.scroll = ScrollView::new(self.scroll.key()); }
    }

    pub fn key(key: &KeyPress, focused: Option<usize>, rows: usize) -> InlineMenuKey {
        let last = rows.saturating_sub(1);
        match key.keysym {
            KEYSYM_ESCAPE | KEYSYM_LEFT => InlineMenuKey::Back,
            KEYSYM_DOWN => InlineMenuKey::Focus(focused.map_or(0, |index| (index + 1).min(last))),
            KEYSYM_UP => InlineMenuKey::Focus(focused.map_or(0, |index| index.saturating_sub(1))),
            KEYSYM_HOME => InlineMenuKey::Focus(0),
            KEYSYM_END => InlineMenuKey::Focus(last),
            KEYSYM_RIGHT => InlineMenuKey::Open(focused),
            _ if activation_key(key) => InlineMenuKey::Activate(focused),
            _ => InlineMenuKey::Ignored,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::KeyModifiers;

    fn press(keysym: u32) -> KeyPress { KeyPress { keysym, utf8: String::new(), modifiers: KeyModifiers::default() } }

    #[test]
    fn l6_keys_walk_rows_open_go_back_and_activate_the_focused_row() {
        let walk = |keysym, focused| InlineMenuNav::key(&press(keysym), focused, 4);
        assert_eq!([walk(KEYSYM_DOWN, None), walk(KEYSYM_DOWN, Some(1)), walk(KEYSYM_DOWN, Some(3))],
            [InlineMenuKey::Focus(0), InlineMenuKey::Focus(2), InlineMenuKey::Focus(3)]);
        assert_eq!([walk(KEYSYM_UP, Some(0)), walk(KEYSYM_HOME, Some(2)), walk(KEYSYM_END, None)],
            [InlineMenuKey::Focus(0), InlineMenuKey::Focus(0), InlineMenuKey::Focus(3)]);
        assert_eq!([walk(KEYSYM_LEFT, Some(1)), walk(KEYSYM_ESCAPE, None), walk(KEYSYM_RIGHT, Some(2))],
            [InlineMenuKey::Back, InlineMenuKey::Back, InlineMenuKey::Open(Some(2))]);
        assert_eq!(walk(crate::text_edit::KEYSYM_RETURN, Some(1)), InlineMenuKey::Activate(Some(1)));
        assert_eq!(walk(0x61, Some(1)), InlineMenuKey::Ignored);
    }

    #[test]
    fn l6_show_page_resets_scroll_only_when_the_page_changes() {
        let mut nav = InlineMenuNav::new(ScrollAreaKey(1));
        assert_eq!(nav.scroll().key(), ScrollAreaKey(1));
        nav.scroll_mut().sync_offset(48.0, Some(200.0));
        assert_eq!(nav.scroll().offset_y(), 48.0);
        nav.show_page(0);
        assert_eq!(nav.scroll().offset_y(), 48.0);
        nav.show_page(2);
        assert_eq!(nav.scroll().key(), ScrollAreaKey(1));
        assert_eq!(nav.scroll().offset_y(), 0.0);
    }
}

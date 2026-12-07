use crate::{ScrollAreaKey, ScrollView};
use crate::text_edit::{KEYSYM_DOWN, KEYSYM_END, KEYSYM_ESCAPE, KEYSYM_HOME, KEYSYM_LEFT, KEYSYM_RIGHT, KEYSYM_UP, activation_key};
use crate::{KeyPress, PointerEvent};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum InlineMenuSample {
    Pending,
    Reveal(f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InlineMenuKey {
    Focus(usize),
    Activate(Option<usize>),
    Open(Option<usize>),
    Back,
    Ignored,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InlineMenuRelease<P> {
    Revealed,
    Released(P),
}

#[derive(Clone, Copy, Debug)]
struct InlinePress<P> {
    part: P,
    origin: [f32; 2],
}

#[derive(Debug)]
pub struct InlineMenuNav<P> {
    press: Option<InlinePress<P>>,
    reveal: f32,
    page: u64,
    scroll: ScrollView,
}

impl<P: Copy> InlineMenuNav<P> {
    pub fn new(key: ScrollAreaKey) -> Self { Self { press: None, reveal: 0.0, page: 0, scroll: ScrollView::new(key) } }

    pub fn scroll(&self) -> &ScrollView { &self.scroll }
    pub fn scroll_mut(&mut self) -> &mut ScrollView { &mut self.scroll }

    pub fn reveal(&self) -> f32 { self.reveal }
    pub fn tracking(&self) -> bool { self.press.is_some() }

    pub fn show_page(&mut self, page: u64) {
        if std::mem::replace(&mut self.page, page) != page { self.scroll = ScrollView::new(self.scroll.key()); }
    }

    pub fn press(&mut self, part: P, position: [f32; 2]) {
        self.press = Some(InlinePress { part, origin: position });
    }

    pub fn drag(&mut self, event: &PointerEvent, split: impl FnOnce([f32; 2], bool) -> InlineMenuSample) -> Option<bool> {
        let press = self.press.as_ref()?;
        let delta = [event.pos[0] - press.origin[0], event.pos[1] - press.origin[1]];
        Some(match split(delta, event.moved_past(press.origin)) {
            InlineMenuSample::Reveal(progress) => {
                self.reveal = progress;
                true
            }
            InlineMenuSample::Pending => false,
        })
    }

    pub fn release(&mut self) -> Option<InlineMenuRelease<P>> {
        let press = self.press.take()?;
        Some(if std::mem::take(&mut self.reveal) > 0.0 { InlineMenuRelease::Revealed } else { InlineMenuRelease::Released(press.part) })
    }

    pub fn cancel(&mut self) {
        self.press = None;
        self.reveal = 0.0;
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
        let walk = |keysym, focused| InlineMenuNav::<u8>::key(&press(keysym), focused, 4);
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
    fn l6_a_press_reveals_back_or_releases_its_row_and_cancel_forgets_it() {
        let mut nav = InlineMenuNav::<u8>::new(ScrollAreaKey(1));
        let at = |pos| PointerEvent::touch(1, crate::PointerPhase::Move, pos, [100.0; 2], 0);
        assert_eq!(nav.drag(&at([0.0, 0.0]), |_, _| InlineMenuSample::Pending), None, "a drag without a press is not the menu's");
        nav.press(7, [10.0, 10.0]);
        assert_eq!(nav.drag(&at([12.0, 10.0]), |delta, past_slop| {
            assert_eq!((delta, past_slop), ([2.0, 0.0], false));
            InlineMenuSample::Pending
        }), Some(false));
        assert_eq!(nav.drag(&at([60.0, 10.0]), |_, past_slop| { assert!(past_slop); InlineMenuSample::Reveal(0.4) }), Some(true));
        assert_eq!(nav.reveal(), 0.4);
        assert_eq!(nav.release(), Some(InlineMenuRelease::Revealed));
        assert_eq!(nav.reveal(), 0.0);
        nav.press(3, [10.0, 10.0]);
        assert_eq!(nav.release(), Some(InlineMenuRelease::Released(3)));
        nav.press(4, [10.0, 10.0]);
        nav.cancel();
        assert_eq!(nav.release(), None);
    }
}

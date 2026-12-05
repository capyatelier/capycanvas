use std::num::NonZeroUsize;

use ctk_scene::Rect;
use crate::style::text_measure::{ResidentFontStore, missing_glyphs, shared_resident_fonts};
use parley::{
    Alignment, FontContext, FontFamily, FontFamilyName, GenericFamily, LayoutContext, PlainEditor,
    StyleProperty,
};

use accesskit::{Action, Node, NodeId, Role};

use crate::a11y::{ak_rect, text_run_node};

pub const KEYSYM_BACKSPACE: u32 = 0xff08;
pub const KEYSYM_TAB: u32 = 0xff09;
pub const KEYSYM_ISO_LEFT_TAB: u32 = 0xfe20;
pub const KEYSYM_RETURN: u32 = 0xff0d;
pub const KEYSYM_ESCAPE: u32 = 0xff1b;
pub const KEYSYM_SPACE: u32 = 0x0020;
pub const KEYSYM_HOME: u32 = 0xff50;
pub const KEYSYM_LEFT: u32 = 0xff51;
pub const KEYSYM_UP: u32 = 0xff52;
pub const KEYSYM_RIGHT: u32 = 0xff53;
pub const KEYSYM_DOWN: u32 = 0xff54;
pub const KEYSYM_PAGE_UP: u32 = 0xff55;
pub const KEYSYM_PAGE_DOWN: u32 = 0xff56;
pub const KEYSYM_END: u32 = 0xff57;
pub const KEYSYM_MENU: u32 = 0xff67;
pub const KEYSYM_F10: u32 = 0xffc7;
pub const KEYSYM_KP_ENTER: u32 = 0xff8d;
pub const KEYSYM_DELETE: u32 = 0xffff;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyModifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub logo: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyPress {
    pub keysym: u32,
    pub utf8: String,
    pub modifiers: KeyModifiers,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyRepeat { delay_ns: u64, interval_ns: u64 }
impl KeyRepeat {
    pub fn from_rate(rate_hz: i32, delay_ms: i32) -> Option<Self> {
        (rate_hz > 0 && delay_ms >= 0).then(|| Self { delay_ns: delay_ms as u64 * 1_000_000,
            interval_ns: (1_000_000_000 / rate_hz as u64).max(1) })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyPhase { Down(Option<KeyRepeat>), Repeat }
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyEvent { Press { key: KeyPress, phase: KeyPhase }, End(KeyEnd), Modifiers(KeyModifiers) }
impl From<KeyPress> for KeyEvent {
    fn from(key: KeyPress) -> Self { Self::Press { key, phase: KeyPhase::Down(None) } }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyEnd { Released(u32), Cancel }

pub struct HeldKey { pub press: KeyPress, repeat: Option<(u64, u64)> }
impl HeldKey {
    pub fn new(key: &KeyPress, repeat: Option<KeyRepeat>, now_ns: u64) -> Self {
        Self { press: key.clone(), repeat: repeat.map(|p| (now_ns.saturating_add(p.delay_ns), p.interval_ns)) }
    }
    pub fn deadline(&self) -> Option<u64> { self.repeat.map(|(due, _)| due) }
    pub fn advance(&mut self, now_ns: u64) {
        if let Some((due, interval)) = &mut self.repeat { *due = now_ns.saturating_add(*interval); }
    }
}

pub fn activation_key(key: &KeyPress) -> bool {
    !key.modifiers.ctrl && !key.modifiers.alt && !key.modifiers.logo
        && matches!(key.keysym, KEYSYM_RETURN | KEYSYM_KP_ENTER | KEYSYM_SPACE)
}

pub fn context_menu_key(key: &KeyPress) -> bool {
    !key.modifiers.ctrl && !key.modifiers.alt && !key.modifiers.logo
        && (key.keysym == KEYSYM_MENU || key.keysym == KEYSYM_F10 && key.modifiers.shift)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImeEvent {
    pub delete_before: u32,
    pub delete_after: u32,
    pub commit: Option<String>,
    pub preedit: Option<String>,
    pub preedit_cursor: Option<(i32, i32)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImeCursorState {
    pub enabled: bool,
    pub cursor_rect: Rect,
    pub surrounding_text: String,
    pub cursor_byte: u32,
    pub anchor_byte: u32,
    pub composing: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InlineEditResult {
    Continue,
    Commit(String),
    Cancel,
}

#[derive(Clone, Debug, Default)]
pub struct InlineEditorGeometry {
    pub display_text: String,
    pub selection_rects: Vec<Rect>,
    pub caret_rect: Option<Rect>,
    pub preedit_underline: Option<Rect>,
}

impl InlineEditorGeometry {
    pub fn accessibility(&self, author_id: String, label: &str, bounds: Rect, run_id: NodeId) -> (Node, Node) {
        let run = text_run_node(self.display_text.clone(), bounds);
        let mut input = Node::new(Role::TextInput);
        input.set_author_id(author_id);
        input.set_label(label);
        input.set_value(self.display_text.clone());
        input.set_bounds(ak_rect(bounds));
        input.set_children(vec![run_id]);
        input.add_action(Action::Focus);
        input.add_action(Action::SetValue);
        (input, run)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum EditEnd { Continue, Commit, Cancel, Blur }

pub enum TextEditEvent<'a> {
    Press { rect: Rect, pos: [f32; 2], padding: f32 },
    Key { key: &'a KeyPress, focused: Option<NodeId> },
    SetText(&'a str),
    Ime(&'a ImeEvent),
    Blur(NodeId),
}

pub struct TextEditResult {
    pub end: EditEnd,
    pub committed_change: Option<String>,
    pub focus: Option<NodeId>,
}

pub struct MountedTextEditor {
    editor: Option<Box<InlineTextEditor>>,
    node: std::cell::Cell<Option<NodeId>>,
    rect: std::cell::Cell<Option<Rect>>,
    scale: f32,
    revision: u64,
}

impl Default for MountedTextEditor {
    fn default() -> Self {
        Self { editor: None, node: Default::default(), rect: Default::default(), scale: 1., revision: 0 }
    }
}

impl MountedTextEditor {
    pub fn opened(&self) -> bool { self.editor.is_some() }
    pub fn revision(&self) -> u64 { self.revision }
    pub fn node(&self) -> Option<NodeId> { self.node.get() }
    pub fn editor(&self) -> Option<&InlineTextEditor> { self.editor.as_deref() }
    pub fn active_editor(&self, node: NodeId) -> Option<&InlineTextEditor> {
        (self.node() == Some(node)).then_some(self.editor()).flatten()
    }
    pub fn place(&self, node: NodeId, rect: Option<Rect>) { self.node.set(Some(node)); self.rect.set(rect); }
    pub fn begin(&mut self, text: &str, font_size: f32, scale: f32, rect: Option<Rect>) -> Option<NodeId> {
        self.scale = scale;
        if let Some(rect) = rect { self.rect.set(Some(rect)); }
        let mut editor = InlineTextEditor::new(text, font_size, scale);
        if let Some(rect) = self.rect.get() { editor.set_box_rect(rect, scale); }
        self.editor = Some(Box::new(editor));
        self.bump();
        self.node()
    }
    pub fn close(&mut self) -> Option<Box<InlineTextEditor>> {
        let editor = self.editor.take()?;
        self.bump();
        Some(editor)
    }
    pub fn set_scale(&mut self, scale: f32) {
        if self.scale != scale { self.scale = scale; self.sync(); }
    }
    fn bump(&mut self) { self.revision = self.revision.wrapping_add(1); }
    pub fn sync(&mut self) {
        if self.editor.as_mut().is_some_and(|editor| editor.sync_fonts()) { self.bump(); }
        if let (Some(editor), Some(rect)) = (&mut self.editor, self.rect.get())
            && (editor.box_rect != rect || (editor.scale - self.scale.max(0.5)).abs() > 1e-3)
        { editor.set_box_rect(rect, self.scale); }
    }
    pub fn ime_state(&mut self) -> Option<ImeCursorState> {
        self.sync();
        Some(self.editor.as_mut()?.ime_state())
    }
    pub fn handle(&mut self, event: TextEditEvent<'_>, live: bool) -> Option<TextEditResult> {
        let node = self.node();
        self.sync();
        let editor = self.editor.as_mut()?;
        let (mut focus, mut before) = (None, None);
        let end = match event {
            TextEditEvent::Press { rect, pos, padding } => {
                editor.set_box_rect(rect, self.scale);
                self.rect.set(Some(rect));
                editor.move_to_point(pos, padding);
                focus = node;
                EditEnd::Continue
            }
            TextEditEvent::Key { key, focused } if node == focused && node.is_some()
                && !matches!(key.keysym, KEYSYM_TAB | KEYSYM_ISO_LEFT_TAB) => {
                before = live.then(|| editor.committed_text());
                match editor.handle_key(key) {
                    InlineEditResult::Continue => EditEnd::Continue,
                    InlineEditResult::Commit(_) => EditEnd::Commit,
                    InlineEditResult::Cancel => EditEnd::Cancel,
                }
            }
            TextEditEvent::SetText(text) => {
                before = live.then(|| editor.committed_text());
                editor.set_text_and_select_end(text);
                focus = node;
                EditEnd::Continue
            }
            TextEditEvent::Ime(ime) => {
                before = live.then(|| editor.committed_text());
                editor.apply_ime(ime);
                EditEnd::Continue
            }
            TextEditEvent::Blur(lost) if node == Some(lost) => {
                editor.apply_ime(&ImeEvent::default());
                EditEnd::Blur
            }
            _ => return None,
        };
        let committed_change = before.and_then(|before| {
            let after = editor.committed_text();
            (before != after).then_some(after)
        });
        self.bump();
        Some(TextEditResult { end, committed_change, focus })
    }
}

pub struct InlineTextEditor {
    pub box_rect: Rect,
    scale: f32,
    editor: PlainEditor<()>,
    fonts: std::sync::Arc<ResidentFontStore>,
    font_epoch: u64,
    font_cx: FontContext,
    layout_cx: LayoutContext<()>,
}

impl InlineTextEditor {
    pub fn new(initial_text: &str, font_size: f32, scale: f32) -> Self {
        Self::with_fonts(initial_text, font_size, scale, shared_resident_fonts().clone())
    }

    pub fn with_fonts(initial_text: &str, font_size: f32, scale: f32, fonts: std::sync::Arc<ResidentFontStore>) -> Self {
        let scale = scale.max(0.5);
        let mut editor = PlainEditor::new(font_size);
        editor.set_scale(scale);
        editor.set_alignment(Alignment::Start);
        editor.edit_styles().insert(StyleProperty::FontFamily(
            FontFamily::List(std::borrow::Cow::Borrowed(&[
                FontFamilyName::Generic(GenericFamily::SansSerif),
                FontFamilyName::Generic(GenericFamily::Emoji),
            ])),
        ));
        editor.set_text(initial_text);
        let (resident, font_epoch, _) = fonts.snapshot_font_context();
        let font_cx = if font_epoch == 0 { FontContext::new() } else { resident };
        let mut this = Self {
            box_rect: Rect::new(0.0, 0.0, 120.0, 22.0),
            scale, editor, fonts, font_epoch, font_cx, layout_cx: LayoutContext::new(),
        };
        this.refresh_fonts_for_text();
        this.editor.driver(&mut this.font_cx, &mut this.layout_cx).select_all();
        this
    }

    fn sync_fonts(&mut self) -> bool {
        if self.fonts.epoch() == self.font_epoch { return false; }
        (self.font_cx, self.font_epoch, _) = self.fonts.snapshot_font_context();
        self.editor.set_width(None);
        self.refresh_fonts_for_text();
        true
    }

    fn refresh_fonts_for_text(&mut self) {
        self.editor.driver(&mut self.font_cx, &mut self.layout_cx).refresh_layout();
        if let Some(layout) = self.editor.try_layout() {
            missing_glyphs(layout, self.editor.raw_text(), GenericFamily::SansSerif,
                |query| self.fonts.request_fallback(query));
        }
    }

    pub fn set_box_rect(&mut self, rect: Rect, scale: f32) {
        let scale = scale.max(0.5);
        self.box_rect = rect;
        if (self.scale - scale).abs() > 1e-3 {
            self.scale = scale;
            self.editor.set_scale(scale);
        }
        self.editor.set_width(None);
        self.editor
            .driver(&mut self.font_cx, &mut self.layout_cx)
            .refresh_layout();
    }

    pub fn raw_text(&self) -> &str { self.editor.raw_text() }
    pub fn is_composing(&self) -> bool { self.editor.is_composing() }

    pub fn paint_key(&self) -> impl std::hash::Hash + '_ {
        let selection = self.editor.raw_selection();
        (self.raw_text(), selection.anchor().index(), selection.focus().index(), self.editor.raw_compose())
    }

    pub fn display_text(&self) -> String { self.raw_text().to_owned() }

    pub fn committed_text(&self) -> String {
        self.editor.text().to_string()
    }

    pub fn handle_key(&mut self, key: &KeyPress) -> InlineEditResult {
        match key.keysym {
            KEYSYM_RETURN | KEYSYM_KP_ENTER => {
                if self.editor.is_composing() {
                    return InlineEditResult::Continue;
                }
                return InlineEditResult::Commit(self.committed_text());
            }
            KEYSYM_ESCAPE => {
                if self.editor.is_composing() {
                    self.editor
                        .driver(&mut self.font_cx, &mut self.layout_cx)
                        .clear_compose();
                    return InlineEditResult::Continue;
                }
                return InlineEditResult::Cancel;
            }
            KEYSYM_BACKSPACE => {
                let mut drv = self.editor.driver(&mut self.font_cx, &mut self.layout_cx);
                if key.modifiers.ctrl {
                    drv.backdelete_word();
                } else {
                    drv.backdelete();
                }
            }
            KEYSYM_DELETE => {
                let mut drv = self.editor.driver(&mut self.font_cx, &mut self.layout_cx);
                if key.modifiers.ctrl {
                    drv.delete_word();
                } else {
                    drv.delete();
                }
            }
            KEYSYM_LEFT => {
                let mut drv = self.editor.driver(&mut self.font_cx, &mut self.layout_cx);
                if key.modifiers.shift {
                    drv.select_left();
                } else {
                    drv.move_left();
                }
            }
            KEYSYM_RIGHT => {
                let mut drv = self.editor.driver(&mut self.font_cx, &mut self.layout_cx);
                if key.modifiers.shift {
                    drv.select_right();
                } else {
                    drv.move_right();
                }
            }
            KEYSYM_HOME => {
                let mut drv = self.editor.driver(&mut self.font_cx, &mut self.layout_cx);
                if key.modifiers.shift {
                    drv.select_to_text_start();
                } else {
                    drv.move_to_text_start();
                }
            }
            KEYSYM_END => {
                let mut drv = self.editor.driver(&mut self.font_cx, &mut self.layout_cx);
                if key.modifiers.shift {
                    drv.select_to_text_end();
                } else {
                    drv.move_to_text_end();
                }
            }
            _ => {
                if key.modifiers.ctrl && !key.modifiers.alt && !key.modifiers.logo {
                    if matches!(key.keysym, 0x0061 | 0x0041) {
                        self.editor
                            .driver(&mut self.font_cx, &mut self.layout_cx)
                            .select_all();
                    }
                } else if !key.modifiers.ctrl
                    && !key.modifiers.alt
                    && !key.modifiers.logo
                    && !key.utf8.is_empty()
                    && !key.utf8.chars().all(char::is_control)
                {
                    let filtered: String = key
                        .utf8
                        .chars()
                        .filter(|c| !c.is_control())
                        .collect();
                    if !filtered.is_empty() {
                        self.editor
                            .driver(&mut self.font_cx, &mut self.layout_cx)
                            .insert_or_replace_selection(&filtered);
                    }
                }
            }
        }
        self.refresh_fonts_for_text();
        InlineEditResult::Continue
    }

    pub fn apply_ime(&mut self, ime: &ImeEvent) {
        let mut drv = self.editor.driver(&mut self.font_cx, &mut self.layout_cx);
        drv.clear_compose();
        if let Some(before) = NonZeroUsize::new(ime.delete_before as usize) {
            drv.delete_bytes_before_selection(before);
        }
        if let Some(after) = NonZeroUsize::new(ime.delete_after as usize) {
            drv.delete_bytes_after_selection(after);
        }
        if let Some(commit) = &ime.commit && !commit.is_empty() {
            drv.insert_or_replace_selection(commit);
        }
        if let Some(preedit) = &ime.preedit && !preedit.is_empty() {
            let cursor = ime.preedit_cursor.and_then(|(b, e)| {
                if b < 0 || e < 0 {
                    None
                } else {
                    let start = floor_char_boundary(preedit, (b as usize).min(preedit.len()));
                    let end = floor_char_boundary(preedit, (e as usize).min(preedit.len()));
                    Some((start.min(end), start.max(end)))
                }
            });
            drv.set_compose(preedit, cursor);
        }
        self.refresh_fonts_for_text();
    }

    pub fn move_to_point(&mut self, point: [f32; 2], pad_x: f32) {
        let x = (point[0] - self.box_rect.x - pad_x) * self.scale;
        let y = (point[1] - self.box_rect.y - (self.box_rect.height - 15.0) * 0.5) * self.scale;
        self.editor.driver(&mut self.font_cx, &mut self.layout_cx).move_to_point(x, y);
    }

    pub fn set_text_and_select_end(&mut self, text: &str) {
        self.editor.set_text(text);
        let mut drv = self.editor.driver(&mut self.font_cx, &mut self.layout_cx);
        drv.move_to_text_end();
        self.refresh_fonts_for_text();
    }

    pub fn ime_state(&mut self) -> ImeCursorState {
        self.sync_fonts();
        self.editor
            .driver(&mut self.font_cx, &mut self.layout_cx)
            .refresh_layout();
        let inv_scale = 1.0 / self.scale.max(0.5);
        let area = self.editor.ime_cursor_area();
        let x0 = (area.x0 as f32 * inv_scale).clamp(0.0, self.box_rect.width.max(1.0));
        let x1 = (area.x1 as f32 * inv_scale).clamp(x0, self.box_rect.width.max(1.0));
        let y0 = (area.y0 as f32 * inv_scale).clamp(0.0, self.box_rect.height.max(1.0));
        let y1 = (area.y1 as f32 * inv_scale).clamp(y0, self.box_rect.height.max(1.0));
        let rect = Rect::new(
            self.box_rect.x + x0,
            self.box_rect.y + y0,
            (x1 - x0).max(2.0),
            (y1 - y0).max(self.box_rect.height.min(18.0)).max(2.0),
        );
        let sel = self.editor.raw_selection();
        let committed = self.committed_text();
        let max_b = committed.len();
        let cursor_byte = sel.focus().index().min(max_b) as u32;
        let anchor_byte = sel.anchor().index().min(max_b) as u32;
        ImeCursorState {
            enabled: true,
            cursor_rect: rect,
            surrounding_text: committed,
            cursor_byte,
            anchor_byte,
            composing: self.editor.is_composing(),
        }
    }

    pub fn paint_geometry(&self) -> InlineEditorGeometry { self.paint_geometry_in(self.box_rect) }

    pub fn paint_geometry_in(&self, rect: Rect) -> InlineEditorGeometry {
        let inv_scale = 1.0 / self.scale.max(0.5);
        let max_w = (rect.width - 8.0).max(4.0);
        let box_h = rect.height.max(14.0);
        let selection_rects: Vec<Rect> = self
            .editor
            .selection_geometry()
            .into_iter()
            .filter_map(|(bb, _)| {
                let x = (bb.x0 as f32 * inv_scale).clamp(0.0, max_w);
                let w = ((bb.x1 - bb.x0) as f32 * inv_scale).clamp(0.0, max_w - x);
                let y = (bb.y0 as f32 * inv_scale).clamp(0.0, box_h);
                let h = ((bb.y1 - bb.y0) as f32 * inv_scale).clamp(10.0, box_h - y);
                (w > 0.5).then_some(Rect::new(x, y, w, h))
            })
            .collect();
        let caret_rect = self.editor.cursor_geometry(1.5 * self.scale).map(|bb| {
            let x = (bb.x0 as f32 * inv_scale).clamp(0.0, max_w);
            let y = (bb.y0 as f32 * inv_scale).clamp(0.0, (box_h - 10.0).max(0.0));
            let h = ((bb.y1 - bb.y0) as f32 * inv_scale).clamp(12.0, box_h);
            Rect::new(x, y, 1.5, h)
        });
        let mut preedit_underline = None::<Rect>;
        if let (Some(range), Some(layout)) = (self.editor.raw_compose(), self.editor.try_layout()) {
            let cursor = |index| parley::Cursor::from_byte_index(layout, index,
                if index == self.raw_text().len() { parley::layout::Affinity::Upstream } else { parley::layout::Affinity::Downstream });
            parley::Selection::new(cursor(range.start), cursor(range.end)).geometry_with(layout, |bb, _| {
                let x = (bb.x0 as f32 * inv_scale).clamp(0.0, max_w);
                let right = (bb.x1 as f32 * inv_scale).clamp(x, max_w);
                let mark = Rect::new(x, (box_h - 3.0).max(2.0), (right - x).max(1.0), 1.5);
                preedit_underline = Some(preedit_underline.map_or(mark, |existing| existing.union(mark)));
            });
        }
        InlineEditorGeometry {
            display_text: self.display_text(),
            selection_rects,
            caret_rect,
            preedit_underline,
        }
    }
}

fn floor_char_boundary(s: &str, mut index: usize) -> usize {
    index = index.min(s.len());
    while index > 0 && !s.is_char_boundary(index) {
        index -= 1;
    }
    index
}

#[cfg(test)]
mod context_menu_keys {
    use super::*;

    #[test]
    fn mounted_editor_rejects_unfocused_key_and_keeps_preedit_escape_local() {
        let mut editor = MountedTextEditor::default();
        let node = NodeId(7);
        let rect = Rect::new(12., 16., 160., 28.);
        let escape = KeyPress { keysym: KEYSYM_ESCAPE, utf8: String::new(), modifiers: Default::default() };
        editor.place(node, Some(rect));
        assert_eq!(editor.begin("original", 14., 1., None), Some(node));
        let preedit = ImeEvent { preedit: Some("仮".into()), ..Default::default() };
        assert!(editor.handle(TextEditEvent::Ime(&preedit), false).is_some());
        assert!(editor.editor().unwrap().is_composing());
        assert!(editor.handle(TextEditEvent::Key { key: &escape, focused: Some(NodeId(8)) }, false).is_none());
        assert!(editor.editor().unwrap().is_composing());
        assert!(editor.handle(TextEditEvent::Key { key: &escape, focused: Some(node) }, false).unwrap().end == EditEnd::Continue);
        assert!(!editor.editor().unwrap().is_composing());
        assert!(editor.handle(TextEditEvent::Key { key: &escape, focused: Some(node) }, false).unwrap().end == EditEnd::Cancel);
        assert!(editor.handle(TextEditEvent::Blur(NodeId(8)), false).is_none());
        assert_eq!(editor.handle(TextEditEvent::SetText("changed"), true).unwrap().committed_change.as_deref(), Some("changed"));
        assert!(editor.handle(TextEditEvent::Blur(node), false).unwrap().end == EditEnd::Blur);
        assert_eq!(editor.close().unwrap().committed_text(), "changed");
        assert!(!editor.opened());
    }

    #[test]
    fn context_menu_and_shift_f10_are_distinct_from_other_shortcuts() {
        let key = |keysym, modifiers| KeyPress { keysym, utf8: String::new(), modifiers };
        assert!(context_menu_key(&key(KEYSYM_MENU, KeyModifiers::default())));
        assert!(context_menu_key(&key(KEYSYM_F10, KeyModifiers { shift: true, ..Default::default() })));
        assert!(!context_menu_key(&key(KEYSYM_F10, KeyModifiers::default())));
        assert!(!context_menu_key(&key(KEYSYM_MENU, KeyModifiers { ctrl: true, ..Default::default() })));
    }
}

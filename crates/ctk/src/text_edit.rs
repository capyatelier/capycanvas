use std::num::NonZeroUsize;

use ctk_scene::Rect;
use crate::style::text_measure::{ResidentFontStore, missing_glyphs, shared_resident_fonts};
use parley::{
    Alignment, FontContext, FontFamily, FontFamilyName, GenericFamily, LayoutContext, PlainEditor,
    StyleProperty,
};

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
pub const KEYSYM_INSERT: u32 = 0xff63;
pub const KEYSYM_MENU: u32 = 0xff67;
pub const KEYSYM_F2: u32 = 0xffbf;
pub const KEYSYM_F10: u32 = 0xffc7;
pub const KEYSYM_KP_ENTER: u32 = 0xff8d;
pub const KEYSYM_DELETE: u32 = 0xffff;
pub const KEYSYM_SHIFT_L: u32 = 0xffe1;
pub const KEYSYM_CONTROL_L: u32 = 0xffe3;
pub const KEYSYM_ALT_L: u32 = 0xffe9;
pub const KEYSYM_SUPER_L: u32 = 0xffeb;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PrimaryModifier {
    #[default]
    Control,
    Command,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct KeyModifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub logo: bool,
    pub primary_modifier: PrimaryModifier,
}

impl KeyModifiers {
    pub fn primary(&self) -> bool {
        match self.primary_modifier {
            PrimaryModifier::Control => self.ctrl,
            PrimaryModifier::Command => self.logo,
        }
    }

    pub fn primary_chord(&self) -> bool { self.alone(self.primary()) }

    pub fn word_chord(&self) -> bool { self.alone(self.word()) }

    pub fn word(&self) -> bool {
        match self.primary_modifier {
            PrimaryModifier::Control => self.ctrl,
            PrimaryModifier::Command => self.alt,
        }
    }

    pub fn shortcut(&self) -> bool { self.ctrl || self.logo }

    pub fn chorded(&self) -> bool { self.ctrl || self.alt || self.logo }

    pub fn alt_graph(&self) -> bool { self.ctrl && self.alt && !self.logo }

    pub fn zoom_wheel(&self) -> bool { self.ctrl }

    pub fn press_primary(primary_modifier: PrimaryModifier) -> Self {
        let held = Self { primary_modifier, ..Self::default() };
        match primary_modifier {
            PrimaryModifier::Control => Self { ctrl: true, ..held },
            PrimaryModifier::Command => Self { logo: true, ..held },
        }
    }

    pub fn press_word(primary_modifier: PrimaryModifier) -> Self {
        let held = Self { primary_modifier, ..Self::default() };
        match primary_modifier {
            PrimaryModifier::Control => Self { ctrl: true, ..held },
            PrimaryModifier::Command => Self { alt: true, ..held },
        }
    }

    fn alone(&self, held: bool) -> bool { held && u8::from(self.ctrl) + u8::from(self.alt) + u8::from(self.logo) == 1 }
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ModifierReports { state_before_key: [bool; 4] }
impl ModifierReports {
    pub fn held_after(&mut self, keysym: u32, pressed: bool, mut reported: KeyModifiers) -> KeyModifiers {
        let Some(family) = ModifierKeys::family(keysym) else { return reported };
        let held = &mut *[&mut reported.shift, &mut reported.ctrl, &mut reported.alt, &mut reported.logo][family];
        let state_before_key = &mut self.state_before_key[family];
        if pressed {
            *state_before_key |= !*held;
            *held = true;
        } else if std::mem::take(state_before_key) {
            *held = false;
        }
        reported
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ModifierKeys { held: [bool; 4] }
impl ModifierKeys {
    const KEYSYMS: [u32; 4] = [KEYSYM_SHIFT_L, KEYSYM_CONTROL_L, KEYSYM_ALT_L, KEYSYM_SUPER_L];

    pub fn route(&mut self, key: KeyEvent, mut deliver: impl FnMut(KeyEvent)) {
        match key {
            KeyEvent::Modifiers(modifiers) => {
                deliver(key);
                for (family, held) in [modifiers.shift, modifiers.ctrl, modifiers.alt, modifiers.logo].into_iter().enumerate() {
                    self.hold(family, held, modifiers, &mut deliver);
                }
            }
            KeyEvent::Press { key: press, phase } => match Self::family(press.keysym) {
                Some(family) => self.hold(family, true, press.modifiers, &mut deliver),
                None => deliver(KeyEvent::Press { key: press, phase }),
            },
            KeyEvent::End(KeyEnd::Released(keysym)) => match Self::family(keysym) {
                Some(family) => self.hold(family, false, KeyModifiers::default(), &mut deliver),
                None => deliver(key),
            },
            KeyEvent::End(KeyEnd::Cancel) => {
                self.release_all();
                deliver(key);
            }
        }
    }

    pub fn release_all(&mut self) { self.held = [false; 4]; }

    fn family(keysym: u32) -> Option<usize> {
        match keysym {
            0xffe1 | 0xffe2 => Some(0),
            0xffe3 | 0xffe4 => Some(1),
            0xffe9 | 0xffea => Some(2),
            0xffe7 | 0xffe8 | 0xffeb | 0xffec => Some(3),
            _ => None,
        }
    }

    fn hold(&mut self, family: usize, held: bool, modifiers: KeyModifiers, deliver: &mut impl FnMut(KeyEvent)) {
        if std::mem::replace(&mut self.held[family], held) == held { return; }
        let keysym = Self::KEYSYMS[family];
        deliver(if held { KeyPress { keysym, utf8: String::new(), modifiers }.into() } else { KeyEvent::End(KeyEnd::Released(keysym)) });
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyName {
    pub name: String,
    pub latin: Option<String>,
}

impl KeyPress {
    pub fn is_modifier(&self) -> bool {
        matches!(self.keysym, 0xffe1..=0xffee | 0xfe03 | 0xff7f)
    }

    pub fn name(&self) -> Option<KeyName> {
        let named = |name: &str| Some(KeyName { name: name.into(), latin: None });
        let character = |c: char| (!c.is_control()).then(|| KeyName { name: c.into(), latin: None });
        match self.keysym {
            0xffe1 => named("Shift_L"),
            0xffe2 => named("Shift_R"),
            0xffe3 => named("Control_L"),
            0xffe4 => named("Control_R"),
            0xffe5 => named("Caps_Lock"),
            0xffe6 => named("Shift_Lock"),
            0xffe7 => named("Meta_L"),
            0xffe8 => named("Meta_R"),
            0xffe9 => named("Alt_L"),
            0xffea => named("Alt_R"),
            0xffeb => named("Super_L"),
            0xffec => named("Super_R"),
            0xffed => named("Hyper_L"),
            0xffee => named("Hyper_R"),
            KEYSYM_BACKSPACE => named("Backspace"),
            KEYSYM_TAB | KEYSYM_ISO_LEFT_TAB => named("Tab"),
            KEYSYM_RETURN | KEYSYM_KP_ENTER => named("Enter"),
            KEYSYM_ESCAPE => named("Escape"),
            KEYSYM_HOME => named("Home"),
            KEYSYM_LEFT => named("ArrowLeft"),
            KEYSYM_UP => named("ArrowUp"),
            KEYSYM_RIGHT => named("ArrowRight"),
            KEYSYM_DOWN => named("ArrowDown"),
            KEYSYM_PAGE_UP => named("PageUp"),
            KEYSYM_PAGE_DOWN => named("PageDown"),
            KEYSYM_END => named("End"),
            0xff63 => named("Insert"),
            KEYSYM_DELETE => named("Delete"),
            0x1008ff11 => named("XF86AudioLowerVolume"),
            0x1008ff12 => named("XF86AudioMute"),
            0x1008ff13 => named("XF86AudioRaiseVolume"),
            0x1008ff14 => named("XF86AudioPlay"),
            0x1008ff16 => named("XF86AudioPrev"),
            0x1008ff17 => named("XF86AudioNext"),
            0x1008ff31 => named("XF86AudioPause"),
            0xffbe..=0xffe0 => Some(KeyName { name: format!("F{}", self.keysym - 0xffbe + 1), latin: None }),
            0xffab => named("+"),
            0xffad => named("-"),
            0xffb0..=0xffb9 => character(char::from(b'0' + (self.keysym - 0xffb0) as u8)),
            0x0020..=0x007e => {
                let ascii = char::from(self.keysym as u8).to_string();
                Some(if !self.utf8.is_empty() && !self.modifiers.chorded() {
                    KeyName { name: self.utf8.clone(), latin: Some(ascii) }
                } else {
                    KeyName { name: ascii, latin: None }
                })
            }
            0x0100_0000..=0x0110_ffff => character(char::from_u32(self.keysym - 0x0100_0000)?),
            0xfe01..=0xfe34 => None,
            keysym => self.utf8.chars().next().or_else(|| char::from_u32(keysym).filter(|_| keysym < 0xff00)).and_then(character),
        }
    }
}

pub const PAGE_STEPS: f64 = 10.0;

fn keysym_char(keysym: u32) -> Option<char> {
    match keysym {
        0x0100_0000..=0x0110_ffff => char::from_u32(keysym - 0x0100_0000),
        0x0020..=0x00ff => char::from_u32(keysym),
        _ => None,
    }
}

pub fn keysym_eq_ignore_case(a: u32, b: u32) -> bool {
    a == b
        || keysym_char(a)
            .zip(keysym_char(b))
            .is_some_and(|(ca, cb)| ca.to_lowercase().eq(cb.to_lowercase()))
}

pub fn slider_key_steps(key: &KeyPress) -> Option<f64> {
    match key.keysym {
        KEYSYM_RIGHT | KEYSYM_UP => Some(1.0),
        KEYSYM_LEFT | KEYSYM_DOWN => Some(-1.0),
        KEYSYM_PAGE_UP => Some(PAGE_STEPS),
        KEYSYM_PAGE_DOWN => Some(-PAGE_STEPS),
        _ => None,
    }
}

pub fn activation_key(key: &KeyPress) -> bool {
    !key.modifiers.chorded()
        && matches!(key.keysym, KEYSYM_RETURN | KEYSYM_KP_ENTER | KEYSYM_SPACE)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipboardCommand { Copy, Cut, Paste }

pub fn clipboard_command(key: &KeyPress) -> Option<ClipboardCommand> {
    let modifiers = key.modifiers;
    if modifiers.alt { return None; }
    match (key.keysym, modifiers.primary_chord(), modifiers.shift) {
        (KEYSYM_INSERT, true, false) => return Some(ClipboardCommand::Copy),
        (KEYSYM_INSERT, false, true) => return Some(ClipboardCommand::Paste),
        (KEYSYM_DELETE, false, true) => return Some(ClipboardCommand::Cut),
        (_, false, _) => return None,
        _ => {}
    }
    match key.keysym {
        0x0063 | 0x0043 => Some(ClipboardCommand::Copy),
        0x0078 | 0x0058 => Some(ClipboardCommand::Cut),
        0x0076 | 0x0056 => Some(ClipboardCommand::Paste),
        _ => None,
    }
}

pub fn shortcut_search_key(key: &KeyPress) -> bool {
    let Some(KeyName { name, .. }) = key.name() else { return false };
    let m = key.modifiers;
    let named = name.strip_prefix('F').is_some_and(|n| n.parse::<u8>().is_ok()) || name.starts_with("XF86");
    let name = name.to_ascii_lowercase();
    let selects_all = m.primary_chord() && name == "a";
    let moves = (m.primary_chord() || m.word_chord()) && matches!(name.as_str(), "backspace" | "delete" | "arrowleft" | "arrowright" | "home" | "end");
    let edits = clipboard_command(key).is_some() || !m.shift && (selects_all || moves);
    (m.chorded() || named) && !matches!(key.keysym, 0xffe1..=0xffee) && !edits
}

pub fn context_menu_key(key: &KeyPress) -> bool {
    !key.modifiers.chorded()
        && (key.keysym == KEYSYM_MENU || key.keysym == KEYSYM_F10 && key.modifiers.shift)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImeEvent {
    pub delete_before: u32,
    pub delete_after: u32,
    pub commit: Option<String>,
    pub preedit: Option<String>,
    pub preedit_cursor: Option<(i32, i32)>,
    pub selection: Option<(u32, u32)>,
    pub dropped: bool,
    pub reset_seq: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ImeCursorState {
    pub enabled: bool,
    pub cursor_rect: Rect,
    pub surrounding_text: String,
    pub cursor_byte: u32,
    pub anchor_byte: u32,
    pub composing: bool,
    pub vertical: bool,
    pub reset_seq: u64,
    pub purpose: crate::TextFieldKind,
    pub keyboard_request: u64,
}

pub fn next_keyboard_request() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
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
    pub scroll_x: f32,
    pub text_width: f32,
    pub is_rtl: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct EditSnapshot {
    text: String,
    anchor: usize,
    focus: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TypingBurst {
    start: usize,
    anchor: usize,
    focus: usize,
}

#[derive(Default)]
struct EditHistory {
    undo: Vec<EditSnapshot>,
    redo: Vec<EditSnapshot>,
    typing: Option<TypingBurst>,
}

impl EditHistory {
    fn carry_selection(&mut self, before: &EditSnapshot, anchor: usize, focus: usize) {
        if let Some(burst) = self.typing.as_mut().filter(|burst| burst.anchor == before.anchor && burst.focus == before.focus) {
            let (from, to) = (anchor.min(focus), anchor.max(focus));
            let end = before.anchor.max(before.focus);
            if from < to && from >= burst.start && to == end {
                (burst.anchor, burst.focus) = (anchor, focus);
            }
        }
    }

    fn continues_selection(&self, before: &EditSnapshot) -> bool {
        before.anchor != before.focus
            && self.typing.is_some_and(|burst| burst.anchor == before.anchor && burst.focus == before.focus)
    }

    fn record(&mut self, before: EditSnapshot, after: &EditSnapshot, typing: bool) {
        if before.text == after.text { return; }
        let continues_typing = typing
            && self.typing.is_some_and(|burst| burst.anchor == before.anchor && burst.focus == before.focus);
        if !continues_typing { self.undo.push(before.clone()); }
        self.redo.clear();
        self.typing = typing.then(|| {
            let start = match self.typing.filter(|_| continues_typing) {
                Some(burst) => burst.start.min(after.focus),
                None => before.anchor.min(before.focus).min(after.focus),
            };
            TypingBurst { start, anchor: after.anchor, focus: after.focus }
        });
    }

    fn step(&mut self, redo: bool, current: EditSnapshot) -> Option<EditSnapshot> {
        let (from, to) = if redo { (&mut self.redo, &mut self.undo) } else { (&mut self.undo, &mut self.redo) };
        let target = from.pop()?;
        to.push(current);
        self.typing = None;
        Some(target)
    }
}

fn history_command(key: &KeyPress) -> Option<bool> {
    let modifiers = key.modifiers;
    if !modifiers.primary_chord() { return None; }
    match key.keysym {
        0x007a | 0x005a => Some(modifiers.shift),
        0x0079 | 0x0059 if !modifiers.shift => Some(true),
        _ => None,
    }
}

pub fn typed_text(key: &KeyPress) -> Option<String> {
    let modifiers = key.modifiers;
    if modifiers.chorded() { return None; }
    let text: String = key.utf8.chars().filter(|c| !c.is_control()).collect();
    (!text.is_empty()).then_some(text)
}

pub struct InlineTextEditor {
    pub box_rect: Rect,
    scale: f32,
    scroll_x: std::cell::Cell<f32>,
    editor: PlainEditor<()>,
    history: EditHistory,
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
        editor.edit_styles().insert(StyleProperty::Locale(fonts.locale()));
        editor.set_text(initial_text);
        let has_fonts = fonts.has_fonts();
        let (resident, font_epoch, _) = fonts.snapshot_font_context();
        let font_cx = if has_fonts { resident } else { FontContext::new() };
        let mut this = Self {
            box_rect: Rect::new(0.0, 0.0, 120.0, 22.0),
            scale, scroll_x: std::cell::Cell::new(0.0), editor, history: EditHistory::default(), fonts, font_epoch, font_cx, layout_cx: LayoutContext::new(),
        };
        this.refresh_fonts_for_text();
        this.editor.driver(&mut this.font_cx, &mut this.layout_cx).select_all();
        this
    }

    pub(crate) fn sync_fonts(&mut self) -> bool {
        if self.fonts.epoch() == self.font_epoch { return false; }
        let has_fonts = self.fonts.has_fonts();
        let (resident, font_epoch, _) = self.fonts.snapshot_font_context();
        self.font_epoch = font_epoch;
        if has_fonts {
            self.font_cx = resident;
        }
        self.editor.edit_styles().insert(StyleProperty::Locale(self.fonts.locale()));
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

    pub fn selected_text(&self) -> Option<&str> { self.editor.selected_text() }

    pub fn delete_selection(&mut self) {
        let before = self.snapshot();
        self.editor.driver(&mut self.font_cx, &mut self.layout_cx).delete_selection();
        self.record(before, false);
        self.refresh_fonts_for_text();
    }

    fn snapshot(&self) -> EditSnapshot {
        let text = self.committed_text();
        let selection = self.editor.raw_selection();
        let clamp = |index: usize| floor_char_boundary(&text, index);
        EditSnapshot { anchor: clamp(selection.anchor().index()), focus: clamp(selection.focus().index()), text }
    }

    fn record(&mut self, before: EditSnapshot, typing: bool) {
        let after = self.snapshot();
        self.history.record(before, &after, typing);
    }

    fn restore(&mut self, snapshot: EditSnapshot) {
        self.editor.set_text(&snapshot.text);
        self.editor.driver(&mut self.font_cx, &mut self.layout_cx).select_byte_range(snapshot.anchor, snapshot.focus);
        self.refresh_fonts_for_text();
    }

    pub fn handle_key(&mut self, key: &KeyPress) -> InlineEditResult {
        if let Some(redo) = history_command(key) {
            if self.editor.is_composing() {
                if !redo {
                    self.editor.driver(&mut self.font_cx, &mut self.layout_cx).clear_compose();
                }
            } else if let Some(target) = self.history.step(redo, self.snapshot()) {
                self.restore(target);
            }
            return InlineEditResult::Continue;
        }
        let before = self.snapshot();
        let result = self.apply_key(key);
        if result == InlineEditResult::Continue { self.record(before, typed_text(key).is_some()); }
        result
    }

    fn apply_key(&mut self, key: &KeyPress) -> InlineEditResult {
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
                if key.modifiers.word() {
                    drv.backdelete_word();
                } else {
                    drv.backdelete();
                }
            }
            KEYSYM_DELETE => {
                let mut drv = self.editor.driver(&mut self.font_cx, &mut self.layout_cx);
                if key.modifiers.word() {
                    drv.delete_word();
                } else {
                    drv.delete();
                }
            }
            KEYSYM_LEFT => {
                let mut drv = self.editor.driver(&mut self.font_cx, &mut self.layout_cx);
                match (key.modifiers.shift, key.modifiers.word()) {
                    (true, true) => drv.select_word_left(),
                    (true, false) => drv.select_left(),
                    (false, true) => drv.move_word_left(),
                    (false, false) => drv.move_left(),
                }
            }
            KEYSYM_RIGHT => {
                let mut drv = self.editor.driver(&mut self.font_cx, &mut self.layout_cx);
                match (key.modifiers.shift, key.modifiers.word()) {
                    (true, true) => drv.select_word_right(),
                    (true, false) => drv.select_right(),
                    (false, true) => drv.move_word_right(),
                    (false, false) => drv.move_right(),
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
                if key.modifiers.primary_chord() {
                    if matches!(key.keysym, 0x0061 | 0x0041) {
                        self.editor
                            .driver(&mut self.font_cx, &mut self.layout_cx)
                            .select_all();
                    }
                } else if let Some(text) = typed_text(key) {
                    self.editor
                        .driver(&mut self.font_cx, &mut self.layout_cx)
                        .insert_or_replace_selection(&text);
                }
            }
        }
        self.refresh_fonts_for_text();
        InlineEditResult::Continue
    }

    pub fn apply_ime(&mut self, ime: &ImeEvent) {
        if ime.dropped {
            let Some(range) = self.editor.raw_compose().clone() else { return };
            let text = self.editor.raw_text()[range].to_owned();
            let before = self.snapshot();
            let mut drv = self.editor.driver(&mut self.font_cx, &mut self.layout_cx);
            drv.clear_compose();
            drv.insert_or_replace_selection(&text);
            self.record(before, false);
            self.refresh_fonts_for_text();
            return;
        }
        if let Some((anchor, focus)) = ime.selection {
            let before = self.snapshot();
            let committed = self.committed_text();
            let anchor = floor_char_boundary(&committed, anchor as usize);
            let focus = floor_char_boundary(&committed, focus as usize);
            let mut drv = self.editor.driver(&mut self.font_cx, &mut self.layout_cx);
            drv.clear_compose();
            drv.select_byte_range(anchor, focus);
            self.history.carry_selection(&before, anchor, focus);
            return;
        }
        let before = self.snapshot();
        let typing = ime.commit.as_deref().is_some_and(|commit| !commit.is_empty() || self.history.continues_selection(&before));
        let mut drv = self.editor.driver(&mut self.font_cx, &mut self.layout_cx);
        drv.clear_compose();
        if let Some(before) = NonZeroUsize::new(ime.delete_before as usize) {
            drv.delete_bytes_before_selection(before);
        }
        if let Some(after) = NonZeroUsize::new(ime.delete_after as usize) {
            drv.delete_bytes_after_selection(after);
        }
        if let Some(raw_commit) = ime.commit.as_deref() {
            let commit = raw_commit.replace(char::is_control, "");
            if raw_commit.is_empty() {
                drv.delete_selection();
            } else if !commit.is_empty() {
                drv.insert_or_replace_selection(&commit);
            }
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
        self.record(before, typing);
        self.refresh_fonts_for_text();
    }

    fn layout_point(&self, point: [f32; 2]) -> (f32, f32) {
        ((point[0] - self.box_rect.x + self.scroll_x.get()) * self.scale, (point[1] - self.box_rect.y).max(0.0) * self.scale)
    }

    fn text_width(&self) -> f32 {
        self.editor.try_layout().map_or(0.0, |layout| layout.full_width() / self.scale.max(0.5))
    }

    fn reveal_caret(&self, width: f32) -> f32 {
        const CARET_ROOM: f32 = 2.0;
        let inv_scale = 1.0 / self.scale.max(0.5);
        let caret = self.editor.cursor_geometry(1.0).map_or(0.0, |bb| bb.x0 as f32 * inv_scale);
        let max_scroll = (self.text_width() + CARET_ROOM - width).max(0.0);
        let scroll = self.scroll_x.get().min(caret).max(caret + CARET_ROOM - width).clamp(0.0, max_scroll);
        self.scroll_x.set(scroll);
        scroll
    }

    pub fn move_to_point(&mut self, point: [f32; 2]) {
        let (x, y) = self.layout_point(point);
        self.editor.driver(&mut self.font_cx, &mut self.layout_cx).move_to_point(x, y);
    }

    pub fn extend_to_point(&mut self, point: [f32; 2]) {
        let (x, y) = self.layout_point(point);
        self.editor.driver(&mut self.font_cx, &mut self.layout_cx).extend_selection_to_point(x, y);
    }

    pub fn select_word_at(&mut self, point: [f32; 2]) {
        let (x, y) = self.layout_point(point);
        self.editor.driver(&mut self.font_cx, &mut self.layout_cx).select_word_at_point(x, y);
    }

    pub fn select_line_at(&mut self, point: [f32; 2]) {
        let (x, y) = self.layout_point(point);
        self.editor.driver(&mut self.font_cx, &mut self.layout_cx).select_line_at_point(x, y);
    }

    pub fn move_to_text_end(&mut self) {
        self.editor.driver(&mut self.font_cx, &mut self.layout_cx).move_to_text_end();
    }

    pub fn set_text_and_select_end(&mut self, text: &str) {
        self.history = EditHistory::default();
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
        let scroll = self.reveal_caret(self.box_rect.width);
        let x0 = (area.x0 as f32 * inv_scale - scroll).clamp(0.0, self.box_rect.width.max(1.0));
        let x1 = (area.x1 as f32 * inv_scale - scroll).clamp(x0, self.box_rect.width.max(1.0));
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
        let (focus, anchor) = self.editor.raw_compose().as_ref().map_or((sel.focus().index(), sel.anchor().index()), |range| (range.start, range.start));
        let cursor_byte = focus.min(max_b) as u32;
        let anchor_byte = anchor.min(max_b) as u32;
        ImeCursorState {
            enabled: true,
            cursor_rect: rect,
            surrounding_text: committed,
            cursor_byte,
            anchor_byte,
            composing: self.editor.is_composing(),
            vertical: false,
            reset_seq: 0,
            purpose: crate::TextFieldKind::Text,
            keyboard_request: 0,
        }
    }

    pub fn character_spans(&self) -> Vec<(f32, f32)> {
        let Some(layout) = self.editor.try_layout() else { return Vec::new() };
        let text = self.raw_text();
        let inv_scale = 1.0 / self.scale.max(0.5);
        let scroll_x = self.scroll_x.get();
        let mut spans = vec![(0.0, 0.0); text.len()];
        for line in layout.lines() {
            let mut left = line.metrics().offset + line.metrics().inline_min_coord;
            for cluster in line.runs().flat_map(|run| run.visual_clusters()) {
                let (range, advance) = (cluster.text_range(), cluster.advance());
                let x = left * inv_scale - scroll_x;
                spans[floor_char_boundary(text, range.end - 1)].1 = advance * inv_scale;
                spans[range].iter_mut().for_each(|span| span.0 = x);
                left += advance;
            }
        }
        text.char_indices().map(|(start, _)| spans[start]).collect()
    }

    pub fn selection_characters(&self) -> (usize, usize) {
        let text = self.raw_text();
        let selection = self.editor.raw_selection();
        let chars = |index: usize| text[..floor_char_boundary(text, index)].chars().count();
        (chars(selection.anchor().index()), chars(selection.focus().index()))
    }

    pub fn paint_geometry(&self, line: Rect) -> InlineEditorGeometry {
        let inv_scale = 1.0 / self.scale.max(0.5);
        let max_w = line.width.max(4.0);
        let box_h = line.height.max(14.0);
        let scroll_x = self.reveal_caret(max_w);
        let selection_rects: Vec<Rect> = self
            .editor
            .selection_geometry()
            .into_iter()
            .filter_map(|(bb, _)| {
                let x = (bb.x0 as f32 * inv_scale - scroll_x).clamp(0.0, max_w);
                let w = (bb.x1 as f32 * inv_scale - scroll_x).clamp(0.0, max_w) - x;
                let y = (bb.y0 as f32 * inv_scale).clamp(0.0, box_h);
                let h = ((bb.y1 - bb.y0) as f32 * inv_scale).clamp(10.0, box_h - y);
                (w > 0.5).then_some(Rect::new(x, y, w, h))
            })
            .collect();
        let caret_rect = self.editor.cursor_geometry(1.5 * self.scale).map(|bb| {
            let x = (bb.x0 as f32 * inv_scale - scroll_x).clamp(0.0, max_w);
            let y = (bb.y0 as f32 * inv_scale).clamp(0.0, (box_h - 10.0).max(0.0));
            let h = ((bb.y1 - bb.y0) as f32 * inv_scale).clamp(12.0, box_h);
            Rect::new(x, y, 1.5, h)
        });
        let mut preedit_underline = None::<Rect>;
        if let (Some(range), Some(layout)) = (self.editor.raw_compose(), self.editor.try_layout()) {
            let cursor = |index| parley::Cursor::from_byte_index(layout, index,
                if index == self.raw_text().len() { parley::layout::Affinity::Upstream } else { parley::layout::Affinity::Downstream });
            parley::Selection::new(cursor(range.start), cursor(range.end)).geometry_with(layout, |bb, _| {
                let x = (bb.x0 as f32 * inv_scale - scroll_x).clamp(0.0, max_w);
                let right = (bb.x1 as f32 * inv_scale - scroll_x).clamp(x, max_w);
                let mark = Rect::new(x, (box_h - 3.0).max(2.0), (right - x).max(1.0), 1.5);
                preedit_underline = Some(preedit_underline.map_or(mark, |existing| existing.union(mark)));
            });
        }
        InlineEditorGeometry {
            display_text: self.display_text(),
            selection_rects,
            caret_rect,
            preedit_underline,
            scroll_x,
            text_width: self.text_width(),
            is_rtl: self.editor.try_layout().is_some_and(|layout| layout.is_rtl()),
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
    fn modifier_keys_reach_the_app_once_whether_a_shell_reports_state_or_keys() {
        let routed = |keys: &mut ModifierKeys, events: Vec<KeyEvent>| {
            let mut out = Vec::new();
            for event in events { keys.route(event, |key| out.push(key)); }
            out.into_iter().map(|key| match key {
                KeyEvent::Press { key, .. } => format!("+{}", key.name().map_or(key.keysym.to_string(), |name| name.name)),
                KeyEvent::End(KeyEnd::Released(keysym)) => format!("-{keysym:#x}"),
                KeyEvent::End(KeyEnd::Cancel) => "cancel".into(),
                KeyEvent::Modifiers(m) => format!("m{}{}{}{}", u8::from(m.shift), u8::from(m.ctrl), u8::from(m.alt), u8::from(m.logo)),
            }).collect::<Vec<_>>()
        };
        let press = |keysym, modifiers| KeyEvent::from(KeyPress { keysym, utf8: String::new(), modifiers });
        let held = KeyEvent::Modifiers;
        let none = KeyModifiers::default();
        let alt = KeyModifiers { alt: true, ..none };
        let mut state_only = ModifierKeys::default();
        assert_eq!(routed(&mut state_only, vec![held(alt), press(0x20, alt), KeyEvent::End(KeyEnd::Released(0x20)), held(none)]),
            ["m0010", "+Alt_L", "+ ", "-0x20", "m0000", "-0xffe9"]);
        let mut keys_and_state = ModifierKeys::default();
        assert_eq!(routed(&mut keys_and_state, vec![press(0xffea, none), held(alt), press(0xffea, alt), KeyEvent::End(KeyEnd::Released(0xffea)), held(none)]),
            ["+Alt_L", "m0010", "-0xffe9", "m0000"]);
        assert_eq!(routed(&mut keys_and_state, vec![held(alt), KeyEvent::End(KeyEnd::Cancel), held(alt)]),
            ["m0010", "+Alt_L", "cancel", "m0010", "+Alt_L"]);
        keys_and_state.release_all();
        let all = KeyModifiers { shift: true, ctrl: true, alt: true, logo: true, ..none };
        assert_eq!(routed(&mut keys_and_state, vec![held(all)]), ["m1111", "+Shift_L", "+Control_L", "+Alt_L", "+Super_L"]);
        assert_eq!(routed(&mut ModifierKeys::default(), vec![press(0xffe7, none), held(KeyModifiers { logo: true, ..none }), press(0xffed, none)]),
            ["+Super_L", "m0001", "+Hyper_L"]);
    }

    #[test]
    fn a_modifier_ends_with_its_key_when_a_keyboard_reports_the_state_before_the_key() {
        let shift = KeyModifiers { shift: true, ..KeyModifiers::default() };
        let after = |keys: &[(bool, bool)]| {
            let mut reports = ModifierReports::default();
            keys.iter().map(|&(pressed, shift)| reports.held_after(KEYSYM_SHIFT_L, pressed, KeyModifiers { shift, ..KeyModifiers::default() }).shift).collect::<Vec<_>>()
        };
        assert_eq!(after(&[(true, true), (false, false)]), [true, false], "a real keyboard");
        assert_eq!(after(&[(true, false), (false, true)]), [true, false], "one tap on the Shift of Android's keyboard");
        assert_eq!(after(&[(true, false), (false, true), (true, true), (false, false)]), [true, false, true, false], "two taps turn its caps lock on");
        assert_eq!(after(&[(true, false), (true, true), (false, true)]), [true, true, false], "a key that repeats while it is held");
        assert_eq!(after(&[(true, true), (false, true)]), [true, true], "sticky keys keep Shift after it is released");
        assert_eq!(ModifierReports::default().held_after(u32::from('a'), true, shift), shift);
    }

    #[test]
    fn l7_key_names_follow_gtk_for_named_function_media_modifier_and_printable_keys() {
        let press = |keysym: u32, utf8: &str| KeyPress { keysym, utf8: utf8.into(), modifiers: KeyModifiers::default() };
        let name = |keysym: u32, utf8: &str| press(keysym, utf8).name().map(|name| name.name);
        for (keysym, expected) in [(KEYSYM_ESCAPE, "Escape"), (KEYSYM_KP_ENTER, "Enter"), (KEYSYM_ISO_LEFT_TAB, "Tab"), (KEYSYM_LEFT, "ArrowLeft"),
            (KEYSYM_PAGE_DOWN, "PageDown"), (0xffe9, "Alt_L"), (0xffe1, "Shift_L"), (0xffbe, "F1"), (0xffca, "F13"), (0xffd5, "F24"),
            (0x1008ff14, "XF86AudioPlay"), (0xffb7, "7"), (0xffab, "+")] {
            assert_eq!(name(keysym, "").as_deref(), Some(expected), "{keysym:#x}");
        }
        assert_eq!(press(0x31, "!").name(), Some(KeyName { name: "!".into(), latin: Some("1".into()) }));
        assert_eq!(name(0x0100_0444, "").as_deref(), Some("ф"));
        assert_eq!(name(0xff61, ""), None, "an unnamed function key is not a stray character");
        assert_eq!(name(0xfe03, ""), None, "AltGr is not a stray character");
    }

    #[test]
    fn s4_shortcut_search_takes_chords_and_function_keys_but_not_text_editing() {
        let key = |keysym, modifiers| KeyPress { keysym, utf8: String::new(), modifiers };
        let ctrl = KeyModifiers { ctrl: true, ..Default::default() };
        assert!(shortcut_search_key(&key(0x6b, ctrl)));
        assert!(shortcut_search_key(&key(0x7a, ctrl)));
        assert!(shortcut_search_key(&key(0xffbe, KeyModifiers::default())));
        assert!(shortcut_search_key(&key(0x61, KeyModifiers { ctrl: true, shift: true, ..Default::default() })));
        for keysym in [0x61, 0x63, 0x76, 0x78, KEYSYM_BACKSPACE, KEYSYM_DELETE, KEYSYM_LEFT, KEYSYM_RIGHT, KEYSYM_HOME, KEYSYM_END, 0xffe3] {
            assert!(!shortcut_search_key(&key(keysym, ctrl)), "{keysym:#x}");
        }
        assert!(!shortcut_search_key(&key(0x6b, KeyModifiers::default())));
    }

    #[test]
    fn s4_shortcut_search_leaves_the_editing_chords_of_the_keyboard_to_the_field() {
        let key = |keysym, modifiers| KeyPress { keysym, utf8: String::new(), modifiers };
        let command = KeyModifiers::press_primary(PrimaryModifier::Command);
        let option = KeyModifiers::press_word(PrimaryModifier::Command);
        assert!(shortcut_search_key(&key(0x6b, command)));
        assert!(shortcut_search_key(&key(0x6b, KeyModifiers { logo: false, ctrl: true, ..command })));
        for keysym in [0x61, 0x63, 0x76, 0x78, KEYSYM_BACKSPACE, KEYSYM_DELETE, KEYSYM_LEFT, KEYSYM_RIGHT, KEYSYM_HOME, KEYSYM_END] {
            assert!(!shortcut_search_key(&key(keysym, command)), "{keysym:#x}");
        }
        for keysym in [KEYSYM_BACKSPACE, KEYSYM_DELETE, KEYSYM_LEFT, KEYSYM_RIGHT] {
            assert!(!shortcut_search_key(&key(keysym, option)), "{keysym:#x}");
        }
        assert!(shortcut_search_key(&key(0x6b, option)));
    }

    #[test]
    fn context_menu_and_shift_f10_are_distinct_from_other_shortcuts() {
        let key = |keysym, modifiers| KeyPress { keysym, utf8: String::new(), modifiers };
        assert!(context_menu_key(&key(KEYSYM_MENU, KeyModifiers::default())));
        assert!(context_menu_key(&key(KEYSYM_F10, KeyModifiers { shift: true, ..Default::default() })));
        assert!(!context_menu_key(&key(KEYSYM_F10, KeyModifiers::default())));
        assert!(!context_menu_key(&key(KEYSYM_MENU, KeyModifiers { ctrl: true, ..Default::default() })));
    }

    #[test]
    fn character_spans_follow_the_caret_and_stay_quick_in_a_long_text() {
        crate::style::text_measure::shared_resident_fonts().wait_until_ready();
        for text in ["", "Iñk mé fi", "e\u{301}a \u{1f469}\u{200d}\u{1f3a8}", "שלום"] {
            let editor = InlineTextEditor::new(text, 13.0, 2.0);
            let layout = editor.editor.try_layout().unwrap();
            let x_at = |index: usize| {
                let affinity = if index == text.len() { parley::layout::Affinity::Upstream } else { parley::layout::Affinity::Downstream };
                parley::Cursor::from_byte_index(layout, index, affinity).geometry(layout, 0.0).x0 as f32 / 2.0
            };
            let spans = editor.character_spans();
            assert_eq!(spans.len(), text.chars().count(), "{text}");
            for ((start, c), (x, width)) in text.char_indices().zip(spans) {
                let (a, b) = (x_at(start), x_at(start + c.len_utf8()));
                assert!((x - a.min(b)).abs() < 0.01 && (width - (b - a).abs()).abs() < 0.01, "{text} at {start}: {x} {width}, caret {a} {b}");
            }
        }
        let mixed = InlineTextEditor::new("abc שלום 12 مرحبا", 13.0, 2.0);
        let mut spans = mixed.character_spans();
        spans.sort_by(|a, b| a.0.total_cmp(&b.0));
        assert!(spans.windows(2).all(|pair| (pair[0].0 + pair[0].1 - pair[1].0).abs() < 0.01), "{spans:?}");
        let editor = InlineTextEditor::new(&"Copyright ".repeat(6_000), 13.0, 1.0);
        let started = std::time::Instant::now();
        assert_eq!(editor.character_spans().len(), 60_000);
        assert!(started.elapsed() < std::time::Duration::from_secs(5), "{:?}", started.elapsed());
    }
}

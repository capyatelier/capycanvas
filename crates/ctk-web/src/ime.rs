use std::ops::Range;

use ctk::text_edit::{
    KEYSYM_ALT_L, KEYSYM_BACKSPACE, KEYSYM_CONTROL_L, KEYSYM_DELETE, KEYSYM_DOWN, KEYSYM_END, KEYSYM_ESCAPE, KEYSYM_HOME,
    KEYSYM_ISO_LEFT_TAB, KEYSYM_LEFT, KEYSYM_MENU, KEYSYM_PAGE_DOWN, KEYSYM_PAGE_UP, KEYSYM_RETURN, KEYSYM_RIGHT, KEYSYM_SHIFT_L,
    KEYSYM_SUPER_L, KEYSYM_TAB, KEYSYM_UP,
};
use ctk::{KeyEnd, KeyEvent, KeyModifiers, KeyPhase, KeyPress, PrimaryModifier, TextFieldKind};
use ctk_scene::Rect;

use ctk_runtime::ime::{ImeEdit, utf16_len, utf16_to_byte};

const KEYSYM_F1: u32 = 0xffbe;
const WINDOW_HALF_CHARS: usize = 256;
const MAX_SELECTION_CHARS: usize = 512;
const LATIN_LETTER_EMS: f32 = 0.6;
pub(crate) const FIELD_LETTER_SQUEEZE: f32 = 0.0001;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct FieldWindow {
    pub(crate) text: String,
    pub(crate) selection: Range<usize>,
}

impl FieldWindow {
    pub(crate) fn caret_moved_by_keyboard(&self, text: &str, selection: Range<usize>, document: Range<usize>) -> Option<ImeEdit> {
        if text != self.text || selection == self.selection {
            return None;
        }
        let window_start = document.start.checked_sub(self.selection.start)?;
        Some(ImeEdit::Select(window_start + selection.start..window_start + selection.end))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DomText<'a> {
    CompositionUpdate { data: &'a str, cursor: Option<Range<usize>> },
    CompositionEnd(&'a str),
    BeforeInput {
        input_type: &'a str,
        data: Option<&'a str>,
        target_range: Option<Range<usize>>,
        selection: Range<usize>,
        field_len: usize,
        composing: bool,
        cancelable: bool,
        primary_modifier: PrimaryModifier,
    },
    Key { key: &'a str, code: &'a str, pressed: bool, repeat: bool, composing: bool, editing: bool, modifiers: KeyModifiers },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WebTextInput {
    Edit(ImeEdit),
    Key(KeyEvent),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TextareaBox {
    pub(crate) left: f32,
    pub(crate) top: f32,
    pub(crate) width: f32,
    pub(crate) height: f32,
    pub(crate) font_size: f32,
    pub(crate) writing_mode: &'static str,
}

#[derive(Debug, Default)]
pub(crate) struct CompositionDrop {
    waits_for_page_focus: bool,
}

impl CompositionDrop {
    pub(crate) fn begin(&mut self, page_has_focus: bool) -> bool {
        self.waits_for_page_focus = !page_has_focus;
        page_has_focus
    }

    pub(crate) fn page_focused(&mut self) -> bool {
        std::mem::take(&mut self.waits_for_page_focus)
    }

    pub(crate) fn waits(&self) -> bool {
        self.waits_for_page_focus
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ShowFocus {
    Now,
    DeferToPointerUp,
}

#[derive(Debug, Default)]
pub(crate) struct TapFocus {
    active_virtual: Vec<i32>,
    in_tap: bool,
    deferred_show: bool,
}

impl TapFocus {
    pub(crate) fn on_pointer_down(&mut self, pointer_id: i32, virtual_keyboard: bool) {
        if virtual_keyboard {
            if !self.active_virtual.contains(&pointer_id) {
                self.active_virtual.push(pointer_id);
            }
            self.deferred_show = false;
        }
    }

    pub(crate) fn begin_pointer_up(&mut self, pointer_id: i32, virtual_keyboard: bool) {
        if virtual_keyboard {
            self.active_virtual.retain(|&id| id != pointer_id);
        }
        self.in_tap = true;
    }

    pub(crate) fn on_pointer_cancel(&mut self, pointer_id: i32) {
        self.active_virtual.retain(|&id| id != pointer_id);
        if self.active_virtual.is_empty() {
            self.deferred_show = false;
        }
    }

    pub(crate) fn on_window_blur(&mut self) {
        self.active_virtual.clear();
        self.deferred_show = false;
    }

    pub(crate) fn on_ime_show(&mut self, virtual_keyboard: bool) -> ShowFocus {
        if self.in_tap {
            self.deferred_show = false;
            ShowFocus::Now
        } else if virtual_keyboard && !self.active_virtual.is_empty() {
            self.deferred_show = true;
            ShowFocus::DeferToPointerUp
        } else {
            self.deferred_show = false;
            ShowFocus::Now
        }
    }

    pub(crate) fn on_ime_hide(&mut self) {
        self.deferred_show = false;
    }

    pub(crate) fn end_pointer_up(&mut self, ime_enabled: bool) -> bool {
        self.in_tap = false;
        std::mem::take(&mut self.deferred_show) && ime_enabled && self.active_virtual.is_empty()
    }
}

pub(crate) fn should_blur_before_focus(
    browser_blurs_before_refocus: bool,
    virtual_keyboard: bool,
    textarea_focused: bool,
    viewport_unshrunk: bool,
    preedit_empty: bool,
) -> bool {
    browser_blurs_before_refocus && virtual_keyboard && textarea_focused && viewport_unshrunk && preedit_empty
}

pub(crate) fn composition_cursor(origin_utf16: usize, preedit: &str, sel_start: usize, sel_end: usize) -> Range<usize> {
    let len = utf16_len(preedit);
    let start = sel_start.saturating_sub(origin_utf16).min(len);
    let end = sel_end.saturating_sub(origin_utf16).min(len).max(start);
    start..end
}

fn floor_boundary(text: &str, byte: usize) -> usize {
    let mut byte = byte.min(text.len());
    while !text.is_char_boundary(byte) {
        byte -= 1;
    }
    byte
}

pub(crate) fn paragraph_window(surrounding: &str, cursor_byte: u32, anchor_byte: u32) -> FieldWindow {
    let cursor = floor_boundary(surrounding, cursor_byte as usize);
    let anchor = floor_boundary(surrounding, anchor_byte as usize);
    let (sel_start, sel_end) = (cursor.min(anchor), cursor.max(anchor));
    let is_break = |ch: char| matches!(ch, '\n' | '\u{2028}');
    let para_start = surrounding[..sel_start]
        .rfind(is_break)
        .map_or(0, |at| at + surrounding[at..].chars().next().map_or(0, char::len_utf8));
    let para_end = surrounding[sel_end..].find(is_break).map_or(surrounding.len(), |at| sel_end + at);
    let para = &surrounding[para_start..para_end];
    let (s, e) = (sel_start - para_start, sel_end - para_start);
    let win_start = para[..s].char_indices().rev().nth(WINDOW_HALF_CHARS - 1).map_or(0, |(at, _)| at);
    let (sel_end_byte, win_end) = match para[s..e].char_indices().nth(MAX_SELECTION_CHARS) {
        Some((cut, _)) => (s + cut, s + cut),
        None => (e, para[e..].char_indices().nth(WINDOW_HALF_CHARS).map_or(para.len(), |(at, _)| e + at)),
    };
    let start_u16 = utf16_len(&para[win_start..s]);
    let end_u16 = utf16_len(&para[win_start..sel_end_byte]);
    FieldWindow { text: para[win_start..win_end].to_owned(), selection: start_u16..end_u16 }
}

pub(crate) fn replacement_edits(selection: Range<usize>, target: Option<Range<usize>>, text: &str) -> Vec<ImeEdit> {
    let mut edits = Vec::new();
    if let Some(range) = target {
        let before = selection.start.saturating_sub(range.start);
        let after = range.end.saturating_sub(selection.end);
        if before + after > 0 {
            edits.push(ImeEdit::DeleteSurrounding { before, after });
        }
    }
    edits.push(ImeEdit::Commit(text.into()));
    edits
}

pub(crate) fn diff_field_edit(before: &FieldWindow, after_text: &str, after_selection: Range<usize>) -> Vec<WebTextInput> {
    if before.text == after_text {
        return Vec::new();
    }
    let sel_start = utf16_to_byte(&before.text, before.selection.start);
    let sel_end = utf16_to_byte(&before.text, before.selection.end).max(sel_start);
    let after_sel_start = utf16_to_byte(after_text, after_selection.start);
    let after_sel_end = utf16_to_byte(after_text, after_selection.end).max(after_sel_start);
    let prefix: usize = before.text[..sel_start]
        .chars()
        .zip(after_text[..after_sel_start].chars())
        .take_while(|(a, b)| a == b)
        .map(|(ch, _)| ch.len_utf8())
        .sum();
    let suffix: usize = before.text[sel_end..]
        .chars()
        .rev()
        .zip(after_text[after_sel_end..].chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(ch, _)| ch.len_utf8())
        .sum();
    let del_start = prefix;
    let del_end = before.text.len() - suffix;
    let delete_before = utf16_len(&before.text[del_start..sel_start]);
    let delete_after = utf16_len(&before.text[sel_end..del_end]);
    let inserted = &after_text[prefix..after_text.len() - suffix];
    if delete_before == 0 && delete_after == 0 && matches!(inserted, "\n" | "\r") {
        return vec![WebTextInput::Key(KeyPress { keysym: KEYSYM_RETURN, utf8: String::new(), modifiers: KeyModifiers::default() }.into())];
    }
    let mut edits = Vec::new();
    if delete_before + delete_after > 0 {
        edits.push(WebTextInput::Edit(ImeEdit::DeleteSurrounding { before: delete_before, after: delete_after }));
    }
    if !inserted.is_empty() || (sel_start < sel_end && delete_before == 0 && delete_after == 0) {
        edits.push(WebTextInput::Edit(ImeEdit::Commit(inserted.into())));
    }
    edits
}

pub(crate) fn caret_inside(preedit: &str, cursor: Option<&Range<usize>>) -> f32 {
    let ems = |letters: &str| letters.chars().map(|letter| if letter.is_ascii() { LATIN_LETTER_EMS } else { 1.0 }).sum::<f32>();
    match cursor.map(|cursor| (utf16_to_byte(preedit, cursor.start), cursor.is_empty())) {
        Some((caret, true)) if caret < preedit.len() => ems(&preedit[..caret]) / ems(preedit),
        _ => 0.0,
    }
}

pub(crate) fn textarea_layout(rect: Rect, vertical: bool, caret_inside: f32, viewport: [f32; 2]) -> TextareaBox {
    let rect = if vertical {
        Rect::new(rect.x + rect.width * 1.25, rect.y + rect.height * caret_inside, rect.width, rect.width)
    } else {
        Rect::new(rect.x + rect.width * caret_inside, rect.y, rect.width * (1.0 - caret_inside), rect.height)
    };
    let vw = viewport[0].max(1.0);
    let vh = viewport[1].max(1.0);
    let x0 = if rect.x.is_finite() { rect.x } else { 0.0 };
    let y0 = if rect.y.is_finite() { rect.y } else { 0.0 };
    let w = if rect.width.is_finite() { rect.width.max(1.0) } else { 1.0 };
    let h = if rect.height.is_finite() { rect.height.max(1.0) } else { 1.0 };
    let left = x0.clamp(0.0, (vw - 1.0).max(0.0));
    let top = y0.clamp(0.0, (vh - 1.0).max(0.0));
    let right = (x0 + w).clamp(left + 1.0, vw);
    let bottom = (y0 + h).clamp(top + 1.0, vh);
    let width = (right - left).max(1.0);
    let height = (bottom - top).max(1.0);
    let font_size = height.clamp(16.0_f32.min(vh), vh);
    TextareaBox { left, top, width, height, font_size, writing_mode: "horizontal-tb" }
}

impl DomText<'_> {
    pub(crate) fn convert(&self) -> Vec<WebTextInput> {
        let press = |keysym, modifiers| vec![WebTextInput::Key(KeyPress { keysym, utf8: String::new(), modifiers }.into())];
        match self {
            Self::CompositionUpdate { data, cursor } => vec![WebTextInput::Edit(ImeEdit::Preedit { text: (*data).into(), cursor: cursor.clone() })],
            Self::CompositionEnd("") => vec![WebTextInput::Edit(ImeEdit::Preedit { text: String::new(), cursor: None })],
            Self::CompositionEnd(data) => vec![WebTextInput::Edit(ImeEdit::Commit((*data).into()))],
            Self::BeforeInput { composing: true, .. } => Vec::new(),
            Self::BeforeInput { input_type, data, target_range, selection, field_len, cancelable, primary_modifier, .. } => match *input_type {
                "insertText" if *cancelable => data.map(|text| WebTextInput::Edit(ImeEdit::Commit(text.into()))).into_iter().collect(),
                "insertReplacementText" if *cancelable && (target_range.is_some() || !selection.is_empty()) => data
                    .map(|text| replacement_edits(selection.clone(), target_range.clone(), text).into_iter().map(WebTextInput::Edit).collect())
                    .unwrap_or_default(),
                "insertLineBreak" | "insertParagraph" => press(KEYSYM_RETURN, KeyModifiers::default()),
                "deleteContentBackward"
                    if *cancelable && selection.start == 0 && selection.end == 0 && target_range.as_ref().is_none_or(|r| r.is_empty()) =>
                {
                    press(KEYSYM_BACKSPACE, KeyModifiers::default())
                }
                "deleteContentForward"
                    if *cancelable
                        && selection.start == *field_len
                        && selection.end == *field_len
                        && target_range.as_ref().is_none_or(|r| r.is_empty()) =>
                {
                    press(KEYSYM_DELETE, KeyModifiers::default())
                }
                "deleteWordBackward" => press(KEYSYM_BACKSPACE, KeyModifiers::press_word(*primary_modifier)),
                "deleteWordForward" => press(KEYSYM_DELETE, KeyModifiers::press_word(*primary_modifier)),
                _ => Vec::new(),
            },
            Self::Key { composing: true, modifiers, .. } if !modifiers.shortcut() => Vec::new(),
            Self::Key { key: "Shift" | "Control" | "Alt" | "Meta" | "AltGraph", modifiers, .. } => {
                vec![WebTextInput::Key(KeyEvent::Modifiers(*modifiers))]
            }
            Self::Key { key, code, pressed, repeat, editing, modifiers, .. } => {
                let (key, code, pressed, repeat, editing, modifiers) = (*key, *code, *pressed, *repeat, *editing, *modifiers);
                let shortcut = modifiers.shortcut();
                let (keysym, utf8) = match named_keysym(key, modifiers) {
                    Some(keysym) => (keysym, String::new()),
                    None => {
                        let physical = (modifiers.alt && modifiers.primary_modifier == PrimaryModifier::Command
                            || shortcut && key == "Process")
                            .then(|| physical_char(code))
                            .flatten();
                        let mut chars = key.chars();
                        let ch = match (physical, chars.next(), chars.next()) {
                            (Some(physical), _, _) => physical,
                            (None, Some(ch), None) => ch,
                            _ => return Vec::new(),
                        };
                        if editing && !shortcut {
                            return Vec::new();
                        }
                        let keysym = if u32::from(ch) < 0x100 { u32::from(ch) } else { 0x0100_0000 | u32::from(ch) };
                        (keysym, if shortcut || modifiers.alt { String::new() } else { key.into() })
                    }
                };
                let event = match (pressed, repeat) {
                    (false, _) => KeyEvent::End(KeyEnd::Released(keysym)),
                    (true, true) => KeyEvent::Press { key: KeyPress { keysym, utf8, modifiers }, phase: KeyPhase::Repeat },
                    (true, false) => KeyPress { keysym, utf8, modifiers }.into(),
                };
                vec![WebTextInput::Key(event)]
            }
        }
    }
}

fn physical_char(code: &str) -> Option<char> {
    if let Some(letter) = code.strip_prefix("Key").and_then(|rest| rest.chars().next().filter(|c| c.is_ascii_uppercase() && rest.len() == 1)) {
        return Some(letter.to_ascii_lowercase());
    }
    if let Some(digit) = code.strip_prefix("Digit").and_then(|rest| rest.chars().next().filter(char::is_ascii_digit)) {
        return Some(digit);
    }
    Some(match code {
        "Space" => ' ',
        "Minus" => '-',
        "Equal" => '=',
        "BracketLeft" => '[',
        "BracketRight" => ']',
        "Backslash" => '\\',
        "Semicolon" => ';',
        "Quote" => '\'',
        "Backquote" => '`',
        "Comma" => ',',
        "Period" => '.',
        "Slash" => '/',
        _ => return None,
    })
}

pub(crate) fn modifier_keysym(key: &str) -> Option<u32> {
    match key {
        "Shift" => Some(KEYSYM_SHIFT_L),
        "Control" => Some(KEYSYM_CONTROL_L),
        "Alt" => Some(KEYSYM_ALT_L),
        "Meta" => Some(KEYSYM_SUPER_L),
        _ => None,
    }
}

fn named_keysym(key: &str, modifiers: KeyModifiers) -> Option<u32> {
    Some(match key {
        "Enter" => KEYSYM_RETURN,
        "Escape" => KEYSYM_ESCAPE,
        "Backspace" => KEYSYM_BACKSPACE,
        "Delete" => KEYSYM_DELETE,
        "Tab" if modifiers.shift => KEYSYM_ISO_LEFT_TAB,
        "Tab" => KEYSYM_TAB,
        "ArrowLeft" => KEYSYM_LEFT,
        "ArrowRight" => KEYSYM_RIGHT,
        "ArrowUp" => KEYSYM_UP,
        "ArrowDown" => KEYSYM_DOWN,
        "Home" => KEYSYM_HOME,
        "End" => KEYSYM_END,
        "PageUp" => KEYSYM_PAGE_UP,
        "PageDown" => KEYSYM_PAGE_DOWN,
        "ContextMenu" => KEYSYM_MENU,
        _ => {
            let number = key.strip_prefix('F')?.parse::<u32>().ok().filter(|n| (1..=12).contains(n))?;
            KEYSYM_F1 + number - 1
        }
    })
}

pub(crate) fn keyboard_attributes(purpose: TextFieldKind) -> [(&'static str, &'static str); 3] {
    let (mode, hint, capitals) = match purpose {
        TextFieldKind::Text => ("text", "done", "off"),
        TextFieldKind::Multiline => ("text", "enter", "sentences"),
        TextFieldKind::Search => ("search", "search", "off"),
        TextFieldKind::Number => ("decimal", "done", "off"),
    };
    [("inputmode", mode), ("enterkeyhint", hint), ("autocapitalize", capitals)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use ctk_runtime::ime::ImeComposer;

    #[test]
    fn ime_web_dom_composition_and_input_events_become_one_ime_stream() {
        let mut composer = ImeComposer::default();
        composer.set_state(ctk::ImeCursorState { enabled: true, surrounding_text: "a".into(), cursor_byte: 1, anchor_byte: 1, ..Default::default() });
        let events = [
            DomText::Key { key: "Process", code: "", pressed: true, repeat: false, composing: true, editing: true, modifiers: KeyModifiers::default() },
            DomText::CompositionUpdate { data: "ㅎ", cursor: None },
            DomText::BeforeInput { input_type: "insertCompositionText", data: Some("하"), target_range: None, selection: 1..1, field_len: 1, composing: true, cancelable: false, primary_modifier: PrimaryModifier::Control },
            DomText::CompositionUpdate { data: "한", cursor: None },
            DomText::Key { key: "Enter", code: "", pressed: true, repeat: false, composing: true, editing: true, modifiers: KeyModifiers::default() },
            DomText::CompositionEnd("한"),
            DomText::BeforeInput { input_type: "insertText", data: Some("!"), target_range: None, selection: 2..2, field_len: 2, composing: false, cancelable: true, primary_modifier: PrimaryModifier::Control },
            DomText::CompositionUpdate { data: "´", cursor: None },
            DomText::CompositionEnd(""),
        ];
        let stream: Vec<_> = events.iter().flat_map(DomText::convert).filter_map(|input| match input {
            WebTextInput::Edit(edit) => composer.edit(edit),
            WebTextInput::Key(_) => None,
        }).collect();
        let preedits: Vec<_> = stream.iter().map(|ime| ime.preedit.as_deref()).collect();
        assert_eq!(preedits, [Some("ㅎ"), Some("한"), None, None, Some("´"), None]);
        let commits: Vec<_> = stream.iter().filter_map(|ime| ime.commit.as_deref()).collect();
        assert_eq!(commits, ["한", "!"]);
        assert_eq!(stream[1].preedit_cursor, Some((3, 3)));
        assert_eq!(composer.state().surrounding_text, "a한!");
        assert_eq!(composer.selected_range_utf16(), 3..3);
    }

    #[test]
    fn ime_k_web_keys_reach_the_app_and_editing_keys_stay_out_of_compositions() {
        let plain = KeyModifiers::default();
        let key = |key, pressed, editing, modifiers| DomText::Key { key, code: "", pressed, repeat: false, composing: false, editing, modifiers }.convert();
        let press = |keysym, utf8: &str, modifiers| vec![WebTextInput::Key(KeyPress { keysym, utf8: utf8.into(), modifiers }.into())];
        assert_eq!(key("Enter", true, true, plain), press(KEYSYM_RETURN, "", plain));
        assert_eq!(key("b", true, false, plain), press(u32::from(b'b'), "b", plain));
        assert_eq!(key("b", false, false, plain), vec![WebTextInput::Key(KeyEvent::End(KeyEnd::Released(u32::from(b'b'))))]);
        assert_eq!(key("ж", true, false, plain), press(0x0100_0436, "ж", plain));
        assert!(key("b", true, true, plain).is_empty());
        let ctrl = KeyModifiers { ctrl: true, ..plain };
        assert_eq!(key("z", true, true, ctrl), press(u32::from(b'z'), "", ctrl));
        assert_eq!(key("F10", true, false, plain), press(0xffc7, "", plain));
        let shift = KeyModifiers { shift: true, ..plain };
        assert_eq!(key("Shift", true, false, shift), vec![WebTextInput::Key(KeyEvent::Modifiers(shift))]);
        let alt = KeyModifiers { alt: true, ..plain };
        for (name, pressed, held) in [("Alt", true, alt), ("Alt", false, plain), ("AltGraph", true, KeyModifiers { ctrl: true, ..alt }), ("Meta", false, plain)] {
            assert_eq!(key(name, pressed, true, held), vec![WebTextInput::Key(KeyEvent::Modifiers(held))], "{name} {pressed}");
        }
        assert!(DomText::Key { key: "Escape", code: "", pressed: true, repeat: false, composing: true, editing: true, modifiers: plain }.convert().is_empty());
        assert_eq!(DomText::Key { key: "s", code: "KeyS", pressed: true, repeat: false, composing: true, editing: true, modifiers: ctrl }.convert(), press(u32::from(b's'), "", ctrl));
        assert_eq!(DomText::Key { key: "Process", code: "KeyS", pressed: true, repeat: false, composing: true, editing: true, modifiers: ctrl }.convert(), press(u32::from(b's'), "", ctrl));
        assert_eq!(DomText::Key { key: "Process", code: "KeyZ", pressed: true, repeat: false, composing: true, editing: true, modifiers: ctrl }.convert(), press(u32::from(b'z'), "", ctrl));
        assert_eq!(DomText::BeforeInput { input_type: "deleteContentBackward", data: None, target_range: None, selection: 0..0, field_len: 0, composing: false, cancelable: true, primary_modifier: PrimaryModifier::Control }.convert(), press(KEYSYM_BACKSPACE, "", plain));
        assert!(DomText::BeforeInput { input_type: "deleteContentBackward", data: None, target_range: None, selection: 0..0, field_len: 0, composing: true, cancelable: true, primary_modifier: PrimaryModifier::Control }.convert().is_empty());
    }

    #[test]
    fn web_word_deletes_use_the_word_modifier_of_the_keyboard() {
        let press = |keysym, modifiers| vec![WebTextInput::Key(KeyPress { keysym, utf8: String::new(), modifiers }.into())];
        for (primary_modifier, word) in [(PrimaryModifier::Control, KeyModifiers { ctrl: true, ..KeyModifiers::default() }),
            (PrimaryModifier::Command, KeyModifiers { alt: true, ..KeyModifiers::default() })] {
            let word = KeyModifiers { primary_modifier, ..word };
            let delete = |input_type| DomText::BeforeInput { input_type, data: None, target_range: None, selection: 0..0, field_len: 0, composing: false, cancelable: true, primary_modifier }.convert();
            assert_eq!(delete("deleteWordBackward"), press(KEYSYM_BACKSPACE, word), "{primary_modifier:?}");
            assert_eq!(delete("deleteWordForward"), press(KEYSYM_DELETE, word), "{primary_modifier:?}");
            assert!(word.word() && !KeyModifiers { primary_modifier, ..KeyModifiers::default() }.word());
        }
    }

    #[test]
    fn option_chords_on_apple_keyboards_follow_the_physical_key() {
        let apple = |modifiers| KeyModifiers { primary_modifier: PrimaryModifier::Command, ..modifiers };
        let option = apple(KeyModifiers { alt: true, ..KeyModifiers::default() });
        let command_option = apple(KeyModifiers { alt: true, logo: true, ..KeyModifiers::default() });
        let key = |key, code, editing, modifiers| DomText::Key { key, code, pressed: true, repeat: false, composing: false, editing, modifiers }.convert();
        let press = |keysym: char, modifiers| vec![WebTextInput::Key(KeyPress { keysym: u32::from(keysym), utf8: String::new(), modifiers }.into())];
        assert_eq!(key("π", "KeyP", false, option), press('p', option));
        assert_eq!(key("π", "KeyP", false, command_option), press('p', command_option));
        assert_eq!(key("\u{a0}", "Space", false, option), press(' ', option));
        assert_eq!(key("™", "Digit2", false, option), press('2', option));
        assert_eq!(key("Dead", "KeyE", false, option), press('e', option));
        assert!(key("π", "KeyP", true, option).is_empty());
        assert_eq!(key("π", "KeyP", true, command_option), press('p', command_option));
        let other = KeyModifiers { alt: true, ..KeyModifiers::default() };
        assert_eq!(key("p", "KeyP", false, other), press('p', other));
        assert!(key("Dead", "KeyE", false, other).is_empty());
    }

    #[test]
    fn t14_web_fields_ask_for_the_keyboard_that_fits_their_purpose() {
        let values = |purpose| keyboard_attributes(purpose).map(|(_, value)| value);
        assert_eq!(values(TextFieldKind::Number), ["decimal", "done", "off"]);
        assert_eq!(values(TextFieldKind::Search), ["search", "search", "off"]);
        assert_eq!(values(TextFieldKind::Text), ["text", "done", "off"]);
        assert_eq!(values(TextFieldKind::Multiline), ["text", "enter", "sentences"]);
    }

    #[test]
    fn browser_composition_clause_selection_and_textarea_box_follow_word_and_writing_mode() {
        assert_eq!(composition_cursor(0, "私は学校に行きます", 0, 2), 0..2);
        assert_eq!(composition_cursor(0, "私は学校に行きます", 2, 9), 2..9);
        assert_eq!(composition_cursor(5, "私は学校に行きます", 7, 14), 2..9);
        let mut composer = ImeComposer::default();
        composer.set_state(ctk::ImeCursorState { enabled: true, ..Default::default() });
        let clause = DomText::CompositionUpdate { data: "私は学校に行きます", cursor: Some(2..9) }.convert();
        let [WebTextInput::Edit(edit)] = clause.as_slice() else { panic!("expected edit: {clause:?}") };
        let event = composer.edit(edit.clone()).unwrap();
        assert_eq!(event.preedit_cursor, Some((6, 27)));

        let horiz = textarea_layout(Rect::new(100.0, 200.0, 120.0, 48.0), false, 0.0, [1200.0, 800.0]);
        assert_eq!((horiz.width, horiz.height, horiz.font_size, horiz.writing_mode), (120.0, 48.0, 48.0, "horizontal-tb"));
        let column = Rect::new(870.0, 560.0, 52.0, 180.0);
        let beside = textarea_layout(column, true, 0.0, [1200.0, 800.0]);
        assert_eq!((beside.left, beside.top, beside.height, beside.font_size, beside.writing_mode), (935.0, 560.0, 52.0, 52.0, "horizontal-tb"));
        let first_letter = Rect { height: 52.0, ..column };
        assert_eq!(textarea_layout(first_letter, true, 0.0, [1200.0, 800.0]), beside, "a list opened at the first letter stays clear of the next ones");
        let zoomed = textarea_layout(Rect::new(900.0, 500.0, 600.0, 400.0), false, 0.0, [1200.0, 800.0]);
        assert_eq!((zoomed.left, zoomed.top, zoomed.width, zoomed.height, zoomed.font_size), (900.0, 500.0, 300.0, 300.0, 300.0));
        let unlaid = textarea_layout(Rect::new(0.0, 0.0, 0.0, 0.0), false, 0.0, [1200.0, 800.0]);
        assert_eq!(unlaid.font_size, 16.0);
    }

    #[test]
    fn the_list_opens_at_the_marked_part_or_at_the_caret_inside_the_word() {
        let sentence = "私は学校に行き";
        assert_eq!([Some(2..5), Some(7..7), Some(0..0), None].map(|cursor| caret_inside(sentence, cursor.as_ref())), [0.0; 4]);
        assert_eq!(caret_inside(sentence, Some(&(2..2))), 2.0 / 7.0);
        assert_eq!(caret_inside("nに", Some(&(1..1))), 0.6 / 1.6);
        assert_eq!(caret_inside("", Some(&(0..0))), 0.0);
        let at = |vertical| textarea_layout(Rect::new(400.0, 300.0, 80.0, 160.0), vertical, 0.25, [1200.0, 800.0]);
        assert_eq!((at(false).left, at(false).top, at(false).width), (420.0, 300.0, 60.0));
        assert_eq!((at(true).left, at(true).top), (500.0, 340.0));
        let words_before = WINDOW_HALF_CHARS as f32 * at(false).font_size * FIELD_LETTER_SQUEEZE;
        assert!(words_before < 5.0, "the words before the open one move the list by {words_before} px");
    }

    #[test]
    fn a_word_finished_while_another_window_has_the_focus_leaves_the_input_method_when_the_page_returns() {
        let mut drop = CompositionDrop::default();
        assert!(drop.begin(true) && !drop.waits() && !drop.page_focused());
        assert!(!drop.begin(false) && drop.waits());
        assert!(drop.page_focused() && !drop.waits() && !drop.page_focused());
    }

    #[test]
    fn a_caret_moved_on_the_keyboard_moves_in_the_text() {
        let mut composer = ImeComposer::default();
        let text = "はい\nHello 😀 world";
        composer.set_state(ctk::ImeCursorState {
            enabled: true, surrounding_text: text.into(), cursor_byte: text.len() as u32, anchor_byte: text.len() as u32, ..Default::default()
        });
        let window = |composer: &ImeComposer| paragraph_window(&composer.state().surrounding_text, composer.state().cursor_byte, composer.state().anchor_byte);
        let field = window(&composer);
        let moved = |composer: &ImeComposer, field: &FieldWindow, text: &str, to| field.caret_moved_by_keyboard(text, to, composer.selected_range_utf16());
        assert_eq!(moved(&composer, &field, &field.text, field.selection.clone()), None, "the shell's own caret");
        assert_eq!(moved(&composer, &field, "Hello", 2..2), None, "letters on their way");
        let edit = moved(&composer, &field, &field.text, 2..2).unwrap();
        assert_eq!(edit, ImeEdit::Select(5..5));
        composer.edit(edit).unwrap();
        assert_eq!(window(&composer), FieldWindow { selection: 2..2, ..field });
        composer.edit(ImeEdit::Commit("x".into())).unwrap();
        assert_eq!(composer.state().surrounding_text, "はい\nHexllo 😀 world");
    }

    #[test]
    fn hidden_field_window_keeps_surrounding_paragraph_with_utf16_selection_bounded() {
        let text = "First line.\nSecond 😀 line\u{2028}Third";
        let at_line2 = "First line.\nSecond 😀 ".len() as u32;
        let win = paragraph_window(text, at_line2, at_line2);
        assert_eq!(win, FieldWindow { text: "Second 😀 line".into(), selection: 10..10 });

        let at_start = "First line.\n".len() as u32;
        assert_eq!(paragraph_window(text, at_start, at_start), FieldWindow { text: "Second 😀 line".into(), selection: 0..0 });

        let long = format!("{}X{}", "a".repeat(600), "b".repeat(600));
        let mid = 600u32;
        let bounded = paragraph_window(&long, mid, mid + 1);
        assert_eq!(bounded.text.len(), 256 + 1 + 256);
        assert_eq!(bounded.selection, 256..257);
        assert_eq!(&bounded.text[256..257], "X");

        let huge_sel = "z".repeat(2000);
        let capped = paragraph_window(&huge_sel, 0, 2000);
        assert_eq!(capped.text.len(), 512);
        assert_eq!(capped.selection, 0..512);
    }

    #[test]
    fn insert_replacement_text_and_direct_input_diffs_become_delete_and_commit() {
        let mut composer = ImeComposer::default();
        composer.set_state(ctk::ImeCursorState { enabled: true, surrounding_text: "café e".into(), cursor_byte: 7, anchor_byte: 7, ..Default::default() });
        let with_range = DomText::BeforeInput {
            input_type: "insertReplacementText",
            data: Some("é"),
            target_range: Some(5..6),
            selection: 6..6,
            field_len: 6,
            composing: false,
            cancelable: true,
            primary_modifier: PrimaryModifier::Control,
        }
        .convert();
        assert_eq!(with_range, [
            WebTextInput::Edit(ImeEdit::DeleteSurrounding { before: 1, after: 0 }),
            WebTextInput::Edit(ImeEdit::Commit("é".into())),
        ]);
        for input in with_range {
            if let WebTextInput::Edit(edit) = input {
                composer.edit(edit);
            }
        }
        assert_eq!(composer.state().surrounding_text, "café é");

        let over_selection = DomText::BeforeInput {
            input_type: "insertReplacementText",
            data: Some("the"),
            target_range: None,
            selection: 0..3,
            field_len: 3,
            composing: false,
            cancelable: true,
            primary_modifier: PrimaryModifier::Control,
        }
        .convert();
        assert_eq!(over_selection, [WebTextInput::Edit(ImeEdit::Commit("the".into()))]);

        let no_range_empty_sel = DomText::BeforeInput {
            input_type: "insertReplacementText",
            data: Some("the"),
            target_range: None,
            selection: 3..3,
            field_len: 3,
            composing: false,
            cancelable: true,
            primary_modifier: PrimaryModifier::Control,
        }
        .convert();
        assert!(no_range_empty_sel.is_empty());

        let gboard_before = FieldWindow { text: "Hello teh".into(), selection: 9..9 };
        assert!(DomText::BeforeInput {
            input_type: "deleteContentBackward",
            data: None,
            target_range: None,
            selection: 9..9,
            field_len: 9,
            composing: false,
            cancelable: true,
            primary_modifier: PrimaryModifier::Control,
        }
        .convert()
        .is_empty());
        let mut gboard_composer = ImeComposer::default();
        gboard_composer.set_state(ctk::ImeCursorState { enabled: true, surrounding_text: "Hello teh".into(), cursor_byte: 9, anchor_byte: 9, ..Default::default() });
        for input in diff_field_edit(&gboard_before, "Hello t", 7..7) {
            if let WebTextInput::Edit(edit) = input {
                gboard_composer.edit(edit);
            }
        }
        for input in (DomText::BeforeInput {
            input_type: "insertText",
            data: Some("he "),
            target_range: None,
            selection: 7..7,
            field_len: 7,
            composing: false,
            cancelable: true,
            primary_modifier: PrimaryModifier::Control,
        })
        .convert()
        {
            if let WebTextInput::Edit(edit) = input {
                gboard_composer.edit(edit);
            }
        }
        assert_eq!(gboard_composer.state().surrounding_text, "Hello the ");

        let before = FieldWindow { text: "café e".into(), selection: 6..6 };
        assert_eq!(diff_field_edit(&before, "café é", 6..6), [
            WebTextInput::Edit(ImeEdit::DeleteSurrounding { before: 1, after: 0 }),
            WebTextInput::Edit(ImeEdit::Commit("é".into())),
        ]);
        assert_eq!(diff_field_edit(&FieldWindow { text: "aa".into(), selection: 1..1 }, "a", 0..0), [
            WebTextInput::Edit(ImeEdit::DeleteSurrounding { before: 1, after: 0 }),
        ]);
        assert_eq!(diff_field_edit(&FieldWindow { text: "aa".into(), selection: 1..1 }, "a", 1..1), [
            WebTextInput::Edit(ImeEdit::DeleteSurrounding { before: 0, after: 1 }),
        ]);
        assert_eq!(diff_field_edit(&FieldWindow { text: "a😀".into(), selection: 3..3 }, "a", 1..1), [
            WebTextInput::Edit(ImeEdit::DeleteSurrounding { before: 2, after: 0 }),
        ]);
        assert_eq!(diff_field_edit(&FieldWindow { text: "teh".into(), selection: 3..3 }, "the", 3..3), [
            WebTextInput::Edit(ImeEdit::DeleteSurrounding { before: 2, after: 0 }),
            WebTextInput::Edit(ImeEdit::Commit("he".into())),
        ]);
        assert_eq!(diff_field_edit(&FieldWindow { text: "hello".into(), selection: 1..4 }, "ho", 1..1), [
            WebTextInput::Edit(ImeEdit::Commit(String::new())),
        ]);
        assert_eq!(diff_field_edit(&FieldWindow { text: "ab".into(), selection: 2..2 }, "ab\n", 3..3), [
            WebTextInput::Key(KeyPress { keysym: KEYSYM_RETURN, utf8: String::new(), modifiers: KeyModifiers::default() }.into()),
        ]);
        assert!(diff_field_edit(&before, "café e", 6..6).is_empty());

        assert!(DomText::BeforeInput {
            input_type: "deleteContentBackward",
            data: None,
            target_range: None,
            selection: 3..3,
            field_len: 3,
            composing: false,
            cancelable: false,
            primary_modifier: PrimaryModifier::Control,
        }
        .convert()
        .is_empty());
    }

    #[test]
    fn tap_focus_hands_down_shows_to_pointer_up_and_never_focuses_on_cancel_or_non_typing_taps() {
        let mut tap = TapFocus::default();
        tap.on_pointer_down(1, true);
        assert_eq!(tap.on_ime_show(true), ShowFocus::DeferToPointerUp);
        tap.begin_pointer_up(1, true);
        assert!(tap.end_pointer_up(true));
        assert!(!tap.end_pointer_up(true));

        tap.on_pointer_down(2, true);
        tap.begin_pointer_up(2, true);
        assert_eq!(tap.on_ime_show(true), ShowFocus::Now);
        assert!(!tap.end_pointer_up(true));

        tap.on_pointer_down(3, true);
        tap.begin_pointer_up(3, true);
        assert!(!tap.end_pointer_up(false));

        tap.on_pointer_down(4, true);
        assert_eq!(tap.on_ime_show(true), ShowFocus::DeferToPointerUp);
        tap.on_ime_hide();
        tap.begin_pointer_up(4, true);
        assert!(!tap.end_pointer_up(false));

        tap.on_pointer_down(5, true);
        assert_eq!(tap.on_ime_show(true), ShowFocus::DeferToPointerUp);
        tap.on_pointer_cancel(5);
        tap.begin_pointer_up(5, true);
        assert!(!tap.end_pointer_up(true));

        tap.on_pointer_down(6, true);
        assert_eq!(tap.on_ime_show(true), ShowFocus::DeferToPointerUp);
        tap.on_window_blur();
        tap.begin_pointer_up(6, true);
        assert!(!tap.end_pointer_up(true));

        tap.on_pointer_down(7, false);
        assert_eq!(tap.on_ime_show(false), ShowFocus::Now);
        tap.begin_pointer_up(7, false);
        assert!(!tap.end_pointer_up(true));
    }

    #[test]
    fn blur_before_focus_runs_only_on_non_webkit_for_focused_textarea_with_unshrunk_viewport_and_no_preedit() {
        assert!(should_blur_before_focus(true, true, true, true, true));
        assert!(!should_blur_before_focus(false, true, true, true, true));
        assert!(!should_blur_before_focus(true, true, false, true, true));
        assert!(!should_blur_before_focus(true, true, true, false, true));
        assert!(!should_blur_before_focus(true, true, true, true, false));
        assert!(!should_blur_before_focus(true, false, true, true, true));
    }
}

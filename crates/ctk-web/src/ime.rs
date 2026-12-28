use std::ops::Range;

use ctk::text_edit::{
    KEYSYM_BACKSPACE, KEYSYM_DELETE, KEYSYM_DOWN, KEYSYM_END, KEYSYM_ESCAPE, KEYSYM_HOME, KEYSYM_ISO_LEFT_TAB, KEYSYM_LEFT,
    KEYSYM_MENU, KEYSYM_PAGE_DOWN, KEYSYM_PAGE_UP, KEYSYM_RETURN, KEYSYM_RIGHT, KEYSYM_TAB, KEYSYM_UP,
};
use ctk::{KeyEnd, KeyEvent, KeyModifiers, KeyPhase, KeyPress, PrimaryModifier, TextFieldKind};
use ctk_scene::Rect;

const KEYSYM_F1: u32 = 0xffbe;
use ctk_runtime::ime::ImeEdit;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DomText<'a> {
    CompositionUpdate { data: &'a str, cursor: Option<Range<usize>> },
    CompositionEnd(&'a str),
    BeforeInput { input_type: &'a str, data: Option<&'a str>, composing: bool, primary_modifier: PrimaryModifier },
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

pub(crate) fn composition_cursor(origin_utf16: usize, preedit: &str, sel_start: usize, sel_end: usize) -> Range<usize> {
    let len = ctk_runtime::ime::utf16_len(preedit);
    let start = sel_start.saturating_sub(origin_utf16).min(len);
    let end = sel_end.saturating_sub(origin_utf16).min(len).max(start);
    start..end
}

pub(crate) fn textarea_layout(rect: Rect, vertical: bool, viewport: [f32; 2]) -> TextareaBox {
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
    let font_size = (if vertical { width } else { height }).clamp(1.0, 240.0);
    let writing_mode = if vertical { "vertical-rl" } else { "horizontal-tb" };
    TextareaBox { left, top, width, height, font_size, writing_mode }
}

impl DomText<'_> {
    pub(crate) fn convert(&self) -> Option<WebTextInput> {
        let press = |keysym, modifiers| Some(WebTextInput::Key(KeyPress { keysym, utf8: String::new(), modifiers }.into()));
        match self {
            Self::CompositionUpdate { data, cursor } => Some(WebTextInput::Edit(ImeEdit::Preedit { text: (*data).into(), cursor: cursor.clone() })),
            Self::CompositionEnd("") => Some(WebTextInput::Edit(ImeEdit::Preedit { text: String::new(), cursor: None })),
            Self::CompositionEnd(data) => Some(WebTextInput::Edit(ImeEdit::Commit((*data).into()))),
            Self::BeforeInput { composing: true, .. } => None,
            Self::BeforeInput { input_type, data, primary_modifier, .. } => match *input_type {
                "insertText" => data.map(|text| WebTextInput::Edit(ImeEdit::Commit(text.into()))),
                "insertLineBreak" | "insertParagraph" => press(KEYSYM_RETURN, KeyModifiers::default()),
                "deleteContentBackward" => press(KEYSYM_BACKSPACE, KeyModifiers::default()),
                "deleteContentForward" => press(KEYSYM_DELETE, KeyModifiers::default()),
                "deleteWordBackward" => press(KEYSYM_BACKSPACE, KeyModifiers::press_word(*primary_modifier)),
                "deleteWordForward" => press(KEYSYM_DELETE, KeyModifiers::press_word(*primary_modifier)),
                _ => None,
            },
            Self::Key { composing: true, modifiers, .. } if !modifiers.shortcut() => None,
            Self::Key { key: "Shift" | "Control" | "Alt" | "Meta" | "AltGraph", modifiers, .. } => {
                Some(WebTextInput::Key(KeyEvent::Modifiers(*modifiers)))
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
                            _ => return None,
                        };
                        if editing && !shortcut {
                            return None;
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
                Some(WebTextInput::Key(event))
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
            DomText::BeforeInput { input_type: "insertCompositionText", data: Some("하"), composing: true, primary_modifier: PrimaryModifier::Control },
            DomText::CompositionUpdate { data: "한", cursor: None },
            DomText::Key { key: "Enter", code: "", pressed: true, repeat: false, composing: true, editing: true, modifiers: KeyModifiers::default() },
            DomText::CompositionEnd("한"),
            DomText::BeforeInput { input_type: "insertText", data: Some("!"), composing: false, primary_modifier: PrimaryModifier::Control },
            DomText::CompositionUpdate { data: "´", cursor: None },
            DomText::CompositionEnd(""),
        ];
        let stream: Vec<_> = events.iter().filter_map(DomText::convert).filter_map(|input| match input {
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
        let press = |keysym, utf8: &str, modifiers| Some(WebTextInput::Key(KeyPress { keysym, utf8: utf8.into(), modifiers }.into()));
        assert_eq!(key("Enter", true, true, plain), press(KEYSYM_RETURN, "", plain));
        assert_eq!(key("b", true, false, plain), press(u32::from(b'b'), "b", plain));
        assert_eq!(key("b", false, false, plain), Some(WebTextInput::Key(KeyEvent::End(KeyEnd::Released(u32::from(b'b'))))));
        assert_eq!(key("ж", true, false, plain), press(0x0100_0436, "ж", plain));
        assert_eq!(key("b", true, true, plain), None);
        let ctrl = KeyModifiers { ctrl: true, ..plain };
        assert_eq!(key("z", true, true, ctrl), press(u32::from(b'z'), "", ctrl));
        assert_eq!(key("F10", true, false, plain), press(0xffc7, "", plain));
        let shift = KeyModifiers { shift: true, ..plain };
        assert_eq!(key("Shift", true, false, shift), Some(WebTextInput::Key(KeyEvent::Modifiers(shift))));
        let alt = KeyModifiers { alt: true, ..plain };
        for (name, pressed, held) in [("Alt", true, alt), ("Alt", false, plain), ("AltGraph", true, KeyModifiers { ctrl: true, ..alt }), ("Meta", false, plain)] {
            assert_eq!(key(name, pressed, true, held), Some(WebTextInput::Key(KeyEvent::Modifiers(held))), "{name} {pressed}");
        }
        assert_eq!(DomText::Key { key: "Escape", code: "", pressed: true, repeat: false, composing: true, editing: true, modifiers: plain }.convert(), None);
        assert_eq!(DomText::Key { key: "s", code: "KeyS", pressed: true, repeat: false, composing: true, editing: true, modifiers: ctrl }.convert(), press(u32::from(b's'), "", ctrl));
        assert_eq!(DomText::Key { key: "Process", code: "KeyS", pressed: true, repeat: false, composing: true, editing: true, modifiers: ctrl }.convert(), press(u32::from(b's'), "", ctrl));
        assert_eq!(DomText::Key { key: "Process", code: "KeyZ", pressed: true, repeat: false, composing: true, editing: true, modifiers: ctrl }.convert(), press(u32::from(b'z'), "", ctrl));
        assert_eq!(DomText::BeforeInput { input_type: "deleteContentBackward", data: None, composing: false, primary_modifier: PrimaryModifier::Control }.convert(), press(KEYSYM_BACKSPACE, "", plain));
        assert_eq!(DomText::BeforeInput { input_type: "deleteContentBackward", data: None, composing: true, primary_modifier: PrimaryModifier::Control }.convert(), None);
    }

    #[test]
    fn web_word_deletes_use_the_word_modifier_of_the_keyboard() {
        let press = |keysym, modifiers| Some(WebTextInput::Key(KeyPress { keysym, utf8: String::new(), modifiers }.into()));
        for (primary_modifier, word) in [(PrimaryModifier::Control, KeyModifiers { ctrl: true, ..KeyModifiers::default() }),
            (PrimaryModifier::Command, KeyModifiers { alt: true, ..KeyModifiers::default() })] {
            let word = KeyModifiers { primary_modifier, ..word };
            let delete = |input_type| DomText::BeforeInput { input_type, data: None, composing: false, primary_modifier }.convert();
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
        let press = |keysym: char, modifiers| Some(WebTextInput::Key(KeyPress { keysym: u32::from(keysym), utf8: String::new(), modifiers }.into()));
        assert_eq!(key("π", "KeyP", false, option), press('p', option));
        assert_eq!(key("π", "KeyP", false, command_option), press('p', command_option));
        assert_eq!(key("\u{a0}", "Space", false, option), press(' ', option));
        assert_eq!(key("™", "Digit2", false, option), press('2', option));
        assert_eq!(key("Dead", "KeyE", false, option), press('e', option));
        assert_eq!(key("π", "KeyP", true, option), None);
        assert_eq!(key("π", "KeyP", true, command_option), press('p', command_option));
        let other = KeyModifiers { alt: true, ..KeyModifiers::default() };
        assert_eq!(key("p", "KeyP", false, other), press('p', other));
        assert_eq!(key("Dead", "KeyE", false, other), None);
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
        let clause = DomText::CompositionUpdate { data: "私は学校に行きます", cursor: Some(2..9) }.convert().unwrap();
        let WebTextInput::Edit(edit) = clause else { panic!("expected edit") };
        let event = composer.edit(edit).unwrap();
        assert_eq!(event.preedit_cursor, Some((6, 27)));

        let horiz = textarea_layout(Rect::new(100.0, 200.0, 120.0, 48.0), false, [1200.0, 800.0]);
        assert_eq!((horiz.width, horiz.height, horiz.font_size, horiz.writing_mode), (120.0, 48.0, 48.0, "horizontal-tb"));
        let vert = textarea_layout(Rect::new(870.0, 560.0, 52.0, 180.0), true, [1200.0, 800.0]);
        assert_eq!((vert.width, vert.height, vert.font_size, vert.writing_mode), (52.0, 180.0, 52.0, "vertical-rl"));
        let zoomed = textarea_layout(Rect::new(900.0, 500.0, 600.0, 400.0), false, [1200.0, 800.0]);
        assert_eq!((zoomed.left, zoomed.top, zoomed.width, zoomed.height, zoomed.font_size), (900.0, 500.0, 300.0, 300.0, 240.0));
    }
}

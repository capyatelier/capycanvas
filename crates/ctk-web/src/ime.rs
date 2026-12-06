use ctk::text_edit::{
    KEYSYM_BACKSPACE, KEYSYM_DELETE, KEYSYM_DOWN, KEYSYM_END, KEYSYM_ESCAPE, KEYSYM_HOME, KEYSYM_ISO_LEFT_TAB, KEYSYM_LEFT,
    KEYSYM_MENU, KEYSYM_PAGE_DOWN, KEYSYM_PAGE_UP, KEYSYM_RETURN, KEYSYM_RIGHT, KEYSYM_TAB, KEYSYM_UP,
};
use ctk::{KeyEnd, KeyEvent, KeyModifiers, KeyPhase, KeyPress, TextFieldKind};

const KEYSYM_F1: u32 = 0xffbe;
use ctk_runtime::ime::ImeEdit;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum DomText<'a> {
    CompositionUpdate(&'a str),
    CompositionEnd(&'a str),
    BeforeInput { input_type: &'a str, data: Option<&'a str>, composing: bool },
    Key { key: &'a str, pressed: bool, repeat: bool, composing: bool, editing: bool, modifiers: KeyModifiers },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum WebTextInput {
    Edit(ImeEdit),
    Key(KeyEvent),
}

impl DomText<'_> {
    pub(crate) fn convert(&self) -> Option<WebTextInput> {
        let press = |keysym, modifiers| Some(WebTextInput::Key(KeyPress { keysym, utf8: String::new(), modifiers }.into()));
        let ctrl = KeyModifiers { ctrl: true, ..KeyModifiers::default() };
        match *self {
            Self::CompositionUpdate(data) => Some(WebTextInput::Edit(ImeEdit::Preedit { text: data.into(), cursor: None })),
            Self::CompositionEnd("") => Some(WebTextInput::Edit(ImeEdit::Preedit { text: String::new(), cursor: None })),
            Self::CompositionEnd(data) => Some(WebTextInput::Edit(ImeEdit::Commit(data.into()))),
            Self::BeforeInput { composing: true, .. } => None,
            Self::BeforeInput { input_type, data, .. } => match input_type {
                "insertText" => data.map(|text| WebTextInput::Edit(ImeEdit::Commit(text.into()))),
                "insertLineBreak" | "insertParagraph" => press(KEYSYM_RETURN, KeyModifiers::default()),
                "deleteContentBackward" => press(KEYSYM_BACKSPACE, KeyModifiers::default()),
                "deleteContentForward" => press(KEYSYM_DELETE, KeyModifiers::default()),
                "deleteWordBackward" => press(KEYSYM_BACKSPACE, ctrl),
                "deleteWordForward" => press(KEYSYM_DELETE, ctrl),
                _ => None,
            },
            Self::Key { composing: true, .. } => None,
            Self::Key { key: "Shift" | "Control" | "Alt" | "Meta" | "AltGraph", modifiers, .. } => {
                Some(WebTextInput::Key(KeyEvent::Modifiers(modifiers)))
            }
            Self::Key { key, pressed, repeat, editing, modifiers, .. } => {
                let shortcut = modifiers.ctrl || modifiers.logo;
                let (keysym, utf8) = match named_keysym(key, modifiers) {
                    Some(keysym) => (keysym, String::new()),
                    None => {
                        let mut chars = key.chars();
                        let (Some(ch), None) = (chars.next(), chars.next()) else { return None };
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

pub(crate) fn input_mode(purpose: TextFieldKind) -> (&'static str, &'static str) {
    match purpose {
        TextFieldKind::Text => ("text", "done"),
        TextFieldKind::Search => ("search", "search"),
        TextFieldKind::Number => ("decimal", "done"),
    }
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
            DomText::Key { key: "Process", pressed: true, repeat: false, composing: true, editing: true, modifiers: KeyModifiers::default() },
            DomText::CompositionUpdate("ㅎ"),
            DomText::BeforeInput { input_type: "insertCompositionText", data: Some("하"), composing: true },
            DomText::CompositionUpdate("한"),
            DomText::Key { key: "Enter", pressed: true, repeat: false, composing: true, editing: true, modifiers: KeyModifiers::default() },
            DomText::CompositionEnd("한"),
            DomText::BeforeInput { input_type: "insertText", data: Some("!"), composing: false },
            DomText::CompositionUpdate("´"),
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
        let key = |key, pressed, editing, modifiers| DomText::Key { key, pressed, repeat: false, composing: false, editing, modifiers }.convert();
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
        assert_eq!(DomText::Key { key: "Escape", pressed: true, repeat: false, composing: true, editing: true, modifiers: plain }.convert(), None);
        assert_eq!(DomText::BeforeInput { input_type: "deleteContentBackward", data: None, composing: false }.convert(), press(KEYSYM_BACKSPACE, "", plain));
        assert_eq!(DomText::BeforeInput { input_type: "deleteContentBackward", data: None, composing: true }.convert(), None);
    }

    #[test]
    fn t14_web_fields_ask_for_the_keyboard_that_fits_their_purpose() {
        assert_eq!(input_mode(TextFieldKind::Number), ("decimal", "done"));
        assert_eq!(input_mode(TextFieldKind::Search), ("search", "search"));
        assert_eq!(input_mode(TextFieldKind::Text), ("text", "done"));
    }
}

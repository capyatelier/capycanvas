use ctk::text_edit::{
    KEYSYM_ALT_L, KEYSYM_BACKSPACE, KEYSYM_CONTROL_L, KEYSYM_DELETE, KEYSYM_DOWN, KEYSYM_END, KEYSYM_ESCAPE, KEYSYM_HOME,
    KEYSYM_ISO_LEFT_TAB, KEYSYM_KP_ENTER, KEYSYM_LEFT, KEYSYM_MENU, KEYSYM_PAGE_DOWN, KEYSYM_PAGE_UP, KEYSYM_RETURN, KEYSYM_RIGHT,
    KEYSYM_SHIFT_L, KEYSYM_SUPER_L, KEYSYM_TAB, KEYSYM_UP,
};
use ctk::{KeyEnd, KeyEvent, KeyModifiers, KeyPhase, KeyPress, ModifierReports, TextFieldKind};
use ctk_runtime::ime::{ImeComposer, ImeEdit};

pub(crate) const CONNECTION_PREEDIT: i32 = 0;
pub(crate) const CONNECTION_COMMIT: i32 = 1;
pub(crate) const CONNECTION_FINISH: i32 = 2;
pub(crate) const CONNECTION_DELETE: i32 = 3;
pub(crate) const CONNECTION_COMPOSE_AGAIN: i32 = 4;

const META_SHIFT_ON: i32 = 0x1;
const META_ALT_ON: i32 = 0x2;
const META_CTRL_ON: i32 = 0x1000;
const META_META_ON: i32 = 0x10000;

const TYPE_CLASS_TEXT: i32 = 0x1;
const TYPE_CLASS_NUMBER: i32 = 0x2;
const TYPE_NUMBER_FLAG_SIGNED: i32 = 0x1000;
const TYPE_NUMBER_FLAG_DECIMAL: i32 = 0x2000;
const TYPE_TEXT_FLAG_NO_SUGGESTIONS: i32 = 0x80000;
const TYPE_TEXT_FLAG_CAP_SENTENCES: i32 = 0x4000;
const TYPE_TEXT_FLAG_MULTI_LINE: i32 = 0x20000;
const IME_ACTION_NONE: i32 = 0x1;
const IME_ACTION_SEARCH: i32 = 0x3;
const IME_ACTION_DONE: i32 = 0x6;
const IME_FLAG_NO_EXTRACT_UI: i32 = 0x1000_0000;
const IME_FLAG_NO_FULLSCREEN: i32 = 0x0200_0000;

pub(crate) fn connection_edit(kind: i32, text: String, before: i32, after: i32) -> Option<ImeEdit> {
    let [first, last] = [before, after].map(|at| at.max(0) as usize);
    Some(match kind {
        CONNECTION_PREEDIT => ImeEdit::Preedit { text, cursor: None },
        CONNECTION_COMMIT => ImeEdit::Commit(text),
        CONNECTION_FINISH => ImeEdit::EndComposition,
        CONNECTION_DELETE => ImeEdit::DeleteSurrounding { before: first, after: last },
        CONNECTION_COMPOSE_AGAIN => ImeEdit::ComposeAgain(first..last),
        _ => return None,
    })
}

pub(crate) fn key_event(reports: &mut ModifierReports, key_code: i32, unicode: u32, meta: i32, down: bool, repeat: i32) -> Option<KeyEvent> {
    let modifiers = KeyModifiers {
        shift: meta & META_SHIFT_ON != 0,
        alt: meta & META_ALT_ON != 0,
        ctrl: meta & META_CTRL_ON != 0,
        logo: meta & META_META_ON != 0,
        ..KeyModifiers::default()
    };
    let modifier = match key_code {
        57 | 58 => Some(KEYSYM_ALT_L),
        59 | 60 => Some(KEYSYM_SHIFT_L),
        113 | 114 => Some(KEYSYM_CONTROL_L),
        117 | 118 => Some(KEYSYM_SUPER_L),
        _ => None,
    };
    if let Some(keysym) = modifier {
        return Some(KeyEvent::Modifiers(reports.held_after(keysym, down, modifiers)));
    }
    let shortcut = modifiers.shortcut();
    let (keysym, utf8) = match named_keysym(key_code, modifiers) {
        Some(keysym) => (keysym, String::new()),
        None => {
            let ch = char::from_u32(unicode).filter(|ch| !ch.is_control())?;
            let keysym = if shortcut { u32::from(ch.to_ascii_lowercase()) } else if u32::from(ch) < 0x100 { u32::from(ch) } else { 0x0100_0000 | u32::from(ch) };
            (keysym, if shortcut { String::new() } else { ch.to_string() })
        }
    };
    let modifiers = if utf8.is_empty() { modifiers } else { KeyModifiers { alt: false, ..modifiers } };
    Some(match (down, repeat > 0) {
        (false, _) => KeyEvent::End(KeyEnd::Released(keysym)),
        (true, true) => KeyEvent::Press { key: KeyPress { keysym, utf8, modifiers }, phase: KeyPhase::Repeat },
        (true, false) => KeyPress { keysym, utf8, modifiers }.into(),
    })
}

fn named_keysym(key_code: i32, modifiers: KeyModifiers) -> Option<u32> {
    Some(match key_code {
        66 => KEYSYM_RETURN,
        160 => KEYSYM_KP_ENTER,
        67 => KEYSYM_BACKSPACE,
        112 => KEYSYM_DELETE,
        111 => KEYSYM_ESCAPE,
        61 if modifiers.shift => KEYSYM_ISO_LEFT_TAB,
        61 => KEYSYM_TAB,
        21 => KEYSYM_LEFT,
        22 => KEYSYM_RIGHT,
        19 => KEYSYM_UP,
        20 => KEYSYM_DOWN,
        122 => KEYSYM_HOME,
        123 => KEYSYM_END,
        92 => KEYSYM_PAGE_UP,
        93 => KEYSYM_PAGE_DOWN,
        82 => KEYSYM_MENU,
        131..=142 => 0xffbe + (key_code - 131) as u32,
        _ => return None,
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct EditorState {
    pub(crate) enabled: bool,
    pub(crate) input_type: i32,
    pub(crate) ime_options: i32,
    pub(crate) text: String,
    pub(crate) selection: [i32; 2],
    pub(crate) composing: [i32; 2],
    pub(crate) reset: bool,
}

impl EditorState {
    pub(crate) fn of(composer: &ImeComposer, reset: bool) -> Self {
        let (input_type, action) = match composer.state().purpose {
            TextFieldKind::Text => (TYPE_CLASS_TEXT | TYPE_TEXT_FLAG_NO_SUGGESTIONS, IME_ACTION_DONE),
            TextFieldKind::Multiline => (TYPE_CLASS_TEXT | TYPE_TEXT_FLAG_MULTI_LINE | TYPE_TEXT_FLAG_CAP_SENTENCES, IME_ACTION_NONE),
            TextFieldKind::Search => (TYPE_CLASS_TEXT | TYPE_TEXT_FLAG_NO_SUGGESTIONS, IME_ACTION_SEARCH),
            TextFieldKind::Number => (TYPE_CLASS_NUMBER | TYPE_NUMBER_FLAG_SIGNED | TYPE_NUMBER_FLAG_DECIMAL, IME_ACTION_DONE),
        };
        let selection = composer.selected_range_utf16();
        let composing = composer.marked_range_utf16().map_or([-1, -1], |range| [range.start as i32, range.end as i32]);
        Self {
            enabled: composer.enabled(),
            input_type,
            ime_options: action | IME_FLAG_NO_EXTRACT_UI | IME_FLAG_NO_FULLSCREEN,
            text: composer.document_text(0..composer.document_utf16_len()),
            selection: [selection.start as i32, selection.end as i32],
            composing,
            reset,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ime_android_input_connection_calls_become_one_ime_stream_and_editor_state() {
        let mut composer = ImeComposer::default();
        composer.set_state(ctk::ImeCursorState { enabled: true, surrounding_text: "Hi ".into(), cursor_byte: 3, anchor_byte: 3, ..Default::default() });
        let calls = [
            (CONNECTION_PREEDIT, "wo", 0, 0),
            (CONNECTION_PREEDIT, "wor", 0, 0),
            (CONNECTION_DELETE, "", 1, 0),
            (CONNECTION_COMMIT, "world", 0, 0),
            (CONNECTION_PREEDIT, "ñ", 0, 0),
            (CONNECTION_FINISH, "", 0, 0),
            (CONNECTION_FINISH, "", 0, 0),
            (CONNECTION_COMPOSE_AGAIN, "", 2, 8),
            (CONNECTION_PREEDIT, "worlds", 0, 0),
            (CONNECTION_FINISH, "", 0, 0),
        ];
        let mut states = Vec::new();
        let stream: Vec<_> = calls.into_iter().filter_map(|(kind, text, before, after)| {
            let ime = composer.edit(connection_edit(kind, text.into(), before, after)?);
            states.push(EditorState::of(&composer, false));
            ime
        }).collect();
        let shape: Vec<_> = stream.iter().map(|ime| (ime.delete_before, ime.commit.as_deref(), ime.preedit.as_deref())).collect();
        assert_eq!(shape, [
            (0, None, Some("wo")),
            (0, None, Some("wor")),
            (1, None, Some("wor")),
            (0, Some("world"), None),
            (0, None, Some("ñ")),
            (0, Some("ñ"), None),
            (7, None, Some("worlds")),
            (0, Some("worlds"), None),
        ]);
        assert_eq!((states[1].text.as_str(), states[1].selection, states[1].composing), ("Hi wor", [6, 6], [3, 6]));
        assert_eq!((states[2].text.as_str(), states[2].composing), ("Hiwor", [2, 5]));
        let last = states.last().unwrap();
        assert_eq!((last.text.as_str(), last.selection, last.composing), ("Hiworlds", [8, 8], [-1, -1]));
        assert_eq!((states[7].text.as_str(), states[7].composing), ("Hiworldñ", [2, 8]));
        assert_eq!(last.input_type & TYPE_CLASS_TEXT, TYPE_CLASS_TEXT);
    }

    #[test]
    fn ime_k_android_hardware_keys_become_key_events() {
        let plain = KeyModifiers::default();
        let press = |keysym, utf8: &str, modifiers| Some(KeyEvent::from(KeyPress { keysym, utf8: utf8.into(), modifiers }));
        let mut reports = ModifierReports::default();
        let mut key_event = |key_code, unicode, meta, down, repeat| super::key_event(&mut reports, key_code, unicode, meta, down, repeat);
        assert_eq!(key_event(66, 0, 0, true, 0), press(KEYSYM_RETURN, "", plain));
        assert_eq!(key_event(29, u32::from('a'), 0, true, 0), press(u32::from(b'a'), "a", plain));
        assert_eq!(key_event(29, u32::from('a'), 0, false, 0), Some(KeyEvent::End(KeyEnd::Released(u32::from(b'a')))));
        let ctrl = KeyModifiers { ctrl: true, ..plain };
        assert_eq!(key_event(31, u32::from('C'), META_CTRL_ON | META_SHIFT_ON, true, 0), press(u32::from(b'c'), "", KeyModifiers { shift: true, ..ctrl }));
        assert_eq!(key_event(33, u32::from('é'), 0, true, 0), press(0xe9, "é", plain));
        assert_eq!(key_event(33, u32::from('€'), META_ALT_ON, true, 0), press(0x0100_20ac, "€", plain));
        let shift = KeyModifiers { shift: true, ..plain };
        for (key_code, meta, held) in [(57, META_ALT_ON, KeyModifiers { alt: true, ..plain }), (60, META_SHIFT_ON, shift), (113, META_CTRL_ON, ctrl), (118, META_META_ON, KeyModifiers { logo: true, ..plain })] {
            assert_eq!(key_event(key_code, 0, meta, true, 0), Some(KeyEvent::Modifiers(held)), "{key_code}");
            assert_eq!(key_event(key_code, 0, 0, false, 0), Some(KeyEvent::Modifiers(plain)), "{key_code}");
        }
        assert_eq!(key_event(59, 0, 0, true, 0), Some(KeyEvent::Modifiers(shift)), "the on-screen Shift reports the state before it");
        assert_eq!(key_event(59, 0, META_SHIFT_ON, false, 0), Some(KeyEvent::Modifiers(plain)));
        assert_eq!(key_event(4, 0, 0, true, 0), None);
        assert!(matches!(key_event(67, 0, 0, true, 2), Some(KeyEvent::Press { phase: KeyPhase::Repeat, .. })));
    }

    #[test]
    fn t14_android_fields_ask_for_the_keyboard_that_fits_their_purpose() {
        let mut composer = ImeComposer::default();
        composer.set_state(ctk::ImeCursorState { enabled: true, purpose: TextFieldKind::Number, ..Default::default() });
        let number = EditorState::of(&composer, false);
        assert_eq!(number.input_type & 0xf, TYPE_CLASS_NUMBER);
        composer.set_state(ctk::ImeCursorState { enabled: true, purpose: TextFieldKind::Search, ..Default::default() });
        assert_eq!(EditorState::of(&composer, false).ime_options & 0xff, IME_ACTION_SEARCH);
        composer.set_state(ctk::ImeCursorState { enabled: true, purpose: TextFieldKind::Multiline, ..Default::default() });
        let paragraphs = EditorState::of(&composer, false);
        assert_eq!(paragraphs.ime_options & 0xff, IME_ACTION_NONE);
        assert_ne!(paragraphs.input_type & TYPE_TEXT_FLAG_MULTI_LINE, 0);
    }
}

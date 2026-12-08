use std::ops::Range;

use ctk::text_edit::{
    KEYSYM_BACKSPACE, KEYSYM_DELETE, KEYSYM_DOWN, KEYSYM_END, KEYSYM_ESCAPE, KEYSYM_HOME, KEYSYM_ISO_LEFT_TAB, KEYSYM_KP_ENTER,
    KEYSYM_LEFT, KEYSYM_PAGE_DOWN, KEYSYM_PAGE_UP, KEYSYM_RETURN, KEYSYM_RIGHT, KEYSYM_TAB, KEYSYM_UP,
};
use ctk::{KeyEnd, KeyEvent, KeyModifiers, KeyPhase, KeyPress, PrimaryModifier};
use ctk_runtime::ime::{ImeComposer, ImeEdit};

pub(crate) const NOT_FOUND: usize = isize::MAX as usize;
const KEYSYM_SHIFT_L: u32 = 0xffe1;
const KEYSYM_META_L: u32 = 0xffe7;
const KEYSYM_ALT_L: u32 = 0xffe9;

#[cfg_attr(not(target_vendor = "apple"), allow(dead_code))]
pub(crate) fn no_modifiers() -> KeyModifiers { KeyModifiers { primary_modifier: PrimaryModifier::Command, ..KeyModifiers::default() } }

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TextInput {
    Edit(ImeEdit),
    Key(KeyEvent),
}

pub(crate) fn marked_text(text: String, selected: Range<usize>) -> TextInput {
    let len = ctk_runtime::ime::utf16_len(&text);
    let cursor = selected.start.min(len)..selected.end.min(len).max(selected.start.min(len));
    TextInput::Edit(ImeEdit::Preedit { text, cursor: Some(cursor) })
}

pub(crate) fn unmark_text() -> TextInput {
    TextInput::Edit(ImeEdit::EndComposition)
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub(crate) fn delete_backward() -> TextInput {
    TextInput::Key(KeyPress { keysym: KEYSYM_BACKSPACE, utf8: String::new(), modifiers: KeyModifiers::default() }.into())
}

pub(crate) fn insert_text(composer: &ImeComposer, text: String, replacement: Option<Range<usize>>) -> Vec<TextInput> {
    if matches!(text.as_str(), "\n" | "\r") {
        return vec![TextInput::Key(KeyPress { keysym: KEYSYM_RETURN, utf8: String::new(), modifiers: KeyModifiers::default() }.into())];
    }
    let mut edits = Vec::new();
    if let Some(range) = replacement.filter(|range| range.start != NOT_FOUND && composer.marked_range_utf16().is_none()) {
        let selected = composer.selected_range_utf16();
        let before = selected.start.saturating_sub(range.start);
        let after = range.end.saturating_sub(selected.end);
        if before + after > 0 {
            edits.push(TextInput::Edit(ImeEdit::DeleteSurrounding { before, after }));
        }
    }
    edits.push(TextInput::Edit(ImeEdit::Commit(text)));
    edits
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KeyCode {
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    Mac(u16),
    #[cfg_attr(not(target_os = "ios"), allow(dead_code))]
    Hid(i64),
}

impl KeyCode {
    fn modifier(self) -> bool {
        match self {
            Self::Mac(code) => matches!(code, 0x36..=0x3E),
            Self::Hid(usage) => (0xE0..=0xE7).contains(&usage),
        }
    }

    fn chord_modifier(self) -> Option<u32> {
        match self {
            Self::Mac(0x38 | 0x3C) | Self::Hid(0xE1 | 0xE5) => Some(KEYSYM_SHIFT_L),
            Self::Mac(0x3A | 0x3D) | Self::Hid(0xE2 | 0xE6) => Some(KEYSYM_ALT_L),
            Self::Mac(0x36 | 0x37) | Self::Hid(0xE3 | 0xE7) => Some(KEYSYM_META_L),
            _ => None,
        }
    }

    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub(crate) fn held(self, modifiers: KeyModifiers) -> bool {
        match self.chord_modifier() {
            Some(KEYSYM_SHIFT_L) => modifiers.shift,
            Some(KEYSYM_ALT_L) => modifiers.alt,
            Some(KEYSYM_META_L) => modifiers.primary(),
            _ => false,
        }
    }

    fn named(self, modifiers: KeyModifiers) -> Option<u32> {
        let named = match self {
            Self::Mac(code) => match code {
                0x24 => KEYSYM_RETURN,
                0x4C => KEYSYM_KP_ENTER,
                0x30 => KEYSYM_TAB,
                0x33 => KEYSYM_BACKSPACE,
                0x75 => KEYSYM_DELETE,
                0x35 => KEYSYM_ESCAPE,
                0x7B => KEYSYM_LEFT,
                0x7C => KEYSYM_RIGHT,
                0x7D => KEYSYM_DOWN,
                0x7E => KEYSYM_UP,
                0x73 => KEYSYM_HOME,
                0x77 => KEYSYM_END,
                0x74 => KEYSYM_PAGE_UP,
                0x79 => KEYSYM_PAGE_DOWN,
                _ => {
                    const F_KEYS: [u16; 12] = [0x7A, 0x78, 0x63, 0x76, 0x60, 0x61, 0x62, 0x64, 0x65, 0x6D, 0x67, 0x6F];
                    return F_KEYS.iter().position(|key| *key == code).map(|index| 0xffbe + index as u32);
                }
            },
            Self::Hid(usage) => match usage {
                0x28 => KEYSYM_RETURN,
                0x58 => KEYSYM_KP_ENTER,
                0x2B => KEYSYM_TAB,
                0x2A => KEYSYM_BACKSPACE,
                0x4C => KEYSYM_DELETE,
                0x29 => KEYSYM_ESCAPE,
                0x50 => KEYSYM_LEFT,
                0x4F => KEYSYM_RIGHT,
                0x51 => KEYSYM_DOWN,
                0x52 => KEYSYM_UP,
                0x4A => KEYSYM_HOME,
                0x4D => KEYSYM_END,
                0x4B => KEYSYM_PAGE_UP,
                0x4E => KEYSYM_PAGE_DOWN,
                0x3A..=0x45 => 0xffbe + (usage - 0x3A) as u32,
                _ => return None,
            },
        };
        Some(if named == KEYSYM_TAB && modifiers.shift { KEYSYM_ISO_LEFT_TAB } else { named })
    }

    fn physical(self) -> Option<char> {
        const MAC_ANSI_KEYS: &[u8; 0x33] = b"asdfhgzxcv\0bqweryt123465=97-80]ou[ip\0lj'k;\\,/nm.\0 `";
        const HID_KEYBOARD_KEYS: &[u8; 0x35] = b"abcdefghijklmnopqrstuvwxyz1234567890\0\0\0\0 -=[]\\\0;'`,./";
        let key = match self {
            Self::Mac(code) => MAC_ANSI_KEYS.get(usize::from(code)),
            Self::Hid(usage) => usize::try_from(usage).ok().and_then(|usage| HID_KEYBOARD_KEYS.get(usage.checked_sub(4)?)),
        };
        key.filter(|key| **key != 0).map(|key| char::from(*key))
    }

    pub(crate) fn code(self) -> u32 {
        match self {
            Self::Mac(code) => u32::from(code),
            Self::Hid(usage) => usage as u32,
        }
    }
}

pub(crate) fn modifier_key(code: KeyCode, modifiers: KeyModifiers, pressed: bool) -> Option<KeyEvent> {
    let keysym = code.chord_modifier()?;
    Some(if pressed { KeyPress { keysym, utf8: String::new(), modifiers }.into() } else { KeyEvent::End(KeyEnd::Released(keysym)) })
}

pub(crate) fn key_event(code: KeyCode, text: &str, base: &str, modifiers: KeyModifiers, pressed: bool, repeat: bool) -> Option<KeyEvent> {
    if code.modifier() {
        return Some(KeyEvent::Modifiers(modifiers));
    }
    let printable = |chars: &str| chars.chars().next().filter(|ch| !ch.is_control() && !('\u{f700}'..='\u{f8ff}').contains(ch));
    let keysym = |ch: char| if u32::from(ch) < 0x100 { u32::from(ch) } else { 0x0100_0000 | u32::from(ch) };
    let (keysym, utf8) = match code.named(modifiers) {
        Some(keysym) => (keysym, String::new()),
        None if modifiers.shortcut() => (u32::from(printable(base)?.to_ascii_lowercase()), String::new()),
        None if modifiers.alt => (keysym(code.physical().or_else(|| printable(text))?), String::new()),
        None => (keysym(printable(text)?), text.to_owned()),
    };
    Some(match (pressed, repeat) {
        (false, _) => KeyEvent::End(KeyEnd::Released(keysym)),
        (true, true) => KeyEvent::Press { key: KeyPress { keysym, utf8, modifiers }, phase: KeyPhase::Repeat },
        (true, false) => KeyPress { keysym, utf8, modifiers }.into(),
    })
}

pub(crate) fn editing_key_goes_to_text_system(code: KeyCode, modifiers: KeyModifiers) -> bool {
    !modifiers.shortcut() && !code.modifier() && code.named(modifiers).is_none_or(|keysym| matches!(keysym, KEYSYM_RETURN | KEYSYM_BACKSPACE))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ctk::{ImeCursorState, ImeEvent};

    fn routed(composer: &mut ImeComposer, inputs: Vec<TextInput>) -> Vec<ImeEvent> {
        inputs.into_iter().filter_map(|input| match input {
            TextInput::Edit(edit) => composer.edit(edit),
            TextInput::Key(_) => None,
        }).collect()
    }

    #[test]
    fn ime_apple_text_input_client_calls_become_one_ime_stream() {
        let mut composer = ImeComposer::default();
        composer.set_state(ImeCursorState { enabled: true, surrounding_text: "café e".into(), cursor_byte: 7, anchor_byte: 7, ..Default::default() });
        let accent = insert_text(&composer, "é".into(), Some(5..6));
        assert_eq!(accent, [
            TextInput::Edit(ImeEdit::DeleteSurrounding { before: 1, after: 0 }),
            TextInput::Edit(ImeEdit::Commit("é".into())),
        ]);
        let replaced = routed(&mut composer, accent);
        assert_eq!(replaced[0].delete_before, 1);
        assert_eq!(composer.state().surrounding_text, "café é");
        let marked = routed(&mut composer, vec![marked_text("にほ".into(), 2..2), marked_text("日本".into(), 0..2)]);
        assert_eq!(marked[0].preedit_cursor, Some((6, 6)));
        assert_eq!(marked[1].preedit_cursor, Some((0, 6)));
        assert_eq!(composer.marked_range_utf16(), Some(6..8));
        assert_eq!(insert_text(&composer, "本".into(), Some(6..7)), [TextInput::Edit(ImeEdit::Commit("本".into()))]);
        let committed = routed(&mut composer, vec![unmark_text()]);
        assert_eq!(committed[0].commit.as_deref(), Some("日本"));
        assert_eq!(composer.state().surrounding_text, "café é日本");
        assert_eq!(insert_text(&composer, "x".into(), Some(NOT_FOUND..NOT_FOUND)), [TextInput::Edit(ImeEdit::Commit("x".into()))]);
        assert!(matches!(insert_text(&composer, "\n".into(), None)[..], [TextInput::Key(KeyEvent::Press { key: KeyPress { keysym: KEYSYM_RETURN, .. }, .. })]));
        assert!(matches!(delete_backward(), TextInput::Key(KeyEvent::Press { key: KeyPress { keysym: KEYSYM_BACKSPACE, .. }, .. })));
    }

    #[test]
    fn ime_k_apple_keys_become_key_events_on_macos_and_ios() {
        let plain = KeyModifiers::default();
        let press = |keysym, utf8: &str, modifiers| Some(KeyEvent::from(KeyPress { keysym, utf8: utf8.into(), modifiers }));
        assert_eq!(key_event(KeyCode::Mac(0x24), "\r", "\r", plain, true, false), press(KEYSYM_RETURN, "", plain));
        assert_eq!(key_event(KeyCode::Hid(0x28), "\r", "\r", plain, true, false), press(KEYSYM_RETURN, "", plain));
        assert_eq!(key_event(KeyCode::Mac(0x0B), "b", "b", plain, true, false), press(u32::from(b'b'), "b", plain));
        assert_eq!(key_event(KeyCode::Mac(0x0B), "b", "b", plain, false, false), Some(KeyEvent::End(KeyEnd::Released(u32::from(b'b')))));
        let command = KeyModifiers { logo: true, ..plain };
        assert_eq!(key_event(KeyCode::Hid(0x1D), "z", "Z", command, true, false), press(u32::from(b'z'), "", command));
        let option = KeyModifiers { alt: true, ..plain };
        assert_eq!(key_event(KeyCode::Mac(0x13), "™", "2", option, true, false), press(u32::from(b'2'), "", option));
        assert_eq!(key_event(KeyCode::Mac(0x7A), "\u{f704}", "\u{f704}", plain, true, false), press(0xffbe, "", plain));
        assert_eq!(key_event(KeyCode::Mac(0x7F), "\u{f72c}", "\u{f72c}", plain, true, false), None);
        assert_eq!(key_event(KeyCode::Hid(0xE1), "", "", KeyModifiers { shift: true, ..plain }, true, false),
            Some(KeyEvent::Modifiers(KeyModifiers { shift: true, ..plain })));
    }

    #[test]
    fn apple_keyboards_use_command_as_the_primary_modifier() {
        let command = KeyModifiers { logo: true, ..no_modifiers() };
        let Some(KeyEvent::Press { key, .. }) = key_event(KeyCode::Mac(0x00), "a", "a", command, true, false) else { panic!("Command+A reaches the app") };
        assert!(key.modifiers.primary_chord() && !key.modifiers.word());
        assert!(!KeyModifiers { ctrl: true, ..no_modifiers() }.primary());
        assert!(KeyModifiers { alt: true, ..no_modifiers() }.word());
    }

    #[test]
    fn option_chords_follow_the_physical_key_while_option_text_reaches_text_fields() {
        let plain = no_modifiers();
        let option = KeyModifiers { alt: true, ..plain };
        let shift_option = KeyModifiers { shift: true, ..option };
        let chord = |code, text, base, modifiers| match key_event(code, text, base, modifiers, true, false) {
            Some(KeyEvent::Press { key, .. }) => Some((key.name()?.name, key.utf8, key.modifiers)),
            _ => None,
        };
        let keyboards = [
            (KeyCode::Mac(0x31), KeyCode::Mac(0x13), KeyCode::Mac(0x0E), KeyCode::Mac(0x0A)),
            (KeyCode::Hid(0x2C), KeyCode::Hid(0x1F), KeyCode::Hid(0x08), KeyCode::Hid(0x32)),
        ];
        for (space, two, e, unmapped) in keyboards {
            assert_eq!(chord(space, "\u{a0}", " ", option), Some((" ".into(), String::new(), option)), "{space:?}");
            assert_eq!(chord(two, "™", "2", option), Some(("2".into(), String::new(), option)), "{two:?}");
            assert_eq!(chord(two, "€", "@", shift_option), Some(("2".into(), String::new(), shift_option)), "{two:?}");
            assert_eq!(chord(e, "", "e", option), Some(("e".into(), String::new(), option)), "{e:?}");
            assert_eq!(chord(unmapped, "±", "§", option), Some(("±".into(), String::new(), option)), "{unmapped:?}");
            assert_eq!(chord(two, "2", "2", plain), Some(("2".into(), "2".into(), plain)), "{two:?}");
            for (text, modifiers) in [("™", option), ("2", plain)] {
                assert_eq!(key_event(two, text, "2", modifiers, false, false), Some(KeyEvent::End(KeyEnd::Released(u32::from(b'2')))));
            }
            assert!(editing_key_goes_to_text_system(two, option) && editing_key_goes_to_text_system(space, option));
        }
        let mut composer = ImeComposer::default();
        composer.set_state(ImeCursorState { enabled: true, ..Default::default() });
        let inputs = insert_text(&composer, "™".into(), Some(NOT_FOUND..NOT_FOUND));
        let typed = routed(&mut composer, inputs);
        assert_eq!(typed[0].commit.as_deref(), Some("™"));
        assert_eq!(composer.state().surrounding_text, "™");
    }

    #[test]
    fn shift_option_and_command_keys_reach_the_app_as_held_chord_keys() {
        let option = KeyModifiers { alt: true, ..no_modifiers() };
        let name = |key: Option<KeyEvent>| match key {
            Some(KeyEvent::Press { key, .. }) => key.name().map(|name| name.name),
            _ => None,
        };
        for (code, expected) in [(KeyCode::Mac(0x38), "Shift_L"), (KeyCode::Hid(0xE5), "Shift_L"), (KeyCode::Mac(0x3D), "Alt_L"),
            (KeyCode::Hid(0xE2), "Alt_L"), (KeyCode::Mac(0x37), "Meta_L"), (KeyCode::Hid(0xE7), "Meta_L")] {
            assert_eq!(name(modifier_key(code, option, true)).as_deref(), Some(expected), "{code:?}");
            assert!(matches!(modifier_key(code, option, false), Some(KeyEvent::End(KeyEnd::Released(_)))), "{code:?}");
        }
        for code in [KeyCode::Mac(0x3B), KeyCode::Hid(0xE0), KeyCode::Mac(0x39), KeyCode::Mac(0x31)] {
            assert_eq!(modifier_key(code, option, true), None, "{code:?}");
        }
        assert!(KeyCode::Mac(0x3A).held(option) && !KeyCode::Mac(0x3A).held(no_modifiers()) && !KeyCode::Mac(0x38).held(option));
        let space = key_event(KeyCode::Mac(0x31), "\u{a0}", " ", option, true, false);
        assert_eq!([name(modifier_key(KeyCode::Mac(0x3A), option, true)), name(space)], [Some("Alt_L".into()), Some(" ".into())]);
    }

    #[test]
    fn t11_t12_apple_text_keys_go_to_the_text_system_while_editing() {
        let plain = KeyModifiers::default();
        assert!(editing_key_goes_to_text_system(KeyCode::Mac(0x0E), plain));
        assert!(editing_key_goes_to_text_system(KeyCode::Mac(0x24), plain));
        assert!(editing_key_goes_to_text_system(KeyCode::Hid(0x2A), plain));
        assert!(!editing_key_goes_to_text_system(KeyCode::Mac(0x35), plain));
        assert!(!editing_key_goes_to_text_system(KeyCode::Hid(0x50), plain));
        assert!(!editing_key_goes_to_text_system(KeyCode::Mac(0x00), KeyModifiers { logo: true, ..plain }));
        let mut keys = ctk_runtime::ime::ComposedKeys::default();
        keys.own(KeyCode::Mac(0x0E).code());
        assert!(!keys.release_reaches_app(0x0E));
        assert!(keys.release_reaches_app(0x0E));
    }
}

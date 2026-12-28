use std::ops::Range;

use ctk::text_edit::{
    KEYSYM_BACKSPACE, KEYSYM_DELETE, KEYSYM_DOWN, KEYSYM_END, KEYSYM_ESCAPE, KEYSYM_HOME, KEYSYM_ISO_LEFT_TAB, KEYSYM_KP_ENTER,
    KEYSYM_LEFT, KEYSYM_PAGE_DOWN, KEYSYM_PAGE_UP, KEYSYM_RETURN, KEYSYM_RIGHT, KEYSYM_TAB, KEYSYM_UP,
};
use ctk::{KeyEnd, KeyEvent, KeyModifiers, KeyPhase, KeyPress, PrimaryModifier};
use ctk_runtime::ime::{ImeComposer, ImeEdit};

pub(crate) const NOT_FOUND: usize = isize::MAX as usize;

#[cfg_attr(not(target_vendor = "apple"), allow(dead_code))]
pub(crate) fn no_modifiers() -> KeyModifiers { KeyModifiers { primary_modifier: PrimaryModifier::Command, ..KeyModifiers::default() } }

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TextInput {
    Edit(ImeEdit),
    Key(KeyEvent),
}

pub(crate) fn marked_text(composer: &ImeComposer, text: String, selected: Range<usize>, replacement: Option<Range<usize>>) -> Vec<TextInput> {
    let mut edits = Vec::new();
    if let Some(range) = replacement.filter(|range| range.start != NOT_FOUND && range.start < range.end && composer.marked_range_utf16().is_none()) {
        edits.push(TextInput::Edit(ImeEdit::ComposeAgain(range)));
    }
    let len = ctk_runtime::ime::utf16_len(&text);
    let cursor = selected.start.min(len)..selected.end.min(len).max(selected.start.min(len));
    edits.push(TextInput::Edit(ImeEdit::Preedit { text, cursor: Some(cursor) }));
    edits
}

#[cfg_attr(not(target_vendor = "apple"), allow(dead_code))]
pub(crate) fn marked_clauses(
    composer: &ImeComposer, text: String, selected: Range<usize>, runs: &[(Range<usize>, i64, bool)], replacement: Option<Range<usize>>,
) -> Vec<TextInput> {
    let clause = active_clause_range(selected.clone(), ctk_runtime::ime::utf16_len(&text), runs);
    let mut edits = marked_text(composer, text, clause.clone(), replacement);
    if clause != selected {
        edits.push(TextInput::Edit(ImeEdit::SelectPreedit(selected)));
    }
    edits
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn document_substring(composer: &ImeComposer, proposed: Range<usize>) -> Option<(String, Range<usize>)> {
    if proposed.start == NOT_FOUND {
        return None;
    }
    let len = composer.document_utf16_len();
    let start = proposed.start.min(len);
    let end = proposed.end.min(len).max(start);
    Some((composer.document_text(start..end), start..end))
}

pub(crate) fn active_clause_range(selected: Range<usize>, len: usize, runs: &[(Range<usize>, i64, bool)]) -> Range<usize> {
    let clamp = |range: &Range<usize>| {
        let start = range.start.min(len);
        let end = range.end.min(len).max(start);
        start..end
    };
    if !runs.is_empty() {
        let max_style = runs.iter().map(|(_, style, _)| *style).max().unwrap_or(0);
        let min_style = runs.iter().map(|(_, style, _)| *style).min().unwrap_or(0);
        if max_style >= 2 && (runs.len() == 1 || max_style > min_style)
            && let Some((range, _, _)) = runs.iter().find(|(_, style, _)| *style == max_style)
        {
            return clamp(range);
        }
        if runs.len() > 1
            && runs.iter().any(|(_, _, accented)| *accented)
            && runs.iter().any(|(_, _, accented)| !*accented)
            && let Some((range, _, _)) = runs.iter().find(|(_, _, accented)| *accented)
        {
            return clamp(range);
        }
    }
    clamp(&selected)
}

#[cfg(target_vendor = "apple")]
pub(crate) fn attributed_marked_runs(attributed: &objc2_foundation::NSAttributedString) -> Vec<(Range<usize>, i64, bool)> {
    use objc2::runtime::AnyObject;
    use objc2_foundation::{NSNumber, NSRange, NSString};

    #[cfg(target_os = "ios")]
    fn color_is_accented(color: &AnyObject) -> bool {
        let (mut r, mut g, mut b, mut a) = (0.0_f64, 0.0_f64, 0.0_f64, 0.0_f64);
        let ok: bool = unsafe { objc2::msg_send![color, getRed: &mut r, green: &mut g, blue: &mut b, alpha: &mut a] };
        ok && a > 0.05 && (r.max(g).max(b) - r.min(g).min(b)) > 0.1
    }
    #[cfg(not(target_os = "ios"))]
    fn color_is_accented(_color: &AnyObject) -> bool {
        false
    }

    let total = attributed.length();
    let underline_key = NSString::from_str("NSUnderline");
    let bg_key = NSString::from_str("NSBackgroundColor");
    let underline_color_key = NSString::from_str("NSUnderlineColor");
    let mut runs = Vec::new();
    let mut at = 0usize;
    while at < total {
        let mut effective = NSRange::new(0, 0);
        let attrs = unsafe { attributed.attributesAtIndex_effectiveRange(at, &mut effective) };
        let style = attrs
            .objectForKey(&underline_key)
            .and_then(|value| value.downcast_ref::<NSNumber>().map(|n| (n.integerValue() as i64) & 0xff))
            .unwrap_or(0);
        let has_bg = attrs.objectForKey(&bg_key).is_some();
        let accented_underline = attrs
            .objectForKey(&underline_color_key)
            .is_some_and(|color| color_is_accented(&color));
        let start = effective.location.min(total);
        let end = effective.end().min(total).max(at + 1);
        runs.push((start..end, style, has_bg || accented_underline));
        at = end;
    }
    runs
}

pub(crate) fn unmark_text() -> TextInput {
    TextInput::Edit(ImeEdit::EndComposition)
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub(crate) fn select_range(range: Range<usize>) -> TextInput {
    TextInput::Edit(ImeEdit::Select(range))
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub(crate) fn delete_backward(composer: &ImeComposer) -> TextInput {
    if composer.marked_range_utf16().is_none() {
        let selected = composer.selected_range_utf16();
        if !selected.is_empty() {
            return TextInput::Edit(ImeEdit::Commit(String::new()));
        }
        let before = composer.prev_char_utf16_len();
        if before > 0 {
            return TextInput::Edit(ImeEdit::DeleteSurrounding { before, after: 0 });
        }
    }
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

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
#[derive(Clone, Copy, Debug)]
pub(crate) struct CaretSlide { at: [f64; 2] }

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
impl CaretSlide {
    const LETTER: f64 = 10.;
    const LINE: f64 = 28.;

    pub(crate) fn new(at: [f64; 2]) -> Self { Self { at } }

    pub(crate) fn moved(&mut self, to: [f64; 2]) -> Vec<TextInput> {
        let mut keys = Vec::new();
        for (axis, step, [back, on]) in [(1, Self::LINE, [KEYSYM_UP, KEYSYM_DOWN]), (0, Self::LETTER, [KEYSYM_LEFT, KEYSYM_RIGHT])] {
            let steps = ((to[axis] - self.at[axis]) / step).trunc();
            self.at[axis] += steps * step;
            let key = KeyPress { keysym: if steps < 0. { back } else { on }, utf8: String::new(), modifiers: no_modifiers() };
            keys.extend(std::iter::repeat_n(TextInput::Key(key.into()), steps.abs() as usize));
        }
        keys
    }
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

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub(crate) fn hid_key_modifiers(mut flags: [bool; 4], usage: i64, pressed: bool) -> KeyModifiers {
    match usage {
        0xE0 | 0xE4 => flags[0] = pressed,
        0xE1 | 0xE5 => flags[1] = pressed,
        0xE2 | 0xE6 => flags[2] = pressed,
        0xE3 | 0xE7 => flags[3] = pressed,
        _ => {}
    }
    let [ctrl, shift, alt, logo] = flags;
    KeyModifiers { ctrl, shift, alt, logo, ..no_modifiers() }
}

pub(crate) fn key_event(code: KeyCode, text: &str, base: &str, modifiers: KeyModifiers, pressed: bool, repeat: bool) -> Option<KeyEvent> {
    if code.modifier() {
        return Some(KeyEvent::Modifiers(modifiers));
    }
    let printable = |chars: &str| chars.chars().next().filter(|ch| !ch.is_control() && !('\u{f700}'..='\u{f8ff}').contains(ch));
    let keysym = |ch: char| if u32::from(ch) < 0x100 { u32::from(ch) } else { 0x0100_0000 | u32::from(ch) };
    let (keysym, utf8) = match code.named(modifiers) {
        Some(keysym) => (keysym, String::new()),
        None if modifiers.shortcut() => (
            u32::from(printable(base).filter(char::is_ascii).or_else(|| code.physical())?.to_ascii_lowercase()),
            String::new(),
        ),
        None if modifiers.alt => (keysym(code.physical().or_else(|| printable(text))?), String::new()),
        None => (keysym(printable(text)?), text.to_owned()),
    };
    Some(match (pressed, repeat) {
        (false, _) => KeyEvent::End(KeyEnd::Released(keysym)),
        (true, true) => KeyEvent::Press { key: KeyPress { keysym, utf8, modifiers }, phase: KeyPhase::Repeat },
        (true, false) => KeyPress { keysym, utf8, modifiers }.into(),
    })
}

pub(crate) fn editing_key_goes_to_text_system(code: KeyCode, modifiers: KeyModifiers, composing: bool) -> bool {
    if code.modifier() {
        return false;
    }
    if composing {
        return !modifiers.primary();
    }
    !modifiers.shortcut() && code.named(modifiers).is_none_or(|keysym| matches!(keysym, KEYSYM_RETURN | KEYSYM_BACKSPACE))
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub(crate) fn is_system_paste_key(code: KeyCode, base: &str, modifiers: KeyModifiers) -> bool {
    modifiers.primary_chord() && !modifiers.shift && (base.eq_ignore_ascii_case("v") || code.physical() == Some('v'))
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub(crate) fn paste_key_events() -> [KeyEvent; 2] {
    let modifiers = KeyModifiers::press_primary(PrimaryModifier::Command);
    let keysym = u32::from(b'v');
    [
        KeyPress { keysym, utf8: String::new(), modifiers }.into(),
        KeyEvent::End(KeyEnd::Released(keysym)),
    ]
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
        let marked_one = marked_text(&composer, "にほ".into(), 2..2, None);
        let first = routed(&mut composer, marked_one);
        let marked_two = marked_text(&composer, "日本".into(), 0..2, None);
        let second = routed(&mut composer, marked_two);
        assert_eq!(first[0].preedit_cursor, Some((6, 6)));
        assert_eq!(second[0].preedit_cursor, Some((0, 6)));
        assert_eq!(composer.marked_range_utf16(), Some(6..8));
        assert_eq!(insert_text(&composer, "本".into(), Some(6..7)), [TextInput::Edit(ImeEdit::Commit("本".into()))]);
        let committed = routed(&mut composer, vec![unmark_text()]);
        assert_eq!(committed[0].commit.as_deref(), Some("日本"));
        assert_eq!(composer.state().surrounding_text, "café é日本");
        assert_eq!(insert_text(&composer, "x".into(), Some(NOT_FOUND..NOT_FOUND)), [TextInput::Edit(ImeEdit::Commit("x".into()))]);
        assert!(matches!(insert_text(&composer, "\n".into(), None)[..], [TextInput::Key(KeyEvent::Press { key: KeyPress { keysym: KEYSYM_RETURN, .. }, .. })]));
        assert_eq!(delete_backward(&composer), TextInput::Edit(ImeEdit::DeleteSurrounding { before: 1, after: 0 }));
        let mut empty = ImeComposer::default();
        empty.set_state(ImeCursorState { enabled: true, ..Default::default() });
        assert!(matches!(delete_backward(&empty), TextInput::Key(KeyEvent::Press { key: KeyPress { keysym: KEYSYM_BACKSPACE, .. }, .. })));
        let mut selected = ImeComposer::default();
        selected.set_state(ImeCursorState { enabled: true, surrounding_text: "하".into(), cursor_byte: 3, anchor_byte: 0, ..Default::default() });
        assert_eq!(delete_backward(&selected), TextInput::Edit(ImeEdit::Commit(String::new())));
        let mut emoji = ImeComposer::default();
        emoji.set_state(ImeCursorState { enabled: true, surrounding_text: "a😀".into(), cursor_byte: 5, anchor_byte: 5, ..Default::default() });
        assert_eq!(delete_backward(&emoji), TextInput::Edit(ImeEdit::DeleteSurrounding { before: 2, after: 0 }));
    }

    #[test]
    fn active_clause_range_reads_thick_or_accented_runs_from_attributed_marked_text() {
        assert_eq!(active_clause_range(4..4, 4, &[(0..4, 1, false)]), 4..4);
        assert_eq!(active_clause_range(3..3, 3, &[(0..3, 2, false)]), 0..3);
        assert_eq!(active_clause_range(9..9, 9, &[(0..2, 1, false), (2..5, 2, false), (5..9, 1, false)]), 2..5);
        assert_eq!(active_clause_range(9..9, 9, &[(0..5, 1, false), (5..9, 1, true)]), 5..9);
        assert_eq!(active_clause_range(2..5, 9, &[]), 2..5);
    }

    #[test]
    fn stepping_through_clauses_answers_with_the_caret_the_input_method_set() {
        let mut composer = ImeComposer::default();
        composer.set_state(ImeCursorState { enabled: true, surrounding_text: "あ".into(), cursor_byte: 3, anchor_byte: 3, ..Default::default() });
        let mut step = |caret: usize, clause: Range<usize>| {
            let runs = [(0..clause.start, 1, false), (clause.clone(), 2, false), (clause.end..9, 1, false)];
            let inputs = marked_clauses(&composer, "私は学校に行きます".into(), caret..caret, &runs, None);
            let drawn = routed(&mut composer, inputs).remove(0).preedit_cursor;
            let echo = ImeCursorState { composing: true, ..composer.state().clone() };
            assert!(!composer.set_state(echo).changed);
            assert_eq!((composer.selected_range_utf16(), composer.marked_range_utf16()), (caret + 1..caret + 1, Some(1..10)));
            assert_eq!(drawn, Some((3 * clause.start as i32, 3 * clause.end as i32)), "the active clause is still drawn");
        };
        for (caret, clause) in [(9, 5..9), (5, 2..5), (2, 0..2), (5, 2..5)] { step(caret, clause); }
        let _ = routed(&mut composer, vec![unmark_text()]);
        assert_eq!(composer.selected_range_utf16(), 10..10);
    }

    #[test]
    fn sliding_on_the_space_bar_walks_the_caret_by_letters_and_lines() {
        let mut slide = CaretSlide::new([100., 40.]);
        let mut keys = |to| slide.moved(to).into_iter().map(|input| match input {
            TextInput::Key(KeyEvent::Press { key, .. }) => key.keysym,
            other => panic!("{other:?}"),
        }).collect::<Vec<_>>();
        assert_eq!(keys([109., 40.]), []);
        assert_eq!(keys([121., 42.]), [KEYSYM_RIGHT; 2]);
        assert_eq!(keys([119., 69.]), [KEYSYM_DOWN]);
        assert_eq!(keys([89., 40.]), [KEYSYM_UP, KEYSYM_LEFT, KEYSYM_LEFT, KEYSYM_LEFT]);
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
        assert_eq!(key_event(KeyCode::Hid(0x19), "ㅍ", "ㅍ", command, true, false), press(u32::from(b'v'), "", command));
        assert_eq!(key_event(KeyCode::Mac(0x09), "ㅍ", "ㅍ", command, true, false), press(u32::from(b'v'), "", command));
        let option = KeyModifiers { alt: true, ..plain };
        assert_eq!(key_event(KeyCode::Mac(0x13), "™", "2", option, true, false), press(u32::from(b'2'), "", option));
        assert_eq!(key_event(KeyCode::Mac(0x7A), "\u{f704}", "\u{f704}", plain, true, false), press(0xffbe, "", plain));
        assert_eq!(key_event(KeyCode::Mac(0x7F), "\u{f72c}", "\u{f72c}", plain, true, false), None);
        assert_eq!(key_event(KeyCode::Hid(0xE1), "", "", KeyModifiers { shift: true, ..plain }, true, false),
            Some(KeyEvent::Modifiers(KeyModifiers { shift: true, ..plain })));
        let apple_plain = no_modifiers();
        assert_eq!(hid_key_modifiers([false, true, false, false], 0xE1, false), apple_plain);
        assert_eq!(hid_key_modifiers([false, false, false, true], 0xE3, false), apple_plain);
        assert_eq!(hid_key_modifiers([false, false, false, false], 0xE1, true), KeyModifiers { shift: true, ..apple_plain });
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
            assert!(editing_key_goes_to_text_system(two, option, false) && editing_key_goes_to_text_system(space, option, false));
        }
        let mut composer = ImeComposer::default();
        composer.set_state(ImeCursorState { enabled: true, ..Default::default() });
        let inputs = insert_text(&composer, "™".into(), Some(NOT_FOUND..NOT_FOUND));
        let typed = routed(&mut composer, inputs);
        assert_eq!(typed[0].commit.as_deref(), Some("™"));
        assert_eq!(composer.state().surrounding_text, "™");
    }

    #[test]
    fn t11_t12_apple_text_keys_go_to_the_text_system_while_editing() {
        let plain = no_modifiers();
        let command = KeyModifiers { logo: true, ..plain };
        let ctrl = KeyModifiers { ctrl: true, ..plain };
        let shift = KeyModifiers { shift: true, ..plain };
        assert!(editing_key_goes_to_text_system(KeyCode::Mac(0x0E), plain, false));
        assert!(editing_key_goes_to_text_system(KeyCode::Mac(0x24), plain, false));
        assert!(editing_key_goes_to_text_system(KeyCode::Hid(0x2A), plain, false));
        assert!(!editing_key_goes_to_text_system(KeyCode::Mac(0x35), plain, false));
        assert!(!editing_key_goes_to_text_system(KeyCode::Hid(0x50), plain, false));
        assert!(!editing_key_goes_to_text_system(KeyCode::Mac(0x00), command, false));

        for key in [
            KeyCode::Mac(0x35), KeyCode::Mac(0x30), KeyCode::Mac(0x7B), KeyCode::Mac(0x7C),
            KeyCode::Mac(0x7D), KeyCode::Mac(0x7E), KeyCode::Mac(0x74), KeyCode::Mac(0x79),
            KeyCode::Mac(0x75), KeyCode::Mac(0x31),
            KeyCode::Hid(0x29), KeyCode::Hid(0x2B), KeyCode::Hid(0x50), KeyCode::Hid(0x4F),
            KeyCode::Hid(0x51), KeyCode::Hid(0x52), KeyCode::Hid(0x4B), KeyCode::Hid(0x4E),
            KeyCode::Hid(0x4C), KeyCode::Hid(0x2C),
        ] {
            assert!(editing_key_goes_to_text_system(key, plain, true), "{key:?}");
            assert!(editing_key_goes_to_text_system(key, shift, true), "shift {key:?}");
        }
        assert!(editing_key_goes_to_text_system(KeyCode::Mac(0x26), ctrl, true));
        assert!(editing_key_goes_to_text_system(KeyCode::Hid(0x0D), ctrl, true));
        assert!(!editing_key_goes_to_text_system(KeyCode::Mac(0x01), command, true));
        assert!(!editing_key_goes_to_text_system(KeyCode::Mac(0x06), command, true));
        assert!(!editing_key_goes_to_text_system(KeyCode::Hid(0x16), command, true));
        assert!(!editing_key_goes_to_text_system(KeyCode::Hid(0x1D), command, true));
        assert!(!editing_key_goes_to_text_system(KeyCode::Mac(0x38), shift, true));
        assert!(!editing_key_goes_to_text_system(KeyCode::Hid(0xE1), shift, true));

        let mut keys = ctk_runtime::ime::ComposedKeys::default();
        keys.own(KeyCode::Mac(0x0E).code());
        assert!(!keys.release_reaches_app(0x0E));
        assert!(keys.release_reaches_app(0x0E));
    }

    #[test]
    fn mac_reconversion_replaces_the_target_range_instead_of_writing_twice() {
        let mut composer = ImeComposer::default();
        composer.set_state(ImeCursorState { enabled: true, surrounding_text: "日本です".into(), cursor_byte: 6, anchor_byte: 0, ..Default::default() });
        assert_eq!(document_substring(&composer, 0..100), Some(("日本です".into(), 0..4)));
        assert_eq!(document_substring(&composer, NOT_FOUND..NOT_FOUND), None);

        let inputs = marked_text(&composer, "にほん".into(), 0..3, Some(0..2));
        assert_eq!(inputs, [
            TextInput::Edit(ImeEdit::ComposeAgain(0..2)),
            TextInput::Edit(ImeEdit::Preedit { text: "にほん".into(), cursor: Some(0..3) }),
        ]);
        let events = routed(&mut composer, inputs);
        assert_eq!(events.len(), 1);
        assert_eq!((events[0].delete_before, events[0].delete_after, events[0].preedit.as_deref()), (0, 0, Some("にほん")));
        assert_eq!(composer.document_text(0..5), "にほんです");
        let updated = marked_text(&composer, "二本".into(), 0..2, Some(0..3));
        assert_eq!(updated, [TextInput::Edit(ImeEdit::Preedit { text: "二本".into(), cursor: Some(0..2) })]);
        let _ = routed(&mut composer, updated);
        let committed = routed(&mut composer, vec![unmark_text()]);
        assert_eq!(committed[0].commit.as_deref(), Some("二本"));
        assert_eq!(composer.state().surrounding_text, "二本です");

        composer.set_state(ImeCursorState { enabled: true, surrounding_text: "日本です".into(), cursor_byte: 6, anchor_byte: 6, ..Default::default() });
        let adjacent = marked_text(&composer, "にほん".into(), 0..3, Some(0..2));
        let events = routed(&mut composer, adjacent);
        assert_eq!((events[0].delete_before, events[0].delete_after, events[0].preedit.as_deref()), (6, 0, Some("にほん")));
        assert_eq!(composer.document_text(0..5), "にほんです");
        let _ = routed(&mut composer, vec![unmark_text()]);
        assert_eq!(composer.state().surrounding_text, "にほんです");

        let mut flag_composer = ImeComposer::default();
        flag_composer.set_state(ImeCursorState { enabled: true, surrounding_text: "日本です".into(), anchor_byte: 0, cursor_byte: 6, ..Default::default() });
        for (text, sel, repl) in [
            (" ", 0..1, 0..2),
            ("", 0..0, NOT_FOUND..NOT_FOUND),
            ("日本", 0..2, NOT_FOUND..NOT_FOUND),
            ("日本", 0..2, NOT_FOUND..NOT_FOUND),
        ] {
            let inputs = marked_text(&flag_composer, text.into(), sel, Some(repl));
            let _ = routed(&mut flag_composer, inputs);
        }
        for composing in [true, false, true, true] {
            let echo = ImeCursorState { enabled: true, surrounding_text: "です".into(), anchor_byte: 0, cursor_byte: 0, composing, ..Default::default() };
            assert!(!flag_composer.set_state(echo).changed);
        }
        assert_eq!((flag_composer.document_text(0..4), flag_composer.marked_range_utf16()), ("日本です".into(), Some(0..2)));
        let flag_mark = marked_text(&flag_composer, "🇯🇵".into(), 0..4, Some(NOT_FOUND..NOT_FOUND));
        let _ = routed(&mut flag_composer, flag_mark);
        let flag_commit = insert_text(&flag_composer, "🇯🇵".into(), Some(NOT_FOUND..NOT_FOUND));
        let _ = routed(&mut flag_composer, flag_commit);
        assert_eq!((flag_composer.state().surrounding_text.as_str(), flag_composer.marked_range_utf16()), ("🇯🇵です", None));
    }

    #[test]
    fn ipad_korean_recorded_select_delete_insert_composes_word_and_sentence_in_field() {
        let mut composer = ImeComposer::default();
        let mut field = ctk::text_edit::InlineTextEditor::new("", 14.0, 1.0);
        composer.set_state(field.ime_state());

        let apply_inputs = |composer: &mut ImeComposer, field: &mut ctk::text_edit::InlineTextEditor, inputs: Vec<TextInput>| {
            let mut echoes = Vec::new();
            for input in inputs {
                if let TextInput::Edit(edit) = input
                    && let Some(event) = composer.edit(edit)
                {
                    field.apply_ime(&event);
                    echoes.push(field.ime_state());
                }
            }
            echoes
        };
        let insert = |composer: &mut ImeComposer, field: &mut ctk::text_edit::InlineTextEditor, text: &str| {
            let inputs = insert_text(composer, text.into(), None);
            apply_inputs(composer, field, inputs)
        };
        let backspace = |composer: &mut ImeComposer, field: &mut ctk::text_edit::InlineTextEditor| {
            let input = delete_backward(composer);
            apply_inputs(composer, field, vec![input])
        };
        let select = |composer: &mut ImeComposer, field: &mut ctk::text_edit::InlineTextEditor, range: Range<usize>| {
            apply_inputs(composer, field, vec![select_range(range)])
        };

        let mut echoes = Vec::new();
        echoes.extend(insert(&mut composer, &mut field, "ㅎ"));
        assert_eq!((composer.state().surrounding_text.as_str(), field.committed_text().as_str()), ("ㅎ", "ㅎ"));

        echoes.extend(select(&mut composer, &mut field, 0..1));
        assert_eq!(composer.selected_range_utf16(), 0..1);
        echoes.extend(backspace(&mut composer, &mut field));
        assert_eq!((composer.state().surrounding_text.as_str(), field.committed_text().as_str()), ("", ""));
        echoes.extend(insert(&mut composer, &mut field, "하"));

        echoes.extend(select(&mut composer, &mut field, 0..1));
        echoes.extend(backspace(&mut composer, &mut field));
        echoes.extend(insert(&mut composer, &mut field, "한"));

        echoes.extend(insert(&mut composer, &mut field, "ㄱ"));
        assert_eq!((composer.state().surrounding_text.as_str(), field.committed_text().as_str()), ("한ㄱ", "한ㄱ"));

        echoes.extend(select(&mut composer, &mut field, 0..2));
        assert_eq!(composer.selected_range_utf16(), 0..2);
        echoes.extend(backspace(&mut composer, &mut field));
        assert_eq!((composer.state().surrounding_text.as_str(), field.committed_text().as_str()), ("", ""));
        echoes.extend(insert(&mut composer, &mut field, "한"));
        echoes.extend(insert(&mut composer, &mut field, "그"));
        assert_eq!((composer.state().surrounding_text.as_str(), field.committed_text().as_str()), ("한그", "한그"));

        echoes.extend(select(&mut composer, &mut field, 0..2));
        echoes.extend(backspace(&mut composer, &mut field));
        echoes.extend(insert(&mut composer, &mut field, "한"));
        echoes.extend(insert(&mut composer, &mut field, "글"));
        assert_eq!((composer.state().surrounding_text.as_str(), field.committed_text().as_str()), ("한글", "한글"));

        for echo in echoes {
            let sync = composer.set_state(echo);
            assert!(!sync.changed && !sync.reset, "late echoes of own Korean edits must not notify UIKit");
            assert_eq!(composer.state().surrounding_text, "한글");
        }

        let append_two = |composer: &mut ImeComposer, field: &mut ctk::text_edit::InlineTextEditor, keep: &str, grow: &str| {
            let len = composer.document_utf16_len();
            let _ = select(composer, field, len.saturating_sub(2)..len);
            let _ = backspace(composer, field);
            let _ = insert(composer, field, keep);
            let _ = insert(composer, field, grow);
        };
        let _ = insert(&mut composer, &mut field, " ");
        let _ = insert(&mut composer, &mut field, "ㅇ");
        let len = composer.document_utf16_len();
        let _ = select(&mut composer, &mut field, len - 1..len);
        let _ = backspace(&mut composer, &mut field);
        let _ = insert(&mut composer, &mut field, "안");
        let _ = insert(&mut composer, &mut field, "ㄴ");
        append_two(&mut composer, &mut field, "안", "녕");
        let _ = insert(&mut composer, &mut field, ".");
        assert_eq!((composer.state().surrounding_text.as_str(), field.committed_text().as_str()), ("한글 안녕.", "한글 안녕."));

        let command = KeyModifiers { logo: true, ..no_modifiers() };
        let undo = KeyPress { keysym: u32::from(b'z'), utf8: String::new(), modifiers: command };
        let redo = KeyPress { keysym: u32::from(b'z'), utf8: String::new(), modifiers: KeyModifiers { shift: true, ..command } };
        let _ = field.handle_key(&undo);
        assert_eq!(field.committed_text(), "", "undo takes back the whole iPad Korean burst in one field step");
        let _ = field.handle_key(&redo);
        assert_eq!(field.committed_text(), "한글 안녕.");

        let moved_by_tap = ImeCursorState { enabled: true, surrounding_text: "한글 안녕.".into(), cursor_byte: 0, anchor_byte: 0, ..Default::default() };
        assert!(composer.set_state(moved_by_tap).changed);
        assert!(routed(&mut composer, vec![select_range(0..0)]).is_empty(), "echoed selection after tap never moves caret twice");

        let moved_by_shift_arrow = ImeCursorState { enabled: true, surrounding_text: "한글 안녕.".into(), cursor_byte: 3, anchor_byte: 0, ..Default::default() };
        assert!(composer.set_state(moved_by_shift_arrow).changed);
        assert!(routed(&mut composer, vec![select_range(0..1)]).is_empty(), "echoed selection after Shift+arrow never moves twice");

        let mut slide = CaretSlide::new([0.0, 0.0]);
        assert!(slide.moved([12.0, 0.0]).iter().all(|input| matches!(input, TextInput::Key(_))));
    }

    #[test]
    fn ipad_system_paste_key_matches_cmd_v_across_keyboard_layouts_and_produces_paste_events() {
        let plain = no_modifiers();
        let command = KeyModifiers::press_primary(PrimaryModifier::Command);
        let cmd_shift = KeyModifiers { shift: true, ..command };
        let ctrl = KeyModifiers { ctrl: true, ..plain };
        assert!(is_system_paste_key(KeyCode::Hid(0x19), "v", command));
        assert!(is_system_paste_key(KeyCode::Hid(0x19), "V", command));
        assert!(is_system_paste_key(KeyCode::Hid(0x19), "ㅍ", command));
        assert!(!is_system_paste_key(KeyCode::Hid(0x19), "v", cmd_shift));
        assert!(!is_system_paste_key(KeyCode::Hid(0x19), "v", ctrl));
        assert!(!is_system_paste_key(KeyCode::Hid(0x19), "v", plain));
        assert!(!is_system_paste_key(KeyCode::Hid(0x06), "c", command));

        let [down, up] = paste_key_events();
        let KeyEvent::Press { key, .. } = down else { panic!("expected key press") };
        assert_eq!(ctk::text_edit::clipboard_command(&key), Some(ctk::text_edit::ClipboardCommand::Paste));
        assert_eq!(up, KeyEvent::End(KeyEnd::Released(u32::from(b'v'))));
    }
}

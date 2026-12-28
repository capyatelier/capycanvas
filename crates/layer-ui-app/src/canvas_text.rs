use ctk::text_edit::{self, ClipboardCommand, KEYSYM_BACKSPACE, KEYSYM_DELETE, KEYSYM_DOWN, KEYSYM_END, KEYSYM_HOME, KEYSYM_KP_ENTER, KEYSYM_LEFT, KEYSYM_RETURN, KEYSYM_RIGHT, KEYSYM_TAB, KEYSYM_UP};
use ctk::{ImeCursorState, ImeEvent, KeyPress, PrimaryModifier, TextFieldKind};
use ctk_scene::Rect;
use layer_ui::{TextAction, TextLook, TextMove, TextSpan, TextTypingView, TextWrite, UiSnapshot};

#[derive(Default)]
pub(crate) struct CanvasText { view: Option<TextTypingView>, sent: Option<u64>, keyboard_request: u64 }

pub(crate) enum CanvasTextKey { Action(TextAction), Paste }

impl CanvasText {
    pub(crate) fn is_open(&self) -> bool { self.view.is_some() }

    pub(crate) fn sync(&mut self, next: &UiSnapshot) {
        let shown = Option::as_ref(&next.text_typing);
        if shown.is_some_and(|shown| self.view.as_ref().is_none_or(|view| view.taps != shown.taps)) { self.keyboard_request = text_edit::next_keyboard_request(); }
        if let (Some(local), Some(shown), Some(sent)) = (&mut self.view, shown, self.sent) && next.acked_action_seq < sent {
            (local.caret_rect, local.taps) = (shown.caret_rect, shown.taps);
            return;
        }
        (self.view, self.sent) = (shown.cloned(), None);
    }

    pub(crate) fn send(&mut self, action: &TextAction, seq: u64) {
        let Some(view) = &mut self.view else { return };
        self.sent = Some(seq);
        match action {
            TextAction::Write { write } => apply(view, write),
            TextAction::Paste { text } => apply(view, &TextWrite::text(text.clone())),
            TextAction::Cut => apply(view, &TextWrite::text("")),
            TextAction::SelectAll => (view.anchor, view.caret) = (0, view.words.len() as u32),
            TextAction::Look { look: TextLook::Bold(bold) } => view.bold = *bold,
            TextAction::Look { look: TextLook::Italic(italic) } => view.italic = *italic,
            TextAction::Done => self.view = None,
            _ => (),
        }
    }

    pub(crate) fn key(&self, key: &KeyPress) -> Option<CanvasTextKey> {
        use CanvasTextKey::Action;
        if let Some(command) = text_edit::clipboard_command(key) {
            return Some(match command {
                ClipboardCommand::Copy => Action(TextAction::Copy),
                ClipboardCommand::Cut => Action(TextAction::Cut),
                ClipboardCommand::Paste => CanvasTextKey::Paste,
            });
        }
        let modifiers = key.modifiers;
        let kern = modifiers.alt
            && !modifiers.shortcut()
            && (!modifiers.word_chord()
                || (!modifiers.shift && self.view.as_ref().is_some_and(|v| v.anchor == v.caret)));
        if kern {
            let big = modifiers.shift;
            let to = match key.keysym {
                KEYSYM_LEFT => Some(TextMove::Left),
                KEYSYM_RIGHT => Some(TextMove::Right),
                KEYSYM_UP => Some(TextMove::Up),
                KEYSYM_DOWN => Some(TextMove::Down),
                _ => None,
            };
            if let Some(to) = to {
                return Some(Action(TextAction::Kern { to, big }));
            }
        }
        let line = modifiers.primary_modifier == PrimaryModifier::Command && modifiers.primary_chord();
        let word = modifiers.word_chord();
        let moves = line || word || !modifiers.chorded();
        let span = if word { TextSpan::Word } else if line { TextSpan::Line } else { TextSpan::Letter };
        let extend = modifiers.shift;
        let write = |text: &str| Some(Action(TextAction::Write { write: TextWrite::text(text) }));
        let look = |look| Some(Action(TextAction::Look { look }));
        let step = |to, span| Some(Action(TextAction::Step { to, span, extend }));
        match key.keysym {
            KEYSYM_RETURN | KEYSYM_KP_ENTER if modifiers.primary_chord() => Some(Action(TextAction::Done)),
            KEYSYM_RETURN | KEYSYM_KP_ENTER if !modifiers.chorded() => write(if modifiers.shift { TextWrite::LINE_BREAK } else { "\n" }),
            KEYSYM_TAB if !modifiers.chorded() && !modifiers.shift => write("\t"),
            0x61 | 0x41 if modifiers.primary_chord() && !modifiers.shift => Some(Action(TextAction::SelectAll)),
            0x62 | 0x42 if modifiers.primary_chord() && !modifiers.shift => look(TextLook::Bold(!self.view.as_ref()?.bold)),
            0x69 | 0x49 if modifiers.primary_chord() && !modifiers.shift => look(TextLook::Italic(!self.view.as_ref()?.italic)),
            KEYSYM_BACKSPACE | KEYSYM_DELETE if moves => Some(Action(TextAction::Erase { forward: key.keysym == KEYSYM_DELETE, span })),
            KEYSYM_LEFT if moves => step(TextMove::Left, span),
            KEYSYM_RIGHT if moves => step(TextMove::Right, span),
            KEYSYM_UP if moves => step(TextMove::Up, span),
            KEYSYM_DOWN if moves => step(TextMove::Down, span),
            KEYSYM_HOME | KEYSYM_END if !modifiers.chorded() || modifiers.primary_chord() => step(
                if key.keysym == KEYSYM_HOME { TextMove::Start } else { TextMove::End },
                if modifiers.chorded() { TextSpan::All } else { TextSpan::Line },
            ),
            _ => text_edit::typed_text(key).and_then(|text| write(&text)),
        }
    }

    pub(crate) fn ime_state(&self) -> Option<ImeCursorState> {
        let view = self.view.as_ref()?;
        let [x, y, width, height] = view.caret_rect;
        Some(ImeCursorState {
            enabled: true,
            cursor_rect: Rect::new(x, y, width, height),
            surrounding_text: view.words.to_string(),
            cursor_byte: view.caret,
            anchor_byte: view.anchor,
            composing: view.composing,
            purpose: TextFieldKind::Multiline,
            keyboard_request: self.keyboard_request,
        })
    }
}

pub(crate) fn ime_write(ime: &ImeEvent) -> TextWrite {
    TextWrite {
        delete_before: ime.delete_before,
        delete_after: ime.delete_after,
        commit: ime.commit.clone(),
        preedit: ime.preedit.clone(),
        preedit_cursor: ime.preedit_cursor.map(|(from, to)| [from, to].map(|at| at.max(0) as u32)),
    }
}

fn boundary(text: &str, at: usize) -> usize {
    (0..=at.min(text.len())).rev().find(|&at| text.is_char_boundary(at)).unwrap_or(0)
}

fn apply(view: &mut TextTypingView, write: &TextWrite) {
    let mut words = view.words.to_string();
    let ends = [view.anchor, view.caret].map(|at| boundary(&words, at as usize));
    let (start, end) = (ends[0].min(ends[1]), ends[0].max(ends[1]));
    let after = boundary(&words, end.saturating_add(write.delete_after as usize)).max(end);
    words.replace_range(end..after, "");
    let before = boundary(&words, start.saturating_sub(write.delete_before as usize));
    words.replace_range(before..start, "");
    let mut selected = before..before + end - start;
    let composing = write.preedit.as_ref().is_some_and(|preedit| !preedit.is_empty());
    if write.commit.is_some() || composing {
        let commit = write.commit.as_deref().unwrap_or("");
        words.replace_range(selected.clone(), commit);
        let caret = selected.start + commit.len();
        selected = caret..caret;
    }
    (view.anchor, view.caret) = (selected.start as u32, selected.end as u32);
    (view.words, view.composing) = (words.into(), composing);
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::tests::{OutcomeActions, snap_from, test_session_with_preset};
    use ctk::text_edit::{KEYSYM_ESCAPE, KeyModifiers, PrimaryModifier};
    use layer_ui::{Platform, UiAction, WorkspacePreset};
    use std::sync::Arc;

    pub(crate) fn typing(snapshot: &mut Arc<UiSnapshot>, words: &str, caret: u32) {
        Arc::make_mut(snapshot).text_typing = Arc::new(Some(TextTypingView {
            words: words.into(), anchor: caret, caret, caret_rect: [200., 300., 2., 24.], composing: false, bold: false, italic: false, taps: 0,
        }));
    }

    fn canvas_with_caret(words: &str, anchor: u32, caret: u32) -> CanvasText {
        CanvasText {
            view: Some(TextTypingView {
                words: words.into(),
                anchor,
                caret,
                caret_rect: [0.0; 4],
                composing: false,
                bold: false,
                italic: false,
                taps: 0,
            }),
            sent: None,
            keyboard_request: 0,
        }
    }

    #[test]
    fn alt_arrow_keys_map_to_pair_kerning_actions() {
        let ct = canvas_with_caret("AV", 1, 1);
        let linux_alt = KeyModifiers { alt: true, primary_modifier: PrimaryModifier::Control, ..KeyModifiers::default() };
        let press = |keysym, modifiers| KeyPress { keysym, utf8: String::new(), modifiers };
        assert!(matches!(ct.key(&press(KEYSYM_LEFT, linux_alt)), Some(CanvasTextKey::Action(TextAction::Kern { to: TextMove::Left, big: false }))));
        assert!(matches!(ct.key(&press(KEYSYM_RIGHT, linux_alt)), Some(CanvasTextKey::Action(TextAction::Kern { to: TextMove::Right, big: false }))));
        assert!(matches!(ct.key(&press(KEYSYM_UP, linux_alt)), Some(CanvasTextKey::Action(TextAction::Kern { to: TextMove::Up, big: false }))));
        assert!(matches!(ct.key(&press(KEYSYM_DOWN, KeyModifiers { shift: true, ..linux_alt })), Some(CanvasTextKey::Action(TextAction::Kern { to: TextMove::Down, big: true }))));

        let mac_opt = KeyModifiers { alt: true, primary_modifier: PrimaryModifier::Command, ..KeyModifiers::default() };
        assert!(matches!(ct.key(&press(KEYSYM_LEFT, mac_opt)), Some(CanvasTextKey::Action(TextAction::Kern { to: TextMove::Left, big: false }))));
        let ct_sel = canvas_with_caret("AV", 0, 2);
        assert!(matches!(ct_sel.key(&press(KEYSYM_LEFT, mac_opt)), Some(CanvasTextKey::Action(TextAction::Step { to: TextMove::Left, span: TextSpan::Word, extend: false }))));
    }

    #[test]
    fn a_tap_in_the_words_on_the_canvas_asks_for_the_keyboard_again_also_before_typed_words_are_laid_out() {
        let mut session = test_session_with_preset(Platform::Gtk, [1400, 900], WorkspacePreset::Illustrator);
        let mut host = crate::WorkspaceHost::with_platform(Platform::Gtk);
        let mut shown = snap_from(&mut session, None, 0);
        typing(&mut shown, "ab", 2);
        host.update_snapshot(shown.clone(), 0);
        let opened = host.ime_state();
        host.update_snapshot(shown.clone(), 1);
        assert_eq!(host.ime_state(), opened);
        let tap = |shown: &mut Arc<UiSnapshot>| {
            let mut view = Option::clone(&shown.text_typing).unwrap();
            view.taps += 1;
            Arc::make_mut(shown).text_typing = Arc::new(Some(view));
        };
        tap(&mut shown);
        host.update_snapshot(shown.clone(), 2);
        let tapped = host.ime_state();
        assert_ne!(tapped.keyboard_request, opened.keyboard_request);
        let _ = host.key_event(&KeyPress { keysym: 0x63, utf8: "c".into(), modifiers: KeyModifiers::default() }, 3);
        assert_eq!(host.ime_state().keyboard_request, tapped.keyboard_request);
        tap(&mut shown);
        host.update_snapshot(shown, 4);
        assert_eq!(host.ime_state().surrounding_text, "abc");
        assert_ne!(host.ime_state().keyboard_request, tapped.keyboard_request);
    }

    #[test]
    fn keys_words_from_an_input_method_and_pasted_text_go_to_the_text_on_the_canvas() {
        let mut session = test_session_with_preset(Platform::Gtk, [1400, 900], WorkspacePreset::Illustrator);
        let mut host = crate::WorkspaceHost::with_platform(Platform::Gtk);
        let mut shown = snap_from(&mut session, None, 0);
        typing(&mut shown, "ab", 2);
        host.update_snapshot(shown.clone(), 0);
        let _ = host.build_scene([1400., 900.], 1., Some(false), 1);
        let ime = host.ime_state();
        assert_eq!((ime.purpose, ime.cursor_rect), (TextFieldKind::Multiline, Rect::new(200., 300., 2., 24.)));

        let press = |keysym, utf8: &str, modifiers| KeyPress { keysym, utf8: utf8.into(), modifiers };
        let plain = ctk::KeyModifiers::default();
        let ctrl = ctk::KeyModifiers { ctrl: true, ..plain };
        let sent = |out: crate::host::UiEventOutcome| out.into_ui_actions().filter_map(|action| match action {
            UiAction::Text { action } => Some(action),
            _ => None,
        }).collect::<Vec<_>>();
        let written = |text: &str| vec![TextAction::Write { write: TextWrite::text(text) }];
        assert_eq!(sent(host.key_event(&press(0x62, "b", plain), 2)), written("b"), "b types, it doesn't pick the brush");
        assert_eq!(sent(host.key_event(&press(KEYSYM_RETURN, "", plain), 3)), written("\n"));
        assert_eq!((host.ime_state().surrounding_text.as_str(), host.ime_state().cursor_byte), ("abb\n", 4), "the keyboard sees the words before they are laid out");
        host.update_snapshot(shown.clone(), 4);
        assert_eq!(host.ime_state().surrounding_text, "abb\n", "an older frame doesn't take typed words back");

        let composed = TextWrite { preedit: Some("にほ".into()), preedit_cursor: Some([6, 6]), ..TextWrite::default() };
        assert_eq!(sent(host.ime_event(&ImeEvent { preedit: Some("にほ".into()), preedit_cursor: Some((6, 6)), ..Default::default() }, 5)), [TextAction::Write { write: composed }]);
        assert!(host.ime_state().composing);
        assert_eq!(sent(host.ime_event(&ImeEvent { commit: Some("日本".into()), ..Default::default() }, 6)), written("日本"));
        assert_eq!(host.ime_state().surrounding_text, "abb\n日本");

        let paste = host.key_event(&press(0x76, "", ctrl), 7);
        assert!(paste.ops.iter().any(|op| matches!(op, crate::host::AppOutputOp::Effect(ctk::Effect::ReadClipboardText(_)))));
        assert_eq!(sent(host.paste_text(crate::a11y::DRAWING_CANVAS_NODE_ID, "two\nrows".into(), 8)), [TextAction::Paste { text: "two\nrows".into() }]);
        let undo = host.key_event(&press(0x7a, "", ctrl), 9);
        assert!(!undo.consumed && undo.ops.is_empty(), "the session's own shortcuts still work: {:?}", undo.ops);
        assert_eq!(sent(host.key_event(&press(KEYSYM_ESCAPE, "", plain), 10)), [TextAction::Done]);
        assert!(!host.ime_state().enabled);
    }
}

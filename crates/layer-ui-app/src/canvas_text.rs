use ctk::text_edit::{self, ClipboardCommand, KEYSYM_BACKSPACE, KEYSYM_DELETE, KEYSYM_DOWN, KEYSYM_END, KEYSYM_F2, KEYSYM_HOME, KEYSYM_KP_ENTER, KEYSYM_LEFT, KEYSYM_RETURN, KEYSYM_RIGHT, KEYSYM_TAB, KEYSYM_UP};
use ctk::{ImeCursorState, ImeEvent, KeyPress, PrimaryModifier, TextFieldKind};
use ctk_scene::Rect;
use layer_ui::{TextAction, TextLook, TextMove, TextSpan, TextTypingView, TextWrite, UiSnapshot};

#[derive(Default)]
pub(crate) struct CanvasText {
    view: Option<TextTypingView>,
    sent: Option<u64>,
    keyboard_request: u64,
    dropped_open_word: bool,
}

pub(crate) enum CanvasTextKey { Action(TextAction), Paste }

impl CanvasText {
    pub(crate) fn is_open(&self) -> bool { self.view.is_some() }
    pub(crate) fn is_composing(&self) -> bool { self.view.as_ref().is_some_and(|view| view.composing) }
    pub(crate) fn has_open_word(&self) -> bool { self.view.as_ref().is_some_and(|view| view.composing || self.dropped_open_word) }

    pub(crate) fn sync(&mut self, next: &UiSnapshot) {
        let shown = Option::as_ref(&next.text_typing);
        if shown.is_some_and(|shown| self.view.as_ref().is_none_or(|view| view.taps != shown.taps)) { self.keyboard_request = text_edit::next_keyboard_request(); }
        if let (Some(local), Some(shown), Some(sent)) = (&mut self.view, shown, self.sent)
            && next.acked_action_seq < sent
            && shown.reset_seq <= local.reset_seq
        {
            (local.caret_rect, local.vertical, local.taps, local.holds_letters) = (shown.caret_rect, shown.vertical, shown.taps, shown.holds_letters);
            return;
        }
        (self.view, self.sent) = (shown.cloned(), None);
    }

    pub(crate) fn send(&mut self, action: &TextAction, seq: u64) {
        let Some(view) = &mut self.view else { return };
        let open = view.composing || self.dropped_open_word;
        self.dropped_open_word = open && matches!(action, TextAction::Write { write } if is_empty_write(write));
        if matches!(action, TextAction::FinishMarked) && !view.composing {
            return;
        }
        self.sent = Some(seq);
        match action {
            TextAction::Write { write } => apply(view, write),
            TextAction::FinishMarked => {
                view.composing = false;
                view.reset_seq += 1;
            }
            TextAction::Paste { text } => apply(view, &TextWrite::text(text.clone())),
            TextAction::Cut => apply(view, &TextWrite::text("")),
            TextAction::SelectAll => (view.anchor, view.caret) = (0, view.words.len() as u32),
            TextAction::Look { look: TextLook::Bold(bold) } => view.bold = *bold,
            TextAction::Look { look: TextLook::Italic(italic) } => view.italic = *italic,
            TextAction::Done if view.holds_letters => view.holds_letters = false,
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
            KEYSYM_F2 if !modifiers.chorded() && !modifiers.shift && !self.view.as_ref().is_some_and(|v| v.composing) => Some(Action(TextAction::OpenReading)),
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

    pub(crate) fn holds_letters(&self) -> bool { self.view.as_ref().is_some_and(|view| view.holds_letters) }
    fn typed(&self) -> Option<&TextTypingView> { self.view.as_ref().filter(|view| view.keyboard) }

    pub(crate) fn keyboard_request(&self) -> Option<u64> { self.typed().map(|_| self.keyboard_request) }

    pub(crate) fn ime_state(&self) -> Option<ImeCursorState> {
        let view = self.typed()?;
        let [x, y, width, height] = view.caret_rect;
        Some(ImeCursorState {
            enabled: true,
            cursor_rect: Rect::new(x, y, width, height),
            surrounding_text: view.words.to_string(),
            cursor_byte: view.caret,
            anchor_byte: view.anchor,
            composing: view.composing,
            vertical: view.vertical,
            reset_seq: view.reset_seq,
            purpose: TextFieldKind::Multiline,
            keyboard_request: self.keyboard_request,
        })
    }
}

pub(crate) fn ime_write(ime: &ImeEvent, ime_reset: Option<u64>) -> TextWrite {
    TextWrite {
        delete_before: ime.delete_before,
        delete_after: ime.delete_after,
        commit: ime.commit.clone(),
        preedit: ime.preedit.clone(),
        preedit_cursor: ime.preedit_cursor.map(|(from, to)| [from, to].map(|at| at.max(0) as u32)),
        selection: ime.selection.map(|(anchor, focus)| [anchor, focus]),
        ime_reset,
    }
}

fn is_empty_write(write: &TextWrite) -> bool {
    write.commit.is_none()
        && write.preedit.as_deref().is_none_or(str::is_empty)
        && write.delete_before == 0
        && write.delete_after == 0
        && write.selection.is_none()
}

fn boundary(text: &str, at: usize) -> usize {
    (0..=at.min(text.len())).rev().find(|&at| text.is_char_boundary(at)).unwrap_or(0)
}

fn apply(view: &mut TextTypingView, write: &TextWrite) {
    if let Some([anchor, focus]) = write.selection {
        let [anchor, focus] = [anchor, focus].map(|at| boundary(&view.words, at as usize) as u32);
        (view.anchor, view.caret, view.composing) = (anchor, focus, false);
        return;
    }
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
            words: words.into(), anchor: caret, caret, caret_rect: [200., 300., 2., 24.], composing: false, vertical: false, reset_seq: 0, bold: false, italic: false, taps: 0, reading: None, holds_letters: false, keyboard: true,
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
                vertical: false,
                reset_seq: 0,
                bold: false,
                italic: false,
                taps: 0,
                reading: None,
                holds_letters: false,
                keyboard: true,
            }),
            sent: None,
            keyboard_request: 0,
            dropped_open_word: false,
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
        let committed = TextWrite { commit: Some("日本".into()), ..TextWrite::default() };
        assert_eq!(sent(host.ime_event(&ImeEvent { commit: Some("日本".into()), ..Default::default() }, 6)), [TextAction::Write { write: committed }]);
        assert_eq!(host.ime_state().surrounding_text, "abb\n日本");

        let paste = host.key_event(&press(0x76, "", ctrl), 7);
        assert!(paste.ops.iter().any(|op| matches!(op, crate::host::AppOutputOp::Effect(ctk::Effect::ReadClipboardText(_)))));
        assert_eq!(sent(host.paste_text(crate::a11y::DRAWING_CANVAS_NODE_ID, "two\nrows".into(), 8)), [TextAction::Paste { text: "two\nrows".into() }]);
        let undo = host.key_event(&press(0x7a, "", ctrl), 9);
        assert!(!undo.consumed && undo.ops.is_empty(), "the session's own shortcuts still work: {:?}", undo.ops);
        assert_eq!(sent(host.key_event(&press(KEYSYM_ESCAPE, "", plain), 10)), [TextAction::Done]);
        assert!(!host.ime_state().enabled);
    }

    #[test]
    fn reading_popover_routes_keys_ime_touch_pen_focus_phone_keyboard_delayed_paste_and_field_undo() {
        use ctk::text_edit::KEYSYM_F2;
        use layer_ui::{ContactPhase, ReadingFieldView};

        let mut session = test_session_with_preset(Platform::Gtk, [1400, 900], WorkspacePreset::Illustrator);
        let mut host = crate::WorkspaceHost::with_platform(Platform::Gtk);
        let mut shown = snap_from(&mut session, None, 0);
        typing(&mut shown, "東京 台灣", 0);
        host.update_snapshot(shown.clone(), 0);
        let _ = host.build_scene([1400., 900.], 1., Some(false), 1);

        let press = |keysym, utf8: &str, modifiers| KeyPress { keysym, utf8: utf8.into(), modifiers };
        let plain = ctk::KeyModifiers::default();
        let ctrl = ctk::KeyModifiers { ctrl: true, ..plain };
        let ctrl_shift = ctk::KeyModifiers { ctrl: true, shift: true, ..plain };
        let sent = |out: crate::host::UiEventOutcome| out.into_ui_actions().filter_map(|a| match a {
            UiAction::Text { action } => Some(action),
            _ => None,
        }).collect::<Vec<_>>();

        assert_eq!(sent(host.key_event(&press(KEYSYM_F2, "", plain), 2)), [TextAction::OpenReading], "F2 opens reading in typing");

        let make_reading = |base: &str, value: &str, rev: u64, anchor: [f32; 4], vertical: bool, can_prev: bool, can_next: bool| ReadingFieldView {
            base: base.into(),
            value: value.into(),
            base_highlight: None,
            input_highlight: None,
            error: None,
            invalid: false,
            example: Some("とう きょう".into()),
            can_prev,
            can_next,
            remove_count: usize::from(!value.is_empty()),
            anchor_rect: anchor,
            vertical,
            reading_on_right: true,
            field_revision: rev,
        };

        let mut r1 = shown.clone();
        Arc::make_mut(&mut r1).text_typing = Arc::new(Some(TextTypingView {
            words: "東京 台灣".into(), anchor: 0, caret: 6, caret_rect: [300., 300., 2., 24.],
            composing: false, vertical: false, reset_seq: 0, bold: false, italic: false, taps: 0, holds_letters: false, keyboard: true,
            reading: Some(make_reading("東京", "", 1, [300., 300., 80., 32.], false, false, true)),
        }));
        host.update_snapshot(r1.clone(), 10);
        let _ = host.build_scene([1400., 900.], 1., Some(false), 11);

        assert_eq!(host.focused_a11y_node(), Some(crate::a11y::reading_input_node_id()), "opening reading focuses its field immediately");
        assert_eq!(host.ime_state().purpose, TextFieldKind::Text);
        assert!(host.text_input_active());

        assert!(sent(host.ime_event(&ImeEvent { preedit: Some("とう".into()), preedit_cursor: Some((6, 6)), ..Default::default() }, 12)).is_empty(), "preedit does not emit SetReadingInput or Write");
        assert!(host.ime_state().composing);
        for ks in [0x20, KEYSYM_RETURN, KEYSYM_TAB, KEYSYM_ESCAPE] {
            let out = host.key_event(&press(ks, "", plain), 13);
            assert!(out.consumed && sent(out).is_empty(), "composing swallows {ks:#x} without submitting or writing base");
        }
        assert_eq!(
            sent(host.ime_event(&ImeEvent { commit: Some("とう きょう".into()), ..Default::default() }, 14)),
            [TextAction::SetReadingInput { text: "とう きょう".into() }],
            "commit updates reading input only and never submits or writes base"
        );
        assert!(!host.ime_state().composing);

        assert_eq!(sent(host.key_event(&press(0x7a, "", ctrl), 15)), [TextAction::ReadingUndo]);
        assert_eq!(sent(host.key_event(&press(0x7a, "", ctrl_shift), 16)), [TextAction::ReadingRedo]);

        let _ = host.key_event(&press(KEYSYM_DOWN, "", plain), 17);
        assert_eq!(host.focused_a11y_node(), Some(crate::a11y::reading_button_node_id(4)), "Down moves to first enabled button (Next)");
        let _ = host.key_event(&press(KEYSYM_RIGHT, "", plain), 18);
        assert_eq!(host.focused_a11y_node(), Some(crate::a11y::reading_button_node_id(5)), "Right moves to Done");
        assert_eq!(sent(host.key_event(&press(KEYSYM_RETURN, "", plain), 19)), [TextAction::AcceptReading]);
        let _ = host.key_event(&press(KEYSYM_UP, "", plain), 20);
        assert_eq!(host.focused_a11y_node(), Some(crate::a11y::reading_input_node_id()), "Up returns focus to input");

        let find_part = |host: &crate::WorkspaceHost, part_key: u64| -> Rect {
            *host.latest_layout().hits.iter_entries().find_map(|(r, _, owner, hit)| {
                (*owner == crate::hit::ComponentKey::Reading && hit.part_key == part_key).then_some(r)
            }).expect("reading part mounted")
        };
        let next_rect = find_part(&host, 4);
        let done_rect = find_part(&host, 5);
        let tap = |host: &mut crate::WorkspaceHost, pen: bool, rect: Rect, t: u64| {
            let pos = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
            let (d, u) = if pen {
                (host.pen_event_with_tool(1, ContactPhase::Down, pos, [1400., 900.], t),
                 host.pen_event_with_tool(1, ContactPhase::Up, pos, [1400., 900.], t + 1))
            } else {
                (host.touch_event(1, ContactPhase::Down, pos, [1400., 900.], t),
                 host.touch_event(1, ContactPhase::Up, pos, [1400., 900.], t + 1))
            };
            sent(d).into_iter().chain(sent(u)).collect::<Vec<_>>()
        };
        assert_eq!(tap(&mut host, true, next_rect, 21), [TextAction::ReadingNext]);
        assert_eq!(host.focused_a11y_node(), Some(crate::a11y::reading_input_node_id()), "Next keeps input focused");
        let done_pos = [done_rect.x + done_rect.width * 0.5, done_rect.y + done_rect.height * 0.5];
        let off_pos = [done_rect.max_x() + 200.0, done_rect.max_y() + 200.0];
        let slide_down = host.touch_event(1, ContactPhase::Down, done_pos, [1400., 900.], 23);
        let slide_move = host.touch_event(1, ContactPhase::Move, off_pos, [1400., 900.], 24);
        let slide_up = host.touch_event(1, ContactPhase::Up, off_pos, [1400., 900.], 24);
        assert!(
            sent(slide_down).is_empty() && sent(slide_move).is_empty() && sent(slide_up).is_empty(),
            "sliding off a reading button before lifting cancels the press"
        );
        assert!(!host.has_pointer_capture(), "lifting off a button releases capture");
        assert_eq!(tap(&mut host, false, done_rect, 25), [TextAction::AcceptReading]);

        assert!(host.set_window_active(false), "host blur never applies or cancels");
        assert!(host.text_input_active());
        assert!(host.set_window_active(true));
        assert_eq!(host.focused_a11y_node(), Some(crate::a11y::reading_input_node_id()), "return restores focus for same target");

        let paste_req = host.key_event(&press(0x76, "", ctrl), 30);
        assert!(paste_req.ops.iter().any(|op| matches!(op, crate::host::AppOutputOp::Effect(ctk::Effect::ReadClipboardText(n)) if *n == crate::a11y::reading_input_node_id())));
        let mut r2 = shown.clone();
        Arc::make_mut(&mut r2).text_typing = Arc::new(Some(TextTypingView {
            words: "東京 台灣".into(), anchor: 7, caret: 13, caret_rect: [420., 300., 2., 24.],
            composing: false, vertical: false, reset_seq: 0, bold: false, italic: false, taps: 0, holds_letters: false, keyboard: true,
            reading: Some(make_reading("台灣", "", 2, [420., 300., 32., 80.], true, true, false)),
        }));
        host.update_snapshot(r2.clone(), 31);
        let _ = host.build_scene([1400., 900.], 1., Some(false), 32);
        assert!(sent(host.paste_text(crate::a11y::reading_input_node_id(), "stale".into(), 33)).is_empty(), "delayed paste from previous target is ignored");
        let _ = host.key_event(&press(0x76, "", ctrl), 34);
        assert_eq!(
            sent(host.paste_text(crate::a11y::reading_input_node_id(), "ㄊㄞˊ ㄨㄢ".into(), 35)),
            [TextAction::SetReadingInput { text: "ㄊㄞˊ ㄨㄢ".into() }],
            "plain reading paste never replays stored base clip"
        );
        let vertical_card = find_part(&host, 1);
        assert!(vertical_card.max_x() <= 420.0, "vertical popover sits left of anchor when reading is on the right: {vertical_card:?}");

        let mut phone_host = crate::WorkspaceHost::with_platform(Platform::Android);
        let mut chrome = ctk::WindowChromeState::default();
        chrome.insets.keyboard.bottom = 300.0;
        phone_host.set_window_chrome(chrome);
        phone_host.update_snapshot(r2.clone(), 40);
        let _ = phone_host.build_scene([390., 844.], 1., Some(false), 41);
        let phone_card = find_part(&phone_host, 1);
        assert!(phone_card.max_y() <= 844.0 - 300.0, "phone popover docks above keyboard: {phone_card:?}");
        assert!(phone_host.latest_layout().hits.iter_entries().any(|(_, _, o, h)| *o == crate::hit::ComponentKey::Reading && h.part_key == 7), "phone popover exposes close cross");
        assert_eq!(sent(phone_host.handle_back_gesture(crate::BackGesture::Committed, 42)), [TextAction::CancelReading], "Back cancels open reading");
    }

    #[test]
    fn reading_popover_wraps_two_line_errors_and_fits_narrow_phone_in_german_and_russian() {
        use ctk::{ButtonCatalog, Interaction, SurfaceTone};
        use layer_ui::{Localizer, MessageId, ReadingFieldView, UiLanguage};
        use layer_ui_kit::{CapyButton, CapyTheme};

        let find_part = |host: &crate::WorkspaceHost, part_key: u64| -> Rect {
            *host.latest_layout().hits.iter_entries().find_map(|(r, _, owner, hit)| {
                (*owner == crate::hit::ComponentKey::Reading && hit.part_key == part_key).then_some(r)
            }).expect("reading part mounted")
        };

        let mut session = test_session_with_preset(Platform::Gtk, [1400, 900], WorkspacePreset::Illustrator);
        let mut host = crate::WorkspaceHost::with_platform(Platform::Gtk);
        let mut base_snap = snap_from(&mut session, None, 0);
        typing(&mut base_snap, "東京", 0);

        let build_card = |host: &mut crate::WorkspaceHost, snap: &Arc<UiSnapshot>, err: Option<&str>, rev: u64, t: u64| -> Rect {
            let mut s = snap.clone();
            Arc::make_mut(&mut s).text_typing = Arc::new(Some(TextTypingView {
                words: "東京".into(), anchor: 0, caret: 6, caret_rect: [300., 300., 2., 24.],
                composing: false, vertical: false, reset_seq: 0, bold: false, italic: false, taps: 0, holds_letters: false, keyboard: true,
                reading: Some(ReadingFieldView {
                    base: "東京".into(),
                    value: "とう きょ う".into(),
                    base_highlight: None,
                    input_highlight: Some((0, 1)),
                    error: err.map(Arc::from),
                    invalid: err.is_some(),
                    example: None,
                    can_prev: false,
                    can_next: false,
                    remove_count: 0,
                    anchor_rect: [300., 300., 80., 32.],
                    vertical: false,
                    reading_on_right: true,
                    field_revision: rev,
                }),
            }));
            host.update_snapshot(s, t);
            let _ = host.build_scene([1400., 900.], 1., Some(false), t + 1);
            find_part(host, 1)
        };
        let card_ok = build_card(&mut host, &base_snap, None, 1, 1);
        let card_1l = build_card(&mut host, &base_snap, Some("Short error."), 2, 10);
        let card_2l = build_card(
            &mut host,
            &base_snap,
            Some("This localized validation message is long enough to wrap cleanly onto a second line inside the card."),
            3,
            20,
        );
        assert!(card_1l.height > card_ok.height, "1-line error grows card: {card_1l:?} vs {card_ok:?}");
        assert!(card_2l.height > card_1l.height + 8.0, "2-line error grows card further: {card_2l:?} vs {card_1l:?}");

        for lang in [UiLanguage::German, UiLanguage::Russian] {
            let mut ps = test_session_with_preset(Platform::Android, [360, 800], WorkspacePreset::Illustrator);
            ps.set_localization(Localizer::shared(lang));
            let mut p_snap = snap_from(&mut ps, None, 0);
            Arc::make_mut(&mut p_snap).text_typing = Arc::new(Some(TextTypingView {
                words: "東京 今日".into(), anchor: 0, caret: 6, caret_rect: [120., 180., 2., 24.],
                composing: false, vertical: false, reset_seq: 0, bold: false, italic: false, taps: 0, holds_letters: false, keyboard: true,
                reading: Some(ReadingFieldView {
                    base: "東京".into(),
                    value: "とう きょう".into(),
                    base_highlight: None,
                    input_highlight: None,
                    error: None,
                    invalid: false,
                    example: None,
                    can_prev: true,
                    can_next: true,
                    remove_count: 2,
                    anchor_rect: [120., 180., 80., 32.],
                    vertical: false,
                    reading_on_right: true,
                    field_revision: 1,
                }),
            }));
            let mut phone_host = crate::WorkspaceHost::with_platform(Platform::Android);
            let mut chrome = ctk::WindowChromeState::default();
            chrome.insets.keyboard.bottom = 260.0;
            phone_host.set_window_chrome(chrome);
            phone_host.update_snapshot(p_snap.clone(), 1);
            let built = phone_host.build_scene([360., 800.], 1., Some(false), 2);
            assert!(
                built.scene.display_list.commands.iter().any(|c| matches!(
                    c,
                    ctk_scene::DrawCmd::Icon { icon, .. } if icon.as_str() == "window-close-symbolic"
                )),
                "{lang:?} phone close button paints window-close-symbolic icon"
            );
            assert!(
                !built.scene.display_list.commands.iter().any(|c| matches!(
                    c,
                    ctk_scene::DrawCmd::TextRun(run) if run.text.as_ref() == "×"
                )),
                "{lang:?} phone close button does not draw typed multiplication sign"
            );
            assert!(
                !phone_host.latest_layout().hits.iter_entries().any(|(_, _, o, _)| {
                    matches!(o, crate::hit::ComponentKey::Panel(crate::hit::PanelSlot::SettingsBar, _))
                }),
                "{lang:?} phone hides bottom typing bar while reading popover is docked"
            );
            let card = find_part(&phone_host, 1);
            assert!(card.x >= 0.0 && card.max_x() <= 360.0, "{lang:?} 360px card stays on screen: {card:?}");
            assert!(card.max_y() <= 800.0 - 260.0, "{lang:?} card stays above keyboard: {card:?}");

            let loc = &p_snap.settings.localization;
            let theme = CapyTheme::light_default();
            let btns = [
                (3u64, CapyButton::PanelAction, loc.text(MessageId::TEXT_READING_PREVIOUS)),
                (4, CapyButton::PanelAction, loc.text(MessageId::TEXT_READING_NEXT)),
                (5, CapyButton::Accent, loc.text(MessageId::COMMON_DONE)),
                (6, CapyButton::PanelAction, loc.text(MessageId::TEXT_READING_REMOVE_MANY)),
            ];
            let rects: Vec<Rect> = btns.iter().map(|(part, class, label)| {
                let r = find_part(&phone_host, *part);
                assert!(r.x >= card.x && r.max_x() <= card.max_x() + 0.5 && r.y >= card.y && r.max_y() <= card.max_y() + 0.5,
                    "{lang:?} button {label} inside card: {r:?} in {card:?}");
                let style = theme.button_style(*class, SurfaceTone::default(), Interaction::NONE);
                let text_w = ctk::with_shared_measurer(|m| m.measure(ctk_scene::TextMeasureRequest::new(label, style.text.into()))).width;
                assert!(r.width + 0.5 >= text_w + style.pad_x * 2.0,
                    "{lang:?} button {label:?} fits without truncation: width={} need={}", r.width, text_w + style.pad_x * 2.0);
                r
            }).collect();
            for i in 0..rects.len() {
                for j in (i + 1)..rects.len() {
                    assert!(rects[i].intersect(rects[j]).is_empty(), "{lang:?} buttons {i} and {j} must not overlap: {:?} vs {:?}", rects[i], rects[j]);
                }
            }
        }
    }

    #[test]
    fn platform_drop_and_window_blur_finish_the_open_canvas_word_and_request_ime_reset() {
        let mut session = test_session_with_preset(Platform::Gtk, [1400, 900], WorkspacePreset::Illustrator);
        let mut host = crate::WorkspaceHost::with_platform(Platform::Gtk);
        let mut shown = snap_from(&mut session, None, 0);
        typing(&mut shown, "ab", 2);
        host.update_snapshot(shown.clone(), 0);
        let _ = host.build_scene([1400., 900.], 1., Some(false), 1);

        let sent = |out: crate::host::UiEventOutcome| out.into_ui_actions().filter_map(|action| match action {
            UiAction::Text { action } => Some(action),
            _ => None,
        }).collect::<Vec<_>>();
        assert!(host.finish_canvas_text_word(1).is_none());
        let _ = host.ime_event(&ImeEvent { preedit: Some("かく".into()), preedit_cursor: Some((6, 6)), ..Default::default() }, 2);
        assert!(host.ime_state().composing);
        let ctrl = KeyModifiers { ctrl: true, ..KeyModifiers::default() };
        assert!(!host.control_takes_key(&KeyPress { keysym: u32::from(b'z'), utf8: String::new(), modifiers: ctrl }));
        assert!(!host.control_takes_key(&KeyPress { keysym: u32::from(b's'), utf8: String::new(), modifiers: ctrl }));
        assert!(host.control_takes_key(&KeyPress { keysym: u32::from(b'b'), utf8: "b".into(), modifiers: KeyModifiers::default() }));
        let dropped = host.ime_event(&ImeEvent { dropped: true, ..Default::default() }, 3);
        assert_eq!(sent(dropped), [TextAction::FinishMarked]);
        assert!(!host.ime_state().composing);
        assert_eq!(host.ime_state().reset_seq, 1);

        let _ = host.ime_event(&ImeEvent { preedit: Some("みる".into()), preedit_cursor: Some((6, 6)), ..Default::default() }, 4);
        assert!(host.ime_state().composing);
        let blur = host.finish_canvas_text_word(5).expect("blur finishes open word");
        assert_eq!(sent(blur), [TextAction::FinishMarked]);
        assert!(!host.ime_state().composing);
        assert_eq!(host.ime_state().reset_seq, 2);

        let _ = host.ime_event(&ImeEvent { preedit: Some("よむ".into()), preedit_cursor: Some((6, 6)), ..Default::default() }, 10_000_000);
        let _ = host.ime_event(&ImeEvent::default(), 15_000_000);
        let press_after_drop = host.finish_canvas_text_word(25_000_000).expect("recent empty drop lets the session recover the word once");
        assert_eq!(sent(press_after_drop), [TextAction::FinishMarked]);
        assert_eq!(host.ime_state().reset_seq, 2, "no-op FinishMarked leaves reset_seq to the session snapshot");
        assert!(host.finish_canvas_text_word(26_000_000).is_none());
        let late_commit = host.ime_event(&ImeEvent { commit: Some("かく".into()), reset_seq: Some(1), ..Default::default() }, 27_000_000);
        assert!(sent(late_commit).is_empty(), "a late commit after FinishMarked is not written again");
        let _ = host.key_event(&KeyPress { keysym: KEYSYM_ESCAPE, utf8: String::new(), modifiers: KeyModifiers::default() }, 30_000_000);
        assert!(host.finish_canvas_text_word(35_000_000).is_none());
    }

    #[test]
    fn a_word_finished_by_leaving_the_window_is_written_once_in_every_text() {
        let mut session = test_session_with_preset(Platform::Web, [1400, 900], WorkspacePreset::Illustrator);
        let closed = snap_from(&mut session, None, 0);
        let mut opened = closed.clone();
        typing(&mut opened, "", 0);
        let mut host = crate::WorkspaceHost::with_platform(Platform::Web);
        let writes = |out: crate::host::UiEventOutcome| out.into_ui_actions().filter_map(|action| match action {
            UiAction::Text { action: TextAction::Write { write } } => Some(write),
            _ => None,
        }).collect::<Vec<_>>();
        for text in 0..3 {
            host.update_snapshot(closed.clone(), 0);
            host.ime_state();
            host.update_snapshot(opened.clone(), 0);
            let _ = host.build_scene([1400., 900.], 1., Some(false), 1);
            let shell = Some(host.ime_state().reset_seq);
            let open = host.ime_event(&ImeEvent { preedit: Some("글".into()), preedit_cursor: Some((3, 3)), reset_seq: shell, ..Default::default() }, 2);
            assert_eq!(writes(open)[0].ime_reset, Some(0), "text {text}: a write carries the number its own text counts");
            assert!(host.finish_canvas_text_word(3).is_some());
            let late = host.ime_event(&ImeEvent { commit: Some("글".into()), reset_seq: shell, ..Default::default() }, 4);
            assert!(writes(late).is_empty(), "text {text}: the browser's own commit comes after the word is finished");
        }
    }

    #[test]
    fn reading_field_ime_rules_finish_reset_undo_and_place_candidate_list() {
        use layer_ui::{ContactPhase, ReadingFieldView};

        #[derive(Clone, Copy, Debug)]
        enum Trigger { ClickCanvas, PressNext, PressPrevious, PressDone, WindowBlur }

        let sent = |out: crate::host::UiEventOutcome| out.into_ui_actions().filter_map(|action| match action {
            UiAction::Text { action } => Some(action),
            _ => None,
        }).collect::<Vec<_>>();
        let find_part = |host: &crate::WorkspaceHost, part_key: u64| -> Rect {
            *host.latest_layout().hits.iter_entries().find_map(|(r, _, owner, hit)| {
                (*owner == crate::hit::ComponentKey::Reading && hit.part_key == part_key).then_some(r)
            }).expect("reading part mounted")
        };
        let open_reading = |base_snap: &Arc<UiSnapshot>, rev: u64, vertical: bool, anchor: [f32; 4]| {
            let mut snap = base_snap.clone();
            Arc::make_mut(&mut snap).text_typing = Arc::new(Some(TextTypingView {
                words: "東京 台灣".into(), anchor: 0, caret: 6, caret_rect: anchor,
                composing: false, vertical, reset_seq: 0, bold: false, italic: false, taps: 0, holds_letters: false, keyboard: true,
                reading: Some(ReadingFieldView {
                    base: if vertical { "台灣".into() } else { "東京".into() },
                    value: String::new().into(),
                    base_highlight: None,
                    input_highlight: None,
                    error: None,
                    invalid: false,
                    example: None,
                    can_prev: true,
                    can_next: true,
                    remove_count: 0,
                    anchor_rect: anchor,
                    vertical,
                    reading_on_right: true,
                    field_revision: rev,
                }),
            }));
            snap
        };

        let mut session = test_session_with_preset(Platform::Gtk, [1400, 900], WorkspacePreset::Illustrator);
        let mut base = snap_from(&mut session, None, 0);
        typing(&mut base, "東京 台灣", 6);

        let cases = [
            ("click canvas (Japanese)", Trigger::ClickCanvas, false, [300., 300., 80., 32.], "とう", None),
            ("press Next (Japanese)", Trigger::PressNext, false, [300., 300., 80., 32.], "とう", Some(TextAction::ReadingNext)),
            ("press Previous (Zhuyin)", Trigger::PressPrevious, true, [420., 300., 32., 80.], "ㄊㄞˊ", Some(TextAction::ReadingPrevious)),
            ("press Done (Zhuyin)", Trigger::PressDone, true, [420., 300., 32., 80.], "ㄊㄞˊ", Some(TextAction::AcceptReading)),
            ("window blur (Japanese)", Trigger::WindowBlur, false, [300., 300., 80., 32.], "きょう", None),
        ];

        for (name, trigger, vertical, anchor, open_word, follow_action) in cases {
            let mut host = crate::WorkspaceHost::with_platform(Platform::Gtk);
            host.update_snapshot(base.clone(), 0);
            let _ = host.build_scene([1400., 900.], 1., Some(false), 1);
            let _ = host.ime_event(&ImeEvent { preedit: Some("にほん".into()), preedit_cursor: Some((9, 9)), ..Default::default() }, 2);
            let canvas_seq = host.ime_state().reset_seq;

            let reading_snap = open_reading(&base, 1, vertical, anchor);
            host.update_snapshot(reading_snap, 10);
            let _ = host.build_scene([1400., 900.], 1., Some(false), 11);
            let reading_ime = host.ime_state();
            assert!(reading_ime.reset_seq > canvas_seq, "{name}: opening reading resets IME");
            assert!(!reading_ime.vertical, "{name}: reading field candidate list stays horizontal");

            let input_rect = find_part(&host, 2);
            let word_rect = Rect::new(anchor[0], anchor[1], anchor[2], anchor[3]);
            let stale_from_canvas = host.ime_event(
                &ImeEvent { commit: Some("にほん".into()), reset_seq: Some(canvas_seq), ..Default::default() },
                12,
            );
            assert!(sent(stale_from_canvas).is_empty(), "{name}: stale canvas commit cannot enter reading field");
            assert_eq!(host.ime_state().surrounding_text, "", "{name}: reading field stays clean after stale canvas event");

            let _ = host.ime_event(
                &ImeEvent { preedit: Some(open_word.into()), preedit_cursor: Some((open_word.len() as i32, open_word.len() as i32)), reset_seq: Some(reading_ime.reset_seq), ..Default::default() },
                13,
            );
            let composing_ime = host.ime_state();
            assert!(composing_ime.composing, "{name}: reading field composing");
            assert!(
                composing_ime.cursor_rect.x >= input_rect.x - 1.0
                    && composing_ime.cursor_rect.max_x() <= input_rect.max_x() + 1.0
                    && composing_ime.cursor_rect.y >= input_rect.y - 1.0
                    && composing_ime.cursor_rect.max_y() <= input_rect.max_y() + 1.0,
                "{name}: candidate list stands at reading field {:?}, got {:?}",
                input_rect,
                composing_ime.cursor_rect,
            );
            assert!(composing_ime.cursor_rect.intersect(word_rect).is_empty(), "{name}: candidate list does not stand at canvas word");

            let before_trigger_seq = composing_ime.reset_seq;
            let actions = match trigger {
                Trigger::ClickCanvas => {
                    let out = host.focus_canvas(20);
                    assert!(out.ime_changed, "{name}: canvas click marks IME changed");
                    sent(out)
                }
                Trigger::PressNext | Trigger::PressPrevious | Trigger::PressDone => {
                    let part = match trigger {
                        Trigger::PressPrevious => 3,
                        Trigger::PressNext => 4,
                        Trigger::PressDone => 5,
                        _ => unreachable!(),
                    };
                    let rect = find_part(&host, part);
                    let pos = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
                    let d = host.touch_event(1, ContactPhase::Down, pos, [1400., 900.], 20);
                    let u = host.touch_event(1, ContactPhase::Up, pos, [1400., 900.], 21);
                    sent(d).into_iter().chain(sent(u)).collect()
                }
                Trigger::WindowBlur => {
                    let out = host.finish_canvas_text_word(20).expect("window blur finishes open reading word");
                    assert!(out.ime_changed, "{name}: window blur marks IME changed");
                    assert!(host.set_window_active(false), "{name}: window blur keeps reading open");
                    assert!(host.text_input_active(), "{name}: reading field stays open across window blur");
                    sent(out)
                }
            };
            let mut expected = vec![TextAction::SetReadingInput { text: open_word.into() }];
            if let Some(action) = follow_action { expected.push(action); }
            assert_eq!(actions, expected, "{name}: open word finishes before follow-up action");
            let after_ime = host.ime_state();
            assert!(!after_ime.composing, "{name}: composing ends");
            assert!(after_ime.reset_seq > before_trigger_seq, "{name}: IME resets after finishing open word");
        }

        for primary in [PrimaryModifier::Control, PrimaryModifier::Command] {
            let mut host = crate::WorkspaceHost::with_platform(if primary == PrimaryModifier::Command { Platform::Mac } else { Platform::Gtk });
            host.update_snapshot(base.clone(), 0);
            let _ = host.build_scene([1400., 900.], 1., Some(false), 1);
            host.update_snapshot(open_reading(&base, 1, false, [300., 300., 80., 32.]), 2);
            let _ = host.build_scene([1400., 900.], 1., Some(false), 3);
            let open_seq = host.ime_state().reset_seq;

            assert_eq!(
                sent(host.ime_event(&ImeEvent { commit: Some("とう ".into()), reset_seq: Some(open_seq), ..Default::default() }, 4)),
                [TextAction::SetReadingInput { text: "とう ".into() }],
            );
            let _ = host.ime_event(&ImeEvent { preedit: Some("きょう".into()), preedit_cursor: Some((9, 9)), reset_seq: Some(open_seq), ..Default::default() }, 5);
            assert!(host.ime_state().composing);

            let undo = KeyPress { keysym: 0x7a, utf8: String::new(), modifiers: KeyModifiers::press_primary(primary) };
            let first = host.key_event(&undo, 6);
            assert!(first.consumed && sent(first).is_empty(), "{primary:?}: Undo while composing drops only the open word");
            let after_undo = host.ime_state();
            assert!(!after_undo.composing && after_undo.surrounding_text == "とう ", "{primary:?}: committed reading stays");
            assert!(after_undo.reset_seq > open_seq, "{primary:?}: Undo while composing resets IME");
            assert!(sent(host.ime_event(&ImeEvent { commit: Some("きょう".into()), reset_seq: Some(open_seq), ..Default::default() }, 7)).is_empty());

            let second = host.key_event(&undo, 8);
            assert_eq!(sent(second), [TextAction::ReadingUndo], "{primary:?}: second Undo steps reading history");

            let _ = host.ime_event(&ImeEvent { preedit: Some("えき".into()), preedit_cursor: Some((6, 6)), reset_seq: Some(after_undo.reset_seq), ..Default::default() }, 9);
            host.update_snapshot(base.clone(), 10);
            let _ = host.build_scene([1400., 900.], 1., Some(false), 11);
            let closed_seq = host.ime_state().reset_seq;
            assert!(closed_seq > after_undo.reset_seq, "{primary:?}: closing reading resets IME");
            assert!(
                sent(host.ime_event(&ImeEvent { commit: Some("えき".into()), reset_seq: Some(after_undo.reset_seq), ..Default::default() }, 12)).is_empty(),
                "{primary:?}: stale reading commit cannot enter canvas text",
            );
            assert_eq!(
                sent(host.ime_event(&ImeEvent { commit: Some("語".into()), reset_seq: Some(closed_seq), ..Default::default() }, 13)),
                [TextAction::Write { write: TextWrite { commit: Some("語".into()), ime_reset: Some(0), ..TextWrite::default() } }],
                "{primary:?}: fresh canvas input works after reading closes",
            );
        }
    }

    #[test]
    fn holds_letters_keeps_typing_open_on_done_and_hidden_keyboard_still_accepts_hardware_keys() {
        let mut session = test_session_with_preset(Platform::Android, [900, 700], WorkspacePreset::Illustrator);
        let mut host = crate::WorkspaceHost::with_platform(Platform::Android);
        let mut shown = snap_from(&mut session, None, 0);
        Arc::make_mut(&mut shown).text_typing = Arc::new(Some(TextTypingView {
            words: "KRA".into(),
            anchor: 1,
            caret: 2,
            caret_rect: [200., 300., 2., 24.],
            composing: false,
            vertical: false,
            reset_seq: 0,
            bold: false,
            italic: false,
            taps: 1,
            reading: None,
            holds_letters: true,
            keyboard: false,
        }));
        host.update_snapshot(shown, 0);
        let _ = host.build_scene([900., 700.], 1., Some(false), 1);

        assert!(!host.ime_state().enabled, "hidden on-screen keyboard disables IME");
        assert!(host.ime_keyboard_request().is_none(), "no soft keyboard request while hidden");

        let esc = KeyPress { keysym: KEYSYM_ESCAPE, utf8: String::new(), modifiers: KeyModifiers::default() };
        let release: Vec<_> = host.key_event(&esc, 2).into_ui_actions().collect();
        assert_eq!(release, [UiAction::Text { action: TextAction::Done }], "first Escape takes back letters");

        let typed: Vec<_> = host.key_event(&KeyPress { keysym: u32::from(b'u'), utf8: "u".into(), modifiers: KeyModifiers::default() }, 3).into_ui_actions().collect();
        assert_eq!(typed, [UiAction::Text { action: TextAction::Write { write: TextWrite::text("u") } }], "hardware key still arrives while typing stays open and soft keyboard is hidden");

        let finish: Vec<_> = host.key_event(&esc, 4).into_ui_actions().collect();
        assert_eq!(finish, [UiAction::Text { action: TextAction::Done }], "second Escape ends typing");
    }
}

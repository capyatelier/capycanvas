use std::collections::HashSet;
use std::ops::Range;

use ctk::{ImeCursorState, ImeEvent};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImeEdit {
    Preedit { text: String, cursor: Option<Range<usize>> },
    Commit(String),
    DeleteSurrounding { before: usize, after: usize },
    ComposeAgain(Range<usize>),
    EndComposition,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyboardRequest {
    Show,
    Hide,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImeSync {
    pub keyboard: Option<KeyboardRequest>,
    pub reset: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ComposedKeys {
    owned: HashSet<u32>,
}

impl ComposedKeys {
    pub fn own(&mut self, code: u32) {
        self.owned.insert(code);
    }

    pub fn release_reaches_app(&mut self, code: u32) -> bool {
        !self.owned.remove(&code)
    }
}

#[derive(Clone, Debug, Default)]
pub struct ImeComposer {
    state: ImeCursorState,
    preedit: String,
    preedit_cursor: Option<Range<usize>>,
    composed_again: Option<Range<usize>>,
}

impl ImeComposer {
    pub fn state(&self) -> &ImeCursorState { &self.state }
    pub fn enabled(&self) -> bool { self.state.enabled }
    pub fn preedit(&self) -> &str { &self.preedit }

    pub fn set_state(&mut self, state: ImeCursorState) -> ImeSync {
        let keyboard = match (self.state.enabled, state.enabled) {
            (true, false) => Some(KeyboardRequest::Hide),
            (shown, true) if !shown || self.state.keyboard_request != state.keyboard_request => Some(KeyboardRequest::Show),
            _ => None,
        };
        let reset = state.reset_seq != self.state.reset_seq;
        if !state.enabled || reset {
            self.clear_preedit();
            self.composed_again = None;
        }
        let document = |state: &ImeCursorState| (state.enabled, state.cursor_byte, state.anchor_byte);
        if document(&self.state) != document(&state) || self.state.surrounding_text != state.surrounding_text {
            self.composed_again = None;
        }
        self.state = state;
        ImeSync { keyboard, reset }
    }

    pub fn edit(&mut self, edit: ImeEdit) -> Option<ImeEvent> {
        let event = match edit {
            ImeEdit::Preedit { text, cursor } => {
                let cursor = cursor.map(|range| utf16_to_byte(&text, range.start)..utf16_to_byte(&text, range.end));
                self.over_composed_again(preedit_event(text, cursor))
            }
            ImeEdit::Commit(text) => self.over_composed_again(ImeEvent { commit: Some(text), ..ImeEvent::default() }),
            ImeEdit::DeleteSurrounding { before, after } => {
                let (start, end) = self.selection();
                let text = &self.state.surrounding_text;
                let before = utf16_suffix_bytes(&text[..start], before);
                let after = utf16_to_byte(&text[end..], after);
                ImeEvent {
                    delete_before: before as u32,
                    delete_after: after as u32,
                    ..self.kept_preedit()
                }
            }
            ImeEdit::ComposeAgain(range) => {
                let text = &self.state.surrounding_text;
                let range = utf16_to_byte(text, range.start.min(range.end))..utf16_to_byte(text, range.end.max(range.start));
                let (start, end) = self.selection();
                self.composed_again = Some(range).filter(|range| self.preedit.is_empty() && !range.is_empty() && range.start <= start && end <= range.end);
                return None;
            }
            ImeEdit::EndComposition if self.preedit.is_empty() => {
                self.composed_again = None;
                return None;
            }
            ImeEdit::EndComposition => ImeEvent { commit: Some(self.preedit.clone()), ..ImeEvent::default() },
        };
        self.apply(&event);
        Some(event)
    }

    pub fn same_document(&self, other: &Self) -> bool {
        self.state.surrounding_text == other.state.surrounding_text
            && self.selection() == other.selection()
            && self.preedit == other.preedit
            && self.state.purpose == other.state.purpose
    }

    pub fn document_utf16_len(&self) -> usize {
        utf16_len(&self.state.surrounding_text) + utf16_len(&self.preedit)
    }

    pub fn selected_range_utf16(&self) -> Range<usize> {
        let (start, end) = self.selection();
        let text = &self.state.surrounding_text;
        match (&self.preedit_cursor, self.preedit.is_empty()) {
            (Some(cursor), false) => {
                let base = utf16_len(&text[..start]);
                base + utf16_len(&self.preedit[..cursor.start])..base + utf16_len(&self.preedit[..cursor.end])
            }
            _ => utf16_len(&text[..start])..utf16_len(&text[..end]),
        }
    }

    pub fn marked_range_utf16(&self) -> Option<Range<usize>> {
        let at = |byte| utf16_len(&self.state.surrounding_text[..byte]);
        if self.preedit.is_empty() {
            return self.composed_again.as_ref().map(|range| at(range.start)..at(range.end));
        }
        let start = at(self.selection().0);
        Some(start..start + utf16_len(&self.preedit))
    }

    pub fn document_text(&self, range: Range<usize>) -> String {
        let (start, _) = self.selection();
        let text = &self.state.surrounding_text;
        let document = [&text[..start], self.preedit.as_str(), &text[start..]].concat();
        let start = utf16_to_byte(&document, range.start);
        let end = utf16_to_byte(&document, range.end.max(range.start));
        document[start..end].to_owned()
    }

    fn kept_preedit(&self) -> ImeEvent {
        preedit_event(self.preedit.clone(), self.preedit_cursor.clone())
    }

    fn over_composed_again(&self, event: ImeEvent) -> ImeEvent {
        let Some(range) = &self.composed_again else { return event };
        let (start, end) = self.selection();
        ImeEvent { delete_before: (start - range.start) as u32, delete_after: (range.end - end) as u32, ..event }
    }

    fn selection(&self) -> (usize, usize) {
        let text = &self.state.surrounding_text;
        let at = |byte: u32| floor_boundary(text, byte as usize);
        let (cursor, anchor) = (at(self.state.cursor_byte), at(self.state.anchor_byte));
        (cursor.min(anchor), cursor.max(anchor))
    }

    fn clear_preedit(&mut self) {
        self.preedit.clear();
        self.preedit_cursor = None;
    }

    fn apply(&mut self, event: &ImeEvent) {
        self.clear_preedit();
        self.composed_again = None;
        let (start, end) = self.selection();
        let text = &mut self.state.surrounding_text;
        let after = floor_boundary(text, end + event.delete_after as usize);
        let before = floor_boundary(text, start.saturating_sub(event.delete_before as usize));
        text.replace_range(end..after, "");
        text.replace_range(before..start, "");
        let mut caret = before..before + (end - start);
        if let Some(commit) = &event.commit {
            text.replace_range(caret.clone(), commit);
            caret = caret.start + commit.len()..caret.start + commit.len();
        }
        if let Some(preedit) = event.preedit.as_ref().filter(|preedit| !preedit.is_empty()) {
            text.replace_range(caret.clone(), "");
            caret = caret.start..caret.start;
            self.preedit = preedit.clone();
            self.preedit_cursor = event.preedit_cursor.map(|(start, end)| start as usize..end as usize);
        }
        self.state.anchor_byte = caret.start as u32;
        self.state.cursor_byte = caret.end as u32;
    }
}

fn preedit_event(text: String, cursor: Option<Range<usize>>) -> ImeEvent {
    if text.is_empty() {
        return ImeEvent::default();
    }
    let cursor = cursor.unwrap_or(text.len()..text.len());
    ImeEvent { preedit_cursor: Some((cursor.start as i32, cursor.end as i32)), preedit: Some(text), ..ImeEvent::default() }
}

pub fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

pub fn utf16_to_byte(text: &str, units: usize) -> usize {
    let mut seen = 0;
    for (byte, ch) in text.char_indices() {
        if seen >= units {
            return byte;
        }
        seen += ch.len_utf16();
    }
    text.len()
}

fn utf16_suffix_bytes(text: &str, units: usize) -> usize {
    let mut seen = 0;
    text.chars().rev().take_while(|ch| {
        let take = seen < units;
        seen += ch.len_utf16();
        take
    }).map(char::len_utf8).sum()
}

fn floor_boundary(text: &str, byte: usize) -> usize {
    let mut byte = byte.min(text.len());
    while !text.is_char_boundary(byte) {
        byte -= 1;
    }
    byte
}

#[cfg(test)]
mod tests {
    use super::*;
    use ctk::{Component, Components, DefaultClass, DefaultTheme, Interaction, PaintCtx, SceneAssembly, TextField, TextFieldKind, TextFieldView};
    use ctk_scene::{DrawCmd, Rect, TransformTree};

    struct MountedField<'a>(&'a TextField, Rect);
    impl Component for MountedField<'_> {
        type Key = u8;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        type Target = ();
        type Msg = ();
        fn key(&self) -> u8 { 0 }

        fn build(&mut self, _: &mut ctk::BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, (), u8>) {
            TextFieldView { class: DefaultClass, field: self.0, rect: self.1, state: Interaction::FOCUSED, placeholder: None, invalid: false }
                .paint(out, &DefaultTheme::dark());
        }
    }

    fn focused(text: &str, cursor: usize) -> ImeCursorState {
        ImeCursorState {
            enabled: true,
            cursor_rect: Rect::new(10.0, 20.0, 2.0, 18.0),
            surrounding_text: text.into(),
            cursor_byte: cursor as u32,
            anchor_byte: cursor as u32,
            ..ImeCursorState::default()
        }
    }

    #[test]
    fn ime_model_turns_utf16_edits_into_byte_transactions() {
        let mut composer = ImeComposer::default();
        assert_eq!(composer.set_state(focused("日本x", 6)), ImeSync { keyboard: Some(KeyboardRequest::Show), reset: false });
        let preedit = composer.edit(ImeEdit::Preedit { text: "😀か".into(), cursor: Some(2..2) }).unwrap();
        assert_eq!((preedit.preedit.as_deref(), preedit.preedit_cursor), (Some("😀か"), Some((4, 4))));
        assert_eq!(composer.marked_range_utf16(), Some(2..5));
        assert_eq!(composer.selected_range_utf16(), 4..4);
        assert_eq!(composer.document_text(0..5), "日本😀か");
        let delete = composer.edit(ImeEdit::DeleteSurrounding { before: 1, after: 1 }).unwrap();
        assert_eq!((delete.delete_before, delete.delete_after, delete.preedit.as_deref()), (3, 1, Some("😀か")));
        assert_eq!(composer.state().surrounding_text, "日");
        let end = composer.edit(ImeEdit::EndComposition).unwrap();
        assert_eq!((end.commit.as_deref(), end.preedit), (Some("😀か"), None));
        assert_eq!(composer.edit(ImeEdit::EndComposition), None);
        assert_eq!(composer.state().surrounding_text, "日😀か");
        assert_eq!(composer.selected_range_utf16(), 4..4);
        let cleared = composer.edit(ImeEdit::Preedit { text: String::new(), cursor: None }).unwrap();
        assert_eq!(cleared, ImeEvent::default());
        assert_eq!(composer.set_state(ImeCursorState::default()), ImeSync { keyboard: Some(KeyboardRequest::Hide), reset: false });

        composer.set_state(focused("ab", 2));
        composer.edit(ImeEdit::Preedit { text: "か".into(), cursor: None });
        assert_eq!(composer.preedit(), "か");
        let synced = composer.set_state(ImeCursorState { reset_seq: 1, ..focused("abか", 5) });
        assert_eq!(synced, ImeSync { keyboard: None, reset: true });
        assert_eq!(composer.preedit(), "");
        assert_eq!(composer.marked_range_utf16(), None);
    }

    #[test]
    fn the_keyboard_shows_for_a_new_field_and_for_each_new_request_and_hides_with_the_last_field() {
        let mut composer = ImeComposer::default();
        let field = |request, cursor| ImeCursorState { keyboard_request: request, ..focused("née", cursor) };
        for (state, request, why) in [
            (field(1, 4), Some(KeyboardRequest::Show), "a field opens"),
            (field(1, 0), None, "the caret moves"),
            (field(2, 0), Some(KeyboardRequest::Show), "the open field is tapped"),
            (field(2, 0), None, "nothing changes"),
            (field(3, 0), Some(KeyboardRequest::Show), "another field takes over"),
            (ImeCursorState::default(), Some(KeyboardRequest::Hide), "the field closes"),
            (field(3, 0), Some(KeyboardRequest::Show), "the field comes back"),
        ] {
            assert_eq!(composer.set_state(state).keyboard, request, "{why}");
        }
    }

    #[test]
    fn a_written_word_can_be_composed_again() {
        let mut composer = ImeComposer::default();
        composer.set_state(focused("né à", 3));
        assert_eq!(composer.edit(ImeEdit::ComposeAgain(0..2)), None);
        composer.set_state(ImeCursorState { cursor_rect: Rect::new(0.0, 0.0, 2.0, 18.0), ..focused("né à", 3) });
        assert_eq!(composer.marked_range_utf16(), Some(0..2));
        let changed = composer.edit(ImeEdit::Preedit { text: "nés".into(), cursor: None }).unwrap();
        assert_eq!((changed.delete_before, changed.delete_after, changed.preedit.as_deref()), (3, 0, Some("nés")));
        assert_eq!((composer.document_text(0..5), composer.marked_range_utf16()), ("nés à".into(), Some(0..3)));
        composer.edit(ImeEdit::EndComposition);

        composer.set_state(focused("né à", 1));
        composer.edit(ImeEdit::ComposeAgain(0..2));
        let picked = composer.edit(ImeEdit::Commit("nez".into())).unwrap();
        assert_eq!((picked.delete_before, picked.delete_after, composer.state().surrounding_text.as_str()), (1, 2, "nez à"));

        for leave in [ImeEdit::EndComposition, ImeEdit::DeleteSurrounding { before: 0, after: 0 }, ImeEdit::ComposeAgain(3..4)] {
            composer.set_state(focused("né à", 3));
            composer.edit(ImeEdit::ComposeAgain(0..2));
            composer.edit(leave);
            assert_eq!(composer.marked_range_utf16(), None);
        }
        composer.edit(ImeEdit::ComposeAgain(0..2));
        composer.set_state(focused("né à", 5));
        assert_eq!(composer.marked_range_utf16(), None);
    }

    #[test]
    fn ime_model_text_field_shows_preedit_then_commits_and_deletes_surrounding() {
        let rect = Rect::new(4.0, 6.0, 160.0, 30.0);
        let mut field = TextField::new(TextFieldKind::Text);
        field.open("ab", 13.0, 1.0);
        field.move_to_end();
        let mut composer = ImeComposer::default();
        composer.set_state(field.ime_state().unwrap());
        let underlines = |field: &TextField| {
            let mut mounted = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            mounted.push(MountedField(field, rect));
            let mut assembly = SceneAssembly::new(TransformTree::new(), [200.0, 60.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
            mounted.build_scene(&(), [200.0, 60.0], 1.0, &mut assembly.splice_target());
            assembly.list.commands.iter().filter(|command| matches!(command,
                DrawCmd::QuadSdf { rect: quad, .. } if quad.y == rect.max_y() - 3.0 && quad.width > 1.0)).count()
        };
        let feed = |field: &mut TextField, composer: &mut ImeComposer, edit| {
            let _ = field.ime(&composer.edit(edit).unwrap());
            composer.set_state(field.ime_state().unwrap());
        };
        feed(&mut field, &mut composer, ImeEdit::Preedit { text: "にほ".into(), cursor: None });
        assert_eq!((field.value(), field.text(), underlines(&field)), ("ab".into(), "abにほ", 1));
        feed(&mut field, &mut composer, ImeEdit::Commit("日本".into()));
        assert_eq!((field.value(), underlines(&field)), ("ab日本".into(), 0));
        feed(&mut field, &mut composer, ImeEdit::DeleteSurrounding { before: 1, after: 0 });
        assert_eq!(field.value(), "ab日");
        feed(&mut field, &mut composer, ImeEdit::Preedit { text: "ご".into(), cursor: None });
        feed(&mut field, &mut composer, ImeEdit::EndComposition);
        assert_eq!((field.value(), field.is_composing()), ("ab日ご".into(), false));
        let left = ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_LEFT, utf8: String::new(), modifiers: ctk::KeyModifiers::default() };
        let _ = field.key(&left);
        let _ = field.key(&left);
        composer.set_state(field.ime_state().unwrap());
        feed(&mut field, &mut composer, ImeEdit::Preedit { text: "x".into(), cursor: None });
        let caret = field.ime_state().unwrap().cursor_byte;
        assert_eq!((field.text(), caret), ("abx日ご", 2));
        assert_eq!((composer.marked_range_utf16(), composer.document_text(0..5)), (Some(2..3), "abx日ご".into()));
        let _ = field.ime(&ImeEvent { dropped: true, ..ImeEvent::default() });
        assert_eq!((field.value(), field.is_composing()), ("abx日ご".into(), false));
    }

    #[test]
    fn t14_number_and_search_fields_report_their_input_purpose() {
        for kind in [TextFieldKind::Text, TextFieldKind::Search, TextFieldKind::Number] {
            let mut field = TextField::new(kind);
            field.open("1", 13.0, 1.0);
            assert_eq!(field.ime_state().unwrap().purpose, kind);
        }
        let mut number = ctk::NumberFieldState::default();
        number.begin_edit(2.0, Rect::new(0.0, 0.0, 60.0, 20.0), 13.0, 1.0, &ctk::LinearNumberPolicy::new(0.0, 10.0, 1.0, 0));
        assert_eq!(number.ime_state().unwrap().purpose, TextFieldKind::Number);
    }

    #[test]
    fn ime_reading_field_composition_reconversion_and_surrounding_delete() {
        let mut field = TextField::new(TextFieldKind::Text);
        field.open("とう きょう", 13.0, 1.0);
        field.move_to_end();
        let mut composer = ImeComposer::default();
        composer.set_state(field.ime_state().unwrap());

        let pre = composer.edit(ImeEdit::Preedit { text: "えき".into(), cursor: Some(2..2) }).unwrap();
        let upd = field.ime(&pre);
        assert!(field.is_composing());
        assert!(upd.ops.iter().all(|op| !matches!(op, ctk::UpdateOp::Intent(ctk::TextFieldEvent::Edited(_)))), "preedit does not report Edited for TextFieldKind::Text");
        composer.set_state(field.ime_state().unwrap());

        let commit = composer.edit(ImeEdit::EndComposition).unwrap();
        let upd = field.ime(&commit);
        assert!(!field.is_composing());
        assert!(upd.ops.iter().any(|op| matches!(op, ctk::UpdateOp::Intent(ctk::TextFieldEvent::Edited(t)) if t == "とう きょうえき")));
        composer.set_state(field.ime_state().unwrap());

        let del = composer.edit(ImeEdit::DeleteSurrounding { before: 2, after: 0 }).unwrap();
        let _ = field.ime(&del);
        assert_eq!(field.value(), "とう きょう");
        composer.set_state(field.ime_state().unwrap());

        assert_eq!(composer.edit(ImeEdit::ComposeAgain(3..6)), None);
        let repl = composer.edit(ImeEdit::Commit("みやこ".into())).unwrap();
        let _ = field.ime(&repl);
        assert_eq!(field.value(), "とう みやこ");
    }

    #[test]
    fn geometry_only_state_updates_cursor_rect_and_vertical_without_clearing_preedit() {
        let mut composer = ImeComposer::default();
        let base = ImeCursorState {
            enabled: true,
            cursor_rect: Rect::new(100.0, 200.0, 2.0, 24.0),
            ..ImeCursorState::default()
        };
        composer.set_state(base.clone());
        let _ = composer.edit(ImeEdit::Preedit { text: "日本語".into(), cursor: Some(0..3) });
        let laid_out = ImeCursorState {
            cursor_rect: Rect::new(100.0, 200.0, 24.0, 72.0),
            composing: true,
            vertical: true,
            ..base
        };
        let sync = composer.set_state(laid_out.clone());
        assert_eq!(sync, ImeSync::default());
        assert_eq!(composer.state().cursor_rect, laid_out.cursor_rect);
        assert!(composer.state().vertical);
        assert_eq!(composer.marked_range_utf16(), Some(0..3));
    }
}

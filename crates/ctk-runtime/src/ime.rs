use std::collections::{HashSet, VecDeque};
use std::ops::Range;

use ctk::{ImeCursorState, ImeEvent};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImeEdit {
    Preedit { text: String, cursor: Option<Range<usize>> },
    SelectPreedit(Range<usize>),
    Commit(String),
    DeleteSurrounding { before: usize, after: usize },
    ComposeAgain(Range<usize>),
    Select(Range<usize>),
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
    pub changed: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct DocEcho {
    text: String,
    selection: (usize, usize),
    composing: bool,
}

impl DocEcho {
    fn of(state: &ImeCursorState, composing: bool) -> Self {
        let at = |byte: u32| floor_boundary(&state.surrounding_text, byte as usize);
        let (cursor, anchor) = (at(state.cursor_byte), at(state.anchor_byte));
        Self { text: state.surrounding_text.clone(), selection: (cursor.min(anchor), cursor.max(anchor)), composing }
    }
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
    preedit_selection: Option<Range<usize>>,
    composed_again: Option<Range<usize>>,
    settled: DocEcho,
    pending: VecDeque<DocEcho>,
}

const MAX_PENDING_ECHOES: usize = 64;

impl ImeComposer {
    pub fn state(&self) -> &ImeCursorState { &self.state }
    pub fn enabled(&self) -> bool { self.state.enabled }
    pub fn preedit(&self) -> &str { &self.preedit }

    pub fn prev_char_utf16_len(&self) -> usize {
        let (start, _) = self.selection();
        self.state.surrounding_text[..start].chars().next_back().map_or(0, char::len_utf16)
    }

    pub fn inspect_state(&self, state: &ImeCursorState) -> ImeSync {
        let keyboard = match (self.state.enabled, state.enabled) {
            (true, false) => Some(KeyboardRequest::Hide),
            (shown, true) if !shown || self.state.keyboard_request != state.keyboard_request => Some(KeyboardRequest::Show),
            _ => None,
        };
        let reset = state.reset_seq != self.state.reset_seq;
        if self.state.enabled != state.enabled || reset {
            return ImeSync { keyboard, reset, changed: true };
        }
        if !state.enabled {
            return ImeSync::default();
        }
        let incoming = DocEcho::of(state, state.composing);
        let changed = if !self.pending.is_empty() {
            incoming != self.settled && !self.pending.iter().any(|echo| echo == &incoming)
        } else {
            incoming != DocEcho::of(&self.state, !self.preedit.is_empty())
        };
        ImeSync { keyboard, reset: false, changed }
    }

    pub fn set_state(&mut self, state: ImeCursorState) -> ImeSync {
        let sync = self.inspect_state(&state);
        if self.state.enabled != state.enabled || sync.reset || !state.enabled {
            if !state.enabled || sync.reset {
                self.clear_preedit();
                self.composed_again = None;
            }
            self.pending.clear();
            self.settled = DocEcho::of(&state, state.composing);
            self.state = state;
            return sync;
        }
        let incoming = DocEcho::of(&state, state.composing);
        if !sync.changed {
            if let Some(index) = self.pending.iter().position(|echo| echo == &incoming)
                && (incoming != self.settled || index == 0)
            {
                for _ in 0..=index {
                    if let Some(popped) = self.pending.pop_front() {
                        self.settled = popped;
                    }
                }
            }
            self.state.cursor_rect = state.cursor_rect;
            self.state.vertical = state.vertical;
            self.state.purpose = state.purpose;
            self.state.keyboard_request = state.keyboard_request;
            return sync;
        }
        self.pending.clear();
        self.composed_again = None;
        if !state.composing {
            self.clear_preedit();
        }
        self.settled = incoming;
        self.state = state;
        sync
    }

    pub fn edit(&mut self, edit: ImeEdit) -> Option<ImeEvent> {
        let mut event = match edit {
            ImeEdit::Preedit { text, cursor } => {
                let cursor = cursor.map(|range| utf16_to_byte(&text, range.start)..utf16_to_byte(&text, range.end));
                self.over_composed_again(preedit_event(text, cursor))
            }
            ImeEdit::SelectPreedit(range) => {
                let at = |offset| utf16_to_byte(&self.preedit, offset);
                self.preedit_selection = Some(at(range.start)..at(range.end));
                return None;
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
            ImeEdit::Select(range) => {
                if !self.preedit.is_empty() {
                    return None;
                }
                let text = &self.state.surrounding_text;
                let start = utf16_to_byte(text, range.start.min(range.end));
                let end = utf16_to_byte(text, range.end.max(range.start));
                if self.selection() == (start, end) {
                    return None;
                }
                ImeEvent { selection: Some((start as u32, end as u32)), ..ImeEvent::default() }
            }
            ImeEdit::EndComposition if self.preedit.is_empty() => {
                self.composed_again = None;
                return None;
            }
            ImeEdit::EndComposition => ImeEvent { commit: Some(self.preedit.clone()), ..ImeEvent::default() },
        };
        event.reset_seq = Some(self.state.reset_seq);
        if self.pending.is_empty() {
            self.settled = DocEcho::of(&self.state, !self.preedit.is_empty());
        }
        self.apply(&event);
        if self.pending.len() >= MAX_PENDING_ECHOES {
            self.pending.pop_front();
        }
        self.pending.push_back(DocEcho::of(&self.state, !self.preedit.is_empty()));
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
        match (self.preedit_selection.as_ref().or(self.preedit_cursor.as_ref()), self.preedit.is_empty()) {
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
        self.preedit_selection = None;
    }

    fn apply(&mut self, event: &ImeEvent) {
        self.clear_preedit();
        self.composed_again = None;
        if let Some((anchor, focus)) = event.selection {
            let text = &self.state.surrounding_text;
            self.state.anchor_byte = floor_boundary(text, anchor as usize) as u32;
            self.state.cursor_byte = floor_boundary(text, focus as usize) as u32;
            return;
        }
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
        assert_eq!(composer.set_state(focused("日本x", 6)), ImeSync { keyboard: Some(KeyboardRequest::Show), reset: false, changed: true });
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
        assert_eq!(cleared, ImeEvent { reset_seq: Some(0), ..ImeEvent::default() });
        assert_eq!(composer.set_state(ImeCursorState::default()), ImeSync { keyboard: Some(KeyboardRequest::Hide), reset: false, changed: true });

        composer.set_state(focused("ab", 2));
        composer.edit(ImeEdit::Preedit { text: "か".into(), cursor: None });
        assert_eq!(composer.preedit(), "か");
        let synced = composer.set_state(ImeCursorState { reset_seq: 1, ..focused("abか", 5) });
        assert_eq!(synced, ImeSync { keyboard: None, reset: true, changed: true });
        assert_eq!(composer.preedit(), "");
        assert_eq!(composer.marked_range_utf16(), None);
        let after_reset = composer.edit(ImeEdit::Commit("x".into())).unwrap();
        assert_eq!(after_reset.reset_seq, Some(1));
    }

    #[test]
    fn korean_syllable_growth_keeps_local_text_across_late_echoes_and_only_notifies_outside_changes() {
        let mut composer = ImeComposer::default();
        assert_eq!(composer.set_state(focused("", 0)), ImeSync { keyboard: Some(KeyboardRequest::Show), reset: false, changed: true });
        let mut app = String::new();
        let mut apply_to_app = |event: ImeEvent| {
            let end = app.len();
            let start = floor_boundary(&app, end.saturating_sub(event.delete_before as usize));
            app.replace_range(start..end, "");
            if let Some(commit) = event.commit {
                app.push_str(&commit);
            }
            focused(&app, app.len())
        };
        let mut in_flight: VecDeque<ImeCursorState> = VecDeque::new();
        let steps: &[(Option<&str>, bool, &str)] = &[
            (Some("ㅎ"), false, "ㅎ"),
            (Some("하"), true, "하"),
            (Some("한"), true, "한"),
            (Some("ㄱ"), false, "한ㄱ"),
            (Some("그"), true, "한그"),
            (Some("글"), true, "한글"),
            (Some(" "), false, "한글 "),
            (Some("ㅎ"), false, "한글 ㅎ"),
            (Some("하"), true, "한글 하"),
            (Some("한"), true, "한글 한"),
        ];
        for (index, &(text, replace_prev, expected)) in steps.iter().enumerate() {
            if replace_prev {
                let del = composer.edit(ImeEdit::DeleteSurrounding { before: composer.prev_char_utf16_len(), after: 0 }).unwrap();
                in_flight.push_back(apply_to_app(del));
            }
            if let Some(commit) = text {
                let ev = composer.edit(ImeEdit::Commit(commit.into())).unwrap();
                in_flight.push_back(apply_to_app(ev));
            }
            assert_eq!(composer.document_text(0..composer.document_utf16_len()), expected, "step {index} before echo");
            if index % 2 == 1 && let Some(late_echo) = in_flight.pop_front() {
                let sync = composer.set_state(late_echo);
                assert_eq!(sync, ImeSync { keyboard: None, reset: false, changed: false }, "late echo must not notify delegate");
                assert_eq!(composer.document_text(0..composer.document_utf16_len()), expected, "late echo must not roll back local text");
            }
        }
        while let Some(echo) = in_flight.pop_front() {
            assert_eq!(composer.set_state(echo), ImeSync { keyboard: None, reset: false, changed: false });
        }
        assert_eq!(composer.document_text(0..composer.document_utf16_len()), "한글 한");
        assert_eq!(composer.selected_range_utf16(), 4..4);

        let moved = composer.set_state(focused("한글 한", 0));
        assert_eq!(moved, ImeSync { keyboard: None, reset: false, changed: true });
        assert_eq!(composer.selected_range_utf16(), 0..0);

        let undone = composer.set_state(focused("한글 ", 7));
        assert_eq!(undone, ImeSync { keyboard: None, reset: false, changed: true });
        assert_eq!(composer.document_text(0..composer.document_utf16_len()), "한글 ");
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
    fn reconversion_empty_preedit_echo_never_wipes_newer_marked_text() {
        let state = |text: &str, anchor: usize, cursor: usize, composing: bool| ImeCursorState {
            enabled: true,
            cursor_rect: Rect::new(10.0, 20.0, 2.0, 18.0),
            surrounding_text: text.into(),
            anchor_byte: anchor as u32,
            cursor_byte: cursor as u32,
            composing,
            ..ImeCursorState::default()
        };
        let run_reconversion = |composer: &mut ImeComposer| -> Vec<ImeCursorState> {
            let mut app_text = "日本です".to_owned();
            let mut app_sel = (0usize, "日本".len());
            let mut app_composing = false;
            composer.set_state(state(&app_text, app_sel.0, app_sel.1, app_composing));
            let mut echoes = Vec::new();
            let mut apply_edit = |edit: ImeEdit| {
                if let Some(ev) = composer.edit(edit) {
                    let (start, end) = (app_sel.0.min(app_sel.1), app_sel.0.max(app_sel.1));
                    let after = floor_boundary(&app_text, end + ev.delete_after as usize);
                    let before = floor_boundary(&app_text, start.saturating_sub(ev.delete_before as usize));
                    app_text.replace_range(end..after, "");
                    app_text.replace_range(before..start, "");
                    let mut sel = before..before + (end - start);
                    let composing = ev.preedit.as_ref().is_some_and(|p| !p.is_empty());
                    if ev.commit.is_some() || composing {
                        let commit = ev.commit.as_deref().unwrap_or("");
                        app_text.replace_range(sel.clone(), commit);
                        let at = sel.start + commit.len();
                        sel = at..at;
                    }
                    app_sel = (sel.start, sel.end);
                    app_composing = composing;
                    echoes.push(state(&app_text, app_sel.0, app_sel.1, app_composing));
                }
            };
            apply_edit(ImeEdit::ComposeAgain(0..2));
            apply_edit(ImeEdit::Preedit { text: " ".into(), cursor: Some(0..1) });
            apply_edit(ImeEdit::Preedit { text: String::new(), cursor: Some(0..0) });
            apply_edit(ImeEdit::Preedit { text: "日本".into(), cursor: Some(0..2) });
            apply_edit(ImeEdit::Preedit { text: "日本".into(), cursor: Some(0..2) });
            assert_eq!((composer.document_text(0..4), composer.marked_range_utf16()), ("日本です".into(), Some(0..2)));
            echoes
        };

        let mut one_by_one = ImeComposer::default();
        let echoes = run_reconversion(&mut one_by_one);
        assert_eq!(echoes.len(), 4);
        for echo in &echoes {
            let sync = one_by_one.set_state(echo.clone());
            assert!(!sync.changed && !sync.reset, "late echo {echo:?} must not disturb newer preedit");
            assert_eq!((one_by_one.document_text(0..4), one_by_one.marked_range_utf16()), ("日本です".into(), Some(0..2)));
        }
        let flag = one_by_one.edit(ImeEdit::Preedit { text: "🇯🇵".into(), cursor: Some(0..4) }).unwrap();
        assert_eq!(flag.preedit.as_deref(), Some("🇯🇵"));
        let committed = one_by_one.edit(ImeEdit::Commit("🇯🇵".into())).unwrap();
        assert_eq!(committed.commit.as_deref(), Some("🇯🇵"));
        assert_eq!((one_by_one.state().surrounding_text.as_str(), one_by_one.marked_range_utf16()), ("🇯🇵です", None));

        let mut duplicated_first = ImeComposer::default();
        let echoes = run_reconversion(&mut duplicated_first);
        assert!(!duplicated_first.set_state(echoes[0].clone()).changed);
        assert!(!duplicated_first.set_state(echoes[0].clone()).changed);
        for echo in &echoes[1..] {
            assert!(!duplicated_first.set_state(echo.clone()).changed);
            assert_eq!(duplicated_first.marked_range_utf16(), Some(0..2));
        }

        let mut coalesced = ImeComposer::default();
        let echoes = run_reconversion(&mut coalesced);
        assert!(!coalesced.set_state(echoes.last().unwrap().clone()).changed);
        assert_eq!((coalesced.document_text(0..4), coalesced.marked_range_utf16()), ("日本です".into(), Some(0..2)));
        let _ = coalesced.edit(ImeEdit::Preedit { text: "🇯🇵".into(), cursor: Some(0..4) });
        let _ = coalesced.edit(ImeEdit::Commit("🇯🇵".into()));
        assert_eq!(coalesced.state().surrounding_text, "🇯🇵です");
        assert!(!coalesced.set_state(state("🇯🇵です", "🇯🇵".len(), "🇯🇵".len(), false)).changed);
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

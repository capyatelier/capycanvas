use ctk::TextFieldKind;
use ctk_runtime::ime::ImeEdit;
use std::ops::Range;

pub(crate) const WM_CHAR: u32 = 0x0102;
pub(crate) const WM_DEADCHAR: u32 = 0x0103;
pub(crate) const WM_SYSCHAR: u32 = 0x0106;
pub(crate) const WM_SYSDEADCHAR: u32 = 0x0107;
pub(crate) const WM_IME_STARTCOMPOSITION: u32 = 0x010D;
pub(crate) const WM_IME_ENDCOMPOSITION: u32 = 0x010E;
pub(crate) const WM_IME_COMPOSITION: u32 = 0x010F;
pub(crate) const WM_IME_SETCONTEXT: u32 = 0x0281;
pub(crate) const GCS_COMPSTR: u32 = 0x0008;
pub(crate) const GCS_COMPATTR: u32 = 0x0010;
pub(crate) const GCS_CURSORPOS: u32 = 0x0080;
pub(crate) const GCS_RESULTSTR: u32 = 0x0800;
pub(crate) const ATTR_TARGET_CONVERTED: u8 = 0x01;
pub(crate) const ATTR_TARGET_NOTCONVERTED: u8 = 0x03;
pub(crate) const ISC_SHOWUICOMPOSITIONWINDOW: isize = 0x8000_0000;
pub(crate) const NI_COMPOSITIONSTR: u32 = 0x0015;
pub(crate) const CPS_CANCEL: u32 = 0x0004;
pub(crate) const VK_PROCESSKEY: u16 = 0xE5;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum CompositionState {
    #[default]
    Idle,
    Open,
    Cancelled,
}

impl CompositionState {
    pub(crate) fn start(&mut self) {
        *self = Self::Open;
    }

    pub(crate) fn reset(&mut self) {
        if *self == Self::Open {
            *self = Self::Cancelled;
        }
    }

    pub(crate) fn composition(&mut self, message: &CompositionMessage) -> Vec<ImeEdit> {
        if *self == Self::Cancelled {
            return Vec::new();
        }
        if *self == Self::Idle && message.flags & GCS_COMPSTR != 0 && !message.composition.is_empty() {
            *self = Self::Open;
        }
        message.edits()
    }

    pub(crate) fn end(&mut self) -> Vec<ImeEdit> {
        let prev = std::mem::replace(self, Self::Idle);
        if prev == Self::Cancelled {
            Vec::new()
        } else {
            vec![end_composition()]
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CompositionMessage {
    pub(crate) flags: u32,
    pub(crate) result: Vec<u16>,
    pub(crate) composition: Vec<u16>,
    pub(crate) attrs: Vec<u8>,
    pub(crate) cursor: Option<usize>,
}

fn active_clause(attrs: &[u8], len_utf16: usize) -> Option<Range<usize>> {
    let attrs = &attrs[..attrs.len().min(len_utf16)];
    let is_target = |attr: &u8| matches!(*attr, ATTR_TARGET_CONVERTED | ATTR_TARGET_NOTCONVERTED);
    let start = attrs.iter().position(is_target)?;
    let end = start + attrs[start..].iter().take_while(|attr| is_target(attr)).count();
    (start < end).then_some(start..end)
}

impl CompositionMessage {
    pub(crate) fn edits(&self) -> Vec<ImeEdit> {
        let mut edits = Vec::new();
        if self.flags & GCS_RESULTSTR != 0 {
            edits.push(ImeEdit::Commit(String::from_utf16_lossy(&self.result)));
        }
        if self.flags & GCS_COMPSTR != 0 || self.flags & GCS_RESULTSTR == 0 {
            let cursor = active_clause(&self.attrs, self.composition.len())
                .or_else(|| self.cursor.filter(|_| self.flags & GCS_CURSORPOS != 0).map(|at| at..at));
            edits.push(ImeEdit::Preedit { text: String::from_utf16_lossy(&self.composition), cursor });
        }
        edits
    }
}

pub(crate) fn end_composition() -> ImeEdit {
    ImeEdit::Preedit { text: String::new(), cursor: None }
}

pub(crate) fn ime_allowed(enabled: bool, purpose: TextFieldKind) -> bool {
    enabled && purpose != TextFieldKind::Number
}

pub(crate) fn translated_text(messages: &[(u32, u16)]) -> String {
    if messages.iter().any(|(message, _)| matches!(*message, WM_DEADCHAR | WM_SYSDEADCHAR)) {
        return String::new();
    }
    let units: Vec<u16> = messages.iter().filter(|(message, _)| matches!(*message, WM_CHAR | WM_SYSCHAR)).map(|(_, unit)| *unit).collect();
    String::from_utf16_lossy(&units)
}

pub(crate) fn ime_owns(vk: u16) -> bool {
    vk == VK_PROCESSKEY
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16(text: &str) -> Vec<u16> { text.encode_utf16().collect() }

    #[test]
    fn t10_composition_messages_become_preedit_commit_and_end() {
        let typing = CompositionMessage { flags: GCS_COMPSTR | GCS_CURSORPOS, composition: utf16("𠀋か"), cursor: Some(2), ..Default::default() };
        assert_eq!(typing.edits(), [ImeEdit::Preedit { text: "𠀋か".into(), cursor: Some(2..2) }]);
        let chosen = CompositionMessage { flags: GCS_RESULTSTR | GCS_COMPSTR, result: utf16("漢"), composition: utf16("じ"), ..Default::default() };
        assert_eq!(chosen.edits(), [ImeEdit::Commit("漢".into()), ImeEdit::Preedit { text: "じ".into(), cursor: None }]);
        let done = CompositionMessage { flags: GCS_RESULTSTR, result: utf16("字"), ..Default::default() };
        assert_eq!(done.edits(), [ImeEdit::Commit("字".into())]);
        assert_eq!(CompositionMessage::default().edits(), [end_composition()]);

        let mut composer = ctk_runtime::ime::ImeComposer::default();
        composer.set_state(ctk::ImeCursorState { enabled: true, ..Default::default() });
        let stream: Vec<_> = [typing, chosen, done].iter().flat_map(CompositionMessage::edits).chain([end_composition()])
            .filter_map(|edit| composer.edit(edit)).collect();
        let commits: Vec<_> = stream.iter().filter_map(|ime| ime.commit.as_deref()).collect();
        assert_eq!(commits, ["漢", "字"]);
        assert_eq!(stream[0].preedit_cursor, Some((4, 4)));
        assert_eq!(stream.last().unwrap(), &ctk::ImeEvent { reset_seq: Some(0), ..ctk::ImeEvent::default() });
        assert_eq!(composer.state().surrounding_text, "漢字");
        assert!(ime_allowed(true, TextFieldKind::Search));
        assert!(!ime_allowed(true, TextFieldKind::Number));
    }

    #[test]
    fn t11_keys_the_ime_processes_and_their_releases_stay_out_of_the_app() {
        let mut keys = ctk_runtime::ime::ComposedKeys::default();
        assert!(ime_owns(VK_PROCESSKEY));
        assert!(!ime_owns(0x0D));
        keys.own(0x1e);
        assert!(!keys.release_reaches_app(0x1e));
        assert!(keys.release_reaches_app(0x1c));
        assert!(keys.release_reaches_app(0x1e));
    }

    #[test]
    fn t12_dead_keys_compose_through_translated_characters() {
        assert_eq!(translated_text(&[(WM_DEADCHAR, 0xB4)]), "");
        assert_eq!(translated_text(&[(WM_CHAR, 0xE9)]), "é");
        assert_eq!(translated_text(&[(WM_CHAR, 0xD83D), (WM_CHAR, 0xDE00)]), "😀");
        assert_eq!(translated_text(&[(WM_SYSCHAR, u16::from(b'f'))]), "f");
        assert_eq!(translated_text(&[]), "");
    }

    #[test]
    fn active_clause_from_composition_attributes_sets_preedit_cursor_range() {
        let converted = CompositionMessage {
            flags: GCS_COMPSTR | GCS_COMPATTR | GCS_CURSORPOS,
            composition: utf16("今日はいい天気"),
            attrs: vec![2, 2, ATTR_TARGET_CONVERTED, ATTR_TARGET_CONVERTED, ATTR_TARGET_CONVERTED, 2, 2],
            cursor: Some(2),
            ..Default::default()
        };
        assert_eq!(converted.edits(), [ImeEdit::Preedit { text: "今日はいい天気".into(), cursor: Some(2..5) }]);

        let not_converted = CompositionMessage {
            flags: GCS_COMPSTR | GCS_COMPATTR | GCS_CURSORPOS,
            composition: utf16("𠀋か"),
            attrs: vec![ATTR_TARGET_NOTCONVERTED, ATTR_TARGET_NOTCONVERTED, 0],
            cursor: Some(0),
            ..Default::default()
        };
        assert_eq!(not_converted.edits(), [ImeEdit::Preedit { text: "𠀋か".into(), cursor: Some(0..2) }]);

        let plain = CompositionMessage {
            flags: GCS_COMPSTR | GCS_COMPATTR | GCS_CURSORPOS,
            composition: utf16("かく"),
            attrs: vec![0, 0],
            cursor: Some(2),
            ..Default::default()
        };
        assert_eq!(plain.edits(), [ImeEdit::Preedit { text: "かく".into(), cursor: Some(2..2) }]);

        let mut composer = ctk_runtime::ime::ImeComposer::default();
        composer.set_state(ctk::ImeCursorState { enabled: true, ..Default::default() });
        let first = composer.edit(converted.edits().pop().unwrap()).unwrap();
        assert_eq!(first.preedit_cursor, Some((6, 15)));
        let second = composer.edit(not_converted.edits().pop().unwrap()).unwrap();
        assert_eq!(second.preedit_cursor, Some((0, 4)));
    }

    #[test]
    fn reset_drops_late_result_of_open_composition_and_preserves_subsequent_input() {
        let mut state = CompositionState::default();
        let mut composer = ctk_runtime::ime::ImeComposer::default();
        let sync_state = |composer: &mut ctk_runtime::ime::ImeComposer, state: &mut CompositionState, text: &str, reset_seq: u64| {
            let sync = composer.set_state(ctk::ImeCursorState {
                enabled: true,
                surrounding_text: text.into(),
                cursor_byte: text.len() as u32,
                anchor_byte: text.len() as u32,
                reset_seq,
                ..Default::default()
            });
            if sync.reset {
                state.reset();
            }
        };
        let send = |composer: &mut ctk_runtime::ime::ImeComposer, edits: Vec<ImeEdit>| -> Vec<ctk::ImeEvent> {
            edits.into_iter().filter_map(|edit| composer.edit(edit)).collect()
        };

        sync_state(&mut composer, &mut state, "日本語", 0);
        state.start();
        let pre = send(&mut composer, state.composition(&CompositionMessage {
            flags: GCS_COMPSTR | GCS_CURSORPOS,
            composition: utf16("かく"),
            cursor: Some(2),
            ..Default::default()
        }));
        assert_eq!(pre.len(), 1);
        assert_eq!(pre[0].preedit.as_deref(), Some("かく"));

        sync_state(&mut composer, &mut state, "日本語かく", 1);
        let late_result = send(&mut composer, state.composition(&CompositionMessage {
            flags: GCS_RESULTSTR,
            result: utf16("かく"),
            ..Default::default()
        }));
        assert!(late_result.is_empty(), "late RESULTSTR after reset must not double the kept word");
        assert!(send(&mut composer, state.end()).is_empty(), "ENDCOMPOSITION of cancelled composition emits nothing");
        assert_eq!(composer.state().surrounding_text, "日本語かく");

        state.start();
        let returned_pre = send(&mut composer, state.composition(&CompositionMessage {
            flags: GCS_COMPSTR | GCS_CURSORPOS,
            composition: utf16("の"),
            cursor: Some(1),
            ..Default::default()
        }));
        assert_eq!(returned_pre[0].preedit.as_deref(), Some("の"));
        let returned_commit = send(&mut composer, state.composition(&CompositionMessage {
            flags: GCS_RESULTSTR,
            result: utf16("の"),
            ..Default::default()
        }));
        assert_eq!(returned_commit[0].commit.as_deref(), Some("の"));
        assert_eq!(returned_commit[0].reset_seq, Some(1));
        let _ = send(&mut composer, state.end());

        state.start();
        let _ = send(&mut composer, state.composition(&CompositionMessage {
            flags: GCS_COMPSTR,
            composition: utf16("本"),
            ..Default::default()
        }));
        let before_reset = send(&mut composer, state.composition(&CompositionMessage {
            flags: GCS_RESULTSTR,
            result: utf16("本"),
            ..Default::default()
        }));
        assert_eq!(before_reset[0].commit.as_deref(), Some("本"));
        assert_eq!(before_reset[0].reset_seq, Some(1));
        sync_state(&mut composer, &mut state, "日本語かくの本", 2);
        let trailing = send(&mut composer, state.composition(&CompositionMessage {
            flags: GCS_RESULTSTR,
            result: utf16("本"),
            ..Default::default()
        }));
        assert!(trailing.is_empty(), "reset between RESULTSTR and ENDCOMPOSITION drops any further messages");
        assert!(send(&mut composer, state.end()).is_empty());

        state.start();
        let _ = send(&mut composer, state.composition(&CompositionMessage {
            flags: GCS_COMPSTR,
            composition: utf16("い"),
            ..Default::default()
        }));
        sync_state(&mut composer, &mut state, "日本語かくの本い", 3);
        state.start();
        let restarted = send(&mut composer, state.composition(&CompositionMessage {
            flags: GCS_RESULTSTR,
            result: utf16("う"),
            ..Default::default()
        }));
        assert_eq!(restarted[0].commit.as_deref(), Some("う"));
        let _ = send(&mut composer, state.end());

        sync_state(&mut composer, &mut state, "日本語かくの本いう", 4);
        let after_idle_reset = send(&mut composer, state.composition(&CompositionMessage {
            flags: GCS_RESULTSTR,
            result: utf16("え"),
            ..Default::default()
        }));
        assert_eq!(after_idle_reset[0].commit.as_deref(), Some("え"), "reset while idle must not drop the next letter");

        state.start();
        let single_msg = send(&mut composer, state.composition(&CompositionMessage {
            flags: GCS_RESULTSTR,
            result: utf16("お"),
            ..Default::default()
        }));
        assert_eq!(single_msg[0].commit.as_deref(), Some("お"));
        let single_end = send(&mut composer, state.end());
        assert_eq!(single_end, [ctk::ImeEvent { reset_seq: Some(4), ..ctk::ImeEvent::default() }]);
        sync_state(&mut composer, &mut state, "日本語かくの本いうえお", 5);
        let after_single_idle_reset = send(&mut composer, state.composition(&CompositionMessage {
            flags: GCS_RESULTSTR,
            result: utf16("か"),
            ..Default::default()
        }));
        assert_eq!(after_single_idle_reset[0].commit.as_deref(), Some("か"));

        state.start();
        sync_state(&mut composer, &mut state, "日本語かくの本いうえおか", 6);
        let dropped_single = send(&mut composer, state.composition(&CompositionMessage {
            flags: GCS_RESULTSTR,
            result: utf16("き"),
            ..Default::default()
        }));
        assert!(dropped_single.is_empty());
        assert!(send(&mut composer, state.end()).is_empty());
        let after_single_end = send(&mut composer, state.composition(&CompositionMessage {
            flags: GCS_RESULTSTR,
            result: utf16("く"),
            ..Default::default()
        }));
        assert_eq!(after_single_end[0].commit.as_deref(), Some("く"));
    }
}

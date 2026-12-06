use ctk::TextFieldKind;
use ctk_runtime::ime::ImeEdit;

pub(crate) const WM_CHAR: u32 = 0x0102;
pub(crate) const WM_DEADCHAR: u32 = 0x0103;
pub(crate) const WM_SYSCHAR: u32 = 0x0106;
pub(crate) const WM_SYSDEADCHAR: u32 = 0x0107;
pub(crate) const WM_IME_STARTCOMPOSITION: u32 = 0x010D;
pub(crate) const WM_IME_ENDCOMPOSITION: u32 = 0x010E;
pub(crate) const WM_IME_COMPOSITION: u32 = 0x010F;
pub(crate) const WM_IME_SETCONTEXT: u32 = 0x0281;
pub(crate) const GCS_COMPSTR: u32 = 0x0008;
pub(crate) const GCS_CURSORPOS: u32 = 0x0080;
pub(crate) const GCS_RESULTSTR: u32 = 0x0800;
pub(crate) const ISC_SHOWUICOMPOSITIONWINDOW: isize = 0x8000_0000;
pub(crate) const VK_PROCESSKEY: u16 = 0xE5;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CompositionMessage {
    pub(crate) flags: u32,
    pub(crate) result: Vec<u16>,
    pub(crate) composition: Vec<u16>,
    pub(crate) cursor: Option<usize>,
}

impl CompositionMessage {
    pub(crate) fn edits(&self) -> Vec<ImeEdit> {
        let mut edits = Vec::new();
        if self.flags & GCS_RESULTSTR != 0 {
            edits.push(ImeEdit::Commit(String::from_utf16_lossy(&self.result)));
        }
        if self.flags & GCS_COMPSTR != 0 || self.flags & GCS_RESULTSTR == 0 {
            let cursor = self.cursor.filter(|_| self.flags & GCS_CURSORPOS != 0).map(|at| at..at);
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
        let chosen = CompositionMessage { flags: GCS_RESULTSTR | GCS_COMPSTR, result: utf16("漢"), composition: utf16("じ"), cursor: None };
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
        assert_eq!(stream.last().unwrap(), &ctk::ImeEvent::default());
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
}

use std::cell::Cell;

use accesskit::{Action, Invalid, Node, NodeId, Role, TextPosition, TextSelection};
use ctk_scene::{Radii, Rect, TextAlign};

use crate::a11y::{labeled_node, text_run_id, text_run_node};
use crate::dispatch::{Effect, MouseButton, PointerEvent, PointerPhase, PointerSource};
use crate::interaction::Interaction;
use crate::paint::PaintCtx;
use crate::style::{TextInputCatalog, TextInputStyle};
use crate::text_edit::{
    ClipboardCommand, ImeCursorState, ImeEvent, InlineEditResult, InlineTextEditor, KEYSYM_ISO_LEFT_TAB, KEYSYM_TAB,
    KeyPress, clipboard_command, next_keyboard_request,
};
use crate::update::Update;
use crate::widget::text_input::editor_line_rect;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextFieldKind {
    #[default]
    Text,
    Multiline,
    Search,
    Number,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextFieldEvent {
    Edited(String),
    Submitted(String),
    Cancelled,
    Blurred(String),
}

pub struct TextField {
    kind: TextFieldKind,
    editor: Option<Box<InlineTextEditor>>,
    node: Cell<Option<NodeId>>,
    rect: Cell<Option<Rect>>,
    line_inset: Cell<Option<Rect>>,
    clear_inset: Cell<Option<Rect>>,
    scale: f32,
    revision: u64,
    keyboard_request: u64,
    reset_seq: u64,
    selecting: Option<crate::PressId>,
    clearing: Option<crate::PressId>,
}

impl Default for TextField {
    fn default() -> Self { Self::new(TextFieldKind::Text) }
}

impl TextField {
    pub fn new(kind: TextFieldKind) -> Self {
        Self {
            kind, editor: None, node: Cell::new(None), rect: Cell::new(None), line_inset: Cell::new(None), clear_inset: Cell::new(None),
            scale: 1.0, revision: 0, keyboard_request: 0, reset_seq: 0, selecting: None, clearing: None,
        }
    }

    pub fn kind(&self) -> TextFieldKind { self.kind }
    pub fn is_open(&self) -> bool { self.editor.is_some() }
    pub fn is_composing(&self) -> bool { self.editor.as_ref().is_some_and(|e| e.is_composing()) }
    pub fn is_selecting(&self) -> bool { self.selecting.is_some() || self.clearing.is_some() }
    pub fn press_id(&self) -> Option<crate::PressId> { self.clearing.or(self.selecting) }
    pub fn contact(&self) -> Option<PointerSource> { self.press_id().map(|p| p.source) }
    pub fn keyboard_request(&self) -> Option<u64> { self.is_open().then_some(self.keyboard_request) }
    pub fn revision(&self) -> u64 { self.revision }
    pub fn node(&self) -> Option<NodeId> { self.node.get() }
    pub fn text(&self) -> &str { self.editor.as_ref().map_or("", |e| e.raw_text()) }
    pub fn value(&self) -> String { self.editor.as_ref().map_or_else(String::new, |e| e.committed_text()) }
    pub fn focused_by(&self, focused: Option<NodeId>) -> bool { self.is_open() && focused.is_some() && focused == self.node() }
    fn clear_rect(&self, rect: Rect, style: &TextInputStyle) -> Option<Rect> {
        let (_, size) = style.clear.filter(|_| self.kind == TextFieldKind::Search && !self.text().is_empty())?;
        Some(Rect::new(rect.max_x() - style.pad_x - size, rect.y + (rect.height - size) * 0.5, size, size))
    }
    pub fn over_clear(&self, pos: [f32; 2]) -> bool {
        self.clear_inset.get().zip(self.rect.get()).is_some_and(|(clear, rect)| clear.translate(rect.x, rect.y).contains(pos))
    }

    pub fn set_node(&self, node: NodeId) { self.node.set(Some(node)); }
    pub fn place(&self, rect: Option<Rect>) { self.rect.set(rect); }

    pub fn open(&mut self, text: &str, font_size: f32, scale: f32) -> Option<NodeId> {
        self.scale = scale;
        self.selecting = None;
        self.clearing = None;
        if !self.is_open() { self.keyboard_request = next_keyboard_request(); }
        self.bump_reset();
        self.editor = Some(Box::new(InlineTextEditor::new(text, font_size, scale)));
        self.sync();
        self.bump();
        self.node()
    }

    pub fn request_typing(&mut self) -> Option<NodeId> {
        self.keyboard_request = next_keyboard_request();
        self.node()
    }

    pub fn move_to_end(&mut self) {
        if let Some(editor) = self.editor.as_mut() { editor.move_to_text_end(); self.bump(); }
    }

    pub fn close(&mut self) -> Option<String> {
        self.selecting = None;
        self.clearing = None;
        let editor = self.editor.take()?;
        self.bump();
        Some(editor.committed_text())
    }

    pub fn set_scale(&mut self, scale: f32) {
        if self.scale == scale { return; }
        self.scale = scale;
        if let Some(editor) = self.editor.as_mut() { editor.set_box_rect(editor.box_rect, scale); }
    }

    pub fn ime_state(&mut self) -> Option<ImeCursorState> {
        self.sync();
        Some(ImeCursorState {
            purpose: self.kind,
            keyboard_request: self.keyboard_request,
            reset_seq: self.reset_seq,
            ..self.editor.as_mut()?.ime_state()
        })
    }

    pub fn pointer(&mut self, event: &PointerEvent, over: bool) -> Update<TextFieldEvent> {
        self.sync();
        if self.editor.is_none() { return Update::ignored(); }
        if event.phase == PointerPhase::Down {
            if event.yields_to(self.press_id()) { return if over { Update::consumed() } else { Update::ignored() }; }
        } else if !event.belongs_to(self.press_id()) {
            return Update::ignored();
        }
        match event.phase {
            PointerPhase::Down if over && self.over_clear(event.pos) => {
                self.selecting = None;
                self.clearing = Some(event.press_or_alloc());
                return Update::consumed().with_capture().veto_tap();
            }
            PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave if event.belongs_to(self.clearing) => {
                self.clearing = None;
                let cleared = event.phase == PointerPhase::Up && self.over_clear(event.pos);
                return if cleared { self.set_text("") } else { Update::consumed() }.with_release().veto_tap();
            }
            PointerPhase::Move if event.belongs_to(self.clearing) => return Update::consumed(),
            _ => {}
        }
        let Some(editor) = self.editor.as_mut() else { return Update::ignored() };
        match event.phase {
            PointerPhase::Down if over && event.source == (PointerSource::Mouse { button: MouseButton::Middle }) => {
                editor.move_to_point(event.pos);
                let out = self.changed().veto_tap();
                match self.node() { Some(node) => out.with_focus(node).with_effect(Effect::ReadPrimaryText(node)), None => out }
            }
            PointerPhase::Down if over => {
                let before = self.edited_text();
                let Some(editor) = self.editor.as_mut() else { return Update::ignored() };
                let was_composing = editor.is_composing();
                if was_composing {
                    editor.apply_ime(&ImeEvent { dropped: true, ..ImeEvent::default() });
                }
                match event.click_count() {
                    3.. => editor.select_line_at(event.pos),
                    2 => editor.select_word_at(event.pos),
                    _ if event.modifiers.shift => editor.extend_to_point(event.pos),
                    _ => editor.move_to_point(event.pos),
                }
                if was_composing { self.bump_reset(); }
                self.clearing = None;
                self.selecting = Some(event.press_or_alloc());
                let out = self.edited(before).with_capture();
                match self.request_typing() { Some(node) => out.with_focus(node), None => out }
            }
            PointerPhase::Move if event.belongs_to(self.selecting) => {
                editor.extend_to_point(event.pos);
                self.changed()
            }
            PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave if event.belongs_to(self.selecting) => {
                self.selecting = None;
                let out = Update::consumed().with_release();
                match self.new_primary_selection(None) { Some(effect) => out.with_effect(effect), None => out }
            }
            _ => Update::ignored(),
        }
    }

    pub fn key(&mut self, key: &KeyPress) -> Update<TextFieldEvent> {
        if matches!(key.keysym, KEYSYM_TAB | KEYSYM_ISO_LEFT_TAB) { return Update::ignored(); }
        self.sync();
        let before = self.edited_text();
        let Some(editor) = self.editor.as_mut() else { return Update::ignored() };
        if let Some(command) = clipboard_command(key) {
            let copied = editor.selected_text().map(str::to_owned);
            return match (command, copied) {
                (ClipboardCommand::Paste, _) => {
                    self.node().map_or_else(Update::consumed, |node| Update::consumed().with_effect(Effect::ReadClipboardText(node)))
                }
                (ClipboardCommand::Copy, Some(text)) => Update::consumed().with_effect(Effect::WriteClipboardText(text)),
                (ClipboardCommand::Cut, Some(text)) => {
                    editor.delete_selection();
                    self.edited(before).with_effect(Effect::WriteClipboardText(text))
                }
                (_, None) => Update::consumed(),
            };
        }
        let was_composing = editor.is_composing();
        let selected = editor.selected_text().map(str::to_owned);
        match editor.handle_key(key) {
            InlineEditResult::Continue => {
                let stopped = was_composing && !editor.is_composing();
                if stopped { self.bump_reset(); }
                let out = self.edited(before);
                match self.new_primary_selection(selected) { Some(effect) => out.with_effect(effect), None => out }
            }
            InlineEditResult::Commit(text) => {
                let out = self.changed().with_intent(TextFieldEvent::Submitted(text));
                match self.node().filter(|_| self.kind == TextFieldKind::Search) { Some(node) => out.with_blur(node), None => out }
            }
            InlineEditResult::Cancel => self.changed().with_intent(TextFieldEvent::Cancelled),
        }
    }

    pub fn ime(&mut self, ime: &ImeEvent) -> Update<TextFieldEvent> {
        self.sync();
        let before = self.edited_text();
        let Some(editor) = self.editor.as_mut() else { return Update::ignored() };
        let was_composing = editor.is_composing();
        editor.apply_ime(ime);
        if ime.dropped && was_composing { self.bump_reset(); }
        self.edited(before)
    }

    pub fn finish_composing(&mut self) -> Update<TextFieldEvent> {
        let before = self.edited_text();
        let Some(editor) = self.editor.as_mut() else { return Update::ignored() };
        if !editor.is_composing() { return Update::ignored(); }
        editor.apply_ime(&ImeEvent { dropped: true, ..ImeEvent::default() });
        self.bump_reset();
        self.edited(before)
    }

    pub fn set_text(&mut self, text: &str) -> Update<TextFieldEvent> {
        let before = self.edited_text();
        let Some(editor) = self.editor.as_mut() else { return Update::ignored() };
        editor.set_text_and_select_end(text);
        let out = self.edited(before);
        match self.node() { Some(node) => out.with_focus(node), None => out }
    }

    pub fn blur(&mut self, lost: NodeId) -> Update<TextFieldEvent> {
        if self.node() != Some(lost) { return Update::ignored(); }
        let Some(editor) = self.editor.as_mut() else { return Update::ignored() };
        let was_composing = editor.is_composing();
        if was_composing {
            editor.apply_ime(&ImeEvent { dropped: true, ..ImeEvent::default() });
        }
        let value = editor.committed_text();
        if was_composing { self.bump_reset(); }
        self.selecting = None;
        self.clearing = None;
        let mut out = self.changed().with_intent(TextFieldEvent::Blurred(value));
        out.consumed = false;
        out
    }

    pub fn accessibility(&self, author_id: impl Into<String>, label: &str, bounds: Rect, invalid: bool) -> Node {
        let role = match self.kind { TextFieldKind::Text => Role::TextInput, TextFieldKind::Multiline => Role::MultilineTextInput, TextFieldKind::Search => Role::SearchInput, TextFieldKind::Number => Role::TextInput };
        let mut node = labeled_node(role, author_id, label, Some(bounds));
        node.set_value(self.text());
        if invalid { node.set_invalid(Invalid::True); }
        node.add_action(Action::Focus);
        node.add_action(Action::SetValue);
        if let (Some(editor), Some(run)) = (self.editor.as_ref(), self.node().map(text_run_id)) {
            let (anchor, focus) = editor.selection_characters();
            let at = |character_index| TextPosition { node: run, character_index };
            node.set_text_selection(TextSelection { anchor: at(anchor), focus: at(focus) });
        }
        node
    }

    pub fn text_run(&self, bounds: Rect) -> Node {
        let mut run = text_run_node(self.text().to_owned(), bounds);
        if let Some(editor) = self.editor.as_ref() {
            let lead = self.line_inset.get().map_or(0.0, |inset| inset.x);
            let (positions, widths): (Vec<f32>, Vec<f32>) = editor.character_spans().into_iter().map(|(x, width)| (lead + x, width)).unzip();
            run.set_character_positions(positions);
            run.set_character_widths(widths);
        }
        run
    }

    pub fn sync(&mut self) {
        let Some(editor) = self.editor.as_mut() else { return };
        if editor.sync_fonts() { self.revision = self.revision.wrapping_add(1); }
        if let Some(rect) = self.rect.get() {
            let line = self.line_inset.get().map_or(rect, |inset| inset.translate(rect.x, rect.y));
            if editor.box_rect != line { editor.set_box_rect(line, self.scale); }
        }
    }

    fn bump(&mut self) { self.revision = self.revision.wrapping_add(1); }
    fn bump_reset(&mut self) { self.reset_seq = self.reset_seq.wrapping_add(1); }

    fn new_primary_selection(&self, before: Option<String>) -> Option<Effect> {
        let selected = self.editor.as_ref()?.selected_text().filter(|text| !text.is_empty())?;
        (before.as_deref() != Some(selected)).then(|| Effect::WritePrimaryText(selected.to_owned()))
    }

    fn changed(&mut self) -> Update<TextFieldEvent> {
        self.bump();
        Update::consumed().with_ime_changed()
    }

    fn edited_text(&self) -> String {
        if self.kind == TextFieldKind::Search { self.text().to_owned() } else { self.value() }
    }

    fn edited(&mut self, before: String) -> Update<TextFieldEvent> {
        let after = self.edited_text();
        let out = self.changed();
        if after == before { out } else { out.with_intent(TextFieldEvent::Edited(after)) }
    }
}

#[derive(Clone, Copy)]
pub struct TextFieldView<'a, C> {
    pub class: C,
    pub field: &'a TextField,
    pub rect: Rect,
    pub state: Interaction,
    pub placeholder: Option<&'a str>,
    pub invalid: bool,
}

impl<C: Copy> TextFieldView<'_, C> {
    pub fn paint<T, O, Th: TextInputCatalog<Class = C>>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &Th) {
        self.paint_with_trailing(ctx, theme, 0.0);
    }

    pub fn paint_with_trailing<T, O, Th: TextInputCatalog<Class = C>>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &Th, trailing_inset: f32) {
        let style = theme.text_input_style(self.class, self.field.kind, ctx.tone, self.state);
        let r = self.rect;
        ctx.declare(r)
            .radii(Radii::uniform(style.radius))
            .fill(style.fill)
            .border(if self.invalid { style.error_border } else { style.border })
            .focus_ring(style.focus_ring)
            .finish();
        if let Some((icon, size)) = style.icon {
            ctx.declare(Rect::new(r.x + style.pad_x, r.y + (r.height - size) * 0.5, size, size))
                .icon(icon, style.placeholder_color, Some(size))
                .finish();
        }
        let mut line = editor_line_rect(r, style);
        let clear = if trailing_inset > 0.0 {
            line.width = (line.width - trailing_inset).max(8.0);
            None
        } else {
            self.field.clear_rect(r, &style)
        };
        if let (Some(clear), Some((icon, size))) = (clear, style.clear) {
            line.width = (clear.x - style.pad_x - line.x).max(8.0);
            ctx.declare(clear).icon(icon, style.placeholder_color, Some(size)).finish();
        }
        self.field.clear_inset.set(clear.map(|clear| Rect::new(clear.x - style.pad_x, r.y, r.max_x() - clear.x + style.pad_x, r.height).translate(-r.x, -r.y)));
        self.field.line_inset.set(Some(line.translate(-r.x, -r.y)));
        let geometry = self.field.editor.as_ref().map(|e| e.paint_geometry(line)).unwrap_or_default();
        let focused = self.state.is_focused();
        for sel in geometry.selection_rects.iter().filter(|_| focused) {
            ctx.declare(sel.translate(line.x, line.y)).radii(Radii::uniform(2.0)).fill(style.selection_fill).finish();
        }
        let (text, ink) = match self.placeholder.filter(|_| geometry.display_text.is_empty()) {
            Some(hint) => (hint, style.placeholder_color),
            None => (geometry.display_text.as_str(), style.text_color),
        };
        let start_margin = |width: f32| if geometry.is_rtl { width - geometry.text_width } else { 0.0 };
        if geometry.text_width <= line.width {
            ctx.declare(line.translate(-start_margin(line.width), 0.0)).text(text, style.text, ink, TextAlign::Start).max_lines(Some(1)).finish();
        } else {
            let width = geometry.text_width + line.width;
            let run = Rect::new(line.x - geometry.scroll_x - start_margin(width), line.y, width, line.height);
            ctx.with_clip(line, Radii::ZERO, |ctx| ctx.declare(run).text(text, style.text, ink, TextAlign::Start).max_lines(Some(1)).finish());
        }
        if let Some(underline) = geometry.preedit_underline {
            ctx.declare(Rect::new(line.x + underline.x, r.max_y() - 3.0, underline.width, underline.height))
                .radii(Radii::uniform(0.5)).fill(style.preedit_color).finish();
        }
        if let Some(caret) = geometry.caret_rect.filter(|_| focused) {
            ctx.declare(caret.translate(line.x, line.y)).radii(Radii::uniform(0.5)).fill(style.caret_color).finish();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opening_or_tapping_a_field_asks_for_the_keyboard_and_dragging_typing_or_refilling_it_does_not() {
        let mut field = TextField::default();
        field.set_node(NodeId(7));
        field.open("name", 14.0, 1.0);
        field.place(Some(Rect::new(0.0, 0.0, 200.0, 24.0)));
        let request = |field: &mut TextField| field.ime_state().unwrap().keyboard_request;
        let touch = |phase, x| PointerEvent::touch(1, phase, [x, 12.0], [400.0, 300.0], 1_000_000);
        let opened = request(&mut field);
        let _ = field.pointer(&touch(PointerPhase::Down, 190.0), true);
        let tapped = request(&mut field);
        assert_ne!(tapped, opened);
        let _ = field.pointer(&touch(PointerPhase::Move, 20.0), true);
        let _ = field.pointer(&touch(PointerPhase::Up, 20.0), true);
        let _ = field.ime(&ImeEvent { commit: Some("x".into()), ..ImeEvent::default() });
        field.open("other", 14.0, 1.0);
        assert_eq!(request(&mut field), tapped);
        let mut next = TextField::default();
        next.open("other", 14.0, 1.0);
        assert_ne!(request(&mut next), tapped, "another field asks for itself");
        field.close();
        field.open("other", 14.0, 1.0);
        assert_ne!(request(&mut field), tapped, "a field that opens again asks again");
    }

    #[test]
    fn ime_preedit_shows_in_the_field_and_a_search_field_reports_it_as_its_query() {
        let edited = |text: &str| vec![crate::UpdateOp::Intent(TextFieldEvent::Edited(text.to_owned()))];
        let preedit = |text: &str| ImeEvent { preedit: Some(text.to_owned()), preedit_cursor: Some((text.len() as i32, text.len() as i32)), ..ImeEvent::default() };
        for (kind, reported) in [(TextFieldKind::Search, [edited("x"), edited("xy"), vec![]]), (TextFieldKind::Text, [vec![], vec![], edited("xy")])] {
            let mut field = TextField::new(kind);
            field.open("", 14.0, 1.0);
            let mut revision = field.revision();
            let steps: Vec<_> = [preedit("x"), preedit("xy"), ImeEvent { commit: Some("xy".to_owned()), ..ImeEvent::default() }].iter().map(|ime| {
                let update = field.ime(ime);
                assert!(update.consumed && update.ime_changed && field.revision() != revision, "{kind:?}: every IME change repaints the field");
                revision = field.revision();
                (field.text().to_owned(), field.value(), field.is_composing(), update.ops)
            }).collect();
            let [x, xy, done] = reported;
            assert_eq!(steps, [
                ("x".to_owned(), String::new(), true, x),
                ("xy".to_owned(), String::new(), true, xy),
                ("xy".to_owned(), "xy".to_owned(), false, done),
            ], "{kind:?}");
        }
    }

    #[test]
    fn text_field_selection_and_clear_press_ignore_other_contacts() {
        let vp = [400.0, 300.0];
        let mouse = PointerSource::Mouse { button: MouseButton::Primary };
        let touch = PointerSource::Touch { id: 1 };
        let pm = crate::PressId::alloc(mouse);
        let pt = crate::PressId::alloc(touch);
        let mut field = TextField::new(TextFieldKind::Search);
        field.open("hello world", 14.0, 1.0);
        field.place(Some(Rect::new(0.0, 0.0, 200.0, 24.0)));
        field.clear_inset.set(Some(Rect::new(176.0, 2.0, 20.0, 20.0)));

        let down = field.pointer(&PointerEvent::from_source(mouse, PointerPhase::Down, [120.0, 12.0], vp, 1).with_press_id(Some(pm)), true);
        assert!(down.consumed && field.is_selecting());
        for phase in [PointerPhase::Down, PointerPhase::Move, PointerPhase::Up, PointerPhase::Cancel, PointerPhase::Leave] {
            let foreign = field.pointer(&PointerEvent::from_source(touch, phase, [4.0, 12.0], vp, 2).with_press_id(Some(pt)).with_held(pm), true);
            if phase == PointerPhase::Down {
                assert!(foreign.consumed && foreign.capture == crate::dispatch::CaptureAction::None && foreign.ops.is_empty(), "touch Down over held field must refuse without capturing");
            } else {
                assert!(!foreign.consumed, "touch {phase:?} must be ignored while mouse selects text");
            }
            assert!(field.is_selecting());
        }
        let up = field.pointer(&PointerEvent::from_source(mouse, PointerPhase::Up, [60.0, 12.0], vp, 3).with_press_id(Some(pm)), true);
        assert!(up.consumed && !field.is_selecting());

        let pm2 = crate::PressId::alloc(mouse);
        let clear_down = field.pointer(&PointerEvent::from_source(mouse, PointerPhase::Down, [186.0, 12.0], vp, 4).with_press_id(Some(pm2)), true);
        assert!(clear_down.consumed && field.is_selecting());
        let foreign_up = field.pointer(&PointerEvent::from_source(touch, PointerPhase::Up, [186.0, 12.0], vp, 5).with_press_id(Some(pt)).with_held(pm2), true);
        assert!(!foreign_up.consumed && field.is_selecting() && field.text() == "hello world");
        let clear_up = field.pointer(&PointerEvent::from_source(mouse, PointerPhase::Up, [186.0, 12.0], vp, 6).with_press_id(Some(pm2)), true);
        assert!(clear_up.consumed && !field.is_selecting() && field.text().is_empty());
    }
}

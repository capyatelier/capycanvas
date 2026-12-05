use accesskit::NodeId;
use ctk::{ImeCursorState, InlineTextEditor, MountedTextEditor, PointerPhase, TextEditEvent, TextInputView, Update};
pub(crate) use ctk::EditEnd;
use ctk_scene::{CursorIcon, Rect};
use layer_ui_kit::CapyClass;

use crate::panel_ctx::PanelContentContext;
use super::{AppIntent, PanelEvent, PanelPart, PanelPartKey};

pub(crate) struct TextEditUpdate {
    pub end: EditEnd,
    pub committed_change: Option<String>,
    pub update: Update<AppIntent>,
}

pub(crate) struct PanelTextInput {
    editor: MountedTextEditor,
    key: u64,
    live: bool,
}

impl PanelTextInput {
    pub fn new(key: u64, live: bool) -> Self { Self { editor: MountedTextEditor::default(), key, live } }
    pub fn prepare_node(&self, node: NodeId) { self.editor.place(node, None); }
    pub fn text(&self) -> &str { self.editor.editor().map_or("", InlineTextEditor::raw_text) }
    pub fn opened(&self) -> bool { self.editor.opened() }
    pub fn revision(&self) -> u64 { self.editor.revision() }
    pub fn node(&self) -> Option<NodeId> { self.editor.node() }
    pub fn begin(&mut self, text: &str, scale: f32, rect: Option<Rect>) -> Option<NodeId> {
        self.editor.begin(text, layer_ui_kit::CAPY_METRICS.typography.body.size, scale, rect)
    }
    pub fn close(&mut self) -> Option<Box<InlineTextEditor>> { self.editor.close() }
    pub fn active_editor(&self, node: NodeId) -> Option<&InlineTextEditor> { self.editor.active_editor(node) }
    pub fn set_scale(&mut self, scale: f32) { self.editor.set_scale(scale); }
    pub fn ime_state(&mut self) -> Option<ImeCursorState> { self.editor.ime_state() }
    pub fn event(&mut self, event: &PanelEvent<'_, '_>) -> Option<TextEditUpdate> {
        let event = match event {
            PanelEvent::Pointer { event, part: Some(PanelPart::Local { key }), hit_rect, .. }
                if *key == self.key && event.phase == PointerPhase::Down => TextEditEvent::Press { rect: *hit_rect, pos: event.pos, padding: layer_ui_kit::CAPY_METRICS.spacing.sm },
            PanelEvent::Key { key, focused, .. } => TextEditEvent::Key { key, focused: *focused },
            PanelEvent::SetText { key, text } if *key == self.key => TextEditEvent::SetText(text),
            PanelEvent::Ime(ime) => TextEditEvent::Ime(ime),
            PanelEvent::FocusLost(lost) => TextEditEvent::Blur(*lost),
            _ => return None,
        };
        let result = self.editor.handle(event, self.live)?;
        let mut update = Update::consumed().with_rebuild().with_ime_changed();
        if let Some(node) = result.focus { update = update.with_focus(node); }
        Some(TextEditUpdate { end: result.end, committed_change: result.committed_change, update })
    }

    pub fn paint(&self, ctx: &mut PanelContentContext<'_>, rect: Rect, label: &str) -> bool {
        self.paint_with_placeholder(ctx, rect, label, None)
    }

    pub fn paint_with_placeholder(&self, ctx: &mut PanelContentContext<'_>, rect: Rect, label: &str, placeholder: Option<&str>) -> bool {
        let node = ctx.button_node(&PanelPartKey::Local(self.key)).unwrap();
        self.editor.place(node, Some(rect));
        let Some(editor) = self.editor.editor() else { return false; };
        let st = ctx.interaction_for_part(&PanelPartKey::Local(self.key), Some(node));
        let mut geometry = editor.paint_geometry_in(rect);
        if !st.is_focused() {
            geometry.caret_rect = None;
            geometry.selection_rects.clear();
        }
        TextInputView { class: CapyClass, geometry: &geometry, rect, state: st }
            .paint_with_placeholder(&mut ctx.paint, ctx.theme, placeholder);
        let part = PanelPart::Local { key: self.key };
        if let Some(world) = ctx.bind_control(rect, part, crate::panel_ctx::MountedFocus::Text.control(node, CursorIcon::Text), None, |_, world| {
            (crate::targets::A11yBinding::PanelTextInput(self.key),
                ctk::a11y::value_input_node(format!("panel-input-{}", self.key), label, geometry.display_text, world, true))
        }) { self.editor.place(node, Some(world)); }
        true
    }
}

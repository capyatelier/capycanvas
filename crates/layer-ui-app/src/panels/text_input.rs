use std::cell::Cell;

use accesskit::{Action, NodeId, Role};
use ctk::{ImeCursorState, InlineTextEditor, Interaction, TextInputView};
use ctk_scene::{CursorIcon, Rect};
use layer_ui_kit::CapyClass;

use crate::panel_ctx::PanelContentContext;
use super::{PanelPart, PanelPartKey};

pub(crate) struct PanelTextInput {
    pub editor: InlineTextEditor,
    key: u64,
    node: Cell<NodeId>,
    rect: Cell<Rect>,
    scale: f32,
    focused: Cell<bool>,
}

impl PanelTextInput {
    pub fn new(text: &str, key: u64, node: NodeId, rect: Rect, scale: f32) -> Self {
        let mut editor = InlineTextEditor::new(text, layer_ui_kit::CAPY_METRICS.typography.body.size, scale);
        editor.set_box_rect(rect, scale);
        Self { editor, key, node: Cell::new(node), rect: Cell::new(rect), scale, focused: Cell::new(true) }
    }

    pub fn node(&self) -> NodeId { self.node.get() }

    pub fn has_focus(&self, node: Option<NodeId>) -> bool { node == Some(self.node()) }
    pub fn active_editor(&self, node: NodeId) -> Option<&InlineTextEditor> { (node == self.node()).then_some(&self.editor) }
    pub fn set_scale(&mut self, scale: f32) {
        if self.scale != scale { self.scale = scale; self.sync(); }
    }

    pub fn focus_lost(&mut self) { self.focused.set(false); self.editor.apply_ime(&ctk::ImeEvent::default()); }
    pub fn focus_gained(&mut self) { self.focused.set(true); }

    pub fn click(&mut self, pos: [f32; 2]) {
        self.focused.set(true);
        self.sync();
        self.editor.move_to_point(pos, layer_ui_kit::CAPY_METRICS.spacing.sm);
    }

    fn sync(&mut self) { self.editor.set_box_rect(self.rect.get(), self.scale); }

    pub fn ime_state(&mut self) -> Option<ImeCursorState> {
        self.sync();
        Some(self.editor.ime_state())
    }

    pub fn paint(&self, ctx: &mut PanelContentContext<'_>, rect: Rect, label: &str) {
        let node = ctx.button_node(&PanelPartKey::Local(self.key)).unwrap();
        self.node.set(node);
        let st = ctx.interaction_for_part(&PanelPartKey::Local(self.key), Some(node));
        self.focused.set(st.is_focused());
        let mut geometry = self.editor.paint_geometry();
        if !self.focused.get() {
            geometry.caret_rect = None;
            geometry.selection_rects.clear();
        }
        TextInputView { class: CapyClass, geometry: &geometry, rect, state: st.with(Interaction::FOCUSED, self.focused.get()) }
            .paint(&mut ctx.paint, ctx.theme);
        let part = PanelPart::Local { key: self.key };
        if let Some(world) = ctx.bind_control(rect, part, node, CursorIcon::Text, crate::panel_ctx::MountedFocus::Text, None, |_, world| {
            let mut n = ctk::a11y::labeled_node(Role::TextInput, format!("panel-input-{}", self.key), label, Some(world));
            n.set_value(geometry.display_text);
            n.add_action(Action::Focus);
            n.add_action(Action::SetValue);
            (crate::targets::A11yBinding::PanelTextInput(self.key), n)
        }) { self.rect.set(world); }
    }
}

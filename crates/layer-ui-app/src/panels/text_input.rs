use accesskit::NodeId;
use ctk::{ImeCursorState, TextField, TextFieldEvent, TextFieldKind, TextFieldView, Update};
use ctk_scene::{CursorIcon, Rect};
use layer_ui_kit::CapyTextInput;

use crate::panel_ctx::PanelContentContext;
use super::{PanelEvent, PanelPart, PanelPartKey};

pub(crate) struct PanelTextInput {
    field: TextField,
    key: u64,
}

impl PanelTextInput {
    pub fn new(key: u64, kind: TextFieldKind) -> Self { Self { field: TextField::new(kind), key } }
    pub fn prepare_node(&self, node: NodeId) { self.field.set_node(node); }
    pub fn text(&self) -> &str { self.field.text() }
    pub fn opened(&self) -> bool { self.field.is_open() }
    pub fn revision(&self) -> u64 { self.field.revision() }
    pub fn node(&self) -> Option<NodeId> { self.field.node() }
    pub fn begin(&mut self, text: &str, scale: f32, rect: Option<Rect>) -> Option<NodeId> {
        if rect.is_some() { self.field.place(rect); }
        self.field.open(text, layer_ui_kit::CAPY_METRICS.typography.body.size, scale)
    }
    pub fn close(&mut self) -> Option<String> { self.field.close() }
    pub fn active_editor(&self, node: NodeId) -> Option<&TextField> { self.field.focused_by(Some(node)).then_some(&self.field) }
    pub fn matches_active(&self, key: u64, node: NodeId) -> bool { self.key == key && self.field.focused_by(Some(node)) }
    pub fn matches_open(&self, key: u64) -> bool { self.key == key && self.field.is_open() }
    pub fn set_scale(&mut self, scale: f32) { self.field.set_scale(scale); }
    pub fn ime_state(&mut self) -> Option<ImeCursorState> { self.field.ime_state() }
    pub fn event(&mut self, event: &PanelEvent<'_, '_>) -> Option<Update<TextFieldEvent>> {
        let update = match event {
            PanelEvent::Pointer { event, part, .. } =>
                self.field.pointer(event, matches!(part, Some(PanelPart::Local { key }) if *key == self.key)),
            PanelEvent::Key { key, focused, .. } if self.field.focused_by(*focused) => self.field.key(key),
            PanelEvent::SetText { key, text } if *key == self.key => self.field.set_text(text),
            PanelEvent::Ime(ime) => self.field.ime(ime),
            PanelEvent::FocusLost(lost, _) => self.field.blur(*lost),
            _ => return None,
        };
        (update.consumed || update.has_intents()).then_some(update)
    }

    pub fn paint(&self, ctx: &mut PanelContentContext<'_>, rect: Rect, label: &str, placeholder: Option<&str>) -> bool {
        self.paint_validated(ctx, rect, label, placeholder, false, None)
    }

    pub fn paint_validated(
        &self,
        ctx: &mut PanelContentContext<'_>,
        rect: Rect,
        label: &str,
        placeholder: Option<&str>,
        invalid: bool,
        error: Option<&str>,
    ) -> bool {
        let node = ctx.button_node(&PanelPartKey::Local(self.key)).unwrap();
        self.field.set_node(node);
        if !self.field.is_open() { return false; }
        let state = ctx.interaction_for_part(&PanelPartKey::Local(self.key), Some(node));
        TextFieldView { class: CapyTextInput::Field, field: &self.field, rect, state, placeholder, invalid }
            .paint(&mut ctx.paint, ctx.theme);
        let part = PanelPart::Local { key: self.key };
        if let Some(world) = ctx.bind_control(rect, part, crate::panel_ctx::MountedFocus::Text.control(node, CursorIcon::Text), None, |_, world| {
            let mut a11y = self.field.accessibility(format!("panel-input-{}", self.key), label, world, invalid);
            if let Some(error) = error { a11y.set_description(error); }
            (crate::targets::A11yBinding::PanelTextInput(self.key), a11y)
        }) {
            self.field.place(Some(world));
            let bounds = world.intersect(ctx.visible_clip());
            if ctx.declares_a11y() { ctx.declare_scrolled(Some(node), ctk::a11y::text_run_id(node), rect, || self.field.text_run(bounds)); }
        }
        true
    }
}

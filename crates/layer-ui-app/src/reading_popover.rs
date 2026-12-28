use std::sync::Arc;

use accesskit::{Action, ActionRequest, Live, Node, NodeId, Role};
use ctk::text_edit::{
    KEYSYM_DOWN, KEYSYM_ESCAPE, KEYSYM_ISO_LEFT_TAB, KEYSYM_KP_ENTER, KEYSYM_LEFT, KEYSYM_RETURN,
    KEYSYM_RIGHT, KEYSYM_TAB, KEYSYM_UP,
};
use ctk::{
    ImeCursorState, ImeEvent, Interaction, KeyPress, LocalHit, PointerEvent, PointerPhase,
    TextField, TextFieldEvent, TextFieldKind, TextFieldView, Update,
};
use ctk_scene::CursorIcon;
use layer_ui::{MessageId, ReadingFieldView, TextAction, UiAction, UiSnapshot};
use layer_ui_kit::components::reading_popover::{
    ReadingPopoverButton, ReadingPopoverSpec, layout_reading_popover, paint_reading_button,
    paint_reading_popover_chrome,
};
pub(crate) use layer_ui_kit::components::reading_popover::is_phone_docked;
use layer_ui_kit::{CAPY_METRICS, CapyTextInput};

use crate::a11y;
use crate::hit::ComponentKey;
use crate::host::{CapyCtx, CapyEventCtx};
use crate::panel_ctx::MountedFocus;
use crate::panels::AppIntent;
use crate::retained::CapyPaintCtx;
use crate::scene::BuildInputs;

const PART_SURFACE: u64 = 1;
const PART_INPUT: u64 = 2;
const PART_PREV: u64 = 3;
const PART_NEXT: u64 = 4;
const PART_DONE: u64 = 5;
const PART_REMOVE: u64 = 6;
const PART_CANCEL: u64 = 7;

const ALL_BUTTONS: [ReadingPopoverButton; 5] = [
    ReadingPopoverButton::Prev,
    ReadingPopoverButton::Next,
    ReadingPopoverButton::Done,
    ReadingPopoverButton::Remove,
    ReadingPopoverButton::Cancel,
];

fn button_part(kind: ReadingPopoverButton) -> u64 {
    match kind {
        ReadingPopoverButton::Prev => PART_PREV,
        ReadingPopoverButton::Next => PART_NEXT,
        ReadingPopoverButton::Done => PART_DONE,
        ReadingPopoverButton::Remove => PART_REMOVE,
        ReadingPopoverButton::Cancel => PART_CANCEL,
    }
}

fn button_node(kind: ReadingPopoverButton) -> NodeId {
    a11y::reading_button_node_id(button_part(kind))
}

fn button_from_part(part: u64) -> Option<ReadingPopoverButton> {
    match part {
        PART_PREV => Some(ReadingPopoverButton::Prev),
        PART_NEXT => Some(ReadingPopoverButton::Next),
        PART_DONE => Some(ReadingPopoverButton::Done),
        PART_REMOVE => Some(ReadingPopoverButton::Remove),
        PART_CANCEL => Some(ReadingPopoverButton::Cancel),
        _ => None,
    }
}

fn button_from_node(node: NodeId) -> Option<ReadingPopoverButton> {
    ALL_BUTTONS.into_iter().find(|&b| button_node(b) == node)
}

fn button_action(kind: ReadingPopoverButton) -> TextAction {
    match kind {
        ReadingPopoverButton::Prev => TextAction::ReadingPrevious,
        ReadingPopoverButton::Next => TextAction::ReadingNext,
        ReadingPopoverButton::Done => TextAction::AcceptReading,
        ReadingPopoverButton::Remove => TextAction::RemoveReading,
        ReadingPopoverButton::Cancel => TextAction::CancelReading,
    }
}

pub(crate) fn is_reading_node(node: NodeId) -> bool {
    node == a11y::reading_input_node_id() || button_from_node(node).is_some()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReadingSync {
    Keep,
    FocusField,
    Closed,
}

pub(crate) struct ReadingPopoverHost {
    field: TextField,
    open_rev: Option<u64>,
    target_key: Option<(Arc<str>, u64)>,
    blur_target: Option<(Arc<str>, u64)>,
    paste_rev: Option<u64>,
    pending_history: bool,
    pressed_button: Option<ReadingPopoverButton>,
}

impl Default for ReadingPopoverHost {
    fn default() -> Self {
        let field = TextField::new(TextFieldKind::Text);
        field.set_node(a11y::reading_input_node_id());
        Self {
            field,
            open_rev: None,
            target_key: None,
            blur_target: None,
            paste_rev: None,
            pending_history: false,
            pressed_button: None,
        }
    }
}

impl ReadingPopoverHost {
    pub(crate) fn is_open(&self) -> bool { self.open_rev.is_some() && self.field.is_open() }
    pub(crate) fn is_composing(&self) -> bool { self.is_open() && self.field.is_composing() }
    pub(crate) fn ime_state(&mut self) -> Option<ImeCursorState> { self.is_open().then(|| self.field.ime_state()).flatten() }

    pub(crate) fn owns_node(&self, node: NodeId) -> bool {
        self.is_open() && is_reading_node(node)
    }

    pub(crate) fn sync(&mut self, next: &UiSnapshot, scale: f32) -> ReadingSync {
        let Some(view) = reading_view(next) else {
            if self.open_rev.take().is_some() {
                self.field.close();
                self.target_key = None;
                self.blur_target = None;
                self.pending_history = false;
                self.pressed_button = None;
                return ReadingSync::Closed;
            }
            return ReadingSync::Keep;
        };
        if self.open_rev != Some(view.field_revision) {
            self.field.set_node(a11y::reading_input_node_id());
            self.field.open(&view.value, CAPY_METRICS.typography.body.size, scale);
            if self.pending_history {
                self.field.move_to_end();
                self.pending_history = false;
            }
            self.open_rev = Some(view.field_revision);
            self.target_key = Some((view.base.clone(), view.field_revision));
            self.pressed_button = None;
            return ReadingSync::FocusField;
        }
        self.field.set_scale(scale);
        ReadingSync::Keep
    }

    pub(crate) fn host_blur(&mut self) {
        if !self.is_open() { return; }
        let _ = self.field.blur(a11y::reading_input_node_id());
        self.blur_target = self.target_key.clone();
    }

    pub(crate) fn restore_focus_on_return(&mut self) -> Option<NodeId> {
        let remembered = self.blur_target.take()?;
        (self.is_open() && self.target_key.as_ref() == Some(&remembered)).then(a11y::reading_input_node_id)
    }

    pub(crate) fn accepts_paste(&mut self, node: NodeId) -> bool {
        if !self.is_open() || node != a11y::reading_input_node_id() { return false; }
        match self.paste_rev.take() {
            Some(req) => Some(req) == self.open_rev,
            None => true,
        }
    }

    pub(crate) fn note_paste_request(&mut self, upd: &Update<AppIntent>) {
        let input_node = a11y::reading_input_node_id();
        if upd.ops.iter().any(|op| matches!(op, ctk::UpdateOp::Effect(ctk::Effect::ReadClipboardText(n) | ctk::Effect::ReadPrimaryText(n)) if *n == input_node)) {
            self.paste_rev = self.open_rev;
        }
    }
}

fn reading_view(snap: &UiSnapshot) -> Option<&ReadingFieldView> {
    snap.text_typing.as_ref().as_ref()?.reading.as_ref()
}

pub(crate) fn visible(ctx: &CapyCtx<'_>) -> bool {
    ctx.state().reading.is_open() && ctx.frame().snapshot.and_then(reading_view).is_some()
}

pub(crate) fn build(inputs: &mut BuildInputs<'_, '_>, out: &mut CapyPaintCtx<'_>) {
    let Some(mount) = out.mount_id(&ComponentKey::Reading) else { return };
    let Some(snap) = inputs.read_shared(|ctx| ctx.state().snapshot.clone()) else { return };
    let Some(view) = reading_view(&snap) else { return };
    if !inputs.read(|ctx| ctx.state().reading.is_open()) { return; }
    let (theme, viewport, usable, phone_docked, bottom_inset) = inputs.read(|ctx| {
        let f = ctx.frame();
        let phone = is_phone_docked(f.resolved.is_some_and(|r| r.phone.is_some()), f.viewport);
        let insets = f.chrome.insets;
        let bottom = insets.safe_area.bottom.max(insets.system_bars.bottom).max(insets.keyboard.bottom).max(0.0);
        (f.theme, f.viewport, f.usable_viewport, phone, bottom)
    });
    let _field_rev = inputs.read(|ctx| ctx.state().reading.field.revision());
    let loc = &snap.settings.localization;
    let prev_label = loc.text(MessageId::TEXT_READING_PREVIOUS);
    let next_label = loc.text(MessageId::TEXT_READING_NEXT);
    let done_label = loc.text(MessageId::COMMON_DONE);
    let remove_label = (view.remove_count > 0).then(|| {
        let id = if view.remove_count == 1 { MessageId::TEXT_READING_REMOVE_ONE } else { MessageId::TEXT_READING_REMOVE_MANY };
        loc.text(id)
    });
    let field_label = loc.text(MessageId::TEXT_READING_LABEL);
    let cancel_label = loc.text(MessageId::COMMON_CANCEL);

    let layout = layout_reading_popover(out, &theme, &ReadingPopoverSpec {
        base: &view.base,
        base_highlight: view.base_highlight,
        error: view.error.as_deref(),
        anchor_rect: view.anchor_rect,
        vertical: view.vertical,
        reading_on_right: view.reading_on_right,
        can_prev: view.can_prev,
        can_next: view.can_next,
        prev_label: prev_label.as_ref(),
        next_label: next_label.as_ref(),
        done_label: done_label.as_ref(),
        remove_label: remove_label.as_deref(),
        touch_primary: snap.settings.platform.touch_primary(),
        phone_docked,
        viewport,
        usable,
        bottom_inset,
    });

    let popover_node = a11y::reading_popover_node_id();
    let input_node = a11y::reading_input_node_id();
    let base_node = a11y::reading_base_node_id();
    let error_node = a11y::reading_error_node_id();

    out.record_damage(layout.damage);
    paint_reading_popover_chrome(out, &theme, &layout, &view.base, view.error.as_deref());
    out.hit_unconditional(layout.card, LocalHit::probe(mount, PART_SURFACE));

    out.a11y_owned(Some(a11y::WORKSPACE_CONTAINER_NODE_ID), popover_node, ComponentKey::Reading, || {
        let mut node = Node::new(Role::Dialog);
        node.set_label(format!("{} {}", field_label, view.base));
        node.set_bounds(ctk::a11y::ak_rect(layout.card));
        node
    });
    out.a11y_owned(Some(popover_node), base_node, ComponentKey::Reading, || {
        let mut node = a11y::label_node("reading-base", &*view.base, layout.base);
        node.set_live(Live::Polite);
        node
    });

    let input_hit = LocalHit::probe(mount, PART_INPUT);
    let input_state = out.interaction_for_owned(&ComponentKey::Reading, &input_hit, Some(input_node));
    let desc = match view.error.as_deref() {
        Some(err) => format!("{} — {}", view.base, err),
        None => view.base.to_string(),
    };
    let field = &inputs.current_frame().state().reading.field;
    field.set_node(input_node);
    field.place(Some(layout.input));
    TextFieldView {
        class: CapyTextInput::Field,
        field,
        rect: layout.input,
        state: input_state,
        placeholder: view.example.as_deref(),
        invalid: view.invalid,
    }.paint(out, &theme);
    out.a11y_owned(Some(popover_node), input_node, ComponentKey::Reading, || {
        let mut node = field.accessibility("reading-input", &field_label, layout.input, view.invalid);
        node.set_description(desc.clone());
        node
    });
    out.a11y_owned(Some(input_node), ctk::a11y::text_run_id(input_node), ComponentKey::Reading, || {
        field.text_run(layout.input)
    });
    out.hit_cursor(layout.input, CursorIcon::Text, input_hit);
    MountedFocus::Text.register_in_rect(out, ComponentKey::Reading, input_hit, input_node, Some(layout.input));

    if let (Some(err_rect), Some(err_text)) = (layout.error, view.error.as_deref()) {
        out.a11y_owned(Some(popover_node), error_node, ComponentKey::Reading, || {
            let mut node = ctk::a11y::labeled_node(Role::Alert, "reading-error", err_text, Some(err_rect));
            node.set_live(Live::Assertive);
            node
        });
    }

    for (kind, rect, label, enabled) in layout.buttons {
        let part = button_part(kind);
        let hit = LocalHit::probe(mount, part);
        let node = button_node(kind);
        let state = out.interaction_for_owned(&ComponentKey::Reading, &hit, Some(node)).with(Interaction::DISABLED, !enabled);
        paint_reading_button(out, &theme, kind, rect, &label, state);
        let a11y_label = if kind == ReadingPopoverButton::Cancel { cancel_label.as_ref() } else { label.as_str() };
        out.hit(rect, hit);
        if enabled {
            MountedFocus::Button.register_in_rect(out, ComponentKey::Reading, hit, node, Some(rect));
        }
        out.a11y_owned(Some(popover_node), node, ComponentKey::Reading, || {
            let mut n = ctk::a11y::labeled_button(format!("reading-btn-{part}"), a11y_label, rect);
            if !enabled { n.set_disabled(); }
            n
        });
    }
}

fn translate_field_update(upd: Update<TextFieldEvent>) -> Update<AppIntent> {
    upd.flat_map(|ev| match ev {
        TextFieldEvent::Edited(text) => Update::intent(AppIntent::from(UiAction::Text { action: TextAction::SetReadingInput { text } })),
        TextFieldEvent::Submitted(_) => Update::intent(AppIntent::from(UiAction::Text { action: TextAction::AcceptReading })),
        TextFieldEvent::Cancelled => Update::intent(AppIntent::from(UiAction::Text { action: TextAction::CancelReading })),
        TextFieldEvent::Blurred(_) => Update::ignored(),
    })
}

fn enabled_buttons(snap: &UiSnapshot, phone_docked: bool) -> Vec<ReadingPopoverButton> {
    let Some(view) = reading_view(snap) else { return Vec::new() };
    let mut out = Vec::with_capacity(5);
    if view.can_prev { out.push(ReadingPopoverButton::Prev); }
    if view.can_next { out.push(ReadingPopoverButton::Next); }
    out.push(ReadingPopoverButton::Done);
    if view.remove_count > 0 { out.push(ReadingPopoverButton::Remove); }
    if phone_docked { out.push(ReadingPopoverButton::Cancel); }
    out
}

fn trigger_button(ctx: &mut CapyEventCtx<'_>, button: ReadingPopoverButton) -> Update<AppIntent> {
    if ctx.state().reading.is_composing() && button != ReadingPopoverButton::Cancel {
        let upd = ctx.state_mut().reading.field.ime(&ImeEvent::default());
        return translate_field_update(upd).with_rebuild();
    }
    let mut out = Update::intent(AppIntent::from(UiAction::Text { action: button_action(button) })).with_rebuild().with_ime_changed();
    if matches!(button, ReadingPopoverButton::Prev | ReadingPopoverButton::Next) {
        out = out.with_focus(a11y::reading_input_node_id());
    }
    out
}

pub(crate) fn pointer(ctx: &mut CapyEventCtx<'_>, hit: Option<LocalHit>, ev: &PointerEvent) -> Update<AppIntent> {
    let part = hit.map_or(0, |h| h.part_key);
    if part == PART_INPUT || ctx.state().reading.field.is_selecting() {
        let upd = ctx.state_mut().reading.field.pointer(ev, part == PART_INPUT);
        let out = translate_field_update(upd);
        ctx.state_mut().reading.note_paste_request(&out);
        return out;
    }
    if let Some(button) = button_from_part(part) {
        let enabled = ctx.snapshot().and_then(reading_view).is_some_and(|v| match button {
            ReadingPopoverButton::Prev => v.can_prev,
            ReadingPopoverButton::Next => v.can_next,
            ReadingPopoverButton::Remove => v.remove_count > 0,
            ReadingPopoverButton::Done | ReadingPopoverButton::Cancel => true,
        });
        if !enabled { return Update::consumed(); }
        return match ev.phase {
            PointerPhase::Down => {
                ctx.state_mut().reading.pressed_button = Some(button);
                Update::consumed().with_capture()
            }
            PointerPhase::Up if ctx.state_mut().reading.pressed_button.take() == Some(button) => {
                trigger_button(ctx, button).with_release()
            }
            PointerPhase::Cancel | PointerPhase::Leave => {
                ctx.state_mut().reading.pressed_button = None;
                Update::consumed().with_release()
            }
            _ => Update::consumed(),
        };
    }
    if ctx.state().reading.pressed_button.is_some() && matches!(ev.phase, PointerPhase::Up | PointerPhase::Cancel) {
        ctx.state_mut().reading.pressed_button = None;
        return Update::consumed().with_release();
    }
    if part == PART_SURFACE { return Update::consumed(); }
    Update::ignored()
}

pub(crate) fn key(ctx: &mut CapyEventCtx<'_>, key: &KeyPress) -> Update<AppIntent> {
    if !ctx.state().reading.is_open() { return Update::ignored(); }
    if ctx.state().reading.is_composing() {
        if matches!(key.keysym, KEYSYM_RETURN | KEYSYM_KP_ENTER | KEYSYM_TAB | KEYSYM_ISO_LEFT_TAB | KEYSYM_ESCAPE | 0x20) {
            return Update::consumed();
        }
        let upd = ctx.state_mut().reading.field.key(key);
        return translate_field_update(upd);
    }
    if key.modifiers.primary_chord() {
        match key.keysym {
            0x7a | 0x5a if !key.modifiers.shift => {
                ctx.state_mut().reading.pending_history = true;
                return Update::intent(AppIntent::from(UiAction::Text { action: TextAction::ReadingUndo })).with_rebuild();
            }
            0x7a | 0x5a if key.modifiers.shift => {
                ctx.state_mut().reading.pending_history = true;
                return Update::intent(AppIntent::from(UiAction::Text { action: TextAction::ReadingRedo })).with_rebuild();
            }
            0x79 | 0x59 if !key.modifiers.shift => {
                ctx.state_mut().reading.pending_history = true;
                return Update::intent(AppIntent::from(UiAction::Text { action: TextAction::ReadingRedo })).with_rebuild();
            }
            _ => {}
        }
    }
    if key.keysym == KEYSYM_ESCAPE {
        return Update::intent(AppIntent::from(UiAction::Text { action: TextAction::CancelReading })).with_rebuild();
    }
    let input_node = a11y::reading_input_node_id();
    if key.keysym == KEYSYM_TAB && !key.modifiers.chorded() {
        let action = if key.modifiers.shift { TextAction::ReadingPrevious } else { TextAction::ReadingNext };
        return Update::intent(AppIntent::from(UiAction::Text { action })).with_focus(input_node).with_rebuild();
    }
    if key.keysym == KEYSYM_ISO_LEFT_TAB && !key.modifiers.chorded() {
        return Update::intent(AppIntent::from(UiAction::Text { action: TextAction::ReadingPrevious })).with_focus(input_node).with_rebuild();
    }

    let focused = ctx.focused();
    let phone_docked = is_phone_docked(ctx.layout().resolved.as_ref().is_some_and(|r| r.phone.is_some()), ctx.layout().viewport);
    if let Some(cur_btn) = focused.and_then(button_from_node) {
        let btns = ctx.snapshot().map(|s| enabled_buttons(s, phone_docked)).unwrap_or_default();
        return match key.keysym {
            KEYSYM_UP => Update::consumed().with_focus(input_node).with_rebuild(),
            KEYSYM_LEFT | KEYSYM_RIGHT if !btns.is_empty() => {
                let idx = btns.iter().position(|&b| b == cur_btn).unwrap_or(0);
                let next = if key.keysym == KEYSYM_RIGHT { (idx + 1) % btns.len() } else { (idx + btns.len() - 1) % btns.len() };
                Update::consumed().with_focus(button_node(btns[next])).with_rebuild()
            }
            KEYSYM_RETURN | KEYSYM_KP_ENTER | 0x20 => trigger_button(ctx, cur_btn),
            _ => Update::consumed(),
        };
    }

    if key.keysym == KEYSYM_DOWN && !key.modifiers.chorded()
        && let Some(first) = ctx.snapshot().and_then(|s| enabled_buttons(s, phone_docked).into_iter().next())
    {
        return Update::consumed().with_focus(button_node(first)).with_rebuild();
    }

    let upd = ctx.state_mut().reading.field.key(key);
    let out = translate_field_update(upd);
    ctx.state_mut().reading.note_paste_request(&out);
    out
}

pub(crate) fn ime(ctx: &mut CapyEventCtx<'_>, ime: &ImeEvent) -> Update<AppIntent> {
    if !ctx.state().reading.is_open() { return Update::ignored(); }
    let upd = ctx.state_mut().reading.field.ime(ime);
    translate_field_update(upd)
}

pub(crate) fn focus_lost(ctx: &mut CapyEventCtx<'_>, lost: NodeId) -> Update<AppIntent> {
    if !ctx.state().reading.is_open() { return Update::ignored(); }
    if lost == a11y::reading_input_node_id() {
        let upd = ctx.state_mut().reading.field.blur(lost);
        ctx.state_mut().reading.blur_target = ctx.state().reading.target_key.clone();
        let mut out = translate_field_update(upd);
        out.consumed = false;
        return out;
    }
    Update::ignored()
}

pub(crate) fn accessibility_action(ctx: &mut CapyEventCtx<'_>, req: &ActionRequest) -> Option<Update<AppIntent>> {
    if !ctx.state().reading.is_open() { return None; }
    let input_node = a11y::reading_input_node_id();
    if req.target_node == input_node {
        return match (&req.action, &req.data) {
            (Action::Focus, _) => Some(Update::consumed().with_focus(input_node)),
            (Action::SetValue, Some(accesskit::ActionData::Value(text))) => {
                let upd = ctx.state_mut().reading.field.set_text(text);
                Some(translate_field_update(upd))
            }
            _ => None,
        };
    }
    if req.action == Action::Click && let Some(btn) = button_from_node(req.target_node) {
        return Some(trigger_button(ctx, btn));
    }
    None
}

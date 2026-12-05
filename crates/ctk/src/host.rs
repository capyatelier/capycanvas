use std::collections::HashMap;
use std::fmt::Debug;
use std::hash::Hash;

use accesskit::{ActionRequest, NodeId};
use ctk_scene::{CursorIcon, Rect};

use crate::component::{Component, ComponentInput, Components};
use crate::dispatch::{CaptureCursorPolicy, CaptureTransition, Effect, PointerEvent, PointerPhase, PointerSource};
use crate::epoch::ShellEpochs;
use crate::focus::FocusScopeKind;
use crate::glass::GlassOwnership;
use crate::hit::{MIN_SCROLLABLE_EXTENT, OwnedHits, RoutedHit, ScrollHitOffset};
use crate::interaction::{Interaction, InteractionSnapshot};
use crate::motion::{AnimTarget, CompositorMotionState, DirectScrollTarget};
use crate::mount::MountId;
use crate::overlay::stack::{PopupItemSpec, PopupStack};
use crate::pointer::{SecondaryClickEvent, allows_hover, resolve_cursor};
use crate::style::{MenuStyle, TooltipStyle};
use crate::text_edit::KeyModifiers;
use crate::update::{Update, UpdateOp};
use crate::widget::scrollbar::{ScrollAreaKey, ScrollBinding};
use crate::window_chrome::{
    WindowChromeInteraction, WindowChromeState, WindowControlButton, resolve_window_control_states,
};

#[derive(Debug)]
pub struct EventOutcome<Op> {
    pub ops: Vec<Op>,
    pub needs_rebuild: bool,
    pub glass_changed: bool,
    pub popup_changed: bool,
    pub ime_changed: bool,
    pub a11y_changed: bool,
    pub cursor_changed: bool,
    pub consumed: bool,
}

pub type WindowOutcome<Msg> = EventOutcome<UpdateOp<Msg>>;

impl<Op> Default for EventOutcome<Op> {
    fn default() -> Self {
        Self {
            ops: Vec::new(),
            needs_rebuild: false,
            glass_changed: false,
            popup_changed: false,
            ime_changed: false,
            a11y_changed: false,
            cursor_changed: false,
            consumed: false,
        }
    }
}

impl<Op> EventOutcome<Op> {
    pub fn merge_changes<Other>(&mut self, other: &EventOutcome<Other>) {
        self.needs_rebuild |= other.needs_rebuild;
        self.glass_changed |= other.glass_changed;
        self.popup_changed |= other.popup_changed;
        self.ime_changed |= other.ime_changed;
        self.a11y_changed |= other.a11y_changed;
        self.cursor_changed |= other.cursor_changed;
        self.consumed |= other.consumed;
    }
}

impl<Msg> WindowOutcome<Msg> {
    fn observe_input_epochs(&mut self, before: ShellEpochs, after: ShellEpochs) {
        self.popup_changed |= after.popup != before.popup;
        self.cursor_changed |= self.popup_changed;
        self.a11y_changed |= self.popup_changed || before.a11y != after.a11y;
    }

    pub fn has_ops(&self) -> bool {
        !self.ops.is_empty()
    }

    pub fn has_intents(&self) -> bool {
        self.ops.iter().any(|op| matches!(op, UpdateOp::Intent(_)))
    }

    pub fn has_effects(&self) -> bool {
        self.ops.iter().any(|op| matches!(op, UpdateOp::Effect(_)))
    }

    pub fn intents_iter(&self) -> impl Iterator<Item = &Msg> {
        self.ops.iter().filter_map(|op| match op {
            UpdateOp::Intent(i) => Some(i),
            _ => None,
        })
    }

    pub fn effects_iter(&self) -> impl Iterator<Item = &Effect> {
        self.ops.iter().filter_map(|op| match op {
            UpdateOp::Effect(e) => Some(e),
            _ => None,
        })
    }

    pub fn last_focus(&self) -> Option<NodeId> {
        self.ops.iter().rev().find_map(|op| match op {
            UpdateOp::Focus(n) => Some(*n),
            _ => None,
        })
    }

    #[cfg(test)]
    pub(crate) fn intents_vec(&self) -> Vec<Msg>
    where
        Msg: Clone,
    {
        self.intents_iter().cloned().collect()
    }

    #[cfg(test)]
    pub(crate) fn effects_vec(&self) -> Vec<Effect> {
        self.effects_iter().copied().collect()
    }
}

#[derive(Clone, Copy)]
struct HoverSample {
    pos: [f32; 2],
    source: Option<PointerSource>,
    modifiers: KeyModifiers,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CaptureCursor { Fixed(CursorIcon), UnderPointer(PointerSource) }

pub struct WindowShell<PK, PM, G, T, O> {
    pub hits: std::sync::Arc<OwnedHits<T, O>>,
    pub glass: GlassOwnership<G>,
    pub motion: CompositorMotionState,
    pub popups: PopupStack<PK, PM>,
    pub window_chrome: WindowChromeInteraction,
    pub epochs: ShellEpochs,
    pub last_viewport: [f32; 2],
    pub last_scale: f32,
    pub next_action_seq: u64,
    pub pending_full_redraw: bool,
    canvas_cursor_hint: CursorIcon,
    hovered_cursor: Option<CursorIcon>,
    capture_cursor: Option<CaptureCursor>,
    hover_sample: Option<HoverSample>,
    last_tooltip_key: Option<(T, u64)>,
    header_key: O,
    popup_key: O,
    window_controls: [T; 3],
}

fn control_index(button: WindowControlButton) -> usize {
    match button {
        WindowControlButton::Minimize => 0,
        WindowControlButton::Maximize => 1,
        WindowControlButton::Close => 2,
    }
}

impl<PK, PM, G, T, O> WindowShell<PK, PM, G, T, O> {
    pub fn new(header_key: O, popup_key: O, window_controls: [T; 3]) -> Self
    where
        G: Copy + Eq + Hash,
    {
        Self {
            hits: std::sync::Arc::new(OwnedHits::new()),
            glass: GlassOwnership::new(),
            motion: CompositorMotionState::new(),
            popups: PopupStack::new(),
            window_chrome: WindowChromeInteraction::new(),
            epochs: ShellEpochs::default(),
            last_viewport: [1200.0, 900.0],
            last_scale: 1.0,
            next_action_seq: 1,
            pending_full_redraw: true,
            canvas_cursor_hint: CursorIcon::Default,
            hovered_cursor: None,
            capture_cursor: None,
            hover_sample: None,
            last_tooltip_key: None,
            header_key,
            popup_key,
            window_controls,
        }
    }

    pub fn last_hover_source(&self) -> Option<PointerSource> {
        self.hover_sample.and_then(|sample| sample.source)
    }

    pub fn last_hover_modifiers(&self) -> KeyModifiers {
        self.hover_sample.map_or_else(KeyModifiers::default, |sample| sample.modifiers)
    }

    pub fn remember_hover(
        &mut self, pos: Option<[f32; 2]>, source: Option<PointerSource>, modifiers: KeyModifiers,
    ) -> Option<[f32; 2]> {
        let pos = pos.filter(|p| p.iter().all(|v| v.is_finite()) && source.is_none_or(allows_hover));
        self.hover_sample = pos.map(|pos| HoverSample { pos, source, modifiers });
        pos
    }

    fn remember_pointer_position(&mut self, event: &PointerEvent) -> bool {
        if !allows_hover(event.source) { return false; }
        match event.phase {
            PointerPhase::Down | PointerPhase::Move | PointerPhase::Up => {
                let _ = self.remember_hover(Some(event.pos), Some(event.source), event.modifiers);
                false
            }
            PointerPhase::Cancel | PointerPhase::Leave => {
                if self.hover_sample.is_some_and(|sample| sample.source.is_none_or(|source| {
                    matches!((source, event.source), (PointerSource::Mouse { .. }, PointerSource::Mouse { .. }))
                        || source == event.source
                })) {
                    self.hover_sample = None;
                    true
                } else { false }
            }
        }
    }

    pub fn retained_hover(&self) -> Option<([f32; 2], Option<PointerSource>, KeyModifiers)> {
        self.hover_sample.map(|sample| (sample.pos, sample.source, sample.modifiers))
    }

    pub fn next_action_seq(&mut self) -> u64 {
        let seq = self.next_action_seq;
        self.next_action_seq += 1;
        seq
    }

    pub fn desired_cursor(&self) -> CursorIcon {
        if self.popups.top_menu().is_some() {
            return self.hovered_cursor.unwrap_or(CursorIcon::Default);
        }
        let captured = if let Some(CaptureCursor::Fixed(cursor)) = self.capture_cursor { Some(cursor) } else { None };
        resolve_cursor(None, captured, self.hovered_cursor, self.canvas_cursor_hint)
    }

    pub fn set_canvas_cursor_hint(&mut self, cursor: CursorIcon) -> bool {
        if self.canvas_cursor_hint == cursor {
            return false;
        }
        self.canvas_cursor_hint = cursor;
        self.epochs.bump_cursor();
        true
    }

    pub fn set_capture_cursor(&mut self, cursor: Option<CursorIcon>) -> bool {
        self.set_capture_cursor_mode(cursor.map(CaptureCursor::Fixed))
    }

    fn set_capture_cursor_mode(&mut self, cursor: Option<CaptureCursor>) -> bool {
        if self.capture_cursor == cursor {
            return false;
        }
        self.capture_cursor = cursor;
        self.epochs.bump_cursor();
        true
    }

    pub fn set_hovered_cursor(&mut self, cursor: Option<CursorIcon>) -> bool {
        if self.hovered_cursor == cursor {
            return false;
        }
        self.hovered_cursor = cursor;
        self.epochs.bump_cursor();
        true
    }

    pub fn next_timer_ns<C: Component>(&self, components: &Components<C>) -> Option<u64> {
        match (self.popups.next_timer_ns(), components.next_timer_ns()) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) | (None, Some(a)) => Some(a),
            (None, None) => None,
        }
    }

    pub fn apply_capture_transition<Msg>(
        &mut self,
        transition: CaptureTransition,
        down_cursor: Option<CursorIcon>,
        out: &mut WindowOutcome<Msg>,
    ) where
        G: Copy + Eq + Hash,
    {
        match transition {
            CaptureTransition::Started(source, policy) => {
                let cursor = match policy {
                    CaptureCursorPolicy::UnderPointer if allows_hover(source) => Some(CaptureCursor::UnderPointer(source)),
                    _ => down_cursor.or(self.hovered_cursor).map(CaptureCursor::Fixed),
                };
                if self.set_capture_cursor_mode(cursor) {
                    out.cursor_changed = true;
                }
            }
            CaptureTransition::Released(_) | CaptureTransition::Cancelled(_) => {
                if self.set_capture_cursor(None) {
                    out.cursor_changed = true;
                }
                if self.settle_moving_glass() {
                    out.glass_changed = true;
                }
            }
            CaptureTransition::Unchanged => {}
        }
    }

    pub fn settle_moving_glass(&mut self) -> bool
    where
        G: Copy + Eq + Hash,
    {
        let settled = self.glass.mark_all_moving_settled();
        if settled {
            self.epochs.bump_glass();
        }
        settled
    }

    pub fn settle_elapsed_motion(&mut self, now_ns: u64, map: impl Fn(AnimTarget) -> Option<G>) -> bool
    where
        G: Copy + Eq + Hash,
    {
        let finished = self.motion.settle_elapsed_tweens(now_ns);
        let mut settled_any = false;
        for target in finished {
            if let Some(surface) = map(target) {
                settled_any |= self.glass.mark_settled(surface);
            }
        }
        if settled_any {
            self.epochs.bump_glass();
        }
        settled_any
    }

    pub fn window_control_states<C: Component<Key = O, Target = T>>(
        &self,
        components: &Components<C>,
    ) -> [Interaction; 3]
    where
        T: PartialEq,
    {
        resolve_window_control_states(|b| {
            components.target_interaction(&self.header_key, &self.window_controls[control_index(b)])
        })
    }

    fn invalidate_pointer_paint<C, Msg>(
        &mut self, components: &Components<C>, before: &InteractionSnapshot<O, T>, out: &mut WindowOutcome<Msg>,
    ) where
        C: Component<Key = O, Target = T>,
        O: PartialEq,
        T: PartialEq + Hash,
    {
        let mut rebuild = false;
        for (old, new) in [(before.hovered.as_ref(), components.hovered()), (before.pressed.as_ref(), components.pressed())] {
            if old == new { continue; }
            for (owner, target) in [old, new].into_iter().flatten() {
                if owner == &self.header_key && self.window_controls.contains(target) {
                    self.pending_full_redraw = true;
                    rebuild = true;
                } else if components.target_uses_interaction(owner, target) {
                    rebuild = true;
                }
            }
        }
        if rebuild {
            self.epochs.bump_interaction();
            out.needs_rebuild = true;
        }
    }

    pub fn set_window_chrome<C: Component<Key = O, Target = T>>(
        &mut self,
        components: &mut Components<C>,
        chrome: WindowChromeState,
    ) -> bool
    where
        O: PartialEq,
        T: PartialEq,
    {
        let changed = self.window_chrome.set_chrome(chrome);
        if changed {
            let (hk, wc) = (&self.header_key, &self.window_controls);
            components.clear_interaction_if(|k, t| {
                k == hk
                    && [
                        WindowControlButton::Minimize,
                        WindowControlButton::Maximize,
                        WindowControlButton::Close,
                    ]
                    .into_iter()
                    .any(|b| !chrome.has_button(b) && t == &wc[control_index(b)])
            });
            self.pending_full_redraw = true;
            self.epochs.bump_scene();
        }
        changed
    }

    pub fn dismiss_top_popup<C: Component<Key = O>>(&mut self, components: &mut Components<C>) -> bool {
        let (changed, closed) = self.popups.dismiss_top();
        self.last_tooltip_key = None;
        if closed {
            components.clear_hover_for(&self.popup_key);
            self.hovered_cursor = None;
        }
        if changed {
            self.last_tooltip_key = None;
            self.epochs.bump_popup();
        }
        changed
    }

    pub fn close_tooltip(&mut self) -> bool {
        self.last_tooltip_key = None;
        self.popups.close_tooltip()
    }

    pub fn dismiss_all_popups<C: Component<Key = O>>(&mut self, components: &mut Components<C>) -> bool {
        let (menu, tip) = self.popups.dismiss_all();
        self.last_tooltip_key = None;
        if menu {
            components.clear_hover_for(&self.popup_key);
            self.hovered_cursor = None;
        }
        if menu || tip { self.epochs.bump_popup(); }
        menu || tip
    }

    pub fn popup_pointer_motion(&mut self, pos: [f32; 2]) -> bool
    where PK: Clone, PM: Clone,
    {
        if self.popups.top_menu().is_none() { return false; }
        self.hover_sample = None;
        let hit = self.popups.hit_pane(pos);
        let interactive = hit.is_some_and(|(_, row)| row.is_some());
        let changed = self.popups.hover_menu_item(hit);
        if changed { self.epochs.bump_popup(); }
        self.set_hovered_cursor(Some(if interactive { CursorIcon::Pointer } else { CursorIcon::Default })) || changed
    }

    pub fn apply_update<C: Component<Key = O>, Msg>(
        &mut self,
        components: &mut Components<C>,
        upd: Update<Msg>,
        out: &mut WindowOutcome<Msg>,
    ) {
        let mut had_effects = false;
        let mut had_focus = false;
        for op in upd.ops {
            match &op {
                UpdateOp::Effect(effect) => {
                    self.motion.apply_effects(std::slice::from_ref(effect));
                    had_effects = true;
                }
                UpdateOp::Focus(node) => {
                    if components.focused_node() != Some(*node) {
                        components.set_focus(Some(*node));
                    }
                    had_focus = true;
                }
                UpdateOp::Intent(_) | UpdateOp::WindowCommand(_) => {}
            }
            out.ops.push(op);
        }
        if had_effects {
            self.epochs.bump_motion();
        }
        if had_focus {
            self.epochs.bump_a11y();
            out.a11y_changed = true;
        }
        if upd.rebuild {
            out.needs_rebuild = true;
        }
        if upd.ime_changed {
            out.ime_changed = true;
            out.a11y_changed = true;
            out.needs_rebuild = true;
        }
        out.consumed |= upd.consumed;
    }

    pub fn activate_popup_item<C: Component<Key = O>, Msg>(
        &mut self,
        components: &mut Components<C>,
        index: usize,
        map_action: impl FnOnce(PM) -> Msg,
    ) -> WindowOutcome<Msg>
    where
        PK: Clone, PM: Clone,
    {
        let previous_id = self.popups.top_menu().map(|m| m.id);
        let upd = self.popups.activate_menu_item(index, map_action);
        let mut out = WindowOutcome::default();
        self.apply_update(components, upd, &mut out);
        if previous_id != self.popups.top_menu().map(|m| m.id) {
            components.clear_hover_for(&self.popup_key);
            out.popup_changed = true;
            out.a11y_changed = true;
            self.epochs.bump_popup();
        }
        if previous_id.is_some() && self.popups.top_menu().is_none() {
            out.cursor_changed = self.set_hovered_cursor(None);
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    pub fn dispatch_hover<C: Component<Key = O, Target = T>, Msg>(
        &mut self,
        components: &mut Components<C>,
        hits: &OwnedHits<T, O>,
        has_active_drag: bool,
        pos: Option<[f32; 2]>,
        source: Option<PointerSource>,
        modifiers: KeyModifiers,
        scrolls: &[ScrollHitOffset],
        tooltip_epoch: u64,
        now_ns: u64,
        tooltip_style: &TooltipStyle,
        tooltip_for: impl FnOnce(&T) -> Option<String>,
    ) -> WindowOutcome<Msg>
    where
        O: Clone + PartialEq,
        T: Clone + PartialEq + Hash,
    {
        let mut out = WindowOutcome::default();
        let effective_pos = self.remember_hover(pos, source, modifiers);
        let prev_cursor = self.desired_cursor();
        let before = components.interaction_snapshot();
        let menu_open = self.popups.top_menu().is_some();
        let pt = effective_pos.filter(|_| !menu_open && !has_active_drag && self.capture_cursor.is_none());
        let next = pt.and_then(|p| hits.hit_test_owned_scrolled(p, scrolls));
        if !menu_open {
            match self.capture_cursor {
                Some(CaptureCursor::UnderPointer(owner)) if source.is_none_or(|s| owner.matches_continuation(s)) =>
                    { self.set_hovered_cursor(effective_pos.and_then(|p| hits.cursor_at(p, scrolls))); }
                Some(CaptureCursor::UnderPointer(_)) => {}
                _ => { self.set_hovered_cursor(pt.and_then(|p| hits.cursor_at(p, scrolls))); }
            }
            components.route_hover(next.as_ref().map(|(_, owner, target, _)| (owner.clone(), (**target).clone())));
        } else {
            components.clear_hover_if(|k, _| k != &self.popup_key);
        }
        self.invalidate_pointer_paint(components, &before, &mut out);
        out.cursor_changed = self.desired_cursor() != prev_cursor;
        let changed = if pt.is_none() {
            self.close_tooltip()
        } else if let Some((_, _, target, rect)) = next {
            let same_target = self.last_tooltip_key.as_ref().is_some_and(|(prev, _)| prev == target);
            if same_target && self.last_tooltip_key.as_ref().is_some_and(|(_, ep)| *ep == tooltip_epoch) {
                self.popups.reanchor_tooltip(rect)
            } else {
                self.last_tooltip_key = Some((target.clone(), tooltip_epoch));
                self.popups.derive_tooltip(tooltip_for(target).map(|text| (text, rect)), same_target, tooltip_style, now_ns)
            }
        } else {
            self.last_tooltip_key = None;
            self.popups.derive_tooltip(None, false, tooltip_style, now_ns)
        };
        if changed {
            out.popup_changed = true;
            out.a11y_changed = true;
            self.epochs.bump_popup();
        }
        out
    }

    pub fn hit_probe(&self, points: &[[f32; 2]], scrolls: &[ScrollHitOffset]) -> Vec<Option<String>>
    where
        T: Debug,
        O: Clone + Debug,
    {
        points
            .iter()
            .map(|&pos| {
                self.hits
                    .hit_test_owned_scrolled(pos, scrolls)
                    .map(|(_, owner, target, rect)| format!("{owner:?} {target:?} {:?}", rect.to_array()))
            })
            .collect()
    }

    pub fn direct_scroll_targets(
        &self,
        scrolls: &HashMap<ScrollAreaKey, ScrollBinding>,
        mut extract: impl FnMut(&T) -> Option<(ScrollAreaKey, f32)>,
        mut offset_of: impl FnMut(ScrollAreaKey) -> f32,
    ) -> Vec<DirectScrollTarget> {
        self.hits
            .iter()
            .filter_map(|(rect, target)| {
                let (key, max_scroll_y) = extract(target)?;
                if max_scroll_y <= MIN_SCROLLABLE_EXTENT {
                    return None;
                }
                let binding = scrolls.get(&key)?;
                Some(DirectScrollTarget {
                    key,
                    scroll_id: binding.scroll_id,
                    viewport_rect: *rect,
                    offset_y: offset_of(key).clamp(0.0, max_scroll_y),
                    max_scroll_y,
                })
            })
            .collect()
    }
}

impl<PK, PM, G, T, O> AsMut<Self> for WindowShell<PK, PM, G, T, O> {
    fn as_mut(&mut self) -> &mut Self {
        self
    }
}

pub fn cancel_active_capture<C, S, PK, PM, G>(
    components: &mut Components<C>,
    state: &mut S,
    now_ns: u64,
    out: &mut WindowOutcome<C::Msg>,
    make_ctx: impl FnOnce(&mut S) -> C::EventCtx<'_>,
) where
    C: Component,
    C::Target: Clone + PartialEq + Hash,
    G: Copy + Eq + Hash,
    S: AsMut<WindowShell<PK, PM, G, C::Target, C::Key>>,
{
    let before = components.interaction_snapshot();
    let (upd, transition) = {
        let mut ctx = make_ctx(state);
        components.cancel_capture_now(&mut ctx, now_ns)
    };
    let shell = state.as_mut();
    shell.apply_capture_transition(transition, None, out);
    shell.invalidate_pointer_paint(components, &before, out);
    shell.apply_update(components, upd, out);
}

#[allow(clippy::too_many_arguments)]
pub fn open_menu_popup<C, S, PK, PM, G>(
    components: &mut Components<C>,
    state: &mut S,
    key: PK,
    title: String,
    sections: Vec<Vec<PopupItemSpec<PM>>>,
    anchor: Rect,
    style: &MenuStyle,
    input_ns: u64,
    opener: Option<(MountId, Option<NodeId>)>,
    out: &mut WindowOutcome<C::Msg>,
    make_ctx: impl FnOnce(&mut S) -> C::EventCtx<'_>,
) -> bool
where
    C: Component,
    C::Target: Clone + PartialEq + Hash,
    G: Copy + Eq + Hash,
    S: AsMut<WindowShell<PK, PM, G, C::Target, C::Key>>,
{
    cancel_active_capture(components, state, input_ns, out, make_ctx);
    let shell = state.as_mut();
    let had_menu = shell.popups.top_menu().is_some();
    shell.popups.open_menu(key, title, sections, anchor, style, input_ns);
    shell.popups.set_opener(opener);
    shell.last_tooltip_key = None;
    let scope_opener = opener.and_then(|(m, n)| n.map(|id| (m, id)));
    if had_menu {
        components.focus_mut().replace_scope_opener(FocusScopeKind::MenuCascade, scope_opener);
    } else {
        components.push_focus_scope(FocusScopeKind::MenuCascade, scope_opener);
    }
    out.needs_rebuild = true;
    components.clear_hover_for(&shell.popup_key);
    if shell.set_hovered_cursor(Some(CursorIcon::Default)) {
        out.cursor_changed = true;
    }
    shell.epochs.bump_popup();
    out.popup_changed = true;
    out.a11y_changed = true;
    true
}

pub fn reconcile_closed_menu<C, S, PK, PM, G>(
    components: &mut Components<C>, state: &mut S, out: &mut WindowOutcome<C::Msg>,
    make_ctx: impl FnOnce(&mut S) -> C::EventCtx<'_>,
) where C: Component, S: AsMut<WindowShell<PK, PM, G, C::Target, C::Key>> {
    let shell = state.as_mut();
    if shell.popups.top_menu().is_some() || components.focus().active_scope_kind() != FocusScopeKind::MenuCascade { return; }
    components.clear_hover_for(&shell.popup_key);
    out.cursor_changed |= shell.set_hovered_cursor(None);
    let (_, lost) = components.pop_focus_scope(&mut make_ctx(state), FocusScopeKind::MenuCascade);
    out.a11y_changed = true;
    out.needs_rebuild = true;
    state.as_mut().apply_update(components, lost, out);
}

pub fn close_menu_popup<C, S, PK, PM, G>(
    components: &mut Components<C>,
    state: &mut S,
    now_ns: u64,
    out: &mut WindowOutcome<C::Msg>,
    mut make_ctx: impl FnMut(&mut S) -> C::EventCtx<'_>,
) -> bool
where
    C: Component,
    C::Target: Clone + PartialEq + Hash,
    G: Copy + Eq + Hash,
    S: AsMut<WindowShell<PK, PM, G, C::Target, C::Key>>,
{
    cancel_active_capture(components, state, now_ns, out, &mut make_ctx);
    let closed = {
        let shell = state.as_mut();
        components.clear_hover_for(&shell.popup_key);
        if shell.set_hovered_cursor(None) {
            out.cursor_changed = true;
        }
        let closed = shell.popups.close_menu();
        if closed {
            shell.epochs.bump_popup();
            out.popup_changed = true;
            out.a11y_changed = true;
            out.cursor_changed = true;
        }
        closed
    };
    if closed { reconcile_closed_menu(components, state, out, make_ctx); }
    closed
}

pub fn popup_pointer_click<C, S, PK, PM, G>(
    components: &mut Components<C>,
    state: &mut S,
    pos: [f32; 2],
    now_ns: u64,
    map_action: impl FnOnce(PM) -> C::Msg,
    make_ctx: impl FnMut(&mut S) -> C::EventCtx<'_>,
) -> WindowOutcome<C::Msg>
where
    C: Component,
    C::Target: Clone + PartialEq + Hash,
    G: Copy + Eq + Hash,
    PK: Clone, PM: Clone,
    S: AsMut<WindowShell<PK, PM, G, C::Target, C::Key>>,
{
    if state.as_mut().popups.top_menu().is_some() { state.as_mut().hover_sample = None; }
    if let Some((level, hit)) = state.as_mut().popups.hit_pane(pos) {
        let mut consumed = WindowOutcome { consumed: true, ..Default::default() };
        let Some(idx) = hit else { return consumed };
        let shell = state.as_mut();
        if level + 1 < shell.popups.depth() && shell.popups.expanded_row(level) == Some(idx) {
            return consumed;
        }
        if shell.popups.close_to_depth(level + 1) {
            shell.epochs.bump_popup();
            consumed.popup_changed = true;
            consumed.a11y_changed = true;
            consumed.needs_rebuild = true;
        }
        let mut out = state.as_mut().activate_popup_item(components, idx, map_action);
        out.popup_changed |= consumed.popup_changed;
        out.a11y_changed |= consumed.a11y_changed;
        out.needs_rebuild |= consumed.needs_rebuild;
        reconcile_closed_menu(components, state, &mut out, make_ctx);
        return out;
    }
    let mut out = WindowOutcome::default();
    if close_menu_popup(components, state, now_ns, &mut out, make_ctx) {
        out.consumed = true;
    }
    out
}

pub fn dispatch_timers<C, S, PK, PM, G>(
    components: &mut Components<C>,
    state: &mut S,
    now_ns: u64,
    tooltip_style: &TooltipStyle,
    make_ctx: impl FnOnce(&mut S) -> C::EventCtx<'_>,
) -> WindowOutcome<C::Msg>
where
    C: Component,
    C::Target: Clone + PartialEq + Hash,
    G: Copy + Eq + Hash,
    S: AsMut<WindowShell<PK, PM, G, C::Target, C::Key>>,
{
    let mut out = WindowOutcome::default();
    let prev_cursor = {
        let shell = state.as_mut();
        if shell.popups.tick_tooltip(now_ns, tooltip_style) {
            shell.epochs.bump_popup();
            out.popup_changed = true;
            out.a11y_changed = true;
        }
        shell.desired_cursor()
    };
    let before = components.interaction_snapshot();
    let (upd, transition) = {
        let mut ctx = make_ctx(state);
        components.tick_long_press(&mut ctx, now_ns)
    };
    let shell = state.as_mut();
    shell.apply_capture_transition(transition, None, &mut out);
    shell.invalidate_pointer_paint(components, &before, &mut out);
    shell.apply_update(components, upd, &mut out);
    if shell.desired_cursor() != prev_cursor {
        out.cursor_changed = true;
    }
    out
}

pub fn dispatch_secondary_click<C, S, PK, PM, G>(
    components: &mut Components<C>,
    hits: &OwnedHits<C::Target, C::Key>,
    state: &mut S,
    scrolls: &[ScrollHitOffset],
    event: SecondaryClickEvent,
    is_drag_region: impl FnOnce(&S, &C::Target) -> bool,
    make_ctx: impl for<'a> FnOnce(&'a mut S, &'a [ScrollHitOffset]) -> C::EventCtx<'a>,
) -> WindowOutcome<C::Msg>
where
    C: Component,
    C::Target: Clone + PartialEq + Hash,
    G: Copy + Eq + Hash,
    S: AsMut<WindowShell<PK, PM, G, C::Target, C::Key>>,
{
    let mut out = WindowOutcome::default();
    let hit = {
        let shell = state.as_mut();
        if shell.dismiss_all_popups(components) {
            out.popup_changed = true;
            out.a11y_changed = true;
            out.cursor_changed = true;
        }
        shell.window_chrome.clear_pending_move();
        if allows_hover(event.source) {
            let _ = shell.remember_hover(Some(event.pos), Some(event.source), event.modifiers);
        }
        hits.routed_hit_scrolled(event.pos, scrolls)
    };
    let Some((routed, rect)) = hit else {
        return out;
    };
    if is_drag_region(&*state, &routed.target) {
        out.consumed = true;
        if let Some(cmd) = state.as_mut().window_chrome.drag_region_secondary_click(event.pos) {
            out.ops.push(UpdateOp::WindowCommand(cmd));
        }
        return out;
    }
    let upd = {
        let mut ctx = make_ctx(state, scrolls);
        components.route_input(
            &routed.owner,
            &mut ctx,
            Some(&routed),
            rect,
            ComponentInput::SecondaryClick(event),
        )
    };
    state.as_mut().apply_update(components, upd, &mut out);
    out
}

pub fn dispatch_pointer_event<C, S, PK, PM, G>(
    components: &mut Components<C>,
    hits: &OwnedHits<C::Target, C::Key>,
    state: &mut S,
    scrolls: &[ScrollHitOffset],
    event: PointerEvent,
    on_down: impl FnOnce(
        &mut Components<C>,
        &mut S,
        &PointerEvent,
        &Option<(RoutedHit<C::Target, C::Key>, Rect)>,
        &mut WindowOutcome<C::Msg>,
    ) -> bool,
    make_ctx: impl for<'a> FnOnce(&'a mut S, &'a [ScrollHitOffset]) -> C::EventCtx<'a>,
) -> WindowOutcome<C::Msg>
where
    C: Component,
    C::Target: Clone + PartialEq + Hash,
    G: Copy + Eq + Hash,
    S: AsMut<WindowShell<PK, PM, G, C::Target, C::Key>>,
{
    let mut out = WindowOutcome::default();
    let cancelled_hover = state.as_mut().remember_pointer_position(&event);
    let mut hit_for_down = None;
    let mut down_cursor = None;
    if event.phase == PointerPhase::Down {
        let hit = {
            let shell = state.as_mut();
            if shell.close_tooltip() {
                out.popup_changed = true;
                out.a11y_changed = true;
                shell.epochs.bump_popup();
            }
            down_cursor = hits.cursor_at(event.pos, scrolls);
            hits.routed_hit_scrolled(event.pos, scrolls)
        };
        if on_down(components, state, &event, &hit, &mut out) {
            return out;
        }
        hit_for_down = hit;
    }
    let before = components.interaction_snapshot();
    let (prev_cursor, hit_for_event) = {
        let shell = state.as_mut();
        (
            shell.desired_cursor(),
            hits.pointer_hit_scrolled(
                event.phase,
                event.pos,
                components.has_capture(),
                scrolls,
                hit_for_down,
            ),
        )
    };
    let (source, phase, pos) = (event.source, event.phase, event.pos);
    let (upd, transition) = {
        let mut ctx = make_ctx(state, scrolls);
        components.route_pointer_with_hit_tracked(&mut ctx, event, hit_for_event)
    };
    let shell = state.as_mut();
    let follow = matches!(shell.capture_cursor, Some(CaptureCursor::UnderPointer(owner)) if owner.matches_continuation(source));
    shell.apply_capture_transition(transition, down_cursor, &mut out);
    if matches!(transition, CaptureTransition::Started(_, CaptureCursorPolicy::UnderPointer)) {
        shell.set_hovered_cursor(down_cursor);
    } else if follow && matches!(phase, PointerPhase::Move | PointerPhase::Up) {
        shell.set_hovered_cursor(hits.cursor_at(pos, scrolls));
    }
    if cancelled_hover {
        shell.set_hovered_cursor(None);
        components.route_hover(None);
    }
    shell.invalidate_pointer_paint(components, &before, &mut out);
    if shell.desired_cursor() != prev_cursor {
        out.cursor_changed = true;
    }
    shell.apply_update(components, upd, &mut out);
    out
}

pub fn dispatch_leave<C, S, PK, PM, G>(
    components: &mut Components<C>,
    state: &mut S,
    _viewport: [f32; 2],
    now_ns: u64,
    make_ctx: impl FnOnce(&mut S) -> C::EventCtx<'_>,
) -> WindowOutcome<C::Msg>
where
    C: Component,
    C::Target: Clone + PartialEq + Hash,
    G: Copy + Eq + Hash,
    S: AsMut<WindowShell<PK, PM, G, C::Target, C::Key>>,
{
    let mut out = WindowOutcome::default();
    let prev_cursor = {
        let shell = state.as_mut();
        if shell.close_tooltip() {
            out.popup_changed = true;
            out.a11y_changed = true;
            shell.epochs.bump_popup();
        }
        shell.desired_cursor()
    };
    cancel_active_capture(components, state, now_ns, &mut out, make_ctx);
    let before = components.interaction_snapshot();
    components.route_hover(None);
    let shell = state.as_mut();
    shell.hover_sample = None;
    shell.set_hovered_cursor(None);
    if shell.desired_cursor() != prev_cursor {
        out.cursor_changed = true;
    }
    shell.invalidate_pointer_paint(components, &before, &mut out);
    out
}

pub fn dispatch_component_input<C, S, PK, PM, G>(
    components: &mut Components<C>,
    state: &mut S,
    target_key: &C::Key,
    hit: Option<&RoutedHit<C::Target, C::Key>>,
    rect: Rect,
    input: ComponentInput<'_>,
    scrolls: &[ScrollHitOffset],
    make_ctx: impl for<'a> FnOnce(&'a mut S, &'a [ScrollHitOffset]) -> C::EventCtx<'a>,
) -> WindowOutcome<C::Msg>
where
    C: Component,
    C::Target: Clone + PartialEq + Hash,
    G: Copy + Eq + Hash,
    S: AsMut<WindowShell<PK, PM, G, C::Target, C::Key>>,
{
    let before = state.as_mut().epochs;
    let mut out = WindowOutcome::default();
    let upd = {
        let mut ctx = make_ctx(state, scrolls);
        components.route_input(target_key, &mut ctx, hit, rect, input)
    };
    if upd.capture == crate::dispatch::CaptureAction::Release && components.captured_owner().as_ref() == Some(target_key) {
        let previous = components.interaction_snapshot();
        let transition = components.release_capture();
        state.as_mut().apply_capture_transition(transition, None, &mut out);
        state.as_mut().invalidate_pointer_paint(components, &previous, &mut out);
    }
    state.as_mut().apply_update(components, upd, &mut out);
    out.observe_input_epochs(before, state.as_mut().epochs);
    out
}

pub fn dispatch_accessibility_action<C, S, PK, PM, G>(
    components: &mut Components<C>,
    state: &mut S,
    req: &ActionRequest,
    layout: Option<&crate::component::SemanticLayout<C::Key>>,
    popup_owner: Option<C::Key>,
    scrolls: &[ScrollHitOffset],
    make_ctx: impl for<'a> FnOnce(&'a mut S, &'a [ScrollHitOffset]) -> C::EventCtx<'a>,
) -> WindowOutcome<C::Msg>
where
    C: Component,
    S: AsMut<WindowShell<PK, PM, G, C::Target, C::Key>>,
{
    let before = state.as_mut().epochs;
    let upd = {
        let mut ctx = make_ctx(state, scrolls);
        if let Some(owner) = popup_owner {
            components.route_accessibility_action_owned(&mut ctx, req, Some(owner), false)
        } else if let Some(layout) = layout {
            components.route_accessibility_action_for_layout(&mut ctx, req, layout)
        } else {
            components.route_accessibility_action(&mut ctx, req)
        }
    };
    let mut out = WindowOutcome::default();
    if let Some(upd) = upd {
        state.as_mut().apply_update(components, upd, &mut out);
    }
    out.observe_input_epochs(before, state.as_mut().epochs);
    let invokes = out.ops.iter().any(|op| matches!(op, UpdateOp::Intent(_) | UpdateOp::WindowCommand(_)));
    out.a11y_changed |= invokes;
    out.needs_rebuild |= invokes || out.last_focus().is_some_and(|node| {
        components.render_owner_of(node).is_some_and(|owner| components.owner_uses_interaction(&owner))
    });
    out
}

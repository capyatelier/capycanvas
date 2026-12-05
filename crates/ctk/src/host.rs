use std::collections::HashMap;
use std::fmt::Debug;
use std::hash::Hash;

use accesskit::{ActionRequest, NodeId};
use ctk_scene::{CursorIcon, Rect};

use crate::component::{Component, ComponentInput, Components};
use crate::dispatch::{CaptureTransition, Effect, PointerEvent, PointerPhase, PointerSource};
use crate::epoch::ShellEpochs;
use crate::focus::FocusScopeKind;
use crate::glass::GlassOwnership;
use crate::hit::{MIN_SCROLLABLE_EXTENT, OwnedHits, RoutedHit, ScrollHitOffset};
use crate::interaction::Interaction;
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
pub struct WindowOutcome<Msg> {
    pub ops: Vec<UpdateOp<Msg>>,
    pub needs_rebuild: bool,
    pub glass_changed: bool,
    pub popup_changed: bool,
    pub ime_changed: bool,
    pub a11y_changed: bool,
    pub cursor_changed: bool,
    pub consumed: bool,
}

impl<Msg> Default for WindowOutcome<Msg> {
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

impl<Msg> WindowOutcome<Msg> {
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

pub struct WindowShell<PK, PM, G, T, O> {
    pub hits: OwnedHits<T, O>,
    pub glass: GlassOwnership<G>,
    pub motion: CompositorMotionState,
    pub popups: PopupStack<PK, PM>,
    pub window_chrome: WindowChromeInteraction,
    pub epochs: ShellEpochs,
    pub last_viewport: [f32; 2],
    pub last_scale: f32,
    pub next_action_seq: u64,
    pub chrome_rev_counter: u64,
    pub pending_full_redraw: bool,
    canvas_cursor_hint: CursorIcon,
    hovered_cursor: Option<CursorIcon>,
    capture_cursor: Option<CursorIcon>,
    last_hover_source: Option<PointerSource>,
    last_hover_modifiers: KeyModifiers,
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
            hits: OwnedHits::new(),
            glass: GlassOwnership::new(),
            motion: CompositorMotionState::new(),
            popups: PopupStack::new(),
            window_chrome: WindowChromeInteraction::new(),
            epochs: ShellEpochs::default(),
            last_viewport: [1200.0, 900.0],
            last_scale: 1.0,
            next_action_seq: 1,
            chrome_rev_counter: 1,
            pending_full_redraw: true,
            canvas_cursor_hint: CursorIcon::Default,
            hovered_cursor: None,
            capture_cursor: None,
            last_hover_source: None,
            last_hover_modifiers: KeyModifiers::default(),
            last_tooltip_key: None,
            header_key,
            popup_key,
            window_controls,
        }
    }

    pub fn last_hover_source(&self) -> Option<PointerSource> {
        self.last_hover_source
    }

    pub fn last_hover_modifiers(&self) -> KeyModifiers {
        self.last_hover_modifiers
    }

    pub fn next_action_seq(&mut self) -> u64 {
        let seq = self.next_action_seq;
        self.next_action_seq += 1;
        seq
    }

    pub fn next_chrome_rev(&mut self) -> u64
    where
        G: Copy + Eq + Hash,
    {
        let rev = self.chrome_rev_counter.max(self.glass.chrome_presented() + 1);
        self.chrome_rev_counter = rev + 1;
        rev
    }

    pub fn desired_cursor(&self) -> CursorIcon {
        if self.popups.top_menu().is_some() {
            return self.hovered_cursor.unwrap_or(CursorIcon::Default);
        }
        resolve_cursor(None, self.capture_cursor, self.hovered_cursor, self.canvas_cursor_hint)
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
            CaptureTransition::Started(_) => {
                if self.set_capture_cursor(down_cursor.or(self.hovered_cursor)) {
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
        let handoff = self.next_chrome_rev();
        let settled = self.glass.mark_all_moving_settled(handoff);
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
                let rev = self.next_chrome_rev();
                self.glass.mark_settled(surface, rev);
                settled_any = true;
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

    pub fn dismiss_all_popups<C: Component<Key = O>>(&mut self, components: &mut Components<C>) -> bool {
        let (menu, tip) = self.popups.dismiss_all();
        if menu {
            components.clear_hover_for(&self.popup_key);
            self.hovered_cursor = None;
        }
        if menu || tip {
            self.last_tooltip_key = None;
            self.epochs.bump_popup();
        }
        menu || tip
    }

    pub fn popup_pointer_motion<C: Component<Key = O, Target = T>>(
        &mut self,
        components: &mut Components<C>,
        make_item: impl FnOnce(usize) -> T,
        pos: [f32; 2],
    ) -> bool
    where
        O: Clone,
        T: PartialEq,
    {
        if self.popups.top_menu().is_none() {
            return false;
        }
        let hit = self.popups.hit_menu_item(pos);
        self.popups.set_highlighted_item(hit);
        let interactive = hit.is_some_and(|idx| {
            self.popups
                .top_menu()
                .and_then(|m| m.items.get(idx))
                .is_some_and(|item| item.is_interactive())
        });
        let next_cursor = Some(if interactive { CursorIcon::Pointer } else { CursorIcon::Default });
        let cursor_changed = self.set_hovered_cursor(next_cursor);
        let hover_changed = match hit {
            Some(index) => components.set_hover(Some((self.popup_key.clone(), make_item(index)))),
            None => components.clear_hover_for(&self.popup_key),
        };
        hover_changed || cursor_changed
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
        PM: Clone,
    {
        let had_menu = self.popups.top_menu().is_some();
        let upd = self.popups.activate_menu_item(index, map_action);
        let mut out = WindowOutcome::default();
        self.apply_update(components, upd, &mut out);
        if had_menu && self.popups.top_menu().is_none() {
            components.clear_hover_for(&self.popup_key);
            self.hovered_cursor = None;
            out.popup_changed = true;
            out.a11y_changed = true;
            out.cursor_changed = true;
            self.epochs.bump_popup();
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    pub fn dispatch_hover<C: Component<Key = O, Target = T>, Msg>(
        &mut self,
        components: &mut Components<C>,
        has_active_drag: bool,
        pos: Option<[f32; 2]>,
        source: Option<PointerSource>,
        modifiers: KeyModifiers,
        scrolls: &[ScrollHitOffset],
        tooltip_epoch: u64,
        now_ns: u64,
        tooltip_for: impl FnOnce(&T) -> Option<String>,
    ) -> WindowOutcome<Msg>
    where
        O: Clone + PartialEq,
        T: Clone + PartialEq,
    {
        let mut out = WindowOutcome::default();
        let effective_pos = pos.filter(|_| source.is_none_or(allows_hover));
        self.last_hover_source = effective_pos.and(source);
        self.last_hover_modifiers = modifiers;
        let prev_cursor = self.desired_cursor();
        let prev_wc = self.window_control_states(components);
        let prev_hover_owner = components.hovered().map(|(k, _)| k.clone());
        let hover_changed = if self.popups.top_menu().is_none() {
            let next_hover = effective_pos
                .filter(|_| !has_active_drag)
                .and_then(|pt| {
                    self.hits
                        .hit_test_owned_scrolled(pt, scrolls)
                        .map(|(_, o, t, _)| (o, t.clone()))
                });
            let next_cursor = effective_pos
                .filter(|_| !has_active_drag)
                .and_then(|pt| self.hits.cursor_at(pt, scrolls));
            self.set_hovered_cursor(next_cursor);
            components.route_hover(next_hover)
        } else {
            components.clear_hover_if(|k, _| k != &self.popup_key)
        };
        let next_hover_owner = components.hovered().map(|(k, _)| k.clone());
        if self.window_control_states(components) != prev_wc {
            out.needs_rebuild = true;
            self.pending_full_redraw = true;
            self.epochs.bump_interaction();
        } else if hover_changed
            && (prev_hover_owner.as_ref().is_some_and(|k| components.owner_uses_interaction(k))
                || next_hover_owner.as_ref().is_some_and(|k| components.owner_uses_interaction(k)))
        {
            out.needs_rebuild = true;
            self.epochs.bump_interaction();
        }
        if self.desired_cursor() != prev_cursor {
            out.cursor_changed = true;
        }
        let Some(pt) = effective_pos.filter(|_| self.popups.top_menu().is_none() && !has_active_drag)
        else {
            self.last_tooltip_key = None;
            if self.popups.close_tooltip() {
                out.popup_changed = true;
                out.a11y_changed = true;
                self.epochs.bump_popup();
            }
            return out;
        };
        let hit = self.hits.hit_test_scrolled(pt, scrolls);
        let changed = match hit {
            Some((_, target, rect)) => {
                let same = self
                    .last_tooltip_key
                    .as_ref()
                    .is_some_and(|(prev, ep)| prev == target && *ep == tooltip_epoch);
                if same {
                    false
                } else {
                    self.last_tooltip_key = Some((target.clone(), tooltip_epoch));
                    match tooltip_for(target) {
                        Some(text) => self.popups.arm_tooltip(text, rect, now_ns),
                        None => self.popups.close_tooltip(),
                    }
                }
            }
            None => {
                self.last_tooltip_key = None;
                self.popups.close_tooltip()
            }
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
                    transform_id: binding.transform_id,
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
    let (upd, transition) = {
        let mut ctx = make_ctx(state);
        components.cancel_capture_now(&mut ctx, now_ns)
    };
    let shell = state.as_mut();
    shell.apply_capture_transition(transition, None, out);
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
    if !had_menu {
        let scope_opener = opener.and_then(|(m, n)| n.map(|id| (m, id)));
        components.push_focus_scope(FocusScopeKind::MenuCascade, scope_opener);
    }
    components.clear_hover_for(&shell.popup_key);
    if shell.set_hovered_cursor(Some(CursorIcon::Default)) {
        out.cursor_changed = true;
    }
    shell.epochs.bump_popup();
    out.popup_changed = true;
    out.a11y_changed = true;
    true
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
    if closed {
        let (popped, focus_upd) = {
            let mut ctx = make_ctx(state);
            components.pop_focus_scope(&mut ctx, FocusScopeKind::MenuCascade)
        };
        if popped {
            out.a11y_changed = true;
            out.needs_rebuild = true;
        }
        state.as_mut().apply_update(components, focus_upd, out);
    }
    closed
}

pub fn popup_pointer_click<C, S, PK, PM, G>(
    components: &mut Components<C>,
    state: &mut S,
    pos: [f32; 2],
    now_ns: u64,
    map_action: impl FnOnce(PM) -> C::Msg,
    mut make_ctx: impl FnMut(&mut S) -> C::EventCtx<'_>,
) -> WindowOutcome<C::Msg>
where
    C: Component,
    C::Target: Clone + PartialEq + Hash,
    G: Copy + Eq + Hash,
    PM: Clone,
    S: AsMut<WindowShell<PK, PM, G, C::Target, C::Key>>,
{
    if let Some(idx) = state.as_mut().popups.hit_menu_item(pos) {
        let mut out = state.as_mut().activate_popup_item(components, idx, map_action);
        if out.popup_changed && state.as_mut().popups.top_menu().is_none() {
            let (popped, focus_upd) = {
                let mut ctx = make_ctx(state);
                components.pop_focus_scope(&mut ctx, FocusScopeKind::MenuCascade)
            };
            if popped {
                out.needs_rebuild = true;
                out.a11y_changed = true;
            }
            state.as_mut().apply_update(components, focus_upd, &mut out);
        }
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
    let (upd, transition) = {
        let mut ctx = make_ctx(state);
        components.tick_long_press(&mut ctx, now_ns)
    };
    let shell = state.as_mut();
    shell.apply_capture_transition(transition, None, &mut out);
    shell.apply_update(components, upd, &mut out);
    if shell.desired_cursor() != prev_cursor {
        out.cursor_changed = true;
    }
    out
}

pub fn dispatch_secondary_click<C, S, PK, PM, G>(
    components: &mut Components<C>,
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
        shell.hits.routed_hit_scrolled(event.pos, scrolls)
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
    let mut hit_for_down = None;
    let mut down_cursor = None;
    if event.phase == PointerPhase::Down {
        let hit = {
            let shell = state.as_mut();
            if shell.popups.close_tooltip() {
                out.popup_changed = true;
                out.a11y_changed = true;
                shell.epochs.bump_popup();
            }
            down_cursor = shell.hits.cursor_at(event.pos, scrolls);
            shell.hits.routed_hit_scrolled(event.pos, scrolls)
        };
        if on_down(components, state, &event, &hit, &mut out) {
            return out;
        }
        hit_for_down = hit;
    }
    let is_touch = event.source.is_touch();
    let prev_pressed = components.pressed().cloned();
    let prev_hovered = components.hovered().cloned();
    let (prev_wc, prev_cursor, hit_for_event) = {
        let shell = state.as_mut();
        (
            shell.window_control_states(components),
            shell.desired_cursor(),
            shell.hits.pointer_hit_scrolled(
                event.phase,
                event.pos,
                components.has_capture(),
                scrolls,
                hit_for_down,
            ),
        )
    };
    let (upd, transition) = {
        let mut ctx = make_ctx(state, scrolls);
        components.route_pointer_with_hit_tracked(&mut ctx, event, hit_for_event)
    };
    let next_pressed = components.pressed();
    let next_hovered = components.hovered();
    let pressed_changed = prev_pressed.as_ref() != next_pressed;
    let hovered_changed = prev_hovered.as_ref() != next_hovered;
    let interaction_rebuild = !is_touch
        && ((pressed_changed
            && (prev_pressed.as_ref().is_some_and(|(k, t)| components.target_uses_interaction(k, t))
                || next_pressed.is_some_and(|(k, t)| components.target_uses_interaction(k, t))))
            || (hovered_changed
                && (prev_hovered.as_ref().is_some_and(|(k, t)| components.target_uses_interaction(k, t))
                    || next_hovered.is_some_and(|(k, t)| components.target_uses_interaction(k, t)))));
    let shell = state.as_mut();
    shell.apply_capture_transition(transition, down_cursor, &mut out);
    if shell.window_control_states(components) != prev_wc || interaction_rebuild {
        out.needs_rebuild = true;
        shell.epochs.bump_interaction();
    }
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
    let (prev_wc, prev_cursor) = {
        let shell = state.as_mut();
        if shell.popups.close_tooltip() {
            out.popup_changed = true;
            out.a11y_changed = true;
            shell.epochs.bump_popup();
        }
        (shell.window_control_states(components), shell.desired_cursor())
    };
    cancel_active_capture(components, state, now_ns, &mut out, make_ctx);
    components.route_hover(None);
    let shell = state.as_mut();
    shell.set_hovered_cursor(None);
    if shell.desired_cursor() != prev_cursor {
        out.cursor_changed = true;
    }
    if shell.window_control_states(components) != prev_wc {
        out.needs_rebuild = true;
        shell.pending_full_redraw = true;
        shell.epochs.bump_interaction();
    }
    out
}

pub fn dispatch_component_input<C, S, PK, PM, G>(
    components: &mut Components<C>,
    state: &mut S,
    target_key: &C::Key,
    hit: Option<&RoutedHit<C::Target, C::Key>>,
    rect: Rect,
    input: ComponentInput<'_>,
    make_ctx: impl FnOnce(&mut S) -> C::EventCtx<'_>,
) -> WindowOutcome<C::Msg>
where
    C: Component,
    S: AsMut<WindowShell<PK, PM, G, C::Target, C::Key>>,
{
    let mut out = WindowOutcome::default();
    let upd = {
        let mut ctx = make_ctx(state);
        components.route_input(target_key, &mut ctx, hit, rect, input)
    };
    state.as_mut().apply_update(components, upd, &mut out);
    out
}

pub fn dispatch_accessibility_action<C, S, PK, PM, G>(
    components: &mut Components<C>,
    state: &mut S,
    req: &ActionRequest,
    make_ctx: impl FnOnce(&mut S) -> C::EventCtx<'_>,
) -> WindowOutcome<C::Msg>
where
    C: Component,
    S: AsMut<WindowShell<PK, PM, G, C::Target, C::Key>>,
{
    let upd = {
        let mut ctx = make_ctx(state);
        components.route_accessibility_action(&mut ctx, req)
    };
    let mut out = WindowOutcome::default();
    if let Some(upd) = upd {
        state.as_mut().apply_update(components, upd, &mut out);
    }
    out
}

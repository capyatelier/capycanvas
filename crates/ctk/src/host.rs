use std::collections::HashMap;
use std::fmt::Debug;
use std::hash::Hash;

use accesskit::ActionRequest;
use ctk_scene::Rect;

use crate::component::{Component, ComponentInput, Components};
use crate::dispatch::{Effect, EventResponse, PointerEvent, PointerPhase};
use crate::glass::GlassOwnership;
use crate::hit::{MIN_SCROLLABLE_EXTENT, OwnedHits, RoutedHit, ScrollHitOffset};
use crate::interaction::Interaction;
use crate::motion::{AnimTarget, CompositorMotionState, DirectScrollTarget};
use crate::overlay::stack::{PopupItemSpec, PopupStack};
use crate::style::{MenuStyle, TooltipStyle};
use crate::widget::scrollbar::{ScrollAreaKey, ScrollBinding};
use crate::window_chrome::{
    WindowChromeInteraction, WindowChromeState, WindowCommand, WindowControlButton,
    resolve_window_control_states,
};

#[derive(Clone, Debug)]
pub struct WindowOutcome<Msg> {
    pub messages: Vec<Msg>,
    pub effects: Vec<Effect>,
    pub window_command: Option<WindowCommand>,
    pub needs_rebuild: bool,
    pub glass_changed: bool,
    pub popup_changed: bool,
    pub ime_changed: bool,
    pub a11y_changed: bool,
    pub consumed: bool,
}

impl<Msg> Default for WindowOutcome<Msg> {
    fn default() -> Self {
        Self {
            messages: Vec::new(), effects: Vec::new(), window_command: None,
            needs_rebuild: false, glass_changed: false, popup_changed: false,
            ime_changed: false, a11y_changed: false, consumed: false,
        }
    }
}

pub struct WindowShell<PK, PM, G, T, O> {
    pub hits: OwnedHits<T, O>,
    pub glass: GlassOwnership<G>,
    pub motion: CompositorMotionState,
    pub popups: PopupStack<PK, PM>,
    pub window_chrome: WindowChromeInteraction,
    pub last_viewport: [f32; 2],
    pub last_scale: f32,
    pub next_action_seq: u64,
    pub chrome_rev_counter: u64,
    pub pending_full_redraw: bool,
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
    pub fn new(header_key: O, popup_key: O, window_controls: [T; 3]) -> Self where G: Copy + Eq + Hash {
        Self {
            hits: OwnedHits::new(), glass: GlassOwnership::new(), motion: CompositorMotionState::new(),
            popups: PopupStack::new(), window_chrome: WindowChromeInteraction::new(),
            last_viewport: [1200.0, 900.0], last_scale: 1.0, next_action_seq: 1,
            chrome_rev_counter: 1, pending_full_redraw: true, header_key, popup_key, window_controls,
        }
    }

    pub fn next_action_seq(&mut self) -> u64 { let seq = self.next_action_seq; self.next_action_seq += 1; seq }

    pub fn next_chrome_rev(&mut self) -> u64 where G: Copy + Eq + Hash {
        let rev = self.chrome_rev_counter.max(self.glass.chrome_presented() + 1);
        self.chrome_rev_counter = rev + 1;
        rev
    }

    pub fn settle_moving_glass(&mut self) -> bool where G: Copy + Eq + Hash {
        let handoff = self.next_chrome_rev();
        self.glass.mark_all_moving_settled(handoff)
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
        settled_any
    }

    pub fn window_control_states<C: Component<Key = O, Target = T>>(&self, components: &Components<C>) -> [Interaction; 3]
    where T: PartialEq {
        resolve_window_control_states(|b| components.target_interaction(&self.header_key, &self.window_controls[control_index(b)]))
    }

    pub fn set_window_chrome<C: Component<Key = O, Target = T>>(
        &mut self, components: &mut Components<C>, chrome: WindowChromeState,
    ) -> bool where O: PartialEq, T: PartialEq {
        let changed = self.window_chrome.set_chrome(chrome);
        if changed {
            let (hk, wc) = (&self.header_key, &self.window_controls);
            components.clear_interaction_if(|k, t| {
                k == hk && [WindowControlButton::Minimize, WindowControlButton::Maximize, WindowControlButton::Close]
                    .into_iter().any(|b| !chrome.has_button(b) && t == &wc[control_index(b)])
            });
            self.pending_full_redraw = true;
        }
        changed
    }

    pub fn dismiss_top_popup<C: Component<Key = O>>(&mut self, components: &mut Components<C>) -> bool {
        let (changed, closed) = self.popups.dismiss_top();
        if closed { components.clear_hover_for(&self.popup_key); }
        changed
    }

    pub fn dismiss_all_popups<C: Component<Key = O>>(&mut self, components: &mut Components<C>) -> bool {
        let (menu, tip) = self.popups.dismiss_all();
        if menu { components.clear_hover_for(&self.popup_key); }
        menu || tip
    }

    pub fn popup_pointer_motion<C: Component<Key = O, Target = T>>(
        &mut self, components: &mut Components<C>, make_item: impl FnOnce(usize) -> T, pos: [f32; 2],
    ) -> bool where O: Clone, T: PartialEq {
        if self.popups.menu().is_none() { return false; }
        match self.popups.hit_menu_item(pos) {
            Some(index) => components.set_hover(Some((self.popup_key.clone(), make_item(index)))),
            None => components.clear_hover_for(&self.popup_key),
        }
    }

    pub fn apply_response<C: Component<Key = O>, Msg>(
        &mut self, components: &mut Components<C>, resp: EventResponse<Msg>, out: &mut WindowOutcome<Msg>,
    ) {
        out.messages.extend(resp.messages);
        self.motion.apply_effects(&resp.effects);
        out.effects.extend(resp.effects);
        out.glass_changed |= resp.glass_changed;
        if resp.start_window_move { out.window_command.get_or_insert(WindowCommand::StartMove); }
        out.needs_rebuild |= resp.needs_rebuild;
        out.popup_changed |= resp.popup_changed;
        if resp.popup_changed && self.popups.menu().is_none() { components.clear_hover_for(&self.popup_key); }
        out.ime_changed |= resp.ime_changed;
        out.a11y_changed |= resp.a11y_changed;
        out.consumed |= resp.consumed;
    }

    pub fn activate_popup_item<C: Component<Key = O>, Msg>(
        &mut self, components: &mut Components<C>, index: usize, map_action: impl FnOnce(PM) -> Msg,
    ) -> WindowOutcome<Msg> where PM: Clone {
        let resp = self.popups.activate_menu_item(index, map_action);
        let mut out = WindowOutcome::default();
        self.apply_response(components, resp, &mut out);
        out
    }

    pub fn secondary_click<C: Component<Key = O>, Msg>(
        &mut self, components: &mut Components<C>, pos: [f32; 2], is_drag_region: impl FnOnce(&T) -> bool,
    ) -> WindowOutcome<Msg> {
        let mut out = WindowOutcome::default();
        if self.dismiss_all_popups(components) { out.popup_changed = true; out.a11y_changed = true; }
        self.window_chrome.clear_pending_move();
        if let Some((_, target, _)) = self.hits.hit_test(pos) {
            out.consumed = true;
            if is_drag_region(target) { out.window_command = self.window_chrome.drag_region_secondary_click(pos); }
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    pub fn dispatch_hover<C: Component<Key = O, Target = T>, Msg>(
        &mut self, components: &mut Components<C>, has_active_drag: bool, pos: Option<[f32; 2]>,
        scrolls: &[ScrollHitOffset], style: &TooltipStyle, now_ns: u64,
        tooltip_for: impl FnOnce(&T) -> Option<String>,
    ) -> WindowOutcome<Msg> where O: Clone + PartialEq, T: Clone + PartialEq {
        let mut out = WindowOutcome::default();
        let prev_wc = self.window_control_states(components);
        let prev_hover_owner = components.hovered().map(|(k, _)| k.clone());
        let hover_changed = if self.popups.menu().is_none() {
            let next_hover = pos.filter(|_| !has_active_drag)
                .and_then(|pt| self.hits.hit_test_owned(pt).map(|(_, o, t, _)| (o, t.clone())));
            components.route_hover(next_hover)
        } else {
            components.clear_hover_if(|k, _| k != &self.popup_key)
        };
        let next_hover_owner = components.hovered().map(|(k, _)| k.clone());
        if self.window_control_states(components) != prev_wc {
            out.needs_rebuild = true;
            self.pending_full_redraw = true;
        } else if hover_changed
            && (prev_hover_owner.as_ref().is_some_and(|k| components.owner_uses_interaction(k))
                || next_hover_owner.as_ref().is_some_and(|k| components.owner_uses_interaction(k)))
        {
            out.needs_rebuild = true;
        }
        let Some(pt) = pos.filter(|_| self.popups.menu().is_none() && !has_active_drag) else {
            if self.popups.close_tooltip() { out.popup_changed = true; out.a11y_changed = true; }
            return out;
        };
        let tip = self.hits.hit_test_scrolled(pt, scrolls)
            .and_then(|(_, target, rect)| tooltip_for(target).map(|text| (text, rect)));
        let changed = match tip {
            Some((text, rect)) => self.popups.open_tooltip(text, rect, style, now_ns),
            None => self.popups.close_tooltip(),
        };
        if changed { out.popup_changed = true; out.a11y_changed = true; }
        out
    }

    pub fn hit_probe(&self, points: &[[f32; 2]], scrolls: &[ScrollHitOffset]) -> Vec<Option<String>>
    where T: Debug, O: Clone + Debug {
        points.iter().map(|&pos| {
            self.hits.hit_test_owned_scrolled(pos, scrolls)
                .map(|(_, owner, target, rect)| format!("{owner:?} {target:?} {:?}", rect.to_array()))
        }).collect()
    }

    pub fn direct_scroll_targets(
        &self, scrolls: &HashMap<ScrollAreaKey, ScrollBinding>,
        mut extract: impl FnMut(&T) -> Option<(ScrollAreaKey, f32)>,
        mut offset_of: impl FnMut(ScrollAreaKey) -> f32,
    ) -> Vec<DirectScrollTarget> {
        self.hits.iter().filter_map(|(rect, target)| {
            let (key, max_scroll_y) = extract(target)?;
            if max_scroll_y <= MIN_SCROLLABLE_EXTENT { return None; }
            let binding = scrolls.get(&key)?;
            Some(DirectScrollTarget {
                key, transform_id: binding.transform_id, viewport_rect: *rect,
                offset_y: offset_of(key).clamp(0.0, max_scroll_y), max_scroll_y,
            })
        }).collect()
    }
}

impl<PK, PM, G, T, O> AsMut<Self> for WindowShell<PK, PM, G, T, O> {
    fn as_mut(&mut self) -> &mut Self { self }
}

pub fn cancel_active_capture<C, S, PK, PM, G>(
    components: &mut Components<C>, state: &mut S, event: &PointerEvent, out: &mut WindowOutcome<C::Msg>,
    make_ctx: impl FnOnce(&mut S) -> C::EventCtx<'_>,
) where C: Component, C::Target: Clone + PartialEq, G: Copy + Eq + Hash,
        S: AsMut<WindowShell<PK, PM, G, C::Target, C::Key>> {
    let resp = { let mut ctx = make_ctx(state); components.cancel_capture(&mut ctx, event) };
    let settle = resp.glass_changed;
    state.as_mut().apply_response(components, resp, out);
    if settle { state.as_mut().settle_moving_glass(); }
}

#[allow(clippy::too_many_arguments)]
pub fn open_menu_popup<C, S, PK, PM, G>(
    components: &mut Components<C>, state: &mut S, key: PK, title: String,
    sections: Vec<Vec<PopupItemSpec<PM>>>, anchor: Rect, style: &MenuStyle, input_ns: u64,
    make_ctx: impl FnOnce(&mut S) -> C::EventCtx<'_>,
) -> bool where C: Component, C::Target: Clone + PartialEq, G: Copy + Eq + Hash,
        S: AsMut<WindowShell<PK, PM, G, C::Target, C::Key>> {
    let ev = PointerEvent::cancel([anchor.x, anchor.y], state.as_mut().last_viewport, input_ns);
    let mut scratch = WindowOutcome::default();
    cancel_active_capture(components, state, &ev, &mut scratch, make_ctx);
    let shell = state.as_mut();
    shell.popups.open_menu(key, title, sections, anchor, style, input_ns);
    components.clear_hover_for(&shell.popup_key);
    scratch.glass_changed
}

pub fn close_menu_popup<C, S, PK, PM, G>(
    components: &mut Components<C>, state: &mut S, make_ctx: impl FnOnce(&mut S) -> C::EventCtx<'_>,
) -> (bool, bool) where C: Component, C::Target: Clone + PartialEq, G: Copy + Eq + Hash,
        S: AsMut<WindowShell<PK, PM, G, C::Target, C::Key>> {
    let ev = PointerEvent::cancel([0.0, 0.0], state.as_mut().last_viewport, 0);
    let mut scratch = WindowOutcome::default();
    cancel_active_capture(components, state, &ev, &mut scratch, make_ctx);
    let shell = state.as_mut();
    components.clear_hover_for(&shell.popup_key);
    (shell.popups.close_menu(), scratch.glass_changed)
}

pub fn popup_pointer_click<C, S, PK, PM, G>(
    components: &mut Components<C>, state: &mut S, pos: [f32; 2],
    map_action: impl FnOnce(PM) -> C::Msg, make_ctx: impl FnOnce(&mut S) -> C::EventCtx<'_>,
) -> WindowOutcome<C::Msg>
where C: Component, C::Target: Clone + PartialEq, G: Copy + Eq + Hash, PM: Clone,
      S: AsMut<WindowShell<PK, PM, G, C::Target, C::Key>> {
    if let Some(idx) = state.as_mut().popups.hit_menu_item(pos) {
        return state.as_mut().activate_popup_item(components, idx, map_action);
    }
    let mut out = WindowOutcome::default();
    let (closed, glass_changed) = close_menu_popup(components, state, make_ctx);
    out.glass_changed = glass_changed;
    if closed { out.popup_changed = true; out.a11y_changed = true; out.consumed = true; }
    out
}

pub fn dispatch_pointer_event<C, S, PK, PM, G>(
    components: &mut Components<C>, state: &mut S, scrolls: &[ScrollHitOffset], event: PointerEvent,
    on_down: impl FnOnce(&mut Components<C>, &mut S, &PointerEvent, &Option<(RoutedHit<C::Target, C::Key>, Rect)>, &mut WindowOutcome<C::Msg>) -> bool,
    make_ctx: impl for<'a> FnOnce(&'a mut S, &'a [ScrollHitOffset]) -> C::EventCtx<'a>,
) -> WindowOutcome<C::Msg>
where C: Component, C::Target: Clone + PartialEq, G: Copy + Eq + Hash,
      S: AsMut<WindowShell<PK, PM, G, C::Target, C::Key>> {
    let mut out = WindowOutcome::default();
    let mut hit_for_down = None;
    if event.phase == PointerPhase::Down {
        let hit = {
            let shell = state.as_mut();
            if shell.popups.close_tooltip() { out.popup_changed = true; out.a11y_changed = true; }
            shell.hits.routed_hit_scrolled(event.pos, scrolls)
        };
        if on_down(components, state, &event, &hit, &mut out) { return out; }
        hit_for_down = hit;
    }
    let (prev_wc, hit_for_event) = {
        let shell = state.as_mut();
        (
            shell.window_control_states(components),
            shell.hits.pointer_hit_scrolled(event.phase, event.pos, components.has_capture(), scrolls, hit_for_down),
        )
    };
    let resp = { let mut ctx = make_ctx(state, scrolls); components.route_pointer_with_hit(&mut ctx, event, hit_for_event) };
    let shell = state.as_mut();
    if shell.window_control_states(components) != prev_wc { out.needs_rebuild = true; }
    let settling_glass = resp.glass_changed && matches!(event.phase, PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave);
    shell.apply_response(components, resp, &mut out);
    if settling_glass { shell.settle_moving_glass(); }
    out
}

pub fn dispatch_leave<C, S, PK, PM, G>(
    components: &mut Components<C>, state: &mut S, viewport: [f32; 2], now_ns: u64,
    make_ctx: impl FnOnce(&mut S) -> C::EventCtx<'_>,
) -> WindowOutcome<C::Msg>
where C: Component, C::Target: Clone + PartialEq, G: Copy + Eq + Hash,
      S: AsMut<WindowShell<PK, PM, G, C::Target, C::Key>> {
    let event = PointerEvent::leave(viewport, now_ns);
    let mut out = WindowOutcome::default();
    let prev_wc = {
        let shell = state.as_mut();
        if shell.popups.close_tooltip() { out.popup_changed = true; out.a11y_changed = true; }
        shell.window_control_states(components)
    };
    cancel_active_capture(components, state, &event, &mut out, make_ctx);
    components.route_hover(None);
    let shell = state.as_mut();
    if shell.window_control_states(components) != prev_wc { out.needs_rebuild = true; shell.pending_full_redraw = true; }
    out
}

pub fn dispatch_component_input<C, S, PK, PM, G>(
    components: &mut Components<C>, state: &mut S, target_key: &C::Key,
    hit: Option<&RoutedHit<C::Target, C::Key>>, rect: Rect, input: ComponentInput<'_>,
    make_ctx: impl FnOnce(&mut S) -> C::EventCtx<'_>,
) -> WindowOutcome<C::Msg>
where C: Component, S: AsMut<WindowShell<PK, PM, G, C::Target, C::Key>> {
    let mut out = WindowOutcome::default();
    let resp = { let mut ctx = make_ctx(state); components.route_input(target_key, &mut ctx, hit, rect, input) };
    state.as_mut().apply_response(components, resp, &mut out);
    out
}

pub fn dispatch_accessibility_action<C, S, PK, PM, G>(
    components: &mut Components<C>, state: &mut S, req: &ActionRequest,
    make_ctx: impl FnOnce(&mut S) -> C::EventCtx<'_>,
) -> WindowOutcome<C::Msg>
where C: Component, S: AsMut<WindowShell<PK, PM, G, C::Target, C::Key>> {
    let resp = { let mut ctx = make_ctx(state); components.route_accessibility_action(&mut ctx, req) };
    let mut out = WindowOutcome::default();
    if let Some(resp) = resp { state.as_mut().apply_response(components, resp, &mut out); }
    out
}

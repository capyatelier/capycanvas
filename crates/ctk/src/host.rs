use std::hash::Hash;

use accesskit::{ActionRequest, NodeId};
use ctk_scene::{CursorIcon, Rect};

use crate::component::{Component, ComponentHit, ComponentInput, Components, PointerAdmission};
use crate::dispatch::{CaptureCursorPolicy, CaptureTransition, ContactLane, Effect, PointerEvent, PointerPhase, PointerSource};
use crate::epoch::ShellEpochs;
use crate::focus::FocusScopeKind;
use crate::hit::{OwnedHits, ScrollHitOffset};
use crate::interaction::InteractionSnapshot;
use crate::motion::CompositorMotionState;
use crate::mount::MountId;
use crate::overlay::stack::{PopupItemSpec, PopupStack};
use crate::overlay::{PopupTrigger, TriggerPress};
use crate::pointer::{CURSOR_DEVICES, CursorDecision, CursorDevice, SecondaryClickEvent, allows_hover, resolve_cursor};
use crate::style::{MenuStyle, TooltipStyle};
use crate::text_edit::KeyModifiers;
use crate::update::{Update, UpdateOp};
use crate::widget::ScrollbarPresentation;
use crate::window_chrome::{
    WindowChromeInteraction, WindowChromeState, WindowControlButton,
};

#[derive(Debug)]
pub struct EventOutcome<Op> {
    pub ops: Vec<Op>,
    pub needs_rebuild: bool,
    pub popup_changed: bool,
    pub ime_changed: bool,
    pub a11y_changed: bool,
    pub cursor_changed: bool,
    pub consumed: bool,
    pub suppressed: bool,
    pub surfaces_dismissed: Vec<ctk_scene::SurfaceId>,
}

pub type WindowOutcome<Msg> = EventOutcome<UpdateOp<Msg>>;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScrollbarReveal { mouse: Option<bool>, hovered: Option<crate::ScrollAreaKey>, pointer: Option<[f32; 2]>, shown: Option<(crate::ScrollAreaKey, u64)> }

pub const SCROLLBAR_FADE_DELAY_NS: u64 = 2_000_000_000;
pub const SCROLLBAR_FADE_NS: u64 = 1_000_000_000;

impl ScrollbarReveal {
    pub fn presentation(&self, key: crate::ScrollAreaKey, scrolling: bool) -> Option<ScrollbarPresentation> {
        match self.mouse {
            Some(false) => scrolling.then_some(ScrollbarPresentation::Always),
            Some(true) if scrolling || self.shown.is_some_and(|(shown, _)| shown == key) => Some(ScrollbarPresentation::Always),
            _ => Some(ScrollbarPresentation::Overlay),
        }
    }

    fn reveal(&mut self, now_ns: u64) {
        if let Some(key) = self.hovered.filter(|_| self.mouse == Some(true)) { self.shown = Some((key, now_ns + SCROLLBAR_FADE_DELAY_NS)); }
    }
}

impl<Op> Default for EventOutcome<Op> {
    fn default() -> Self {
        Self {
            ops: Vec::new(),
            needs_rebuild: false,
            popup_changed: false,
            ime_changed: false,
            a11y_changed: false,
            cursor_changed: false,
            consumed: false,
            suppressed: false,
            surfaces_dismissed: Vec::new(),
        }
    }
}

impl<Op> EventOutcome<Op> {
    pub fn merge_changes<Other>(&mut self, other: &EventOutcome<Other>) {
        self.needs_rebuild |= other.needs_rebuild;
        self.popup_changed |= other.popup_changed;
        self.ime_changed |= other.ime_changed;
        self.a11y_changed |= other.a11y_changed;
        self.cursor_changed |= other.cursor_changed;
        self.consumed |= other.consumed;
        self.surfaces_dismissed.extend_from_slice(&other.surfaces_dismissed);
    }
}

impl<Msg> WindowOutcome<Msg> {
    fn observe_popup(&mut self, before: u64, after: u64) {
        self.popup_changed |= after != before;
        self.cursor_changed |= self.popup_changed;
        self.a11y_changed |= self.popup_changed;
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
        self.effects_iter().cloned().collect()
    }
}

#[derive(Clone, Copy)]
struct HoverSample {
    pos: [f32; 2],
    source: Option<PointerSource>,
    modifiers: KeyModifiers,
}

impl HoverSample {
    fn tracks(self, pointer: PointerSource) -> bool {
        self.source.is_none_or(|source| matches!((source, pointer), (PointerSource::Mouse { .. }, PointerSource::Mouse { .. })) || source == pointer)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CaptureCursor { Fixed(Option<PointerSource>, CursorIcon), UnderPointer(PointerSource) }

pub struct WindowShell<PK, PM, T, O> {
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
    cursor_device: Option<CursorDevice>,
    scrollbars: ScrollbarReveal,
    resting_cursors: Vec<(CursorDevice, Option<CursorIcon>)>,
    capture_cursor: Option<CaptureCursor>,
    hover_sample: Option<HoverSample>,
    last_tooltip_key: Option<(T, Option<u64>)>,
    before_interaction: InteractionSnapshot<O, T>,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrimaryInput { Mouse, Touch }

impl<PK, PM, T, O> WindowShell<PK, PM, T, O> {
    pub fn with_primary_input(mut self, input: PrimaryInput) -> Self {
        self.scrollbars.mouse = Some(input == PrimaryInput::Mouse);
        self
    }

    pub fn new(header_key: O, popup_key: O, window_controls: [T; 3], corner_curve: ctk_scene::CornerCurve) -> Self {
        Self {
            motion: CompositorMotionState::new(),
            popups: PopupStack::new(corner_curve),
            window_chrome: WindowChromeInteraction::new(),
            epochs: ShellEpochs::default(),
            last_viewport: [1200.0, 900.0],
            last_scale: 1.0,
            next_action_seq: 1,
            pending_full_redraw: true,
            canvas_cursor_hint: CursorIcon::Default,
            hovered_cursor: None,
            cursor_device: None,
            scrollbars: ScrollbarReveal::default(),
            resting_cursors: Vec::new(),
            capture_cursor: None,
            hover_sample: None,
            last_tooltip_key: None,
            before_interaction: InteractionSnapshot::empty(),
            header_key,
            popup_key,
            window_controls,
        }
    }

    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.motion.set_reduced_motion(reduced);
        self.popups.set_reduced_motion(reduced);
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
                if self.hover_sample.is_some_and(|sample| sample.tracks(event.source)) {
                    self.hover_sample = None;
                    true
                } else { false }
            }
        }
    }

    pub fn scrollbars(&self) -> &ScrollbarReveal { &self.scrollbars }

    pub fn mouse_input(&self) -> Option<bool> { self.scrollbars.mouse }

    pub fn observe_input_device(&mut self, source: PointerSource) -> bool { self.observe_mouse(matches!(source, PointerSource::Mouse { .. })) }

    pub fn observe_wheel(&mut self, now_ns: u64) -> bool {
        let before = self.scrollbars.shown.map(|(key, _)| key);
        let changed = self.observe_mouse(true);
        self.scrollbars.reveal(now_ns);
        changed || before != self.scrollbars.shown.map(|(key, _)| key)
    }

    fn observe_mouse(&mut self, mouse: bool) -> bool {
        let prior = self.scrollbars.mouse.replace(mouse);
        if !mouse { self.scrollbars.shown = None; } else if prior != Some(true) { self.scrollbars.pointer = None; }
        prior != Some(mouse) && (!mouse || prior.is_some())
    }

    pub fn sync_scroll_hover<A: Clone>(&mut self, areas: &crate::hit::ScrollBindings<A>, now_ns: u64) -> bool {
        let pointer = self.hover_sample.map(|sample| sample.pos);
        let reveal = &mut self.scrollbars;
        let before = reveal.shown.map(|(key, _)| key);
        reveal.hovered = pointer.and_then(|pos| areas.hit_test(pos)).map(|(_, key, _)| key);
        if std::mem::replace(&mut reveal.pointer, pointer) != pointer { reveal.reveal(now_ns); }
        if reveal.shown.is_some_and(|(_, until)| now_ns >= until) { reveal.shown = None; }
        before != reveal.shown.map(|(key, _)| key)
    }

    pub fn retained_hover(&self) -> Option<([f32; 2], Option<PointerSource>, KeyModifiers)> {
        self.hover_sample.map(|sample| (sample.pos, sample.source, sample.modifiers))
    }

    pub fn peek_action_seq(&self) -> u64 {
        self.next_action_seq
    }

    pub fn next_action_seq(&mut self) -> u64 {
        let seq = self.next_action_seq;
        self.next_action_seq += 1;
        seq
    }

    pub fn desired_cursor(&self) -> CursorIcon {
        let captured = if let Some(CaptureCursor::Fixed(_, cursor)) = self.capture_cursor { Some(cursor) } else { None };
        resolve_cursor(None, captured, self.hovered_cursor, self.canvas_cursor_hint)
    }

    pub fn cursor_decision(&self) -> CursorDecision {
        let grabbed = self.popups.top_menu().is_some_and(|menu| menu.grab);
        let resting = |hovered| if grabbed { CursorIcon::Default } else { resolve_cursor(None, None, hovered, self.canvas_cursor_hint) };
        let mut decision = CursorDecision::uniform(resting(None));
        let active = self.cursor_device.map(|device| (device, self.desired_cursor()));
        let others = self.resting_cursors.iter().map(|&(device, hovered)| (device, resting(hovered)));
        for (slot, entry) in decision.devices.iter_mut().zip(active.into_iter().chain(others)) {
            *slot = Some(entry);
        }
        decision
    }

    fn focus_cursor_device(&mut self, source: Option<PointerSource>) {
        let Some(device) = source.and_then(CursorDevice::of) else { return };
        let Some(previous) = self.cursor_device.replace(device).filter(|previous| *previous != device) else { return };
        self.resting_cursors.retain(|(known, _)| *known != previous);
        self.resting_cursors.insert(0, (previous, self.hovered_cursor));
        self.hovered_cursor = self.resting_cursors.iter().position(|(known, _)| *known == device)
            .and_then(|index| self.resting_cursors.remove(index).1);
        self.resting_cursors.truncate(CURSOR_DEVICES - 1);
        self.epochs.bump_cursor();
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
        self.set_capture_cursor_mode(cursor.map(|icon| CaptureCursor::Fixed(None, icon)))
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
        [self.popups.next_timer_ns(), components.next_timer_ns(), self.scrollbars.shown.map(|(_, until)| until)].into_iter().flatten().min()
    }

    pub fn apply_capture_transition<Msg>(
        &mut self,
        transition: CaptureTransition,
        down_cursor: Option<CursorIcon>,
        out: &mut WindowOutcome<Msg>,
    ) {
        match transition {
            CaptureTransition::Started(source, policy) => {
                if !allows_hover(source) && self.capture_cursor.is_some() { return; }
                let cursor = match policy {
                    CaptureCursorPolicy::UnderPointer if allows_hover(source) => Some(CaptureCursor::UnderPointer(source)),
                    CaptureCursorPolicy::Fixed(icon) => allows_hover(source).then_some(CaptureCursor::Fixed(Some(source), icon)),
                    _ => down_cursor.or(self.hovered_cursor).map(|icon| CaptureCursor::Fixed(Some(source), icon)),
                };
                out.cursor_changed |= self.set_capture_cursor_mode(cursor);
            }
            CaptureTransition::Released(source) | CaptureTransition::Cancelled(source) => {
                if matches!(transition, CaptureTransition::Cancelled(_)) && self.hover_sample.is_some_and(|s| s.tracks(source)) {
                    out.cursor_changed |= self.set_hovered_cursor(None);
                }
                let owns = match self.capture_cursor {
                    Some(CaptureCursor::Fixed(Some(owner), _)) | Some(CaptureCursor::UnderPointer(owner)) => owner.matches_continuation(source),
                    Some(CaptureCursor::Fixed(None, _)) => true,
                    None => false,
                };
                if owns { out.cursor_changed |= self.set_capture_cursor_mode(None); }
            }
            CaptureTransition::Many(items) => {
                for item in items { self.apply_capture_transition(item, down_cursor, out); }
            }
            CaptureTransition::Unchanged => {}
        }
    }

    fn invalidate_pointer_paint<C, Msg>(&mut self, components: &Components<C>, out: &mut WindowOutcome<Msg>)
    where C: Component<Key = O, Target = T>, O: PartialEq, T: Clone + PartialEq + Hash {
        let mut rebuild = false;
        let (header_key, window_controls, pending_full) = (&self.header_key, &self.window_controls, &mut self.pending_full_redraw);
        let mut check_pair = |owner: &O, target: &T| {
            if owner == header_key && window_controls.contains(target) { *pending_full = true; rebuild = true; }
            else if components.target_uses_interaction(owner, target) { rebuild = true; }
        };
        let (before_hovered, after_hovered) = (self.before_interaction.hovered.as_ref(), components.hovered());
        if before_hovered != after_hovered {
            for (o, t) in before_hovered.into_iter().chain(after_hovered) { check_pair(o, t); }
        }
        fn diff_pairs<'a, O: PartialEq + 'a, T: PartialEq + 'a>(
            before: &[(O, T)], after: impl Iterator<Item = &'a (O, T)> + Clone, check: &mut impl FnMut(&O, &T),
        ) {
            for (o, t) in before { if !after.clone().any(|(ao, at)| ao == o && at == t) { check(o, t); } }
            for (o, t) in after { if !before.iter().any(|(bo, bt)| bo == o && bt == t) { check(o, t); } }
        }
        diff_pairs(&self.before_interaction.pressed, components.pressed_targets(), &mut check_pair);
        diff_pairs(&self.before_interaction.contact, components.contact_targets(), &mut check_pair);
        if rebuild { self.epochs.bump_interaction(); out.needs_rebuild = true; }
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
        components.set_double_click_policy(chrome.double_click);
        components.set_display_density(chrome.display_density);
        components.focus_mut().set_on_screen_keyboard(chrome.insets.keyboard != crate::EdgeInsets::default());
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
        }
        changed
    }

    pub fn close_tooltip(&mut self) -> bool {
        self.last_tooltip_key = None;
        self.popups.close_tooltip()
    }

    pub fn open_tooltip(&mut self, target: T, content: crate::TooltipContent, anchor_rect: Rect, style: &TooltipStyle, now_ns: u64) -> bool {
        let opened = self.popups.open_tooltip(content, anchor_rect, style, now_ns);
        if opened { self.last_tooltip_key = Some((target, None)); }
        opened
    }

    fn reconcile_tooltip_with(&mut self, live: impl FnOnce(&T) -> bool) -> bool {
        !self.popups.has_menu_tooltip() && self.popups.has_active_tooltip()
            && !self.last_tooltip_key.as_ref().is_some_and(|(target, _)| live(target)) && self.close_tooltip()
    }

    fn tooltip_blocked(&self, popups: &[ctk_scene::SurfaceEntry], hits: &OwnedHits<T, O>, target: &T) -> bool where T: PartialEq {
        self.popups.top_menu().is_some()
            || popups.iter().rev()
                .find(|entry| entry.preset == ctk_scene::SurfacePreset::POPUP_MODAL)
                .is_some_and(|entry| hits.surface_of(target) != Some(entry.id))
            || hits.steer_of(target).is_some_and(|opener| popups.iter().any(|entry| entry.preset.is_popup() && entry.steered_by.contains(opener)))
    }

    pub fn reconcile_tooltip<C: Component<Target = T, Key = O>>(&mut self, components: &Components<C>, hits: &OwnedHits<T, O>) -> bool where T: PartialEq {
        let blocked = self.last_tooltip_key.as_ref().is_some_and(|(target, _)| self.tooltip_blocked(components.scene_popups(), hits, target));
        self.reconcile_tooltip_with(|t| !blocked && components.target_is_live(t) && hits.iter().any(|(_, hit)| hit == t))
    }

    pub fn dismiss_all_popups<C: Component<Key = O>>(&mut self, components: &mut Components<C>) -> bool {
        let (menu, tip) = self.popups.dismiss_all();
        self.last_tooltip_key = None;
        if menu {
            components.clear_hover_for(&self.popup_key);
        }
        menu || tip
    }

    pub fn popup_pointer_motion(&mut self, pos: [f32; 2], tooltip_style: &TooltipStyle, now_ns: u64) -> bool
    where PK: Clone, PM: Clone,
    {
        if self.popups.top_menu().is_none() { return false; }
        self.hover_sample = None;
        let changed = self.popups.pointer_moved_at(pos, tooltip_style, now_ns);
        self.set_hovered_cursor(Some(CursorIcon::Default)) || changed
    }

    pub fn apply_update<C: Component<Key = O>, Msg>(
        &mut self,
        components: &mut Components<C>,
        mut upd: Update<Msg>,
        out: &mut WindowOutcome<Msg>,
    ) {
        upd.resolve_initial_focus(components.focus().primary_input());
        let mut had_effects = false;
        let mut had_focus = false;
        for op in upd.ops {
            match &op {
                UpdateOp::Effect(effect) => {
                    self.motion.apply_effects(std::slice::from_ref(effect));
                    had_effects = true;
                }
                UpdateOp::Focus(node) => {
                    if components.focused_node() != Some(*node) && components.set_focus(Some(*node)) {
                        out.needs_rebuild = true;
                    }
                    had_focus = true;
                }
                UpdateOp::InitialTextFocus(_) => unreachable!(),
                UpdateOp::Intent(_) | UpdateOp::Blur(_) | UpdateOp::WindowCommand(_) => {}
            }
            out.ops.push(op);
        }
        if had_effects {
            self.epochs.bump_motion();
        }
        if had_focus || upd.a11y_changed {
            self.epochs.bump_a11y();
            out.a11y_changed = true;
        }
        if upd.rebuild {
            out.needs_rebuild = true;
        }
        if upd.dismiss_menu && self.popups.close_menu() {
            components.clear_hover_for(&self.popup_key);
            (out.popup_changed, out.a11y_changed) = (true, true);
        }
        if upd.ime_changed {
            out.ime_changed = true;
            out.a11y_changed = true;
            out.needs_rebuild = true;
        }
        out.consumed |= upd.consumed;
        out.surfaces_dismissed.extend(upd.surfaces_dismissed);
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
            out.needs_rebuild = true;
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
        tooltip_for: impl FnOnce(&T) -> Option<crate::TooltipContent>,
    ) -> WindowOutcome<Msg>
    where
        O: Clone + PartialEq,
        T: Clone + PartialEq + Hash,
    {
        let mut out = WindowOutcome::default();
        let prev_cursor = self.cursor_decision();
        if let Some(device) = source.and_then(CursorDevice::of).filter(|device| pos.is_none() && self.cursor_device != Some(*device)) {
            self.resting_cursors.retain(|(known, _)| *known != device);
            out.cursor_changed = self.cursor_decision() != prev_cursor;
            return out;
        }
        self.focus_cursor_device(source);
        let effective_pos = self.remember_hover(pos, source, modifiers);
        components.fill_interaction_snapshot(&mut self.before_interaction);
        let menu_open = self.popups.top_menu().is_some();
        let pt = effective_pos.filter(|_| !has_active_drag && self.capture_cursor.is_none());
        let next = pt.and_then(|p| hits.hit_and_cursor(p, scrolls, source)).filter(|(hit, _, _)| components.target_is_live(&hit.target));
        if !menu_open {
            match self.capture_cursor {
                Some(CaptureCursor::UnderPointer(owner)) if source.is_none_or(|s| owner.matches_continuation(s)) =>
                    { self.set_hovered_cursor(effective_pos.and_then(|p| hits.hit_and_cursor(p, scrolls, source)).map(|(_, _, cursor)| cursor)); }
                Some(CaptureCursor::UnderPointer(_)) => {}
                _ if has_active_drag && effective_pos.is_some() => {}
                _ => { self.set_hovered_cursor(next.map(|(_, _, cursor)| cursor)); }
            }
            components.route_hover(next.map(|(hit, _, _)| (hit.owner.clone(), hit.target.clone())));
        } else {
            let grabbed = self.popups.top_menu().is_some_and(|menu| menu.grab);
            if effective_pos.is_some() {
                self.set_hovered_cursor(if grabbed { Some(CursorIcon::Default) } else { next.map(|(_, _, cursor)| cursor) });
            }
            components.clear_hover_if(|k, _| k != &self.popup_key);
        }
        self.invalidate_pointer_paint(components, &mut out);
        out.cursor_changed = self.cursor_decision() != prev_cursor;
        let changed = if menu_open {
            if pt.is_some() || !self.popups.has_menu_tooltip() { self.close_tooltip() } else { false }
        } else if pt.is_none() {
            self.close_tooltip()
        } else if let Some((hit, rect, _)) = next {
            let target = &hit.target;
            if self.tooltip_blocked(components.scene_popups(), hits, target) {
                self.close_tooltip()
            } else {
                let same_target = self.last_tooltip_key.as_ref().is_some_and(|(prev, _)| prev == target);
                if same_target && self.last_tooltip_key.as_ref().is_some_and(|(_, ep)| *ep == Some(tooltip_epoch)) {
                    self.popups.reanchor_tooltip(rect)
                } else {
                    self.last_tooltip_key = Some((target.clone(), Some(tooltip_epoch)));
                    self.popups.derive_tooltip(tooltip_for(target).filter(|tip| !tip.is_empty()).map(|tip| (tip, rect)), same_target, tooltip_style, now_ns)
                }
            }
        } else {
            self.last_tooltip_key = None;
            self.popups.derive_tooltip(None, false, tooltip_style, now_ns)
        };
        if changed {
            out.popup_changed = true;
            out.a11y_changed = true;
        }
        out
    }


}

impl<PK, PM, T, O> AsMut<Self> for WindowShell<PK, PM, T, O> {
    fn as_mut(&mut self) -> &mut Self {
        self
    }
}

fn run_capture_cancel<C, S, PK, PM>(
    components: &mut Components<C>, state: &mut S, out: &mut WindowOutcome<C::Msg>,
    cancel: impl FnOnce(&mut Components<C>, &mut C::EventCtx<'_>) -> (Update<C::Msg>, CaptureTransition),
    make_ctx: impl FnOnce(&mut S) -> C::EventCtx<'_>,
) where C: Component, C::Target: Clone + PartialEq + Hash, S: AsMut<WindowShell<PK, PM, C::Target, C::Key>> {
    components.fill_interaction_snapshot(&mut state.as_mut().before_interaction);
    let (upd, transition) = { let mut ctx = make_ctx(state); cancel(components, &mut ctx) };
    let shell = state.as_mut();
    shell.apply_capture_transition(transition, None, out);
    shell.invalidate_pointer_paint(components, out);
    shell.apply_update(components, upd, out);
}

fn cancel_active_capture_with<C, S, PK, PM>(
    components: &mut Components<C>, state: &mut S, now_ns: u64, window_leave: bool,
    out: &mut WindowOutcome<C::Msg>, make_ctx: impl FnOnce(&mut S) -> C::EventCtx<'_>,
) where C: Component, C::Target: Clone + PartialEq + Hash, S: AsMut<WindowShell<PK, PM, C::Target, C::Key>> {
    run_capture_cancel(components, state, out, |c, ctx| c.cancel_capture_with(ctx, now_ns, window_leave), make_ctx);
}

pub fn cancel_active_capture<C, S, PK, PM>(
    components: &mut Components<C>, state: &mut S, now_ns: u64,
    out: &mut WindowOutcome<C::Msg>, make_ctx: impl FnOnce(&mut S) -> C::EventCtx<'_>,
) where C: Component, C::Target: Clone + PartialEq + Hash, S: AsMut<WindowShell<PK, PM, C::Target, C::Key>> {
    cancel_active_capture_with(components, state, now_ns, false, out, make_ctx);
}

pub fn cancel_press_capture<C, S, PK, PM>(
    components: &mut Components<C>, state: &mut S, press: crate::PressId, now_ns: u64,
    out: &mut WindowOutcome<C::Msg>, make_ctx: impl FnOnce(&mut S) -> C::EventCtx<'_>,
) where C: Component, C::Target: Clone + PartialEq + Hash, S: AsMut<WindowShell<PK, PM, C::Target, C::Key>> {
    run_capture_cancel(components, state, out, |c, ctx| c.cancel_press_now(press, ctx, now_ns), make_ctx);
}

fn cancel_captures_for_menu<C, S, PK, PM>(
    components: &mut Components<C>, state: &mut S, now_ns: u64,
    out: &mut WindowOutcome<C::Msg>, make_ctx: impl FnOnce(&mut S) -> C::EventCtx<'_>,
) where C: Component, C::Target: Clone + PartialEq + Hash, S: AsMut<WindowShell<PK, PM, C::Target, C::Key>> {
    if !components.has_any_press() { return; }
    run_capture_cancel(
        components,
        state,
        out,
        |c, ctx| {
            let presses = c.collect_presses(|press, _| {
                !(c.press_held_for_drag(press) || (c.press_moved(press) && C::has_running_edit(ctx, press)))
            });
            if presses.is_empty() {
                (Update::ignored(), CaptureTransition::Unchanged)
            } else {
                c.cancel_presses_now(&presses, ctx, now_ns)
            }
        },
        make_ctx,
    );
}

pub fn cancel_matching_captures<C, S, PK, PM>(
    components: &mut Components<C>, state: &mut S, now_ns: u64,
    mut matches: impl FnMut(&S, &C::Key, Option<MountId>) -> bool,
    out: &mut WindowOutcome<C::Msg>, make_ctx: impl FnOnce(&mut S) -> C::EventCtx<'_>,
) -> bool
where C: Component, C::Target: Clone + PartialEq + Hash, S: AsMut<WindowShell<PK, PM, C::Target, C::Key>> {
    if !components.has_capture() { return false; }
    let presses = components.matching_captured_presses(|owner, mount| matches(state, owner, mount));
    if presses.is_empty() { return false; }
    run_capture_cancel(components, state, out, |c, ctx| c.cancel_presses_now(&presses, ctx, now_ns), make_ctx);
    true
}

#[allow(clippy::too_many_arguments)]
pub fn open_menu_popup<C, S, PK, PM>(
    components: &mut Components<C>,
    state: &mut S,
    key: PK,
    title: String,
    sections: Vec<Vec<PopupItemSpec<PM>>>,
    anchor: impl Into<crate::overlay::PopupAnchor>,
    style: &MenuStyle,
    input_ns: u64,
    opener: Option<(MountId, Option<NodeId>)>,
    out: &mut WindowOutcome<C::Msg>,
    make_ctx: impl FnOnce(&mut S) -> C::EventCtx<'_>,
) -> bool
where
    C: Component,
    C::Target: Clone + PartialEq + Hash,
    S: AsMut<WindowShell<PK, PM, C::Target, C::Key>>,
{
    cancel_captures_for_menu(components, state, input_ns, out, make_ctx);
    let shell = state.as_mut();
    let had_menu = shell.popups.top_menu().is_some();
    shell.popups.open_menu(key, title, sections, anchor, style, input_ns);
    shell.popups.set_opener(opener);
    shell.last_tooltip_key = None;
    let scope_opener = opener.and_then(|(m, n)| n.map(|id| (m, id)));
    if had_menu {
        components.replace_focus_scope_opener(FocusScopeKind::MenuCascade, scope_opener);
    } else {
        components.push_focus_scope(FocusScopeKind::MenuCascade, scope_opener);
    }
    out.needs_rebuild = true;
    components.clear_hover_for(&shell.popup_key);
    out.popup_changed = true;
    out.a11y_changed = true;
    true
}

pub fn reconcile_closed_menu<C, S, PK, PM>(
    components: &mut Components<C>, state: &mut S, out: &mut WindowOutcome<C::Msg>,
    make_ctx: impl FnOnce(&mut S) -> C::EventCtx<'_>,
) where C: Component, S: AsMut<WindowShell<PK, PM, C::Target, C::Key>> {
    let shell = state.as_mut();
    if shell.popups.top_menu().is_some() || components.focus().active_scope_kind() != FocusScopeKind::MenuCascade { return; }
    components.clear_hover_for(&shell.popup_key);
    let (_, lost) = components.pop_focus_scope(&mut make_ctx(state), FocusScopeKind::MenuCascade);
    out.a11y_changed = true;
    out.needs_rebuild = true;
    state.as_mut().apply_update(components, lost, out);
}

pub fn close_menu_popup<C, S, PK, PM>(
    components: &mut Components<C>,
    state: &mut S,
    now_ns: u64,
    out: &mut WindowOutcome<C::Msg>,
    mut make_ctx: impl FnMut(&mut S) -> C::EventCtx<'_>,
) -> bool
where
    C: Component,
    C::Target: Clone + PartialEq + Hash,
    S: AsMut<WindowShell<PK, PM, C::Target, C::Key>>,
{
    if state.as_mut().popups.top_menu().is_none() {
        return false;
    }
    cancel_captures_for_menu(components, state, now_ns, out, &mut make_ctx);
    let closed = {
        let shell = state.as_mut();
        components.clear_hover_for(&shell.popup_key);
        let closed = shell.popups.close_menu();
        if closed {
            out.popup_changed = true;
            out.a11y_changed = true;
            out.needs_rebuild = true;
        }
        closed
    };
    if closed { reconcile_closed_menu(components, state, out, make_ctx); }
    closed
}

pub struct PressSurfaces {
    press: ctk_scene::SurfacePress,
    popup_state: ctk_scene::PopupPressState,
    decision: ctk_scene::SurfaceDecision,
    had_menu: bool,
}

impl PressSurfaces {
    pub fn before<T, K>(press: &crate::hit::ResolvedPress<'_, T, K>, source: PointerSource, drag_keeps: Option<ctk_scene::SteerKey>, had_menu: bool) -> Option<Self> {
        if !press.allows_surface_dismiss() || press.surfaces().is_empty() { return None; }
        let sp = ctk_scene::SurfacePress::control(press.surface(), press.steer(), source.pointer_kind(), source.is_primary())
            .with_drag_keeps(drag_keeps);
        let popup_state = press.popup_state().clone();
        let decision = ctk_scene::decide_ordinary_surfaces(press.surfaces(), sp, &popup_state);
        Some(Self { press: sp, popup_state, decision, had_menu })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn finish<C: Component, S: AsMut<WindowShell<PK, PM, C::Target, C::Key>>, PK, PM>(
        self, entries: &[ctk_scene::SurfaceEntry], components: &mut Components<C>, state: &mut S, scrolls: &[ScrollHitOffset], source: Option<PointerSource>, all_phases: bool,
        out: &mut WindowOutcome<C::Msg>, mut make_ctx: impl for<'b> FnMut(&'b mut S, &'b [ScrollHitOffset]) -> C::EventCtx<'b>,
    ) {
        let opened_popup = !self.popup_state.shielded
            && ((!self.had_menu && state.as_mut().popups.top_menu().is_some()) || C::opened_popup(&make_ctx(state, scrolls), &out.ops));
        let decision = if opened_popup {
            let d = ctk_scene::decide_ordinary_surfaces(entries, self.press.with_opened_popup(true), &self.popup_state);
            if let Some(source) = source && !d.surface_down.is_empty() { components.clear_tap_dismiss(source); }
            d
        } else {
            self.decision
        };
        let ids = if all_phases { decision.all_surfaces() } else { decision.surface_down };
        let combined = ctk_scene::merge_surface_ids(&decision.popup_down, &ids);
        out.surfaces_dismissed.extend(combined.iter().copied());
    }
}

fn press_menu_trigger_while_open<C, S, PK, PM>(
    components: &mut Components<C>, state: &mut S, press: &crate::hit::ResolvedPress<'_, C::Target, C::Key>, source: PointerSource,
    now_ns: u64, out: &mut WindowOutcome<C::Msg>, make_ctx: impl FnMut(&mut S) -> C::EventCtx<'_>,
) -> bool
where C: Component, C::Target: Clone + PartialEq + Hash, S: AsMut<WindowShell<PK, PM, C::Target, C::Key>> {
    let Some(pressed) = source.is_primary().then(|| press.popup_trigger()).flatten() else { return false };
    let popups = &state.as_mut().popups;
    if popups.menu_generation().is_none() { return false; }
    let open = popups.opener_node().and_then(|node| components.popup_trigger(node)).map(|(_, t)| *t);
    if PopupTrigger::press_while_open(open, Some(pressed)) == TriggerPress::Switch { return false; }
    close_menu_popup(components, state, now_ns, out, make_ctx);
    out.consumed = true;
    true
}

fn switch_popup_trigger<C, S, PK, PM>(
    components: &mut Components<C>,
    state: &mut S,
    (owner, node): (C::Key, NodeId),
    out: &mut WindowOutcome<C::Msg>,
    make_ctx: impl FnOnce(&mut S) -> C::EventCtx<'_>,
) -> bool
where
    C: Component,
    S: AsMut<WindowShell<PK, PM, C::Target, C::Key>>,
{
    components.clear_hover_for(&owner);
    let click = ActionRequest { action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: node, data: None };
    let Some(upd) = components.route_accessibility_action_owned(&mut make_ctx(state), &click, Some(owner), false) else { return false };
    state.as_mut().apply_update(components, upd, out);
    true
}

pub fn hover_popup_group<C, S, PK, PM>(
    components: &mut Components<C>,
    state: &mut S,
    press: &crate::hit::ResolvedPress<'_, C::Target, C::Key>,
    out: &mut WindowOutcome<C::Msg>,
    make_ctx: impl FnOnce(&mut S) -> C::EventCtx<'_>,
) -> bool
where
    C: Component,
    S: AsMut<WindowShell<PK, PM, C::Target, C::Key>>,
{
    let Some(open) = state.as_mut().popups.opener_node().and_then(|node| components.popup_trigger(node)).map(|(_, t)| *t) else { return false };
    let Some(hovered) = press.popup_trigger() else { return false };
    let Some((hit, _)) = press.hit() else { return false };
    if !PopupTrigger::hover_switches(open, hovered) { return false; }
    switch_popup_trigger(components, state, (hit.owner.clone(), hovered.node), out, make_ctx)
}

pub fn step_popup_group<C, S, PK, PM>(
    components: &mut Components<C>,
    state: &mut S,
    key: &crate::KeyPress,
    out: &mut WindowOutcome<C::Msg>,
    make_ctx: impl FnOnce(&mut S) -> C::EventCtx<'_>,
) -> bool
where
    C: Component,
    S: AsMut<WindowShell<PK, PM, C::Target, C::Key>>,
{
    let popups = &state.as_mut().popups;
    let (Some(node), Some(forward)) = (popups.opener_node(), popups.sibling_step(key.keysym)) else { return false };
    let Some((owner, next)) = components.popup_sibling(node, forward).cloned().filter(|(_, t)| t.node != node) else { return false };
    switch_popup_trigger(components, state, (owner, next.node), out, make_ctx)
}

pub fn popup_touch_action<C, S, PK, PM>(
    components: &mut Components<C>, state: &mut S, action: crate::MenuTouchAction, now_ns: u64,
    map_action: impl FnOnce(PM) -> C::Msg, make_ctx: impl FnMut(&mut S) -> C::EventCtx<'_>,
) -> WindowOutcome<C::Msg>
where
    C: Component, C::Target: Clone + PartialEq + Hash, PK: Clone, PM: Clone,
    S: AsMut<WindowShell<PK, PM, C::Target, C::Key>>,
{
    if state.as_mut().popups.top_menu().is_some() { state.as_mut().hover_sample = None; }
    match action {
        crate::MenuTouchAction::Activate { level, row } => {
            let mut consumed = WindowOutcome { consumed: true, ..Default::default() };
            let shell = state.as_mut();
            if level + 1 < shell.popups.depth() && shell.popups.expanded_row(level) == Some(row) { return consumed; }
            if shell.popups.close_to_depth(level + 1) {
                (consumed.popup_changed, consumed.a11y_changed, consumed.needs_rebuild) = (true, true, true);
            }
            let mut out = state.as_mut().activate_popup_item(components, row, map_action);
            out.popup_changed |= consumed.popup_changed;
            out.a11y_changed |= consumed.a11y_changed;
            out.needs_rebuild |= consumed.needs_rebuild;
            reconcile_closed_menu(components, state, &mut out, make_ctx);
            out
        }
        crate::MenuTouchAction::Dismiss => {
            let mut out = WindowOutcome::default();
            if close_menu_popup(components, state, now_ns, &mut out, make_ctx) { out.consumed = true; }
            out
        }
    }
}

pub fn popup_pointer_click<C, S, PK, PM>(
    components: &mut Components<C>, state: &mut S, pos: [f32; 2], now_ns: u64,
    map_action: impl FnOnce(PM) -> C::Msg, make_ctx: impl FnMut(&mut S) -> C::EventCtx<'_>,
) -> WindowOutcome<C::Msg>
where
    C: Component, C::Target: Clone + PartialEq + Hash, PK: Clone, PM: Clone,
    S: AsMut<WindowShell<PK, PM, C::Target, C::Key>>,
{
    let action = match state.as_mut().popups.hit_pane(pos) {
        Some((level, Some(row))) => crate::MenuTouchAction::Activate { level, row },
        Some((_, None)) => {
            if state.as_mut().popups.top_menu().is_some() { state.as_mut().hover_sample = None; }
            return WindowOutcome { consumed: true, ..Default::default() };
        }
        None => crate::MenuTouchAction::Dismiss,
    };
    popup_touch_action(components, state, action, now_ns, map_action, make_ctx)
}

pub struct TimerDispatch<Msg> {
    pub gestures: Vec<(PointerSource, WindowOutcome<Msg>)>,
    pub general: WindowOutcome<Msg>,
}

pub fn dispatch_timers<C, S, PK, PM>(
    components: &mut Components<C>, state: &mut S, now_ns: u64, tooltip_style: &TooltipStyle,
    make_ctx: impl FnOnce(&mut S) -> C::EventCtx<'_>,
) -> TimerDispatch<C::Msg>
where C: Component, C::Target: Clone + PartialEq + Hash, S: AsMut<WindowShell<PK, PM, C::Target, C::Key>> {
    let mut general = WindowOutcome::default();
    let prev_cursor = {
        let shell = state.as_mut();
        if shell.reconcile_tooltip_with(|t| components.target_is_live(t)) || shell.popups.tick_tooltip(now_ns, tooltip_style) {
            (general.popup_changed, general.a11y_changed) = (true, true);
        }
        shell.cursor_decision()
    };
    components.fill_interaction_snapshot(&mut state.as_mut().before_interaction);
    let (fired, idle_scroll) = {
        let mut ctx = make_ctx(state);
        (components.tick_gesture(&mut ctx, now_ns), components.release_idle_scroll(&mut ctx, now_ns))
    };
    let shell = state.as_mut();
    let mut gestures = Vec::with_capacity(fired.len());
    for tick in fired {
        let mut out = WindowOutcome::default();
        shell.apply_capture_transition(tick.transition, None, &mut out);
        shell.apply_update(components, tick.update, &mut out);
        gestures.push((tick.source, out));
    }
    shell.invalidate_pointer_paint(components, &mut general);
    shell.apply_update(components, idle_scroll, &mut general);
    let due = components.take_due(now_ns);
    shell.apply_update(components, due, &mut general);
    if shell.cursor_decision() != prev_cursor { general.cursor_changed = true; }
    TimerDispatch { gestures, general }
}

pub fn dispatch_secondary_click<C, S, PK, PM>(
    components: &mut Components<C>,
    press: crate::hit::ResolvedPress<'_, C::Target, C::Key>,
    state: &mut S,
    event: SecondaryClickEvent,
    allows_window_menu: impl FnOnce(&S) -> bool,
    mut make_ctx: impl for<'a> FnMut(&'a mut S, &'a [ScrollHitOffset]) -> C::EventCtx<'a>,
) -> WindowOutcome<C::Msg>
where
    C: Component,
    C::Target: Clone + PartialEq + Hash,
    S: AsMut<WindowShell<PK, PM, C::Target, C::Key>>,
{
    let mut out = WindowOutcome::default();
    if components.matches_capture_in(ContactLane::of(event.source), event.source) {
        out.consumed = true;
        return out;
    }
    components.clear_double_click();
    if press.kind() == crate::hit::PressHitKind::Blocker { return out; }
    let hit = press.hit();
    if hit.is_some_and(|(h, _)| !components.target_is_live(&h.target)) { return out; }
    let surface_check = PressSurfaces::before(&press, event.source, None, state.as_mut().popups.top_menu().is_some());
    {
        let shell = state.as_mut();
        if shell.close_tooltip() { (out.popup_changed, out.a11y_changed) = (true, true); }
        shell.window_chrome.clear_pending_move();
        if allows_hover(event.source) { shell.remember_hover(Some(event.pos), Some(event.source), event.modifiers); }
    }
    let Some((routed, rect)) = hit else { return out };
    if press.is_caption() && allows_window_menu(&*state) {
        out.consumed = true;
        if let Some(cmd) = state.as_mut().window_chrome.drag_region_secondary_click(event.pos) {
            out.ops.push(UpdateOp::WindowCommand(cmd));
        }
        if let Some(ps) = surface_check { out.surfaces_dismissed.extend(ps.decision.all_surfaces().iter().copied()); }
        return out;
    }
    let upd = {
        let mut ctx = make_ctx(state, press.scrolls());
        components.route_input(&routed.owner, &mut ctx, Some(routed), rect, ComponentInput::SecondaryClick(event))
    };
    state.as_mut().apply_update(components, upd, &mut out);
    if let Some(ps) = surface_check { ps.finish(press.surfaces(), components, state, press.scrolls(), None, true, &mut out, make_ctx); }
    out
}

pub fn dispatch_pointer_event<C, S, PK, PM>(
    components: &mut Components<C>,
    press: crate::hit::ResolvedPress<'_, C::Target, C::Key>,
    state: &mut S,
    event: PointerEvent,
    mut make_ctx: impl for<'a> FnMut(&'a mut S, &'a [ScrollHitOffset]) -> C::EventCtx<'a>,
) -> WindowOutcome<C::Msg>
where
    C: Component,
    C::Target: Clone + PartialEq + Hash,
    S: AsMut<WindowShell<PK, PM, C::Target, C::Key>>,
{
    let mut out = WindowOutcome::default();
    let event = event
        .with_policy(components.gesture_policy())
        .with_double_click(components.double_click_policy())
        .with_display_density(components.display_density());
    let (hits, scrolls) = (press.hits(), press.scrolls());
    let lane = ContactLane::of(event.source);
    let down = event.phase == PointerPhase::Down;
    let needs_hit = down
        || (components.has_lane_capture(lane) && matches!(event.phase, PointerPhase::Move | PointerPhase::Up));
    let current = needs_hit.then(|| press.hit_and_cursor()).flatten();
    let risk = if down && event.source.is_touch() {
        let ctx = make_ctx(state, scrolls);
        C::touch_risk(&ctx, current.as_ref().map(|(h, _, _)| &h.target))
    } else {
        crate::TouchRisk::Standard
    };
    match components.admit_pointer(&event, risk) {
        PointerAdmission::Suppress => {
            out.suppressed = true;
            return out;
        }
        PointerAdmission::PenCancelTouch => {
            if components.has_lane_contact(ContactLane::Touch) {
                components.fill_interaction_snapshot(&mut state.as_mut().before_interaction);
                let (cancel_upd, cancel_tr) = {
                    let mut ctx = make_ctx(state, scrolls);
                    components.interrupt_touch(&mut ctx, hits, scrolls, event.now_ns, event.palm().paired_control, current.map(|(leaf, _, _)| leaf))
                };
                let shell = state.as_mut();
                shell.apply_capture_transition(cancel_tr, None, &mut out);
                shell.invalidate_pointer_paint(components, &mut out);
                shell.apply_update(components, cancel_upd, &mut out);
            }
        }
        PointerAdmission::Allow => {}
    }
    let preserve_pointer_chrome = components.is_background_touch(&event)
        || components.is_exclusive_secondary_touch(&event)
        || event.waits_for_slop();
    if down && current.is_some_and(|(h, _, _)| !components.target_is_live(&h.target)) { return out; }
    let hit = current.map(|(routed, rect, _)| (routed.clone(), rect));
    let cursor = current.map(|(_, _, cursor)| cursor);
    let shell = state.as_mut();
    let prev_cursor = shell.cursor_decision();
    if !preserve_pointer_chrome {
        shell.focus_cursor_device(Some(event.source));
    }
    let cancelled_hover = if preserve_pointer_chrome { false } else { shell.remember_pointer_position(&event) };
    let had_menu = shell.popups.top_menu().is_some();
    let marked_pair = down && press.is_live_adjustment() && (event.waits_for_slop() || components.has_other_live_adjustment(event.source));
    if marked_pair { components.clear_adjustment_tap_dismiss(); }
    let mut tap_dismiss = Vec::new();
    let mut surface_check = None;
    if down && !preserve_pointer_chrome {
        if shell.close_tooltip() {
            out.popup_changed = true;
            out.a11y_changed = true;
        }
        if press_menu_trigger_while_open(components, state, &press, event.source, event.now_ns, &mut out, |s| make_ctx(s, &[])) {
            components.clear_double_click();
            out.cursor_changed |= state.as_mut().cursor_decision() != prev_cursor;
            return out;
        }
        if press.kind() == crate::hit::PressHitKind::Control && !marked_pair {
            let drag_keeps = event.source.is_primary()
                .then(|| hit.as_ref().and_then(|(routed, rect)| {
                    let ctx = make_ctx(state, scrolls);
                    C::gesture_offers(&ctx, &routed.target, &event, *rect).drag_keeps
                }))
                .flatten();
            if let Some(ps) = PressSurfaces::before(&press, event.source, drag_keeps, had_menu) {
                tap_dismiss = ps.decision.surface_up.to_vec();
                surface_check = Some(ps);
            }
        }
    }
    let press_id = match event.phase {
        PointerPhase::Down => Some(event.press_or_alloc()),
        _ => event.press_id().or_else(|| components.active_press(event.source)),
    };
    let event = event.with_press_id(press_id).with_live_adjustment(press.is_live_adjustment());
    components.fill_interaction_snapshot(&mut state.as_mut().before_interaction);
    let (source, phase) = (event.source, event.phase);
    let (upd, transition) = {
        let mut ctx = make_ctx(state, scrolls);
        components.route_mounted_pointer_with_dismiss(&mut ctx, hits, scrolls, event, hit, tap_dismiss)
    };
    let pressed_cursor = press_id.and_then(|press| components.pressed_of(press))
        .filter(|(owner, target)| current.is_none_or(|(hit, _, _)| (&hit.owner, &hit.target) != (owner, target)))
        .and_then(|(owner, target)| hits.declared_cursor(owner, target, source)).or(cursor);
    let shell = state.as_mut();
    let follow = matches!(shell.capture_cursor, Some(CaptureCursor::UnderPointer(owner)) if owner.matches_continuation(source));
    let under_pointer = transition.started_under_pointer();
    shell.apply_capture_transition(transition, pressed_cursor, &mut out);
    if under_pointer
        || (follow && matches!(phase, PointerPhase::Move | PointerPhase::Up))
    {
        shell.set_hovered_cursor(cursor);
    }
    if cancelled_hover {
        shell.set_hovered_cursor(None);
        components.route_hover(None);
    }
    shell.invalidate_pointer_paint(components, &mut out);
    if shell.cursor_decision() != prev_cursor {
        out.cursor_changed = true;
    }
    shell.apply_update(components, upd, &mut out);
    if let Some(ps) = surface_check {
        ps.finish(press.surfaces(), components, state, scrolls, Some(source), false, &mut out, make_ctx);
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EdgeClaim {
    pub source: PointerSource,
    pub axis: crate::GestureAxis,
    pub revision: u64,
    pub grip_binding: u64,
    pub down_pos: [f32; 2],
    pub down_ns: u64,
    pub pos: [f32; 2],
    pub input_ns: u64,
}

#[allow(clippy::too_many_arguments)]
pub fn dispatch_bound_pointer_begin<C, S, PK, PM>(
    components: &mut Components<C>,
    hits: &OwnedHits<C::Target, C::Key>,
    state: &mut S,
    scrolls: &[ScrollHitOffset],
    claim: EdgeClaim,
    viewport: [f32; 2],
    now_ns: u64,
    binding: ComponentHit<C>,
    mut make_ctx: impl for<'a> FnMut(&'a mut S, &'a [ScrollHitOffset]) -> C::EventCtx<'a>,
) -> WindowOutcome<C::Msg>
where
    C: Component,
    C::Target: Clone + PartialEq + Hash,
    S: AsMut<WindowShell<PK, PM, C::Target, C::Key>>,
{
    let mut out = WindowOutcome::default();
    let lane = ContactLane::of(claim.source);
    if !components.target_is_live(&binding.0.target) || components.has_lane_capture(lane) {
        return out;
    }
    let press = crate::PressId::alloc(claim.source);
    let make = |phase, pos, device_ns| {
        let mut ev = PointerEvent::from_source(claim.source, phase, pos, viewport, now_ns)
            .with_press_id(Some(press))
            .with_device_ns(device_ns)
            .with_policy(components.gesture_policy())
            .with_double_click(components.double_click_policy())
            .with_display_density(components.display_density());
        ev.gesture = Some(contact_gestures::Intent::Drag(claim.axis));
        ev
    };
    let (down, moved) = (make(PointerPhase::Down, claim.down_pos, claim.down_ns), make(PointerPhase::Move, claim.pos, claim.input_ns));
    let shell = state.as_mut();
    let prev_cursor = shell.cursor_decision();
    shell.focus_cursor_device(Some(claim.source));
    let _ = shell.remember_pointer_position(&moved);
    if shell.close_tooltip() {
        out.popup_changed = true;
        out.a11y_changed = true;
    }
    components.fill_interaction_snapshot(&mut shell.before_interaction);
    components.observe_press_motion(press, &down);
    let (mut upd, mut transition) = {
        let mut ctx = make_ctx(state, scrolls);
        components.route_pointer_tracked(&mut ctx, Some((hits, scrolls)), down, Some(binding.clone()), Vec::new())
    };
    if components.has_press_capture(press) {
        components.observe_press_motion(press, &moved);
        let (step, next_tr) = {
            let mut ctx = make_ctx(state, scrolls);
            components.route_pointer_tracked(&mut ctx, Some((hits, scrolls)), moved, None, Vec::new())
        };
        upd.merge(step);
        transition.merge(next_tr);
    }
    let cursor = hits.declared_cursor(&binding.0.owner, &binding.0.target, claim.source);
    let shell = state.as_mut();
    shell.apply_capture_transition(transition, cursor, &mut out);
    shell.invalidate_pointer_paint(components, &mut out);
    if shell.cursor_decision() != prev_cursor { out.cursor_changed = true; }
    shell.apply_update(components, upd, &mut out);
    out
}

pub fn dispatch_leave<C, S, PK, PM>(
    components: &mut Components<C>,
    state: &mut S,
    _viewport: [f32; 2],
    now_ns: u64,
    make_ctx: impl FnOnce(&mut S) -> C::EventCtx<'_>,
) -> WindowOutcome<C::Msg>
where
    C: Component,
    C::Target: Clone + PartialEq + Hash,
    S: AsMut<WindowShell<PK, PM, C::Target, C::Key>>,
{
    let mut out = WindowOutcome::default();
    let prev_cursor = {
        let shell = state.as_mut();
        if shell.close_tooltip() {
            out.popup_changed = true;
            out.a11y_changed = true;
        }
        shell.cursor_decision()
    };
    cancel_active_capture_with(components, state, now_ns, true, &mut out, make_ctx);
    components.clear_double_click();
    components.fill_interaction_snapshot(&mut state.as_mut().before_interaction);
    components.route_hover(None);
    let shell = state.as_mut();
    shell.hover_sample = None;
    shell.set_hovered_cursor(None);
    if shell.cursor_decision() != prev_cursor {
        out.cursor_changed = true;
    }
    shell.invalidate_pointer_paint(components, &mut out);
    out
}

pub fn dispatch_wheel<C, S, PK, PM>(
    components: &mut Components<C>,
    state: &mut S,
    hits: &OwnedHits<C::Target, C::Key>,
    input: &crate::ScrollInput,
    scrolls: &[ScrollHitOffset],
    make_ctx: impl for<'a> FnOnce(&'a mut S, &'a [ScrollHitOffset]) -> C::EventCtx<'a>,
) -> WindowOutcome<C::Msg>
where
    C: Component,
    C::Target: Clone + PartialEq + Hash,
    S: AsMut<WindowShell<PK, PM, C::Target, C::Key>>,
{
    let mut out = WindowOutcome::default();
    components.clear_double_click();
    let routed = components.route_wheel(&mut make_ctx(state, scrolls), hits, scrolls, input);
    if let Some(upd) = routed { state.as_mut().apply_update(components, upd, &mut out); }
    out
}

#[allow(clippy::too_many_arguments)]
pub fn dispatch_component_input<C, S, PK, PM>(
    components: &mut Components<C>,
    state: &mut S,
    target_key: &C::Key,
    hit: Option<ComponentHit<C>>,
    input: ComponentInput<'_, C::Target, C::Key>,
    scrolls: &[ScrollHitOffset],
    now_ns: u64,
    mut make_ctx: impl for<'a> FnMut(&'a mut S, &'a [ScrollHitOffset]) -> C::EventCtx<'a>,
) -> WindowOutcome<C::Msg>
where
    C: Component,
    C::Target: Clone + PartialEq + Hash,
    S: AsMut<WindowShell<PK, PM, C::Target, C::Key>>,
{
    let before = state.as_mut().popups.content_rev();
    let mut out = WindowOutcome::default();
    let mut upd = {
        let mut ctx = make_ctx(state, scrolls);
        let (hit, rect) = hit.as_ref().map_or((None, Rect::ZERO), |(hit, rect)| (Some(hit), *rect));
        components.route_input(target_key, &mut ctx, hit, rect, input)
    };
    if upd.capture == crate::dispatch::CaptureAction::Release {
        let presses = components.matching_captured_presses(|owner, _| owner == target_key);
        if !presses.is_empty() {
            components.fill_interaction_snapshot(&mut state.as_mut().before_interaction);
            let (cancel_upd, transition) = {
                let mut ctx = make_ctx(state, scrolls);
                components.cancel_presses_now(&presses, &mut ctx, now_ns)
            };
            upd.merge(cancel_upd);
            let shell = state.as_mut();
            shell.apply_capture_transition(transition, None, &mut out);
            shell.invalidate_pointer_paint(components, &mut out);
        }
    }
    state.as_mut().apply_update(components, upd, &mut out);
    out.observe_popup(before, state.as_mut().popups.content_rev());
    out
}

pub fn dispatch_accessibility_action<C, S, PK, PM>(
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
    S: AsMut<WindowShell<PK, PM, C::Target, C::Key>>,
{
    let before = state.as_mut().popups.content_rev();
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
    out.observe_popup(before, state.as_mut().popups.content_rev());
    let invokes = out.ops.iter().any(|op| matches!(op, UpdateOp::Intent(_) | UpdateOp::WindowCommand(_)));
    out.a11y_changed |= invokes;
    out.needs_rebuild |= invokes || out.last_focus().is_some_and(|node| {
        components.render_owner_of(node).is_some_and(|owner| components.owner_uses_interaction(&owner))
    });
    out
}

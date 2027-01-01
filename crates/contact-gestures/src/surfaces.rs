use std::cmp::Reverse;
use std::sync::Arc;

use crate::TapDevice;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SurfaceOwner { Session, Menu, Popover }

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SurfaceId { pub owner: SurfaceOwner, pub value: u64 }

impl SurfaceId {
    pub const fn new(owner: SurfaceOwner, value: u64) -> Self { Self { owner, value } }
    pub const fn session(value: u64) -> Self { Self::new(SurfaceOwner::Session, value) }
    pub const fn menu(value: u64) -> Self { Self::new(SurfaceOwner::Menu, value) }
    pub const fn popover(value: u64) -> Self { Self::new(SurfaceOwner::Popover, value) }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SteerKey(pub u64);

impl SteerKey {
    pub const EMPTY: Self = Self(0);
    pub const fn is_empty(self) -> bool { self.0 == 0 }
    pub const fn hashed(domain: u8, bytes: &[u8]) -> Self {
        let mut h = (0xcbf2_9ce4_8422_2325u64 ^ (domain as u64)).wrapping_mul(0x1000_0000_01b3);
        let mut i = 0;
        while i < bytes.len() {
            h = (h ^ (bytes[i] as u64)).wrapping_mul(0x1000_0000_01b3);
            i += 1;
        }
        Self(if h == 0 { 1 } else { h })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SteerTarget { pub key: SteerKey, pub yields_to_popup: bool }

impl SteerTarget {
    pub const fn keep(key: SteerKey) -> Self { Self { key, yields_to_popup: false } }
    pub const fn yield_to_popup(key: SteerKey) -> Self { Self { key, yields_to_popup: true } }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SteerKeys { keys: [SteerKey; 3], len: u8 }

impl SteerKeys {
    pub const EMPTY: Self = Self { keys: [SteerKey::EMPTY; 3], len: 0 };
    pub const fn one(a: SteerKey) -> Self {
        Self { keys: [a, SteerKey::EMPTY, SteerKey::EMPTY], len: if a.is_empty() { 0 } else { 1 } }
    }
    pub const fn two(a: SteerKey, b: SteerKey) -> Self {
        let mut out = Self::EMPTY;
        out.push(a);
        out.push(b);
        out
    }
    pub const fn three(a: SteerKey, b: SteerKey, c: SteerKey) -> Self {
        let mut out = Self::two(a, b);
        out.push(c);
        out
    }
    pub const fn push(&mut self, key: SteerKey) {
        if key.is_empty() || self.contains(key) { return; }
        assert!((self.len as usize) < self.keys.len(), "SteerKeys capacity exceeded");
        self.keys[self.len as usize] = key;
        self.len += 1;
    }
    pub const fn contains(&self, key: SteerKey) -> bool {
        if key.is_empty() { return false; }
        let mut i = 0;
        while i < self.len as usize {
            if self.keys[i].0 == key.0 { return true; }
            i += 1;
        }
        false
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DismissPhase { Down, Up }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SurfacePreset {
    Explicit,
    BlocksMouseAndFinger,
    BlocksAll,
    Passes,
    PenAtPress,
    AtPress,
    Popup { blocks_canvas: bool, shields_below: bool, yields_to_trigger: bool, pen_with_adjustment: bool },
}

impl SurfacePreset {
    pub const POPUP_MENU: Self = Self::Popup { blocks_canvas: true, shields_below: true, yields_to_trigger: true, pen_with_adjustment: false };
    pub const POPUP_MODAL: Self = Self::Popup { blocks_canvas: true, shields_below: true, yields_to_trigger: false, pen_with_adjustment: false };
    pub const POPUP_PASS_THROUGH: Self = Self::Popup { blocks_canvas: false, shields_below: true, yields_to_trigger: false, pen_with_adjustment: false };
    pub const POPUP_PREVIEW: Self = Self::Popup { blocks_canvas: false, shields_below: false, yields_to_trigger: false, pen_with_adjustment: false };

    pub const fn allow_pen_with_adjustment(self) -> Self {
        match self {
            Self::Popup { blocks_canvas: true, shields_below: true, yields_to_trigger: false, .. } => {
                Self::Popup { blocks_canvas: true, shields_below: true, yields_to_trigger: false, pen_with_adjustment: true }
            }
            other => other,
        }
    }
    pub const fn allows_pen_with_adjustment(self) -> bool {
        matches!(self, Self::Popup { blocks_canvas: true, shields_below: true, yields_to_trigger: false, pen_with_adjustment: true })
    }
    pub const fn is_modal_popup(self) -> bool {
        matches!(self, Self::Popup { blocks_canvas: true, shields_below: true, yields_to_trigger: false, .. })
    }

    pub const fn is_popup(self) -> bool { matches!(self, Self::Popup { .. }) }
    pub const fn closes_outside(self) -> bool { !matches!(self, Self::Explicit) }
    pub const fn shields_below(self) -> bool { matches!(self, Self::Popup { shields_below: true, .. }) }
    pub const fn yields_to_trigger(self) -> bool { matches!(self, Self::Popup { yields_to_trigger: true, .. }) }

    pub const fn timing(self, pointer: TapDevice) -> DismissPhase {
        match (self, pointer) {
            (Self::AtPress, _) | (Self::PenAtPress, TapDevice::Mouse | TapDevice::Pen) => DismissPhase::Down,
            (Self::BlocksMouseAndFinger | Self::BlocksAll | Self::Passes | Self::Popup { .. }, TapDevice::Mouse) => DismissPhase::Down,
            _ => DismissPhase::Up,
        }
    }
    pub const fn blocks_canvas(self, pointer: TapDevice) -> bool {
        match self {
            Self::Explicit | Self::Passes | Self::AtPress => false,
            Self::BlocksMouseAndFinger | Self::PenAtPress => matches!(pointer, TapDevice::Mouse | TapDevice::Touch),
            Self::BlocksAll => true,
            Self::Popup { blocks_canvas, .. } => blocks_canvas,
        }
    }
    pub const fn pending_touch_chord(self) -> bool {
        matches!(self, Self::BlocksMouseAndFinger | Self::BlocksAll | Self::PenAtPress)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SurfaceEntry {
    pub id: SurfaceId,
    pub parent: Option<SurfaceId>,
    pub preset: SurfacePreset,
    pub steered_by: SteerKeys,
}

impl SurfaceEntry {
    pub const fn new(id: SurfaceId, preset: SurfacePreset) -> Self {
        Self { id, parent: None, preset, steered_by: SteerKeys::EMPTY }
    }
    pub const fn with_parent(mut self, parent: SurfaceId) -> Self { self.parent = Some(parent); self }
    pub const fn with_steered_by(mut self, steered_by: SteerKeys) -> Self { self.steered_by = steered_by; self }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfacePressTarget {
    Canvas,
    Control {
        surface: Option<SurfaceId>,
        steer: Option<SteerTarget>,
        menu_trigger: bool,
        drag_keeps: Option<SteerKey>,
        opened_popup: bool,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct PopupPressState {
    pub shielded: bool,
    retired: Option<Arc<[SurfaceId]>>,
    closed_down: Option<Arc<[SurfaceId]>>,
    candidates: Option<Arc<[SurfaceId]>>,
}

impl PopupPressState {
    pub const NONE: Self = Self { shielded: false, retired: None, closed_down: None, candidates: None };
    pub fn retired(&self) -> &[SurfaceId] { self.retired.as_deref().unwrap_or(&[]) }
    pub fn closed_down(&self) -> &[SurfaceId] { self.closed_down.as_deref().unwrap_or(&[]) }
    pub fn candidates(&self) -> &[SurfaceId] { self.candidates.as_deref().unwrap_or(&[]) }
    pub fn without_dismissals(mut self) -> Self { self.closed_down = None; self.candidates = None; self }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SurfacePress {
    pub target: SurfacePressTarget,
    pub pointer: TapDevice,
    pub primary: bool,
}

impl SurfacePress {
    pub const fn canvas(pointer: TapDevice) -> Self {
        Self { target: SurfacePressTarget::Canvas, pointer, primary: true }
    }
    pub const fn control(surface: Option<SurfaceId>, steer: Option<SteerTarget>, pointer: TapDevice, primary: bool) -> Self {
        Self {
            target: SurfacePressTarget::Control { surface, steer, menu_trigger: false, drag_keeps: None, opened_popup: false },
            pointer,
            primary,
        }
    }
    pub fn with_menu_trigger(mut self, is_trigger: bool) -> Self {
        if let SurfacePressTarget::Control { menu_trigger, .. } = &mut self.target { *menu_trigger = is_trigger; }
        self
    }
    pub fn with_drag_keeps(mut self, key: Option<SteerKey>) -> Self {
        if let SurfacePressTarget::Control { drag_keeps, .. } = &mut self.target { *drag_keeps = key; }
        self
    }
    pub fn with_opened_popup(mut self, opened: bool) -> Self {
        if let SurfacePressTarget::Control { opened_popup, .. } = &mut self.target { *opened_popup = opened; }
        self
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PopupDecision {
    pub down: Arc<[SurfaceId]>,
    pub up: Arc<[SurfaceId]>,
    pub blocks_target: bool,
    pub state: PopupPressState,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SurfaceDecision {
    pub popup_down: Arc<[SurfaceId]>,
    pub popup_up: Arc<[SurfaceId]>,
    pub surface_down: Arc<[SurfaceId]>,
    pub surface_up: Arc<[SurfaceId]>,
    pub blocking_after_down: Arc<[SurfaceId]>,
    pub blocks_target: bool,
    pub blocks_canvas: bool,
    pub pending_touch_chord: bool,
}

impl SurfaceDecision {
    pub fn is_empty(&self) -> bool {
        self.popup_down.is_empty() && self.popup_up.is_empty()
            && self.surface_down.is_empty() && self.surface_up.is_empty()
            && self.blocking_after_down.is_empty()
            && !self.blocks_target && !self.blocks_canvas
    }
    pub fn all_popups(&self) -> Arc<[SurfaceId]> { merge_surface_ids(&self.popup_down, &self.popup_up) }
    pub fn all_surfaces(&self) -> Arc<[SurfaceId]> { merge_surface_ids(&self.surface_down, &self.surface_up) }
}

fn arc_ids(ids: Vec<SurfaceId>) -> Arc<[SurfaceId]> {
    if ids.is_empty() { Arc::default() } else { Arc::from(ids) }
}

fn arc_opt(ids: Vec<SurfaceId>) -> Option<Arc<[SurfaceId]>> {
    (!ids.is_empty()).then(|| Arc::from(ids))
}

fn ancestor_depth(entries: &[SurfaceEntry], mut index: usize) -> usize {
    let mut depth = 0;
    while let Some(pid) = entries[index].parent
        && let Some(pi) = entries.iter().position(|e| e.id == pid)
        && depth < entries.len()
    {
        depth += 1;
        index = pi;
    }
    depth
}

fn order_children_first(entries: &[SurfaceEntry], ids: &mut [SurfaceId]) {
    ids.sort_by_key(|&id| {
        entries.iter().position(|e| e.id == id).map_or(
            (Reverse(0), Reverse(0)),
            |i| (Reverse(ancestor_depth(entries, i)), Reverse(i)),
        )
    });
}

fn collect_closing(entries: &[SurfaceEntry], keep: impl Fn(&SurfaceEntry) -> bool) -> Vec<usize> {
    let mut kept: Vec<bool> = entries.iter().map(|e| !e.preset.closes_outside() || keep(e)).collect();
    while (0..entries.len()).fold(false, |mut changed, i| {
        if kept[i]
            && let Some(pi) = entries[i].parent.and_then(|pid| entries.iter().position(|e| e.id == pid))
            && !kept[pi]
        {
            kept[pi] = true;
            changed = true;
        }
        changed
    }) {}
    let mut closing: Vec<usize> = kept.into_iter().enumerate().filter_map(|(i, k)| (!k).then_some(i)).collect();
    closing.sort_by_key(|&i| (Reverse(ancestor_depth(entries, i)), Reverse(i)));
    closing
}

fn split_by_timing(entries: &[SurfaceEntry], closing: &[usize], pointer: TapDevice) -> (Vec<SurfaceId>, Vec<SurfaceId>) {
    let (mut down, mut up) = (Vec::new(), Vec::new());
    for &idx in closing {
        if entries[idx].preset.timing(pointer) == DismissPhase::Down {
            down.push(entries[idx].id);
        } else {
            up.push(entries[idx].id);
        }
    }
    (down, up)
}

struct TargetFields {
    surface: Option<SurfaceId>,
    steer: Option<SteerTarget>,
    menu_trigger: bool,
    drag_keeps: Option<SteerKey>,
    opened_popup: bool,
}

fn target_fields(entries: &[SurfaceEntry], target: SurfacePressTarget) -> Option<TargetFields> {
    match target {
        SurfacePressTarget::Canvas => Some(TargetFields {
            surface: None,
            steer: None,
            menu_trigger: false,
            drag_keeps: None,
            opened_popup: false,
        }),
        SurfacePressTarget::Control { surface, steer, menu_trigger, drag_keeps, opened_popup } =>
            surface.is_none_or(|sid| entries.iter().any(|e| e.id == sid)).then_some(TargetFields {
                surface,
                steer,
                menu_trigger,
                drag_keeps,
                opened_popup,
            }),
    }
}

fn kept_by_steer(entry: &SurfaceEntry, steer: Option<SteerTarget>, opened_popup: bool) -> bool {
    steer.is_some_and(|st| !(opened_popup && st.yields_to_popup) && entry.steered_by.contains(st.key))
}

fn promote_closing_children(
    active: &[SurfaceEntry],
    already_down: &[SurfaceId],
    down: &mut Vec<SurfaceId>,
    up: &mut Vec<SurfaceId>,
    candidates: &[SurfaceId],
) -> Vec<SurfaceId> {
    let mut promoted = Vec::new();
    while active.iter().fold(false, |changed, entry| {
        if down.contains(&entry.id) || already_down.contains(&entry.id) { return changed; }
        let Some(parent) = entry.parent else { return changed };
        if !down.contains(&parent) && !already_down.contains(&parent) { return changed; }
        if let Some(pos) = up.iter().position(|&id| id == entry.id) {
            up.remove(pos);
            down.push(entry.id);
            return true;
        }
        if candidates.contains(&entry.id) && !promoted.contains(&entry.id) {
            down.push(entry.id);
            promoted.push(entry.id);
            return true;
        }
        changed
    }) {}
    order_children_first(active, down);
    order_children_first(active, up);
    order_children_first(active, &mut promoted);
    promoted
}

pub fn decide_popups(entries: &[SurfaceEntry], press: SurfacePress, ignored_popups: &[SurfaceId]) -> PopupDecision {
    if !entries.iter().any(|e| e.preset.is_popup()) { return PopupDecision::default(); }
    let retired: Vec<SurfaceId> = entries.iter()
        .filter(|e| e.preset.is_popup() && ignored_popups.contains(&e.id))
        .map(|e| e.id)
        .collect();
    let active: Vec<SurfaceEntry> = entries.iter().copied().filter(|e| !retired.contains(&e.id)).collect();
    let empty_state = || PopupPressState {
        shielded: false,
        retired: arc_opt(retired.clone()),
        closed_down: None,
        candidates: None,
    };
    if !active.iter().any(|e| e.preset.is_popup()) {
        return PopupDecision { state: empty_state(), ..Default::default() };
    }
    let Some(TargetFields { surface: control_surface, steer: control_steer, menu_trigger, opened_popup, .. }) = target_fields(&active, press.target) else {
        return PopupDecision { state: empty_state(), ..Default::default() };
    };
    let shielded = active.iter().any(|e| e.preset.is_popup() && e.preset.shields_below());
    let closing = collect_closing(&active, |e| {
        if e.preset.is_popup() {
            control_surface == Some(e.id)
                || kept_by_steer(e, control_steer, opened_popup)
                || (press.primary && menu_trigger && e.preset.yields_to_trigger()
                    && e.parent.is_none_or(|pid| control_surface == Some(pid) || !active.iter().any(|q| q.id == pid && q.preset.is_popup())))
        } else {
            shielded || control_surface == Some(e.id) || kept_by_steer(e, control_steer, opened_popup)
        }
    });
    let popup_closing: Vec<usize> = closing.into_iter().filter(|&i| active[i].preset.is_popup()).collect();
    let blocks_target = popup_closing.iter().any(|&i| active[i].preset.blocks_canvas(press.pointer));
    let (down, up) = split_by_timing(&active, &popup_closing, press.pointer);
    let state = PopupPressState {
        shielded,
        retired: arc_opt(retired),
        closed_down: arc_opt(down.clone()),
        candidates: arc_opt(up.clone()),
    };
    PopupDecision { down: arc_ids(down), up: arc_ids(up), blocks_target, state }
}

pub fn decide_ordinary_surfaces(entries: &[SurfaceEntry], press: SurfacePress, popup_state: &PopupPressState) -> SurfaceDecision {
    if entries.is_empty() { return SurfaceDecision::default(); }
    let active: Vec<SurfaceEntry> = entries.iter().copied().filter(|e| !popup_state.retired().contains(&e.id)).collect();
    let Some(TargetFields { surface: control_surface, steer: control_steer, drag_keeps, opened_popup, .. }) = target_fields(&active, press.target) else {
        return SurfaceDecision::default();
    };
    let closing = collect_closing(&active, |e| {
        if e.preset.is_popup() {
            !popup_state.closed_down().contains(&e.id) && !popup_state.candidates().contains(&e.id)
        } else {
            control_surface == Some(e.id) || kept_by_steer(e, control_steer, opened_popup)
        }
    });
    let ord_closing: Vec<usize> = closing.into_iter().filter(|&i| !active[i].preset.is_popup()).collect();
    let blocks_canvas = ord_closing.iter().any(|&i| active[i].preset.blocks_canvas(press.pointer));
    let pending_touch_chord = ord_closing.iter().any(|&i| active[i].preset.pending_touch_chord());
    let (promoted, surface_down, surface_up) = if popup_state.shielded {
        (Vec::new(), Vec::new(), Vec::new())
    } else {
        let (mut down, mut up) = (Vec::new(), Vec::new());
        for &idx in &ord_closing {
            let defer = if matches!(press.target, SurfacePressTarget::Canvas) {
                active[idx].preset.timing(press.pointer) == DismissPhase::Up
            } else {
                press.primary && !opened_popup && drag_keeps.is_some_and(|k| active[idx].steered_by.contains(k))
            };
            if defer {
                up.push(active[idx].id);
            } else {
                down.push(active[idx].id);
            }
        }
        let promoted = promote_closing_children(&active, popup_state.closed_down(), &mut down, &mut up, popup_state.candidates());
        down.retain(|id| !promoted.contains(id));
        (promoted, down, up)
    };
    let blocking_after_down: Vec<SurfaceId> = ord_closing
        .iter()
        .copied()
        .filter(|&i| {
            active[i].preset.blocks_canvas(press.pointer)
                && !surface_down.contains(&active[i].id)
        })
        .map(|i| active[i].id)
        .collect();
    SurfaceDecision {
        popup_down: arc_ids(promoted),
        popup_up: Arc::default(),
        surface_down: arc_ids(surface_down),
        surface_up: arc_ids(surface_up),
        blocking_after_down: arc_ids(blocking_after_down),
        blocks_target: matches!(press.target, SurfacePressTarget::Canvas) && blocks_canvas,
        blocks_canvas,
        pending_touch_chord,
    }
}

fn combine_decisions(entries: &[SurfaceEntry], press: SurfacePress, ignored_popups: &[SurfaceId]) -> SurfaceDecision {
    if entries.is_empty() { return SurfaceDecision::default(); }
    let pop = decide_popups(entries, press, ignored_popups);
    let mut ord = decide_ordinary_surfaces(entries, press, &pop.state);
    let mut popup_down: Vec<SurfaceId> = pop.down.iter().copied().collect();
    for &id in ord.popup_down.iter() { if !popup_down.contains(&id) { popup_down.push(id); } }
    order_children_first(entries, &mut popup_down);
    let popup_up: Vec<SurfaceId> = pop.up.iter().copied().filter(|id| !popup_down.contains(id)).collect();
    ord.blocks_canvas |= pop.blocks_target;
    ord.pending_touch_chord &= !pop.blocks_target;
    ord.blocks_target = if matches!(press.target, SurfacePressTarget::Canvas) { ord.blocks_canvas } else { pop.blocks_target };
    (ord.popup_down, ord.popup_up) = (arc_ids(popup_down), arc_ids(popup_up));
    ord
}

pub fn decide_surfaces(entries: &[SurfaceEntry], press: SurfacePress) -> SurfaceDecision { combine_decisions(entries, press, &[]) }

pub fn resolve_close_ids(live: &[SurfaceEntry], proposed: &[SurfaceId]) -> Vec<SurfaceId> {
    if live.is_empty() || proposed.is_empty() { return Vec::new(); }
    collect_closing(live, |e| !proposed.contains(&e.id)).into_iter().map(|i| live[i].id).collect()
}

pub fn merge_surface_ids(a: &Arc<[SurfaceId]>, b: &Arc<[SurfaceId]>) -> Arc<[SurfaceId]> {
    if a.is_empty() { return Arc::clone(b); }
    if b.is_empty() { return Arc::clone(a); }
    let mut combined = Vec::with_capacity(a.len() + b.len());
    combined.extend_from_slice(a);
    for &id in b.iter() { if !combined.contains(&id) { combined.push(id); } }
    Arc::from(combined)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CanvasSurfacePlan { pub mouse: SurfaceDecision, pub touch: SurfaceDecision, pub pen: SurfaceDecision }

impl CanvasSurfacePlan {
    pub fn decide_for(entries: &[SurfaceEntry], pointer: TapDevice, ignored_popups: &[SurfaceId]) -> SurfaceDecision {
        combine_decisions(entries, SurfacePress::canvas(pointer), ignored_popups)
    }
    pub fn from_entries(entries: &[SurfaceEntry], ignored_popups: &[SurfaceId]) -> Option<Self> {
        if entries.is_empty() { return None; }
        let decide = |d| Self::decide_for(entries, d, ignored_popups);
        let (mouse, touch, pen) = (decide(TapDevice::Mouse), decide(TapDevice::Touch), decide(TapDevice::Pen));
        (!(mouse.is_empty() && touch.is_empty() && pen.is_empty())).then_some(Self { mouse, touch, pen })
    }
    pub fn for_pointer(&self, kind: TapDevice) -> &SurfaceDecision {
        match kind { TapDevice::Mouse => &self.mouse, TapDevice::Touch => &self.touch, TapDevice::Pen => &self.pen }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const POINTERS: [TapDevice; 3] = [TapDevice::Mouse, TapDevice::Touch, TapDevice::Pen];

    fn entry(id: SurfaceId, parent: Option<SurfaceId>, preset: SurfacePreset, steered_by: SteerKeys) -> SurfaceEntry {
        SurfaceEntry { id, parent, preset, steered_by }
    }

    #[test]
    fn owners_separate_counters_and_preserve_full_64_bit_ids() {
        let high = 0xFE80_1234_5678_9ABC;
        let s = SurfaceId::session(high);
        let m = SurfaceId::menu(high);
        let p = SurfaceId::popover(high);
        assert_ne!(s, m);
        assert_ne!(s, p);
        assert_ne!(m, p);
        assert_eq!((s.owner, s.value), (SurfaceOwner::Session, high));
        assert_eq!((m.owner, m.value), (SurfaceOwner::Menu, high));
        assert_eq!((p.owner, p.value), (SurfaceOwner::Popover, high));
        let other_high = 0x0180_1234_5678_9ABC;
        assert_ne!(SurfaceId::popover(high), SurfaceId::popover(other_high));
        let decision = decide_surfaces(
            &[entry(p, None, SurfacePreset::POPUP_PASS_THROUGH, SteerKeys::EMPTY)],
            SurfacePress::canvas(TapDevice::Mouse),
        );
        assert_eq!(decision.popup_down.as_ref(), &[p]);
        assert_eq!(resolve_close_ids(&[entry(s, None, SurfacePreset::BlocksMouseAndFinger, SteerKeys::EMPTY)], &[s]), vec![s]);
        assert!(resolve_close_ids(&[entry(s, None, SurfacePreset::BlocksMouseAndFinger, SteerKeys::EMPTY)], &[SurfaceId::session(other_high)]).is_empty());
    }

    #[test]
    fn modal_popup_pen_with_adjustment_opt_in_is_default_off_and_modal_only() {
        assert!(!SurfacePreset::POPUP_MODAL.allows_pen_with_adjustment());
        assert!(SurfacePreset::POPUP_MODAL.is_modal_popup());
        let opted = SurfacePreset::POPUP_MODAL.allow_pen_with_adjustment();
        assert!(opted.allows_pen_with_adjustment());
        assert!(opted.is_modal_popup());
        assert!(opted.blocks_canvas(TapDevice::Pen));
        assert!(opted.blocks_canvas(TapDevice::Mouse));
        assert!(opted.blocks_canvas(TapDevice::Touch));
        for other in [
            SurfacePreset::POPUP_MENU,
            SurfacePreset::POPUP_PASS_THROUGH,
            SurfacePreset::POPUP_PREVIEW,
            SurfacePreset::Explicit,
            SurfacePreset::BlocksAll,
        ] {
            assert!(!other.allow_pen_with_adjustment().allows_pen_with_adjustment());
        }
        let id = SurfaceId::popover(9);
        let plan = CanvasSurfacePlan::from_entries(&[SurfaceEntry::new(id, opted)], &[]).unwrap();
        assert!(plan.pen.blocks_canvas && plan.mouse.blocks_canvas && plan.touch.blocks_canvas);
        let pass = CanvasSurfacePlan::decide_for(&[SurfaceEntry::new(id, SurfacePreset::POPUP_PASS_THROUGH)], TapDevice::Pen, &[]);
        assert!(!pass.blocks_canvas);
    }

    #[test]
    #[should_panic(expected = "SteerKeys capacity exceeded")]
    fn steer_keys_overflow_panics_instead_of_dropping() {
        let mut keys = SteerKeys::three(
            SteerKey::hashed(1, b"a"),
            SteerKey::hashed(1, b"b"),
            SteerKey::hashed(1, b"c"),
        );
        keys.push(SteerKey::hashed(1, b"d"));
    }

    #[test]
    fn every_preset_matrix_across_pointers_phases_targets_and_children() {
        use DismissPhase::{Down as D, Up as U};
        let parent_id = SurfaceId::session(10);
        let child_id = SurfaceId::session(20);
        let steer_parent = SteerKey::hashed(1, b"parent-opener");
        let steer_other = SteerKey::hashed(1, b"unrelated-control");
        struct PresetCase {
            preset: SurfacePreset,
            phases: Option<[DismissPhase; 3]>,
            blocks: [bool; 3],
            chord: bool,
            is_popup: bool,
        }
        let cases: &[PresetCase] = &[
            PresetCase { preset: SurfacePreset::Explicit, phases: None, blocks: [false, false, false], chord: false, is_popup: false },
            PresetCase { preset: SurfacePreset::BlocksMouseAndFinger, phases: Some([D, U, U]), blocks: [true, true, false], chord: true, is_popup: false },
            PresetCase { preset: SurfacePreset::BlocksAll, phases: Some([D, U, U]), blocks: [true, true, true], chord: true, is_popup: false },
            PresetCase { preset: SurfacePreset::Passes, phases: Some([D, U, U]), blocks: [false, false, false], chord: false, is_popup: false },
            PresetCase { preset: SurfacePreset::PenAtPress, phases: Some([D, U, D]), blocks: [true, true, false], chord: true, is_popup: false },
            PresetCase { preset: SurfacePreset::AtPress, phases: Some([D, D, D]), blocks: [false, false, false], chord: false, is_popup: false },
            PresetCase { preset: SurfacePreset::POPUP_MENU, phases: Some([D, U, U]), blocks: [true, true, true], chord: false, is_popup: true },
            PresetCase { preset: SurfacePreset::POPUP_MODAL, phases: Some([D, U, U]), blocks: [true, true, true], chord: false, is_popup: true },
            PresetCase { preset: SurfacePreset::POPUP_PASS_THROUGH, phases: Some([D, U, U]), blocks: [false, false, false], chord: false, is_popup: true },
            PresetCase { preset: SurfacePreset::POPUP_PREVIEW, phases: Some([D, U, U]), blocks: [false, false, false], chord: false, is_popup: true },
        ];

        for &PresetCase { preset, phases: expected_phases, blocks: expected_blocks, chord: expected_chord, is_popup } in cases {
            let single = [entry(parent_id, None, preset, SteerKeys::one(steer_parent))];
            let child_preset = if is_popup { SurfacePreset::POPUP_MODAL } else { SurfacePreset::BlocksMouseAndFinger };
            let with_child = [
                entry(parent_id, None, preset, SteerKeys::one(steer_parent)),
                entry(child_id, Some(parent_id), child_preset, SteerKeys::EMPTY),
            ];
            for (pi, pointer) in POINTERS.into_iter().enumerate() {
                let d_canvas = decide_surfaces(&single, SurfacePress::canvas(pointer));
                assert_eq!(d_canvas.blocks_canvas, expected_blocks[pi], "{preset:?} {pointer:?} blocks_canvas");
                assert_eq!(d_canvas.blocks_target, expected_blocks[pi], "{preset:?} {pointer:?} blocks_target");
                assert_eq!(d_canvas.pending_touch_chord, expected_chord, "{preset:?} {pointer:?} pending_touch_chord");
                let (down, up) = if is_popup {
                    (&d_canvas.popup_down, &d_canvas.popup_up)
                } else {
                    (&d_canvas.surface_down, &d_canvas.surface_up)
                };
                match expected_phases.map(|phases| phases[pi]) {
                    None => assert!(down.is_empty() && up.is_empty(), "{preset:?} never closes"),
                    Some(D) => {
                        assert_eq!(down.as_ref(), &[parent_id], "{preset:?} {pointer:?} canvas Down");
                        assert!(up.is_empty());
                    }
                    Some(U) => {
                        assert!(down.is_empty());
                        assert_eq!(up.as_ref(), &[parent_id], "{preset:?} {pointer:?} canvas Up");
                    }
                }

                let d_inside = decide_surfaces(&single, SurfacePress::control(Some(parent_id), None, pointer, true));
                assert!(d_inside.is_empty(), "{preset:?} {pointer:?} inside keeps surface");

                let d_steer = decide_surfaces(
                    &single,
                    SurfacePress::control(None, Some(SteerTarget::keep(steer_parent)), pointer, true),
                );
                assert!(d_steer.is_empty(), "{preset:?} {pointer:?} steering keeps surface");

                let d_child = decide_surfaces(&with_child, SurfacePress::control(Some(child_id), None, pointer, true));
                assert!(d_child.is_empty(), "{preset:?} {pointer:?} inside child keeps both");

                let d_outside_ctrl = decide_surfaces(
                    &single,
                    SurfacePress::control(None, Some(SteerTarget::keep(steer_other)), pointer, true),
                );
                if expected_phases.is_none() {
                    assert!(d_outside_ctrl.is_empty());
                } else if is_popup {
                    assert_eq!(d_outside_ctrl.blocks_target, expected_blocks[pi]);
                    assert_eq!(d_outside_ctrl.all_popups().as_ref(), &[parent_id]);
                } else {
                    assert_eq!(d_outside_ctrl.surface_down.as_ref(), &[parent_id]);
                    assert!(d_outside_ctrl.surface_up.is_empty());
                }
            }
        }
    }

    #[test]
    fn pen_at_press_child_promotes_to_pen_down_and_drag_keeps_defers_matching_surface_of_any_preset() {
        let drop_key = SteerKey::hashed(3, b"drag-target");
        let panel = SurfaceId::session(1);
        let child = SurfaceId::session(2);
        let entries = [
            entry(panel, None, SurfacePreset::PenAtPress, SteerKeys::one(drop_key)),
            entry(child, Some(panel), SurfacePreset::BlocksMouseAndFinger, SteerKeys::EMPTY),
        ];

        let pen_canvas = decide_surfaces(&entries, SurfacePress::canvas(TapDevice::Pen));
        assert_eq!(pen_canvas.surface_down.as_ref(), &[child, panel]);
        assert!(pen_canvas.surface_up.is_empty());
        assert!(!pen_canvas.blocks_canvas);

        let touch_canvas = decide_surfaces(&entries, SurfacePress::canvas(TapDevice::Touch));
        assert!(touch_canvas.surface_down.is_empty());
        assert_eq!(touch_canvas.surface_up.as_ref(), &[child, panel]);
        assert!(touch_canvas.blocks_canvas && touch_canvas.pending_touch_chord);

        let drag_ctrl = decide_surfaces(
            &entries,
            SurfacePress::control(None, None, TapDevice::Mouse, true).with_drag_keeps(Some(drop_key)),
        );
        assert_eq!(drag_ctrl.surface_down.as_ref(), &[child]);
        assert_eq!(drag_ctrl.surface_up.as_ref(), &[panel]);

        let secondary_ctrl = decide_surfaces(
            &entries,
            SurfacePress::control(None, None, TapDevice::Mouse, false).with_drag_keeps(Some(drop_key)),
        );
        assert_eq!(secondary_ctrl.surface_down.as_ref(), &[child, panel]);
        assert!(secondary_ctrl.surface_up.is_empty());

        let drawer_with_key = [entry(panel, None, SurfacePreset::BlocksMouseAndFinger, SteerKeys::one(drop_key))];
        let deferred_drawer = decide_surfaces(
            &drawer_with_key,
            SurfacePress::control(None, None, TapDevice::Mouse, true).with_drag_keeps(Some(drop_key)),
        );
        assert!(deferred_drawer.surface_down.is_empty());
        assert_eq!(deferred_drawer.surface_up.as_ref(), &[panel]);
    }

    #[test]
    fn popup_layer_masks_surfaces_and_distinguishes_yielding_vs_persistent_steering() {
        let drawer = SurfaceId::session(1);
        let opacity = SurfaceId::popover(10);
        let modal_menu = SurfaceId::menu(20);
        let preview = SurfaceId::popover(30);
        let tile_key = SteerKey::hashed(1, b"tile-btn");
        let strip_key = SteerKey::hashed(1, b"strip-btn");

        let opacity_over_drawer = [
            entry(drawer, None, SurfacePreset::BlocksMouseAndFinger, SteerKeys::two(tile_key, strip_key)),
            entry(opacity, Some(drawer), SurfacePreset::POPUP_PASS_THROUGH, SteerKeys::EMPTY),
        ];
        let touch_out = decide_surfaces(&opacity_over_drawer, SurfacePress::canvas(TapDevice::Touch));
        assert_eq!(touch_out.popup_up.as_ref(), &[opacity]);
        assert!(touch_out.surface_down.is_empty() && touch_out.surface_up.is_empty());
        assert!(touch_out.blocks_canvas && touch_out.pending_touch_chord);

        let mouse_out = decide_surfaces(&opacity_over_drawer, SurfacePress::canvas(TapDevice::Mouse));
        assert_eq!(mouse_out.popup_down.as_ref(), &[opacity]);
        assert!(mouse_out.surface_down.is_empty() && mouse_out.blocks_canvas);

        let after_opacity_retired = CanvasSurfacePlan::from_entries(&opacity_over_drawer, &[opacity]).unwrap().mouse;
        assert!(after_opacity_retired.popup_down.is_empty());
        assert_eq!(after_opacity_retired.surface_down.as_ref(), &[drawer]);
        assert!(after_opacity_retired.blocks_canvas);

        let modal_over_drawer = [
            entry(drawer, None, SurfacePreset::BlocksMouseAndFinger, SteerKeys::EMPTY),
            entry(modal_menu, Some(drawer), SurfacePreset::POPUP_MENU, SteerKeys::EMPTY),
        ];
        let modal_touch = decide_surfaces(&modal_over_drawer, SurfacePress::canvas(TapDevice::Touch));
        assert_eq!(modal_touch.popup_up.as_ref(), &[modal_menu]);
        assert!(modal_touch.surface_up.is_empty());
        assert!(modal_touch.blocks_canvas && !modal_touch.pending_touch_chord);

        let preview_over_drawer = [
            entry(drawer, None, SurfacePreset::BlocksMouseAndFinger, SteerKeys::EMPTY),
            entry(preview, None, SurfacePreset::POPUP_PREVIEW, SteerKeys::EMPTY),
        ];
        let prev_mouse = decide_surfaces(&preview_over_drawer, SurfacePress::canvas(TapDevice::Mouse));
        assert_eq!(prev_mouse.popup_down.as_ref(), &[preview]);
        assert_eq!(prev_mouse.surface_down.as_ref(), &[drawer]);
        assert!(prev_mouse.blocks_canvas);

        let preview_alone = [entry(preview, None, SurfacePreset::POPUP_PREVIEW, SteerKeys::EMPTY)];
        let prev_alone = decide_surfaces(&preview_alone, SurfacePress::canvas(TapDevice::Mouse));
        assert_eq!(prev_alone.popup_down.as_ref(), &[preview]);
        assert!(!prev_alone.blocks_canvas);

        let single_drawer = [entry(drawer, None, SurfacePreset::BlocksMouseAndFinger, SteerKeys::two(tile_key, strip_key))];
        let yielding_popup = decide_surfaces(
            &single_drawer,
            SurfacePress::control(None, Some(SteerTarget::yield_to_popup(tile_key)), TapDevice::Mouse, false)
                .with_opened_popup(true),
        );
        assert_eq!(yielding_popup.surface_down.as_ref(), &[drawer]);

        let keeping_popup = decide_surfaces(
            &single_drawer,
            SurfacePress::control(None, Some(SteerTarget::keep(strip_key)), TapDevice::Mouse, false)
                .with_opened_popup(true),
        );
        assert!(keeping_popup.is_empty());

        let inside_drawer_popup = decide_surfaces(
            &single_drawer,
            SurfacePress::control(Some(drawer), Some(SteerTarget::yield_to_popup(tile_key)), TapDevice::Mouse, false)
                .with_opened_popup(true),
        );
        assert!(inside_drawer_popup.is_empty());
    }

    #[test]
    fn menu_triggers_and_popover_openers_follow_separate_relations() {
        let editor = SurfaceId::popover(1);
        let menu = SurfaceId::menu(2);
        let zoom = SurfaceId::popover(3);
        let zoom_key = SteerKey::hashed(2, b"zoom-readout");
        let nested = [
            entry(editor, None, SurfacePreset::POPUP_MODAL, SteerKeys::EMPTY),
            entry(menu, Some(editor), SurfacePreset::POPUP_MENU, SteerKeys::EMPTY),
        ];

        let outside = decide_surfaces(&nested, SurfacePress::canvas(TapDevice::Pen));
        assert_eq!(outside.popup_up.as_ref(), &[menu, editor]);
        assert!(outside.blocks_canvas);

        let inside_editor = decide_surfaces(&nested, SurfacePress::control(Some(editor), None, TapDevice::Pen, false));
        assert_eq!(inside_editor.popup_up.as_ref(), &[menu]);
        assert!(inside_editor.blocks_target);

        let secondary_on_trigger = decide_surfaces(
            &nested,
            SurfacePress::control(None, None, TapDevice::Pen, false).with_menu_trigger(true),
        );
        assert_eq!(secondary_on_trigger.popup_up.as_ref(), &[menu, editor]);

        let menu_only = [entry(menu, None, SurfacePreset::POPUP_MENU, SteerKeys::EMPTY)];
        let primary_on_trigger = decide_surfaces(
            &menu_only,
            SurfacePress::control(None, None, TapDevice::Touch, true).with_menu_trigger(true),
        );
        assert!(primary_on_trigger.is_empty());

        let zoom_entries = [entry(zoom, None, SurfacePreset::POPUP_MODAL, SteerKeys::one(zoom_key))];
        let right_click_zoom_opener = decide_surfaces(
            &zoom_entries,
            SurfacePress::control(None, Some(SteerTarget::keep(zoom_key)), TapDevice::Mouse, false),
        );
        assert!(right_click_zoom_opener.is_empty());

        let trigger_while_zoom_open = decide_surfaces(
            &zoom_entries,
            SurfacePress::control(None, None, TapDevice::Mouse, true).with_menu_trigger(true),
        );
        assert_eq!(trigger_while_zoom_open.popup_down.as_ref(), &[zoom]);
        assert!(trigger_while_zoom_open.blocks_target);

        let outside_trigger_nested = decide_surfaces(
            &nested,
            SurfacePress::control(None, None, TapDevice::Mouse, true).with_menu_trigger(true),
        );
        assert_eq!(outside_trigger_nested.popup_down.as_ref(), &[menu, editor]);
        assert!(outside_trigger_nested.blocks_target);

        let inside_trigger_nested = decide_surfaces(
            &nested,
            SurfacePress::control(Some(editor), None, TapDevice::Mouse, true).with_menu_trigger(true),
        );
        assert!(inside_trigger_nested.is_empty());

        let drawer = SurfaceId::session(50);
        let preview = SurfaceId::popover(51);
        let preview_key = SteerKey::hashed(2, b"preview-opener");
        let with_preview = [
            entry(drawer, None, SurfacePreset::BlocksMouseAndFinger, SteerKeys::EMPTY),
            entry(preview, Some(drawer), SurfacePreset::POPUP_PREVIEW, SteerKeys::one(preview_key)),
        ];
        let router_keep = decide_popups(
            &with_preview,
            SurfacePress::control(None, Some(SteerTarget::keep(preview_key)), TapDevice::Mouse, true),
            &[],
        );
        assert!(!router_keep.state.shielded);
        assert!(router_keep.state.closed_down().is_empty() && router_keep.state.candidates().is_empty());
        let dispatch_keep = decide_ordinary_surfaces(
            &with_preview,
            SurfacePress::control(None, None, TapDevice::Mouse, true),
            &router_keep.state,
        );
        assert!(dispatch_keep.is_empty());

        let opacity = SurfaceId::popover(52);
        let with_opacity = [
            entry(drawer, None, SurfacePreset::BlocksMouseAndFinger, SteerKeys::EMPTY),
            entry(opacity, Some(drawer), SurfacePreset::POPUP_PASS_THROUGH, SteerKeys::EMPTY),
        ];
        let router_opacity = decide_popups(
            &with_opacity,
            SurfacePress::control(None, None, TapDevice::Mouse, true),
            &[],
        );
        assert_eq!(router_opacity.down.as_ref(), &[opacity]);
        assert!(router_opacity.state.shielded);
        let dispatch_opacity = decide_ordinary_surfaces(
            &with_opacity,
            SurfacePress::control(None, None, TapDevice::Mouse, true),
            &router_opacity.state,
        );
        assert!(dispatch_opacity.popup_down.is_empty() && dispatch_opacity.surface_down.is_empty() && !dispatch_opacity.blocks_target);
    }

    #[test]
    fn resolve_close_ids_skips_gone_replaced_explicit_and_parents_with_surviving_children() {
        let a = SurfaceId::session(1);
        let b = SurfaceId::session(2);
        let child_new = SurfaceId::session(3);

        let live_replaced = [entry(b, None, SurfacePreset::BlocksMouseAndFinger, SteerKeys::EMPTY)];
        assert!(resolve_close_ids(&live_replaced, &[a]).is_empty());

        let live_explicit = [entry(a, None, SurfacePreset::Explicit, SteerKeys::EMPTY)];
        assert!(resolve_close_ids(&live_explicit, &[a]).is_empty());

        let live_with_new_child = [
            entry(a, None, SurfacePreset::PenAtPress, SteerKeys::EMPTY),
            entry(child_new, Some(a), SurfacePreset::BlocksMouseAndFinger, SteerKeys::EMPTY),
        ];
        assert!(resolve_close_ids(&live_with_new_child, &[a]).is_empty());
        assert_eq!(resolve_close_ids(&live_with_new_child, &[a, child_new]), vec![child_new, a]);

        let live_with_explicit_child = [
            entry(a, None, SurfacePreset::PenAtPress, SteerKeys::EMPTY),
            entry(child_new, Some(a), SurfacePreset::Explicit, SteerKeys::EMPTY),
        ];
        assert!(resolve_close_ids(&live_with_explicit_child, &[a, child_new]).is_empty());

        let stale = decide_surfaces(
            &live_replaced,
            SurfacePress::control(Some(a), None, TapDevice::Mouse, true),
        );
        assert!(stale.is_empty());
    }

    #[test]
    fn popup_press_state_keeps_more_than_four_parents_without_panicking() {
        let shared_key = SteerKey::hashed(9, b"many-popups");
        let mut entries = Vec::new();
        let mut expected_parents = Vec::new();
        for i in 1..=6u64 {
            let parent = SurfaceId::session(i);
            let popup = SurfaceId::popover(100 + i);
            expected_parents.push(parent);
            entries.push(entry(parent, None, SurfacePreset::BlocksMouseAndFinger, SteerKeys::EMPTY));
            entries.push(entry(popup, Some(parent), SurfacePreset::POPUP_PREVIEW, SteerKeys::one(shared_key)));
        }
        let press = SurfacePress::control(None, Some(SteerTarget::keep(shared_key)), TapDevice::Mouse, true);
        let pop = decide_popups(&entries, press, &[]);
        let ord = decide_ordinary_surfaces(&entries, press, &pop.state);
        assert!(pop.down.is_empty() && pop.up.is_empty() && ord.is_empty());
        assert_eq!(expected_parents.len(), 6);
    }

    #[test]
    fn exhaustive_three_surface_trees_match_single_walk_and_keep_parents_and_order() {
        let presets = [
            SurfacePreset::Explicit,
            SurfacePreset::BlocksMouseAndFinger,
            SurfacePreset::BlocksAll,
            SurfacePreset::Passes,
            SurfacePreset::PenAtPress,
            SurfacePreset::AtPress,
            SurfacePreset::POPUP_MENU,
            SurfacePreset::POPUP_MODAL,
            SurfacePreset::POPUP_PASS_THROUGH,
            SurfacePreset::POPUP_PREVIEW,
        ];
        let shapes: [&[Option<usize>]; 7] = [
            &[None],
            &[None, None],
            &[None, Some(0)],
            &[None, None, None],
            &[None, Some(0), None],
            &[None, Some(0), Some(0)],
            &[None, Some(0), Some(1)],
        ];
        let devices = [TapDevice::Mouse, TapDevice::Touch, TapDevice::Pen];
        let reference_closing = |active: &[SurfaceEntry], press: SurfacePress| -> Vec<SurfaceId> {
            let ctrl = match press.target {
                SurfacePressTarget::Canvas => None,
                SurfacePressTarget::Control { surface, .. } => {
                    if surface.is_some_and(|sid| !active.iter().any(|e| e.id == sid)) {
                        return Vec::new();
                    }
                    surface
                }
            };
            let shielded = active.iter().any(|e| e.preset.is_popup() && e.preset.shields_below());
            let directly_kept = |e: &SurfaceEntry| {
                !e.preset.closes_outside() || ctrl == Some(e.id) || (!e.preset.is_popup() && shielded)
            };
            let has_kept_descendant = |id: SurfaceId| {
                active.iter().any(|cand| {
                    if !directly_kept(cand) { return false; }
                    let mut cur = cand.parent;
                    let mut steps = 0;
                    while let Some(pid) = cur && steps < active.len() {
                        if pid == id { return true; }
                        cur = active.iter().find(|e| e.id == pid).and_then(|e| e.parent);
                        steps += 1;
                    }
                    false
                })
            };
            active.iter().filter(|e| !directly_kept(e) && !has_kept_descendant(e.id)).map(|e| e.id).collect()
        };
        let mut checked = 0usize;
        for shape in shapes {
            let n = shape.len();
            let total = presets.len().pow(n as u32);
            for mut code in 0..total {
                let mut entries: Vec<SurfaceEntry> = Vec::with_capacity(n);
                let mut valid = true;
                for (i, &p_idx) in shape.iter().enumerate() {
                    let preset = presets[code % presets.len()];
                    code /= presets.len();
                    if !preset.is_popup() && p_idx.is_some_and(|pi| entries[pi].preset.is_popup()) {
                        valid = false;
                        break;
                    }
                    let id = if preset.is_popup() { SurfaceId::popover((i + 1) as u64) } else { SurfaceId::session((i + 1) as u64) };
                    let parent = p_idx.map(|pi| entries[pi].id);
                    entries.push(entry(id, parent, preset, SteerKeys::EMPTY));
                }
                if !valid {
                    continue;
                }
                let mut retired_sets: Vec<Vec<SurfaceId>> = vec![Vec::new()];
                for e in &entries {
                    if e.preset.is_popup() { retired_sets.push(vec![e.id]); }
                }
                for retired in &retired_sets {
                    let active: Vec<SurfaceEntry> = entries.iter().copied().filter(|e| !retired.contains(&e.id)).collect();
                    let mut presses = Vec::new();
                    for &dev in &devices {
                        presses.push(SurfacePress::canvas(dev));
                        for primary in [true, false] {
                            presses.push(SurfacePress::control(None, None, dev, primary));
                            for e in &active {
                                presses.push(SurfacePress::control(Some(e.id), None, dev, primary));
                            }
                        }
                    }
                    for press in presses {
                        checked += 1;
                        let expected = reference_closing(&active, press);
                        let pop = decide_popups(&entries, press, retired);
                        let ord = decide_ordinary_surfaces(&entries, press, &pop.state);
                        let check_unique_and_order = |list: &[SurfaceId], label: &str| {
                            for (pos, &id) in list.iter().enumerate() {
                                assert!(list[..pos].iter().all(|&prev| prev != id), "{label}: duplicate {id:?} in {list:?}");
                                if let Some(parent) = active.iter().find(|e| e.id == id).and_then(|e| e.parent)
                                    && let Some(ppos) = list.iter().position(|&x| x == parent)
                                {
                                    assert!(pos < ppos, "{label}: child {id:?} must precede parent {parent:?} in {list:?}");
                                }
                            }
                        };
                        let dispatch_down = merge_surface_ids(&ord.popup_down, &ord.surface_down);
                        let sent_down: Vec<SurfaceId> = pop.down.iter().chain(dispatch_down.iter()).copied().collect();
                        let sent_up: Vec<SurfaceId> = pop.up.iter().filter(|id| !ord.popup_down.contains(id)).chain(ord.surface_up.iter()).copied().collect();
                        check_unique_and_order(&pop.down, "pop.down");
                        check_unique_and_order(&dispatch_down, "dispatch_down");
                        check_unique_and_order(&sent_down, "sent_down");
                        check_unique_and_order(&sent_up, "sent_up");
                        if matches!(press.target, SurfacePressTarget::Canvas) {
                            let combined = combine_decisions(&entries, press, retired);
                            let canvas_down = merge_surface_ids(&combined.popup_down, &combined.surface_down);
                            let canvas_up = merge_surface_ids(&combined.popup_up, &combined.surface_up);
                            check_unique_and_order(&canvas_down, "canvas_down");
                            check_unique_and_order(&canvas_up, "canvas_up");
                            assert!(canvas_down.iter().all(|id| !canvas_up.contains(id)), "canvas Down and Up must be disjoint");
                            assert_eq!(canvas_down.len() + canvas_up.len(), expected.len());
                            assert!(expected.iter().all(|id| canvas_down.contains(id) || canvas_up.contains(id)));
                        }
                        assert!(sent_down.iter().all(|id| !sent_up.contains(id)), "sent Down and Up must be disjoint");
                        assert_eq!(sent_down.len() + sent_up.len(), expected.len(), "tree={entries:?} retired={retired:?} press={press:?}");
                        for &id in &expected {
                            assert!(sent_down.contains(&id) || sent_up.contains(&id), "missing expected close {id:?}");
                        }
                        for e in &active {
                            if !expected.contains(&e.id) && let Some(parent) = e.parent {
                                assert!(!expected.contains(&parent), "staying child {e:?} must keep parent {parent:?}");
                            }
                            if sent_down.contains(&e.id) {
                                for child in active.iter().filter(|c| c.parent == Some(e.id) && expected.contains(&c.id)) {
                                    assert!(sent_down.contains(&child.id), "closing child {child:?} must not close after Down parent {e:?} (press={press:?})");
                                }
                            }
                        }
                        if !expected.is_empty() {
                            let resolved = resolve_close_ids(&active, &expected);
                            check_unique_and_order(&resolved, "resolve_close_ids");
                            assert_eq!(resolved.len(), expected.len());
                            assert!(expected.iter().all(|id| resolved.contains(id)));
                            for &target_parent in &expected {
                                let mut ancestors = vec![target_parent];
                                let mut cur = active.iter().find(|e| e.id == target_parent).and_then(|e| e.parent);
                                let mut steps = 0;
                                while let Some(pid) = cur && steps < active.len() {
                                    ancestors.push(pid);
                                    cur = active.iter().find(|e| e.id == pid).and_then(|e| e.parent);
                                    steps += 1;
                                }
                                for new_preset in [SurfacePreset::Explicit, SurfacePreset::BlocksMouseAndFinger, SurfacePreset::POPUP_MENU] {
                                    let new_child = SurfaceId::session(99);
                                    let mut extended = active.clone();
                                    extended.push(entry(new_child, Some(target_parent), new_preset, SteerKeys::EMPTY));
                                    let remaining = resolve_close_ids(&extended, &expected);
                                    for &anc in &ancestors {
                                        assert!(!remaining.contains(&anc), "new unrequested child ({new_preset:?}) under {target_parent:?} must keep ancestor {anc:?}");
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(checked > 100_000);
    }

    #[test]
    fn blocking_after_down_lists_every_blocking_surface_still_open_across_presets_and_popups() {
        let ord_id = SurfaceId::session(1);
        let child_id = SurfaceId::session(2);
        let pop_id = SurfaceId::popover(10);
        let ord_cases: &[(&str, Vec<SurfaceEntry>)] = &[
            ("explicit", vec![entry(ord_id, None, SurfacePreset::Explicit, SteerKeys::EMPTY)]),
            ("passes", vec![entry(ord_id, None, SurfacePreset::Passes, SteerKeys::EMPTY)]),
            ("at_press", vec![entry(ord_id, None, SurfacePreset::AtPress, SteerKeys::EMPTY)]),
            ("blocks_mouse_and_finger", vec![entry(ord_id, None, SurfacePreset::BlocksMouseAndFinger, SteerKeys::EMPTY)]),
            ("blocks_all", vec![entry(ord_id, None, SurfacePreset::BlocksAll, SteerKeys::EMPTY)]),
            ("pen_at_press", vec![entry(ord_id, None, SurfacePreset::PenAtPress, SteerKeys::EMPTY)]),
            (
                "zen_parent_with_blocking_child",
                vec![
                    entry(ord_id, None, SurfacePreset::AtPress, SteerKeys::EMPTY),
                    entry(child_id, Some(ord_id), SurfacePreset::BlocksMouseAndFinger, SteerKeys::EMPTY),
                ],
            ),
        ];
        let popup_presets: &[Option<SurfacePreset>] = &[
            None,
            Some(SurfacePreset::POPUP_PASS_THROUGH),
            Some(SurfacePreset::POPUP_PREVIEW),
            Some(SurfacePreset::POPUP_MODAL),
            Some(SurfacePreset::POPUP_MENU),
        ];

        for (label, base) in ord_cases {
            let leaf_id = base.last().unwrap().id;
            for &popup in popup_presets {
                let attach_modes: &[Option<SurfaceId>] = if popup.is_some() { &[None, Some(leaf_id)] } else { &[None] };
                for &pop_parent in attach_modes {
                    let mut entries = base.clone();
                    if let Some(p) = popup {
                        entries.push(entry(pop_id, pop_parent, p, SteerKeys::EMPTY));
                    }
                    let shielded = popup.is_some_and(SurfacePreset::shields_below);
                    for pointer in POINTERS {
                        let decision = decide_surfaces(&entries, SurfacePress::canvas(pointer));

                        let closes_on_down_by_rule = |e: &SurfaceEntry| -> bool {
                            if !e.preset.closes_outside() {
                                return false;
                            }
                            if !e.preset.is_popup() && shielded {
                                return false;
                            }
                            let mut cur = Some(e);
                            while let Some(node) = cur {
                                if node.preset.closes_outside()
                                    && !(shielded && !node.preset.is_popup())
                                    && node.preset.timing(pointer) == DismissPhase::Down
                                {
                                    return true;
                                }
                                cur = node.parent.and_then(|pid| entries.iter().find(|q| q.id == pid));
                            }
                            false
                        };
                        let expected: Vec<SurfaceId> = entries
                            .iter()
                            .filter(|e| {
                                !e.preset.is_popup()
                                    && e.preset.closes_outside()
                                    && e.preset.blocks_canvas(pointer)
                                    && !closes_on_down_by_rule(e)
                            })
                            .map(|e| e.id)
                            .collect();

                        assert_eq!(
                            decision.blocking_after_down.len(),
                            expected.len(),
                            "{label} popup={popup:?} parent={pop_parent:?} {pointer:?}: got {:?}, expected {:?}",
                            decision.blocking_after_down,
                            expected,
                        );
                        for &id in &expected {
                            assert!(
                                decision.blocking_after_down.contains(&id),
                                "{label} popup={popup:?} parent={pop_parent:?} {pointer:?}: missing {id:?} in {:?}",
                                decision.blocking_after_down,
                            );
                        }
                        if shielded && base.iter().any(|e| e.preset.blocks_canvas(pointer)) {
                            assert!(
                                decision.surface_down.is_empty() && decision.surface_up.is_empty(),
                                "{label} popup={popup:?} {pointer:?}: shielded close lists stay empty while blocking_after_down keeps blockers",
                            );
                            assert!(
                                !decision.blocking_after_down.is_empty(),
                                "{label} popup={popup:?} {pointer:?}: shielded blocking ordinary surface stays in blocking_after_down",
                            );
                        }
                    }
                }
            }
        }
    }
}

use super::*;
use crate::*;
use serde::{Deserialize, Serialize};
use std::num::NonZeroU64;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_OFFER_REVISION: AtomicU64 = AtomicU64::new(1);
fn alloc_offer_revision() -> u64 { NEXT_OFFER_REVISION.fetch_add(1, Ordering::Relaxed).max(1) }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ControlRef { pub revision: u64, pub surface: u32, pub slot: u32 }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ContactId { pub stream: u64, pub serial: NonZeroU64 }

impl ContactId {
    pub const fn new(stream: u64, serial: NonZeroU64) -> Self { Self { stream, serial } }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u32)]
pub enum ControlSurface {
    PhoneGrid = 0, PhoneRails = 1, Toolbar = 2, ToolPanel = 3,
    BrushSettings = 4, CanvasBar = 5, SettingsBar = 6, WorkspaceTiles = 7, LayerProperties = 8, PhoneMenu = 9,
}

impl ControlSurface {
    pub const COUNT: usize = 10;
    pub const ALL: [Self; Self::COUNT] = [
        Self::PhoneGrid, Self::PhoneRails, Self::Toolbar, Self::ToolPanel,
        Self::BrushSettings, Self::CanvasBar, Self::SettingsBar, Self::WorkspaceTiles, Self::LayerProperties, Self::PhoneMenu,
    ];
    pub const fn from_u32(v: u32) -> Option<Self> { if (v as usize) < Self::COUNT { Some(Self::ALL[v as usize]) } else { None } }
    pub const fn index(self) -> usize { self as usize }
    pub const fn bit(self) -> u32 { 1u32 << (self as u32) }
}

pub(crate) struct SurfaceMask;
impl SurfaceMask {
    pub const PHONE_GRID: u32 = ControlSurface::PhoneGrid.bit(); pub const PHONE_RAILS: u32 = ControlSurface::PhoneRails.bit();
    pub const TOOLBAR: u32 = ControlSurface::Toolbar.bit(); pub const TOOL_PANEL: u32 = ControlSurface::ToolPanel.bit();
    pub const BRUSH_SETTINGS: u32 = ControlSurface::BrushSettings.bit(); pub const CANVAS_BAR: u32 = ControlSurface::CanvasBar.bit();
    pub const SETTINGS_BAR: u32 = ControlSurface::SettingsBar.bit(); pub const WORKSPACE_TILES: u32 = ControlSurface::WorkspaceTiles.bit();
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "snake_case")]
pub enum ControlInput {
    Activate { source: ControlRef, action: Box<UiAction> },
    Tap { source: ControlRef },
    DoubleTap { source: ControlRef, action: Box<UiAction>, fallback: Option<Box<ControlInput>> },
    DoubleTapReset { source: ControlRef, fallback: Option<Box<ControlInput>> },
    OpenEditor { source: ControlRef },
    Down { source: ControlRef, id: ContactId, turn: u64, action: Box<UiAction> },
    Move { id: ContactId, action: Box<UiAction> },
    Up { id: ContactId, action: Box<UiAction> },
    Cancel { id: ContactId },
    Lost { id: ContactId },
}

impl ControlInput {
    pub fn activate(source: ControlRef, action: UiAction) -> UiAction { UiAction::Control { input: Self::Activate { source, action: Box::new(action) } } }
    pub fn tap(source: ControlRef) -> UiAction { UiAction::Control { input: Self::Tap { source } } }
    pub fn double_tap(source: ControlRef, action: UiAction, fallback: Option<ControlInput>) -> UiAction {
        UiAction::Control { input: Self::DoubleTap { source, action: Box::new(action), fallback: fallback.map(Box::new) } }
    }
    pub fn double_tap_reset(source: ControlRef, fallback: Option<ControlInput>) -> UiAction {
        UiAction::Control { input: Self::DoubleTapReset { source, fallback: fallback.map(Box::new) } }
    }
    pub fn open_editor(source: ControlRef) -> UiAction { UiAction::Control { input: Self::OpenEditor { source } } }
    pub fn down(source: ControlRef, id: ContactId, turn: u64, action: UiAction) -> UiAction { UiAction::Control { input: Self::Down { source, id, turn, action: Box::new(action) } } }
    pub fn moved(id: ContactId, action: UiAction) -> UiAction { UiAction::Control { input: Self::Move { id, action: Box::new(action) } } }
    pub fn up(id: ContactId, action: UiAction) -> UiAction { UiAction::Control { input: Self::Up { id, action: Box::new(action) } } }
    pub fn cancel(id: ContactId) -> UiAction { UiAction::Control { input: Self::Cancel { id } } }
    pub fn lost(id: ContactId) -> UiAction { UiAction::Control { input: Self::Lost { id } } }
    pub fn contact_id(&self) -> Option<ContactId> {
        match self {
            Self::Down { id, .. } | Self::Move { id, .. } | Self::Up { id, .. } | Self::Cancel { id } | Self::Lost { id } => Some(*id),
            Self::Activate { .. } | Self::Tap { .. } | Self::DoubleTap { .. } | Self::DoubleTapReset { .. } | Self::OpenEditor { .. } => None,
        }
    }
    fn source(&self) -> Option<ControlRef> {
        match self {
            Self::Activate { source, .. } | Self::Tap { source } | Self::DoubleTap { source, .. } | Self::DoubleTapReset { source, .. }
                | Self::OpenEditor { source } | Self::Down { source, .. } => Some(*source),
            Self::Move { .. } | Self::Up { .. } | Self::Cancel { .. } | Self::Lost { .. } => None,
        }
    }
    pub fn inner_action(&self) -> Option<&UiAction> {
        match self {
            Self::Activate { action, .. } | Self::DoubleTap { action, .. } | Self::Down { action, .. } | Self::Move { action, .. } | Self::Up { action, .. } => Some(action),
            Self::Tap { .. } | Self::DoubleTapReset { .. } | Self::OpenEditor { .. } | Self::Cancel { .. } | Self::Lost { .. } => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SettingResetBinding { pub entry_id: u64, pub control: ControlRef }
impl SettingResetBinding { pub const TRACK_FINGER_DIST: f32 = 24.0; }

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ResetPlan {
    Action(UiAction),
    ToggleTo { command: CommandId, target: bool, invoke: UiAction },
    Compound(Vec<UiAction>),
}

impl ResetPlan {
    pub(crate) fn toggle_to(command: CommandId, target: bool) -> Self {
        Self::ToggleTo { command, target, invoke: UiAction::Invoke { command } }
    }
    fn preview_action(&self) -> Option<&UiAction> {
        match self { Self::Action(a) => Some(a), Self::ToggleTo { invoke, .. } => Some(invoke), Self::Compound(a) => a.first() }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SliderBinding {
    pub binding: ToolbarNumericBinding, pub field: ToolSetting,
    pub edit: ControlRef, pub step: ControlRef, pub reset: Option<ControlRef>, pub bookmark: Option<ControlRef>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SliderFallback {
    pub numeric: NumericControl,
    pub value: f32,
}

pub(crate) type VectorPathTarget = (layer_core::OccurrenceHandle, Arc<std::collections::BTreeSet<layer_core::authored::vector::ItemId>>);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ControlTarget {
    PhoneGrid { adoption_serial: u64, document: u64, hidden: bool },
    Toolbar { context: ToolbarContext, adoption_serial: u64, vector_paths: Option<VectorPathTarget> },
    WorkspaceTiles { adoption_serial: u64, document: u64 },
    BrushSettings { serial: u64, context: ToolbarContext },
    CanvasBar {
        context: CanvasBarContext, document: u64, layer: Option<u64>, mask: bool,
        operation_serial: u64, crop_serial: u64,
        snap: Option<(u64, u64, layer_core::authored::vector::ItemId)>,
        vector_paths: Option<VectorPathTarget>,
    },
    SettingsBar { context: CanvasBarContext, toolbar: ToolbarContext, adoption_serial: u64, vector_paths: Option<VectorPathTarget> },
    FilterBar { context: CanvasBarContext, trial_serial: u64, plan_generation: u64, editor_epoch: u64, page: Option<String>, bw_channel: u8 },
    LayerProperties { document: u64, active: Option<u64>, layer: Option<(u64, u64)> },
    PhoneMenu { adoption_serial: u64, document: u64, route: PhoneMenuRoute, menu_serial: u64 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum TileMeaning {
    Capy, Menu,
    Control { control: ToolbarControl, transforming: bool, picking_color: bool },
    ToolGroup { group: ToolControlGroup, variant: ToolVariant, activation: ToolVariant, picking_color: bool },
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum OfferKind {
    Action(UiAction),
    Tile { anchor: DrawerAnchor, action: UiAction, meaning: TileMeaning, double_only: bool },
    ToolVariant { action: UiAction, anchor: DrawerAnchor, group: ToolControlGroup },
    HideCanvasBar,
    OpenBarEditor(CanvasBarContext, CanvasBarEditorGroup),
    Reset(ResetPlan),
}

impl OfferKind {
    fn template_action(&self) -> Option<&UiAction> {
        match self {
            Self::Action(a) | Self::Tile { action: a, .. } | Self::ToolVariant { action: a, .. } => Some(a),
            Self::HideCanvasBar | Self::OpenBarEditor(_, _) | Self::Reset(_) => None,
        }
    }
    fn accepts(&self, action: &UiAction) -> bool {
        match self {
            Self::Action(template) => action.same_control(template),
            Self::Tile { action: template, .. } | Self::ToolVariant { action: template, .. } => action == template,
            Self::HideCanvasBar => matches!(action, UiAction::Invoke { command: CommandId::ShowCanvasActionBar }),
            Self::OpenBarEditor(_, _) | Self::Reset(_) => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Offer { pub(crate) target: u32, pub(crate) group: Option<u64>, pub(crate) kind: OfferKind }

#[derive(Clone, Debug, PartialEq)]
pub struct Offers { pub revision: u64, pub surface: u32, pub(crate) entries: Box<[Offer]>, pub(crate) targets: Box<[ControlTarget]>, pub(crate) downs: Box<[ControlRef]> }

impl Offers {
    fn control_ref(&self, slot: usize) -> ControlRef { ControlRef { revision: self.revision, surface: self.surface, slot: slot as u32 } }
    fn action_ref(&self, slot: usize, action: &UiAction) -> ControlRef { if action.is_contact_action() { self.downs[slot] } else { self.control_ref(slot) } }
    pub(crate) fn down_slot(&self, source: ControlRef) -> Option<usize> {
        (source.surface == self.surface).then(|| self.downs.iter().position(|&d| d == source)
            .or_else(|| (self.revision == source.revision && (source.slot as usize) < self.entries.len()).then_some(source.slot as usize))).flatten()
    }
    pub fn find_action(&self, action: &UiAction) -> Option<ControlRef> {
        let single = |e: &Offer| !matches!(e.kind, OfferKind::Tile { double_only: true, .. });
        self.entries.iter().position(|e| single(e) && e.kind.template_action() == Some(action))
            .or_else(|| self.entries.iter().position(|e| single(e) && e.kind.accepts(action)))
            .map(|slot| self.action_ref(slot, action))
    }
    pub fn find_action_in_group(&self, group: u64, action: &UiAction) -> Option<ControlRef> {
        let single = |e: &Offer| e.group == Some(group) && !matches!(e.kind, OfferKind::Tile { double_only: true, .. });
        self.entries.iter().position(|e| single(e) && e.kind.template_action() == Some(action))
            .or_else(|| self.entries.iter().position(|e| single(e) && e.kind.accepts(action)))
            .map(|slot| self.action_ref(slot, action))
    }
    pub fn find_tile_double_click(&self, anchor: DrawerAnchor, action: &UiAction) -> Option<ControlRef> {
        self.entries.iter().position(|e| matches!(&e.kind, OfferKind::Tile { anchor: a, action: act, double_only: true, .. } if *a == anchor && act == action)).map(|s| self.control_ref(s))
    }
    pub fn offers_phone_tile(&self, id: u32) -> bool { self.find_action(&UiAction::Phone { action: PhoneAction::ActivateTile { id } }).is_some() }
    pub fn offers_header_item(&self, id: u32) -> bool { self.find_action(&UiAction::ActivateHeaderItem { id }).is_some() }
    pub(crate) fn wrap_action(&self, action: UiAction) -> Option<UiAction> {
        (!action.is_contact_action()).then(|| self.find_action(&action).map(|s| ControlInput::activate(s, action))).flatten()
    }
    pub(crate) fn open_bar_editor_ref(&self, context: CanvasBarContext, group: CanvasBarEditorGroup) -> Option<ControlRef> {
        self.entries.iter().position(|e| matches!(e.kind, OfferKind::OpenBarEditor(c, g) if c == context && g == group)).map(|s| self.control_ref(s))
    }
    fn unique_offer_slot(&self, mut pred: impl FnMut(&Offer) -> bool) -> Result<Option<usize>, ()> {
        let mut found = None;
        for (slot, e) in self.entries.iter().enumerate() {
            if pred(e) {
                if found.is_some() { return Err(()); }
                found = Some(slot);
            }
        }
        Ok(found)
    }
}

pub type BarResetList = Box<[(Arc<str>, SettingResetBinding)]>;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ControlOffers {
    pub(crate) surfaces: [Option<Arc<Offers>>; ControlSurface::COUNT],
    pub(crate) revocations: [u64; ControlSurface::COUNT],
    pub active_contacts: Box<[ContactId]>,
    pub active_contacts_seq: u64,
    pub phone_sliders: [Option<SliderBinding>; 2],
    pub toolbar_sliders: [Option<SliderBinding>; 2],
    pub toolbar_slider_fallbacks: [Option<SliderFallback>; 2],
    pub bar_resets: [BarResetList; 2],
    pub toolbar_option_resets: Box<[Option<SettingResetBinding>]>,
    pub settings_bar_tap_owner: Option<u64>,
    pub toolbar_tap_owner: Option<u64>,
}

impl ControlOffers {
    pub fn choose_variant_surface(anchor: DrawerAnchor) -> ControlSurface {
        if matches!(anchor, DrawerAnchor::Phone { .. }) { ControlSurface::PhoneGrid } else { ControlSurface::WorkspaceTiles }
    }
    pub fn tool_choice_surface(action: &UiAction) -> Option<ControlSurface> {
        match action {
            UiAction::ChooseToolVariant { anchor, .. } => Some(Self::choose_variant_surface(*anchor)),
            UiAction::Control { .. } => None,
            other if other.admitted_without_control_offer() => None,
            _ => Some(ControlSurface::ToolPanel),
        }
    }
    pub fn wrap_tool_choice(&self, action: UiAction) -> Option<UiAction> {
        match Self::tool_choice_surface(&action) {
            Some(surface) => self.wrap_action(surface, action),
            None => Some(action),
        }
    }
    pub fn surface(&self, surface: ControlSurface) -> Option<&Offers> { self.surfaces[surface.index()].as_deref() }
    pub fn surface_offers(&self, surface: ControlSurface) -> Option<Arc<Offers>> { self.surfaces[surface.index()].clone() }
    pub fn surface_revision(&self, surface: ControlSurface) -> Option<u64> { self.surface(surface).map(|o| o.revision) }
    pub fn surface_revocation(&self, surface: ControlSurface) -> u64 { self.revocations[surface.index()] }
    pub fn resolve_phone_slider(&self, index: usize) -> Option<&SliderBinding> { self.phone_sliders.get(index)?.as_ref() }
    pub fn resolve_toolbar_slider(&self, binding: ToolbarNumericBinding) -> Option<&SliderBinding> { self.toolbar_sliders[usize::from(binding == ToolbarNumericBinding::BrushStrength)].as_ref() }
    pub fn resolve_toolbar_slider_fallback(&self, binding: ToolbarNumericBinding) -> Option<&SliderFallback> { self.toolbar_slider_fallbacks[usize::from(binding == ToolbarNumericBinding::BrushStrength)].as_ref() }
    pub fn resolve_bar_reset(&self, slot: CanvasBarSlot, id: &str) -> Option<SettingResetBinding> {
        self.bar_resets[slot as usize].iter().find_map(|(k, b)| (k.as_ref() == id).then_some(*b))
    }
    pub fn resolve_toolbar_option_reset(&self, index: usize) -> Option<SettingResetBinding> {
        self.toolbar_option_resets.get(index).copied().flatten()
    }
    pub fn find_action(&self, surface: ControlSurface, action: &UiAction) -> Option<ControlRef> { self.surface(surface)?.find_action(action) }
    pub fn find_action_in_group(&self, surface: ControlSurface, group: u64, action: &UiAction) -> Option<ControlRef> {
        self.surface(surface)?.find_action_in_group(group, action)
    }
    pub fn wrap_action(&self, surface: ControlSurface, action: UiAction) -> Option<UiAction> { self.surface(surface)?.wrap_action(action) }
    pub fn wrap_action_in_group(&self, surface: ControlSurface, group: u64, action: UiAction) -> Option<UiAction> {
        (!action.is_contact_action()).then(|| self.find_action_in_group(surface, group, &action).map(|s| ControlInput::activate(s, action))).flatten()
    }
    pub fn has_ref(&self, source: ControlRef) -> bool {
        ControlSurface::from_u32(source.surface).and_then(|s| self.surface(s)).is_some_and(|o| o.down_slot(source).is_some())
    }
    pub fn refresh_surface_action_ref(&self, cap_o: &Offers, surface: ControlSurface, group: Option<u64>, action: &UiAction) -> Option<ControlRef> {
        let live_o = self.surface(surface)?;
        let ok = |e: &Offer| !matches!(e.kind, OfferKind::Tile { double_only: true, .. }) && e.kind.accepts(action);
        let cap_slot = match cap_o.unique_offer_slot(|e| e.group == group && ok(e)).ok()? {
            Some(slot) => slot,
            None if group.is_none() => cap_o.unique_offer_slot(ok).ok()??,
            None => return None,
        };
        let cap = &cap_o.entries[cap_slot];
        let target = cap_o.targets.get(cap.target as usize)?;
        let slot = live_o.unique_offer_slot(|e| {
            e.group == cap.group && live_o.targets.get(e.target as usize) == Some(target)
                && std::mem::discriminant(&e.kind) == std::mem::discriminant(&cap.kind)
                && e.kind.template_action().map(std::mem::discriminant) == cap.kind.template_action().map(std::mem::discriminant)
                && ok(e)
        }).ok()??;
        if action.is_contact_action() { (cap_o.downs[cap_slot] == live_o.downs[slot]).then_some(live_o.downs[slot]) }
        else { Some(live_o.control_ref(slot)) }
    }
    pub fn refresh_action_ref(&self, captured: &Self, surface: ControlSurface, group: Option<u64>, action: &UiAction) -> Option<ControlRef> {
        self.refresh_surface_action_ref(captured.surface(surface)?, surface, group, action)
    }
    pub fn refresh_reset(&self, captured: &Self, surface: ControlSurface, reset: SettingResetBinding) -> Option<SettingResetBinding> {
        if reset.control.surface != surface as u32 { return None; }
        let cap_o = captured.surface(surface).filter(|o| o.revision == reset.control.revision)?;
        let cap = cap_o.entries.get(reset.control.slot as usize).filter(|e| matches!(e.kind, OfferKind::Reset(_)))?;
        let target = cap_o.targets.get(cap.target as usize)?;
        let live_o = self.surface(surface)?;
        let slot = live_o.unique_offer_slot(|e| e.group == cap.group && live_o.targets.get(e.target as usize) == Some(target) && e.kind == cap.kind).ok()??;
        Some(SettingResetBinding { entry_id: reset.entry_id, control: live_o.control_ref(slot) })
    }
    pub fn open_bar_editor(&self, source: ControlRef) -> Option<(CanvasBarContext, CanvasBarEditorGroup)> {
        let offers = self.surface(ControlSurface::from_u32(source.surface)?).filter(|o| o.revision == source.revision)?;
        match offers.entries.get(source.slot as usize)?.kind { OfferKind::OpenBarEditor(c, g) => Some((c, g)), _ => None }
    }
    pub fn open_bar_editor_ref(&self, context: CanvasBarContext, group: CanvasBarEditorGroup) -> Option<ControlRef> {
        self.surface(ControlSurface::CanvasBar)?.open_bar_editor_ref(context, group)
    }
}

#[derive(Hash)]
enum ActionControlKey<'a> {
    ToolSetting(&'a str),
    EffectProperty(u64, &'a str),
    Gradient(&'a GradientDestination),
    BrushCurve(crate::BrushCurveKey),
    CalibrationCurve(u8),
    Other,
}

fn action_control_key(action: &UiAction) -> ActionControlKey<'_> {
    match action {
        UiAction::ToolSettingContact { id, .. }
        | UiAction::SetToolSetting { id, .. }
        | UiAction::StepToolSetting { id, .. }
        | UiAction::ResetToolSetting { id, .. }
        | UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id } } => ActionControlKey::ToolSetting(id.as_str()),
        UiAction::Effect { action } => {
            let inner = match action { EffectAction::Gesture { action, .. } => action.as_ref(), other => other };
            match inner {
                EffectAction::Number { layer, key, .. }
                | EffectAction::Set { layer, key, .. }
                | EffectAction::Reset { layer, key }
                | EffectAction::CurveContact { layer, key, .. }
                | EffectAction::CurveRemoveAt { layer, key, .. }
                | EffectAction::CurveKey { layer, key, .. }
                | EffectAction::CurvePoint { layer, key, .. }
                | EffectAction::CurveSelectPoint { layer, key, .. }
                | EffectAction::CurveNumber { layer, key, .. } => ActionControlKey::EffectProperty(*layer, key.as_str()),
                EffectAction::LayerOpacity { layer, .. } => ActionControlKey::EffectProperty(*layer, "opacity"),
                EffectAction::Gradient { target, .. } => ActionControlKey::Gradient(target),
                _ => ActionControlKey::Other,
            }
        }
        UiAction::CurveEditor { target: CurveEditorTarget::Effect { layer, key }, .. } => ActionControlKey::EffectProperty(*layer, key.as_str()),
        UiAction::CurveEditor { target: CurveEditorTarget::BrushInput { key }, .. } => ActionControlKey::BrushCurve(*key),
        UiAction::CurveEditor { target: CurveEditorTarget::Pressure { .. }, .. } => ActionControlKey::CalibrationCurve(0),
        UiAction::CurveEditor { target: CurveEditorTarget::Tilt { .. }, .. } => ActionControlKey::CalibrationCurve(1),
        _ => ActionControlKey::Other,
    }
}

fn requires_prior_tap(kind: &OfferKind, action: &UiAction) -> bool {
    matches!(kind, OfferKind::Tile { double_only: true, .. })
        || matches!(
            action,
            UiAction::DoubleClickTool { .. }
                | UiAction::CurveEditor { action: CurveEditorAction::RemoveAt { first_point: Some(_), .. }, .. }
                | UiAction::Effect { action: EffectAction::CurveRemoveAt { first_point: Some(_), .. } }
        )
}

fn hash_of(v: impl std::hash::Hash) -> u64 {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    v.hash(&mut h);
    h.finish()
}

impl Offer {
    pub(crate) fn lookup_key(&self) -> u64 { self.lookup_key_for(self.target) }
    pub(crate) fn lookup_key_for(&self, target: u32) -> u64 {
        let detail = match self.kind.template_action() {
            Some(UiAction::BrushSettings { action }) => Some(hash_of(action.lookup_key())),
            Some(UiAction::ChooseToolVariant { anchor, variant }) => Some(hash_of((anchor, variant))),
            _ => None,
        };
        let action = self.kind.template_action().map(|action| (std::mem::discriminant(action), action_control_key(action)));
        hash_of((target, self.group, std::mem::discriminant(&self.kind), action, detail))
    }
}

fn is_down_offer(offer: &Offer) -> bool {
    matches!(&offer.kind, OfferKind::Action(UiAction::ToolSettingContact { .. }
        | UiAction::Effect { action: EffectAction::Gradient { .. } | EffectAction::Number { .. } | EffectAction::LayerOpacity { .. } }
        | UiAction::CurveEditor { target: CurveEditorTarget::Effect { .. } | CurveEditorTarget::BrushInput { .. }, .. }))
}

fn carry_down_refs(prev: &Offers, entries: &[Offer], targets: &[ControlTarget], buckets: &std::collections::HashMap<u64, Vec<usize>>, downs: &mut [ControlRef]) {
    let target_map: Vec<_> = prev.targets.iter().map(|t| targets.iter().position(|nt| nt == t).map(|i| i as u32)).collect();
    let mut claim: Vec<Option<Option<usize>>> = vec![None; entries.len()];
    for (p_slot, p) in prev.entries.iter().enumerate().filter(|(_, e)| is_down_offer(e)) {
        let Some(nt) = target_map.get(p.target as usize).copied().flatten() else { continue; };
        let (Some(pa), Some(bucket)) = (p.kind.template_action(), buckets.get(&p.lookup_key_for(nt))) else { continue; };
        let hits: Vec<usize> = bucket.iter().copied().filter(|&ns| {
            let n = &entries[ns];
            n.target == nt && n.group == p.group && is_down_offer(n)
                && std::mem::discriminant(&p.kind) == std::mem::discriminant(&n.kind)
                && n.kind.template_action().is_some_and(|na| std::mem::discriminant(pa) == std::mem::discriminant(na) && n.kind.accepts(pa) && p.kind.accepts(na))
        }).collect();
        if hits.len() == 1 { claim[hits[0]] = Some(if claim[hits[0]].is_none() { Some(p_slot) } else { None }); }
        else { for ns in hits { claim[ns] = Some(None); } }
    }
    for (ns, p_slot) in claim.into_iter().enumerate() { if let Some(Some(ps)) = p_slot { downs[ns] = prev.downs[ps]; } }
}

fn control_instance_key(surface: ControlSurface, target: &ControlTarget, offer: &Offer) -> u64 {
    if let Some(group) = offer.group { return hash_of((surface, target, 6u8, group)); }
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    surface.hash(&mut h);
    target.hash(&mut h);
    match &offer.kind {
        OfferKind::Tile { anchor, meaning, .. } => { 1u8.hash(&mut h); anchor.hash(&mut h); meaning.hash(&mut h); }
        OfferKind::Action(template) => { 2u8.hash(&mut h); action_control_key(template).hash(&mut h); }
        OfferKind::ToolVariant { anchor, group, .. } => { 3u8.hash(&mut h); anchor.hash(&mut h); group.hash(&mut h); }
        OfferKind::HideCanvasBar => { 4u8.hash(&mut h); }
        OfferKind::OpenBarEditor(ctx, grp) => { 5u8.hash(&mut h); ctx.hash(&mut h); std::mem::discriminant(grp).hash(&mut h); }
        OfferKind::Reset(_) => { 7u8.hash(&mut h); }
    }
    h.finish()
}

fn setting_template(id: &str) -> UiAction { UiAction::ToolSettingContact { id: id.into(), phase: ContactPhase::Down, value: None, gesture_id: 0 } }
fn effect_number_template(layer: u64, key: &str) -> UiAction {
    UiAction::Effect { action: EffectAction::Number { layer, key: key.into(), operation: NumericOperation::Value { value: 0.0 } } }
}

struct OfferBuilder { entries: Vec<Offer>, targets: Vec<ControlTarget>, current_group: Option<u64>, slots: std::collections::HashMap<u64, Vec<usize>> }

impl OfferBuilder {
    fn new() -> Self { Self { entries: Vec::new(), targets: Vec::new(), current_group: None, slots: Default::default() } }
    fn target(&mut self, target: ControlTarget) -> u32 {
        if let Some(i) = self.targets.iter().position(|t| t == &target) { return i as u32; }
        self.targets.push(target);
        (self.targets.len() - 1) as u32
    }
    fn push_kind(&mut self, target: u32, kind: OfferKind) -> usize {
        let offer = Offer { target, group: self.current_group, kind };
        let alike = self.slots.entry(offer.lookup_key()).or_default();
        if let Some(&slot) = alike.iter().find(|&&slot| self.entries[slot] == offer) { return slot; }
        let slot = self.entries.len();
        alike.push(slot);
        self.entries.push(offer);
        slot
    }
    fn push_option_grouped(&mut self, target: u32, group: Option<u64>, option: &ToolOption, reset: Option<ResetPlan>) -> Option<usize> {
        let prev = std::mem::replace(&mut self.current_group, group);
        self.push_option(target, option);
        let slot = match (group, reset) {
            (Some(_), Some(plan)) => Some(self.push_kind(target, OfferKind::Reset(plan))),
            _ => None,
        };
        self.current_group = prev;
        slot
    }
    fn push_tile(&mut self, target: u32, anchor: DrawerAnchor, action: UiAction, meaning: TileMeaning, double_click: Option<&UiAction>) {
        let _ = self.push_kind(target, OfferKind::Tile { anchor, action, meaning, double_only: false });
        if let Some(dc) = double_click { let _ = self.push_kind(target, OfferKind::Tile { anchor, action: dc.clone(), meaning, double_only: true }); }
    }
    fn push_action(&mut self, target: u32, action: UiAction) { let _ = self.push_kind(target, OfferKind::Action(action)); }
    fn push_setting(&mut self, target: u32, id: &str) {
        self.push_action(target, setting_template(id));
        self.push_action(target, UiAction::StepToolSetting { id: id.into(), steps: 0.0 });
        self.push_action(target, UiAction::ResetToolSetting { id: id.into() });
    }
    fn push_brush_setting(&mut self, target: u32, id: &str) {
        self.push_setting(target, id);
        self.push_action(target, UiAction::BrushSettings { action: BrushSettingsAction::ResetSetting { id: id.into() } });
    }
    fn push_brush_menu(&mut self, target: u32, menu: &[BrushRowMenuItem]) {
        for item in menu { if let BrushRowMenuItem::Action { action, .. } = item { self.push_action(target, action.clone()); } }
    }
    fn push_brush_choice(&mut self, target: u32, choice: &crate::brush_settings::BrushSettingsChoice) {
        self.push_option(target, &choice.option);
        if let Some(id) = choice.id() {
            self.push_action(target, UiAction::ResetToolSetting { id: id.into() });
            if choice.in_tool_panel.is_some() { self.push_action(target, UiAction::BrushSettings { action: BrushSettingsAction::ShowInToolPanel { setting: id.into() } }); }
        }
        self.push_brush_menu(target, &choice.menu);
    }
    fn push_option(&mut self, target: u32, option: &ToolOption) {
        match option {
            ToolOption::Action { state, menu, .. } => {
                if state.enabled { self.push_action(target, UiAction::Invoke { command: state.id }); }
                if let Some(menu) = menu { self.push_menu_sections(target, &menu.sections); }
            }
            ToolOption::Button { item, .. } if item.enabled => self.push_action(target, item.action.clone()),
            ToolOption::Choice { items, .. } | ToolOption::Checklist { items, .. } => {
                for item in items.iter().filter(|i| i.enabled) { self.push_action(target, item.action.clone()); }
            }
            ToolOption::Numeric(field) => self.push_setting(target, field.id),
            ToolOption::Range { bounds, .. } => for field in bounds { self.push_setting(target, field.id); },
            ToolOption::Gradient(c) if !c.disabled => if let Some(g) = &c.gradient {
                self.push_action(target, UiAction::Effect { action: EffectAction::Gradient { target: g.destination.clone(), edit: GradientEdit::Reset } });
            },
            ToolOption::Property { layer, control, .. } if !control.disabled => self.push_property_control(target, *layer, control),
            ToolOption::Levels(model) => for m in model.markers().into_iter().filter(|m| m.enabled) {
                self.push_action(target, effect_number_template(model.layer, &m.key));
                self.push_action(target, UiAction::Effect { action: EffectAction::Reset { layer: model.layer, key: m.key.clone() } });
            },
            _ => {}
        }
    }
    fn push_property_control(&mut self, target: u32, layer: u64, control: &PropertyControl) {
        let key = &control.key;
        match &control.kind {
            PropertyKind::Number { .. } => { self.push_action(target, effect_number_template(layer, key)); self.push_action(target, UiAction::Effect { action: EffectAction::Reset { layer, key: key.clone() } }); }
            PropertyKind::Choice { .. } if let Some(action) = control.picker_action(layer) => {
                self.push_action(target, action);
                if control.font.as_ref().is_some_and(|f| f.original.is_some()) { self.push_action(target, FontRowView::use_original(layer)); }
            }
            PropertyKind::Choice { options } => for i in 0..options.len() { self.push_action(target, UiAction::Effect { action: EffectAction::Set { layer, key: key.clone(), value: layer_core::EffectValue::Choice(i as u32) } }); },
            PropertyKind::Toggle => for v in [false, true] { self.push_action(target, UiAction::Effect { action: EffectAction::Set { layer, key: key.clone(), value: layer_core::EffectValue::Toggle(v) } }); },
            PropertyKind::Color { .. } => self.push_action(target, UiAction::Effect { action: EffectAction::UseCurrentColor { layer, key: key.clone() } }),
            PropertyKind::Curve => {
                self.push_action(target, UiAction::CurveEditor { target: CurveEditorTarget::Effect { layer, key: key.clone() }, action: CurveEditorAction::Reset });
                self.push_action(target, UiAction::Effect { action: EffectAction::Reset { layer, key: key.clone() } });
            }
            PropertyKind::Gradient => if let Some(g) = &control.gradient { self.push_action(target, UiAction::Effect { action: EffectAction::Gradient { target: g.destination.clone(), edit: GradientEdit::Reset } }); },
            PropertyKind::Action { action } => self.push_action(target, (**action).clone()),
        }
    }
    fn push_panel_number(&mut self, target: u32, n: &crate::tool_panel::ToolPanelNumber) {
        self.push_setting(target, n.setting.id);
        if let Some(reset) = &n.reset { self.push_action(target, reset.action.clone()); }
        for d in &n.setting.details.dynamics { self.push_setting(target, d.setting.id); }
    }
    fn push_menu_sections(&mut self, target: u32, sections: &[Vec<ContextMenuItem>]) {
        visit_enabled_menu_actions(sections, &mut |a| self.push_action(target, a.clone()));
    }
}

pub(super) fn visit_enabled_menu_actions(sections: &[Vec<ContextMenuItem>], f: &mut impl FnMut(&UiAction)) {
    for item in sections.iter().flatten() {
        if item.enabled && let Some(action) = &item.action { f(action); }
        if !item.sections.is_empty() { visit_enabled_menu_actions(&item.sections, f); }
    }
}

pub(crate) use super::session_edit_last_stroke::{ActiveSettingEdit, SettingEditKind, SettingStart};

#[derive(Clone, PartialEq)]
pub(crate) enum EffectEditKind {
    ToolGradient,
    EffectProperty { layer: u64, key: String, layer_opacity: bool, trial_serial: Option<u64> },
    EffectCurve { layer: u64, key: String, trial_serial: Option<u64> },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct EditPlaces(u16);

impl EditPlaces {
    pub const NONE: Self = Self(0);
    pub const SIZE: Self = Self(1 << 0);
    pub const COLOR: Self = Self(1 << 1);
    pub const DRAWING: Self = Self(1 << 2);
    pub const PRESSURE: Self = Self(1 << 3);
    pub const TILT: Self = Self(1 << 4);
    pub const BRUSH_CURVE: Self = Self(1 << 5);
    pub const STRENGTH: Self = Self(1 << 6);
    pub const HARDNESS: Self = Self(1 << 7);
    pub const ASPECT: Self = Self(1 << 8);
    pub const ANGLE: Self = Self(1 << 9);
    pub const SCATTER_ALONG: Self = Self(1 << 10); pub const SCATTER_ACROSS: Self = Self(1 << 11);
    pub const SHIFT_ALONG: Self = Self(1 << 12); pub const SHIFT_ACROSS: Self = Self(1 << 13);
    const TIP: Self = Self(Self::HARDNESS.0 | Self::ASPECT.0 | Self::ANGLE.0 | Self::SCATTER_ALONG.0 | Self::SCATTER_ACROSS.0 | Self::SHIFT_ALONG.0 | Self::SHIFT_ACROSS.0);
    pub const BRUSH: Self = Self(Self::SIZE.0 | Self::STRENGTH.0 | Self::TIP.0);
    pub const fn is_empty(self) -> bool { self.0 == 0 }
    pub const fn overlaps(self, other: Self) -> bool { (self.0 & other.0) != 0 }
    pub const fn union(self, other: Self) -> Self { Self(self.0 | other.0) }
    pub const fn without(self, other: Self) -> Self { Self(self.0 & !other.0) }
    pub const fn is_live_brush(self) -> bool { self.0.count_ones() == 1 && self.overlaps(Self::BRUSH) }
    pub const fn tip_bit(self) -> u8 { if self.0.count_ones() == 1 && self.overlaps(Self::TIP) { (self.0 >> 7) as u8 } else { 0 } }
    pub const fn for_tip_bit(bit: u8) -> Option<Self> { if bit.count_ones() == 1 && bit <= layer_core::StrokeInkTip::ALL { Some(Self((bit as u16) << 7)) } else { None } }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EditContactPhase { Down, Move, End }

impl EditContactPhase {
    fn from_contact(phase: ContactPhase) -> Self {
        match phase { ContactPhase::Down => Self::Down, ContactPhase::Move => Self::Move, ContactPhase::Up | ContactPhase::Cancel => Self::End }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct StartDeps(u8);

impl StartDeps {
    pub const NONE: Self = Self(0);
    pub const DESTINATION: Self = Self(1 << 0);
    pub const SIZE: Self = Self(1 << 1);
    pub const COLOR: Self = Self(1 << 2);
    pub const GUIDE: Self = Self(1 << 3);
    pub const SOURCE: Self = Self(1 << 4);
    pub const STRENGTH: Self = Self(1 << 5);
    pub const BRUSH: Self = Self(Self::SIZE.0 | Self::STRENGTH.0);
    pub const ALL: Self = Self(0b11_1111);
    pub const fn overlaps(self, other: Self) -> bool { (self.0 & other.0) != 0 }
    pub const fn union(self, other: Self) -> Self { Self(self.0 | other.0) }
    pub const fn from_places(places: EditPlaces) -> Self {
        let mut s = 0u8;
        if places.overlaps(EditPlaces::SIZE) { s |= Self::SIZE.0; }
        if places.overlaps(EditPlaces::STRENGTH) { s |= Self::STRENGTH.0; }
        if places.overlaps(EditPlaces::TIP.union(EditPlaces::BRUSH_CURVE).union(EditPlaces::PRESSURE).union(EditPlaces::TILT)) { s |= Self::BRUSH.0; }
        if places.overlaps(EditPlaces::COLOR) { s |= Self::COLOR.0; }
        Self(s)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct EditAction { pub contact: Option<(Option<ContactId>, EditContactPhase)>, pub places: EditPlaces, pub start: StartDeps }

impl EditAction {
    pub const NONE: Self = Self { contact: None, places: EditPlaces::NONE, start: StartDeps::NONE };
    pub const fn write(places: EditPlaces) -> Self { Self { contact: None, places, start: StartDeps::from_places(places) } }
    pub const fn start_only(start: StartDeps) -> Self { Self { contact: None, places: EditPlaces::NONE, start } }
    pub const fn with_start(mut self, start: StartDeps) -> Self { self.start = self.start.union(start); self }
    pub const fn contact(id: Option<ContactId>, phase: EditContactPhase, places: EditPlaces) -> Self {
        Self { contact: Some((id, phase)), places, start: StartDeps::from_places(places) }
    }
    pub const fn down_id(self) -> Option<ContactId> { match self.contact { Some((id, EditContactPhase::Down)) => id, Some((_, EditContactPhase::Move | EditContactPhase::End)) | None => None } }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct BarTap { pub instance: u64, pub carry: Option<(u64, u64)> }

struct ResolvedDown { surface: ControlSurface, trial_serial: Option<u64>, tap: BarTap, places: EditPlaces }
type OptionResetSlot = (u64, usize);
type BarResetSlot = (Arc<str>, u64, usize);
type ToolbarOffers = (Option<OfferBuilder>, [Option<ToolSetting>; 2], Vec<Option<OptionResetSlot>>);

pub(crate) struct ActiveEffectEdit { pub id: ContactId, pub surface: ControlSurface, pub tap: BarTap, pub kind: EffectEditKind }
pub(crate) struct ActiveBrushCurveEdit { pub id: ContactId, pub surface: ControlSurface, pub tap_instance: u64, pub preset: u32, pub target: CurveEditorTarget }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LastTap { presented: u64, left: u64 }

impl LastTap { fn at(key: u64) -> Self { Self { presented: key, left: key } } }

pub(crate) struct ControlOfferStore {
    pub adoption_serial: u64, pub brush_settings_serial: u64, pub crop_serial: u64,
    pub surfaces: [Option<Arc<Offers>>; ControlSurface::COUNT],
    pressed: Vec<Arc<Offers>>,
    revocations: [u64; ControlSurface::COUNT],
    revoked_mask: u32,
    last_serial_by_stream: Vec<(u64, u64)>,
    last_tap: Option<LastTap>,
    pub active_settings: Vec<ActiveSettingEdit>,
    pub active_effect: Option<ActiveEffectEdit>,
    pub active_brush_curve: Option<ActiveBrushCurveEdit>,
    pub acting: Option<ControlSurface>,
    pub owned_edit: EditPlaces,
    pub resuming_down: Option<ContactId>,
}

impl Default for ControlOfferStore {
    fn default() -> Self {
        Self {
            adoption_serial: 1, brush_settings_serial: 0, crop_serial: 0, surfaces: Default::default(), pressed: Vec::new(),
            revocations: [0; ControlSurface::COUNT],
            revoked_mask: u32::MAX, last_serial_by_stream: Vec::new(), last_tap: None, active_settings: Vec::new(), active_effect: None, active_brush_curve: None,
            acting: None, owned_edit: EditPlaces::NONE, resuming_down: None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RetireEnd { Finish, Cancel }

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Owner { Ring(ContactId), Wheel, Setting(ContactId), Effect, BrushCurve, Color, Proof, Pressure, Tilt }

#[derive(Clone, Copy)]
pub(crate) struct HeldEdit {
    pub owner: Owner,
    pub id: Option<ContactId>,
    pub places: EditPlaces,
    pub surface: Option<ControlSurface>,
}

impl ControlOfferStore {
    pub fn bump_adoption_serial(&mut self) { self.adoption_serial = self.adoption_serial.wrapping_add(1).max(1); }
    pub fn bump_brush_settings_serial(&mut self) { self.brush_settings_serial = self.brush_settings_serial.wrapping_add(1).max(1); }
    pub fn bump_crop_serial(&mut self) { self.crop_serial = self.crop_serial.wrapping_add(1).max(1); }
    pub(crate) fn setting(&self, key: ContactId) -> Option<&ActiveSettingEdit> { self.active_settings.iter().find(|e| e.id == key) }
    pub(crate) fn setting_mut(&mut self, key: ContactId) -> Option<&mut ActiveSettingEdit> { self.active_settings.iter_mut().find(|e| e.id == key) }
    pub(crate) fn take_setting(&mut self, key: ContactId) -> Option<ActiveSettingEdit> { self.active_settings.iter().position(|e| e.id == key).map(|i| self.active_settings.remove(i)) }
    pub(crate) fn has_active_setting(&self, id: ContactId) -> bool { self.active_settings.iter().any(|e| !e.legacy_zero && e.ring.is_none() && e.id == id) }
    pub(crate) fn has_active_control_edit(&self, id: ContactId) -> bool {
        self.has_active_setting(id) || self.active_effect.as_ref().is_some_and(|e| e.id == id) || self.active_brush_curve.as_ref().is_some_and(|e| e.id == id)
    }
    pub(crate) fn serial_acceptable(&self, id: ContactId) -> bool {
        self.last_serial_by_stream.iter().find(|(s, _)| *s == id.stream).is_none_or(|(_, last)| id.serial.get() > *last)
    }
    pub(crate) fn record_contact(&mut self, id: ContactId) {
        if let Some((_, last)) = self.last_serial_by_stream.iter_mut().find(|(s, _)| *s == id.stream) { *last = (*last).max(id.serial.get()); }
        else { self.last_serial_by_stream.push((id.stream, id.serial.get())); }
    }
    pub fn offers(&self, surface: ControlSurface) -> Option<&Offers> { self.surfaces[surface.index()].as_deref() }
    fn presented_slot(&self, source: ControlRef) -> Option<(&Arc<Offers>, usize)> {
        self.surfaces[ControlSurface::from_u32(source.surface)?.index()].iter().chain(&self.pressed).find_map(|o| o.down_slot(source).map(|slot| (o, slot)))
    }
    pub(crate) fn keep_pressed(&mut self, input: &ControlInput) {
        let offers = input.source().filter(|s| s.surface != ControlSurface::LayerProperties as u32).and_then(|s| self.presented_slot(s).map(|(o, _)| Arc::clone(o)));
        self.pressed.extend(offers);
    }
    fn commit_surface(&mut self, surface: ControlSurface, builder: Option<OfferBuilder>) -> Option<Arc<Offers>> {
        let (idx, bit) = (surface.index(), surface.bit());
        let Some(builder) = builder else { self.surfaces[idx] = None; self.revoked_mask |= bit; return None; };
        let (entries, targets) = (builder.entries.into_boxed_slice(), builder.targets.into_boxed_slice());
        if self.revoked_mask & bit == 0 && let Some(prev) = &self.surfaces[idx] && prev.entries == entries && prev.targets == targets {
            return Some(Arc::clone(prev));
        }
        let revision = alloc_offer_revision();
        let mut downs: Box<[ControlRef]> = (0..entries.len()).map(|slot| ControlRef { revision, surface: surface as u32, slot: slot as u32 }).collect();
        if self.revoked_mask & bit == 0 && let Some(prev) = self.surfaces[idx].as_deref() {
            carry_down_refs(prev, &entries, &targets, &builder.slots, &mut downs);
        }
        let offers = Arc::new(Offers { revision, surface: surface as u32, entries, targets, downs });
        self.surfaces[idx] = Some(Arc::clone(&offers));
        self.revoked_mask &= !bit;
        Some(offers)
    }
}

fn slider_binding_from(offers: &Offers, binding: ToolbarNumericBinding, field: ToolSetting, with_bookmark: bool) -> SliderBinding {
    let edit = offers.find_action(&setting_template(field.id)).expect("slider edit offer");
    let step = offers.find_action(&UiAction::StepToolSetting { id: field.id.into(), steps: 0.0 }).expect("slider step offer");
    let reset = offers.find_action(&UiAction::ResetToolSetting { id: field.id.into() });
    let control = if binding == ToolbarNumericBinding::BrushSize { ToolbarControl::BrushSizeSlider } else { ToolbarControl::BrushStrengthSlider };
    let bookmark = with_bookmark.then(|| offers.find_action(&UiAction::ToggleSliderBookmark { control })).flatten();
    SliderBinding { binding, field, edit, step, reset, bookmark }
}

fn setting_parts(action: &UiAction) -> Option<(&str, Option<f32>)> {
    match action {
        UiAction::ToolSettingContact { id, value, .. } => Some((id.as_str(), *value)),
        UiAction::SetToolSetting { id, value } => Some((id.as_str(), Some(*value))),
        _ => None,
    }
}

fn unwrap_effect_gesture(mut action: &EffectAction) -> &EffectAction {
    while let EffectAction::Gesture { action: inner, .. } = action { action = inner.as_ref(); }
    action
}

fn effect_edit_kind(action: &EffectAction, trial_serial: Option<u64>) -> Option<EffectEditKind> {
    match unwrap_effect_gesture(action) {
        EffectAction::Gradient { target: GradientDestination::Tool { .. }, .. } => Some(EffectEditKind::ToolGradient),
        EffectAction::LayerOpacity { layer, .. } => Some(EffectEditKind::EffectProperty { layer: *layer, key: "opacity".into(), layer_opacity: true, trial_serial: None }),
        EffectAction::Gradient { target: GradientDestination::Effect { layer, key, .. }, .. } | EffectAction::Set { layer, key, .. } | EffectAction::Number { layer, key, .. } => {
            Some(EffectEditKind::EffectProperty { layer: *layer, key: key.clone(), layer_opacity: false, trial_serial })
        }
        EffectAction::CurveContact { layer, key, .. } => Some(EffectEditKind::EffectCurve { layer: *layer, key: key.clone(), trial_serial }),
        _ => None,
    }
}

fn effect_phase_action(phase: ContactPhase, action: UiAction) -> Option<EffectAction> {
    match action {
        UiAction::Effect { mut action } => {
            while let EffectAction::Gesture { action: inner, .. } = action { action = *inner; }
            match effect_edit_kind(&action, None)? {
                EffectEditKind::ToolGradient | EffectEditKind::EffectProperty { .. } => Some(EffectAction::Gesture { phase, action: Box::new(action) }),
                EffectEditKind::EffectCurve { .. } => Some(action),
            }
        }
        UiAction::CurveEditor { target: CurveEditorTarget::Effect { layer, key }, action: action @ CurveEditorAction::Contact { .. } } => Some(action.effect(layer, &key)),
        _ => None,
    }
}

fn is_cancel_phase(action: &UiAction) -> bool {
    match action {
        UiAction::ToolSettingContact { phase: ContactPhase::Cancel, .. }
        | UiAction::CurveEditor { action: CurveEditorAction::Contact { phase: ContactPhase::Cancel, .. }, .. } => true,
        UiAction::Effect { action } => {
            let mut cur = action;
            loop {
                match cur {
                    EffectAction::Gesture { phase: ContactPhase::Cancel, .. }
                    | EffectAction::CurveContact { phase: ContactPhase::Cancel, .. } => break true,
                    EffectAction::Gesture { action: inner, .. } => cur = inner.as_ref(),
                    _ => break false,
                }
            }
        }
        _ => false,
    }
}

fn is_valid_contact_payload(action: &UiAction) -> bool {
    if is_cancel_phase(action) { return false; }
    match action {
        UiAction::ToolSettingContact { .. } | UiAction::SetToolSetting { .. } => true,
        UiAction::CurveEditor { action: CurveEditorAction::Contact { .. }, .. } => true,
        UiAction::Effect { action } => matches!(
            unwrap_effect_gesture(action),
            EffectAction::Gradient { .. }
                | EffectAction::LayerOpacity { .. }
                | EffectAction::Set { .. }
                | EffectAction::Number { .. }
                | EffectAction::CurveContact { .. }
        ),
        _ => false,
    }
}

fn unwrap_control_action(action: &UiAction) -> &UiAction {
    match action { UiAction::Control { input: ControlInput::Activate { action, .. } } => action, other => other }
}

fn wrap_tool_menu_items(items: &mut [ContextMenuItem], controls: &ControlOffers) -> bool {
    let mut changed = false;
    for item in items {
        if item.enabled && let Some(action) = item.action.as_ref() {
            let raw = unwrap_control_action(action);
            if ControlOffers::tool_choice_surface(raw).is_some() {
                match controls.wrap_tool_choice(raw.clone()) {
                    Some(wrapped) if item.action.as_ref() != Some(&wrapped) => { item.action = Some(wrapped); changed = true; }
                    None => { item.enabled = false; item.action = None; changed = true; }
                    _ => {}
                }
            }
        }
        for section in &mut item.sections { changed |= wrap_tool_menu_items(section, controls); }
    }
    changed
}

impl<R: layer_render::CanvasRenderer> UiSession<R> {
    pub(crate) fn resolve_slider_field(&self, binding: ToolbarNumericBinding) -> Option<ToolSetting> {
        (self.refining_edge() || !self.state.toolbar_context().operation && !self.cropping()).then(|| binding.field(&self.state)).flatten()
    }
    pub(crate) fn phone_sliders_suppressed(&self) -> bool {
        let filter_trial = self.state.settings_bar.as_ref().is_some_and(CanvasBarView::is_trial);
        self.state.phone.hidden || PhoneLayout::sliders_suppressed((!self.finger_object_held()).then(|| self.state.canvas_bar.as_ref().map(|b| b.context.kind)).flatten(), filter_trial)
    }
    fn resolve_slider_pair(&self) -> [Option<ToolSetting>; 2] {
        [self.resolve_slider_field(ToolbarNumericBinding::BrushSize), self.resolve_slider_field(ToolbarNumericBinding::BrushStrength)]
    }
    pub(crate) fn bound_phone_sliders(&self) -> [bool; 2] {
        if self.phone_sliders_suppressed() { [false, false] } else { self.resolve_slider_pair().map(|f| f.is_some()) }
    }
    pub(crate) fn sync_phone_bound_sliders(&mut self) { self.state.phone.bound_sliders = Some(self.bound_phone_sliders()); }

    pub(crate) fn invalidate_controls(&mut self, mask: u32) -> u32 {
        self.controls.revoked_mask |= mask;
        for s in ControlSurface::ALL {
            if mask & s.bit() != 0 {
                self.controls.surfaces[s.index()] = None;
                self.controls.pressed.retain(|o| o.surface != s as u32);
                self.controls.revocations[s.index()] = self.controls.revocations[s.index()].wrapping_add(1);
            }
        }
        0
    }

    fn tile_meaning_for_control(&self, control: ToolbarControl, anchor: DrawerAnchor) -> TileMeaning {
        let picking_color = self.state.layer_tools.tool.picks_color();
        let fixed = self.state.workspace.layout.fixed_settings_at(anchor);
        if let Some(group) = control.tool_group_in(fixed) {
            return TileMeaning::ToolGroup { group, variant: self.group_variant(group), activation: self.group_activation(group), picking_color };
        }
        TileMeaning::Control {
            control,
            transforming: fixed && control == ToolbarControl::Command { command: CommandId::ScaleRotate } && self.transforming_or_placing(),
            picking_color: control.selectable() && picking_color,
        }
    }

    fn phone_tile_meaning(&self, id: u32, kind: PhoneTileKind) -> TileMeaning {
        match kind {
            PhoneTileKind::Capy => TileMeaning::Capy,
            PhoneTileKind::Menu => TileMeaning::Menu,
            PhoneTileKind::Control(control) => self.tile_meaning_for_control(control, DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::Tool(id) }),
        }
    }

    fn live_anchor_meaning(&self, anchor: DrawerAnchor) -> Option<TileMeaning> {
        match anchor {
            DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::Tool(id) } => Some(self.phone_tile_meaning(id, self.state.effective_phone_grid().tiles.iter().find(|t| t.id == id)?.kind)),
            DrawerAnchor::Tile { panel, tile } => Some(self.tile_meaning_for_control(self.state.workspace.layout.panel(panel).ok()?.tiles().iter().find(|t| t.id == tile)?.control, anchor)),
            DrawerAnchor::Header { id } => match self.state.workspace.layout.header.entry(id).ok()?.item { HeaderItem::Tool { control } => Some(self.tile_meaning_for_control(control, anchor)), _ => None },
            _ => None,
        }
    }

    fn push_variant_action(&self, builder: &mut OfferBuilder, target: u32, want_phone: bool, action: &UiAction) {
        let raw = unwrap_control_action(action);
        if let UiAction::ChooseToolVariant { anchor, .. } = raw
            && matches!(anchor, DrawerAnchor::Phone { .. }) == want_phone
            && let Some(group) = self.live_tool_group(*anchor)
        {
            builder.push_kind(target, OfferKind::ToolVariant { action: raw.clone(), anchor: *anchor, group });
        }
    }

    fn visit_tool_choices(&self, next: &UiSnapshot, visit: &mut impl FnMut(&UiAction)) {
        for (_, menu) in next.tool_menus.iter() {
            visit_enabled_menu_actions(&menu.sections, visit);
        }
        if let Some(picker) = self.state.brush_settings.as_ref().and_then(|v| v.drawer_picker.as_ref()) {
            for row in picker.rows.iter().filter(|r| r.item.enabled) { visit(&row.item.action); }
        }
        for view in [&next.brush.tool_set, &next.brush.tool_panels.tools, &next.brush.tool_panels.brush_sets, &next.brush.tool_panels.sculpt_sets] {
            for item in view.groups.iter().chain(&view.subtools).filter(|i| i.enabled) { visit(item.tap_action()); }
        }
    }

    fn push_variant_sources(&self, builder: &mut OfferBuilder, target: u32, want_phone: bool, next: &UiSnapshot) {
        self.visit_tool_choices(next, &mut |a| self.push_variant_action(builder, target, want_phone, a));
    }

    fn build_phone_grid_offers(&self, next: &UiSnapshot) -> Option<OfferBuilder> {
        self.phone_layout()?;
        if self.state.phone.pending_workspace_switch.is_some() { return None; }
        let mut builder = OfferBuilder::new();
        let target = builder.target(ControlTarget::PhoneGrid { adoption_serial: self.controls.adoption_serial, document: self.state.document_file.epoch, hidden: self.state.phone.hidden });
        let grid = self.state.effective_phone_grid();
        for tile in self.state.phone_tiles_for_grid(&grid) {
            if (!self.state.phone.hidden || tile.kind == PhoneTileKind::Capy) && (tile.enabled || tile.tile.as_ref().is_some_and(|v| v.has_variants)) {
                builder.push_tile(target, DrawerAnchor::Phone { anchor: PhoneDrawerAnchor::Tool(tile.id) }, UiAction::Phone { action: PhoneAction::ActivateTile { id: tile.id } }, self.phone_tile_meaning(tile.id, tile.kind), tile.tile.as_ref().and_then(|v| v.double_click.as_ref()));
            }
        }
        if !self.state.phone.hidden { self.push_variant_sources(&mut builder, target, true, next); }
        Some(builder)
    }

    fn toolbar_live_target(&self) -> ControlTarget {
        ControlTarget::Toolbar { context: self.state.toolbar_context(), adoption_serial: self.controls.adoption_serial, vector_paths: self.restyling_vector_paths() }
    }

    fn build_phone_rails_offers(&self) -> (Option<OfferBuilder>, [Option<ToolSetting>; 2]) {
        if self.phone_layout().is_none() || self.state.phone.pending_workspace_switch.is_some() || self.phone_sliders_suppressed() { return (None, [None, None]); }
        let pair = self.resolve_slider_pair();
        if pair[0].is_none() && pair[1].is_none() { return (None, pair); }
        let mut builder = OfferBuilder::new();
        let target = builder.target(self.toolbar_live_target());
        for (binding, control, field) in [
            (ToolbarNumericBinding::BrushSize, ToolbarControl::BrushSizeSlider, &pair[0]),
            (ToolbarNumericBinding::BrushStrength, ToolbarControl::BrushStrengthSlider, &pair[1]),
        ] {
            if let Some(field) = field {
                builder.push_setting(target, field.id);
                if field.numeric.same_rules(&binding.numeric()) {
                    builder.push_action(target, UiAction::ToggleSliderBookmark { control });
                }
            }
        }
        (Some(builder), pair)
    }

    fn build_toolbar_offers(&self) -> ToolbarOffers {
        let mut builder = OfferBuilder::new();
        let tool_target = builder.target(self.toolbar_live_target());
        let pair = self.resolve_slider_pair();
        for (binding, control, field) in [(ToolbarNumericBinding::BrushSize, ToolbarControl::BrushSizeSlider, &pair[0]), (ToolbarNumericBinding::BrushStrength, ToolbarControl::BrushStrengthSlider, &pair[1])] {
            if let Some(field) = field {
                builder.push_setting(tool_target, field.id);
                if field.numeric.same_rules(&binding.numeric()) { builder.push_action(tool_target, UiAction::ToggleSliderBookmark { control }); }
            }
        }
        let mut option_resets = Vec::new();
        for option in self.state.tool_options() {
            let group = option_setting_id(&option).map(hash_of);
            option_resets.push(group.zip(builder.push_option_grouped(tool_target, group, &option, self.option_reset_plan(&option))));
        }
        (Some(builder), pair, option_resets)
    }

    fn build_workspace_tiles_offers(&self, next: &UiSnapshot) -> Option<OfferBuilder> {
        let mut builder = OfferBuilder::new();
        let target = builder.target(ControlTarget::WorkspaceTiles { adoption_serial: self.controls.adoption_serial, document: self.state.document_file.epoch });
        let quick_menu_panel = self
            .state
            .customization
            .quick_menu
            .as_ref()
            .and_then(|d| d.columns.first().and_then(|c| c.first()).copied())
            .filter(|p| matches!(p, Panel::QuickMenuToolbar(_)))
            .and_then(|p| self.state.workspace.layout.panel(p).ok());
        for panel in self
            .state
            .workspace
            .layout
            .panels
            .iter()
            .filter(|p| matches!(p.id, Panel::Toolbar | Panel::Commands | Panel::CustomToolbar(_)))
            .chain(quick_menu_panel)
        {
            for tile in panel.tiles().iter().filter(|t| t.control != ToolbarControl::Divider && t.control.slider().is_none()) {
                if let Some(v) = next.toolbar_tiles.get(&(panel.id, tile.id)).filter(|v| v.enabled || v.has_variants) {
                    builder.push_tile(target, DrawerAnchor::Tile { panel: panel.id, tile: tile.id }, UiAction::ActivateTile { panel: panel.id, tile: tile.id }, self.tile_meaning_for_control(tile.control, DrawerAnchor::Tile { panel: panel.id, tile: tile.id }), v.double_click.as_ref());
                }
            }
        }
        for entry in self.state.workspace.layout.header.entries() {
            if let HeaderItem::Tool { control } = entry.item && let Some(v) = next.header_items.iter().find(|v| v.id == entry.id && (v.enabled || v.has_variants)) {
                builder.push_tile(target, DrawerAnchor::Header { id: entry.id }, UiAction::ActivateHeaderItem { id: entry.id }, self.tile_meaning_for_control(control, DrawerAnchor::Header { id: entry.id }), v.double_click.as_ref());
            }
        }
        self.push_variant_sources(&mut builder, target, false, next);
        Some(builder)
    }

    fn build_layer_properties_offers(&self) -> Option<OfferBuilder> {
        let mut builder = OfferBuilder::new();
        let doc_target = builder.target(ControlTarget::LayerProperties { document: self.state.document_file.epoch, active: self.state.layer_tools.editing_layer.as_ref().map(|l| l.id), layer: None });
        for layer in &self.state.layers { builder.push_action(doc_target, UiAction::Effect { action: EffectAction::LayerOpacity { layer: layer.id, opacity: 0.0 } }); }
        let props = &self.state.layer_properties;
        if props.enabled && (props.layer.is_some() || !props.controls.is_empty()) {
            let layer = props.layer.unwrap_or(0);
            let prop_target = builder.target(ControlTarget::LayerProperties { document: self.state.document_file.epoch, active: None, layer: Some((layer, props.epoch)) });
            for control in props.controls.iter().filter(|c| !c.disabled) { builder.push_property_control(prop_target, layer, control); }
            for a in &props.actions { builder.push_action(prop_target, UiAction::Effect { action: a.action.clone() }); }
            for part in props.header_parts() { if let Some((_, Some(menu))) = props.header_menu(part) { builder.push_menu_sections(prop_target, &menu.sections); } }
        }
        Some(builder)
    }

    fn build_phone_menu_offers(&self) -> Option<OfferBuilder> {
        let menu = self.state.phone.menu.then(|| self.phone_menu()).flatten()?;
        let route = self.state.phone.menu_navigation.current();
        let mut builder = OfferBuilder::new();
        let target = builder.target(ControlTarget::PhoneMenu { adoption_serial: self.controls.adoption_serial, document: self.state.document_file.epoch, route: route.clone(), menu_serial: self.state.phone.menu_serial });
        let wrap = |a: UiAction| UiAction::Phone { action: PhoneAction::MenuActivate { route: route.clone(), action: Box::new(a) } };
        for i in menu.strip.iter().filter(|i| i.enabled) { if let Some(a) = &i.action { builder.push_action(target, a.clone()); } }
        if route == PhoneMenuRoute::default() && let Some(sw) = &menu.switcher {
            for c in sw.choices.iter().filter(|i| i.enabled) { if let Some(a) = &c.action { builder.push_action(target, wrap(a.clone())); } }
        }
        let mut pages = PhoneMenuNavigation::pages(&menu.list);
        pages.push(crate::phone::PhoneMenuPage { route: PhoneMenuRoute { page: Some(MenuPageId::OneFingerDrag), path: Vec::new() }, parent: Some(PhoneMenuRoute::default()), menu: menu.finger });
        if let Some(page) = pages.into_iter().find(|p| p.route == route) {
            for i in page.menu.sections.into_iter().flatten().filter(|i| i.enabled) { if let Some(a) = i.action { builder.push_action(target, wrap(a)); } }
        }
        Some(builder)
    }

    fn build_tool_panel_offers(&self, next: &UiSnapshot) -> Option<OfferBuilder> {
        let mut builder = OfferBuilder::new();
        let target = builder.target(self.toolbar_live_target());
        self.visit_tool_choices(next, &mut |a| if ControlOffers::tool_choice_surface(a) == Some(ControlSurface::ToolPanel) { builder.push_action(target, a.clone()); });
        for row in &next.tool_panel.rows {
            match row {
                ToolPanelRow::Modes { items, .. } | ToolPanelRow::Buttons { items, .. } => for c in items.iter().filter(|c| c.enabled) { builder.push_action(target, c.action.clone()); },
                ToolPanelRow::Sampler { source, size } => for item in source.iter().chain(std::iter::once(size)).flat_map(|c| &c.items) { builder.push_action(target, item.action.clone()); },
                ToolPanelRow::Option(option, reset) => { builder.push_option(target, option); if let Some(reset) = reset { builder.push_action(target, reset.action.clone()); } }
                ToolPanelRow::Number(n) => builder.push_panel_number(target, n),
                ToolPanelRow::Range { bounds, .. } => for n in bounds { builder.push_panel_number(target, n); },
                ToolPanelRow::Grid { choice, numbers } => { builder.push_option(target, choice); for n in numbers { builder.push_panel_number(target, n); } }
                ToolPanelRow::Dropdown { items, reset, .. } | ToolPanelRow::Segmented { items, reset, .. } => {
                    for c in items.iter().filter(|c| c.enabled) { builder.push_action(target, c.action.clone()); }
                    if let Some(reset) = reset { builder.push_action(target, reset.action.clone()); }
                }
                ToolPanelRow::SelectMenu { .. } => if let Some(menu) = next.application_menu(ApplicationMenu::Select) { builder.push_menu_sections(target, &menu.sections); },
                ToolPanelRow::Check(cmd) | ToolPanelRow::Button(cmd) => {
                    if cmd.enabled { builder.push_action(target, cmd.action.clone()); }
                    if let Some(menu) = &cmd.menu { builder.push_menu_sections(target, &menu.sections); }
                }
                ToolPanelRow::Heading { .. } => {}
            }
        }
        Some(builder)
    }

    fn build_brush_settings_offers(&self) -> Option<OfferBuilder> {
        let view = self.state.brush_settings.as_ref().filter(|v| v.available)?;
        let mut builder = OfferBuilder::new();
        let target = builder.target(ControlTarget::BrushSettings { serial: self.controls.brush_settings_serial, context: self.state.toolbar_context() });
        let brush = |action| UiAction::BrushSettings { action };
        let reset = |id: &str| brush(BrushSettingsAction::ResetSetting { id: id.into() });
        for (enabled, action) in [
            (view.can_undo, BrushSettingsAction::Undo), (view.can_redo, BrushSettingsAction::Redo),
            (view.has_changes, BrushSettingsAction::ResetAll), (view.own, BrushSettingsAction::BeginRename),
            (view.naming, BrushSettingsAction::Rename { id: view.preset, name: String::new() }),
        ] {
            if enabled { builder.push_action(target, brush(action)); }
        }
        builder.push_menu_sections(target, &view.menu.sections);
        if let Some(kind) = &view.brush_type {
            for o in &kind.options { builder.push_action(target, o.action.clone()); }
            if kind.changed { builder.push_action(target, reset("brush_type")); }
            builder.push_brush_menu(target, &kind.menu);
        }
        for group in view.shown.iter().chain(&view.sections) {
            for row in group.rows.iter().flat_map(|row| std::iter::once(row).chain(row.pen_rows())) {
                builder.push_brush_setting(target, row.setting.id);
                if row.in_tool_panel.is_some() { builder.push_action(target, brush(BrushSettingsAction::ShowInToolPanel { setting: row.setting.id.into() })); }
                builder.push_brush_menu(target, &row.menu);
                for part in &row.pen {
                    match part {
                        BrushPenPart::Choice { choice } => builder.push_brush_choice(target, choice),
                        BrushPenPart::Curve { target: curve, .. } => builder.push_action(target, UiAction::CurveEditor { target: curve.clone(), action: CurveEditorAction::Reset }),
                        BrushPenPart::Heading { .. } | BrushPenPart::Number { .. } => {}
                    }
                }
                for d in &row.setting.details.dynamics {
                    builder.push_brush_setting(target, d.setting.id);
                    if d.setting.value != 0.0 { builder.push_action(target, brush(BrushSettingsAction::EditPenCurve { setting: d.setting.id.into() })); }
                }
            }
            for choice in &group.choices { builder.push_brush_choice(target, choice); }
            for color in &group.colors {
                builder.push_action(target, UiAction::ColorEditor { action: ColorEditorDialogAction::OpenBrush { id: color.id.into() } });
                builder.push_action(target, reset(color.id));
                builder.push_brush_menu(target, &color.menu);
            }
            for action in group.actions.iter().filter(|a| a.enabled) { builder.push_action(target, UiAction::Invoke { command: action.command }); }
        }
        for (tip_target, well) in [(crate::brush_settings::TipTarget::Primary, &view.tip_well), (crate::brush_settings::TipTarget::Second, &view.second_tip_well)] {
            let Some(well) = well else { continue };
            builder.push_action(target, reset(tip_target.setting_id()));
            for a in well.shape_options.iter().filter(|o| o.enabled).map(|o| &o.action) {
                builder.push_action(target, a.clone());
            }
            if let Some(order) = &well.order { builder.push_brush_choice(target, order); }
            builder.push_brush_menu(target, &well.menu);
        }
        for (id, well) in [("texture", &view.texture_well), ("second_texture", &view.second_texture_well)] {
            let Some(tex) = well else { continue };
            builder.push_action(target, reset(id));
            builder.push_brush_menu(target, &tex.menu);
        }
        for pictures in BrushPictureLibrary::ALL.into_iter().filter_map(|library| view.pictures(library)) {
            for action in pictures.tiles.iter().map(|tile| &tile.action).chain(pictures.groups.iter().map(|group| &group.action)).chain([&pictures.toggle, &pictures.import.action]) {
                builder.push_action(target, action.clone());
            }
        }
        for input in &view.pen.active {
            builder.push_action(target, brush(BrushSettingsAction::TogglePenInput { input: input.input }));
            builder.push_action(target, UiAction::CurveEditor { target: input.curve_target.clone(), action: CurveEditorAction::Reset });
            for b in &input.bindings { builder.push_brush_setting(target, b.dynamic_id); builder.push_action(target, b.remove.clone()); }
            for add in &input.addable { builder.push_action(target, add.action.clone()); }
            if let Some(curves) = &input.curve_menu {
                for a in curves.choices.iter().map(|c| &c.action).chain(curves.use_shared.iter().map(|s| &s.action)) { builder.push_action(target, a.clone()); }
            }
        }
        for unused in &view.pen.unused { builder.push_action(target, unused.action.clone()); }
        Some(builder)
    }

    fn canvas_bar_live_target(&self, context: CanvasBarContext) -> ControlTarget {
        let tc = self.state.toolbar_context();
        ControlTarget::CanvasBar {
            context, document: tc.document, layer: tc.layer, mask: tc.mask,
            operation_serial: if self.operation.active() { self.operation.serial() } else { 0 },
            crop_serial: if self.cropping() { self.controls.crop_serial } else { 0 },
            snap: (context.kind == CanvasBarKind::VectorSnap)
                .then(|| self.active_recent_snap().and_then(|s| Some((s.revision, occurrence_token(s.layer), *s.items.first()?))))
                .flatten(),
            vector_paths: matches!(context.kind, CanvasBarKind::VectorPaths | CanvasBarKind::VectorPoints)
                .then(|| self.restyling_vector_paths())
                .flatten(),
        }
    }

    fn push_bar_entries(&self, builder: &mut OfferBuilder, target: u32, bar: &CanvasBarView) -> Vec<BarResetSlot> {
        let mut reset_slots: Vec<BarResetSlot> = Vec::new();
        for (grouped, item) in bar.items.iter().chain(bar.entries.iter().filter_map(|e| e.item.as_ref())).map(|i| (true, i))
            .chain(bar.completion.iter().map(|i| (false, i)))
        {
            if grouped {
                let id = item.setting.as_ref().map(|s| s.id.as_str());
                let group = id.map(hash_of);
                if let Some(slot) = builder.push_option_grouped(target, group, &item.option, item.reset_plan.clone())
                    && let (Some(id), Some(g)) = (id, group)
                    && !reset_slots.iter().any(|(existing, ..)| existing.as_ref() == id)
                {
                    reset_slots.push((Arc::from(id), g, slot));
                }
            } else {
                builder.push_option(target, &item.option);
            }
            if let Some(menu) = item.menu { builder.push_menu_sections(target, &self.canvas_bar_menu_sections(menu)); }
            if matches!(&item.option, ToolOption::Choice { id: "text-align", .. }) && self.typing.reading_allowed() {
                builder.push_action(target, UiAction::Text { action: TextAction::OpenReading });
            }
        }
        for reset in bar.entries.iter().filter_map(|e| e.reset.as_ref()) { builder.push_action(target, reset.action.clone()); }
        reset_slots
    }

    fn build_canvas_bar_offers(&self) -> (Option<OfferBuilder>, Vec<BarResetSlot>) {
        let Some(bar) = self.state.canvas_bar.as_ref() else { return (None, Vec::new()) };
        let mut builder = OfferBuilder::new();
        let target = builder.target(self.canvas_bar_live_target(bar.context));
        let reset_slots = self.push_bar_entries(&mut builder, target, bar);
        for section in self.canvas_bar_more_raw_sections(bar.context).into_iter().chain(self.canvas_bar_more_context_sections(bar.context.kind)) {
            builder.push_menu_sections(target, &[section]);
        }
        builder.push_kind(target, OfferKind::HideCanvasBar);
        if self.fixed_settings_presented() {
            for &group in CanvasBarEditorGroup::for_bar_kind(bar.context.kind).iter().filter(|g| g.offered_in(&self.state)) {
                builder.push_kind(target, OfferKind::OpenBarEditor(bar.context, group));
                for &id in group.setting_ids() { builder.push_setting(target, id); }
                for opt in self.state.tool_extra.iter().filter(|o| matches!(
                    o,
                    ToolOption::Choice { id, .. } | ToolOption::Checklist { id, .. } | ToolOption::Button { id, .. } if group.option_ids().contains(id)
                )) {
                    builder.push_option(target, opt);
                }
            }
        }
        (Some(builder), reset_slots)
    }

    fn settings_bar_live_target(&self) -> Option<ControlTarget> {
        let bar = self.state.settings_bar.as_ref()?;
        if bar.key.as_deref().is_some_and(|k| k.starts_with("filter/")) {
            let t = self.filter_trial.as_ref()?;
            Some(ControlTarget::FilterBar { context: bar.context, trial_serial: t.serial, plan_generation: t.plan_generation, editor_epoch: t.editor.epoch, page: t.properties.page.clone(), bw_channel: t.bw_channel })
        } else {
            Some(ControlTarget::SettingsBar { context: bar.context, toolbar: self.state.toolbar_context(), adoption_serial: self.controls.adoption_serial, vector_paths: self.restyling_vector_paths() })
        }
    }

    fn build_settings_bar_offers(&self) -> (Option<OfferBuilder>, Vec<BarResetSlot>) {
        let (Some(bar), Some(live)) = (self.state.settings_bar.as_ref(), self.settings_bar_live_target()) else { return (None, Vec::new()) };
        let mut builder = OfferBuilder::new();
        let target = builder.target(live);
        let reset_slots = self.push_bar_entries(&mut builder, target, bar);
        if bar.key.as_deref().is_some_and(|k| k.starts_with("brush/")) && self.command(CommandId::EditBrush).enabled {
            builder.push_action(target, UiAction::Invoke { command: CommandId::EditBrush });
        }
        (Some(builder), reset_slots)
    }

    pub(crate) fn sync_bar_offers(&mut self, slot: CanvasBarSlot) {
        let (surface, builder) = match slot {
            CanvasBarSlot::Command => (ControlSurface::CanvasBar, self.build_canvas_bar_offers().0),
            CanvasBarSlot::Settings => (ControlSurface::SettingsBar, self.build_settings_bar_offers().0),
        };
        self.controls.commit_surface(surface, builder);
    }

    fn published_active_contacts(&self) -> Box<[ContactId]> {
        let mut ids = Vec::new();
        for id in self.held_edits().into_iter().filter_map(|e| e.id)
            .chain(self.open_queued_downs().into_iter().filter_map(|(_, id, _)| id))
        {
            if !self.deferred_contact_ended(id) && !ids.contains(&id) {
                ids.push(id);
            }
        }
        ids.into_boxed_slice()
    }

    pub(crate) fn publish_controls(&mut self, next: &mut UiSnapshot, acked_action_seq: u64) {
        self.sync_phone_bound_sliders();
        self.release_pressed_offers_if_idle();
        let bind = |offers: &Option<Arc<Offers>>, [s, k]: [Option<ToolSetting>; 2], bm: bool| match offers {
            Some(o) => [s.map(|f| slider_binding_from(o, ToolbarNumericBinding::BrushSize, f, bm)), k.map(|f| slider_binding_from(o, ToolbarNumericBinding::BrushStrength, f, bm))],
            None => [None, None],
        };
        let (pr, p_pair) = self.build_phone_rails_offers();
        let (tb, t_pair, tb_reset_slots) = self.build_toolbar_offers();
        let (cb, cb_reset_slots) = self.build_canvas_bar_offers();
        let (sb, sb_reset_slots) = self.build_settings_bar_offers();
        let builders = [
            self.build_phone_grid_offers(next), pr, tb, self.build_tool_panel_offers(next),
            self.build_brush_settings_offers(), cb, sb,
            self.build_workspace_tiles_offers(next), self.build_layer_properties_offers(), self.build_phone_menu_offers(),
        ];
        let mut idx = 0;
        let surfaces = builders.map(|b| { let s = ControlSurface::ALL[idx]; idx += 1; self.controls.commit_surface(s, b) });
        let toolbar_slider_fallbacks = if t_pair[0].is_some() && t_pair[1].is_some() {
            [None, None]
        } else {
            let paint = self.paint_tool_settings(false);
            let fallback = |present: bool, binding: ToolbarNumericBinding| {
                (!present).then(|| binding.field_in(&paint).map(|f| SliderFallback { numeric: f.numeric, value: f.value })).flatten()
            };
            [
                fallback(t_pair[0].is_some(), ToolbarNumericBinding::BrushSize),
                fallback(t_pair[1].is_some(), ToolbarNumericBinding::BrushStrength),
            ]
        };
        let phone_sliders = bind(&surfaces[ControlSurface::PhoneRails.index()], p_pair, true);
        let toolbar_sliders = bind(&surfaces[ControlSurface::Toolbar.index()], t_pair, true);
        let bind_resets = |surface: ControlSurface, slots: Vec<BarResetSlot>| -> Box<[(Arc<str>, SettingResetBinding)]> {
            surfaces[surface.index()].as_deref().map_or_else(Box::default, |o| {
                slots.into_iter().map(|(id, entry_id, slot)| (id, SettingResetBinding { entry_id, control: o.control_ref(slot) })).collect()
            })
        };
        let bar_resets = [
            bind_resets(ControlSurface::CanvasBar, cb_reset_slots),
            bind_resets(ControlSurface::SettingsBar, sb_reset_slots),
        ];
        let toolbar_option_resets = surfaces[ControlSurface::Toolbar.index()].as_deref().map_or_else(Box::default, |o| {
            tb_reset_slots.into_iter().map(|slot| slot.map(|(entry_id, s)| SettingResetBinding { entry_id, control: o.control_ref(s) })).collect()
        });
        next.controls = ControlOffers {
            surfaces, revocations: self.controls.revocations,
            active_contacts: self.published_active_contacts(),
            active_contacts_seq: acked_action_seq,
            phone_sliders, toolbar_sliders, toolbar_slider_fallbacks, bar_resets, toolbar_option_resets,
            settings_bar_tap_owner: self.bar_tap_owner(ControlSurface::SettingsBar),
            toolbar_tap_owner: self.bar_tap_owner(ControlSurface::Toolbar),
        };
        if !next.tool_menus.is_empty() {
            let mut menus: Vec<_> = next.tool_menus.iter().cloned().collect();
            let changed = menus.iter_mut().flat_map(|(_, m)| &mut m.sections).fold(false, |c, s| c | wrap_tool_menu_items(s, &next.controls));
            if changed { next.tool_menus = menus.into(); }
        }
    }

    fn target_is_live_on(&self, surface: ControlSurface, target: &ControlTarget) -> bool {
        if surface == ControlSurface::PhoneRails
            && (self.phone_layout().is_none() || self.state.phone.pending_workspace_switch.is_some() || self.phone_sliders_suppressed())
        {
            return false;
        }
        if surface == ControlSurface::PhoneGrid && self.state.phone.pending_workspace_switch.is_some() {
            return false;
        }
        match target {
            ControlTarget::PhoneGrid { adoption_serial, document, hidden } => self.phone_layout().is_some() && self.controls.adoption_serial == *adoption_serial && self.state.document_file.epoch == *document && self.state.phone.hidden == *hidden,
            ControlTarget::Toolbar { context, adoption_serial, vector_paths } => self.state.toolbar_context() == *context && self.controls.adoption_serial == *adoption_serial && self.restyling_vector_paths() == *vector_paths,
            ControlTarget::WorkspaceTiles { adoption_serial, document } => self.controls.adoption_serial == *adoption_serial && self.state.document_file.epoch == *document,
            ControlTarget::BrushSettings { serial, context } => self.state.brush_settings.as_ref().is_some_and(|v| v.available) && self.controls.brush_settings_serial == *serial && self.state.toolbar_context() == *context,
            ControlTarget::CanvasBar { context, .. } => self.state.canvas_bar.as_ref().is_some_and(|b| b.context == *context) && self.canvas_bar_live_target(*context) == *target,
            ControlTarget::SettingsBar { context, toolbar, adoption_serial, vector_paths } => self.state.settings_bar.as_ref().is_some_and(|b| b.context == *context) && self.state.toolbar_context() == *toolbar && self.controls.adoption_serial == *adoption_serial && self.restyling_vector_paths() == *vector_paths,
            ControlTarget::FilterBar { context, trial_serial, plan_generation, editor_epoch, page, bw_channel } => {
                self.state.settings_bar.as_ref().is_some_and(|b| b.context == *context)
                    && self.filter_trial.as_ref().is_some_and(|t| t.serial == *trial_serial && t.plan_generation == *plan_generation && t.editor.epoch == *editor_epoch && t.properties.page == *page && t.bw_channel == *bw_channel)
            }
            ControlTarget::LayerProperties { document, layer, .. } => self.state.document_file.epoch == *document && layer.is_none_or(|(l, ep)| self.state.layer_properties.enabled && self.state.layer_properties.layer == Some(l) && self.state.layer_properties.epoch == ep),
            ControlTarget::PhoneMenu { adoption_serial, document, route, menu_serial } => self.state.phone.menu && self.controls.adoption_serial == *adoption_serial && self.state.document_file.epoch == *document && self.state.phone.menu_navigation.current() == *route && self.state.phone.menu_serial == *menu_serial,
        }
    }

    fn presented_offer(&self, source: ControlRef) -> Option<(ControlSurface, &Offer, &ControlTarget)> {
        let surface = ControlSurface::from_u32(source.surface)?;
        let (offers, slot) = self.controls.presented_slot(source)?;
        let offer = offers.entries.get(slot)?;
        Some((surface, offer, offers.targets.get(offer.target as usize).filter(|t| self.target_is_live_on(surface, t))?))
    }

    fn bar_tap_owner(&self, surface: ControlSurface) -> Option<u64> {
        let tc = self.state.toolbar_context();
        let norm_tool = match tc.tool {
            LayerCanvasTool::Figure { shape, .. } => LayerCanvasTool::Figure { shape, paint: layer_core::FigurePaint::default() },
            LayerCanvasTool::Region { fill, .. } => LayerCanvasTool::Region { fill, source: RegionSource::Auto },
            LayerCanvasTool::EncloseFill { .. } => LayerCanvasTool::EncloseFill { source: RegionSource::Auto },
            LayerCanvasTool::PaintUnfilled { .. } => LayerCanvasTool::PaintUnfilled { source: RegionSource::Auto },
            other => other,
        };
        match surface {
            ControlSurface::SettingsBar => {
                let bar = self.state.settings_bar.as_ref()?;
                if bar.key.as_deref().is_some_and(|k| k.starts_with("filter/")) {
                    let t = self.filter_trial.as_ref()?;
                    Some(hash_of((surface, 1u8, t.serial, &t.properties.page, t.bw_channel)))
                } else {
                    Some(hash_of((surface, 2u8, self.controls.adoption_serial, tc.document, tc.layer, tc.mask, tc.brush, norm_tool, bar.key.as_deref(), self.restyling_vector_paths())))
                }
            }
            ControlSurface::Toolbar => Some(hash_of((surface, 3u8, self.controls.adoption_serial, tc.document, tc.layer, tc.mask, tc.brush, tc.operation, self.cropping(), norm_tool, self.restyling_vector_paths()))),
            _ => None,
        }
    }

    fn carry_tap_left(&self, surface: ControlSurface, carry: Option<(u64, u64)>) -> Option<u64> {
        let (group, pre_owner) = carry?;
        if self.bar_tap_owner(surface) != Some(pre_owner) { return None; }
        let (present, target) = match surface {
            ControlSurface::SettingsBar => (
                self.state.settings_bar.as_ref().is_some_and(|b| b.items.iter().chain(b.entries.iter().filter_map(|e| e.item.as_ref())).any(|i| i.setting.as_ref().is_some_and(|s| hash_of(&s.id) == group))),
                self.settings_bar_live_target(),
            ),
            ControlSurface::Toolbar => (
                self.state.tool_options().iter().any(|o| option_setting_id(o).is_some_and(|id| hash_of(id) == group)),
                Some(self.toolbar_live_target()),
            ),
            _ => return None,
        };
        present.then(|| target.map(|t| hash_of((surface, &t, 6u8, group)))).flatten()
    }

    fn finish_bar_tap(&mut self, surface: ControlSurface, tap: BarTap) {
        let left = self.carry_tap_left(surface, tap.carry).unwrap_or(tap.instance);
        self.controls.last_tap = Some(LastTap { presented: tap.instance, left });
    }

    fn live_instance(&self, source: ControlRef) -> Option<u64> {
        let (surface, offer, target) = self.presented_offer(source)?;
        if let Some(group) = offer.group { return Some(hash_of((surface, target, 6u8, group))); }
        let kind = match &offer.kind {
            OfferKind::Tile { anchor, action, double_only, .. } => OfferKind::Tile { anchor: *anchor, action: action.clone(), meaning: self.live_anchor_meaning(*anchor)?, double_only: *double_only },
            kind => kind.clone(),
        };
        Some(control_instance_key(surface, target, &Offer { target: offer.target, group: None, kind }))
    }

    fn follows_last_tap(&self, source: ControlRef, presented: u64) -> bool {
        self.controls.last_tap.is_some_and(|tap| (presented == tap.presented || presented == tap.left) && self.live_instance(source) == Some(tap.left))
    }

    fn resolve_offer(&self, source: ControlRef) -> Option<(ControlSurface, OfferKind, Option<u64>, u64)> {
        self.resolve_offer_in(source, true)
    }

    fn resolve_offer_in(&self, source: ControlRef, fresh: bool) -> Option<(ControlSurface, OfferKind, Option<u64>, u64)> {
        let (surface, offer, target) = self.presented_offer(source)?;
        match &offer.kind {
            OfferKind::Tile { anchor, meaning, .. } if fresh && self.live_anchor_meaning(*anchor) != Some(*meaning) => return None,
            OfferKind::ToolVariant { anchor, group, .. } if self.live_tool_group(*anchor) != Some(*group) => return None,
            _ => {}
        }
        let trial_serial = match target { ControlTarget::FilterBar { trial_serial, .. } => Some(*trial_serial), _ => None };
        let tap_instance = control_instance_key(surface, target, offer);
        Some((surface, offer.kind.clone(), trial_serial, tap_instance))
    }

    pub(crate) fn within_owned_edit<T>(&mut self, places: EditPlaces, run: impl FnOnce(&mut Self) -> T) -> T {
        let outer = self.controls.owned_edit;
        self.controls.owned_edit = outer.union(places);
        let result = run(self);
        self.controls.owned_edit = outer;
        result
    }

    pub(crate) fn contact_id_fresh(&self, id: ContactId) -> bool {
        (self.controls.resuming_down == Some(id) || self.controls.serial_acceptable(id))
            && !self.has_active_contact(id)
            && !self.has_deferred_contact(id)
            && !self.has_queued_brush_contact(id)
    }

    pub(crate) fn setting_contact_id(g: u64) -> Option<ContactId> { NonZeroU64::new(g).map(|s| ContactId::new(u64::MAX - (g >> 56), s)) }

    pub(crate) fn held_edits(&self) -> Vec<HeldEdit> {
        let mut held = Vec::new();
        held.extend(self.controls.active_settings.iter().filter(|e| e.ring.is_some())
            .map(|e| HeldEdit { owner: Owner::Ring(e.id), id: (!e.legacy_zero).then_some(e.id), places: e.places, surface: None }));
        held.extend(self.controls.active_settings.iter().filter(|e| e.ring.is_none())
            .map(|e| HeldEdit { owner: Owner::Setting(e.id), id: (!e.legacy_zero).then_some(e.id), places: e.places, surface: Some(e.surface) }));
        if let Some(e) = &self.controls.active_effect {
            held.push(HeldEdit { owner: Owner::Effect, id: Some(e.id), places: EditPlaces::DRAWING, surface: Some(e.surface) });
        } else if self.effect_gesture.is_some() || self.layer_interaction.gradient_before.is_some() || self.selection_masks.quick_property_gesture.is_some() {
            held.push(HeldEdit { owner: Owner::Effect, id: None, places: EditPlaces::DRAWING, surface: None });
        }
        if let Some(e) = &self.controls.active_brush_curve {
            held.push(HeldEdit { owner: Owner::BrushCurve, id: Some(e.id), places: EditPlaces::BRUSH_CURVE, surface: Some(e.surface) });
        } else if self.brush_settings.as_ref().is_some_and(|s| s.curve_drag.is_some()) {
            held.push(HeldEdit { owner: Owner::BrushCurve, id: None, places: EditPlaces::BRUSH_CURVE, surface: Some(ControlSurface::BrushSettings) });
        }
        if self.color_history.has_contact() {
            let owner = if self.color_history.bubble_id().is_some() { Owner::Wheel } else { Owner::Color };
            held.push(HeldEdit { owner, id: self.color_history.active_contact_id(), places: self.color_contact_places(), surface: None });
        }
        if let Some(g) = &self.sdr_gesture {
            held.push(HeldEdit { owner: Owner::Proof, id: g.contact, places: EditPlaces::DRAWING, surface: None });
        }
        if let Some(d) = &self.pressure_calibration.point_drag {
            held.push(HeldEdit { owner: Owner::Pressure, id: d.contact, places: EditPlaces::PRESSURE, surface: None });
        }
        if let Some(d) = &self.tilt_calibration.editor.point_drag {
            held.push(HeldEdit { owner: Owner::Tilt, id: d.contact, places: EditPlaces::TILT, surface: None });
        }
        held
    }

    pub(crate) fn has_held_edit(&self) -> bool { !self.held_edits().is_empty() }

    pub(crate) fn has_active_contact(&self, id: ContactId) -> bool {
        self.held_edits().iter().any(|e| e.id == Some(id))
    }

    pub(crate) fn mask_paint_dry(&self) -> bool {
        self.selection_masks.target().is_some() && self.layer_interaction.tool == LayerCanvasTool::Paint && self.engine.configured_brush().execution == layer_core::BrushExecution::Dry
    }
    pub(crate) fn live_brush_setting_place(&self, id: &str, preset: u32, erasing: bool, surface: Option<ControlSurface>) -> Option<EditPlaces> {
        if self.refining_edge() || self.setting_route(id) != crate::session::SettingRoute::Brush { return None; }
        let working = tool_settings::is_working_setting(id);
        if !working && crate::session::deferred_edits::tip_setting_bit(id) == 0 { return None; }
        let b = self.prepared_brush_in_for(preset, self.engine.document().composition().color.space, erasing).ok()?;
        let place = if working {
            if id == "size" { EditPlaces::SIZE } else { EditPlaces::STRENGTH }
        } else {
            if b.execution == layer_core::BrushExecution::Watercolor && (erasing || self.paints_coverage()) { return None; }
            EditPlaces::for_tip_bit(crate::session::deferred_edits::brush_live_tip_bit(&b, id))?
        };
        if self.brush_tip_link_origin(&b, preset, id, surface).is_some()
            || tool_settings::written(id, tool_settings::value(&b, id).unwrap_or(0.0), &b).len() != 1
        { return None; }
        Some(place)
    }

    pub(crate) fn setting_places_for(&self, id: &str, surface: Option<ControlSurface>) -> EditPlaces {
        use crate::session::SettingRoute::*;
        match (self.setting_route(id), id) {
            (SelectionBrush, "selection_brush_size") | (Region, "unfilled_size") if !self.refining_edge() => EditPlaces::SIZE,
            (SelectionBrush, "selection_brush_hardness") if !self.refining_edge() => EditPlaces::HARDNESS,
            (RefineEdge, crate::session::refine_edge::EDGE_SIZE) => EditPlaces::SIZE,
            (Simplify | TextBend | OutlineWidth | TextSize | BalloonMargin | Liquify | Tonal | Transform | Crop | RefineEdge | GuideLook | Ruler, _) => EditPlaces::DRAWING,
            (FigurePen(_) | CorrectLine | DryingTime | Region | SelectionBrush | Selection | Figure, _) => {
                if self.refining_edge() { EditPlaces::DRAWING } else { EditPlaces::BRUSH }
            }
            (Brush, _) => {
                if self.refining_edge() { return EditPlaces::DRAWING; }
                let (preset, erasing) = (self.state.brush.preset, self.is_erasing());
                let narrow = self.live_brush_setting_place(id, preset, erasing, surface);
                if let Some(place) = narrow
                    && (self.mask_paint_dry() || self.working_write(Some(id), preset, erasing, surface) != crate::session::deferred_edits::WorkingWrite::Ordinary)
                { return place; }
                if self.edit_last_stroke.enabled && self.engine.live_edit_preset_id() == Some(preset) {
                    return EditPlaces::BRUSH.union(EditPlaces::DRAWING);
                }
                narrow.unwrap_or(EditPlaces::BRUSH)
            }
        }
    }

    pub(crate) fn setting_start_deps(&self, id: &str, places: EditPlaces) -> StartDeps {
        if matches!(self.setting_route(id), crate::session::SettingRoute::Ruler) { StartDeps::GUIDE } else { StartDeps::from_places(places) }
    }
    fn setting_edit_places_and_start(&self, id: &str, surface: Option<ControlSurface>) -> (EditPlaces, StartDeps) {
        let p = self.setting_places_for(id, surface);
        (p, self.setting_start_deps(id, p))
    }
    fn reset_setting_places_and_start(&self, id: &str, surface: Option<ControlSurface>) -> (EditPlaces, StartDeps) {
        if id == "liquify_amount" || id == text_balloon::BALLOON_MARGIN { return self.setting_edit_places_and_start(id, surface); }
        let wide = EditPlaces::BRUSH.union(EditPlaces::BRUSH_CURVE);
        if crate::brush_settings::TipTarget::for_setting(id).is_some_and(|(_, order)| order)
            || crate::brush_settings::PictureColorTarget::for_setting(id).is_some()
        { return (wide, StartDeps::BRUSH); }
        let stored = tool_settings::stored(id, self.engine.configured_brush());
        if tool_settings::is_second_tip_setting(stored) { return (EditPlaces::BRUSH, StartDeps::BRUSH); }
        if stored == tool_settings::THINNEST_LINE
            || (surface != Some(ControlSurface::BrushSettings) && tool_settings::other_tip(stored, self.engine.configured_brush()).is_some())
        { return (wide, StartDeps::BRUSH); }
        self.setting_edit_places_and_start(stored, surface)
    }
    fn color_places_for(&self, mask: bool) -> EditPlaces {
        if !mask && (self.restyling_vector_paths().is_some() || self.typing.open()) { EditPlaces::COLOR.union(EditPlaces::DRAWING) } else { EditPlaces::COLOR }
    }
    pub(crate) fn color_contact_places(&self) -> EditPlaces { self.color_places_for(self.color_history.contact_mask() != Some(false)) }
    pub(crate) fn color_places(&self) -> EditPlaces { self.color_places_for(self.selection_masks.target().is_some()) }

    pub(crate) fn edit_action_on(&self, action: &UiAction, surface: Option<ControlSurface>) -> EditAction {
        Self::classify_edit_action(Some(self), action, surface.or(self.controls.acting))
    }
    pub(crate) fn edit_action(&self, action: &UiAction) -> EditAction { self.edit_action_on(action, None) }
    pub(crate) fn action_contact(action: &UiAction) -> Option<(Option<ContactId>, EditContactPhase)> { Self::classify_edit_action(None, action, None).contact }
    pub fn action_changes_active_contacts(&self, action: &UiAction) -> bool {
        matches!(Self::action_contact(action), Some((Some(_), EditContactPhase::Down | EditContactPhase::End)))
    }

    fn classify_edit_action(session: Option<&Self>, action: &UiAction, surface: Option<ControlSurface>) -> EditAction {
        use {
            BrushLibraryAction as Bl, BrushSettingsAction as B, BubbleAction as Bu, ColorAction as Co, ColorLibraryAction as Cl, CommandId as C,
            ControlInput as Ci, CurveEditorAction as Ca, CurveEditorTarget as Ct, EditContactPhase as Ep, EditPlaces as P, EffectAction as E,
            LayerAction as L, PhoneAction as Ph, PressureCalibrationAction as Pc, QuickMenuAction as Q, StartDeps as S,
            TiltCalibrationAction as Tc, UiAction as A, crate::brush_settings::BrushMenuAction as Bm,
        };
        let on_down = |p: Ep, f: &dyn Fn(&Self) -> P| if p == Ep::Down { session.map_or(P::NONE, f) } else { P::NONE };
        let tool_start = S::DESTINATION.union(S::BRUSH).union(S::SOURCE);
        let write_ps = |(p, s)| EditAction::write(p).with_start(s);
        match action {
            A::Control { input } => match input {
                Ci::Down { source, id, action, .. } => {
                    let inner = Self::classify_edit_action(session, action, ControlSurface::from_u32(source.surface).or(surface));
                    EditAction::contact(Some(*id), Ep::Down, inner.places).with_start(inner.start)
                }
                Ci::Move { id, action } => EditAction::contact(Some(*id), Ep::Move, P::NONE).with_start(Self::classify_edit_action(session, action, surface).start),
                Ci::Up { id, action } => EditAction::contact(Some(*id), Ep::End, P::NONE).with_start(Self::classify_edit_action(session, action, surface).start),
                Ci::Cancel { id } | Ci::Lost { id } => EditAction::contact(Some(*id), Ep::End, P::NONE),
                Ci::DoubleTap { fallback, .. } | Ci::DoubleTapReset { fallback, .. } => {
                    fallback.as_deref().map_or(EditAction::NONE, |fb| EditAction::contact(fb.contact_id(), Ep::End, P::NONE))
                }
                Ci::Activate { source, action } => EditAction::start_only(Self::classify_edit_action(session, action, ControlSurface::from_u32(source.surface).or(surface)).start),
                Ci::Tap { .. } | Ci::OpenEditor { .. } => EditAction::NONE,
            },
            A::LayerEdit { action, .. } => {
                let inner = Self::classify_edit_action(session, action, surface);
                EditAction::write(inner.places).with_start(inner.start)
            }
            A::Phone { action } => match action {
                Ph::MenuActivate { action, .. } => {
                    let inner = Self::classify_edit_action(session, action, surface);
                    EditAction::write(inner.places).with_start(inner.start)
                }
                Ph::Tool { .. } | Ph::ActivateTile { .. } => EditAction::start_only(tool_start),
                Ph::Capy | Ph::Menu | Ph::SettingsBar { .. } | Ph::SelectionToolBar | Ph::MenuSelect { .. } | Ph::MenuBack { .. } | Ph::MenuOpen { .. }
                | Ph::DismissSheet { .. } | Ph::BeginWorkspaceSwitch { .. } | Ph::ClearPendingWorkspaceSwitch | Ph::RemoveTool { .. }
                | Ph::InsertTools { .. } | Ph::MoveTool { .. } | Ph::Panel { .. } | Ph::Picker { .. } | Ph::Drawing { .. } | Ph::SwapSides | Ph::Metrics { .. } => EditAction::NONE,
            },
            A::ToolSettingContact { id, phase, gesture_id, .. } => {
                let p = Ep::from_contact(*phase);
                let cid = Self::setting_contact_id(*gesture_id);
                let (places, start) = session.map_or((P::NONE, S::NONE), |s| {
                    if p == Ep::Down {
                        let (pl, st) = s.setting_edit_places_and_start(id, surface);
                        let down_places = if id == "liquify_amount" || s.tool_setting_offered(id) || s.bound_setting(id).is_some() { pl } else { P::NONE };
                        (down_places, st)
                    } else if let Some(edit) = s.controls.active_settings.iter().find(|e| e.ring.is_none() && e.setting_id == *id && cid.map_or(e.legacy_zero, |c| !e.legacy_zero && e.id == c)) {
                        (P::NONE, s.setting_start_deps(id, edit.places))
                    } else {
                        (P::NONE, S::NONE)
                    }
                });
                EditAction::contact(cid, p, places).with_start(start)
            }
            A::SetToolSetting { id, .. } => write_ps(session.map_or((P::NONE, S::NONE), |s| s.setting_edit_places_and_start(id, surface))),
            A::ResetToolSetting { id } => write_ps(session.map_or((P::NONE, S::NONE), |s| s.reset_setting_places_and_start(id, surface))),
            A::StepToolSetting { id, .. } => write_ps(session.map_or((P::NONE, S::NONE), |s| {
                let r = s.step_tool_setting_target(id).or_else(|| (id != "strength").then(|| s.bound_setting(id)).flatten()).map_or(id.as_str(), |f| f.id);
                s.setting_edit_places_and_start(r, surface)
            })),
            A::SetBrushSize { .. } => write_ps(session.map_or((P::NONE, S::NONE), |s| s.setting_edit_places_and_start(s.size_setting(), None))),
            A::SetBrushOpacity { .. } => write_ps(session.map_or((P::BRUSH, S::BRUSH), |s| s.setting_edit_places_and_start(if s.selection_brush_active() { "selection_brush_opacity" } else { "opacity" }, None))),
            A::SetBrushStrength { .. } => write_ps(session.map_or((P::NONE, S::NONE), |s| ToolbarNumericBinding::BrushStrength.field(&s.state).map_or((P::BRUSH, S::BRUSH), |f| s.setting_edit_places_and_start(f.id, None)))),
            A::BrushSettings { action } => match action {
                B::ResetSetting { .. } | B::ResetAll | B::SetPenCurve { .. } | B::ChooseCurve { .. } | B::UseSharedCurve { .. } | B::AddPenBinding { .. }
                | B::RemovePenBinding { .. } | B::TogglePenInput { .. } | B::SetType { .. } | B::UpdateDefault => EditAction::write(P::BRUSH.union(P::BRUSH_CURVE)),
                B::SetColor { .. } | B::SetPenAmount { .. } | B::SetTipShape { .. } | B::SelectTipImage { .. } | B::ToggleTipImage { .. } | B::SetTipOrder { .. }
                | B::SelectTextureImage { .. } | B::ClearTexture { .. } | B::SetPictureColors { .. } | B::SetStampStyle { .. } => EditAction::write(P::BRUSH),
                B::Undo | B::Redo => EditAction::write(P::BRUSH.union(P::BRUSH_CURVE)),
                B::Duplicate | B::SaveAsNew | B::Delete => EditAction::start_only(tool_start),
                B::Menu { id, action } => match action {
                    Bm::Reset => if session.is_some_and(|s| s.preset_occupied(*id)) { EditAction::write(P::BRUSH.union(P::BRUSH_CURVE)) } else { EditAction::start_only(S::BRUSH) },
                    Bm::Edit | Bm::Duplicate | Bm::SaveAsNew | Bm::Delete => EditAction::start_only(tool_start),
                    Bm::Rename => EditAction::NONE,
                },
                B::Open | B::Close | B::Section { .. } | B::More { .. } | B::PointTilt { .. } | B::Search { .. } | B::PadSize { .. } | B::Drag { .. } | B::Measure { .. }
                | B::Focus { .. } | B::ShowInToolPanel { .. } | B::BeginRename | B::CancelRename | B::Rename { .. }
                | B::EditPenCurve { .. } | B::OpenPenInput { .. } | B::OpenPenDynamics { .. } | B::ImportTip { .. } | B::ImportTexture { .. } | B::Pictures { .. }
                | B::PictureGroup { .. } => EditAction::NONE,
            },
            A::BrushLibrary { action } => match action {
                Bl::OpenBrush { .. } | Bl::OpenEraserBrush { .. } | Bl::NewBrushFromCurrent | Bl::DeleteSet { .. } | Bl::DeleteLibrary { .. }
                | Bl::Each { .. } | Bl::ConfirmRestoreBackupSheet { .. } | Bl::CommitRestoreBackup { .. } => EditAction::start_only(tool_start),
                Bl::OpenLibrary | Bl::BackToLibrary | Bl::SelectSet { .. } | Bl::SelectDrawerPickerSet { .. } | Bl::SelectRecent | Bl::SetSearch { .. }
                | Bl::BeginRenameSet { .. } | Bl::BeginRenameLibrary { .. } | Bl::CancelRename | Bl::OpenSetList { .. } | Bl::SearchSetList { .. } | Bl::CloseSetList
                | Bl::NewSet { .. } | Bl::NewSetWith { .. } | Bl::RenameSet { .. } | Bl::DuplicateSet { .. } | Bl::ShowSetUnder { .. } | Bl::SetSetIcon { .. }
                | Bl::NewLibrary { .. } | Bl::RenameLibrary { .. } | Bl::MergeLibrary { .. } | Bl::MoveSets { .. } | Bl::ReorderLibrary { .. }
                | Bl::FoldLibrary { .. } | Bl::ShowLibrary { .. } | Bl::OpenForDrop { .. } | Bl::EndDrop | Bl::Choose { .. } | Bl::LetGo | Bl::RowClicked { .. }
                | Bl::StepSet { .. } | Bl::MoveBrushes { .. } | Bl::CopyBrushes { .. } | Bl::ReorderBrush { .. } | Bl::StepBrushes { .. } | Bl::PinBrush { .. }
                | Bl::UnpinBrush { .. } | Bl::ShowInLibrary { .. } | Bl::ShowSet { .. } | Bl::CloseSheet { .. } | Bl::RequestImport | Bl::RequestExport { .. }
                | Bl::PromptExportAbr { .. } | Bl::ConfirmExportAbr { .. } | Bl::CommitImportPack { .. } | Bl::SetRestoreBackupMode { .. } => EditAction::NONE,
            },
            A::CurveEditor { target, action } => {
                let (place, brush_or_effect, effect_layer) = match target {
                    Ct::BrushInput { .. } => (P::BRUSH_CURVE, true, None),
                    Ct::Effect { layer, .. } => (P::DRAWING, true, Some(*layer)),
                    Ct::Pressure { .. } => (P::PRESSURE, false, None),
                    Ct::Tilt { .. } => (P::TILT, false, None),
                };
                let start = StartDeps::from_places(place);
                match action {
                    Ca::Contact { phase, contact, .. } => { let p = Ep::from_contact(*phase); EditAction::contact(*contact, p, if p == Ep::Down { place } else { P::NONE }).with_start(start) }
                    Ca::Gesture { phase, .. } => { let p = Ep::from_contact(*phase); EditAction::contact(None, p, if p == Ep::Down && brush_or_effect { place } else { P::NONE }).with_start(start) }
                    Ca::RemoveAt { contact, .. } => EditAction::contact(*contact, Ep::End, if brush_or_effect { place } else { P::NONE }).with_start(start),
                    Ca::Reset | Ca::Number { .. } => EditAction::write(place),
                    Ca::Key { key_event, pressed, .. } => EditAction::write(
                        if *pressed && key_event != "Escape" && effect_layer.is_none_or(|layer| session.is_some_and(|s| s.property_editor_for(layer).key().is_none())) { place } else { P::NONE }
                    ),
                }
            }
            A::PressureCalibration { action, .. } => match action {
                Pc::Sensitivity { .. } => EditAction::write(P::PRESSURE),
                Pc::Apply | Pc::Cancel | Pc::Drag { .. } => EditAction::start_only(S::BRUSH),
                Pc::Measure { .. } => EditAction::NONE,
            },
            A::TiltCalibration { action, .. } => match action {
                Tc::Axes { .. } | Tc::Panel { action: Pc::Sensitivity { .. } } => EditAction::write(P::TILT),
                Tc::Panel { action: Pc::Apply | Pc::Cancel | Pc::Drag { .. } } => EditAction::start_only(S::BRUSH),
                Tc::Panel { action: Pc::Measure { .. } } => EditAction::NONE,
            },
            A::Effect { action } => match action {
                E::Gesture { phase, .. } | E::CurveContact { phase, .. } => { let p = Ep::from_contact(*phase); EditAction::contact(None, p, if p == Ep::Down { P::DRAWING } else { P::NONE }) }
                E::CurveRemoveAt { .. } => EditAction::contact(None, Ep::End, P::DRAWING),
                E::CurveKey { layer, key_event, pressed, .. } => EditAction::write(
                    if *pressed && key_event != "Escape" && session.is_some_and(|s| s.property_editor_for(*layer).key().is_none()) { P::DRAWING } else { P::NONE }
                ),
                E::LayerOpacity { .. } | E::Set { .. } | E::Number { .. } | E::Reset { .. } | E::Gradient { .. } | E::CurvePoint { .. } | E::CurveNumber { .. }
                | E::UseCurrentColor { .. } | E::LookupPreset { .. } | E::AutoLevels { .. } | E::TargetCurve { .. } | E::Calibrate { .. } => EditAction::write(P::DRAWING),
                E::ImportLookup { .. } | E::SelectPage { .. } | E::CurveSelectPoint { .. } | E::Insert { .. } | E::InsertAttached { .. } | E::TryFilter { .. }
                | E::TrialScope { .. } | E::ApplyTrial { .. } | E::DiscardTrial { .. } | E::ImportPaper { .. } | E::AddPaper { .. } | E::RenamePaper { .. } | E::DeletePaper { .. } => EditAction::NONE,
            },
            A::Ruler { .. } => EditAction::write(P::DRAWING).with_start(S::GUIDE),
            A::SetLayerOpacity { .. } | A::PropertyColorMenu { .. } | A::PropertyColorValue { .. } | A::GradientColorMenu { .. } | A::GradientColorValue { .. }
            | A::Tonal { .. } | A::TransformReference { .. } => EditAction::write(P::DRAWING),
            A::SetColor { .. } => EditAction::write(session.map_or(P::NONE, Self::color_places)),
            A::ColorContact { phase } => { let p = Ep::from_contact(*phase); EditAction::contact(None, p, on_down(p, &Self::color_places)).with_start(S::COLOR) }
            A::ScopedColorContact { scope, phase, .. } => { let p = Ep::from_contact(*phase); EditAction::contact(scope.contact(), p, on_down(p, &Self::color_places)).with_start(S::COLOR) }
            A::Color { action } | A::ColorEdit { action, .. } => match action {
                Co::ToggleReadout | Co::EditorMemory { .. } => EditAction::NONE,
                Co::Undo | Co::Redo => EditAction::write(P::COLOR),
                Co::Library { action: Cl::Use { .. } } | Co::QuickColor { .. } | Co::HdrIntensity { .. } | Co::StepHdrIntensity { .. } | Co::SetSlot { .. }
                | Co::SetSlotIntensity { .. } | Co::Definition { .. } | Co::Select { .. } | Co::ToggleTransparent | Co::Swap | Co::Reset | Co::Shape { .. }
                | Co::PickWheel { .. } => EditAction::write(session.map_or(P::NONE, Self::color_places)),
                Co::Library { action: Cl::NameCurrent { .. } | Cl::SelectPalette { .. } | Cl::Import { .. } | Cl::CreatePalette { .. } | Cl::RenamePalette { .. }
                    | Cl::RemovePalette { .. } | Cl::Store { .. } | Cl::Rename { .. } | Cl::Remove { .. } | Cl::Reorder { .. } | Cl::UndoReorder { .. } | Cl::RedoReorder { .. } } => EditAction::NONE,
            },
            A::Bubble { action } => match action {
                Bu::Ring { id, phase, position, contact } => {
                    let p = Ep::from_contact(*phase);
                    let (places, start) = session.map_or((P::NONE, S::NONE), |s| {
                        if p == Ep::Down {
                            match s.bubble_ring_setting(*id, *position) {
                                Some(k) => s.setting_edit_places_and_start(k, None),
                                None => (P::NONE, S::BRUSH),
                            }
                        } else if let Some(edit) = s.active_ring(*id, *contact) {
                            (P::NONE, s.setting_start_deps(&edit.setting_id, edit.places))
                        } else {
                            (P::NONE, S::NONE)
                        }
                    });
                    EditAction::contact(*contact, p, places).with_start(start)
                }
                Bu::ResetRing { id, position } => EditAction::start_only(
                    session.and_then(|s| s.bubble_ring_setting(*id, *position).map(|k| s.reset_setting_places_and_start(k, None).1)).unwrap_or(S::BRUSH)
                ),
                Bu::Wheel { id, phase, position, contact, .. } => { let p = Ep::from_contact(*phase); EditAction::contact(*contact, p, on_down(p, &|s| if s.bubble_color_down_valid(*id, true, *position) { s.color_places() } else { P::NONE })).with_start(S::COLOR) }
                Bu::Intensity { id, phase, position, contact } => { let p = Ep::from_contact(*phase); EditAction::contact(*contact, p, on_down(p, &|s| if s.bubble_color_down_valid(*id, false, *position) { s.color_places() } else { P::NONE })).with_start(S::COLOR) }
                Bu::AfterCancel { contact, then } => {
                    let start = session.map_or(S::NONE, |s| {
                        let owner = if let Some(edit) = s.active_ring_by_contact(*contact) {
                            s.setting_start_deps(&edit.setting_id, edit.places)
                        } else if s.bubble_state.wheel_contact_id() == Some(*contact) { S::COLOR } else { S::NONE };
                        owner.union(s.edit_action(&UiAction::Bubble { action: (**then).clone() }).start)
                    });
                    EditAction::contact(Some(*contact), Ep::End, P::NONE).with_start(start)
                }
                Bu::SetIntensity { .. } => EditAction::write(session.map_or(P::NONE, Self::color_places)),
                Bu::Tap { .. } | Bu::Choose { .. } => EditAction::start_only(tool_start),
                Bu::Drag { .. } | Bu::Beads { .. } | Bu::PutBack { .. } | Bu::PutBackAll | Bu::SetOptions { .. }
                | Bu::ToggleSliders { .. } | Bu::Option { .. } | Bu::ToggleRingSetting { .. } | Bu::Palette { .. } | Bu::Resize { .. } | Bu::Properties { .. } | Bu::Close { .. } | Bu::MeasureCard { .. } => EditAction::NONE,
            },
            A::Layer { action } => match action {
                L::Tool { .. } => EditAction::start_only(tool_start),
                L::New { .. } | L::NewVector | L::NewBelow | L::Select { .. } | L::SelectContent { .. } | L::SelectRow { .. } | L::ToggleSelection { .. }
                | L::SelectAllLayers { .. } | L::GroupSelected | L::Ungroup { .. } | L::LeaveVectorGroup | L::Flatten | L::DeleteSelected | L::Delete { .. }
                | L::SelectAdjacent { .. } | L::AddMask { .. } | L::DeleteMask { .. } | L::ApplyMask { .. } | L::EnableMask { .. } | L::MaskSelection { .. }
                | L::RepairSourceProfile { .. } | L::RasterizeSource { .. } => EditAction::start_only(S::ALL),
                L::Reference { .. } | L::ReferenceSelection => EditAction::start_only(S::SOURCE),
                L::CloseOpacity { .. } | L::Context { .. } | L::BeginRename { .. } | L::CancelRename | L::DuplicateSelected | L::Visibility { .. }
                | L::VisibilitySweep { .. } | L::ShowParents { .. } | L::ShowAll | L::SoloSelected | L::Solo { .. } | L::Clear { .. } | L::CopyMask { .. }
                | L::PasteMask { .. } | L::Rename { .. } | L::Duplicate { .. } | L::ToggleAlphaLock { .. } | L::ToggleActiveAlphaLock | L::AlphaLock { .. }
                | L::Lock { .. } | L::PositionLock { .. } | L::PixelsLock { .. } | L::ToggleActivePositionLock | L::ToggleActivePixelsLock | L::Clip { .. }
                | L::ToggleActiveClip | L::AttachEffect { .. } | L::TogglePassThrough { .. } | L::Blend { .. } | L::FillSelection | L::LinkMask { .. }
                | L::ShowMask { .. } | L::InvertMask { .. } | L::ClearMask { .. } | L::MoveLayer { .. } | L::Deselect | L::InvertSelection | L::Collapse { .. }
                | L::Reparent { .. } | L::Drop { .. } => EditAction::NONE,
            },
            A::QuickMenu { action } => match action {
                Q::Toggle { .. } | Q::Open { .. } | Q::Close | Q::SelectTab { .. } | Q::AddTab { .. } | Q::RemoveTab { .. } | Q::AddOpener { .. } | Q::RemoveOpener { .. }
                | Q::CreateMenu { .. } | Q::DeleteMenu { .. } | Q::RestoreStarter | Q::ReorderTabs { .. } | Q::SetTabSize { .. } | Q::SetToolbarStyle { .. } | Q::RemoveTile { .. }
                | Q::MoveTile { .. } | Q::InsertControl { .. } | Q::OpenSettings { .. } | Q::EditTools { .. } | Q::Resize { .. } | Q::DragTab { .. } | Q::DragControl { .. } => EditAction::NONE,
            },
            A::Invoke { command } => match command {
                C::ResetMaskColors | C::SwapMaskColors => EditAction::write(P::COLOR),
                C::EraseTouchedPart | C::EraseWholePaths | C::EraseToIntersection => {
                    let places = if session.is_some_and(|s| s.vector_erasing_layer(false).is_some()) { P::BRUSH } else { P::NONE };
                    EditAction::write(places).with_start(S::BRUSH)
                }
                C::LiquifyReset => EditAction::write(P::DRAWING),
                C::ResetBrush => EditAction::write(P::BRUSH.union(P::BRUSH_CURVE)),
                C::Undo | C::Redo => {
                    let places = session.and_then(|s| s.ordinary_history_places(*command == C::Redo)).unwrap_or(P::NONE);
                    EditAction::write(places).with_start(S::GUIDE.union(S::SOURCE))
                }
                C::ShowRulers | C::SnapRulers | C::PauseRuler | C::CenterRuler | C::NewSymmetryRuler | C::NewPerspectiveRuler | C::DeleteRuler => {
                    EditAction::start_only(S::GUIDE)
                }
                C::CloneSourceArm | C::CloneAligned | C::CloneFlipHorizontal | C::CloneFlipVertical | C::CloneResetOffset
                | C::SelectionEditing | C::SelectionReference | C::UseReferenceBelow => EditAction::start_only(S::SOURCE),
                C::ColorMixOklab | C::ColorMixLinear | C::ColorMixClassic | C::ColorMixPaint
                | C::TaperAuto | C::TaperOff | C::TaperFixed | C::TaperProportional
                | C::BlendPerceptual | C::BlendLinear | C::EditLastStroke
                | C::SelectionBrushPressure | C::SelectionSnap => EditAction::start_only(S::BRUSH),
                C::SelectionBrush | C::TonalSelect | C::DrawingBrush | C::Sculpt | C::Pen | C::Pencil | C::Brush | C::Eraser
                | C::Airbrush | C::Blend | C::Liquify | C::Clone | C::Heal | C::SpotHeal | C::Lasso | C::LassoFill | C::EncloseFill
                | C::PaintUnfilled | C::Select | C::RectangleSelect | C::EllipseSelect | C::PolygonSelect | C::ColorSelect | C::Move
                | C::ScaleRotate | C::EditPoints | C::CorrectLine | C::Crop | C::Hand | C::Zoom | C::RotateView | C::Eyedropper
                | C::Gradient | C::Figure | C::Text | C::Balloon | C::Ruler | C::AutoSelect | C::Fill
                | C::ApplyTransform | C::CancelTransform | C::LiquifyAdjust | C::RefineEdge => EditAction::start_only(tool_start),
                C::QuickMask | C::ReturnToArtwork | C::NewSelectionLayer | C::MaskSelection | C::LoadSelectionLayer
                | C::AddLayer | C::NewVectorLayer | C::NewText | C::DeleteLayer | C::ConvertToPaths | C::RasterizeLayer | C::ConvertToObject
                | C::MergeDown | C::MergeVisible | C::FlattenImage | C::StampVisible | C::MergeGroup | C::NewDodgeBurnLayer
                | C::EditLayerMask | C::EditLayerContent | C::LayerMaskEnabled | C::ApplyLayerMask | C::InvertLayerMask
                | C::ConvertColorSpace | C::AssignProfile | C::ChangeBitDepth | C::RepairSourceProfile | C::RasterizeSource
                | C::FrequencySeparation | C::DiscardPaintEdits => EditAction::start_only(S::ALL),
                C::SearchCommands | C::PenPressure | C::PenTilt | C::SdrRendition | C::PreviewSdr | C::SoftProofSetup | C::SoftProof
                | C::GamutWarning | C::Histogram | C::Waveform | C::ImportImage | C::PasteImage | C::DocumentProperties | C::ImportReport
                | C::NewDocument | C::OpenDocument | C::SaveDocument | C::SaveDocumentAs | C::ExportDocument | C::ExportAgain | C::CloseDocument
                | C::SaveSelectionLayer | C::Reselect | C::SelectionOutline | C::MaskOverlay | C::MaskOverlayProtected | C::FillSelectionMask
                | C::ClearSelectionMask | C::SelectionNew | C::SelectionAdd | C::SelectionSubtract
                | C::SelectionIntersect | C::SelectionAntialias | C::SelectionConstrainAngles | C::SelectionFixedRatio | C::SelectionFixedSize
                | C::SelectionFromCenter | C::FigureSquare | C::CompleteSelection | C::CancelSelection | C::SelectionVisible | C::TransformAgain
                | C::TransformSnapping | C::PlacementOriginalSize | C::CenterZoomClicks | C::ClearLayer | C::FillSelection | C::FlatAllAreas
                | C::SelectAll | C::Deselect | C::InvertSelection | C::UndoWorkspace | C::RedoWorkspace | C::NewToolbar | C::ManageToolbars
                | C::CustomizeWorkspaceUi | C::FitCanvas | C::FitWidth | C::FillView | C::ZoomSelection | C::ResetRotation | C::KeepCanvasUpright
                | C::ResetView | C::PreviousView | C::SaveView | C::RestoreView | C::NextDrawing | C::PreviousDrawing | C::ZoomIn | C::ZoomOut
                | C::RotateLeft | C::RotateRight | C::FlipHorizontal | C::FlipVertical | C::ToggleTheme | C::Settings | C::EditBrush
                | C::BrushLibrary | C::NewBrushSet | C::ImportBrushes | C::ExportBrushSet | C::BendText | C::TextOnPath | C::FlipTextSide
                | C::ConvertToPointText | C::ConvertToTextBox | C::DistortText | C::RaiseLayer | C::JoinPaths | C::ClosePath | C::SplitPath
                | C::ReversePath | C::MakeCompoundPath | C::ReleaseCompoundPath | C::GroupObjects | C::UngroupObjects | C::SimplifyPaths
                | C::DuplicateVectorPaths | C::SmoothPoints | C::CornerPoints | C::FinishPath | C::CancelPath | C::BringToFront
                | C::BringForward | C::SendBackward | C::SendToBack | C::AlignLeft | C::AlignCenter | C::AlignRight | C::AlignTop
                | C::AlignMiddle | C::AlignBottom | C::SpaceEvenlyAcross | C::SpaceEvenlyDown | C::AlignToCanvas | C::LowerLayer
                | C::ResetLayout | C::PutBackBubbles | C::ZenMode | C::OneFingerDrag | C::Fullscreen | C::NewWindow | C::CloseWindow
                | C::KeyboardShortcuts | C::QuickMenus | C::About | C::Website | C::SourceCode | C::Drawings | C::Gallery
                | C::ShowCanvasActionBar | C::ShowToolSettingsBar | C::TransformFlipHorizontal | C::TransformFlipVertical
                | C::TransformRotateLeft | C::TransformRotateRight | C::ResetTransform | C::RemoveSelectionPoint | C::TransformFree
                | C::TransformUniform | C::TransformDistort | C::TransformPerspective | C::TransformNearest | C::TransformBilinear
                | C::TransformBicubic | C::TransformWarp | C::WarpGridThree | C::WarpGridFour | C::WarpGridFive | C::WarpSplitVertical
                | C::WarpSplitHorizontal | C::WarpSplitCross | C::WarpSelectPoints | C::WarpResetGrid | C::ClearSelected | C::ClearOutside
                | C::CopySelectionToLayer | C::CutSelectionToLayer | C::ActualPixels | C::InvertSelectionLayer | C::FillAreasTransparent
                | C::FillAreasTransparentOrWhite | C::FillAreasAnyColour | C::FillConnected | C::FillEverywhere | C::SmoothRegionEdges
                | C::StopAtColors | C::CloseGapsAuto | C::CloseGapsOff | C::EdgesLineMiddle | C::EdgesExact | C::EdgesGrowShrink
                | C::CanvasSize | C::CropCanvasToSelection | C::GrowSelection | C::ShrinkSelection | C::FeatherSelection | C::BorderSelection
                | C::SmoothSelection | C::TransformSelectionOutline | C::CropRatioFree | C::CropRatioOriginal | C::CropRatioSquare
                | C::CropRatioFourFive | C::CropRatioTwoThree | C::CropRatioFiveSeven | C::CropRatioSixteenNine | C::CropSwapOrientation
                | C::CropOverlayThirds | C::CropOverlayGrid | C::CropOverlayDiagonal | C::CropOverlayGolden | C::CropCycleOverlay
                | C::CropStraighten | C::CropDeleteCroppedPixels | C::StraightenToGuide | C::ImageSize | C::RotateImageLeft
                | C::RotateImageRight | C::RotateImage180 | C::FlipImageHorizontal | C::FlipImageVertical | C::Trim | C::RevealAll
                | C::CropFitContent | C::TransformLanczos | C::MoveLeaveCopy | C::ObjectAllLayers | C::Copy | C::Cut | C::CopyMerged
                | C::CopyPixels | C::PasteAsNewImage | C::PasteInPlace | C::PasteAtView | C::PasteAtCursor | C::PasteInto
                | C::ScaleOutlineWidths | C::EdgeRefine | C::EdgeKeep | C::EdgeRemove | C::EdgeViewOriginal | C::EdgeViewOverlay
                | C::EdgeViewBelow | C::EdgeViewBlack | C::EdgeViewWhite | C::EdgeViewMask | C::EdgeRemoveFringe => EditAction::NONE,
            },
            A::SelectBrush { .. } | A::SelectEraserBrush { .. } | A::SelectToolGroup { .. } | A::SelectBrushSet { .. } | A::SelectLibrarySet { .. }
            | A::CycleTool { .. } | A::PreviousTool | A::ChooseToolVariant { .. } | A::DoubleClickTool { .. } | A::ActivateTile { .. }
            | A::ActivateHeaderItem { .. } => EditAction::start_only(tool_start),
            A::SelectLayer { .. } | A::RestoreWorkspace { .. } | A::RestoreSettings { .. } | A::RestoreSavedSettings { .. } | A::Preferences { .. } => {
                EditAction::start_only(S::ALL)
            }
            A::Navigator { .. } | A::DragWorkspace { .. } | A::BeginTabDrag { .. } | A::ResizeFloating { .. } | A::DragDivider { .. } | A::NudgeDivider { .. } | A::MovePanel { .. }
            | A::MoveGroup { .. } | A::MoveColumn { .. } | A::MoveTile { .. } | A::DoubleClickPanelHandle { .. } | A::ResetColumnWidth { .. } | A::SelectPanelTab { .. } | A::ZoomTool { .. }
            | A::SetZoom { .. } | A::SetRotation { .. } | A::SetRotationFromSlider { .. } | A::SetZoomLocked { .. } | A::SetRotationLocked { .. } | A::SetRotationSnapping { .. }
            | A::Gallery { .. } | A::GallerySidebar { .. } | A::GallerySidebarWidth { .. } | A::SetGalleryAddedFolders { .. } | A::SetGalleryLastView { .. } | A::SetGalleryOrder { .. }
            | A::SetGalleryFiles { .. } | A::TextEdit { .. } | A::Text { .. } | A::DrawingTabOrder { .. } | A::FileDrop { .. } | A::ColorSlotMenu { .. } | A::LayerContextMenu { .. }
            | A::LayerDropPreview { .. } | A::LayerGesture { .. } | A::PaletteCommand { .. } | A::PenInput { .. } | A::Histogram { .. } | A::PrintProof { .. }
            | A::CommandSearch { .. } | A::Selection { .. } | A::CanvasSize { .. } | A::ImageSize { .. } | A::OpenNewDrawing { .. } | A::NewDrawing { .. } | A::ColorEditor { .. }
            | A::PalettePrompt { .. } | A::PaperPicker { .. } | A::FrequencySeparation { .. } | A::SimplifyPaths { .. } | A::TextShape { .. } | A::Balloon { .. } | A::CorrectLine { .. }
            | A::ChooseSnappedShape { .. } | A::ReleaseFingerObject | A::MeasureHeader { .. } | A::WorkspaceManager { .. } | A::WindowFullscreen { .. }
            | A::ShowClippedColors { .. } | A::FilterPicker { .. } | A::MeasureTitlebar { .. } | A::MeasureWorkspaceBottom { .. } | A::MeasurePanels { .. } | A::MeasureDrawerTiles { .. }
            | A::MeasureColumnDrawers { .. } | A::MeasureColumnScroll { .. } | A::Customize { .. } | A::ToggleOtherBrushes
            | A::MeasureCanvasBar { .. } | A::RevealCanvasBar { .. } | A::Notice { .. } | A::ColorPicker { .. }
            | A::ToggleSliderBookmark { .. } | A::SetColorSampleSize { .. } | A::SetLayerVisibility { .. } | A::SetTheme { .. } | A::SystemMotionChanged { .. }
            | A::SystemContrastChanged { .. } | A::SystemThemeChanged { .. } | A::NewDocumentPreferences { .. } | A::OpenSettings { .. }
            | A::PrepareExport { .. } | A::ExportDialog { .. } | A::RespondExportDialog { .. } | A::RespondDocumentProperties { .. } | A::ImportReport { .. }
            | A::ImportPrompt { .. } | A::SourceDialog { .. } | A::ColorChangeDialog { .. } | A::SavedProfile { .. } | A::CompleteRequest { .. } | A::CompleteRequestFailure { .. }
            | A::CloseSurfaces { .. } | A::CloseSettings => EditAction::NONE,
        }
    }

    pub(crate) fn occupied_edit_places(&self, ignore_id: Option<ContactId>) -> EditPlaces {
        let mut places = self.held_edits().into_iter()
            .filter(|e| e.id.is_none_or(|id| ignore_id != Some(id)))
            .fold(self.queued_edit_places(ignore_id), |acc, e| acc.union(e.places));
        if self.trial_handle_dragging() { places = places.union(EditPlaces::DRAWING); }
        places
    }

    pub(crate) fn conflicts_for(&self, places: EditPlaces, ignore_id: Option<ContactId>) -> bool {
        let wanted = places.without(self.controls.owned_edit);
        !wanted.is_empty() && self.occupied_edit_places(ignore_id).overlaps(wanted)
    }

    pub(crate) fn conflicts(&self, places: EditPlaces) -> bool {
        self.conflicts_for(places, None)
    }

    fn resolve_down(&self, source: ControlRef, id: ContactId, turn: u64, action: &UiAction) -> Option<ResolvedDown> {
        let (surface, trial_serial, tap, known) = self.validate_down_in(source, id, turn, action, false)?;
        let places = known.unwrap_or_else(|| self.setting_places_for(setting_parts(action).unwrap().0, Some(surface)));
        Some(ResolvedDown { surface, trial_serial, tap, places })
    }

    fn validate_down_in(&self, source: ControlRef, id: ContactId, turn: u64, action: &UiAction, from_deferred: bool) -> Option<(ControlSurface, Option<u64>, BarTap, Option<EditPlaces>)> {
        let id_ok = if from_deferred {
            !self.has_active_contact(id) && !self.has_queued_brush_contact(id)
        } else {
            self.contact_id_fresh(id)
        };
        if turn != self.state.phone.turn_generation || !id_ok || !is_valid_contact_payload(action) {
            return None;
        }
        let (surface, offer, target) = self.presented_offer(source)?;
        if !offer.kind.accepts(action) { return None; }
        let trial_serial = match target { ControlTarget::FilterBar { trial_serial, .. } => Some(*trial_serial), _ => None };
        let places = if let Some((setting_id, value)) = setting_parts(action) {
            if value.is_some_and(|v| !v.is_finite()) || (setting_id == "liquify_amount" && self.operation.liquify.is_none()) { return None; }
            None
        } else if let UiAction::CurveEditor { target: CurveEditorTarget::BrushInput { key }, action: CurveEditorAction::Contact { epoch, point, extent, .. } } = action {
            if point.iter().any(|v| !v.is_finite())
                || extent.iter().any(|v| !v.is_finite() || *v <= 0.0)
                || !self.brush_settings.as_ref().is_some_and(|s| s.curve_epoch == *epoch)
                || self.tools.curve_points(self.state.brush.preset, *key).is_err()
            {
                return None;
            }
            Some(EditPlaces::BRUSH_CURVE)
        } else {
            let effect = effect_phase_action(ContactPhase::Down, action.clone())?;
            effect_edit_kind(&effect, trial_serial)?;
            match &effect {
                EffectAction::LayerOpacity { opacity, .. } if !opacity.is_finite() => return None,
                EffectAction::CurveContact { layer, key, epoch, point, extent, .. }
                    if !self.curve_action_target(*layer, key, *epoch)
                        || point.iter().any(|v| !v.is_finite())
                        || extent.iter().any(|v| !v.is_finite() || *v <= 0.0) => return None,
                EffectAction::Gradient { target: GradientDestination::Tool { epoch }, edit }
                    if *epoch != self.state.document_file.epoch
                        || !matches!(self.layer_interaction.tool, LayerCanvasTool::Gradient { .. })
                        || matches!(edit, GradientEdit::Stop { position, .. } if !position.is_finite()) => return None,
                EffectAction::Gradient { target: GradientDestination::Effect { layer, epoch, .. }, edit }
                    if !self.property_editor_for(*layer).accepts(*layer, *epoch)
                        || matches!(edit, GradientEdit::Stop { position, .. } if !position.is_finite()) => return None,
                _ => {}
            }
            Some(EditPlaces::DRAWING)
        };
        let tap = BarTap {
            instance: control_instance_key(surface, target, offer),
            carry: offer.group.and_then(|g| Some((g, self.bar_tap_owner(surface)?))),
        };
        Some((surface, trial_serial, tap, places))
    }

    pub(crate) fn preview_control_action<'a>(&'a self, input: &'a ControlInput) -> Option<&'a UiAction> {
        self.preview_control_action_in(input, false)
    }

    pub(crate) fn preview_deferred_control_action<'a>(&'a self, input: &'a ControlInput) -> Option<&'a UiAction> {
        self.preview_control_action_in(input, true)
    }
    pub(crate) fn reset_preview_action(&self, source: ControlRef) -> Option<&UiAction> {
        let (_, offer, _) = self.presented_offer(source)?;
        match &offer.kind { OfferKind::Reset(plan) => plan.preview_action(), _ => None }
    }

    fn preview_control_action_in<'a>(&'a self, input: &'a ControlInput, from_deferred: bool) -> Option<&'a UiAction> {
        match input {
            ControlInput::Activate { source, action } => (!action.is_contact_action()).then(|| self.resolve_offer(*source).filter(|(_, k, _, _)| k.accepts(action)).map(|_| action.as_ref())).flatten(),
            ControlInput::DoubleTap { source, action, fallback } => {
                let (_, _, _, presented) = (!action.is_contact_action()).then(|| self.resolve_offer_in(*source, false).filter(|(_, k, _, _)| k.accepts(action))).flatten()?;
                if self.follows_last_tap(*source, presented) { Some(action.as_ref()) }
                else { fallback.as_deref().and_then(|fb| self.preview_control_action_in(fb, from_deferred)) }
            }
            ControlInput::DoubleTapReset { source, fallback } => {
                let (surface, offer, target) = self.presented_offer(*source)?;
                let OfferKind::Reset(plan) = &offer.kind else { return None };
                let presented = control_instance_key(surface, target, offer);
                if self.follows_last_tap(*source, presented) { plan.preview_action() }
                else { fallback.as_deref().and_then(|fb| self.preview_control_action_in(fb, from_deferred)) }
            }
            ControlInput::Down { source, id, turn, action } => self.validate_down_in(*source, *id, *turn, action, from_deferred).map(|_| action.as_ref()),
            ControlInput::Move { id, action } | ControlInput::Up { id, action } => (self.controls.has_active_control_edit(*id) && is_valid_contact_payload(action)).then_some(action.as_ref()),
            ControlInput::Tap { .. } | ControlInput::OpenEditor { .. } | ControlInput::Cancel { .. } | ControlInput::Lost { .. } => None,
        }
    }

    fn note_admitted_control(&mut self) { self.engine.complete_liquify_momentum(); self.engine.backend_mut().shader_input(); }
    fn prepare_or_defer_control(&mut self, original: &UiAction, action: &UiAction, places: EditPlaces) -> GateResult<Option<UiChange>> {
        if !self.rendering_suspended && !self.workspace_read_only() && !self.workspace_transition {
            self.finish_for_validated_choice(action)?;
            if self.applies_open_mode(action) { self.prepare_document_action()?; }
        }
        Ok(self.defer_control_action(original, action, places).then(|| self.changed(regions::BRUSH | regions::COMMANDS, true)))
    }
    fn mark_admitted(mut res: GateResult<UiChange>) -> GateResult<UiChange> { if let Ok(c) = &mut res { c.control_admitted = true; } res }

    pub(crate) fn acting_on<T>(&mut self, surface: ControlSurface, run: impl FnOnce(&mut Self) -> T) -> T {
        let outer = self.controls.acting.replace(surface);
        let result = run(self);
        self.controls.acting = outer;
        result
    }

    fn reset_plan_places(&self, plan: &ResetPlan, surface: Option<ControlSurface>) -> EditPlaces {
        let one = |a: &UiAction| Self::classify_edit_action(Some(self), a, surface).places;
        match plan {
            ResetPlan::Action(a) => one(a),
            ResetPlan::ToggleTo { invoke, .. } => one(invoke),
            ResetPlan::Compound(actions) => actions.iter().fold(EditPlaces::NONE, |acc, a| acc.union(one(a))),
        }
    }

    fn admit_double_tap_fallback(&mut self, original: &UiAction, fallback: Option<&ControlInput>) -> Option<GateResult<UiChange>> {
        let id = fallback.and_then(ControlInput::contact_id)?;
        if self.deferred_contact_ended(id) { return Some(Ok(UiChange::default())); }
        if self.has_deferred_contact(id) {
            self.note_admitted_control();
            self.defer_control_tail(original.clone());
            return Some(Self::mark_admitted(Ok(self.changed(regions::BRUSH | regions::COMMANDS, true))));
        }
        (!self.has_active_contact(id)).then(|| Ok(UiChange::default()))
    }

    fn cancel_rejected_contact(&mut self, id: ContactId) -> GateResult<UiChange> {
        let mut change = self.end_contact_by_id(id, true)?;
        change.control_admitted = false;
        Ok(change)
    }

    fn cancel_double_tap_owner(&mut self, fallback_id: Option<ContactId>) -> GateResult<UiChange> {
        self.controls.last_tap = None;
        match fallback_id {
            Some(id) => self.cancel_rejected_contact(id),
            None => Ok(UiChange::default()),
        }
    }

    fn dispatch_admitted_control(&mut self, kind: OfferKind, action: UiAction, cancel_contact: Option<ContactId>) -> GateResult<UiChange> {
        if kind == OfferKind::HideCanvasBar { return Ok(self.hide_canvas_bar_from_menu(action)?); }
        let mut extra_regions = 0;
        let is_curve_remove = matches!(
            &action,
            UiAction::CurveEditor { action: CurveEditorAction::RemoveAt { .. }, .. }
                | UiAction::Effect { action: EffectAction::CurveRemoveAt { .. } }
        );
        if is_curve_remove {
            match (&action, cancel_contact) {
                (UiAction::CurveEditor { target: target @ CurveEditorTarget::BrushInput { .. }, .. }, Some(id)) => {
                    let owns_curve = self.controls.active_brush_curve.as_ref().is_some_and(|e| e.id == id && &e.target == target);
                    if !owns_curve || self.conflicts_for(EditPlaces::BRUSH_CURVE, Some(id)) {
                        return self.end_contact_by_id(id, true);
                    }
                    let mut change = self.within_owned_edit(EditPlaces::BRUSH_CURVE, |s| s.dispatch_action(action))?;
                    if self.brush_settings.as_ref().is_none_or(|s| s.curve_drag.is_none()) { self.controls.active_brush_curve = None; }
                    change.regions |= extra_regions;
                    return Ok(change);
                }
                (UiAction::Effect { action: EffectAction::CurveRemoveAt { layer, key, .. } }, Some(id))
                | (UiAction::CurveEditor { target: CurveEditorTarget::Effect { layer, key }, .. }, Some(id)) => {
                    let owns_curve = self.controls.active_effect.as_ref().is_some_and(|e| {
                        e.id == id && matches!(&e.kind, EffectEditKind::EffectCurve { layer: el, key: ek, .. } if el == layer && ek == key)
                    });
                    extra_regions |= self.end_contact_by_id(id, true)?.regions;
                    if !owns_curve || self.conflicts(EditPlaces::DRAWING) {
                        return Ok(if extra_regions != 0 { self.changed(extra_regions, true) } else { UiChange::default() });
                    }
                }
                (_, None) => {
                    if self.conflicts(self.edit_action(&action).places) {
                        return Ok(UiChange::default());
                    }
                }
                (_, Some(id)) => return self.end_contact_by_id(id, true),
            }
        } else if let Some(id) = cancel_contact {
            extra_regions |= self.end_contact_by_id(id, true)?.regions;
            if self.conflicts(self.edit_action(&action).places) {
                return Ok(if extra_regions != 0 { self.changed(extra_regions, true) } else { UiChange::default() });
            }
        }
        let mut change = self.dispatch(action)?;
        change.regions |= extra_regions;
        Ok(change)
    }

    fn execute_reset_plan(&mut self, plan: ResetPlan, cancel_contact: Option<ContactId>) -> GateResult<UiChange> {
        let extra = match cancel_contact { Some(id) => self.end_contact_by_id(id, true)?.regions, None => 0 };
        if self.conflicts(self.reset_plan_places(&plan, self.controls.acting)) {
            return Ok(if extra != 0 { self.changed(extra, true) } else { UiChange::default() });
        }
        let mut change = match plan {
            ResetPlan::Action(action) => self.dispatch(action)?,
            ResetPlan::ToggleTo { command, target, invoke } => match self.command_flags(command) {
                (true, sel) if sel != target => self.dispatch(invoke)?,
                _ => UiChange::default(),
            },
            ResetPlan::Compound(actions) => actions.into_iter().try_fold(UiChange::default(), |acc, a| Ok::<_, GateError>(acc.merged(self.dispatch(a)?)))?,
        };
        change.regions |= extra;
        Ok(change)
    }

    fn dispatch_double_tap(
        &mut self, original: UiAction, target: (ControlRef, u64), fallback: Option<Box<ControlInput>>,
        preview: Option<&UiAction>, (places, writes_brush): (EditPlaces, bool),
        run: impl FnOnce(&mut Self, Option<ContactId>) -> GateResult<UiChange>,
    ) -> GateResult<UiChange> {
        let (source, presented) = target;
        let fallback_id = fallback.as_deref().and_then(ControlInput::contact_id);
        if !self.follows_last_tap(source, presented) {
            self.controls.last_tap = None;
            return match fallback { Some(fb) => self.dispatch_control(*fb), None => Ok(UiChange::default()) };
        }
        if let Some(action) = preview
            && ((self.rendering_suspended && !Self::action_without_renderer(action))
                || (self.workspace_read_only() && !action.admitted_while_workspace_busy())
                || (self.edge_apply_pending() && deferred_edits::sets_edge_width(action)))
        {
            return self.cancel_double_tap_owner(fallback_id);
        }
        if fallback_id.is_none() && self.conflicts(places) {
            self.controls.last_tap = None;
            return Ok(UiChange::default());
        }
        if writes_brush && !self.workspace_read_only() && self.has_pending_brush_op() && self.queue_outer_brush_end() {
            return Self::mark_admitted(Ok(UiChange::default()));
        }
        self.controls.last_tap = None;
        self.note_admitted_control();
        if let Some(action) = preview && let Some(deferred) = self.prepare_or_defer_control(&original, action, places)? {
            return Self::mark_admitted(Ok(deferred));
        }
        Self::mark_admitted(run(self, fallback_id))
    }

    pub(crate) fn dispatch_control(&mut self, input: ControlInput) -> GateResult<UiChange> {
        let original = UiAction::Control { input: input.clone() };
        match input {
            ControlInput::Activate { source, action } => {
                if action.is_contact_action() { self.controls.last_tap = None; return Ok(UiChange::default()); }
                let offer_group = self.presented_offer(source).and_then(|(_, o, _)| o.group);
                let Some((surface, kind, _, tap_instance)) = self.resolve_offer(source).filter(|(_, k, _, _)| k.accepts(&action)) else {
                    self.controls.last_tap = None;
                    return Ok(UiChange::default());
                };
                if matches!(kind, OfferKind::OpenBarEditor(_, _)) { return Ok(UiChange::default()); }
                let needs_prior = requires_prior_tap(&kind, &action);
                if needs_prior && !self.follows_last_tap(source, tap_instance) {
                    self.controls.last_tap = None;
                    return Ok(UiChange::default());
                }
                if self.stale_layer_edit(&action) {
                    self.controls.last_tap = None;
                    return Ok(UiChange::default());
                }
                let places = Self::classify_edit_action(Some(self), &action, Some(surface)).places;
                if self.conflicts(places) {
                    return Ok(UiChange::default());
                }
                let carry = offer_group.and_then(|g| Some((g, self.bar_tap_owner(surface)?)));
                let next_last_tap = (!needs_prior).then_some(LastTap::at(tap_instance));
                self.note_admitted_control();
                if let Some(deferred) = self.prepare_or_defer_control(&original, &action, places)? {
                    self.controls.last_tap = next_last_tap;
                    return Self::mark_admitted(Ok(deferred));
                }
                self.controls.last_tap = next_last_tap;
                let change = self.acting_on(surface, |s| s.dispatch_admitted_control(kind, *action, None));
                self.controls.last_tap = self.controls.last_tap.and_then(|tap| {
                    let left = self.live_instance(source).or_else(|| self.carry_tap_left(surface, carry))?;
                    Some(LastTap { left, ..tap })
                });
                Self::mark_admitted(change)
            }
            ControlInput::Tap { source } => {
                let Some((_, _, _, tap_instance)) = self.resolve_offer(source) else {
                    self.controls.last_tap = None;
                    return Ok(UiChange::default());
                };
                self.controls.last_tap = Some(LastTap::at(tap_instance));
                Self::mark_admitted(Ok(UiChange::default()))
            }
            ControlInput::DoubleTap { source, action, fallback } => {
                let fallback_id = fallback.as_deref().and_then(ControlInput::contact_id);
                if let Some(early) = self.admit_double_tap_fallback(&original, fallback.as_deref()) { return early; }
                if action.is_contact_action() || self.stale_layer_edit(&action) {
                    return self.cancel_double_tap_owner(fallback_id);
                }
                let Some((surface, kind, _, presented)) = self.resolve_offer_in(source, false).filter(|(_, k, _, _)| k.accepts(&action)) else {
                    return self.cancel_double_tap_owner(fallback_id);
                };
                if matches!(kind, OfferKind::OpenBarEditor(_, _)) {
                    return self.cancel_double_tap_owner(fallback_id);
                }
                let writes = self.action_writes_brush(&action);
                self.dispatch_double_tap(original, (source, presented), fallback, Some(&action.clone()), (self.edit_action(&action).places, writes),
                    |s, c| s.acting_on(surface, |s| s.dispatch_admitted_control(kind, *action, c)))
            }
            ControlInput::DoubleTapReset { source, fallback } => {
                let fallback_id = fallback.as_deref().and_then(ControlInput::contact_id);
                if let Some(early) = self.admit_double_tap_fallback(&original, fallback.as_deref()) { return early; }
                let Some((surface, OfferKind::Reset(plan), _, presented)) = self.resolve_offer_in(source, false) else {
                    return self.cancel_double_tap_owner(fallback_id);
                };
                let writes = match &plan { ResetPlan::Action(a) => self.action_writes_brush(a), ResetPlan::ToggleTo { invoke, .. } => self.action_writes_brush(invoke), ResetPlan::Compound(v) => v.iter().any(|a| self.action_writes_brush(a)) };
                self.dispatch_double_tap(original, (source, presented), fallback, plan.preview_action().cloned().as_ref(), (self.reset_plan_places(&plan, Some(surface)), writes),
                    |s, c| s.acting_on(surface, |s| s.execute_reset_plan(plan, c)))
            }
            ControlInput::OpenEditor { .. } => Ok(UiChange::default()),
            ControlInput::Down { source, id, turn, action } => {
                let Some(down) = self.resolve_down(source, id, turn, &action) else {
                    self.controls.last_tap = None;
                    return Ok(UiChange::default());
                };
                if self.rendering_suspended && !Self::action_without_renderer(&action) { return Err(renderer_lifecycle::PAINTING_UNAVAILABLE.into()); }
                if self.workspace_read_only() && !action.admitted_while_workspace_busy() { return Err(self.workspace_read_only_error().into()); }
                if self.edge_apply_pending() && deferred_edits::sets_edge_width(&action) {
                    self.controls.record_contact(id);
                    return Ok(UiChange::default());
                }
                if self.conflicts_for(down.places, Some(id)) {
                    self.controls.record_contact(id);
                    return Ok(UiChange::default());
                }
                self.note_admitted_control();
                if let Some(deferred) = self.prepare_or_defer_control(&original, &action, down.places)? { return Self::mark_admitted(Ok(deferred)); }
                self.end_holds_for_tool_choice(&action);
                let result = self.begin_control_edit(down, id, *action);
                if !matches!(result, Err(GateError::Deferred)) {
                    self.controls.record_contact(id);
                }
                Self::mark_admitted(result)
            }
            ControlInput::Lost { id } | ControlInput::Cancel { id } => {
                if self.deferred_contact_ended(id) { return Ok(UiChange::default()); }
                if self.has_deferred_contact(id) {
                    self.note_admitted_control();
                    self.defer_control_tail(original);
                    return Self::mark_admitted(Ok(self.changed(regions::BRUSH | regions::COMMANDS, true)));
                }
                self.end_contact_by_id(id, matches!(input, ControlInput::Cancel { .. }))
            }
            tail => {
                let id = tail.contact_id().unwrap();
                let is_up = matches!(tail, ControlInput::Up { .. });
                if self.deferred_contact_ended(id) { return Ok(UiChange::default()); }
                if tail.inner_action().is_some_and(|a| !is_valid_contact_payload(a)) {
                    if is_up {
                        if self.has_deferred_contact(id) {
                            self.note_admitted_control();
                            self.defer_control_tail(ControlInput::cancel(id));
                            return Ok(self.changed(regions::BRUSH | regions::COMMANDS, true));
                        }
                        if self.has_active_contact(id) {
                            return self.cancel_rejected_contact(id);
                        }
                    }
                    self.controls.last_tap = None;
                    return Ok(UiChange::default());
                }
                if self.has_deferred_contact(id) {
                    self.note_admitted_control();
                    self.defer_control_tail(original);
                    return Self::mark_admitted(Ok(self.changed(regions::BRUSH | regions::COMMANDS, true)));
                }
                if !self.controls.has_active_control_edit(id) {
                    if is_up { self.controls.last_tap = None; }
                    return Ok(UiChange::default());
                }
                self.note_admitted_control();
                match tail {
                    ControlInput::Move { id, action } => self.step_control_edit(id, false, *action),
                    ControlInput::Up { id, action } => self.step_control_edit(id, true, *action),
                    _ => unreachable!(),
                }
            }
        }
    }

    fn begin_control_edit(&mut self, down: ResolvedDown, id: ContactId, action: UiAction) -> GateResult<UiChange> {
        if let Some((setting_id, value)) = setting_parts(&action) {
            return self.acting_on(down.surface, |s| s.begin_setting_edit(down.surface, setting_id.to_owned(), id, value, false, None, down.tap, Some(down.places)));
        }
        if let UiAction::CurveEditor { target: target @ CurveEditorTarget::BrushInput { .. }, .. } = &action {
            let target = target.clone();
            let preset = self.state.brush.preset;
            let change = self.within_owned_edit(EditPlaces::BRUSH_CURVE, |s| s.dispatch(action))?;
            if self.brush_settings.as_ref().is_some_and(|s| s.curve_drag.is_some()) {
                self.controls.active_brush_curve = Some(ActiveBrushCurveEdit { id, surface: down.surface, tap_instance: down.tap.instance, preset, target });
            }
            return Ok(change);
        }
        if let Some(effect) = effect_phase_action(ContactPhase::Down, action) && let Some(kind) = effect_edit_kind(&effect, down.trial_serial) {
            let change = self.within_owned_edit(EditPlaces::DRAWING, |s| s.dispatch(UiAction::Effect { action: effect }))?;
            if self.effect_gesture.is_some() || self.layer_interaction.gradient_before.is_some() || self.selection_masks.quick_property_gesture.is_some() {
                self.controls.active_effect = Some(ActiveEffectEdit { id, surface: down.surface, tap: down.tap, kind });
            }
            return Ok(change);
        }
        Ok(UiChange::default())
    }

    fn effect_contact_still_open(&self, kind: &EffectEditKind) -> bool {
        match kind {
            EffectEditKind::ToolGradient => self.layer_interaction.gradient_before.is_some(),
            EffectEditKind::EffectProperty { layer, key, layer_opacity, trial_serial } => {
                self.selection_masks.quick_property_gesture.as_ref().is_some_and(|(k, _)| k == key)
                    || self.effect_gesture.as_ref().is_some_and(|g| g.matches_target(*layer, key, *layer_opacity, *trial_serial))
            }
            EffectEditKind::EffectCurve { layer, key, trial_serial } => {
                self.effect_gesture.as_ref().is_some_and(|g| g.matches_target(*layer, key, false, *trial_serial))
            }
        }
    }

    fn step_control_edit(&mut self, id: ContactId, finish: bool, action: UiAction) -> GateResult<UiChange> {
        if let Some(e) = self.controls.setting(id).filter(|e| !e.legacy_zero && e.ring.is_none()) {
            let (expected_id, surface, tap) = (e.setting_id.clone(), e.surface, e.tap);
            let Some((_, value)) = setting_parts(&action).filter(|(sid, _)| *sid == expected_id) else {
                return if finish { self.cancel_rejected_contact(id) } else { Ok(UiChange::default()) };
            };
            let res = self.step_setting_edit(id, finish, value);
            if finish && res.is_ok() && !self.controls.has_active_control_edit(id) { self.finish_bar_tap(surface, tap); }
            return Self::mark_admitted(res);
        }
        if self.controls.active_effect.as_ref().is_some_and(|e| e.id == id) {
            let (surface, kind, tap) = {
                let e = self.controls.active_effect.as_ref().unwrap();
                (e.surface, e.kind.clone(), e.tap)
            };
            let phase = if finish { ContactPhase::Up } else { ContactPhase::Move };
            let trial_serial = match &kind {
                EffectEditKind::EffectProperty { trial_serial, .. } | EffectEditKind::EffectCurve { trial_serial, .. } => *trial_serial,
                EffectEditKind::ToolGradient => None,
            };
            let matched = effect_phase_action(phase, action).filter(|eff| effect_edit_kind(eff, trial_serial).as_ref() == Some(&kind));
            let Some(eff) = matched else {
                return if finish { self.cancel_rejected_contact(id) } else { Ok(UiChange::default()) };
            };
            if finish { self.controls.active_effect = None; }
            let res = self.within_owned_edit(EditPlaces::DRAWING, |s| Ok(s.dispatch(UiAction::Effect { action: eff })?));
            if finish && self.effect_contact_still_open(&kind) {
                self.controls.active_effect = Some(ActiveEffectEdit { id, surface, tap, kind });
                return self.cancel_rejected_contact(id);
            }
            if finish && res.is_ok() { self.finish_bar_tap(surface, tap); }
            return Self::mark_admitted(res);
        }
        if self.controls.active_brush_curve.as_ref().is_some_and(|e| e.id == id) {
            let (target, tap_instance, preset) = {
                let e = self.controls.active_brush_curve.as_ref().unwrap();
                (e.target.clone(), e.tap_instance, e.preset)
            };
            let valid_epoch = match &action {
                UiAction::CurveEditor { target: t, action: CurveEditorAction::Contact { epoch, .. } } if t == &target => {
                    self.state.brush.preset == preset && self.brush_settings.as_ref().is_some_and(|s| s.curve_epoch == *epoch)
                }
                _ => false,
            };
            if !valid_epoch {
                return if finish { self.cancel_rejected_contact(id) } else { Ok(UiChange::default()) };
            }
            let res = self.within_owned_edit(EditPlaces::BRUSH_CURVE, |s| s.dispatch_action(action));
            if finish && res.is_ok() && self.brush_settings.as_ref().is_none_or(|s| s.curve_drag.is_none()) {
                self.controls.active_brush_curve = None;
                self.controls.last_tap = Some(LastTap::at(tap_instance));
            }
            return Self::mark_admitted(res);
        }
        Ok(UiChange::default())
    }

    fn end_held(&mut self, owner: Owner, cancel: bool) -> GateResult<UiChange> {
        match owner {
            Owner::Ring(key) => self.finish_bubble_ring(key, cancel, None),
            Owner::Wheel => Ok(self.end_bubble_wheel(cancel)?.unwrap_or_default()),
            Owner::Setting(key) => if cancel {
                let r = self.cancel_active_setting_edit(key);
                Ok(if r != 0 { self.changed(r, true) } else { UiChange::default() })
            } else {
                self.step_setting_edit(key, true, None)
            },
            Owner::Effect => self.end_effect_edit(cancel),
            Owner::BrushCurve => if cancel {
                self.controls.active_brush_curve = None;
                Ok(if self.cancel_active_live_curve() { self.changed(regions::BRUSH, true) } else { UiChange::default() })
            } else {
                let saved = self.controls.active_brush_curve.take();
                let key = saved.as_ref().and_then(|e| match e.target { CurveEditorTarget::BrushInput { key } => Some(key), _ => None })
                    .or_else(|| self.brush_settings.as_ref().and_then(|s| s.curve_drag.as_ref()).map(|d| d.key));
                match key.map(|k| self.finish_brush_curve_drag(k)).transpose() {
                    Ok(Some(true)) => Ok(self.changed(regions::BRUSH | regions::COMMANDS, true)),
                    Ok(_) => Ok(UiChange::default()),
                    Err(err) => { self.controls.active_brush_curve = saved; Err(err) }
                }
            },
            Owner::Color => Ok(self.end_color_contact_held(cancel)?.unwrap_or_default()),
            Owner::Proof => Ok(self.end_sdr_contact_held(cancel)?.unwrap_or_default()),
            Owner::Pressure => Ok(self.end_pressure_calibration_contact(cancel).unwrap_or_default()),
            Owner::Tilt => Ok(self.end_tilt_calibration_contact(cancel).unwrap_or_default()),
        }
    }

    fn end_contact_by_id(&mut self, id: ContactId, cancel: bool) -> GateResult<UiChange> {
        let Some(held) = self.held_edits().into_iter().find(|e| e.id == Some(id)) else { return Ok(UiChange::default()); };
        let result = self.end_held(held.owner, cancel);
        if cancel { self.controls.last_tap = None; }
        self.note_admitted_control();
        Self::mark_admitted(result)
    }

    fn end_effect_edit(&mut self, cancel: bool) -> GateResult<UiChange> {
        let edit = self.controls.active_effect.take();
        if matches!(edit.as_ref().map(|e| &e.kind), Some(EffectEditKind::ToolGradient))
            || (edit.is_none() && self.layer_interaction.gradient_before.is_some())
        {
            if cancel {
                return Ok(if self.cancel_tool_gradient_contact() { self.changed(regions::DOCUMENT | regions::BRUSH | regions::SETTINGS_BAR, true) } else { UiChange::default() });
            }
            if self.layer_interaction.gradient_before.is_none() { return Ok(UiChange::default()); }
            self.finish_tool_gradient_contact(None)?;
            self.refresh_document(); self.refresh_commands();
            return Ok(self.changed(regions::DOCUMENT | regions::BRUSH | regions::SETTINGS_BAR, true));
        }
        let (layer_opacity, open) = match &edit {
            Some(e) => {
                if let EffectEditKind::EffectCurve { layer, .. } = e.kind { self.property_editor_mut_for(layer).end_contact(); }
                (matches!(e.kind, EffectEditKind::EffectProperty { layer_opacity: true, .. }), self.effect_contact_still_open(&e.kind))
            }
            None => (self.effect_gesture.as_ref().is_some_and(effects::EffectGesture::is_layer_opacity), self.effect_gesture.is_some() || self.selection_masks.quick_property_gesture.is_some()),
        };
        if !open { return Ok(UiChange::default()); }
        let base = if layer_opacity { regions::DOCUMENT } else { regions::SETTINGS_BAR | regions::DOCUMENT };
        if cancel {
            return Ok(if self.cancel_effect_gesture()? { self.changed(base, true) } else { UiChange::default() });
        }
        if self.selection_masks.quick_property_gesture.is_some() { self.finish_quick_property_gesture(None)?; }
        else { self.finish_effect_gesture(None)?; }
        self.refresh_document(); self.refresh_commands();
        Ok(self.changed(base | regions::COMMANDS, true))
    }

    pub(crate) fn holds_tool(&self, e: &HeldEdit) -> bool {
        match e.owner {
            Owner::Setting(key) => self.controls.setting(key).is_some_and(|s| {
                matches!(s.kind, SettingEditKind::Liquify | SettingEditKind::VectorWidth { .. })
                    || (matches!(s.kind, SettingEditKind::Setting { .. }) && !self.is_preference_setting(&s.setting_id))
            }),
            Owner::Effect => self.controls.active_effect.as_ref().is_some_and(|ef| matches!(ef.kind, EffectEditKind::ToolGradient))
                || (self.controls.active_effect.is_none() && self.layer_interaction.gradient_before.is_some())
                || self.effect_gesture.as_ref().is_some_and(effects::EffectGesture::is_text),
            Owner::Ring(_) | Owner::Wheel | Owner::Color => e.places.overlaps(EditPlaces::DRAWING),
            _ => false,
        }
    }
    pub(crate) fn setting_of(&self, e: &HeldEdit) -> Option<&ActiveSettingEdit> {
        match e.owner {
            Owner::Setting(k) | Owner::Ring(k) => self.controls.setting(k),
            _ => None,
        }
    }
    pub(crate) fn holds_brush(&self, e: &HeldEdit) -> bool { e.places.overlaps(EditPlaces::BRUSH.union(EditPlaces::BRUSH_CURVE)) }
    pub(crate) fn holds_brush_or_tool(&self, e: &HeldEdit) -> bool { self.holds_brush(e) || self.holds_tool(e) }
    pub(crate) fn holds_step_slider(&self, e: &HeldEdit) -> bool { matches!(e.owner, Owner::Setting(_)) && self.setting_of(e).is_some_and(|s| self.is_step_setting(&s.setting_id)) }
    pub(crate) fn holds_brush_editor(&self, e: &HeldEdit) -> bool { e.surface == Some(ControlSurface::BrushSettings) || e.owner == Owner::BrushCurve }
    pub(crate) fn holds_brush_preview(&self, e: &HeldEdit) -> bool { self.setting_of(e).is_some_and(|s| matches!(s.kind, SettingEditKind::Brush(_))) }
    pub(crate) fn holds_liquify_amount(&self, e: &HeldEdit) -> bool { self.setting_of(e).is_some_and(|s| matches!(s.kind, SettingEditKind::Liquify)) }
    pub(crate) fn holds_document_dial(&self, e: &HeldEdit) -> bool {
        matches!(e.owner, Owner::Proof)
            || (e.owner == Owner::Effect
                && self.effect_gesture.as_ref().is_some_and(effects::EffectGesture::is_installed_effect_number))
    }
    pub(crate) fn holds_brush_preset(&self, e: &HeldEdit, preset: u32) -> bool {
        self.setting_of(e).is_some_and(|s| matches!(&s.kind, SettingEditKind::Brush(b) if b.preset == preset) || matches!(s.kind, SettingEditKind::LiveBrush { preset: p, .. } if p == preset))
            || (e.owner == Owner::BrushCurve && self.brush_settings.as_ref().and_then(|s| s.curve_drag.as_ref()).is_some_and(|d| d.preset == preset))
    }
    pub(crate) fn holds_live_brush(&self, e: &HeldEdit) -> bool {
        e.owner == Owner::BrushCurve || self.setting_of(e).is_some_and(|s| matches!(s.kind, SettingEditKind::LiveBrush { .. }))
    }
    pub(crate) fn holds_filter_trial(&self, e: &HeldEdit, serial: u64) -> bool {
        e.owner == Owner::Effect && (self.controls.active_effect.as_ref().is_some_and(|ef| matches!(
            ef.kind, EffectEditKind::EffectProperty { trial_serial: Some(s), .. } | EffectEditKind::EffectCurve { trial_serial: Some(s), .. } if s == serial
        )) || self.effect_gesture.as_ref().is_some_and(|g| g.trial_serial() == Some(serial)))
    }
    pub(crate) fn holds_setting(&self, e: &HeldEdit, id: &str) -> bool { matches!(e.owner, Owner::Setting(k) if self.controls.setting(k).is_some_and(|a| a.setting_id == id)) }

    pub(crate) fn ordinary_history_places(&self, redo: bool) -> Option<EditPlaces> {
        let special = self.text_history_ready(redo).is_some()
            || (!redo && (self.text_edits.has_pending_commit() || self.typing.to_paths.is_some()
                || self.rulers.matching.is_some() || self.vector_paths.drafting()
                || self.rulers.preview.is_some() || self.edge_apply_pending()))
            || self.local_transform_history(redo).is_some()
            || self.operation.active() || self.applying_mode() || self.trying() || self.brush_op_pending_here();
        if special { return None; }
        Some(if self.library_step(redo).is_some() { EditPlaces::BRUSH.union(EditPlaces::BRUSH_CURVE) } else { EditPlaces::DRAWING })
    }

    pub(crate) fn occupied_brush_presets(&self) -> Vec<u32> {
        let mut out = Vec::new();
        let mut add = |id: u32| if !out.contains(&id) { out.push(id); };
        for edit in &self.controls.active_settings {
            match &edit.kind {
                SettingEditKind::Brush(b) => add(b.preset),
                SettingEditKind::LiveBrush { preset, .. } => add(*preset),
                _ => {}
            }
        }
        if let Some(d) = self.brush_settings.as_ref().and_then(|s| s.curve_drag.as_ref()) { add(d.preset); }
        if let Some(e) = &self.controls.active_brush_curve { add(e.preset); }
        let route_preset = |id: &str| match self.setting_route(id) {
            crate::session::SettingRoute::FigurePen(p) => Some(p),
            crate::session::SettingRoute::Brush => Some(self.state.brush.preset),
            _ => None,
        };
        for (action, _, _) in self.open_queued_downs() {
            let inner = match action { UiAction::Control { input: ControlInput::Down { action, .. } } => action.as_ref(), other => other };
            let preset = match inner.unscoped() {
                UiAction::ToolSettingContact { id, .. } => route_preset(id),
                UiAction::Bubble { action: BubbleAction::Ring { id, position, .. } } => self.bubble_ring_setting(*id, *position).and_then(route_preset),
                UiAction::CurveEditor { target: CurveEditorTarget::BrushInput { .. }, .. } => Some(self.state.brush.preset),
                _ => None,
            };
            if let Some(id) = preset { add(id); }
        }
        out
    }
    pub(crate) fn preset_occupied(&self, id: u32) -> bool { self.occupied_brush_presets().contains(&id) }

    pub(crate) fn release_pressed_offers_if_idle(&mut self) {
        if !self.has_deferred_edits() && self.controls.resuming_down.is_none() && self.brush_queue_idle() { self.controls.pressed.clear(); }
    }

    pub(crate) fn action_writes_brush(&self, action: &UiAction) -> bool {
        let is_brush = |id: &str| matches!(self.setting_route(id), crate::session::SettingRoute::Brush | crate::session::SettingRoute::FigurePen(_));
        match action.unscoped() {
            UiAction::SetToolSetting { id, .. } | UiAction::ResetToolSetting { id } => is_brush(id),
            UiAction::StepToolSetting { id, .. } => is_brush(self.step_tool_setting_target(id).or_else(|| (id != "strength").then(|| self.bound_setting(id)).flatten()).map_or(id.as_str(), |f| f.id)),
            UiAction::SetBrushSize { .. } => is_brush(self.size_setting()),
            UiAction::SetBrushOpacity { .. } => !self.selection_brush_active(),
            UiAction::SetBrushStrength { .. } => ToolbarNumericBinding::BrushStrength.field(&self.state).is_none_or(|f| is_brush(f.id)),
            UiAction::Bubble { action: BubbleAction::ResetRing { id, position } } => self.bubble_ring_setting(*id, *position).is_some_and(is_brush),
            UiAction::Bubble { action: BubbleAction::Tap { .. } | BubbleAction::Choose { .. } }
            | UiAction::SelectBrush { .. } | UiAction::SelectEraserBrush { .. } | UiAction::SelectToolGroup { .. }
            | UiAction::SelectBrushSet { .. } | UiAction::SelectLibrarySet { .. } | UiAction::CycleTool { .. } | UiAction::BrushLibrary { .. } => true,
            _ => self.edit_action(action).places.overlaps(EditPlaces::BRUSH.union(EditPlaces::BRUSH_CURVE)),
        }
    }

    pub fn waiting_on_brush_write(&self, include_checking: bool) -> bool {
        let waiting = match self.workspace_access {
            crate::WorkspaceAccess::Writable => self.has_pending_brush_op(),
            crate::WorkspaceAccess::Checking if include_checking => self.has_queued_brush_input(),
            _ => false,
        };
        waiting && self.held_edits().iter().any(|e| self.held_writer_needs_gate(e))
    }

    fn held_writer_needs_gate(&self, held: &HeldEdit) -> bool {
        match held.owner {
            Owner::Setting(_) | Owner::Ring(_) => self.setting_of(held).is_some_and(|s| match &s.kind {
                SettingEditKind::Brush(b) => !b.writes.is_empty(),
                SettingEditKind::LiveBrush { before_value, requested_value, .. } => session_edit_last_stroke::changes_preset(*before_value, *requested_value),
                _ => false,
            }),
            Owner::BrushCurve => self.brush_settings.as_ref().and_then(|s| s.curve_drag.as_ref()).is_some_and(|d| {
                d.preset == self.state.brush.preset && self.tools.curve_points(d.preset, d.key).ok().is_some_and(|stored| {
                    crate::brush_settings::same_curve_points(&stored, &d.baseline) && !crate::brush_settings::same_curve_points(&d.live_points, &d.baseline)
                })
            }),
            _ => false,
        }
    }

    fn held_finish_action(&self, held: &HeldEdit) -> Option<UiAction> {
        if let Some(id) = held.id { return Some(ControlInput::lost(id)); }
        match held.owner {
            Owner::Ring(k) => self.controls.setting(k).and_then(|s| s.ring.as_ref().map(|r| {
                UiAction::Bubble { action: BubbleAction::Ring { id: r.bubble, phase: ContactPhase::Up, position: r.at, contact: None } }
            })),
            Owner::Setting(k) => self.controls.setting(k).map(|s| UiAction::ToolSettingContact { id: s.setting_id.clone(), phase: ContactPhase::Up, value: None, gesture_id: 0 }),
            Owner::BrushCurve => self.brush_settings.as_ref().and_then(|s| s.curve_drag.as_ref().map(|d| {
                let point = d.index.and_then(|i| {
                    let live = *d.live_points.get(i)?;
                    let o = d.baseline.get(i).copied().filter(|_| d.baseline.len() == d.live_points.len())
                        .unwrap_or([(d.press[0] / d.extent[0]).clamp(0., 1.), (1. - d.press[1] / d.extent[1]).clamp(0., 1.)]);
                    Some([d.press[0] + (live[0] - o[0]) * d.extent[0], d.press[1] - (live[1] - o[1]) * d.extent[1]])
                }).unwrap_or(d.press);
                UiAction::CurveEditor { target: CurveEditorTarget::BrushInput { key: d.key }, action: CurveEditorAction::Contact { epoch: s.curve_epoch, phase: ContactPhase::Up, point, extent: d.extent, pick_radius: None, contact: None } }
            })),
            _ => None,
        }
    }

    fn finish_one_held(&mut self, held: &HeldEdit, cancel: bool) -> GateResult<UiChange> {
        let mut ch = self.end_held(held.owner, cancel)?;
        if ch.regions == 0 { ch = self.changed(regions::BRUSH, false); }
        if cancel { self.controls.last_tap = None; }
        Ok(ch)
    }

    pub(crate) fn retire_controls(&mut self, end: RetireEnd, pick: impl Fn(&Self, &HeldEdit) -> bool) -> GateResult<UiChange> {
        let cancel = end == RetireEnd::Cancel;
        let owners: Vec<HeldEdit> = self.held_edits().into_iter().filter(|e| pick(self, e)).collect();
        let queue = !cancel && !self.workspace_read_only() && self.has_pending_brush_op() && self.has_active_brush_dispatch();
        let (mut out, mut deferred, mut sealed_public) = (UiChange::default(), false, false);
        for held in owners {
            if queue && self.held_writer_needs_gate(&held) {
                if let Some(action) = self.held_finish_action(&held) && !Self::action_contact_key(&action).is_some_and(|(k, _)| self.contact_key_ended(&k)) {
                    self.queue_brush_input_if_pending(crate::brush_library::QueuedBrushInput::Action(action));
                    sealed_public |= held.id.is_some();
                }
                deferred = true;
            } else {
                out = out.merged(self.finish_one_held(&held, cancel)?);
            }
        }
        if deferred {
            if sealed_public && out.regions == 0 { out = self.changed(regions::BRUSH, false); }
            if out.regions != 0 || out.canvas_wake { self.defer_publication(out); }
            return self.check_session_gate().map(|()| UiChange::default());
        }
        Ok(out)
    }

    pub(crate) fn finish_for_validated_choice(&mut self, action: &UiAction) -> GateResult<()> {
        if self.held_edits().iter().all(|e| !self.holds_brush_or_tool(e)) { return Ok(()); }
        let valid_brush = |id: u32, erasing: bool| {
            let r = if self.tools.exists(id) { id } else { self.state.library_faces.fallback_brush(id).unwrap_or(id) };
            self.tools.exists(r) && (!(erasing || self.tools.is_native_eraser(r)) || self.tools.can_erase(r))
        };
        let valid_tool = |t: &LayerCanvasTool| match t {
            LayerCanvasTool::Crop => !self.cropping() && self.canvas_geometry_refusal().is_none(),
            LayerCanvasTool::Transform => !self.operation.active() && self.transform_refusal().is_none(),
            _ => true,
        };
        let valid = match action.unscoped() {
            UiAction::SelectBrush { id } => valid_brush(*id, false),
            UiAction::SelectEraserBrush { id } => valid_brush(*id, true),
            UiAction::Invoke { command } => self.command_disabled_reason(*command).is_none() && match *command {
                CommandId::Crop => valid_tool(&LayerCanvasTool::Crop),
                CommandId::ScaleRotate => valid_tool(&LayerCanvasTool::Transform),
                CommandId::RefineEdge => self.refine_refusal().is_none(),
                cmd => CommandId::TOOLS.contains(&cmd),
            },
            UiAction::Layer { action: LayerAction::Tool { tool } } => valid_tool(tool),
            UiAction::SelectToolGroup { .. } | UiAction::SelectBrushSet { .. } | UiAction::SelectLibrarySet { .. } | UiAction::CycleTool { .. } => true,
            UiAction::PreviousTool => self.previous_tool_restore().is_some(),
            _ => false,
        };
        if valid { self.retire_for_choice()?; }
        Ok(())
    }

    pub(crate) fn defer_retire_controls(&mut self, end: RetireEnd, pick: impl Fn(&Self, &HeldEdit) -> bool) -> GateResult<()> {
        let ch = self.retire_controls(end, pick)?;
        if ch.regions != 0 || ch.canvas_wake { self.defer_publication(ch); }
        Ok(())
    }
    pub(crate) fn retire_controls_str(&mut self, end: RetireEnd, pick: impl Fn(&Self, &HeldEdit) -> bool) -> Result<UiChange, String> {
        match self.retire_controls(end, pick) { Ok(c) => Ok(c), Err(GateError::Failed(e)) => Err(e), Err(GateError::Deferred) => Ok(UiChange::default()) }
    }
    pub(crate) fn defer_retire_controls_str(&mut self, end: RetireEnd, pick: impl Fn(&Self, &HeldEdit) -> bool) -> Result<(), String> {
        match self.defer_retire_controls(end, pick) { Err(GateError::Failed(e)) => Err(e), _ => Ok(()) }
    }
    pub(crate) fn retire_for_choice(&mut self) -> GateResult<()> {
        self.defer_retire_controls(RetireEnd::Finish, Self::holds_brush_or_tool)
    }
    pub(crate) fn retire_for_choice_str(&mut self) -> Result<(), String> {
        match self.retire_for_choice() { Err(GateError::Failed(e)) => Err(e), _ => Ok(()) }
    }
    pub(crate) fn try_retire_controls(&mut self, end: RetireEnd, pick: impl Fn(&Self, &HeldEdit) -> bool) { let _ = self.defer_retire_controls(end, pick); }
    pub fn retire_controls_teardown(&mut self) {
        let r = self.poll_deferred_edits(false);
        if r != 0 { self.defer_publication(UiChange { regions: r, ..Default::default() }); }
        self.try_retire_controls(RetireEnd::Finish, |_, _| true);
    }

    #[cfg(test)]
    pub(crate) fn test_controls(&mut self) -> ControlOffers {
        let change = UiChange { revision: self.state.revision, regions: regions::ALL, ..Default::default() };
        UiSnapshot::from_state(&self.state, change, 0).publish_session(self, change, 0).controls
    }
    #[cfg(test)]
    pub(crate) fn test_contact_id(serial: u64) -> ContactId { ContactId::new(1, NonZeroU64::new(serial.max(1)).unwrap()) }
    #[cfg(test)]
    pub(crate) fn test_wrap_control(&mut self, surface: ControlSurface, action: UiAction) -> Option<UiAction> {
        self.test_controls().wrap_action(surface, action)
    }
}

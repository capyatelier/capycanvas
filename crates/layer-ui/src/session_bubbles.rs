use super::*;
use crate::bubbles::{Desk, Shape, bead_scroll_limit, bead_travel};
use layer_core::BrushSnapshot;

const EDGE_DISMISS_DISTANCE: f32 = 8.;
const RING_ZERO_STREAM: u64 = u64::MAX - 257;

#[derive(Clone, Copy, Debug)]
struct BubbleDrag {
    id: u32,
    offset: [f32; 2],
    source: Option<Bounds>,
    pulled: bool,
    position: [f32; 2],
    viewport: [f32; 2],
}

#[derive(Clone, Copy, Debug)]
struct BeadContact {
    id: u32,
    strip: Option<BeadStrip>,
    start: [f32; 2],
    last: [f32; 2],
    moved: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Chooser {
    id: u32,
    medium: Option<crate::brush_library::SetKey>,
    page: usize,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ChooserAction {
    Variant(ToolVariant),
    Page(usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ColorBubbleGeometry {
    layout: ColorBubbleLayout,
    options: BubbleOptions,
    pair: PairBeads,
    front: Bead,
    counts: [usize; 2],
    scroll: [f32; 2],
}

#[derive(Debug)]
struct ColorBubbleParts {
    beads: Vec<BeadPlacement>,
    hints: Vec<([f32; 2], f32)>,
    collisions: Vec<Shape>,
}
type BoundsKey = (u64, [f32; 2], bool);

#[derive(Debug, Default)]
pub(crate) struct Bubbles {
    desk: Desk,
    bounds: Option<(BoundsKey, Bounds)>,
    drag: Option<BubbleDrag>,
    pending_drag: Option<BubbleGrab>,
    drag_desk: Option<Desk>,
    halo: Option<(u32, u32)>,
    wheel: Option<WheelContact>,
    wheel_seq: u64,
    beads: Option<BeadContact>,
    scroll: Vec<(u32, [f32; 2])>,
    pill: Option<u32>,
    chooser: Option<Chooser>,
    chooser_press: Option<Chooser>,
    card: Option<u32>,
    card_metrics: Option<(u32, bool, PanelScrollMeasurement, f32)>,
    properties: bool,
    stroke: bool,
    dirty: bool,
    color_geometry: std::cell::RefCell<Option<(ColorBubbleGeometry, ColorBubbleParts)>>,
}

impl Bubbles {
    pub(crate) fn wheel_contact_id(&self) -> Option<ContactId> { self.wheel.and_then(|w| w.scope.contact()) }
    pub(crate) fn clear_wheel_scope(&mut self, scope: ColorContactScope) { if self.wheel.is_some_and(|w| w.scope == scope) { self.wheel = None; } }
    fn next_wheel_seq(&mut self) -> u64 { self.wheel_seq = self.wheel_seq.wrapping_add(1).max(1); self.wheel_seq }
    pub(super) fn moving(&self)->bool {self.drag.is_some()||self.pending_drag.is_some()}
    pub(super) fn chrome_in_motion(&self)->bool {self.moving()||self.desk.moving()||self.wheel.is_some()}
    pub(crate) fn open_chooser(&self) -> Option<u32> { self.chooser.map(|c| c.id) }
    pub(crate) fn open_pill(&self) -> Option<u32> { self.pill }
    pub(crate) fn open_card(&self) -> Option<u32> { self.card }
    pub(crate) fn close_surface_part(&mut self, bubble: u32, part: crate::BubbleSurfacePart) -> bool {
        match part {
            crate::BubbleSurfacePart::Chooser => {
                if self.chooser.is_some_and(|c| c.id == bubble) {
                    self.chooser = None;
                    return true;
                }
            }
            crate::BubbleSurfacePart::Pill => {
                if self.pill == Some(bubble) {
                    self.pill = None;
                    return true;
                }
            }
            crate::BubbleSurfacePart::Card => {
                if self.card == Some(bubble) {
                    self.card = None;
                    self.properties = false;
                    return true;
                }
            }
        }
        false
    }
}

#[derive(Clone, Copy, Debug)]
struct WheelContact {
    id: u32,
    scope: ColorContactScope,
    part: Option<ColorWheelPart>,
    intensity: Option<f32>,
}

fn control_face(state: &UiState, control: ToolbarControl) -> (String, &'static str, bool, bool) {
    if let Some((choice, enabled, _, _)) = state.resolve_group(control, state.workspace.layout.fixed_settings()) {
        return (choice.label, choice.icon, choice.selected, enabled);
    }
    let (choice, _) = customization::tile_copy(state, control);
    let (enabled, selected) = tool_state(state, control);
    (choice.label, tool_icon(state, control), selected, enabled)
}

fn near(bounds: Bounds, point: [f32; 2], distance: f32) -> bool {
    let dx = (bounds.x - point[0]).max(point[0] - bounds.x - bounds.width).max(0.);
    let dy = (bounds.y - point[1]).max(point[1] - bounds.y - bounds.height).max(0.);
    dx.hypot(dy) <= distance
}

fn inset(bounds: Bounds, by: f32) -> Bounds {
    Bounds { x: bounds.x + by, y: bounds.y + by, width: (bounds.width - by * 2.).max(1.), height: (bounds.height - by * 2.).max(1.) }
}

impl<R: CanvasRenderer> UiSession<R> {
    pub fn bubbles(&self) -> Vec<BubbleView> {
        if self.phone_layout().is_some() { return Vec::new(); }
        self.state.workspace.layout.bubbles.bubbles.iter().map(|bubble| self.bubble_view(bubble)).collect()
    }

    pub fn bubble_presentations(&self) -> Vec<BubblePresentation> {
        let colors = self.state.display_colors();
        let map = |color| colors.mapped_swatch(color, self.effective_sdr_rendition());
        self.bubbles().into_iter().map(|view| BubblePresentation {
            color: view.color.and_then(|layout| self.bubble_color_presentation(view.id, layout, colors)),
            wheel: view.color.map(|_| colors.clone()),
            hold: self.bubble_state.wheel.filter(|wheel| wheel.id == view.id && wheel.scope.matches(self.color_edit_context()))
                .and_then(|wheel| self.color_hold(Some(wheel.scope))),
            reach: view.reach(),
            readout: view.readout_center(),
            pill: view.palette_bounds(),
            history: [history_center(0), history_center(1)],
            dots: view.dot_centers(),
            bead_colors: view.beads.iter().map(|bead| bead.color.map(map)).collect(),
            stamp_color: view.stamp.map(|stamp| map(stamp.color)),
            rings: view.rings.iter().map(|ring| BubbleRingGeometry {
                start: ring.arc.point(0.), end: ring.arc.point(1.),
                thumb: ring.arc.point(ring.fill), icon: ring.arc.icon_point(),
            }).collect(),
            view,
        }).collect()
    }

    pub fn bubble_intensity_range(&self, id: u32, colors: &ColorState) -> [f32; 2] {
        let stops = self.bubble_state.wheel
            .filter(|wheel| wheel.id == id && wheel.part.is_none() && wheel.scope.matches(self.color_edit_context()))
            .and_then(|wheel| wheel.intensity).unwrap_or_else(|| colors.hdr_intensity());
        HdrIntensityArc::range(stops, colors.hdr_depth())
    }

    fn bubble_color_presentation(&self, id: u32, layout: ColorBubbleLayout, colors: &ColorState) -> Option<BubbleColorPresentation> {
        layout.intensity.map(|geometry| {
            let stops = colors.hdr_intensity();
            let range = self.bubble_intensity_range(id, colors);
            let end = geometry.point(1.);
            let mut marker = colors.mapped_swatch(colors.definition(), self.effective_sdr_rendition());
            marker[3] = 1.;
            BubbleColorPresentation {
                bounds: layout.bounds(), outline: layout.outline(0.),
                glass: [layout.diameter * 0.5, geometry.radius, geometry.width * 0.5 + layout.margin(), end[1].atan2(end[0])],
                intensity: BubbleIntensityPresentation {
                    geometry, path: (0..=64).map(|i| geometry.point(i as f32 / 64.)).collect(),
                    point: geometry.point((stops - range[0]) / (range[1] - range[0])), zero: geometry.zero_tick(range), range, stops,
                    ramp: colors.intensity_ramp(self.effective_sdr_rendition(), range), marker,
                    label: self.localization().text(MessageId::NATIVE_COLOR_INTENSITY).to_string(),
                    text: format!("{stops:+.2} EV"), enabled: colors.slot != ColorSlot::Transparent,
                },
            }
        })
    }

    pub fn bubble_color_previews(&self, colors: &ColorState) -> Vec<(u32, BubbleColorPresentation)> {
        let picker = &self.state.color_picker;
        if picker.preview.is_none() || picker.editor || picker.calibrating { return Vec::new(); }
        self.state.workspace.layout.bubbles.bubbles.iter().filter(|bubble| bubble.source.kind() == BubbleKind::Color)
            .filter_map(|bubble| self.bubble_color_presentation(bubble.id, self.color_bubble(bubble), colors).map(|color| (bubble.id, color))).collect()
    }

    pub fn bubble_placements(&mut self) -> Vec<BubblePlacement> {
        self.sync_bubbles();
        self.bubble_state.desk.placements()
    }

    pub fn bubbles_moving(&self) -> bool {
        self.bubble_state.desk.moving()
    }

    pub fn step_bubbles(&mut self, now_ns: u64) -> bool {
        self.sync_bubbles();
        self.bubble_state.desk.advance(now_ns)
    }

    pub fn reduce_bubble_motion(&mut self, reduce: bool) {
        self.bubble_state.desk.still(reduce);
    }

    pub fn bubble_fade(&self) -> (bool, Vec<u32>) {
        (self.bubble_state.stroke, self.bubble_state.desk.faded().to_vec())
    }

    pub(crate) fn reset_bubbles(&mut self) -> Result<UiChange, String> {
        let change = match self.retire_controls(control_offers::RetireEnd::Finish, |_, e| matches!(e.owner, control_offers::Owner::Ring(_) | control_offers::Owner::Wheel)) {
            Ok(c) => c,
            Err(GateError::Failed(e)) => return Err(e),
            Err(GateError::Deferred) => UiChange::default(),
        };
        self.bubble_state = Bubbles { stroke: self.bubble_state.stroke, ..Bubbles::default() };
        Ok(change)
    }

    pub(super) fn cancel_bubble_wheel(&mut self) -> Result<Option<UiChange>, String> {
        self.bubble_state.wheel.map(|wheel| self.finish_bubble_wheel(wheel.scope, ContactPhase::Cancel)).transpose()
    }

    pub(super) fn finish_bubble_ring(&mut self, key: ContactId, cancel: bool, sample: Option<f32>) -> GateResult<UiChange> {
        let mut change = if cancel {
            let r = self.cancel_active_setting_edit(key);
            if r != 0 { self.changed(r, true) } else { UiChange::default() }
        } else {
            self.step_setting_edit(key, true, sample)?
        };
        change.regions |= regions::BUBBLES;
        Ok(change)
    }

    fn finish_bubble_wheel(&mut self, scope: ColorContactScope, phase: ContactPhase) -> Result<UiChange, String> {
        let mut change = match self.scoped_color_contact(scope, phase, None, |_, _| unreachable!()) {
            Ok(change) => change,
            Err(GateError::Failed(err)) => return Err(err),
            Err(GateError::Deferred) => UiChange::default(),
        };
        self.bubble_state.clear_wheel_scope(scope);
        change.regions |= regions::BUBBLES;
        Ok(change)
    }

    pub(super) fn end_bubble_wheel(&mut self, cancel: bool) -> Result<Option<UiChange>, String> {
        let Some(wheel) = self.bubble_state.wheel else { return Ok(None); };
        let mut change = self.finish_bubble_wheel(wheel.scope, if cancel { ContactPhase::Cancel } else { ContactPhase::Up })?;
        change.regions |= regions::BRUSH;
        Ok(Some(change))
    }

    pub fn bubble_grab(&self, grab: BubbleGrab, held: bool) -> Option<BubbleGrab> {
        let anchor = match grab {
            BubbleGrab::Header { id } => DrawerAnchor::Header { id },
            BubbleGrab::Tile { panel, tile } => DrawerAnchor::Tile { panel, tile },
            BubbleGrab::Variant { variant } => return BubbleSource::for_variant(variant).map(|_| grab),
            BubbleGrab::Bubble { id } | BubbleGrab::Rim { id } => return self.state.workspace.layout.bubbles.get(id).map(|_| grab),
        };
        self.state.workspace.layout.anchor_control(anchor)
            .filter(|control| if held { BubbleSource::for_control(*control).is_some() } else { BubbleSource::tears_without_hold(*control) })
            .map(|_| grab)
    }

    pub fn can_take_bubble(&mut self, grab: BubbleGrab, position: [f32; 2], viewport: [f32; 2]) -> bool {
        self.can_take_bubble_over(grab, position, viewport, DropSurface::Canvas)
    }

    pub(crate) fn can_take_bubble_over(&mut self, grab: BubbleGrab, position: [f32; 2], viewport: [f32; 2], drop_under: DropSurface) -> bool {
        if self.phone_layout().is_some() { return false; }
        valid_viewport(viewport).is_ok() && position.into_iter().all(f32::is_finite)
            && self.bubble_canvas(viewport).contains(position[0], position[1])
            && self.grab_source(grab, viewport).is_ok_and(|(_, bounds)| !self.bubble_homing(position, bounds, drop_under))
    }

    fn bubble_viewport(&self) -> [f32; 2] {
        self.logical_viewport.unwrap_or([1200., 900.])
    }

    fn narrow(&self) -> bool {
        self.bubble_viewport()[0] < 600.
    }

    pub fn bubble_card_metrics(&self) -> Option<(u32, bool, PanelScrollMeasurement, f32)> {
        self.bubble_state.card_metrics.filter(|(id, full, ..)| self.bubble_state.card == Some(*id)
            && self.state.workspace.layout.bubbles.get(*id).is_some_and(|bubble| bubble.options.full == *full))
    }

    fn card_size(&self) -> [f32; 2] {
        let viewport = self.bubble_viewport();
        let rows = self.state.layer_tools.presented_rows(&self.state.layers);
        let measured = self.bubble_card_metrics().map(|(_, _, measurement, properties_height)|
            LayerDrawerSizing::pages(measurement, rows, viewport[1], properties_height));
        layers_card(viewport, rows, measured, self.bubble_state.properties)
    }

    fn hdr_color_bubbles(&self) -> bool {
        self.selection_masks.target().is_none()
            && self.engine.document().composition().color.depth.is_float()
    }

    fn color_bubble(&self, bubble: &ToolBubble) -> ColorBubbleLayout {
        ColorBubbleLayout::new(bubble.diameter(self.narrow(), self.state.workspace.layout.bubbles.show_sliders), self.hdr_color_bubbles())
    }

    fn pair_beads(&self) -> PairBeads {
        PairBeads::for_window(self.bubble_viewport()[0])
    }

    fn bubble_bounds(&mut self) -> Bounds {
        let viewport = self.bubble_viewport();
        let key = (self.workspace_model_revision, viewport, self.interaction.hidden);
        if let Some((cached, bounds)) = self.bubble_state.bounds
            && cached == key
        {
            return bounds;
        }
        let area = self.bubble_canvas(viewport);
        let bounds = inset(area, BUBBLE_EDGE_INSET);
        self.bubble_state.bounds = Some((key, bounds));
        bounds
    }

    fn bubble_canvas(&mut self, viewport: [f32; 2]) -> Bounds {
        if self.interaction.hidden { self.state.workspace.layout.free_area(viewport) } else { self.layout(viewport).work_area }
    }

    fn sync_bubbles(&mut self) {
        let bounds = self.bubble_bounds();
        let viewport = self.bubble_viewport();
        let narrow = self.narrow();
        let pair = self.pair_beads();
        let hdr = self.hdr_color_bubbles();
        let show_sliders = self.state.workspace.layout.bubbles.show_sliders;
        if self.controls.active_settings.iter().any(|e| e.ring.as_ref().is_some_and(|r| !show_sliders || self.state.workspace.layout.bubbles.get(r.bubble).is_none())) {
            self.try_retire_controls(control_offers::RetireEnd::Finish, |s, e| {
                matches!(e.owner, control_offers::Owner::Ring(_))
                    && s.setting_of(e).and_then(|a| a.ring.as_ref()).is_some_and(|r| !s.state.workspace.layout.bubbles.show_sliders || s.state.workspace.layout.bubbles.get(r.bubble).is_none())
            });
        }
        if self.bubble_state.wheel.is_some_and(|w| self.state.workspace.layout.bubbles.get(w.id).is_none()) {
            self.try_retire_controls(control_offers::RetireEnd::Finish, |_, e| e.owner == control_offers::Owner::Wheel);
        }
        let layout = &self.state.workspace.layout.bubbles;
        let state = &mut self.bubble_state;
        for open in [&mut state.pill, &mut state.card] {
            if open.is_some_and(|id| layout.get(id).is_none()) {
                *open = None;
            }
        }
        if state.halo.is_some_and(|(id, _)| !layout.show_sliders || layout.get(id).is_none()) {
            state.halo = None;
        }
        if state.chooser.is_some_and(|c| layout.get(c.id).is_none()) {
            state.chooser = None;
        }
        state.scroll.retain(|(id, _)| layout.get(*id).is_some());
        let items: Vec<_> = layout.bubbles.iter().map(|b| (b.id, b.center(viewport), if hdr && b.source.kind() == BubbleKind::Color { Shape::circle(b.diameter(narrow, layout.show_sliders) * 0.5) } else { b.shape(narrow, pair, layout.show_sliders) })).collect();
        if !state.desk.matches(&items, bounds) {
            state.desk.sync(&items, bounds);
        }
        let grown = self.bubble_growth();
        self.bubble_state.desk.grow(grown);
    }

    pub(super) fn commit_removed_color_bubble(&mut self) -> u32 {
        if self.bubble_state.wheel.is_some_and(|wheel| self.state.workspace.layout.bubbles.get(wheel.id).is_none()) {
            self.retire_controls(control_offers::RetireEnd::Finish, |_, e| e.owner == control_offers::Owner::Wheel).map_or(0, |c| c.regions)
        } else { 0 }
    }

    fn bubble_growth(&self) -> Vec<(u32, Vec<Shape>)> {
        let mut grown = Vec::new();
        if let Some(id) = self.halo() {
            grown.push((id, vec![Shape::circle(halo_disc(self.halo_settings().len()) * 0.5)]));
        }
        if let Some(id) = self.bubble_state.card.filter(|id| self.state.workspace.layout.bubbles.get(*id).is_some()) {
            grown.push((id, vec![Shape::rect(self.card_size())]));
        }
        for bubble in self.state.workspace.layout.bubbles.bubbles.iter().filter(|b| b.source.kind() == BubbleKind::Color) {
            let color = self.color_bubble(bubble);
            let pill = self.bubble_state.pill == Some(bubble.id) && bubble.options.palette;
            if color.intensity.is_none() && !pill { continue; }
            let mut parts = if color.intensity.is_some() {
                self.color_bubble_parts(bubble).collisions.clone()
            } else { vec![bubble.shape(self.narrow(), self.pair_beads(), self.state.workspace.layout.bubbles.show_sliders)] };
            if pill {
                let b = color.palette_bounds();
                parts.push(Shape::rect([b.width, b.height]).at([b.x + b.width * 0.5, b.y + b.height * 0.5]));
            }
            grown.push((bubble.id, parts));
        }
        if let Some(chooser) = self.bubble_state.chooser
            && let Some(bubble) = self.state.workspace.layout.bubbles.get(chooser.id)
        {
            let items = self.chooser_items(bubble, chooser).0.into_iter().flat_map(|item| {
                let part = if item.kind == ChooserKind::Brush { Shape::rect(BRUSH_PILL) } else { Shape::circle(CHOOSER_ITEM * 0.5) };
                let tag = (item.shown && item.kind != ChooserKind::Brush).then(|| {
                    Shape::rect([item.tag.width, item.tag.height]).at([item.tag.x + item.tag.width * 0.5, item.tag.y + item.tag.height * 0.5])
                });
                std::iter::once(part.at(item.center)).chain(tag)
            });
            grown.push((chooser.id, std::iter::once(Shape::circle(TOOL_BUBBLE * 0.5)).chain(items).collect()));
        }
        grown
    }

    fn bubble_view(&self, bubble: &ToolBubble) -> BubbleView {
        let state = &self.state;
        let kind = bubble.source.kind();
        let narrow = self.narrow();
        let buttons: Vec<_> = match kind {
            BubbleKind::History => HISTORY_COMMANDS
                .map(|command| {
                    let (label, icon, _, enabled) = control_face(state, ToolbarControl::Command { command });
                    BubbleButton { label, icon, enabled }
                })
                .into(),
            _ => Vec::new(),
        };
        let (label, icon, selected, enabled) = match bubble.source {
            _ if !buttons.is_empty() => {
                (buttons.iter().map(|b| b.label.as_str()).collect::<Vec<_>>().join(" · "), buttons[0].icon, false, true)
            }
            BubbleSource::Medium { group } => (
                group.localized_label(self.localization()).to_string(),
                group.icon(),
                state.layer_tools.tool == LayerCanvasTool::Paint
                    && state.library_faces.active_set.map_or_else(
                        || tools::group(state.brush.base) == group,
                        |set| set == crate::brush_library::SetKey::Builtin(group),
                    ),
                true,
            ),
            BubbleSource::Control { control } => control_face(state, control),
        };
        let halo = self.halo() == Some(bubble.id);
        let rings: Vec<_> = match kind {
            BubbleKind::Controls if state.workspace.layout.bubbles.show_sliders => halo_arcs(CONTROL_RINGS.len())
                .into_iter()
                .zip(if bubble.options.swap { CONTROL_RINGS } else { [CONTROL_RINGS[1], CONTROL_RINGS[0]] })
                .map(|(arc, binding)| match binding.field(state) {
                    Some(field) => self.ring_view(bubble.id, arc, &field, binding.numeric_in(&state.tool_settings)),
                    None => BubbleRing {
                        arc,
                        setting: binding.setting(),
                        label: self.localization().text(binding.label()),
                        icon: tool_setting_icon(binding.setting()),
                        fill: 0.,
                        text: String::new(),
                        active: false,
                        enabled: false,
                    },
                })
                .collect(),
            _ if halo => {
                let settings = self.halo_settings();
                halo_arcs(settings.len())
                    .into_iter()
                    .zip(settings)
                    .map(|(arc, setting)| self.ring_view(bubble.id, arc, &setting, setting.numeric.clone()))
                    .collect()
            }
            _ => Vec::new(),
        };
        let readout = rings.iter().find(|r| r.active).map(|r| format!("{} · {}", r.label, r.text));
        let stamp = state.workspace.layout.bubbles.show_sliders.then(|| {
            self.controls.active_settings.iter().find_map(|e| {
                let r = e.ring.as_ref().filter(|r| r.bubble == bubble.id)?;
                (tool_settings::shapes_dab(&e.setting_id) || tool_settings::shapes_taper(&e.setting_id)).then(|| {
                    let size = if tool_settings::shapes_taper(&e.setting_id) { TAPER_STAMP } else {
                        let size = ToolbarNumericBinding::BrushSize.field(state)?.value;
                        [size * self.brush_document_scale(); 2]
                    };
                    Some(BubbleStamp { center: r.at, size, color: state.colors.definition() })
                }).flatten()
            })
        }).flatten();
        let chooser = self.bubble_state.chooser.filter(|c| c.id == bubble.id).map(|c| self.chooser_items(bubble, c).0).unwrap_or_default();
        let card = (self.bubble_state.card == Some(bubble.id)).then(|| BubbleCard {
            size: self.card_size(),
            metrics: self.bubble_card_metrics().map(|(_, _, measurement, properties_height)| (measurement, properties_height)),
            full: bubble.options.full,
            properties: self.bubble_state.properties,
            disclosure: match self.bubble_state.properties {
                true => state.layer_properties.disclosure.return_label.clone(),
                false => self.localization().text(MessageId::WORKSPACE_PANEL_PROPERTIES).to_string(),
            },
        });
        BubbleView {
            id: bubble.id,
            source: bubble.source,
            kind,
            diameter: bubble.diameter(narrow, state.workspace.layout.bubbles.show_sliders),
            face: bubble_face(kind, bubble.diameter(narrow, state.workspace.layout.bubbles.show_sliders)),
            pair: self.pair_beads(),
            color: (kind == BubbleKind::Color).then(|| self.color_bubble(bubble)),
            label,
            icon,
            preview: match bubble.source {
                BubbleSource::Control { control: ToolbarControl::Brush { id } } => {
                    state.library_faces.fallback_brush(id).or(Some(id))
                }
                _ => None,
            },
            variants: kind == BubbleKind::Dial,
            dots: match bubble.source {
                BubbleSource::Medium { group } => crate::brush_library::ResolvedLibrary::of(&self.tools)
                    .brushes_of(crate::brush_library::SetKey::Builtin(group))
                    .iter()
                    .map(|&id| id == state.brush.preset)
                    .collect(),
                BubbleSource::Control { control: ToolbarControl::BrushSet { set } } => {
                    crate::brush_library::ResolvedLibrary::of(&self.tools)
                        .brushes_of(set)
                        .iter()
                        .map(|&id| id == state.brush.preset)
                        .collect()
                }
                _ => Vec::new(),
            },
            selected,
            enabled,
            open: halo || !chooser.is_empty() || card.is_some(),
            halo: halo.then(|| halo_disc(rings.len())),
            rings,
            readout,
            stamp,
            buttons,
            hints: if kind == BubbleKind::Color { self.bubble_hints(bubble) } else { Vec::new() },
            beads: if kind == BubbleKind::Color { self.bubble_beads(bubble) } else { Vec::new() },
            pill: (kind == BubbleKind::Color && self.bubble_state.pill == Some(bubble.id) && bubble.options.palette)
                .then(|| state.color_library.active_palette().name.clone()),
            chooser,
            card,
            layer: state.layers.iter().find(|l| l.selected).map(|l| l.id),
            layers: state.layers.len(),
            options: bubble.options,
        }
    }

    fn ring_view(&self, id: u32, arc: RingArc, setting: &ToolSetting, numeric: NumericControl) -> BubbleRing {
        let resolved = numeric.resolve(setting.value as f64, NumericOperation::Format).ok();
        BubbleRing {
            arc,
            setting: setting.id,
            label: if numeric.on_screen { self.localization().text(MessageId::BRUSH_SETTINGS_SCREEN_SIZE) } else { setting.label.clone() },
            icon: tool_setting_icon(setting.id),
            fill: resolved.as_ref().map_or(0., |r| r.fill as f32),
            text: resolved.map(|r| r.text).unwrap_or_default(),
            active: self.controls.active_settings.iter().any(|e| e.ring.as_ref().is_some_and(|r| r.bubble == id) && e.setting_id == setting.id),
            enabled: true,
        }
    }

    fn saved_ring(&self, brush: u32) -> Option<Vec<String>> {
        let bubbles = &self.state.workspace.layout.bubbles;
        bubbles.ring(brush).or_else(|| bubbles.ring(self.tools.base_id(brush))).map(|saved| {
            saved.iter().map(|id| tool_settings::row(id)).filter(|id| !tool_settings::retired(id)).fold(Vec::new(), |mut ring, id| {
                if !ring.iter().any(|kept: &String| kept == id) {
                    ring.push(id.to_owned());
                }
                ring
            })
        })
    }

    fn ring_settings(&self, brush: u32, snapshot: &BrushSnapshot, controls: &[ToolSetting], applicable: impl Fn(&str) -> Option<ToolSetting>) -> Vec<ToolSetting> {
        match self.saved_ring(brush) {
            Some(saved) => saved.iter().filter_map(|id| applicable(id)).collect(),
            None => tool_settings::ring_defaults(self.tools.base_id(brush), snapshot, controls).into_iter().filter_map(|id| tool_settings::shown(controls, id).cloned()).collect(),
        }
    }

    pub(crate) fn ring_previews_taper(&self) -> bool {
        self.controls.active_settings.iter().any(|e| e.ring.is_some() && tool_settings::shapes_taper(&e.setting_id))
    }

    pub(crate) fn brush_ring_settings(&self) -> Vec<ToolSetting> {
        let controls = &self.state.tool_settings;
        let bound = std::cell::OnceCell::new();
        self.ring_settings(
            self.state.brush.preset,
            self.engine.configured_brush(),
            controls,
            |id| {
                tool_settings::shown(controls, id)
                    .or_else(|| tool_settings::shown(bound.get_or_init(|| self.bound_brush_settings()), id))
                    .cloned()
            },
        )
    }

    fn halo_settings(&self) -> Vec<ToolSetting> {
        if self.state.layer_tools.tool != LayerCanvasTool::Paint {
            return self.state.tool_settings.iter().filter(|c| c.id == "grain_depth").cloned().collect();
        }
        self.brush_ring_settings()
    }

    fn bubble_has_sliders(&self) -> bool {
        self.state.workspace.layout.bubbles.show_sliders && !self.halo_settings().is_empty()
    }

    fn bead_scroll(&self, id: u32) -> [f32; 2] {
        self.bubble_state.scroll.iter().find(|(bubble, _)| *bubble == id).map_or([0.; 2], |(_, scroll)| *scroll)
    }

    fn color_bubble_parts(&self, bubble: &ToolBubble) -> std::cell::Ref<'_, ColorBubbleParts> {
        let library = &self.state.color_library;
        let key = ColorBubbleGeometry { layout: self.color_bubble(bubble), options: bubble.options, pair: self.pair_beads(),
            front: if self.state.display_colors().slot == ColorSlot::Background { Bead::Background } else { Bead::Foreground },
            counts: [library.history.len(), library.active_palette().swatches.len()], scroll: self.bead_scroll(bubble.id) };
        let mut cache = self.bubble_state.color_geometry.borrow_mut();
        if cache.as_ref().is_none_or(|(old, _)| *old != key) {
            let beads = color_beads(key.layout, key.options, key.pair, key.counts[0], key.counts[1], key.scroll, key.front);
            let hints = bead_hints(key.layout, key.options, key.counts[0], key.counts[1], key.scroll);
            let mut collisions: Vec<_> = key.layout.collision_circles().into_iter().map(|[x, y, r]| Shape::circle(r).at([x, y])).collect();
            collisions.extend(beads.iter().map(|b| Shape::circle(b.size * 0.5).at(b.center)));
            *cache = Some((key, ColorBubbleParts { beads, hints, collisions }));
        }
        drop(cache);
        std::cell::Ref::map(self.bubble_state.color_geometry.borrow(), |cache| &cache.as_ref().unwrap().1)
    }

    fn bubble_hints(&self, bubble: &ToolBubble) -> Vec<([f32; 2], f32)> {
        self.color_bubble_parts(bubble).hints.clone()
    }

    fn bubble_beads(&self, bubble: &ToolBubble) -> Vec<BubbleBead> {
        let state = &self.state;
        let library = &state.color_library;
        let swatches = &library.active_palette().swatches;
        let text = |id: MessageId| self.localization().text(id).to_string();
        let colors = state.display_colors();
        self.color_bubble_parts(bubble).beads.iter().copied()
            .map(|placement| {
                let (color, label, selected) = match placement.bead {
                    Bead::Recent { index } => (library.history.get(index).copied(), text(MessageId::WORKSPACE_BUBBLE_RECENT_COLORS), false),
                    Bead::Swatch { index } => {
                        let swatch = swatches.get(index);
                        (swatch.map(|s| s.color), swatch.map(|s| s.name.clone()).unwrap_or_default(), false)
                    }
                    Bead::Foreground => (Some(colors.foreground), text(MessageId::COMMANDS_FOREGROUND_COLOR), colors.slot == ColorSlot::Foreground),
                    Bead::Background => (Some(colors.background), text(MessageId::COMMANDS_BACKGROUND_COLOR), colors.slot == ColorSlot::Background),
                    Bead::Transparent => (
                        Some(layer_core::color::RgbColor { linear_rgb: None, space: colors.rgb_space(), rgba: [0.; 4] }),
                        text(MessageId::COMMANDS_TRANSPARENT_PAINT),
                        colors.slot == ColorSlot::Transparent,
                    ),
                    Bead::Palettes => (None, text(MessageId::WORKSPACE_BUBBLE_PALETTE), self.bubble_state.pill == Some(bubble.id)),
                };
                BubbleBead { placement, color, label, selected }
            })
            .collect()
    }

    fn chooser_items(&self, bubble: &ToolBubble, chooser: Chooser) -> (Vec<ChooserItem>, Vec<ChooserAction>) {
        let state = &self.state;
        let center = bubble.center(self.bubble_viewport());
        let bounds = self.bubble_state.bounds.map_or_else(|| self.state.workspace.layout.free_area(self.bubble_viewport()), |(_, b)| b);
        let brush_item = |id: u32, at: [f32; 2]| ChooserItem {
            kind: ChooserKind::Brush,
            center: at,
            label: self.tools.label(id, self.localization()).unwrap_or_default().to_string(),
            icon: tools::icon(self.tools.base_id(id)),
            preview: Some(id),
            selected: state.layer_tools.tool == LayerCanvasTool::Paint && state.brush.preset == id,
            shown: false,
            enabled: true,
            tag: tag_bounds(at, 0.),
        };
        let resolved = &self.state.library_faces.resolved;
        let column = |set: crate::brush_library::SetKey, medium: Option<([f32; 2], f32, f32)>, obstacles: &[[f32; 2]]| {
            let ids = resolved.brushes_of(set).to_vec();
            let slots = crate::bubbles::chooser_column_around(ids.len(), center, medium, obstacles, bounds);
            if slots.len() >= ids.len() {
                return slots
                    .into_iter()
                    .zip(ids)
                    .map(|(at, id)| (brush_item(id, at), ChooserAction::Variant(ToolVariant::BrushPreset { id })))
                    .collect::<Vec<_>>();
            }
            if slots.len() < 2 {
                let skip = chooser.page % ids.len().max(1);
                return slots
                    .into_iter()
                    .zip(ids.into_iter().skip(skip))
                    .map(|(at, id)| (brush_item(id, at), ChooserAction::Variant(ToolVariant::BrushPreset { id })))
                    .collect::<Vec<_>>();
            }
            let per_page = slots.len() - 1;
            let pages = ids.len().div_ceil(per_page);
            let page = chooser.page % pages;
            let start = page * per_page;
            let end = (start + per_page).min(ids.len());
            let next_page = (page + 1) % pages;
            let mut out: Vec<_> = slots[..end - start]
                .iter()
                .copied()
                .zip(ids[start..end].iter().copied())
                .map(|(at, id)| (brush_item(id, at), ChooserAction::Variant(ToolVariant::BrushPreset { id })))
                .collect();
            let at = slots[slots.len() - 1];
            out.push((
                ChooserItem {
                    kind: ChooserKind::Brush,
                    center: at,
                    label: format!("{} / {}", page + 1, pages),
                    icon: "go-next",
                    preview: None,
                    selected: false,
                    shown: false,
                    enabled: true,
                    tag: tag_bounds(at, 0.),
                },
                ChooserAction::Page(next_page),
            ));
            out
        };
        let variant_set = |variant: ToolVariant| match variant {
            ToolVariant::BrushGroup { group } => Some(crate::brush_library::SetKey::Builtin(group)),
            ToolVariant::BrushSet { set } => Some(set),
            _ => None,
        };
        let pairs: Vec<(ChooserItem, ChooserAction)> = match bubble.source {
            BubbleSource::Medium { group } => column(crate::brush_library::SetKey::Builtin(group), None, &[]),
            BubbleSource::Control { control: ToolbarControl::BrushSet { set } } => column(set, None, &[]),
            BubbleSource::Control { control } => {
                let Some(group) = control.tool_group_in(self.state.workspace.layout.fixed_settings()) else { return Default::default() };
                let choices = self.group_choices(group, None);
                let shown = chooser.medium.or_else(|| {
                    choices.iter().find_map(|(variant, item)| item.selected.then(|| variant_set(*variant)).flatten())
                });
                let ring = chooser_ring(choices.len(), center, bounds);
                let mut pairs: Vec<_> = choices
                    .into_iter()
                    .zip(ring)
                    .map(|((variant, item), at)| {
                        let medium = variant_set(variant);
                        (
                            ChooserItem {
                                kind: if medium.is_some() { ChooserKind::Medium } else { ChooserKind::Tool },
                                center: at,
                                label: item.label.to_string(),
                                icon: item.icon,
                                preview: None,
                                selected: item.selected,
                                shown: medium.is_some() && medium == shown,
                                enabled: item.enabled,
                                tag: tag_bounds(at, tag_width(&item.label)),
                            },
                            ChooserAction::Variant(variant),
                        )
                    })
                    .collect();
                let anchor = pairs.iter().find(|(_, action)| {
                    shown.is_some_and(|set| matches!(*action, ChooserAction::Variant(v) if variant_set(v) == Some(set)))
                });
                if let (Some(set), Some((item, _))) = (shown, anchor) {
                    let reach = pairs.iter().map(|(item, _)| item.center[0].hypot(item.center[1])).fold(0., f32::max);
                    let at = item.center;
                    let obstacles: Vec<[f32; 2]> = pairs.iter().map(|(item, _)| item.center).collect();
                    pairs.extend(column(set, Some((at, reach, item.tag.width)), &obstacles));
                }
                pairs
            }
        };
        pairs.into_iter().unzip()
    }

    pub(crate) fn halo(&self) -> Option<u32> {
        let tools = &self.state;
        self.bubble_state
            .halo
            .filter(|(_, brush)| tools.workspace.layout.bubbles.show_sliders && (tools.layer_tools.tool == LayerCanvasTool::Paint || tools.tool_settings.iter().any(|setting| setting.id == "grain_depth")) && tools.brush.preset == *brush)
            .map(|(id, _)| id)
    }

    pub(crate) fn close_halo(&mut self) -> bool {
        if let Some((closing, _)) = self.bubble_state.halo {
            self.retire_halo_rings(closing);
        }
        self.bubble_state.halo.take().is_some()
    }

    fn set_halo(&mut self, id: Option<u32>) {
        if let Some((prev, _)) = self.bubble_state.halo && Some(prev) != id {
            self.retire_halo_rings(prev);
        }
        self.bubble_state.halo = id.map(|id| (id, self.state.brush.preset));
    }

    fn retire_halo_rings(&mut self, halo_id: u32) {
        if self.controls.active_settings.iter().any(|e| e.ring.as_ref().is_some_and(|r| r.bubble == halo_id)) {
            self.try_retire_controls(control_offers::RetireEnd::Finish, |s, e| {
                matches!(e.owner, control_offers::Owner::Ring(_))
                    && s.setting_of(e).and_then(|a| a.ring.as_ref()).is_some_and(|r| r.bubble == halo_id)
            });
        }
    }

    fn close_bubble_parts(&mut self, keep: Option<u32>) {
        let state = &mut self.bubble_state;
        if state.chooser.is_some_and(|c| Some(c.id) != keep) {
            state.chooser = None;
        }
        if state.pill != keep {
            state.pill = None;
        }
    }

    pub(crate) fn bubble_stroke(&mut self, phase: PenPhase, surface: [f32; 2]) {
        if self.state.workspace.layout.bubbles.bubbles.is_empty() {
            return;
        }
        let scale = self.logical_viewport.map_or(1., |v| (self.state.camera.viewport[0] as f32 / v[0]).max(f32::EPSILON));
        let point = surface.map(|v| v / scale);
        match phase {
            PenPhase::Down => {
                self.bubble_state.stroke = true;
                let cleared = self.bubble_state.desk.fade(None);
                let faded = self.bubble_state.desk.fade(Some(point));
                self.bubble_state.dirty |= cleared || faded;
            }
            PenPhase::Move => {
                self.bubble_state.dirty |= self.bubble_state.desk.fade(Some(point));
            }
            PenPhase::Up | PenPhase::Cancel => {
                self.bubble_state.dirty |= std::mem::replace(&mut self.bubble_state.stroke, false) && !self.bubble_state.desk.faded().is_empty();
            }
            PenPhase::Hover => {}
        }
    }

    pub(crate) fn take_bubble_changes(&mut self) -> u32 {
        if std::mem::take(&mut self.bubble_state.dirty) { regions::BUBBLES } else { 0 }
    }

    pub(crate) fn bubble_action(&mut self, action: BubbleAction) -> GateResult<UiChange> {
        self.bubble_action_with(action, control_offers::EditPlaces::NONE)
    }

    pub(crate) fn bubble_action_with(&mut self, action: BubbleAction, admitted_places: control_offers::EditPlaces) -> GateResult<UiChange> {
        match action {
            BubbleAction::Drag { grab, phase, position, viewport, velocity, drop_under } => self.drag_bubble(grab, phase, position, viewport, velocity, drop_under),
            BubbleAction::Tap { id, position } => self.tap_bubble(id, position),
            BubbleAction::Ring { id, phase, position, contact } => self.bubble_ring(id, phase, position, contact, admitted_places),
            BubbleAction::Wheel { id, phase, part, position, pointer, contact } => self.bubble_color_action(id, phase, Some(part), position, pointer, contact),
            BubbleAction::Intensity { id, phase, position, contact } => self.bubble_color_action(id, phase, None, position, None, contact),
            BubbleAction::AfterCancel { contact, then } => {
                if self.deferred_contact_ended(contact) {
                    return Ok(UiChange::default());
                }
                let has_owner = self.active_ring_by_contact(contact).is_some()
                    || self.bubble_state.wheel_contact_id() == Some(contact);
                if !has_owner { return Ok(UiChange::default()); }
                if !self.workspace_read_only() && self.has_pending_brush_op()
                    && self.action_writes_brush(&UiAction::Bubble { action: (*then).clone() }) && self.queue_outer_brush_end()
                {
                    return Ok(UiChange { control_admitted: true, ..Default::default() });
                }
                let cancelled = self.retire_controls(control_offers::RetireEnd::Cancel, |_, e| {
                    matches!(e.owner, control_offers::Owner::Ring(_) | control_offers::Owner::Wheel) && e.id == Some(contact)
                })?;
                if cancelled.regions == 0 {
                    return Ok(UiChange::default());
                }
                let mut next = self.dispatch_action(UiAction::Bubble { action: *then })?;
                next.regions |= cancelled.regions;
                next.canvas_wake |= cancelled.canvas_wake;
                next.presentation_wake |= cancelled.presentation_wake;
                next.control_admitted = true;
                Ok(next)
            }
            BubbleAction::SetIntensity { id, stops } => {
                if self.bubble(id)?.source.kind() != BubbleKind::Color || self.color_bubble(self.bubble(id)?).intensity.is_none() {
                    return Err("This bubble has no intensity control".into());
                }
                if self.state.display_colors().slot == ColorSlot::Transparent { return Ok(UiChange::default()); }
                Ok(self.dispatch(UiAction::Color { action: ColorAction::HdrIntensity { stops } })?)
            },
            BubbleAction::ResetRing { id, position } => {
                let view = self.bubble_view(&self.bubble(id)?.clone());
                let ring = view.rings.iter().find(|r| r.enabled && r.arc.covers(position)).ok_or("No setting under the contact")?;
                let mut change = self.dispatch(UiAction::ResetToolSetting { id: ring.setting.into() })?;
                change.regions |= regions::BUBBLES;
                Ok(change)
            }
            BubbleAction::Beads { id, phase, position } => Ok(self.bead_contact(id, phase, position)?),
            BubbleAction::Choose { id, phase, position } => self.choose(id, phase, position),
            BubbleAction::Palette { id, step } => Ok(self.cycle_palette(id, step)?),
            BubbleAction::MeasureCard { id, measurement, properties_height } => {
                if self.bubble_state.card != Some(id) || ![measurement.fixed_height,measurement.unit_height,properties_height]
                    .into_iter().all(|value|value.is_finite()&&value>=0.) || measurement.unit_height==0. {
                    return Err("Invalid card measurement".into());
                }
                let full=self.bubble(id)?.options.full;
                let metrics=(id,full,measurement,properties_height);
                if self.bubble_state.card_metrics.replace(metrics) == Some(metrics) {
                    return Ok(UiChange::default());
                }
                self.sync_bubbles();
                Ok(self.changed(regions::BUBBLES, false))
            }
            BubbleAction::Properties { id } => {
                if self.bubble_state.card != Some(id) {
                    return Err("Open the Layers card first".into());
                }
                self.bubble_state.properties = !self.bubble_state.properties;
                Ok(self.changed(regions::BUBBLES, false))
            }
            BubbleAction::Close { id } => {
                if self.bubble_state.card != Some(id) {
                    return Ok(UiChange::default());
                }
                self.bubble_state.card = None;
                self.bubble_state.properties = false;
                self.sync_bubbles();
                Ok(self.changed(regions::BUBBLES, false))
            }
            BubbleAction::PutBack { id } => {
                let source = self.bubble(id)?.source;
                self.edit_bubbles(LayoutChange::Bubble { action: LayoutPanelAction::Deleted, source }, |layout| {
                    layout.bubbles.put_back(|b| b.id == id);
                    Ok(())
                })
            }
            BubbleAction::PutBackAll => {
                let source = self.state.workspace.layout.bubbles.bubbles.first().ok_or("No bubbles are out")?.source;
                self.edit_bubbles(LayoutChange::Bubble { action: LayoutPanelAction::Deleted, source }, |layout| {
                    layout.bubbles.put_back(|_| true);
                    Ok(())
                })
            }
            BubbleAction::ToggleSliders { id } => {
                let source = self.bubble(id)?.source;
                let change = self.edit_bubbles(LayoutChange::Bubble { action: LayoutPanelAction::Customized, source }, |layout| {
                    layout.bubbles.show_sliders = !layout.bubbles.show_sliders;
                    Ok(())
                })?;
                if self.bubble_has_sliders() {
                    let target = std::iter::once(self.bubble(id)?).chain(self.state.workspace.layout.bubbles.bubbles.iter())
                        .find(|bubble| matches!(bubble.source.kind(), BubbleKind::Dial | BubbleKind::Brush | BubbleKind::Medium) && self.bubble_view(bubble).selected)
                        .map(|bubble| bubble.id);
                    if let Some(id) = target {
                        self.close_bubble_parts(None);
                        self.set_halo(Some(id));
                        self.sync_bubbles();
                    }
                }
                Ok(change)
            }
            BubbleAction::Option { id, option } => {
                let options = option.apply(self.bubble(id)?.options);
                self.bubble_action(BubbleAction::SetOptions { id, options })
            }
            BubbleAction::SetOptions { id, options } => {
                let source = self.bubble(id)?.source;
                self.edit_bubbles(LayoutChange::Bubble { action: LayoutPanelAction::Customized, source }, |layout| {
                    layout.bubbles.get_mut(id)?.options = options;
                    Ok(())
                })
            }
            BubbleAction::Resize { id, scale } => {
                let Some(bubble) = self.state.workspace.layout.bubbles.get(id) else { return Ok(UiChange::default()) };
                if bubble.source.kind() != BubbleKind::Color || !scale.is_finite() || scale <= 0. {
                    return Err("Only the color ring changes size".into());
                }
                let (source, options) = (bubble.source, BubbleOptions { size: pinched_size(bubble.options.size, scale), ..bubble.options });
                self.edit_bubbles(LayoutChange::Bubble { action: LayoutPanelAction::Resized, source }, |layout| {
                    layout.bubbles.get_mut(id)?.options = options;
                    Ok(())
                })
            }
            BubbleAction::ToggleRingSetting { brush, setting } => {
                let snapshot = self.tools.brush(brush)?;
                let base = self.tools.base_id(brush);
                let controls = tool_settings::controls(base, &snapshot, self.localization());
                let mut shown = self.saved_ring(brush)
                    .unwrap_or_else(|| tool_settings::ring_defaults(base, &snapshot, &controls).into_iter().map(str::to_owned).collect());
                let applicable = tool_settings::applicable(base, &snapshot, self.localization());
                let setting = tool_settings::shown(&applicable, &setting).ok_or("This setting is not used by the brush")?.id;
                if let Some(index) = shown.iter().position(|id| *id == setting) {
                    shown.remove(index);
                } else if shown.len() < MAX_RING_SETTINGS {
                    shown.push(setting.into());
                } else {
                    return Err(self.localization().text(MessageId::WORKSPACE_BUBBLE_RING_FULL).to_string().into());
                }
                let source = BubbleSource::Control { control: ToolbarControl::Brush { id: base } };
                self.edit_bubbles(LayoutChange::Bubble { action: LayoutPanelAction::Customized, source }, |layout| {
                    layout.bubbles.set_ring(base, shown);
                    Ok(())
                })
            }
        }
    }

    fn bubble(&self, id: u32) -> Result<&ToolBubble, String> {
        self.state.workspace.layout.bubbles.get(id).ok_or_else(|| "The bubble no longer exists".into())
    }

    fn edit_bubbles(&mut self, description: LayoutChange, edit: impl FnOnce(&mut DockLayout) -> Result<(), String>) -> GateResult<UiChange> {
        if self.bubble_state.moving() {
            return Err("Finish moving the bubble first".into());
        }
        self.check_session_gate()?;
        let mut before = self.state.workspace.snapshot();
        self.state.customization.committed_header(&mut before.layout);
        let mut layout = self.state.workspace.layout.clone();
        edit(&mut layout)?;
        layout.validate()?;
        self.mutate_session(|m| {
            m.workspace.layout = layout;
            m.workspace_history.record_named(before, m.workspace, description);
        })?;
        self.sync_bubbles();
        self.refresh_commands();
        Ok(self.changed(regions::BUBBLES | regions::COMMANDS | regions::LAYOUT, false))
    }

    fn select_bubble(&mut self, bubble: &ToolBubble) -> GateResult<UiChange> {
        let action = match bubble.source {
            BubbleSource::Medium { group } => UiAction::SelectBrushSet { group },
            BubbleSource::Control { control: ToolbarControl::Brush { id } } => UiAction::SelectBrush { id },
            BubbleSource::Control { control: ToolbarControl::BrushSet { set } } => UiAction::SelectLibrarySet { set },
            BubbleSource::Control { control } => {
                let group = control.tool_group_in(self.state.workspace.layout.fixed_settings()).ok_or("This tool is unavailable")?;
                self.recall_action(self.variant_action(self.group_activation(group)))
            }
        };
        let change = self.dispatch(action)?;
        self.remember_tool_slots()?;
        Ok(change)
    }

    fn tap_bubble(&mut self, id: u32, position: [f32; 2]) -> GateResult<UiChange> {
        let bubble = self.bubble(id)?.clone();
        let view = self.bubble_view(&bubble);
        let opened = |s: &mut Self| {
            s.sync_bubbles();
            Ok(s.changed(regions::BUBBLES, false))
        };
        match view.kind {
            BubbleKind::Color => return Ok(UiChange::default()),
            BubbleKind::Controls | BubbleKind::History => {
                let action = match view.kind {
                    BubbleKind::Controls if position.into_iter().all(|v| v.abs() <= TOOL_BUBBLE * 0.5) => ToolbarControl::ColorPicker.action(),
                    BubbleKind::History => history_button(position)
                        .filter(|&i| view.buttons[i].enabled)
                        .map(|i| UiAction::Invoke { command: HISTORY_COMMANDS[i] }),
                    _ => None,
                };
                let Some(action) = action else { return Ok(UiChange::default()) };
                self.close_bubble_parts(None);
                let mut change = self.dispatch(action)?;
                change.regions |= regions::BUBBLES;
                return Ok(change);
            }
            BubbleKind::Layers if self.bubble_state.card == Some(id) => return Ok(UiChange::default()),
            BubbleKind::Layers => {
                self.close_bubble_parts(None);
                self.bubble_state.card = Some(id);
                self.bubble_state.properties = false;
                return opened(self);
            }
            BubbleKind::Dial | BubbleKind::Brush | BubbleKind::Medium => {}
        }
        if !view.enabled {
            return Err(self.localization().text(MessageId::COMMANDS_UNAVAILABLE_IN_THE_CURRENT_TOOL_OR_EDIT_TARGET).to_string().into());
        }
        let chooser = self.bubble_state.chooser.is_some_and(|c| c.id == id);
        let halo = self.halo() == Some(id);
        self.close_bubble_parts(Some(id));
        if !view.selected {
            self.close_bubble_parts(None);
            let mut change = self.select_bubble(&bubble)?;
            if self.bubble_has_sliders() {
                self.set_halo(Some(id));
            }
            self.sync_bubbles();
            change.regions |= regions::BUBBLES;
            return Ok(change);
        }
        if chooser {
            self.bubble_state.chooser = None;
        } else if halo {
            self.set_halo(None);
            if view.kind != BubbleKind::Brush {
                self.bubble_state.chooser = Some(Chooser { id, medium: None, page: 0 });
            }
        } else if self.bubble_has_sliders() {
            self.set_halo(Some(id));
        } else if view.kind != BubbleKind::Brush {
            self.bubble_state.chooser = Some(Chooser { id, medium: None, page: 0 });
        }
        opened(self)
    }

    fn choose(&mut self, id: u32, phase: ContactPhase, position: [f32; 2]) -> GateResult<UiChange> {
        let Some(chooser) = self.bubble_state.chooser.filter(|c| c.id == id) else { return Ok(UiChange::default()) };
        let bubble = self.bubble(id)?.clone();
        let (items, actions) = self.chooser_items(&bubble, chooser);
        let hit = items.iter().position(|item| item.contains(position) && item.enabled);
        let before = match phase { ContactPhase::Down => Some(chooser), ContactPhase::Move => self.bubble_state.chooser_press, _ => None };
        let pressed = std::mem::replace(&mut self.bubble_state.chooser_press, before);
        let medium = hit.and_then(|i| match actions[i] {
            ChooserAction::Variant(ToolVariant::BrushGroup { group }) => Some(crate::brush_library::SetKey::Builtin(group)),
            ChooserAction::Variant(ToolVariant::BrushSet { set }) => Some(set),
            _ => None,
        });
        match phase {
            ContactPhase::Down | ContactPhase::Move => {
                if let Some(set) = medium
                    && chooser.medium != Some(set)
                {
                    self.bubble_state.chooser = Some(Chooser { id, medium: Some(set), page: 0 });
                    return Ok(self.changed(regions::BUBBLES, false));
                }
                Ok(UiChange::default())
            }
            ContactPhase::Up => match hit.map(|i| actions[i]) {
                Some(ChooserAction::Page(page)) => {
                    self.bubble_state.chooser = Some(Chooser { id, medium: chooser.medium, page });
                    Ok(self.changed(regions::BUBBLES, false))
                }
                Some(ChooserAction::Variant(ToolVariant::BrushGroup { group })) => {
                    self.bubble_state.chooser = Some(Chooser { id, medium: Some(crate::brush_library::SetKey::Builtin(group)), page: 0 });
                    Ok(self.changed(regions::BUBBLES, false))
                }
                Some(ChooserAction::Variant(ToolVariant::BrushSet { set })) => {
                    self.bubble_state.chooser = Some(Chooser { id, medium: Some(set), page: 0 });
                    Ok(self.changed(regions::BUBBLES, false))
                }
                Some(ChooserAction::Variant(variant)) => {
                    self.bubble_state.chooser = None;
                    let mut change = self.dispatch(self.variant_action(variant))?;
                    self.remember_tool_slots()?;
                    if self.bubble_has_sliders() {
                        self.set_halo(Some(id));
                    }
                    self.sync_bubbles();
                    change.regions |= regions::BUBBLES;
                    Ok(change)
                }
                None => Ok(UiChange::default()),
            },
            ContactPhase::Cancel => match pressed.filter(|before| *before != chooser) {
                Some(before) => {
                    self.bubble_state.chooser = Some(before);
                    Ok(self.changed(regions::BUBBLES, false))
                }
                None => Ok(UiChange::default()),
            },
        }
    }

    pub(crate) fn bubble_color_down_valid(&self, id: u32, is_wheel: bool, position: [f32; 2]) -> bool {
        if !position.into_iter().all(f32::is_finite) { return false; }
        let Ok(bubble) = self.bubble(id) else { return false; };
        if bubble.source.kind() != BubbleKind::Color { return false; }
        let colors = if self.selection_masks.target().is_some() { &self.selection_masks.colors } else { &self.state.colors };
        is_wheel || (self.color_bubble(bubble).intensity.is_some() && colors.slot != ColorSlot::Transparent)
    }

    fn bubble_ring_hit(&self, id: u32, position: [f32; 2]) -> Option<BubbleRing> {
        if !position.into_iter().all(f32::is_finite) { return None; }
        let bubble = self.bubble(id).ok()?;
        let view = self.bubble_view(bubble);
        let rings: Vec<_> = view.rings.into_iter().filter(|r| r.enabled).collect();
        let arcs: Vec<_> = rings.iter().map(|r| r.arc).collect();
        rings.into_iter().nth(ring_at(&arcs, position)?)
    }

    pub(crate) fn bubble_ring_setting(&self, id: u32, position: [f32; 2]) -> Option<&'static str> {
        self.bubble_ring_hit(id, position).map(|r| r.setting)
    }

    pub(crate) fn active_ring(&self, bubble: u32, contact: Option<ContactId>) -> Option<&session_edit_last_stroke::ActiveSettingEdit> {
        self.controls.active_settings.iter().find(|e| {
            e.ring.as_ref().is_some_and(|r| r.bubble == bubble)
                && contact.map_or(e.legacy_zero, |cid| !e.legacy_zero && e.id == cid)
        })
    }

    pub(crate) fn active_ring_by_contact(&self, contact: ContactId) -> Option<&session_edit_last_stroke::ActiveSettingEdit> {
        self.controls.active_settings.iter().find(|e| e.ring.is_some() && !e.legacy_zero && e.id == contact)
    }

    fn bubble_color_action(&mut self, id: u32, phase: ContactPhase, part: Option<ColorWheelPart>, position: [f32; 2], pointer: Option<crate::PointerKind>, contact: Option<ContactId>) -> GateResult<UiChange> {
        let (transforming, cropping, revision) = (self.operation.active() || self.objects.placing(), self.cropping(), self.engine.document().revision);
        self.bubble_color_admitted(id, phase, part, position, pointer, contact, transforming, cropping, revision)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn bubble_color_admitted(
        &mut self, id: u32, phase: ContactPhase, part: Option<ColorWheelPart>, position: [f32; 2],
        pointer: Option<crate::PointerKind>, contact: Option<ContactId>,
        transforming: bool, cropping: bool, revision: u64,
    ) -> GateResult<UiChange> {
        if !position.into_iter().all(f32::is_finite) { return Err("Invalid wheel position".into()); }
        if phase == ContactPhase::Down {
            if self.bubble(id)?.source.kind() != BubbleKind::Color { return Err("This bubble has no color wheel".into()); }
            let slot = if self.selection_masks.target().is_some() { self.selection_masks.colors.slot } else { self.state.colors.slot };
            if part.is_none() && (self.color_bubble(self.bubble(id)?).intensity.is_none() || slot == ColorSlot::Transparent) { return Ok(UiChange::default()); }
            if let Some(old) = self.bubble_state.wheel.filter(|w| !w.scope.matches(self.color_edit_context())) {
                let ended = self.finish_bubble_wheel(old.scope, ContactPhase::Up)?;
                self.defer_publication(ended);
            }
            let colors = if self.selection_masks.target().is_some() { &self.selection_masks.colors } else { &self.state.colors };
            let intensity = colors.hdr_depth().is_float().then(|| colors.hdr_intensity());
            let kind = if part.is_some() { ColorContactKind::Wheel } else { ColorContactKind::Intensity };
            let scope = ColorContactScope::new(self.bubble_state.next_wheel_seq(), self.color_edit_context(), kind)
                .by(pointer).with_contact(contact).for_bubble(id);
            self.bubble_state.wheel = Some(WheelContact { id, scope, part, intensity });
        }
        let Some(wheel) = self.bubble_state.wheel.filter(|w| w.id == id && w.scope.contact() == contact && w.part.is_some() == part.is_some()) else { return Ok(UiChange::default()); };
        if matches!(phase, ContactPhase::Cancel | ContactPhase::Up) {
            let mut change = self.finish_bubble_wheel(wheel.scope, phase)?;
            if contact.is_some() { change.control_admitted = true; }
            return Ok(change);
        }
        let run = (|| -> GateResult<UiChange> {
            let action = if let Some(part) = wheel.part {
                let layout = self.color_bubble(self.bubble(id)?);
                ColorAction::PickWheel { part, point: layout.wheel_point(position), size: layout.wheel_size() }
            } else {
                let arc = self.color_bubble(self.bubble(id)?).intensity.ok_or("This bubble has no intensity control")?;
                ColorAction::HdrIntensity { stops: arc.value(position, self.bubble_intensity_range(id, self.state.display_colors())) }
            };
            self.scoped_color_contact(wheel.scope, phase, Some(action), |session, action| {
                session.dispatch_admitted_action(UiAction::Color { action }, transforming, cropping, revision, control_offers::EditPlaces::NONE)
            })
        })();
        let mut change = match run {
            Ok(change) => change,
            Err(err) => { if phase == ContactPhase::Down { self.bubble_state.clear_wheel_scope(wheel.scope); } return Err(err); }
        };
        if !self.color_history.contact_matches(wheel.scope) { self.bubble_state.clear_wheel_scope(wheel.scope); }
        change.regions |= regions::BUBBLES;
        if contact.is_some() { change.control_admitted = true; }
        Ok(change)
    }

    fn bubble_ring(&mut self, id: u32, phase: ContactPhase, position: [f32; 2], contact: Option<ContactId>, admitted_places: control_offers::EditPlaces) -> GateResult<UiChange> {
        if !position.into_iter().all(f32::is_finite) {
            return Err("Invalid ring position".into());
        }
        if phase == ContactPhase::Cancel {
            let Some(key) = self.active_ring(id, contact).map(|e| e.id) else {
                return Ok(if contact.is_none() && !self.controls.active_settings.iter().any(|e| e.ring.is_some()) {
                    self.changed(regions::BUBBLES, false)
                } else {
                    UiChange::default()
                });
            };
            let mut change = self.finish_bubble_ring(key, true, None)?;
            if contact.is_some() { change.control_admitted = true; }
            return Ok(change);
        }
        if phase != ContactPhase::Down {
            let Some((key, setting_id, arc, numeric)) = self.active_ring(id, contact)
                .and_then(|e| e.ring.as_ref().map(|r| (e.id, e.setting_id.clone(), r.arc, r.numeric.clone())))
            else { return Ok(UiChange::default()); };
            let cur = self.shown_setting_value(&setting_id).unwrap_or(0.0) as f64;
            let sample = numeric.resolve(cur, NumericOperation::Position { position: arc.fraction(position) as f64 }).ok().map(|r| r.value as f32);
            if let Some(r) = self.controls.active_settings.iter_mut().find(|e| e.id == key).and_then(|e| e.ring.as_mut()) {
                r.at = position;
            }
            let mut change = if phase == ContactPhase::Up {
                self.finish_bubble_ring(key, false, sample)?
            } else {
                match sample.map(|v| self.step_setting_edit(key, false, Some(v))) {
                    Some(Ok(c)) => c, Some(Err(GateError::Deferred)) => return Err(GateError::Deferred), _ => UiChange::default(),
                }
            };
            change.regions |= regions::BUBBLES;
            if contact.is_some() { change.control_admitted = true; }
            return Ok(change);
        }
        let bubble = self.bubble(id)?.clone();
        let ring = self.bubble_ring_hit(id, position).ok_or("No setting under the contact")?;
        let binding = self.ring_binding(&bubble, ring.setting);
        let field = match binding {
            Some(binding) => binding.field_in(&self.state.tool_settings).filter(|f| f.id == ring.setting).ok_or("This slider is unavailable")?,
            None => self.halo_settings().into_iter().find(|s| s.id == ring.setting).ok_or("This setting is not used by the selected tool")?,
        };
        let value = field.numeric.resolve(field.value as f64, NumericOperation::Position { position: ring.arc.fraction(position) as f64 })
            .map_err(|reason| reason.message(&self.state.localization))?.value as f32;
        let setting_key = contact.unwrap_or_else(|| ContactId::new(RING_ZERO_STREAM, std::num::NonZeroU64::new(self.edit_last_stroke.alloc_gesture_id()).unwrap()));
        let places = (!admitted_places.is_empty()).then_some(admitted_places);
        let active_ring = session_edit_last_stroke::ActiveRing { bubble: id, arc: ring.arc, numeric: field.numeric, at: position };
        let mut change = self.begin_setting_edit(ControlSurface::Toolbar, field.id.into(), setting_key, Some(value), contact.is_none(), Some(active_ring), crate::control_offers::BarTap::default(), places)?;
        if let Some(cid) = contact { self.controls.record_contact(cid); }
        change.regions |= regions::BUBBLES;
        if contact.is_some() { change.control_admitted = true; }
        Ok(change)
    }

    fn ring_binding(&self, bubble: &ToolBubble, setting: &str) -> Option<ToolbarNumericBinding> {
        (bubble.source.kind() == BubbleKind::Controls)
            .then(|| CONTROL_RINGS.into_iter().find(|b| b.field_in(&self.state.tool_settings).is_some_and(|f| f.id == setting)))
            .flatten()
    }

    fn bead_contact(&mut self, id: u32, phase: ContactPhase, position: [f32; 2]) -> Result<UiChange, String> {
        let bubble = self.bubble(id)?.clone();
        let size = bubble.diameter(self.narrow(), self.state.workspace.layout.bubbles.show_sliders);
        let library = &self.state.color_library;
        let (recent, swatches) = (library.history.len(), library.active_palette().swatches.len());
        match phase {
            ContactPhase::Down => {
                let beads: Vec<_> = self.bubble_beads(&bubble).into_iter().map(|b| b.placement).collect();
                let strip = bead_at(&beads, position).and_then(Bead::strip);
                self.bubble_state.beads = Some(BeadContact { id, strip, start: position, last: position, moved: false });
                Ok(UiChange::default())
            }
            ContactPhase::Move => {
                let Some(mut contact) = self.bubble_state.beads.filter(|c| c.id == id) else { return Ok(UiChange::default()) };
                let slop = self.interaction.touch_policy.slop / self.surface_scale();
                contact.moved |= (position[0] - contact.start[0]).hypot(position[1] - contact.start[1]) > slop;
                let mut regions = 0;
                if let (true, Some(strip)) = (contact.moved, contact.strip) {
                    let limit = bead_scroll_limit(strip, size, if strip == BeadStrip::Recent { recent } else { swatches });
                    let mut scroll = self.bead_scroll(id);
                    let axis = usize::from(strip == BeadStrip::Palette);
                    scroll[axis] = (scroll[axis] + bead_travel(strip, size, contact.last, position)).clamp(0., limit);
                    self.bubble_state.scroll.retain(|(bubble, _)| *bubble != id);
                    self.bubble_state.scroll.push((id, scroll));
                    regions = regions::BUBBLES;
                }
                contact.last = position;
                self.bubble_state.beads = Some(contact);
                Ok(self.changed(regions, false))
            }
            ContactPhase::Up | ContactPhase::Cancel => {
                let Some(contact) = self.bubble_state.beads.take().filter(|c| c.id == id) else { return Ok(UiChange::default()) };
                if contact.moved || phase == ContactPhase::Cancel {
                    if let Some((_, scroll)) = self.bubble_state.scroll.iter_mut().find(|(bubble, _)| *bubble == id) {
                        *scroll = scroll.map(f32::round);
                    }
                    return Ok(self.changed(regions::BUBBLES, false));
                }
                let beads: Vec<_> = self.bubble_beads(&bubble).into_iter().map(|b| b.placement).collect();
                match bead_at(&beads, position) {
                    Some(bead) => self.bead_action(id, bead),
                    None => Ok(UiChange::default()),
                }
            }
        }
    }

    fn bead_action(&mut self, id: u32, bead: Bead) -> Result<UiChange, String> {
        let library = &self.state.color_library;
        let action = match bead {
            Bead::Recent { index } => ColorAction::Definition { color: *library.history.get(index).ok_or("The color is no longer in the history")? },
            Bead::Swatch { index } => ColorAction::Library {
                action: ColorLibraryAction::Use { id: library.active_palette().swatches.get(index).ok_or("The color is no longer in the palette")?.id },
            },
            Bead::Foreground => ColorAction::Select { slot: ColorSlot::Foreground },
            Bead::Background => ColorAction::Select { slot: ColorSlot::Background },
            Bead::Transparent => ColorAction::Select { slot: ColorSlot::Transparent },
            Bead::Palettes => {
                self.bubble_state.pill = (self.bubble_state.pill != Some(id)).then_some(id);
                return Ok(self.changed(regions::BUBBLES, false));
            }
        };
        self.bubble_state.pill = None;
        let mut change = self.dispatch(UiAction::Color { action })?;
        change.regions |= regions::BUBBLES;
        Ok(change)
    }

    fn cycle_palette(&mut self, id: u32, step: i32) -> Result<UiChange, String> {
        self.bubble(id)?;
        let library = &self.state.color_library;
        let count = library.palettes.len() as i32;
        let current = library.palettes.iter().position(|p| p.id == library.active).unwrap_or(0) as i32;
        let next = library.palettes[(current + step).rem_euclid(count.max(1)) as usize].id;
        if let Some((_, scroll)) = self.bubble_state.scroll.iter_mut().find(|(bubble, _)| *bubble == id) {
            scroll[1] = 0.;
        }
        let mut change = self.dispatch(UiAction::Color { action: ColorAction::Library { action: ColorLibraryAction::SelectPalette { id: next } } })?;
        change.regions |= regions::BUBBLES;
        Ok(change)
    }

    pub(crate) fn bubble_palette_menu(&self, id: u32) -> Result<ContextMenu, String> {
        self.bubble(id)?;
        let library = &self.state.color_library;
        let mut rows: Vec<_> = library
            .palettes
            .iter()
            .map(|palette| {
                ContextMenuItem::command(
                    palette.name.clone(),
                    UiAction::Color { action: ColorAction::Library { action: ColorLibraryAction::SelectPalette { id: palette.id } } },
                ).radio(palette.id == library.active)
            })
            .collect();
        rows.push(ContextMenuItem::edit(
            self.localization().text(MessageId::WORKSPACE_BUBBLE_EDIT_PALETTES).to_string(),
            CustomizationAction::SetPanelVisible { panel: Panel::Palettes, visible: true },
        ));
        Ok(ContextMenu { title: self.localization().text(MessageId::WORKSPACE_BUBBLE_PALETTE).to_string(), sections: vec![rows] })
    }

    fn bubble_homing(&self, point: [f32; 2], source: Option<Bounds>, drop_under: DropSurface) -> bool {
        drop_under == DropSurface::Chrome || source.is_some_and(|s| near(s, point, crate::layout::WORKSPACE_PROXIMITY))
    }

    fn grab_source(&self, grab: BubbleGrab, viewport: [f32; 2]) -> Result<(BubbleSource, Option<Bounds>), String> {
        let layout = &self.state.workspace.layout;
        let unavailable = || self.localization().text(MessageId::COMMANDS_UNAVAILABLE_IN_THE_CURRENT_TOOL_OR_EDIT_TARGET).to_string();
        let control = |anchor| layout.anchor_control(anchor).and_then(BubbleSource::for_control).ok_or_else(unavailable);
        Ok(match grab {
            BubbleGrab::Bubble { id } | BubbleGrab::Rim { id } => (self.bubble(id)?.source, None),
            BubbleGrab::Tile { panel: Panel::QuickMenuToolbar(toolbar), tile } => (
                control(DrawerAnchor::Tile { panel: Panel::QuickMenuToolbar(toolbar), tile })?,
                self.quick_menu_current_bounds(viewport),
            ),
            BubbleGrab::Tile { panel, tile } => (
                control(DrawerAnchor::Tile { panel, tile })?,
                self.layout(viewport).groups.iter().find(|g| g.panels.contains(&panel)).map(|g| g.bounds),
            ),
            BubbleGrab::Header { id } => (
                control(DrawerAnchor::Header { id })?,
                Some(Bounds { x: 0., y: 0., width: viewport[0], height: layout.header_presentation.height.max(HEADER_HEIGHT) }),
            ),
            BubbleGrab::Variant { variant } => (BubbleSource::for_variant(variant).ok_or_else(unavailable)?, None),
        })
    }

    fn bubble_grab_quick_menu_control(&self, grab: BubbleGrab) -> Option<ToolbarControl> {
        match grab {
            BubbleGrab::Tile { panel: Panel::QuickMenuToolbar(_), .. } => None,
            BubbleGrab::Tile { panel, tile } => self
                .state
                .workspace
                .layout
                .anchor_control(DrawerAnchor::Tile { panel, tile }),
            BubbleGrab::Header { id } => self
                .state
                .workspace
                .layout
                .anchor_control(DrawerAnchor::Header { id }),
            BubbleGrab::Variant { variant } => BubbleSource::for_variant(variant)?.control(),
            BubbleGrab::Bubble { id } | BubbleGrab::Rim { id } => self.bubble(id).ok()?.source.control(),
        }
    }

    pub(crate) fn cancel_active_bubble_drag(&mut self) -> GateResult<bool> {
        self.state.customization.quick_menu_drag = None;
        let _ = self.quick_menu_restore_pre_drag_tab();
        if self.bubble_state.pending_drag.take().is_some() {
            return Ok(true);
        }
        if self.bubble_state.drag.take().is_some() {
            if let Some(before) = self.bubble_state.drag_desk.take() {
                self.bubble_state.desk.cancel(before);
            }
            self.bubble_state.desk.home(false);
            self.mutate_session(|m| m.workspace_history.cancel(m.workspace))?;
            self.sync_bubbles();
            self.refresh_commands();
            return Ok(true);
        }
        Ok(false)
    }

    pub(crate) fn drag_bubble(&mut self, grab: BubbleGrab, phase: ContactPhase, position: [f32; 2], viewport: [f32; 2], velocity: Option<[f32; 2]>, drop_under: DropSurface) -> GateResult<UiChange> {
        use super::quick_menu_session::{QuickMenuDragOutcome, QuickMenuDropSource};
        valid_viewport(viewport)?;
        if !position.into_iter().all(f32::is_finite) {
            return Err("Invalid drag position".into());
        }
        let qm_source = self
            .quick_menu_is_open()
            .then(|| self.bubble_grab_quick_menu_control(grab))
            .flatten()
            .map(QuickMenuDropSource::ExternalControl);
        let had_overlay = self.state.customization.quick_menu_drag.is_some();
        if phase == ContactPhase::Down {
            if self.bubble_state.moving() || self.workspace_drag.is_some() {
                return Err("Another item is already moving".into());
            }
            let over_qm = match qm_source {
                Some(source) => self.step_quick_menu_drag(source, phase, position, viewport, true, drop_under, |_| Ok(()))? == QuickMenuDragOutcome::OverMenu,
                None => false,
            };
            if !matches!(grab, BubbleGrab::Bubble { .. } | BubbleGrab::Rim { .. })
                && (over_qm || !self.can_take_bubble_over(grab, position, viewport, drop_under))
            {
                self.grab_source(grab, viewport)?;
                self.bubble_state.pending_drag = Some(grab);
                let regions = if self.state.customization.quick_menu_drag.is_some() { regions::CUSTOMIZATION } else { 0 };
                return Ok(self.changed(regions, false));
            }
            return self.lift_bubble(grab, position, viewport, drop_under);
        }
        if phase == ContactPhase::Cancel {
            let had_pre_drag = self.quick_menu.pre_drag_tab.is_some();
            let canceled = self.cancel_active_bubble_drag()?;
            let regions = if canceled { regions::BUBBLES | regions::COMMANDS } else { 0 }
                | if had_overlay || had_pre_drag { regions::CUSTOMIZATION | regions::LAYOUT } else { 0 };
            return Ok(self.changed(regions, false));
        }
        if let Some(pending) = self.bubble_state.pending_drag {
            if pending != grab {
                return Ok(UiChange::default());
            }
        } else if let Some(drag) = self.bubble_state.drag {
            if matches!(grab, BubbleGrab::Bubble { id } | BubbleGrab::Rim { id } if id != drag.id) {
                return Ok(UiChange::default());
            }
        } else {
            return Ok(UiChange::default());
        }
        let mut change = UiChange::default();
        let qm_outcome = match qm_source {
            Some(source) => self.step_quick_menu_drag(source, phase, position, viewport, true, drop_under, |s| {
                s.cancel_active_bubble_drag()?;
                Ok(())
            })?,
            None => {
                self.state.customization.quick_menu_drag = None;
                QuickMenuDragOutcome::Outside(0)
            }
        };
        if let QuickMenuDragOutcome::Dropped(committed) = qm_outcome {
            return Ok(self.changed(regions::BUBBLES | regions::CUSTOMIZATION | regions::COMMANDS | committed, false));
        }
        if let QuickMenuDragOutcome::Outside(restored) = qm_outcome && restored != 0 {
            change = change.merged(self.changed(restored, false));
        }
        let over_qm = qm_outcome == QuickMenuDragOutcome::OverMenu;
        if had_overlay || self.state.customization.quick_menu_drag.is_some() {
            change = change.merged(self.changed(regions::CUSTOMIZATION, false));
        }
        if let Some(pending) = self.bubble_state.pending_drag {
            if !over_qm && matches!(phase, ContactPhase::Move | ContactPhase::Up) && self.can_take_bubble_over(pending, position, viewport, drop_under) {
                self.bubble_state.pending_drag = None;
                change = change.merged(self.lift_bubble(pending, position, viewport, drop_under)?);
            } else {
                if phase == ContactPhase::Up {
                    self.bubble_state.pending_drag = None;
                }
                return Ok(change);
            }
        }
        let Some(drag) = self.bubble_state.drag else { return Ok(change) };
        let exiting = matches!(phase, ContactPhase::Move | ContactPhase::Up) && viewport == drag.viewport
            && (0..2).any(|axis| position[axis] <= EDGE_DISMISS_DISTANCE && position[axis] < drag.position[axis]
                || position[axis] >= viewport[axis] - EDGE_DISMISS_DISTANCE && position[axis] > drag.position[axis]);
        if let Some(drag) = self.bubble_state.drag.as_mut() {
            drag.position = position;
            drag.viewport = viewport;
        }
        let phase = if exiting { ContactPhase::Up } else { phase };
        let center = [position[0] + drag.offset[0], position[1] + drag.offset[1]];
        let present = self.state.workspace.layout.bubbles.get(drag.id).is_some();
        match phase {
            ContactPhase::Move if present => {
                self.bubble_state.desk.drag(center);
                let homing = !over_qm && self.bubble_homing(position, drag.source, drop_under);
                self.bubble_state.desk.home(homing);
                return Ok(change);
            }
            ContactPhase::Up if present => {
                self.bubble_state.drag = None;
                self.bubble_state.drag_desk = None;
                self.bubble_state.desk.home(false);
                if exiting || self.bubble_homing(position, drag.source, drop_under)
                    || drag.pulled && !self.bubble_canvas(viewport).contains(position[0],position[1]) {
                    let source = self.bubble(drag.id)?.source;
                    let before = self.workspace_history.gesture_start().cloned();
                    self.mutate_session(|m| {
                        m.workspace_history.cancel(m.workspace);
                        if let Some(before) = before {
                            m.workspace.layout.bubbles.put_back(|b| b.id == drag.id);
                            m.workspace_history.record_named(before, m.workspace, LayoutChange::Bubble { action: LayoutPanelAction::Deleted, source });
                        }
                    })?;
                    self.bubble_state.desk.release();
                } else {
                    self.bubble_state.desk.drag(center);
                    let viewport = self.bubble_viewport();
                    let settled = self.bubble_state.desk.settled_with_velocity(velocity);
                    self.mutate_session(|m| {
                        for (id, rest) in settled {
                            if let Ok(bubble) = m.workspace.layout.bubbles.get_mut(id) {
                                bubble.place(rest, viewport);
                            }
                        }
                        m.workspace_history.finish(m.workspace);
                    })?;
                    self.bubble_state.desk.release_with_velocity(velocity);
                    if drag.pulled {
                        change = change.merged(self.open_pulled(drag.id)?);
                    }
                }
            }
            _ => {
                self.cancel_active_bubble_drag()?;
                return Ok(change.merged(self.changed(regions::BUBBLES | regions::COMMANDS, false)));
            }
        }
        self.sync_bubbles();
        self.refresh_commands();
        Ok(change.merged(self.changed(regions::BUBBLES | regions::COMMANDS, false)))
    }

    fn open_pulled(&mut self, id: u32) -> GateResult<UiChange> {
        let bubble = self.bubble(id)?.clone();
        match bubble.source.kind() {
            BubbleKind::Dial | BubbleKind::Brush | BubbleKind::Medium => {
                self.close_bubble_parts(None);
                let change = if self.bubble_view(&bubble).selected { UiChange::default() } else { self.select_bubble(&bubble)? };
                if self.bubble_has_sliders() && self.bubble_view(&bubble).selected {
                    self.set_halo(Some(id));
                }
                Ok(change)
            }
            _ => Ok(UiChange::default()),
        }
    }

    fn lift_bubble(&mut self, grab: BubbleGrab, position: [f32; 2], viewport: [f32; 2], drop_under: DropSurface) -> GateResult<UiChange> {
        if self.bubble_state.drag.is_some() || self.workspace_drag.is_some() {
            return Err("Another item is already moving".into());
        }
        let (source, bounds) = self.grab_source(grab, viewport)?;
        let desk = self.bubble_state.desk.clone();
        let existing = match grab {
            BubbleGrab::Bubble { id } | BubbleGrab::Rim { id } => Some(id),
            _ => self.state.workspace.layout.bubbles.find(source).map(|b| b.id),
        };
        let bubble_viewport = self.bubble_viewport();
        let id = self.try_mutate_session(|m| {
            m.workspace_history.begin_named(
                m.workspace,
                LayoutChange::Bubble { action: if existing.is_some() { LayoutPanelAction::Moved } else { LayoutPanelAction::Added }, source },
            );
            match existing {
                Some(id) => Ok(id),
                None => {
                    let id = m.workspace.layout.allocate()?;
                    let mut bubble = ToolBubble::new(id, source, position, bubble_viewport);
                    bubble.options = m.workspace.layout.bubbles.options_for(source);
                    m.workspace.layout.bubbles.bubbles.push(bubble);
                    Ok(id)
                }
            }
        })?;
        let center = match grab {
            BubbleGrab::Bubble { .. } => self.bubble_state.desk.center(id).unwrap_or(position),
            BubbleGrab::Rim { .. } => {
                let center = self.bubble_state.desk.center(id).unwrap_or(position);
                let radius = self.bubble(id)?.diameter(self.narrow(), self.state.workspace.layout.bubbles.show_sliders) * 0.5;
                let away = [position[0] - center[0], position[1] - center[1]];
                let length = away[0].hypot(away[1]).max(1e-3);
                [position[0] - away[0] / length * radius, position[1] - away[1] / length * radius]
            }
            _ => position,
        };
        let pulled = !matches!(grab, BubbleGrab::Bubble { .. } | BubbleGrab::Rim { .. });
        let mut closes = pulled && self.state.customization.drawer.take().is_some();
        if let BubbleGrab::Tile { panel, .. } = grab {
            self.state.customization.column_drawers.retain(|drawer| {
                let source = drawer.panels().any(|p| p == panel);
                closes |= source;
                !source
            });
        }
        self.close_bubble_parts(None);
        if pulled && source.kind() == BubbleKind::Layers {
            self.bubble_state.card = Some(id);
            self.bubble_state.properties = false;
        }
        self.bubble_state.drag_desk = Some(desk);
        self.bubble_state.drag = Some(BubbleDrag { id, offset: [center[0] - position[0], center[1] - position[1]], source: bounds, pulled, position, viewport });
        self.sync_bubbles();
        self.bubble_state.desk.grab(id);
        if matches!(grab, BubbleGrab::Rim { .. }) {
            self.bubble_state.desk.catch_up();
        }
        self.bubble_state.desk.drag(center);
        let homing = self.bubble_homing(position, bounds, drop_under);
        self.bubble_state.desk.home(homing);
        Ok(self.changed(regions::BUBBLES | if closes { regions::CUSTOMIZATION } else { 0 }, false))
    }

    pub(crate) fn bubble_menu(&self, id: u32) -> Result<ContextMenu, String> {
        let bubble = self.bubble(id)?;
        let localization = self.localization();
        let text = |id: MessageId| localization.text(id).to_string();
        let action = |action| UiAction::Bubble { action };
        let options = |label: MessageId, checked: bool, option: BubbleOption| {
            let mut item = ContextMenuItem::command(text(label), action(BubbleAction::Option { id, option }));
            if matches!(option, BubbleOption::Size { .. } | BubbleOption::Full { .. }) { return item.radio(checked); }
            item.selected = Some(checked);
            item
        };
        let o = bubble.options;
        let mut sections = Vec::new();
        let current = (self.state.layer_tools.tool == LayerCanvasTool::Paint).then_some(self.state.brush.preset);
        let view = self.bubble_view(bubble);
        match bubble.source {
            BubbleSource::Control { control: ToolbarControl::Brush { id: brush } } => {
                let resolved = self.state.library_faces.fallback_brush(brush).unwrap_or(brush);
                sections.extend(self.ring_menu(resolved));
            }
            BubbleSource::Control { control: ToolbarControl::Color } => {
                sections.push(self.color_menu_context().history_items(localization));
                sections.push(vec![
                    options(MessageId::WORKSPACE_BUBBLE_RECENT_COLORS, o.recent, BubbleOption::Recent),
                    options(MessageId::WORKSPACE_BUBBLE_PALETTE, o.palette, BubbleOption::Palette),
                    options(MessageId::WORKSPACE_BUBBLE_COLOR_PAIR, o.pair, BubbleOption::Pair),
                ]);
                sections.push(
                    [MessageId::WORKSPACE_SIZE_SMALL, MessageId::WORKSPACE_SIZE_MEDIUM, MessageId::WORKSPACE_SIZE_LARGE]
                        .into_iter()
                        .zip(COLOR_RING_SIZES)
                        .map(|(label, size)| options(label, o.size == size, BubbleOption::Size { size }))
                        .collect(),
                );
            }
            BubbleSource::Control { control: ToolbarControl::ColorPicker } => {
                sections.push(vec![options(MessageId::WORKSPACE_BUBBLE_SWAP_SLIDERS, o.swap, BubbleOption::Swap)]);
            }
            BubbleSource::Control { control: ToolbarControl::Panel { .. } } => {
                sections.push(vec![
                    options(MessageId::WORKSPACE_BUBBLE_SIMPLE, !o.full, BubbleOption::Full { full: false }),
                    options(MessageId::WORKSPACE_BUBBLE_FULL, o.full, BubbleOption::Full { full: true }),
                ]);
                sections.push(vec![options(MessageId::WORKSPACE_BUBBLE_FOLD, o.fold, BubbleOption::Fold)]);
                if self.bubble_state.card == Some(id) {
                    sections.push(vec![ContextMenuItem::command(text(MessageId::COMMON_CLOSE), action(BubbleAction::Close { id }))]);
                }
            }
            BubbleSource::Control { .. } | BubbleSource::Medium { .. }
                if matches!(view.kind, BubbleKind::Dial | BubbleKind::Brush | BubbleKind::Medium) && view.selected =>
            {
                sections.extend(current.and_then(|brush| self.ring_menu(brush)));
            }
            _ => {}
        }
        if matches!(view.kind, BubbleKind::Dial | BubbleKind::Brush | BubbleKind::Medium | BubbleKind::Controls) {
            let mut item = ContextMenuItem::command(text(MessageId::WORKSPACE_SHOW_SLIDERS_MENU), action(BubbleAction::ToggleSliders { id }));
            item.selected = Some(self.state.workspace.layout.bubbles.show_sliders);
            sections.push(vec![item]);
        }
        sections.push(vec![ContextMenuItem::command(text(MessageId::WORKSPACE_BUBBLE_PUT_BACK), action(BubbleAction::PutBack { id }))]);
        let title = self.tool_name(bubble, &view).unwrap_or(view.label);
        sections[0].insert(0, ContextMenuItem::heading(&title));
        Ok(ContextMenu { title, sections })
    }

    fn tool_name(&self, bubble: &ToolBubble, view: &BubbleView) -> Option<String> {
        let brush = |id: u32| self.tools.label(id, self.localization()).map(|label| label.to_string());
        match (view.kind, bubble.source) {
            (BubbleKind::Medium, BubbleSource::Medium { group }) => self
                .tools
                .brush_for_set_in(&self.state.library_faces.resolved, crate::brush_library::SetKey::Builtin(group))
                .and_then(brush),
            (BubbleKind::Medium, BubbleSource::Control { control: ToolbarControl::BrushSet { set } }) => self
                .tools
                .brush_for_set_in(&self.state.library_faces.resolved, set)
                .and_then(brush),
            (BubbleKind::Dial, BubbleSource::Control { control }) => match self.group_variant(control.tool_group_in(self.state.workspace.layout.fixed_settings())?) {
                ToolVariant::BrushGroup { group } => self
                    .tools
                    .brush_for_set_in(&self.state.library_faces.resolved, crate::brush_library::SetKey::Builtin(group))
                    .and_then(brush),
                ToolVariant::BrushSet { set } => self
                    .tools
                    .brush_for_set_in(&self.state.library_faces.resolved, set)
                    .and_then(brush),
                ToolVariant::BrushPreset { id } => self.state.library_faces.fallback_brush(id).and_then(brush),
                variant => Some(variant.label_in(&self.state)),
            },
            _ => None,
        }
    }

    fn ring_menu(&self, brush: u32) -> Option<Vec<ContextMenuItem>> {
        let snapshot = self.tools.brush(brush).ok()?;
        let base = self.tools.base_id(brush);
        let controls = tool_settings::controls(base, &snapshot, self.localization());
        let (applicable, offers) = (tool_settings::applicable(base, &snapshot, self.localization()), tool_settings::Offers::of(base, &snapshot));
        let shown: Vec<_> = self.ring_settings(brush, &snapshot, &controls, |id| tool_settings::shown(&applicable, id).cloned()).into_iter().map(|c| c.id).collect();
        let count = self.saved_ring(brush).map_or(shown.len(), |saved| saved.len());
        let rows = applicable
            .iter()
            .filter(|c| shown.contains(&c.id) || tool_settings::shown(&controls, c.id).is_some() && offers.has(c.id))
            .map(|c| {
                let on = shown.contains(&c.id);
                let mut item = ContextMenuItem::command(
                    c.label.to_string(),
                    UiAction::Bubble { action: BubbleAction::ToggleRingSetting { brush, setting: c.id.into() } },
                );
                item.icon = Some(format!("layer-{}-symbolic", tool_setting_icon(c.id)).into());
                item.selected = Some(on);
                item.enabled = on || count < MAX_RING_SETTINGS;
                item
            })
            .collect();
        Some(rows)
    }
}

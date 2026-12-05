use ctk::a11y::labeled_button;
use ctk::widget::slider::slider_thumb_offset;
use ctk::{
    Checkbox, Effect, Interaction, PointerPhase, SegmentedControl, SegmentedItem, SliderCatalog,
    SliderGroup, Update, hash_key,
};
use ctk_scene::{CursorIcon, Radii, Rect, TransformId};
use layer_core::{EffectValue, GradientDefinition};
use layer_ui::{
    Axis, ColorSlot, CommandId, DrawerAnchor, Edge, Localizer, MessageId, Panel,
    PanelScrollMeasurement, SliderBookmark, ToolOption, ToolOptionsStyle, ToolSlotId, ToolVariant,
    ToolbarControl, ToolbarNumericBinding, UiAction, UiSnapshot, tool_choice_localized,
    tool_options_layout, tool_setting_icon,
};
use layer_ui_kit::components::brush_slider::{
    BrushSliderEvent, BrushSliderGeometry, BrushSliderPreviewSpec, BrushSliderState,
    BrushWedgeSlider, paint_brush_slider_preview,
};
use layer_ui_kit::components::controls::{
    ToolbarColorPairSpec, ToolbarTileStyledSpec, paint_toolbar_color_pair, paint_toolbar_divider,
    paint_toolbar_option_compact_number, paint_toolbar_option_slider, paint_toolbar_tile_styled,
};
use layer_ui_kit::components::number_row::RangeSliderRow;
use layer_ui_kit::components::surface::grip_dots;
use layer_ui_kit::metrics::panel::DEFAULT_MEASURE_HEIGHT;
use layer_ui_kit::metrics::toolbar::*;
use layer_ui_kit::{CapyCheckbox, CapyClass, CapySlider, bounds_to_rect};

use crate::SliderId;
use crate::a11y::{panel_slug, slider_node_id, toolbar_tile_node_id};
use crate::inventory::ElementKind;
use crate::panel_ctx::{PanelContentContext, resolve_slider_fill_and_text};
use crate::panels::{
    AppIntent, AppSliderGroup, PanelDeps, PanelEvent, PanelMeasureContext, PanelModule, PanelPart,
    PanelPartKey, dispatch_standard_panel_event, handle_action_button_pointer,
    handle_slider_group_pointer, srgb_from_rgb_color,
};
use crate::targets::A11yBinding;

const POLICY_SLIDER_DEFAULT_STRETCH_MULT: f32 = 4.0;
const POLICY_PREVIEW_VIEWPORT_FALLBACK: [f32; 2] = [1280.0, 800.0];

pub const TOOLBAR_DEPS: PanelDeps = PanelDeps::COMMANDS
    .union(PanelDeps::BRUSH_STATE)
    .union(PanelDeps::BRUSH_COLORS)
    .union(PanelDeps::BRUSH_TOOL_SETTINGS)
    .union(PanelDeps::BRUSH_TOOL_OPTIONS);

#[derive(Clone, Debug)]
struct ActiveBrushTile {
    slider_id: SliderId,
    tx: TransformId,
    track: Rect,
    vertical: bool,
    control: ToolbarControl,
}

pub struct ToolbarPanel {
    panel: Panel,
    pub(crate) sliders: AppSliderGroup,
    brush_slider: BrushSliderState,
    active_brush_tile: Option<ActiveBrushTile>,
    pressed_tile: Option<(u32, Rect)>,
    extra_rev: u64,
}

impl ToolbarPanel {
    pub fn new(panel: Panel) -> Self {
        let sliders = SliderGroup::with_filter(|id| {
            matches!(
                id,
                SliderId::ToolbarSize(_) | SliderId::ToolbarStrength(_) | SliderId::ToolSetting(_)
            )
        });
        Self {
            panel,
            sliders,
            brush_slider: BrushSliderState::new(),
            active_brush_tile: None,
            pressed_tile: None,
            extra_rev: 0,
        }
    }

    pub(crate) fn extra_revision(&self) -> u64 {
        self.extra_rev
    }

    pub(crate) fn has_extra_interaction(&self) -> bool {
        self.brush_slider.is_dragging() || self.pressed_tile.is_some()
    }

    fn bump_rev(&mut self) {
        self.extra_rev = self.extra_rev.wrapping_add(1);
    }

    fn brush_action(control: ToolbarControl, value: f32) -> UiAction {
        match control.slider() {
            Some(ToolbarNumericBinding::BrushStrength) => UiAction::SetBrushStrength { value },
            _ => UiAction::SetToolSetting { id: "size".into(), value },
        }
    }
}

impl PanelModule for ToolbarPanel {
    fn panel(&self) -> Panel { self.panel }
    fn deps(&self) -> PanelDeps { TOOLBAR_DEPS }

    fn measure(&self, _ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        (DEFAULT_MEASURE_HEIGHT, None)
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        let (Some(layout), Some(group)) = (ctx.layout, ctx.group) else { return };
        let Some(tile_layout) = &group.tiles else { return };
        let Ok(config) = layout.panel(group.active) else { return };
        let pres = tile_layout.presentation;
        let radius = pres.tile_corner_radius;
        let icon_sz = pres.tile_icon_size as f32;
        let has_grip = tile_layout.grip.is_some();
        let drawer_edge = open_drawer_edge(ctx.snapshot, group.active, group.axis, group.bounds, body);
        let mut tiles = Vec::new();
        let mut preview_target = None;

        for (tile, tb) in config.tiles().iter().zip(tile_layout.tiles.iter()) {
            let r = Rect::new(body.x + tb.x, body.y + tb.y, tb.width, tb.height);
            if r.is_empty() { continue; }
            if tile.control == ToolbarControl::Divider {
                paint_toolbar_divider(&mut ctx.paint, ctx.theme, r, group.axis == Axis::Vertical);
                continue;
            }
            if let ToolbarControl::ToolOptions { style } = tile.control {
                let more = paint_toolbar_tool_options(ctx, group.active, tile.id, style, group.axis, r);
                if let Some(m_r) = more { tiles.push((m_r, tile.id, tile.control)); }
                continue;
            }
            if let Some(binding) = tile.control.slider() {
                let (slider_id, value, fill, geom) = paint_brush_wedge_tile(
                    ctx, tile.id, tile.control, binding, group.axis, pres.tile_style,
                    tile.slider_style, has_grip, r,
                );
                if self.brush_slider.contact().is_some_and(|c| c.tile_id == tile.id) {
                    let handle = geom.thumb_rect_at(fill);
                    preview_target = Some((tile.id, tile.control, binding, value, handle, body));
                }
                let _ = slider_id;
                continue;
            }
            let cmd = match tile.control {
                ToolbarControl::Command { command } => {
                    ctx.snapshot.commands.iter().find(|c| c.id == command)
                }
                _ => None,
            };
            let selected = match tile.control {
                ToolbarControl::Brush { id } => ctx.snapshot.brush.brush.preset == id,
                _ => cmd.is_some_and(|c| c.selected),
            };
            let disabled = cmd.is_some_and(|c| !c.enabled);
            let tile_drawer_edge = drawer_edge.filter(|_| is_tile_drawer_open(ctx.snapshot, group.active, tile.id));
            let part = PanelPart::ToolbarTile { tile_id: tile.id, control: tile.control };
            let tile_node = ctx.scoped_node(toolbar_tile_node_id(group.active, tile.id));
            let state = ctx.interaction_for(&part, Some(tile_node))
                .with(Interaction::SELECTED, selected)
                .with(Interaction::DISABLED, disabled);
            if tile.control == ToolbarControl::Color {
                let colors = &ctx.snapshot.brush.colors;
                let sw_r = paint_toolbar_color_pair(
                    &mut ctx.paint,
                    ctx.theme,
                    ToolbarColorPairSpec {
                        rect: r,
                        radius,
                        icon_size: icon_sz,
                        state,
                        drawer_edge: tile_drawer_edge,
                        foreground: srgb_from_rgb_color(colors.foreground),
                        background: srgb_from_rgb_color(colors.background),
                        background_active: colors.slot == ColorSlot::Background,
                    },
                );
                ctx.record(ElementKind::Button, r, Some("color"));
                ctx.record(ElementKind::CustomDrawing, sw_r, None);
            } else {
                let icon = tile.control.icon();
                let label_text = (pres.tile_label_lines > 0).then(|| {
                    toolbar_tile_label(tile.control, ctx.snapshot, &ctx.snapshot.settings.localization)
                });
                let spec = ToolbarTileStyledSpec {
                    rect: r,
                    radius,
                    icon,
                    icon_size: icon_sz,
                    state,
                    has_variants: tile.control.has_variants(),
                    drawer_edge: tile_drawer_edge,
                    label: label_text.as_deref(),
                    label_lines: pres.tile_label_lines,
                    label_bold: pres.tile_label_bold,
                };
                let (icon_r, badge_r, label_r) = paint_toolbar_tile_styled(&mut ctx.paint, ctx.theme, spec);
                ctx.record(ElementKind::Button, r, Some(icon));
                ctx.record(ElementKind::Icon, icon_r, Some(icon));
                if let Some(lr) = label_r {
                    ctx.record(ElementKind::TextRun, lr, label_text.as_deref());
                }
                if let Some(tri_r) = badge_r {
                    ctx.record(ElementKind::Icon, tri_r, Some("layer-tool-group-symbolic"));
                }
            }
            let interactive_tile = !disabled || tile.control.has_variants();
            if ctx.interactive() {
                let cursor = if interactive_tile { CursorIcon::Pointer } else { CursorIcon::Default };
                ctx.push_part_cursor(r, cursor, part);
                tiles.push((r, tile.id, tile.control));
            }
        }

        let (snapshot, slug) = (ctx.snapshot, panel_slug(group.active));
        for (rect, tile_id, control) in tiles {
            let tile_node = ctx.scoped_node(toolbar_tile_node_id(group.active, tile_id));
            ctx.bind_a11y(tile_node, A11yBinding::ToolbarTile { panel: group.active, tile_id });
            ctx.declare(None, tile_node, || {
                let label = toolbar_tile_label(control, snapshot, &snapshot.settings.localization);
                labeled_button(format!("tile-{slug}-{tile_id}"), label, rect)
            });
        }
        if let Some(grip) = tile_layout.grip {
            let gr = Rect::new(body.x + grip.x, body.y + grip.y, grip.width, grip.height);
            if !gr.is_empty() {
                grip_dots(&mut ctx.paint, ctx.theme, gr, group.axis == Axis::Vertical);
                let part = PanelPart::TileGrip {
                    group: group.id, panel: group.active, tx: ctx.paint.transform,
                };
                ctx.push_part_cursor(gr, CursorIcon::Grab, part);
            }
        }
        if let Some((tile_id, control, binding, value, handle_rect, strip_rect)) = preview_target {
            let preset = ctx.snapshot.brush.brush.preset;
            let swatch = ctx.shared.brush_swatches.get(&preset).copied();
            if swatch.is_none() && !ctx.requested_brush_swatches.contains(&preset) {
                ctx.requested_brush_swatches.push(preset);
            }
            let bookmarks = slider_bookmarks_for(ctx.snapshot, binding, value);
            let bookmarked = bookmarks.iter().any(|b| b.selected);
            let bm_key = hash_key((9u8, tile_id));
            let bm_state = ctx.interaction_for_action(bm_key, None);
            let vp = Rect::new(
                0.0, 0.0,
                ctx.visible_clip.max_x().max(POLICY_PREVIEW_VIEWPORT_FALLBACK[0]),
                ctx.visible_clip.max_y().max(POLICY_PREVIEW_VIEWPORT_FALLBACK[1]),
            );
            if let Some(pl) = paint_brush_slider_preview(
                &mut ctx.paint,
                ctx.theme,
                &BrushSliderPreviewSpec {
                    control,
                    tile_style: pres.tile_style,
                    axis: group.axis,
                    value,
                    handle_rect,
                    strip_rect,
                    viewport: vp,
                    swatch_texture: swatch,
                    bookmarked,
                    bookmark_state: bm_state,
                    localizer: &ctx.snapshot.settings.localization,
                },
            ) {
                ctx.push_action_hit(pl.bookmark_rect, bm_key, UiAction::ToggleSliderBookmark { control });
            }
        }
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        match event {
            PanelEvent::Pointer { event, part, hit_rect, ctx } => {
                if let Some(u) = self.handle_brush_slider_pointer(event, part, hit_rect, ctx) {
                    return u;
                }
                if let Some(r) = handle_slider_group_pointer(&mut self.sliders, event, part, hit_rect, ctx) {
                    return r;
                }
                if let Some(u) = self.handle_tile_pointer(event, part, hit_rect) {
                    return u;
                }
                if event.phase == PointerPhase::Down && self.brush_slider.dismiss_preview() {
                    self.bump_rev();
                }
                handle_action_button_pointer(event, part)
            }
            PanelEvent::Cancel => {
                self.pressed_tile = None;
                self.active_brush_tile = None;
                let mut u = dispatch_standard_panel_event(None, Some(&mut self.sliders), PanelEvent::Cancel);
                if let BrushSliderEvent::Cancelled { .. } = self.brush_slider.cancel() {
                    self.bump_rev();
                    u.rebuild = true;
                }
                u
            }
            other => dispatch_standard_panel_event(None, Some(&mut self.sliders), other),
        }
    }
}

impl ToolbarPanel {
    fn handle_tile_pointer(
        &mut self,
        event: &ctk::PointerEvent,
        part: Option<&PanelPart>,
        hit_rect: Rect,
    ) -> Option<Update<AppIntent>> {
        match event.phase {
            PointerPhase::Down => {
                let Some(PanelPart::ToolbarTile { tile_id, .. }) = part else { return None };
                if self.brush_slider.dismiss_preview() {
                    self.bump_rev();
                }
                self.pressed_tile = Some((*tile_id, hit_rect));
                Some(Update::consumed().with_capture())
            }
            PointerPhase::Move => self.pressed_tile.map(|_| Update::consumed()),
            PointerPhase::Up => {
                let (tile_id, rect) = self.pressed_tile.take()?;
                let mut upd = Update::consumed().with_release();
                if rect.contains(event.pos) {
                    upd.push_intent(AppIntent::Ui(UiAction::ActivateTile {
                        panel: self.panel,
                        tile: tile_id,
                    }));
                }
                Some(upd)
            }
            PointerPhase::Cancel | PointerPhase::Leave => {
                self.pressed_tile.take()?;
                Some(Update::consumed().with_release())
            }
        }
    }

    fn handle_brush_slider_pointer(
        &mut self,
        event: &ctk::PointerEvent,
        part: Option<&PanelPart>,
        hit_rect: Rect,
        ctx: &mut crate::panels::PanelEventCtx<'_>,
    ) -> Option<Update<AppIntent>> {
        match event.phase {
            PointerPhase::Down => {
                let Some(PanelPart::Slider { id, tx, track_offset, vertical, numeric, value }) = part else {
                    return None;
                };
                let (tile_id, control) = match id {
                    SliderId::ToolbarSize(t) => (*t, ToolbarControl::BrushSizeSlider),
                    SliderId::ToolbarStrength(t) => (*t, ToolbarControl::BrushStrengthSlider),
                    _ => return None,
                };
                let track = track_offset.translate(hit_rect.x, hit_rect.y);
                let fill = resolve_slider_fill_and_text(numeric, *value).0;
                let cross = if *vertical { hit_rect.width } else { hit_rect.height };
                let geom = BrushSliderGeometry {
                    cap_rect: Rect::ZERO,
                    track_rect: hit_rect,
                    travel_rect: track,
                    show_value: false,
                    stretch_distance: cross * POLICY_SLIDER_DEFAULT_STRETCH_MULT,
                    vertical: *vertical,
                    scale: layer_ui::toolbar_slider_scale(cross),
                };
                self.brush_slider.begin(tile_id, control, event.pos, *value, fill, hit_rect, hit_rect, geom);
                self.active_brush_tile = Some(ActiveBrushTile {
                    slider_id: id.clone(),
                    tx: *tx,
                    track,
                    vertical: *vertical,
                    control,
                });
                self.bump_rev();
                Some(Update::consumed().with_capture().with_rebuild())
            }
            PointerPhase::Move => {
                let active = self.active_brush_tile.clone()?;
                let ev = self.brush_slider.move_pointer(event.pos, event.viewport);
                let mut upd = Update::consumed();
                if let BrushSliderEvent::Updated { value, fill, .. } = ev {
                    let msg = AppIntent::Ui(Self::brush_action(active.control, value));
                    let offset = slider_thumb_offset(active.track, active.vertical, fill);
                    let mut set = self.sliders.set_value(active.slider_id, value, None, msg);
                    set.push_effect(Effect::OverrideTransform(active.tx, offset));
                    upd.merge(set);
                    self.bump_rev();
                }
                Some(upd)
            }
            PointerPhase::Up => {
                let active = self.active_brush_tile.take()?;
                let binding = active.control.slider()?;
                let (bm_vals, loc) = match ctx.snapshot {
                    Some(snap) => (
                        bookmark_values_for(snap, binding),
                        snap.settings.localization.clone(),
                    ),
                    None => (Vec::new(), Localizer::shared(layer_ui::UiLanguage::English)),
                };
                let ev = self.brush_slider.release(event.pos, event.viewport, &bm_vals, &loc);
                let mut upd = Update::consumed().with_release().with_rebuild();
                if let BrushSliderEvent::Updated { value, fill, .. } = ev {
                    let seq = ctx.alloc_action_seq();
                    let msg = AppIntent::Ui(Self::brush_action(active.control, value));
                    let offset = slider_thumb_offset(active.track, active.vertical, fill);
                    let mut set = self.sliders.set_value(active.slider_id, value, Some(seq), msg);
                    set.push_effect(Effect::OverrideTransform(active.tx, offset));
                    upd.merge(set);
                }
                self.bump_rev();
                Some(upd)
            }
            PointerPhase::Cancel | PointerPhase::Leave => {
                let active = self.active_brush_tile.take()?;
                let ev = self.brush_slider.cancel();
                let mut upd = Update::consumed().with_release().with_effect(Effect::ClearOverride(active.tx)).with_rebuild();
                if let BrushSliderEvent::Cancelled { origin_value } = ev {
                    let msg = AppIntent::Ui(Self::brush_action(active.control, origin_value));
                    upd.merge(self.sliders.set_value(active.slider_id, origin_value, Some(ctx.alloc_action_seq()), msg));
                }
                self.bump_rev();
                Some(upd)
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_brush_wedge_tile(
    ctx: &mut PanelContentContext<'_>,
    tile_id: u32,
    control: ToolbarControl,
    binding: ToolbarNumericBinding,
    axis: Axis,
    tile_style: layer_ui::TileStyle,
    slider_style: layer_ui::ToolbarSliderStyle,
    has_grip: bool,
    rect: Rect,
) -> (SliderId, f32, f32, BrushSliderGeometry) {
    let numeric = binding.numeric();
    let brush = &ctx.snapshot.brush;
    let find = |ids: &[&str], fb: f32| {
        brush.tool_settings.iter().find(|s| ids.contains(&s.id)).map_or(fb, |s| s.value)
    };
    let (slider_id, base) = match binding {
        ToolbarNumericBinding::BrushSize => (SliderId::ToolbarSize(tile_id), find(&["size"], brush.brush.diameter)),
        ToolbarNumericBinding::BrushStrength => {
            (SliderId::ToolbarStrength(tile_id), find(&["flow", "strength"], brush.brush.opacity))
        }
    };
    let value = ctx.slider_value(&slider_id, base);
    let fill = resolve_slider_fill_and_text(&numeric, value).0;
    let value_only = numeric.compact_value(f64::from(value));
    let compact = numeric.compact_text(f64::from(value));
    let loc = &ctx.snapshot.settings.localization;
    let title = loc.text(if binding == ToolbarNumericBinding::BrushSize {
        MessageId::TOOL_CONTROL_GROUP_SIZE
    } else {
        binding.label()
    });
    let node = ctx.scoped_node(slider_node_id(ctx.panel, &slider_id));
    let state = ctx.interaction_for_part(&PanelPartKey::Slider(slider_id.clone()), Some(node));
    let cap_key = hash_key((7u8, tile_id));
    let cap_state = ctx.interaction_for_action(cap_key, None);
    let geom = BrushSliderGeometry::compute(rect, axis, tile_style, slider_style, has_grip);
    let thumb_tx = ctx.slider_thumb(&slider_id, geom.travel_rect, geom.vertical, fill);
    let bookmarks = slider_bookmarks_for(ctx.snapshot, binding, value);
    let widget = BrushWedgeSlider {
        binding,
        rect,
        axis,
        tile_style,
        slider_style,
        grip: has_grip,
        fill,
        value_text: value_only.as_str(),
        unit: numeric.unit.as_str(),
        title: title.as_ref(),
        bookmarks: &bookmarks,
        thumb_transform: thumb_tx,
        state,
        cap_state,
    };
    let geom = widget.paint(&mut ctx.paint, ctx.theme);
    ctx.record(ElementKind::Slider, rect, Some(compact.as_str()));
    let _ = control;
    ctx.bind_slider(slider_id.clone(), thumb_tx, geom.travel_rect, geom.vertical, Some(rect), &numeric, value);
    (slider_id, value, fill, geom)
}

fn is_tile_drawer_open(snap: &UiSnapshot, panel: Panel, tile_id: u32) -> bool {
    let matches_anchor = |a: &DrawerAnchor| matches!(a, DrawerAnchor::Tile { panel: p, tile: t } if *p == panel && *t == tile_id);
    snap.customization.drawer.as_ref().is_some_and(|d| matches_anchor(&d.anchor))
        || snap.customization.column_drawers.iter().any(|d| matches_anchor(&d.anchor))
}

fn open_drawer_edge(
    snap: &UiSnapshot,
    panel: Panel,
    axis: Axis,
    group_bounds: layer_ui::Bounds,
    body: Rect,
) -> Option<Edge> {
    let has_any = snap.customization.drawer.as_ref().is_some_and(|d| matches!(d.anchor, DrawerAnchor::Tile { panel: p, .. } if p == panel))
        || snap.customization.column_drawers.iter().any(|d| matches!(d.anchor, DrawerAnchor::Tile { panel: p, .. } if p == panel));
    if !has_any {
        return None;
    }
    Some(if axis == Axis::Vertical {
        if group_bounds.x < body.width * 2.0 { Edge::Right } else { Edge::Left }
    } else if group_bounds.y < body.height * 2.0 {
        Edge::Bottom
    } else {
        Edge::Top
    })
}

fn bookmark_values_for(snap: &UiSnapshot, binding: ToolbarNumericBinding) -> Vec<f32> {
    let key = snap.brush.brush.preset.to_string();
    snap.settings
        .settings
        .slider_bookmarks
        .get(&key)
        .map_or_else(Vec::new, |marks| marks.values(&binding).to_vec())
}

fn slider_bookmarks_for(
    snap: &UiSnapshot,
    binding: ToolbarNumericBinding,
    current: f32,
) -> Vec<SliderBookmark> {
    let key = snap.brush.brush.preset.to_string();
    snap.settings
        .settings
        .slider_bookmarks
        .get(&key)
        .map_or_else(Vec::new, |marks| marks.view(&binding, Some(current)))
}

fn next_choice_action(items: &[layer_ui::ToolSetItem]) -> Option<UiAction> {
    let enabled: Vec<usize> = items.iter().enumerate().filter(|(_, i)| i.enabled).map(|(idx, _)| idx).collect();
    if enabled.is_empty() {
        return None;
    }
    let cur_pos = enabled.iter().position(|&idx| items[idx].selected).unwrap_or(0);
    let next_idx = enabled[(cur_pos + 1) % enabled.len()];
    Some(items[next_idx].action.clone())
}

fn paint_toolbar_tool_options(
    ctx: &mut PanelContentContext<'_>, panel: Panel, tile_id: u32,
    style: ToolOptionsStyle, axis: Axis, rect: Rect,
) -> Option<Rect> {
    let (options, m) = (&ctx.snapshot.brush.tool_options, ctx.theme.metrics);
    let (tile_size, vertical) = (m.tile_size, axis == Axis::Vertical);
    let row_h = rect.height.min(tile_size);
    let btn_sz = if vertical { [rect.width.min(tile_size), tile_size] } else { [tile_size, row_h] };
    let sizes: Vec<[f32; 2]> = options.iter().map(|opt| match opt {
        ToolOption::Numeric(_) if vertical || !style.sliders => [rect.width.min(tile_size), tile_size],
        ToolOption::Numeric(s) => {
            let lw = if style.text {
                (s.label.len() as f32 * OPTION_LABEL_CHAR_WIDTH + OPTION_LABEL_PAD_MEASURE)
                    .clamp(OPTION_LABEL_MIN_MEASURE, OPTION_LABEL_MAX_MEASURE)
            } else { OPTION_ICON_ONLY_LABEL_WIDTH };
            [lw + OPTION_SLIDER_WIDTH + OPTION_VALUE_RESERVE, row_h]
        }
        ToolOption::Range { .. } if vertical => [rect.width.min(tile_size), tile_size],
        ToolOption::Range { .. } => [OPTION_DROPDOWN_WIDTH + OPTION_COMPACT_WIDTH, row_h],
        ToolOption::Choice { segmented: true, items, .. } if vertical => {
            [rect.width.min(tile_size), (items.len().clamp(1, 6) as f32 * OPTION_SEG_ITEM_WIDTH).max(tile_size)]
        }
        ToolOption::Choice { segmented: true, items, .. } => {
            [items.len().clamp(1, 6) as f32 * OPTION_SEG_ITEM_WIDTH + OPTION_SEG_PAD, row_h]
        }
        ToolOption::Choice { .. } => [OPTION_DROPDOWN_WIDTH, row_h],
        ToolOption::Checklist { items, .. } => {
            [(items.len().max(1) as f32 * OPTION_DROPDOWN_WIDTH).min(rect.width), row_h]
        }
        ToolOption::Gradient(_) => [OPTION_DROPDOWN_WIDTH, row_h],
        ToolOption::Action { state, .. } => [
            (state.label.len() as f32 * OPTION_ACTION_CHAR_WIDTH + OPTION_ACTION_PAD)
                .clamp(tile_size, OPTION_ACTION_MAX_WIDTH), row_h,
        ],
    }).collect();
    let fitted = tool_options_layout(rect.width, rect.height, axis, &sizes, btn_sz, m.spacing.sm);
    let slot_r = |r: Rect, min_h: f32| Rect::new(r.x, r.y + m.spacing.sm, r.width, (r.height - m.spacing.lg).max(min_h));

    for (opt_idx, (opt, slot)) in options.iter().zip(fitted.fields.iter()).enumerate() {
        let Some(bounds) = slot else { continue };
        let r = bounds_to_rect(*bounds).translate(rect.x, rect.y);
        match opt {
            ToolOption::Numeric(setting) => {
                let slider_id = SliderId::ToolSetting(setting.id);
                let value = ctx.slider_value(&slider_id, setting.value);
                let (fill, text) = resolve_slider_fill_and_text(&setting.numeric, value);
                let snode = ctx.scoped_node(slider_node_id(ctx.panel, &slider_id));
                let state = ctx.interaction_for_part(&PanelPartKey::Slider(slider_id.clone()), Some(snode));
                if vertical || !style.sliders {
                    let compact = setting.numeric.compact_text(f64::from(value));
                    let thumb_tx = ctx.slider_thumb(&slider_id, r, vertical, fill);
                    paint_toolbar_option_compact_number(
                        &mut ctx.paint, ctx.theme, r, tool_setting_icon(setting.id), compact.as_str(), state,
                    );
                    ctx.record(ElementKind::Slider, r, Some(compact.as_str()));
                    ctx.bind_slider(slider_id, thumb_tx, r, vertical, Some(r), &setting.numeric, value);
                } else {
                    let lw = if style.text {
                        let max_lw = (r.width * OPTION_LABEL_MAX_RATIO).max(OPTION_LABEL_MIN_PAINT);
                        (setting.label.len() as f32 * OPTION_LABEL_CHAR_WIDTH + OPTION_LABEL_PAD_PAINT)
                            .clamp(OPTION_LABEL_MIN_PAINT, max_lw)
                    } else { 0.0 };
                    let track_h = ctx.theme.slider_style(CapySlider::ToolbarOption, ctx.paint.tone, state).track_height;
                    let track_r = Rect::new(
                        r.x + lw + m.spacing.sm, r.y + (r.height - track_h) * 0.5,
                        (r.width - lw - OPTION_VALUE_RESERVE).max(OPTION_TRACK_MIN_WIDTH), track_h,
                    );
                    let thumb_tx = ctx.slider_thumb(&slider_id, track_r, false, fill);
                    let label_opt = style.text.then_some(setting.label.as_ref());
                    let layout = paint_toolbar_option_slider(
                        &mut ctx.paint, ctx.theme, r, label_opt, lw, text.as_str(), thumb_tx, state,
                    );
                    if let Some(lr) = layout.label_rect { ctx.record(ElementKind::TextRun, lr, label_opt); }
                    ctx.record(ElementKind::Slider, layout.track_rect, None);
                    ctx.record(ElementKind::TextRun, layout.value_rect, Some(text.as_str()));
                    let hit = Rect::new(layout.track_rect.x, r.y, layout.track_rect.width, r.height);
                    ctx.bind_slider(slider_id, thumb_tx, layout.track_rect, false, Some(hit), &setting.numeric, value);
                }
            }
            ToolOption::Range { label, bounds: [lo, hi], .. } => {
                let lo_val = ctx.slider_value(&SliderId::ToolSetting(lo.id), lo.value);
                let hi_val = ctx.slider_value(&SliderId::ToolSetting(hi.id), hi.value);
                let (lo_fill, lo_text) = resolve_slider_fill_and_text(&lo.numeric, lo_val);
                let (hi_fill, hi_text) = resolve_slider_fill_and_text(&hi.numeric, hi_val);
                let readout = format!("{lo_text}–{hi_text}");
                if vertical {
                    let key = hash_key((5u8, tile_id, opt_idx));
                    let state = ctx.action_state(key, true);
                    paint_toolbar_option_compact_number(
                        &mut ctx.paint, ctx.theme, r, tool_setting_icon(lo.id), readout.as_str(), state,
                    );
                } else {
                    let key = hash_key((5u8, tile_id, opt_idx));
                    let state = ctx.action_state(key, true);
                    let layout = RangeSliderRow {
                        rect: r,
                        label: label.as_ref(),
                        readout: readout.as_str(),
                        low: lo_fill,
                        high: hi_fill,
                        active_handle: None,
                        focused_handle: None,
                        state,
                    }
                    .paint(&mut ctx.paint, ctx.theme);
                    let lo_id = SliderId::ToolSetting(lo.id);
                    let lo_tx = ctx.slider_thumb(&lo_id, layout.slider.track_rect, false, lo_fill);
                    ctx.bind_slider(lo_id, lo_tx, layout.slider.track_rect, false, Some(layout.slider_rect), &lo.numeric, lo_val);
                }
                ctx.record(ElementKind::Slider, r, Some(readout.as_str()));
            }
            ToolOption::Choice { segmented: true, items, .. } => {
                let seg_r = if vertical { r } else { slot_r(r, OPTION_SEG_MIN_SIZE) };
                ctx.record(ElementKind::Segmented, seg_r, None);
                let stack_vertical = vertical && items.len() > 1 && seg_r.height > seg_r.width;
                let seg_items: Vec<SegmentedItem<'_>> = items.iter().enumerate().map(|(i, item)| {
                    let icon = (!item.icon.is_empty()).then_some(item.icon);
                    SegmentedItem {
                        label: icon.is_none().then_some(item.label.as_ref()),
                        icon,
                        selected: item.selected,
                        state: ctx.action_state(hash_key((1u8, tile_id, opt_idx, i)), item.enabled),
                    }
                }).collect();
                let mut rects = Vec::with_capacity(items.len());
                SegmentedControl { class: CapyClass, rect: seg_r, items: &seg_items }
                    .paint_linked(&mut ctx.paint, ctx.theme, stack_vertical, |idx, br, _| rects.push((idx, br)));
                for (idx, br) in rects {
                    let item = &items[idx];
                    ctx.record(ElementKind::Toggle, br, None);
                    if !item.icon.is_empty() {
                        ctx.record(ElementKind::Icon, br, Some(item.icon));
                    }
                    if item.enabled {
                        ctx.push_action_hit(br, hash_key((1u8, tile_id, opt_idx, idx)), item.action.clone());
                    }
                }
            }
            ToolOption::Choice { items, .. } => {
                let sel = items.iter().find(|i| i.selected).or_else(|| items.first());
                let key = hash_key((3u8, tile_id, opt_idx));
                let action = next_choice_action(items).map(|a| (key, a));
                let icon = sel.filter(|i| !i.icon.is_empty()).map(|i| i.icon);
                ctx.menu_button(slot_r(r, OPTION_BTN_MIN_HEIGHT), icon, sel.map_or("", |i| i.label.as_ref()), action);
            }
            ToolOption::Checklist { items, .. } => {
                let count = items.len().max(1);
                let cell_w = (r.width / count as f32).max(OPTION_SEG_MIN_SIZE);
                for (i, item) in items.iter().enumerate() {
                    let cr = Rect::new(r.x + i as f32 * cell_w, r.y, cell_w, r.height);
                    let key = hash_key((4u8, tile_id, opt_idx, i));
                    let state = ctx.action_state(key, item.enabled);
                    Checkbox {
                        class: CapyCheckbox::Compact,
                        rect: cr,
                        checked: item.selected,
                        label: Some(item.label.as_ref()),
                        state,
                    }
                    .paint(&mut ctx.paint, ctx.theme);
                    ctx.record(ElementKind::Toggle, cr, Some(item.label.as_ref()));
                    if item.enabled {
                        ctx.push_action_hit(cr, key, item.action.clone());
                    }
                }
            }
            ToolOption::Gradient(control) => {
                let bar_r = slot_r(r, OPTION_BTN_MIN_HEIGHT);
                let def_grad = GradientDefinition::default();
                let grad = match &control.value { EffectValue::Gradient(g) => g, _ => &def_grad };
                ctx.gradient_bar(bar_r, Radii::uniform(m.radius.control), grad, None);
                ctx.record(ElementKind::CustomDrawing, bar_r, None);
            }
            ToolOption::Action { state, checkable } => {
                let (br, key) = (slot_r(r, OPTION_BTN_MIN_HEIGHT), hash_key((2u8, tile_id, opt_idx)));
                if *checkable && state.icon.is_none() {
                    let cb_state = ctx.action_state(key, state.enabled);
                    Checkbox {
                        class: CapyCheckbox::Compact,
                        rect: br,
                        checked: state.selected,
                        label: Some(state.label.as_ref()),
                        state: cb_state,
                    }
                    .paint(&mut ctx.paint, ctx.theme);
                    ctx.record(ElementKind::Toggle, br, Some(state.label.as_ref()));
                } else {
                    let btn_state = ctx.action_state(key, state.enabled)
                        .with(Interaction::SELECTED, state.selected);
                    ctx.control_button(br, state.label.as_ref(), true, btn_state);
                }
                if state.enabled { ctx.push_action_hit(br, key, UiAction::Invoke { command: state.id }); }
            }
        }
    }

    let more_r = bounds_to_rect(fitted.more).translate(rect.x, rect.y);
    if more_r.is_empty() { return None; }
    let part = PanelPart::ToolbarTile { tile_id, control: ToolbarControl::ToolOptions { style } };
    let more_node = ctx.scoped_node(toolbar_tile_node_id(panel, tile_id));
    let more_state = ctx.interaction_for(&part, Some(more_node));
    ctx.icon_button(ElementKind::Button, more_r, m.radius.control, "layer-more-symbolic", m.icon.md, more_state, false);
    ctx.push_part_cursor(more_r, CursorIcon::Pointer, part)
}

fn command_label(cmd: CommandId, snap: &UiSnapshot, loc: &Localizer) -> String {
    snap.commands.iter().find(|c| c.id == cmd).map(|c| c.label.to_string())
        .unwrap_or_else(|| cmd.localized_label(loc).to_string())
}

fn command_tooltip(cmd: CommandId, snap: &UiSnapshot, loc: &Localizer) -> String {
    if let Some(c) = snap.commands.iter().find(|c| c.id == cmd) {
        if !c.tooltip.is_empty() { return c.tooltip.clone(); }
        if !c.shortcut.is_empty() { return format!("{} ({})", c.label, c.shortcut); }
        return c.label.to_string();
    }
    cmd.localized_label(loc).to_string()
}

fn active_slot_variant(slot: ToolSlotId, snap: &UiSnapshot) -> ToolVariant {
    let variants = slot.variants();
    variants.iter().copied().find(|&v| match v {
        ToolVariant::BrushPreset { id } => snap.brush.brush.preset == id,
        ToolVariant::Command { command } => snap.commands.iter().any(|c| c.id == command && c.selected),
        _ => false,
    }).unwrap_or(variants[0])
}

pub(crate) fn toolbar_tile_label(ctrl: ToolbarControl, snap: &UiSnapshot, loc: &Localizer) -> String {
    match ctrl {
        ToolbarControl::Command { command } => command_label(command, snap, loc),
        ToolbarControl::ToolSlot { slot } => match active_slot_variant(slot, snap) {
            ToolVariant::Command { command } => command_label(command, snap, loc),
            ToolVariant::BrushGroup { group } => group.localized_label(loc).to_string(),
            ToolVariant::BrushPreset { id } => {
                tool_choice_localized(ToolbarControl::Brush { id }, loc).label
            }
            v => v.command().localized_label(loc).to_string(),
        },
        other => tool_choice_localized(other, loc).label,
    }
}

pub(crate) fn toolbar_tile_tooltip(ctrl: ToolbarControl, snap: &UiSnapshot, loc: &Localizer) -> String {
    match ctrl {
        ToolbarControl::Command { command } => command_tooltip(command, snap, loc),
        ToolbarControl::ToolSlot { slot } => match active_slot_variant(slot, snap) {
            ToolVariant::Command { command } => command_tooltip(command, snap, loc),
            _ => toolbar_tile_label(ctrl, snap, loc),
        },
        other => toolbar_tile_label(other, snap, loc),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ctk::{MouseButton, PointerEvent};

    #[test]
    fn toolbar_tile_activates_on_release_inside_only() {
        let mut panel = ToolbarPanel::new(Panel::Toolbar);
        let tile = PanelPart::ToolbarTile { tile_id: 7, control: ToolbarControl::Color };
        let rect = Rect::new(10.0, 10.0, 36.0, 36.0);

        let down = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [20.0, 20.0], [800.0, 600.0], 1);
        let u_down = panel.handle_tile_pointer(&down, Some(&tile), rect).unwrap();
        assert!(u_down.consumed && !u_down.has_intents());

        let up_outside = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [200.0, 200.0], [800.0, 600.0], 2);
        let u_out = panel.handle_tile_pointer(&up_outside, Some(&tile), rect).unwrap();
        assert!(!u_out.has_intents());

        let _ = panel.handle_tile_pointer(&down, Some(&tile), rect);
        let up_inside = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [24.0, 24.0], [800.0, 600.0], 3);
        let u_in = panel.handle_tile_pointer(&up_inside, Some(&tile), rect).unwrap();
        assert!(u_in.has_intents());
    }

    #[test]
    fn next_choice_action_cycles_enabled_items() {
        let items = vec![
            layer_ui::ToolSetItem {
                enabled: true, disabled_reason: None, label: "A".into(), icon: "",
                action: UiAction::Invoke { command: CommandId::SelectionNew },
                tap_action: None, selected: true, preview: None, changed: false,
            },
            layer_ui::ToolSetItem {
                enabled: false, disabled_reason: None, label: "B".into(), icon: "",
                action: UiAction::Invoke { command: CommandId::SelectionAdd },
                tap_action: None, selected: false, preview: None, changed: false,
            },
            layer_ui::ToolSetItem {
                enabled: true, disabled_reason: None, label: "C".into(), icon: "",
                action: UiAction::Invoke { command: CommandId::SelectionSubtract },
                tap_action: None, selected: false, preview: None, changed: false,
            },
        ];
        assert_eq!(
            next_choice_action(&items),
            Some(UiAction::Invoke { command: CommandId::SelectionSubtract }),
        );
    }

    #[test]
    fn extract_bookmark_field_reads_size_and_strength_bookmarks() {
        let mut s = layer_ui::UiSession::blank_localized(
            TestRenderer,
            [800, 600],
            layer_ui::Platform::Gtk,
            Localizer::shared(layer_ui::UiLanguage::English),
        )
        .unwrap();
        s.dispatch(UiAction::ToggleSliderBookmark { control: ToolbarControl::BrushSizeSlider }).unwrap();
        let snap = UiSnapshot::from_state(
            s.state(),
            layer_ui::UiChange { revision: s.state().revision, regions: layer_ui::regions::ALL, ..Default::default() },
            0,
        );
        let vals = bookmark_values_for(&snap, ToolbarNumericBinding::BrushSize);
        assert_eq!(vals.len(), 1);
    }

    #[derive(Default)]
    struct TestRenderer;
    impl layer_render::CanvasRenderer for TestRenderer {
        type Error = std::io::Error;
        fn wet_status(&mut self) -> layer_render::WetStatus { Default::default() }
        fn end_wash(&mut self, _: layer_core::SourceTarget, _: layer_core::raster::RasterIdentity) {}
        fn set_display_rate(&mut self, _: u32) {}
        fn resize_surface(&mut self, _: u32, _: u32) -> Result<(), Self::Error> { Ok(()) }
        fn prepare_asset(&mut self, _: &layer_core::AssetId, _: layer_render::HostImage<'_>) -> Result<(), Self::Error> { Ok(()) }
        fn release_asset(&mut self, _: &layer_core::AssetId) {}
        fn submit(&mut self, _: layer_render::FramePacket<'_>) -> Result<(), Self::Error> { Ok(()) }
    }
}

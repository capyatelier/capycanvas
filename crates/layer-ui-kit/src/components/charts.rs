use ctk::{Border, Interaction, PaintCtx, RingArcSpec, SegmentedControl, SegmentedItem, Separator, ToggleSwitch, visible_rows};
use ctk_scene::{
    Color, Edges, FillStyle, GradientStop, GradientStops, IconId, PolylineVertex, Radii, Rect,
    ShapeKind, StrokeAlign, TextAlign, TextTruncate,
};
use layer_core::color::hdr::SdrRendition;
use layer_ui::parameter_pad::ParameterDialGeometry;
use layer_ui::proof_panel::{SDR_READOUT_ICONS, sdr_pad_values, sdr_tone_pad};
use layer_ui::{
    AdjustmentChoice, ColorShape, LayerPropertiesView, Localizer, MessageId, Meter, MeterTone, PropertyKind, StatsView,
    TRANSPARENCY_CHECKER_CELL, TileStyle, brush_size_presets,
};

use crate::CapyMetrics;
use crate::color_shaders::{ColorControlKind, color_control_cmd};
use crate::metrics::{adjustments as am, panel as pm, properties as prm, sizes as sm, stats as stm};
use crate::theme::{CapyClass, CapySeparator, CapyTheme};

pub const SWATCH_TILE_RADIUS: f32 = 4.0;
pub const PALETTE_TILE_INSET: f32 = 3.0;
pub const SWATCH_FG_HALO: f32 = 3.0;
pub const SWATCH_BG_HALO: f32 = 1.0;
pub const CATEGORY_HEADING_HEIGHT: f32 = 24.0;
pub const CATEGORY_HEADING_MARGIN_TOP: f32 = 8.0;
pub const STATS_FRAME_BUDGET_MS: f32 = 1000.0 / 120.0;
pub const STATS_SECTION_HEADER_HEIGHT: f32 = 22.0;
pub const STATS_CHIP_HEIGHT: f32 = 16.0;
pub const PROOF_SEGMENTED_HEIGHT: f32 = 26.0;
pub const ADJUSTMENTS_CATEGORY_ROW_HEIGHT: f32 = 26.0;

fn circle_rect(cx: f32, cy: f32, radius: f32) -> Rect {
    Rect::new(cx - radius, cy - radius, radius * 2.0, radius * 2.0)
}

fn push_color_control<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    rect: Rect,
    kind: ColorControlKind,
    params: [f32; 12],
) {
    ctx.push_cmd(color_control_cmd(rect, kind, params, ctx.transform, ctx.clip, ctx.effect));
}

pub struct HdrSwatchTileSpec {
    pub rect: Rect,
    pub radii: Radii,
    pub shape: ShapeKind,
    pub linear_rgba: Option<[f32; 4]>,
    pub transparent_checker: bool,
    pub headroom: f32,
    pub rendition: SdrRendition,
    pub halo_width: f32,
    pub selected: bool,
    pub selected_outline: bool,
    pub state: Interaction,
}

impl HdrSwatchTileSpec {
    #[allow(clippy::too_many_arguments)]
    pub fn circle(
        rect: Rect,
        linear_rgba: Option<[f32; 4]>,
        transparent_checker: bool,
        headroom: f32,
        rendition: SdrRendition,
        halo_width: f32,
        selected: bool,
        state: Interaction,
    ) -> Self {
        Self {
            rect,
            radii: Radii::uniform(rect.width.min(rect.height) * 0.5),
            shape: ShapeKind::Circle,
            linear_rgba,
            transparent_checker,
            headroom: if transparent_checker { 0.0 } else { headroom },
            rendition,
            halo_width,
            selected,
            selected_outline: true,
            state,
        }
    }

    pub fn tile(
        rect: Rect,
        linear_rgba: Option<[f32; 4]>,
        headroom: f32,
        rendition: SdrRendition,
        selected: bool,
        selected_outline: bool,
        state: Interaction,
    ) -> Self {
        Self {
            rect,
            radii: Radii::uniform(SWATCH_TILE_RADIUS),
            shape: ShapeKind::Squircle,
            linear_rgba,
            transparent_checker: false,
            headroom,
            rendition,
            halo_width: 0.0,
            selected,
            selected_outline,
            state,
        }
    }
}

pub fn hdr_headroom(is_float: bool, preview_sdr: bool, display_headroom: f32) -> f32 {
    if !is_float { 0.0 } else if preview_sdr { 1.0 } else { display_headroom.max(1.0) }
}

pub fn snap_rect_inward(r: Rect, scale: f32) -> Rect {
    let s = scale.max(1.0);
    let (x0, y0) = ((r.x * s).ceil() / s, (r.y * s).ceil() / s);
    let (x1, y1) = ((r.max_x() * s).floor() / s, (r.max_y() * s).floor() / s);
    Rect::new(x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0))
}

pub fn properties_control_height(kind: &PropertyKind, m: &CapyMetrics) -> f32 {
    match kind {
        PropertyKind::Number { .. } => prm::NUMBER_ROW_HEIGHT + m.spacing.sm,
        PropertyKind::Curve => prm::CURVE_ROW_HEIGHT,
        PropertyKind::Gradient => super::controls::gradient_editor_height(m),
        _ => m.control_height + m.spacing.md,
    }
}

pub fn properties_content_height(props: &LayerPropertiesView, m: &CapyMetrics, action_rows: usize) -> f32 {
    let row_step = m.control_height + m.spacing.md;
    let has_type = !props.layer_type.is_empty() || props.add_filter.is_some();
    let mut h = prm::TITLE_ROW_HEIGHT + row_step * (usize::from(has_type) + action_rows) as f32;
    let mut last_sec: Option<&str> = None;
    for c in &props.controls {
        if let Some(sec) = c.section.as_deref() && last_sec != Some(sec) {
            last_sec = Some(sec);
            h += prm::SECTION_HEIGHT;
        }
        h += properties_control_height(&c.kind, m);
    }
    h + prm::CONTENT_BOTTOM_PAD
}

#[derive(Clone, Copy)]
enum StatsSlot { Metric(usize), Plot, Divider, Heading, MemoryMetric(usize), MemoryMeter(usize), Recording }

fn visit_stats_slots(stats: Option<&StatsView>, m: &CapyMetrics, rect: Rect, mut visit: impl FnMut(Rect, StatsSlot)) -> f32 {
    let (rows, memory_rows, chart_after) = stats.map_or((3, 0, 2), |s| {
        (s.rows.len(), s.memory.rows.len(), s.chart_after_rows.min(s.rows.len()))
    });
    let mut y = rect.y;
    let mut row = |height, gap, slot| {
        visit(Rect::new(rect.x, y, rect.width, height), slot);
        y += height + gap;
    };
    for idx in 0..=rows {
        if idx == chart_after { row(stm::PLOT_HEIGHT, m.spacing.md, StatsSlot::Plot); }
        if idx < rows { row(stm::ROW_HEIGHT, 0.0, StatsSlot::Metric(idx)); }
    }
    let divider_gap = pm::SEPARATOR_STEP - m.spacing.separator;
    row(m.spacing.separator, divider_gap, StatsSlot::Divider);
    row(STATS_SECTION_HEADER_HEIGHT, m.spacing.xs, StatsSlot::Heading);
    for idx in 0..memory_rows {
        row(m.typography.label.line_height, 0.0, StatsSlot::MemoryMetric(idx));
        row(stm::MEM_BAR_HEIGHT, m.spacing.md, StatsSlot::MemoryMeter(idx));
    }
    row(m.spacing.separator, divider_gap, StatsSlot::Divider);
    row(m.control_height, m.spacing.md, StatsSlot::Recording);
    y - rect.y
}

pub fn stats_content_height(stats: Option<&StatsView>, m: &CapyMetrics) -> f32 {
    visit_stats_slots(stats, m, Rect::ZERO, |_, _| {})
}

static SIZE_PRESETS: std::sync::LazyLock<Vec<layer_ui::BrushSizePreset>> =
    std::sync::LazyLock::new(|| brush_size_presets().collect());

pub struct BrushSizeGrid {
    columns: usize,
    tile: [f32; 2],
    gap: f32,
    top: f32,
    rows: usize,
}

impl BrushSizeGrid {
    pub fn new(width: f32, slider: bool, presets: bool, metrics: &CapyMetrics) -> Self {
        let text = metrics.typography.body;
        let label_width = if presets {
            thread_local! {
                static WIDTH: std::cell::Cell<Option<(u64, ctk::style::TypeStyle, f32)>> = const { std::cell::Cell::new(None) };
            }
            let epoch = ctk::style::text_measure::font_epoch();
            WIDTH.with(|cache| {
                if let Some((e, style, width)) = cache.get() && (e, style) == (epoch, text) { return width; }
                let width = SIZE_PRESETS.iter()
                    .map(|preset| super::controls::measure_text_width_shared(&preset.label, text))
                    .fold(0.0, f32::max).ceil();
                cache.set(Some((epoch, text, width)));
                width
            })
        } else { 0.0 };
        let tile = layer_ui::brush_size_tile([label_width, text.line_height]);
        let gap = TileStyle::Small.gap();
        let columns = ((width + gap) / (tile[0] + gap)).floor().max(1.0) as usize;
        let rows = if presets { SIZE_PRESETS.len().div_ceil(columns) } else { 0 };
        let top = if slider { sm::SLIDER_HEIGHT + if presets { metrics.spacing.md } else { 0.0 } } else { 0.0 };
        Self { columns, tile, gap, top, rows }
    }

    pub fn height(&self) -> f32 {
        self.top + self.rows as f32 * self.tile[1] + self.rows.saturating_sub(1) as f32 * self.gap
    }

    pub fn visible(&self, viewport: Rect, scroll_y: f32) -> impl Iterator<Item = (usize, &'static layer_ui::BrushSizePreset, Rect)> + '_ {
        let stride = self.tile[1] + self.gap;
        let rows = visible_rows(self.rows, scroll_y - self.top, viewport.height, stride);
        let start = (rows.start * self.columns).min(SIZE_PRESETS.len());
        let end = (rows.end * self.columns).min(SIZE_PRESETS.len());
        SIZE_PRESETS[start..end].iter().enumerate().map(move |(i, preset)| {
            let i = start + i;
            let x = viewport.x + (i % self.columns) as f32 * (self.tile[0] + self.gap);
            let y = viewport.y + self.top + (i / self.columns) as f32 * stride;
            (i, preset, Rect::new(x, y, self.tile[0].min(viewport.width), self.tile[1]))
        })
    }
}

pub fn palette_slot_at(viewport: Rect, pitch: f32, columns: usize, swatch_count: usize, scroll_y: f32, pos: [f32; 2]) -> usize {
    let p = pitch.max(1.0);
    let col = (((pos[0] - viewport.x) / p).floor().max(0.0) as usize).min(columns.saturating_sub(1));
    let row = ((pos[1] - viewport.y + scroll_y) / p).floor().max(0.0) as usize;
    (row * columns + col).min(swatch_count)
}

pub fn palette_visible_rows(offset_y: f32, vp_height: f32, pitch: f32, total_rows: usize) -> std::ops::Range<usize> {
    visible_rows(total_rows, offset_y, vp_height, pitch)
}

pub struct PalettePanelRects {
    pub x: f32,
    pub inner_w: f32,
    pub hist_y: f32,
    pub sep1_y: f32,
    pub scroll_vp: Rect,
    pub sep2_y: f32,
    pub sel_r: Rect,
    pub name_r: Rect,
}

impl PalettePanelRects {
    pub fn compute(body: Rect, hist_rows: usize, pitch: f32, gap: f32, cell_h: f32, m: &CapyMetrics) -> Self {
        let pad = m.spacing.panel_inset;
        let (x, inner_w) = (body.x + pad, (body.width - pad * 2.0).max(crate::metrics::palettes::MIN_INNER_WIDTH));
        let hist_y = body.y + pad;
        let sep1_y = hist_y + hist_rows as f32 * pitch - gap + m.spacing.md;
        let scroll_y = sep1_y + pm::SEPARATOR_STEP;
        let scroll_vp = Rect::new(x, scroll_y, inner_w, (body.max_y() - scroll_y - (m.control_height + m.spacing.xl) - pad).max(cell_h));
        let sep2_y = scroll_vp.max_y() + m.spacing.sm;
        let foot_y = sep2_y + m.spacing.pad_compact;
        let sel_w = (inner_w * crate::metrics::palettes::SELECTOR_WIDTH_RATIO).max(crate::metrics::palettes::SELECTOR_MIN_WIDTH);
        let sel_r = Rect::new(x, foot_y, sel_w, m.control_height);
        let info_x = sel_r.max_x() + m.spacing.md;
        let name_r = Rect::new(info_x, foot_y, (body.max_x() - pad - info_x).max(crate::metrics::palettes::INFO_MIN_WIDTH), m.control_height);
        Self { x, inner_w, hist_y, sep1_y, scroll_vp, sep2_y, sel_r, name_r }
    }
}

pub enum StatsRecord<'a> { Text(&'a str), Drawing, Button }

pub fn paint_stats_panel<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect,
    stats: Option<&StatsView>, loc: &Localizer, mut record: impl FnMut(Rect, StatsRecord<'_>),
) {
    let samples = stats.map_or(&[][..], |s| s.samples.as_slice());
    let budget = stats.map_or(STATS_FRAME_BUDGET_MS, |s| if s.budget_ms > 0.0 { s.budget_ms } else { STATS_FRAME_BUDGET_MS });
    let fallback = [("CPU · ms", "—"), ("GPU · ms", "—"), ("FPS", "—")];
    let memory_title = loc.text(MessageId::DIAGNOSTICS_MEMORY_TITLE);
    visit_stats_slots(stats, &theme.metrics, rect, |r, slot| match slot {
        StatsSlot::Metric(idx) => {
            let (label, value) = stats.map_or_else(|| fallback[idx], |s| (s.rows[idx].label.as_str(), s.rows[idx].value.as_str()));
            let text = paint_stats_metric_row(ctx, theme, r, label, value, None, false);
            record(text, StatsRecord::Text(value));
        }
        StatsSlot::Plot => {
            paint_stats_plot_card(ctx, theme, r, samples, budget);
            record(r, StatsRecord::Drawing);
        }
        StatsSlot::Divider => Separator { class: CapySeparator::Border, rect: r }.paint(ctx, theme),
        StatsSlot::Heading => {
            let title = stats.map(|s| s.memory.title.as_str()).filter(|t| !t.is_empty()).unwrap_or(memory_title.as_ref());
            let chip = stats.and_then(|s| s.memory.chip.as_ref()).map(|ch| (ch.label.as_ref(), ch.warning));
            if let Some(text) = paint_stats_section_header(ctx, theme, r, title, chip) {
                record(text, StatsRecord::Text(title));
            }
        }
        StatsSlot::MemoryMetric(idx) => {
            let row = &stats.unwrap().memory.rows[idx];
            let chip = row.chip.as_ref().map(|ch| (ch.label.as_ref(), ch.warning));
            let text = paint_stats_metric_row(ctx, theme, r, &row.label, &row.value, chip, row.warning);
            record(text, StatsRecord::Text(&row.value));
        }
        StatsSlot::MemoryMeter(idx) => {
            if let Some(meter) = &stats.unwrap().memory.rows[idx].meter {
                paint_stats_memory_bar(ctx, theme, r, meter);
                record(r, StatsRecord::Drawing);
            }
        }
        StatsSlot::Recording => {
            let label = loc.text(MessageId::NATIVE_COLOR_STROKE_RECORDING);
            let text = crate::components::controls::paint_control_button(ctx, theme, r, label.as_ref(), false, Interaction::DISABLED);
            record(r, StatsRecord::Button);
            record(text, StatsRecord::Text(label.as_ref()));
        }
    });
}

pub fn properties_toggle_rect(right: f32, y: f32, m: &CapyMetrics) -> Rect {
    Rect::new(right - m.prop_toggle_width, y + (m.control_height - m.prop_toggle_height) * 0.5, m.prop_toggle_width, m.prop_toggle_height)
}

pub fn properties_swatch_rect(right: f32, y: f32, m: &CapyMetrics) -> Rect {
    Rect::new(right - prm::SWATCH_WIDTH, y + m.spacing.xs, prm::SWATCH_WIDTH, m.control_height - m.spacing.sm)
}



pub fn proof_measured_height(inner_width: f32, mode: layer_ui::ProofMode, m: &CapyMetrics) -> f32 {
    let body_h = match mode {
        layer_ui::ProofMode::Off => m.typography.label.line_height + m.spacing.md,
        layer_ui::ProofMode::Sdr => inner_width.clamp(crate::metrics::proof::DIAL_MIN, crate::metrics::proof::DIAL_MAX) + crate::metrics::proof::MEASURE_SLIDERS_EXTRA,
        layer_ui::ProofMode::Print => m.control_height * 2.0 + m.spacing.lg * 2.0,
    };
    m.spacing.panel_inset * 2.0 + PROOF_SEGMENTED_HEIGHT + m.spacing.sm + body_h
}

#[allow(clippy::too_many_arguments)]
pub fn paint_color_wheel_markers<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    wheel_r: Rect,
    colors: &layer_ui::ColorState,
    hue: f32,
    def_lin: [f32; 4],
    headroom: f32,
    rendition: SdrRendition,
) {
    let Some(geom) = layer_ui::ColorWheelGeometry::new(wheel_r.width) else { return };
    let mr = geom.marker_radius();
    let (hp, hs) = (colors.wheel_hue_marker(&geom, hue), colors.wheel_hue_color_in(hue, layer_core::color::RgbSpace::Srgb));
    let dec = |v: f32| layer_core::color::RgbSpace::Srgb.decode(f64::from(v)) as f32;
    paint_color_marker(ctx, theme, [wheel_r.x + hp[0], wheel_r.y + hp[1]], mr, [dec(hs[0]), dec(hs[1]), dec(hs[2]), 1.0], 0.0, rendition);
    let fp = colors.wheel_marker(&geom);
    paint_color_marker(ctx, theme, [wheel_r.x + fp[0], wheel_r.y + fp[1]], mr, [def_lin[0], def_lin[1], def_lin[2], 1.0], headroom, rendition);
}

pub fn paint_color_wheel<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect,
    colors: &layer_ui::ColorState, headroom: f32, rendition: SdrRendition,
) {
    let hue = colors.wheel_components()[0];
    let shape = match colors.shape { ColorShape::Circle => 0., ColorShape::Square => 1., ColorShape::Triangle => 2. };
    let ok = layer_ui::okhsv_hue_parameters(colors.rgb_space(), hue);
    let gain = if headroom > 0. { colors.hdr_intensity().exp2() } else { 1. };
    paint_color_wheel_cmd(ctx, rect, [hue, shape, gain, headroom, ok[0], ok[1], ok[2], ok[3], rendition.exposure, rendition.headroom, 1., 0.]);
    let def = colors.definition();
    let linear = def.linear_in(layer_core::color::RgbSpace::Srgb).unwrap_or(def.rgba);
    paint_color_wheel_markers(ctx, theme, rect, colors, hue, linear, headroom, rendition);
}

#[allow(clippy::too_many_arguments)]
pub fn paint_color_hdr_arc_overlay<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    stage_r: Rect,
    body_r: Rect,
    edit_reserve: f32,
    range: [f32; 2],
    ev: f32,
    base: [f32; 4],
    headroom: f32,
    rendition: SdrRendition,
) -> Option<(Rect, String)> {
    let arc = layer_ui::HdrIntensityArc::new(stage_r.width)?;
    let m = &theme.metrics;
    let pad = m.spacing.panel_inset;
    let shift = if headroom > 0.0 && headroom <= 1.0 { rendition.exposure } else { 0.0 };
    paint_hdr_arc_cmd(ctx, stage_r, [
        base[0], base[1], base[2], range[0] + shift, range[1] + shift, arc.radius, arc.width,
        arc.end_angle(), arc.center[0], arc.center[1], headroom, rendition.headroom,
    ]);
    let tick = arc.zero_tick(range);
    paint_hdr_zero_tick_segment(ctx, theme, [stage_r.x + tick[0][0], stage_r.y + tick[0][1]], [stage_r.x + tick[1][0], stage_r.y + tick[1][1]]);
    let pt = arc.point(((ev - range[0]) / (range[1] - range[0]).max(0.0001)).clamp(0.0, 1.0));
    let g = ev.exp2();
    paint_color_marker(ctx, theme, [stage_r.x + pt[0], stage_r.y + pt[1]], arc.marker_radius, [base[0] * g, base[1] * g, base[2] * g, 1.0], headroom, rendition);
    let ev_text = format!("{ev:+.2} EV");
    let lh = m.typography.caption.line_height;
    let cap_y = (stage_r.y + arc.center[1] + arc.radius + arc.width * 0.5 + crate::metrics::color::HDR_CAPTION_GAP)
        .min(body_r.max_y() - lh - edit_reserve);
    let ev_r = Rect::new(body_r.x + pad, cap_y, (body_r.width - pad * 2.0).max(12.0), lh);
    paint_hdr_ev_caption(ctx, theme, ev_r, &ev_text);
    Some((ev_r, ev_text))
}

pub fn paint_proof_mode_segmented<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    labels: &[&str],
    selected_idx: usize,
    states: &[Interaction],
) -> Vec<Rect> {
    let items: Vec<SegmentedItem<'_>> = labels.iter().enumerate().map(|(i, &label)| SegmentedItem {
        label: Some(label),
        icon: None,
        selected: selected_idx == i,
        state: states.get(i).copied().unwrap_or_default(),
    }).collect();
    let mut rects = vec![Rect::ZERO; items.len()];
    SegmentedControl { class: CapyClass, rect, items: &items }.paint_linked(ctx, theme, false, |i, r, _| {
        if let Some(slot) = rects.get_mut(i) { *slot = r; }
    });
    rects
}

#[allow(clippy::too_many_arguments)]
pub fn paint_proof_print_body<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    origin_x: f32,
    content_y: f32,
    avail_w: f32,
    profile_label: &str,
    profile_value: &str,
    profile_state: Interaction,
    gamut_label: &str,
    gamut_on: bool,
    gamut_state: Interaction,
) -> (Rect, Rect) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let mut y = content_y + m.spacing.xs;
    let label_w = (avail_w * 0.36).clamp(44.0, 88.0);
    let text_off = (m.control_height - m.typography.label.line_height) * 0.5;
    ctx.declare(Rect::new(origin_x, y + text_off, label_w, m.typography.label.line_height))
        .text(profile_label, m.typography.body, c.text, TextAlign::Start)
        .text_truncate(TextTruncate::Ellipsis)
        .max_lines(Some(1))
        .finish();
    let btn_x = origin_x + label_w + m.spacing.sm;
    let prof_r = Rect::new(btn_x, y, (origin_x + avail_w - btn_x).max(40.0), m.control_height);
    let disabled = profile_state.contains(Interaction::DISABLED);
    let fill = if disabled {
        c.native_control_fill.with_alpha(0.45)
    } else if profile_state.contains(Interaction::PRESSED) {
        c.control_active
    } else if profile_state.contains(Interaction::HOVER) {
        c.control_hover
    } else {
        c.native_control_fill
    };
    let ink = if disabled { c.secondary_text.with_alpha(0.45) } else { c.text };
    ctx.declare(prof_r)
        .fill(fill)
        .radius(m.radius.control)
        .shape(ShapeKind::Squircle)
        .finish();
    ctx.declare(Rect::new(prof_r.x + m.spacing.sm, prof_r.y + text_off, (prof_r.width - m.spacing.sm * 2.0).max(0.0), m.typography.label.line_height))
        .text(profile_value, m.typography.label, ink, TextAlign::Start)
        .text_truncate(TextTruncate::Ellipsis)
        .max_lines(Some(1))
        .finish();

    y += m.control_height + m.spacing.md;
    let row_r = Rect::new(origin_x, y, avail_w, m.control_height);
    let lw = (avail_w - m.prop_toggle_width - m.spacing.sm).max(crate::metrics::proof::MIN_AVAIL_WIDTH);
    ctx.declare(Rect::new(row_r.x, row_r.y + text_off, lw, m.typography.label.line_height))
        .text(gamut_label, m.typography.body, c.text, TextAlign::Start)
        .text_truncate(TextTruncate::Ellipsis)
        .max_lines(Some(1))
        .finish();
    let sw_r = Rect::new(row_r.max_x() - m.prop_toggle_width, row_r.y + (row_r.height - m.prop_toggle_height) * 0.5, m.prop_toggle_width, m.prop_toggle_height);
    ToggleSwitch { class: CapyClass, rect: sw_r, on: gamut_on, state: gamut_state }.paint(ctx, theme);
    (prof_r, sw_r)
}

pub struct AdjustmentsLayout<'a> {
    pub headings: Vec<(f32, &'a str)>,
    pub item_ys: Vec<f32>,
    pub content_height: f32,
}

impl<'a> AdjustmentsLayout<'a> {
    pub fn compute(items: &'a [AdjustmentChoice], show_headings: bool, gap: f32) -> Self {
        let stride = am::ROW_HEIGHT + gap;
        let (mut headings, mut item_ys, mut cur_y, mut last_cat) = (Vec::new(), Vec::with_capacity(items.len()), 0.0_f32, None);
        for (idx, item) in items.iter().enumerate() {
            if show_headings && last_cat != Some(item.category.as_ref()) {
                last_cat = Some(item.category.as_ref());
                if idx > 0 { cur_y += CATEGORY_HEADING_MARGIN_TOP; }
                headings.push((cur_y, item.category_label.as_ref()));
                cur_y += CATEGORY_HEADING_HEIGHT;
            }
            item_ys.push(cur_y);
            cur_y += stride;
        }
        Self { headings, item_ys, content_height: cur_y }
    }
}

pub fn paint_hdr_swatch_tile<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    spec: &HdrSwatchTileSpec,
) {
    let c = &theme.palette;
    if spec.rect.is_empty() {
        return;
    }
    if spec.halo_width > 0.0 {
        ctx.declare(spec.rect)
            .radii(spec.radii)
            .shape(spec.shape)
            .stroke(c.panel_opaque, spec.halo_width, 0.0, StrokeAlign::Outside)
            .finish();
    }
    if spec.transparent_checker {
        ctx.declare(spec.rect)
            .fill_style(FillStyle::checker(5.0, c.checker_light.0, c.checker_dark.0))
            .radii(spec.radii)
            .shape(spec.shape)
            .border(Border::new(c.text.with_alpha(0.12), 1.0))
            .finish();
    } else if let Some(lin) = spec.linear_rgba {
        let is_circle = if spec.shape == ShapeKind::Circle { 1.0 } else { 0.0 };
        let params = [
            lin[0],
            lin[1],
            lin[2],
            lin[3],
            spec.radii.0[0],
            is_circle,
            spec.headroom,
            TRANSPARENCY_CHECKER_CELL,
            spec.rendition.exposure,
            spec.rendition.headroom,
            0.0,
            0.0,
        ];
        push_color_control(ctx, spec.rect, ColorControlKind::HdrSwatch, params);
    } else {
        ctx.declare(spec.rect)
            .fill(c.text.with_alpha(0.05))
            .radii(spec.radii)
            .shape(spec.shape)
            .finish();
    }
    if spec.shape == ShapeKind::Circle {
        let highlighted = (spec.selected && spec.selected_outline)
            || spec.state.contains(Interaction::HOVER)
            || spec.state.contains(Interaction::PRESSED);
        let (rim_color, rim_width) = if highlighted { (c.text, 2.0) } else { (c.text.with_alpha(0.25), 1.0) };
        ctx.declare(spec.rect)
            .radii(spec.radii)
            .shape(ShapeKind::Circle)
            .stroke(rim_color, rim_width, -rim_width, StrokeAlign::Outside)
            .finish();
    } else if spec.selected && spec.selected_outline {
        ctx.declare(spec.rect)
            .radii(spec.radii)
            .shape(spec.shape)
            .stroke(c.accent, 2.0, -2.0, StrokeAlign::Outside)
            .finish();
    } else if spec.state.contains(Interaction::PRESSED) {
        ctx.declare(spec.rect)
            .radii(spec.radii)
            .shape(spec.shape)
            .stroke(c.accent, 2.0, 0.0, StrokeAlign::Inside)
            .finish();
    } else if spec.state.contains(Interaction::HOVER) {
        ctx.declare(spec.rect)
            .radii(spec.radii)
            .shape(spec.shape)
            .stroke(c.text.with_alpha(0.55), 1.5, 0.0, StrokeAlign::Inside)
            .finish();
    }
}

#[allow(clippy::too_many_arguments)]
pub fn paint_palette_swatch_tile<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    linear_rgba: Option<[f32; 4]>,
    headroom: f32,
    rendition: SdrRendition,
    selected: bool,
    state: Interaction,
) {
    if rect.is_empty() { return; }
    let (c, r) = (&theme.palette, Radii::uniform(theme.metrics.radius.control));
    let inner = rect.inset(Edges::all(PALETTE_TILE_INSET));
    if !inner.is_empty() {
        if let Some(lin) = linear_rgba {
            let params = [
                lin[0], lin[1], lin[2], lin[3], r.0[0], 0.0, headroom, TRANSPARENCY_CHECKER_CELL,
                rendition.exposure, rendition.headroom, 0.0, 0.0,
            ];
            push_color_control(ctx, inner, ColorControlKind::HdrSwatch, params);
        } else {
            ctx.declare(inner)
                .fill(c.text.with_alpha(0.05))
                .radii(r)
                .shape(ShapeKind::Squircle)
                .finish();
        }
    }
    if selected {
        ctx.declare(rect).radii(r).shape(ShapeKind::Squircle).stroke(c.accent, 2.0, -2.0, StrokeAlign::Outside).finish();
    } else if state.contains(Interaction::PRESSED) {
        ctx.declare(rect).radii(r).shape(ShapeKind::Squircle).stroke(c.accent, 2.0, 0.0, StrokeAlign::Inside).finish();
    } else if state.contains(Interaction::HOVER) {
        ctx.declare(rect).radii(r).shape(ShapeKind::Squircle).stroke(c.text.with_alpha(0.55), 1.5, 0.0, StrokeAlign::Inside).finish();
    }
}

pub fn paint_palette_add_tile<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    state: Interaction,
) {
    if rect.is_empty() { return; }
    let (c, m) = (&theme.palette, &theme.metrics);
    let inner = rect.inset(Edges::all(PALETTE_TILE_INSET));
    if inner.is_empty() { return; }
    let disabled = state.contains(Interaction::DISABLED);
    let fill = if disabled {
        c.text_input_fill.with_alpha(0.45)
    } else if state.contains(Interaction::PRESSED) {
        c.control_active
    } else if state.contains(Interaction::HOVER) {
        c.control_hover
    } else {
        c.text_input_fill
    };
    let ink = if disabled { c.secondary_text.with_alpha(0.42) } else { c.text };
    ctx.declare(inner)
        .fill(fill)
        .radius(m.radius.control)
        .shape(ShapeKind::Squircle)
        .finish();
    ctx.declare(inner)
        .icon_id(IconId::intern("layer-plus-symbolic"), ink, Some(m.icon.sm))
        .finish();
}

pub fn paint_color_wheel_cmd<T, O>(ctx: &mut PaintCtx<'_, T, O>, rect: Rect, params: [f32; 12]) {
    push_color_control(ctx, rect, ColorControlKind::Wheel, params);
}

pub fn paint_hdr_arc_cmd<T, O>(ctx: &mut PaintCtx<'_, T, O>, rect: Rect, params: [f32; 12]) {
    push_color_control(ctx, rect, ColorControlKind::HdrArc, params);
}

pub fn paint_hdr_zero_tick_segment<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    p0: [f32; 2],
    p1: [f32; 2],
) {
    let col = theme.palette.text.with_alpha(0.75).0;
    ctx.polyline(vec![PolylineVertex::new(p0, 1.0, col), PolylineVertex::new(p1, 1.0, col)], false);
}

pub fn paint_color_marker<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    center: [f32; 2],
    radius: f32,
    linear_rgba: [f32; 4],
    headroom: f32,
    rendition: SdrRendition,
) {
    let fill_r = circle_rect(center[0], center[1], radius);
    let params = [
        linear_rgba[0],
        linear_rgba[1],
        linear_rgba[2],
        linear_rgba[3],
        radius,
        1.0,
        headroom,
        TRANSPARENCY_CHECKER_CELL,
        rendition.exposure,
        rendition.headroom,
        0.0,
        0.0,
    ];
    push_color_control(ctx, fill_r, ColorControlKind::HdrSwatch, params);
    let c = &theme.palette;
    for (outset, color) in [(2.0_f32, c.marker_outer_ring), (1.0, c.marker_inner_ring)] {
        let r = radius + outset;
        ctx.declare(circle_rect(center[0], center[1], r))
            .shape(ShapeKind::Circle)
            .radius(r)
            .border(Border::new(color, 2.0))
            .finish();
    }
}

fn paint_dial_marker<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    center: [f32; 2],
    radius: f32,
) {
    let r = circle_rect(center[0], center[1], radius);
    let radii = Radii::uniform(radius);
    ctx.declare(r)
        .radii(radii)
        .stroke(theme.palette.marker_outer_ring, 3.0, 0.0, StrokeAlign::Center)
        .finish();
    ctx.declare(r)
        .radii(radii)
        .stroke(theme.palette.marker_inner_ring, 1.5, 0.0, StrokeAlign::Center)
        .finish();
}

pub fn paint_color_utility_button<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    icon: &str,
    state: Interaction,
) {
    let c = &theme.palette;
    let disabled = state.contains(Interaction::DISABLED);
    let fill = if disabled {
        Color::TRANSPARENT
    } else if state.contains(Interaction::PRESSED) {
        c.text.with_alpha(0.16)
    } else if state.contains(Interaction::HOVER) {
        c.text.with_alpha(0.12)
    } else {
        Color::TRANSPARENT
    };
    if fill.0[3] > 0.001 {
        ctx.declare(rect)
            .fill(fill)
            .radius(rect.width.min(rect.height) * 0.5)
            .shape(ShapeKind::Circle)
            .finish();
    }
    let ink = if disabled { c.secondary_text.with_alpha(0.40) } else { c.text };
    let icon_sz = (rect.width.min(rect.height) * 0.65).clamp(12.0, theme.metrics.icon.md);
    ctx.declare(rect)
        .icon_id(IconId::intern(icon), ink, Some(icon_sz))
        .finish();
}

pub fn paint_color_shape_button<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    shape: ColorShape,
    rotation_deg: f32,
    state: Interaction,
) {
    let c = &theme.palette;
    let active = state.contains(Interaction::HOVER) || state.contains(Interaction::PRESSED);
    let ink = if state.contains(Interaction::DISABLED) {
        c.secondary_text.with_alpha(0.40)
    } else if active {
        c.accent
    } else {
        c.text.with_alpha(0.72)
    };
    let cx = rect.x + rect.width * 0.5;
    let cy = rect.y + rect.height * 0.5;
    let r = (rect.width.min(rect.height) * 0.30).clamp(4.0, 8.0);
    let rot = rotation_deg.to_radians();
    match shape {
        ColorShape::Circle => {
            ctx.ring_arc(RingArcSpec {
                center: [cx, cy],
                radius: r,
                thickness: 1.5,
                start_angle: 0.0,
                sweep_angle: std::f32::consts::TAU,
                round_caps: false,
                align: StrokeAlign::Center,
                color: ink,
            });
        }
        ColorShape::Square => {
            let (sn, cs) = rot.sin_cos();
            let h = r * 0.85;
            let corners = [[-h, -h], [h, -h], [h, h], [-h, h]];
            let verts: Vec<_> = corners
                .iter()
                .map(|&[px, py]| {
                    PolylineVertex::new([cx + px * cs - py * sn, cy + px * sn + py * cs], 1.5, ink.0)
                })
                .collect();
            ctx.polyline(verts, true);
        }
        ColorShape::Triangle => {
            let verts: Vec<_> = (0..3)
                .map(|i| {
                    let a = rot - std::f32::consts::FRAC_PI_2 + i as f32 * (std::f32::consts::TAU / 3.0);
                    PolylineVertex::new([cx + r * a.cos(), cy + r * a.sin()], 1.5, ink.0)
                })
                .collect();
            ctx.polyline(verts, true);
        }
    }
}

pub fn paint_color_readout<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    values: &[String; 3],
    rgb_mode: bool,
    out_of_gamut: bool,
    state: Interaction,
) {
    let c = &theme.palette;
    let ts = theme.metrics.typography.caption;
    let ink = if state.contains(Interaction::HOVER) || state.contains(Interaction::PRESSED) {
        c.text
    } else {
        c.secondary_text
    };
    let line_h = ts.line_height.max(13.0);
    let mut y = rect.y;
    for (idx, text) in values.iter().enumerate() {
        let mut x = rect.x;
        if rgb_mode {
            let chip_r = Rect::new(x, y + (line_h - 6.0) * 0.5, 6.0, 6.0);
            ctx.declare(chip_r)
                .fill(c.histogram_colors[idx])
                .radius(2.0)
                .finish();
            x += 9.0;
        }
        let avail = (rect.max_x() - x).max(8.0);
        let tr = Rect::new(x, y, avail, line_h);
        ctx.declare(tr)
            .text(text.as_str(), ts, ink, TextAlign::Start)
            .text_tabular_nums(true)
            .text_truncate(TextTruncate::Ellipsis)
            .finish();
        y += line_h;
    }
    if out_of_gamut {
        let badge_r = Rect::new(rect.x, y + 1.0, 14.0, 14.0);
        ctx.declare(badge_r)
            .fill(c.error.with_alpha(0.22))
            .radius(7.0)
            .finish();
        ctx.declare(badge_r)
            .text("!", ts, c.error, TextAlign::Center)
            .finish();
    }
}

pub fn paint_hdr_ev_caption<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    text: &str,
) {
    ctx.declare(rect)
        .text(text, theme.metrics.typography.caption, theme.palette.secondary_text, TextAlign::Center)
        .text_tabular_nums(true)
        .finish();
}

pub fn paint_histogram_chart<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    series: &[(usize, Vec<f32>)],
    axis: &[String; 2],
) {
    let c = &theme.palette;
    let m = &theme.metrics;
    ctx.declare(rect)
        .fill(c.surface_subtle)
        .radius(m.radius.sm)
        .shape(ShapeKind::Squircle)
        .finish();
    let inner = rect.inset(Edges::all(4.0));
    if inner.width < 8.0 || inner.height < 8.0 {
        return;
    }
    let grid_color = c.text.with_alpha(0.08);
    for frac in [0.25_f32, 0.5, 0.75] {
        let gx = inner.x + inner.width * frac;
        ctx.declare(Rect::new(gx, inner.y, 1.0, inner.height))
            .fill(grid_color)
            .finish();
    }
    for (ch, bins) in series {
        if bins.is_empty() {
            continue;
        }
        let col = c.histogram_colors[(*ch).min(3)];
        let fill = col.with_alpha(0.55);
        let n = bins.len();
        let step_w = inner.width / n as f32;
        let col_w = step_w.max(1.0);
        let mut verts = Vec::with_capacity(n);
        for (i, &val) in bins.iter().enumerate() {
            let v = val.clamp(0.0, 1.0);
            let x = inner.x + i as f32 * step_w;
            let h = v * inner.height;
            let y = inner.max_y() - h;
            if h >= 0.5 {
                ctx.declare(Rect::new(x, y, col_w, h)).fill(fill).finish();
            }
            verts.push(PolylineVertex::new([x + step_w * 0.5, y], 1.25, col.0));
        }
        if verts.len() >= 2 {
            ctx.polyline(verts, false);
        }
    }
    let ts = m.typography.caption;
    let axis_h = ts.line_height.max(12.0);
    let ay = inner.max_y() - axis_h;
    let half_w = (inner.width * 0.48).max(16.0);
    if !axis[0].is_empty() {
        ctx.declare(Rect::new(inner.x + 2.0, ay, half_w, axis_h))
            .text(axis[0].as_str(), ts, c.secondary_text, TextAlign::Start)
            .text_tabular_nums(true)
            .finish();
    }
    if !axis[1].is_empty() {
        ctx.declare(Rect::new(inner.max_x() - half_w - 2.0, ay, half_w, axis_h))
            .text(axis[1].as_str(), ts, c.secondary_text, TextAlign::End)
            .text_tabular_nums(true)
            .finish();
    }
}

pub fn paint_waveform_chart<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    texture_id: Option<u64>,
    axis: &[String; 2],
) {
    let c = &theme.palette;
    let m = &theme.metrics;
    ctx.declare(rect)
        .fill(c.surface_subtle)
        .radius(m.radius.sm)
        .shape(ShapeKind::Squircle)
        .finish();
    let inner = rect.inset(Edges::all(2.0));
    if inner.width < 8.0 || inner.height < 8.0 {
        return;
    }
    let grid_color = c.text.with_alpha(0.08);
    for frac in [0.25_f32, 0.5, 0.75] {
        let gy = inner.y + inner.height * frac;
        ctx.declare(Rect::new(inner.x, gy, inner.width, 1.0))
            .fill(grid_color)
            .finish();
    }
    if let Some(tex) = texture_id {
        ctx.with_clip(inner, Radii::uniform((m.radius.sm - 1.0).max(0.0)), |ctx| {
            ctx.declare(inner)
                .image(tex, [0.0, 0.0, 1.0, 1.0], Color::WHITE)
                .finish();
        });
    }
    let ts = m.typography.caption;
    let label_h = ts.line_height.max(12.0);
    let label_w = (inner.width * 0.5).max(20.0);
    if !axis[1].is_empty() {
        ctx.declare(Rect::new(inner.x + 4.0, inner.y + 2.0, label_w, label_h))
            .text(axis[1].as_str(), ts, c.secondary_text, TextAlign::Start)
            .text_tabular_nums(true)
            .finish();
    }
    if !axis[0].is_empty() {
        ctx.declare(Rect::new(inner.x + 4.0, inner.max_y() - label_h - 2.0, label_w, label_h))
            .text(axis[0].as_str(), ts, c.secondary_text, TextAlign::Start)
            .text_tabular_nums(true)
            .finish();
    }
}

pub struct CurvePlotSpec<'a> {
    pub rect: Rect,
    pub points: &'a [[f32; 2]],
    pub plot: &'a [[f32; 2]],
    pub selected: Option<usize>,
    pub control_polygon: bool,
    pub curve_white: Option<f32>,
    pub disabled: bool,
}

pub fn paint_curve_plot<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    spec: &CurvePlotSpec<'_>,
) {
    let c = &theme.palette;
    let m = &theme.metrics;
    ctx.declare(spec.rect)
        .fill(c.surface_subtle)
        .radius(m.radius.sm)
        .shape(ShapeKind::Squircle)
        .border(Border::new(c.border, 1.0))
        .finish();
    let inner = spec.rect.inset(Edges::all(6.0));
    if inner.width < 8.0 || inner.height < 8.0 {
        return;
    }
    let to_xy = |[gx, gy]: [f32; 2]| {
        [
            inner.x + gx.clamp(0.0, 1.0) * inner.width,
            inner.y + (1.0 - gy.clamp(0.0, 1.0)) * inner.height,
        ]
    };
    let grid = c.text.with_alpha(0.08);
    for step in 1..4 {
        let f = step as f32 * 0.25;
        ctx.declare(Rect::new(inner.x + inner.width * f, inner.y, 1.0, inner.height))
            .fill(grid)
            .finish();
        ctx.declare(Rect::new(inner.x, inner.y + inner.height * f, inner.width, 1.0))
            .fill(grid)
            .finish();
    }
    let diag = c.text.with_alpha(0.18).0;
    ctx.polyline(
        vec![PolylineVertex::new(to_xy([0.0, 0.0]), 1.0, diag), PolylineVertex::new(to_xy([1.0, 1.0]), 1.0, diag)],
        false,
    );
    if let Some(white) = spec.curve_white.filter(|w| w.is_finite() && *w > 0.0 && *w < 1.0) {
        let wc = c.text.with_alpha(0.28).0;
        ctx.polyline(vec![PolylineVertex::new(to_xy([white, 1.0]), 1.0, wc), PolylineVertex::new(to_xy([white, 0.0]), 1.0, wc)], false);
        ctx.polyline(vec![PolylineVertex::new(to_xy([0.0, white]), 1.0, wc), PolylineVertex::new(to_xy([1.0, white]), 1.0, wc)], false);
    }
    if spec.control_polygon && spec.points.len() >= 2 {
        let poly_col = c.text.with_alpha(0.25).0;
        let verts: Vec<_> = spec.points.iter().map(|&p| PolylineVertex::new(to_xy(p), 1.0, poly_col)).collect();
        ctx.polyline(verts, false);
    }
    let curve_src = if spec.plot.len() >= 2 { spec.plot } else { spec.points };
    if curve_src.len() >= 2 {
        let stroke = if spec.disabled { c.secondary_text.with_alpha(0.5) } else { c.accent };
        let verts: Vec<_> = curve_src.iter().map(|&p| PolylineVertex::new(to_xy(p), 1.5, stroke.0)).collect();
        ctx.polyline(verts, false);
    }
    let handle_stroke = if spec.disabled { c.secondary_text.with_alpha(0.5) } else { c.text };
    for (idx, &p) in spec.points.iter().enumerate() {
        let pos = to_xy(p);
        if spec.selected == Some(idx) && !spec.disabled {
            let sr = 6.0;
            ctx.declare(circle_rect(pos[0], pos[1], sr))
                .shape(ShapeKind::Circle)
                .radius(sr)
                .stroke(c.accent, 1.5, 0.0, StrokeAlign::Center)
                .finish();
        }
        let hr = 3.5;
        ctx.declare(circle_rect(pos[0], pos[1], hr))
            .shape(ShapeKind::Circle)
            .radius(hr)
            .fill(c.panel_opaque)
            .border(Border::new(handle_stroke, 1.5))
            .finish();
    }
}

pub fn paint_navigator_frame<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    state: Interaction,
) {
    if state.contains(Interaction::FOCUS_VISIBLE) {
        ctx.declare(rect)
            .radius(theme.metrics.radius.sm)
            .stroke(theme.palette.accent, 1.5, 0.0, StrokeAlign::Inside)
            .finish();
    }
}

pub fn paint_flat_icon_button<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    icon: &str,
    icon_size: f32,
    state: Interaction,
) {
    let c = &theme.palette;
    let disabled = state.contains(Interaction::DISABLED);
    let selected = state.contains(Interaction::SELECTED);
    let fill = if disabled {
        Color::TRANSPARENT
    } else if selected {
        c.selection
    } else if state.contains(Interaction::PRESSED) {
        c.text.with_alpha(0.16)
    } else if state.contains(Interaction::HOVER) {
        c.control_hover
    } else {
        Color::TRANSPARENT
    };
    if fill.0[3] > 0.001 {
        ctx.declare(rect)
            .fill(fill)
            .radius(theme.metrics.radius.control)
            .shape(ShapeKind::Squircle)
            .finish();
    }
    let ink = if disabled {
        c.secondary_text.with_alpha(0.42)
    } else if selected {
        c.accent
    } else {
        c.text
    };
    ctx.declare(rect)
        .icon_id(IconId::intern(icon), ink, Some(icon_size))
        .finish();
}

pub fn paint_stats_plot_card<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    samples: &[f32],
    budget_ms: f32,
) {
    let c = &theme.palette;
    let m = &theme.metrics;
    ctx.declare(rect)
        .fill(c.surface_subtle)
        .radius(m.radius.sm)
        .shape(ShapeKind::Squircle)
        .border(Border::new(c.border, 1.0))
        .finish();
    let inner = rect.inset(Edges::all(4.0));
    if inner.width < 8.0 || inner.height < 8.0 {
        return;
    }
    let max_ms = samples
        .iter()
        .copied()
        .filter(|v| v.is_finite() && *v > 0.0)
        .fold(budget_ms, f32::max)
        * 1.1;
    let max_ms = max_ms.max(1.0);
    let budget_y = inner.max_y() - (budget_ms / max_ms).clamp(0.0, 1.0) * inner.height;
    let dash_color = c.text.with_alpha(0.30);
    let mut dx = inner.x;
    while dx < inner.max_x() {
        let seg_w = (inner.max_x() - dx).min(4.0);
        ctx.declare(Rect::new(dx, budget_y, seg_w, 1.0))
            .fill(dash_color)
            .finish();
        dx += 7.0;
    }
    if samples.len() >= 2 {
        let denom = (samples.len() - 1) as f32;
        let verts: Vec<_> = samples
            .iter()
            .enumerate()
            .map(|(i, &ms)| {
                let x = inner.x + (i as f32 / denom) * inner.width;
                let y = inner.max_y() - (ms.max(0.0) / max_ms).clamp(0.0, 1.0) * inner.height;
                let col = if ms > budget_ms { c.error } else { c.accent };
                PolylineVertex::new([x, y], 1.5, col.0)
            })
            .collect();
        ctx.polyline(verts, false);
    }
}

pub fn paint_stats_memory_bar<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    meter: &Meter,
) {
    let c = &theme.palette;
    if rect.width < 4.0 || rect.height < 4.0 {
        return;
    }
    let bar_h = 6.0_f32.min(rect.height);
    let bar_y = rect.y + (rect.height - bar_h) * 0.5;
    let bar = Rect::new(rect.x, bar_y, rect.width, bar_h);
    let radii = Radii::uniform(bar_h * 0.5);
    let limit = meter.limit.clamp(0.0, 1.0);
    ctx.with_clip(bar, radii, |ctx| {
        if limit < 0.999 {
            let split_w = bar.width * limit;
            if split_w > 0.5 {
                ctx.declare(Rect::new(bar.x, bar.y, split_w, bar.height))
                    .fill(c.text.with_alpha(0.12))
                    .finish();
            }
            let rem_w = bar.width - split_w;
            if rem_w > 0.5 {
                ctx.declare(Rect::new(bar.x + split_w, bar.y, rem_w, bar.height))
                    .fill(c.text.with_alpha(0.06))
                    .finish();
            }
        } else {
            ctx.declare(bar).fill(c.text.with_alpha(0.12)).finish();
        }
        for seg in &meter.segments {
            let x0 = bar.x + seg.from.clamp(0.0, 1.0) * bar.width;
            let x1 = bar.x + seg.to.clamp(0.0, 1.0) * bar.width;
            if x1 - x0 <= 0.25 {
                continue;
            }
            let col = match seg.tone {
                MeterTone::Fill => c.accent,
                MeterTone::Soft => c.accent.with_alpha(0.40),
                MeterTone::Rest => c.text.with_alpha(0.32),
                MeterTone::Over => c.error,
            };
            ctx.declare(Rect::new(x0, bar.y, x1 - x0, bar.height))
                .fill(col)
                .finish();
        }
    });
    if limit < 0.999 {
        let tx = bar.x + bar.width * limit;
        ctx.declare(Rect::new(tx, rect.y + 1.0, 1.0, (rect.height - 2.0).max(bar_h)))
            .fill(c.text.with_alpha(0.45))
            .finish();
    }
}

pub fn paint_stats_chip<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    label: &str,
    warning: bool,
) {
    let c = &theme.palette;
    let fill = if warning { c.error.with_alpha(0.20) } else { c.text.with_alpha(0.10) };
    let ink = if warning { c.error } else { c.secondary_text };
    ctx.declare(rect)
        .fill(fill)
        .radius(rect.height * 0.5)
        .finish();
    ctx.declare(rect.inset(Edges::all(2.0)))
        .text(label, theme.metrics.typography.caption, ink, TextAlign::Center)
        .text_truncate(TextTruncate::Ellipsis)
        .finish();
}

pub fn paint_stats_metric_row<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    label: &str,
    value: &str,
    chip: Option<(&str, bool)>,
    warning: bool,
) -> Rect {
    let c = &theme.palette;
    let ts = theme.metrics.typography.caption;
    let val_w = ctx.measure_text(value, ts, Some(rect.width * 0.6)).width.clamp(24.0, rect.width * 0.6);
    let val_r = Rect::new(rect.max_x() - val_w, rect.y, val_w, rect.height);
    let val_ink = if warning { c.error } else { c.text };
    ctx.declare(val_r)
        .text(value, ts, val_ink, TextAlign::End)
        .text_tabular_nums(true)
        .text_truncate(TextTruncate::Ellipsis)
        .finish();
    let mut right_edge = val_r.x - 4.0;
    if let Some((chip_label, chip_warn)) = chip {
        let cw = (ctx.measure_text(chip_label, ts, Some(72.0)).width + 10.0).min(72.0);
        if right_edge - cw > rect.x + 28.0 {
            let cr = Rect::new(
                right_edge - cw,
                rect.y + (rect.height - STATS_CHIP_HEIGHT) * 0.5,
                cw,
                STATS_CHIP_HEIGHT,
            );
            paint_stats_chip(ctx, theme, cr, chip_label, chip_warn);
            right_edge = cr.x - 4.0;
        }
    }
    let lw = (right_edge - rect.x).max(0.0);
    if lw > 4.0 {
        ctx.declare(Rect::new(rect.x, rect.y, lw, rect.height))
            .text(label, ts, c.secondary_text, TextAlign::Start)
            .text_truncate(TextTruncate::Ellipsis)
            .finish();
    }
    val_r
}

pub fn format_proof_readouts(sdr: SdrRendition) -> [String; 4] {
    let pad = sdr_pad_values(sdr);
    [
        format!("{:.0}%", pad[1].exp2() * 100.0),
        format!("{:+.0}%", pad[0] * 100.0),
        format!("{:+.0}%", sdr.exposure * 25.0),
        format!("{:.0}%", sdr.highlight_color * 100.0),
    ]
}

pub struct ProofDialSpec {
    pub dial_rect: Rect,
    pub texture_id: u64,
    pub texture_ready: bool,
    pub sdr: SdrRendition,
    pub reset_state: Interaction,
}

pub struct ProofDialPaintOut {
    pub reset_rect: Rect,
    pub readouts: [(Rect, Rect, String); 4],
}

pub fn paint_proof_dial<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    geom: &ParameterDialGeometry,
    spec: &ProofDialSpec,
) -> ProofDialPaintOut {
    let c = &theme.palette;
    let size = spec.dial_rect.width;
    let ox = spec.dial_rect.x;
    let oy = spec.dial_rect.y;
    let center = [ox + geom.field.center[0], oy + geom.field.center[1]];
    let disc_r = geom.field.disc_radius();
    let disc = circle_rect(center[0], center[1], disc_r);
    let disc_radii = Radii::uniform(disc_r);
    if spec.texture_ready {
        ctx.with_clip(disc, disc_radii, |ctx| {
            ctx.declare(disc)
                .image(spec.texture_id, [0.0, 0.0, 1.0, 1.0], Color::WHITE)
                .finish();
        });
    } else {
        ctx.declare(disc)
            .shape(ShapeKind::Circle)
            .radius(disc_r)
            .fill(c.surface_subtle)
            .border(Border::new(c.border, 1.0))
            .finish();
    }
    let arc_colors = [c.text.with_alpha(0.42), c.proof_secondary_arc.with_alpha(0.75)];
    let fractions = [(spec.sdr.exposure + 2.0) * 0.25, spec.sdr.highlight_color];
    for (idx, arc) in geom.arcs.iter().enumerate() {
        ctx.ring_arc(RingArcSpec {
            center: [ox + arc.center[0], oy + arc.center[1]],
            radius: arc.radius,
            thickness: arc.width,
            start_angle: arc.start,
            sweep_angle: arc.sweep,
            round_caps: true,
            align: StrokeAlign::Center,
            color: arc_colors[idx],
        });
        let pt = arc.point(fractions[idx].clamp(0.0, 1.0));
        paint_dial_marker(ctx, theme, [ox + pt[0], oy + pt[1]], arc.marker_radius.max(5.0));
    }
    let pad = sdr_tone_pad();
    let pad_vals = sdr_pad_values(spec.sdr);
    let fracs = pad.fractions(pad_vals).map(|v| v as f32);
    let field_pt = geom.field.disc_marker(fracs);
    paint_dial_marker(ctx, theme, [ox + field_pt[0], oy + field_pt[1]], geom.field.marker_radius().max(5.0));

    let geom_readouts = geom.readouts(size);
    let labels = format_proof_readouts(spec.sdr);
    let font = ParameterDialGeometry::text_size(size);
    let ts = theme.body_type(font, font * 1.25);
    let ink = c.text.with_alpha(0.62);
    let readouts = std::array::from_fn(|i| {
        let ro = &geom_readouts[i];
        let icon_r = Rect::new(ox + ro.icon[0], oy + ro.icon[1], ro.icon[2], ro.icon[3]);
        ctx.declare(icon_r)
            .icon_id(IconId::intern(SDR_READOUT_ICONS[i]), ink, Some(ro.icon[2].min(ro.icon[3])))
            .finish();
        let tw = 44.0;
        let text_r = Rect::new(
            ox + ro.text[0] - tw * 0.5,
            oy + ro.text[1] - ts.line_height * 0.75,
            tw,
            ts.line_height,
        );
        ctx.declare(text_r)
            .text(labels[i].as_str(), ts, ink, TextAlign::Center)
            .text_tabular_nums(true)
            .finish();
        (icon_r, text_r, labels[i].clone())
    });
    let reset_rect = Rect::new(ox + geom.reset[0], oy + geom.reset[1], geom.reset[2], geom.reset[3]);
    paint_flat_icon_button(ctx, theme, reset_rect, "view-refresh-symbolic", theme.metrics.icon.sm, spec.reset_state);
    ProofDialPaintOut { reset_rect, readouts }
}

pub fn paint_size_preset_tile_flat<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    diameter: f32,
    label: &str,
    selected: bool,
    state: Interaction,
) -> (Rect, Rect) {
    let c = &theme.palette;
    let m = &theme.metrics;
    let fill = if selected {
        c.selection
    } else if state.contains(Interaction::PRESSED) {
        c.text.with_alpha(0.12)
    } else if state.contains(Interaction::HOVER) {
        c.text.with_alpha(0.06)
    } else {
        Color::TRANSPARENT
    };
    if fill.0[3] > 0.001 {
        ctx.declare(rect)
            .fill(fill)
            .radius(m.radius.sm)
            .shape(ShapeKind::Squircle)
            .finish();
    }
    let inset = layer_ui::BRUSH_SIZE_LABEL_INSET;
    let label_h = m.typography.body.line_height;
    let r = diameter.min(rect.width) * 0.5;
    let cx = rect.x + rect.width * 0.5;
    let cy = rect.y + layer_ui::BRUSH_SIZE_TILE[0] * 0.5;
    let circle = circle_rect(cx, cy, r);
    let stops = GradientStops::from_slice(&[
        GradientStop::new(0.4, c.text.0),
        GradientStop::new(0.65, c.text.with_alpha(0.20).0),
        GradientStop::new(1.0, c.text.with_alpha(0.0).0),
    ]);
    let gradient_y = (rect.y - circle.y) / circle.height.max(f32::EPSILON);
    ctx.declare(circle)
        .fill_style(FillStyle::linear([0.5, gradient_y], [0.5, gradient_y + rect.height / circle.height.max(f32::EPSILON)], stops))
        .shape(ShapeKind::Circle)
        .radius(r)
        .finish();
    let label_r = Rect::new(rect.x + inset, rect.max_y() - label_h - inset, (rect.width - 2.0 * inset).max(0.0), label_h);
    ctx.declare(label_r).text(label, m.typography.body, c.text, TextAlign::Center).finish();
    (circle, label_r)
}

pub fn paint_adjustment_item_row<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    icon: &str,
    label: &str,
    state: Interaction,
    texture: Option<u64>,
    animated: bool,
) -> (Rect, Rect, Rect) {
    let c = &theme.palette;
    let m = &theme.metrics;
    let selected = state.contains(Interaction::SELECTED);
    let fill = if selected {
        c.selection
    } else if state.contains(Interaction::PRESSED) {
        c.text.with_alpha(0.12)
    } else if state.contains(Interaction::HOVER) {
        c.control_hover
    } else {
        Color::TRANSPARENT
    };
    if fill.0[3] > 0.001 {
        ctx.declare(rect)
            .fill(fill)
            .radius(m.radius.sm)
            .shape(ShapeKind::Squircle)
            .finish();
    }
    let prev_r = Rect::new(rect.x + m.spacing.sm, rect.y + m.spacing.sm, (rect.width - m.spacing.lg).max(12.0), m.adjustment_preview_height);
    ctx.declare(prev_r)
        .radius(m.radius.input)
        .fill(c.surface_subtle)
        .border(Border::new(c.border, m.border.thin))
        .finish();
    if let Some(texture) = texture {
        ctx.declare(prev_r)
            .radius(m.radius.input)
            .image(texture, [0.0, 0.0, 1.0, 1.0], Color::WHITE)
            .finish();
    }
    let row_y = prev_r.max_y() + m.spacing.xs;
    let row_h = (rect.max_y() - row_y - m.spacing.xs).max(12.0);
    let icon_sz = m.icon.sm;
    let icon_r = Rect::new(rect.x + m.spacing.sm, row_y + (row_h - icon_sz) * 0.5, icon_sz, icon_sz);
    let ink = if selected { c.accent } else { c.text };
    ctx.declare(icon_r)
        .icon_id(IconId::intern(icon), ink, Some(icon_sz))
        .finish();
    let tx = icon_r.max_x() + m.spacing.sm;
    let trailing = if animated { icon_sz + m.spacing.sm } else { 0.0 };
    if animated {
        let mark = Rect::new(rect.max_x() - m.spacing.sm - icon_sz, icon_r.y, icon_sz, icon_sz);
        ctx.declare(mark).icon("layer-animation-symbolic", ink, Some(icon_sz)).finish();
    }
    let text_r = Rect::new(tx, row_y, (rect.max_x() - tx - m.spacing.sm - trailing).max(0.0), row_h);
    ctx.declare(text_r)
        .text(label, m.typography.label, ink, TextAlign::Start)
        .text_truncate(TextTruncate::Ellipsis)
        .finish();
    (prev_r, icon_r, text_r)
}

pub fn paint_stats_section_header<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    title: &str,
    chip: Option<(&str, bool)>,
) -> Option<Rect> {
    let c = &theme.palette;
    let ts = theme.metrics.typography.label;
    let mut right_edge = rect.max_x();
    if let Some((label, warn)) = chip {
        let cw = (ctx.measure_text(label, theme.metrics.typography.caption, Some(80.0)).width + 10.0).min(80.0);
        if right_edge - cw > rect.x + 36.0 {
            let cr = Rect::new(
                right_edge - cw,
                rect.y + (rect.height - STATS_CHIP_HEIGHT) * 0.5,
                cw,
                STATS_CHIP_HEIGHT,
            );
            paint_stats_chip(ctx, theme, cr, label, warn);
            right_edge = cr.x - 4.0;
        }
    }
    let lw = (right_edge - rect.x).max(0.0);
    (lw > 4.0).then(|| {
        let bounds = Rect::new(rect.x, rect.y, lw, rect.height);
        ctx.declare(bounds).text(title, ts, c.text, TextAlign::Start)
            .text_truncate(TextTruncate::Ellipsis).finish();
        bounds
    })
}

pub fn paint_flat_text_button<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    label: &str,
    state: Interaction,
) {
    let c = &theme.palette;
    let disabled = state.contains(Interaction::DISABLED);
    let fill = if disabled {
        Color::TRANSPARENT
    } else if state.contains(Interaction::PRESSED) {
        c.text.with_alpha(0.16)
    } else if state.contains(Interaction::HOVER) {
        c.control_hover
    } else {
        Color::TRANSPARENT
    };
    if fill.0[3] > 0.001 {
        ctx.declare(rect)
            .fill(fill)
            .radius(theme.metrics.radius.control)
            .shape(ShapeKind::Squircle)
            .finish();
    }
    let ink = if disabled { c.secondary_text.with_alpha(0.42) } else { c.text };
    ctx.declare(Rect::new(rect.x + 8.0, rect.y, (rect.width - 16.0).max(0.0), rect.height))
        .text(label, theme.metrics.typography.label, ink, TextAlign::Start)
        .text_truncate(TextTruncate::Ellipsis)
        .finish();
}

pub fn paint_category_heading<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    label: &str,
) {
    let mut ts = theme.metrics.typography.label;
    ts.weight = 700.0;
    ctx.declare(rect)
        .text(label, ts, theme.palette.text.with_alpha(0.55), TextAlign::Start)
        .text_truncate(TextTruncate::Ellipsis)
        .finish();
}

pub fn paint_palettes_info_row<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    title: &str,
    detail: Option<&str>,
    state: Interaction,
) -> (Option<Rect>, Option<Rect>) {
    let c = &theme.palette;
    let fill = if state.contains(Interaction::PRESSED) {
        c.text.with_alpha(0.12)
    } else if state.contains(Interaction::HOVER) {
        c.text.with_alpha(0.06)
    } else {
        Color::TRANSPARENT
    };
    if fill.0[3] > 0.001 {
        ctx.declare(rect)
            .fill(fill)
            .radius(theme.metrics.radius.sm)
            .shape(ShapeKind::Squircle)
            .finish();
    }
    let ts = theme.metrics.typography.caption;
    let line_h = ts.line_height.min(rect.height).max(1.0);
    let text_y = rect.y + (rect.height - line_h) * 0.5;
    let mut right_edge = rect.max_x() - 2.0;
    let inner_w = (right_edge - (rect.x + 2.0)).max(0.0);
    let mut detail_r = None;
    if let Some(det) = detail.filter(|d| !d.is_empty()) {
        let measured = ctx.measure_text(det, ts, None).width + 6.0;
        let dw = measured.min(inner_w * 0.55).max(0.0);
        if dw > 4.0 {
            let dr = Rect::new(right_edge - dw, text_y, dw, line_h);
            ctx.declare(dr)
                .text(det, ts, c.secondary_text, TextAlign::End)
                .text_tabular_nums(true)
                .text_truncate(TextTruncate::Ellipsis)
                .max_lines(Some(1))
                .finish();
            detail_r = Some(dr);
            right_edge = dr.x - 6.0;
        }
    }
    let lw = (right_edge - (rect.x + 2.0)).max(0.0);
    let mut name_r = None;
    if lw > 4.0 {
        let nr = Rect::new(rect.x + 2.0, text_y, lw, line_h);
        ctx.declare(nr)
            .text(title, ts, c.text, TextAlign::Start)
            .text_truncate(TextTruncate::Ellipsis)
            .max_lines(Some(1))
            .finish();
        name_r = Some(nr);
    }
    (name_r, detail_r)
}

#[cfg(test)]
mod tests {
    use ctk::{Component, Components, Interaction, PaintCtx, SceneAssembly};
    use ctk_scene::{DrawCmd, FillStyle, Radii, Rect, ShapeKind, TransformTree};
    use layer_core::color::hdr::SdrRendition;
    use layer_ui::Meter;
    use layer_ui::parameter_pad::ParameterDialGeometry;

    use super::*;

    struct TestComp<F>(Option<F>);
    impl<F: FnOnce(&mut PaintCtx<'_, (), u8>, &CapyTheme)> Component for TestComp<F> {
        type Key = u8;
        type BuildCtx<'a> = CapyTheme;
        type EventCtx<'a> = ();
        type Target = ();
        type Msg = ();
        fn key(&self) -> u8 { 0 }

        fn build(&mut self, inputs: &mut ctk::BuildInputs<'_, '_, Self>, ctx: &mut PaintCtx<'_, (), u8>) {
            let theme = inputs.current_frame();
            if let Some(f) = self.0.take() { f(ctx, theme); }
        }
    }

    fn paint_with<F: FnOnce(&mut PaintCtx<'_, (), u8>, &CapyTheme)>(f: F) -> Vec<DrawCmd> {
        let theme = CapyTheme::dark_default();
        let mut comps = Components::new();
        comps.push(TestComp(Some(f)));
        let mut asm = SceneAssembly::new(TransformTree::new(), [400.0, 400.0], 1.0, 0.0);
        let mut splice = asm.splice_target();
        comps.build_scene(&theme, [400.0, 400.0], 1.0, &mut splice);
        asm.list.commands
    }

    #[test]
    fn proof_readouts_use_exp2_for_contrast_and_plus_sign_for_balance_and_exposure() {
        let sdr = SdrRendition { balance: 0.25, contrast: 2.0, exposure: 1.0, highlight_color: 0.5, ..Default::default() };
        let out = format_proof_readouts(sdr);
        assert_eq!(out[0], "200%");
        assert_eq!(out[1], "+25%");
        assert_eq!(out[2], "+25%");
        assert_eq!(out[3], "50%");

        let neutral = format_proof_readouts(SdrRendition::default());
        assert_eq!(neutral[0], "100%");
        assert_eq!(neutral[1], "+0%");
        assert_eq!(neutral[2], "+0%");
    }

    #[test]
    fn proof_dial_uses_two_ring_arcs_and_view_refresh_reset_icon() {
        let geom = ParameterDialGeometry::new(200.0).unwrap();
        let cmds = paint_with(|ctx, t| {
            let _ = paint_proof_dial(ctx, t, &geom, &ProofDialSpec {
                dial_rect: Rect::new(0.0, 0.0, 200.0, 200.0),
                texture_id: 20_000,
                texture_ready: true,
                sdr: SdrRendition::default(),
                reset_state: Interaction::default(),
            });
        });
        let arc_count = cmds.iter().filter(|c| matches!(c, DrawCmd::RingArc { .. })).count();
        assert_eq!(arc_count, 2);
        assert!(cmds.iter().any(|c| matches!(c, DrawCmd::Icon { icon, .. } if icon.as_str() == "view-refresh-symbolic")));
        assert!(!cmds.iter().any(|c| matches!(c, DrawCmd::Icon { icon, .. } if icon.as_str() == "edit-undo-symbolic")));
    }

    #[test]
    fn histogram_renders_256_bins_and_waveform_renders_image_and_axis() {
        let bins: Vec<f32> = (0..256).map(|i| i as f32 / 255.0).collect();
        let hist_cmds = paint_with(|ctx, t| {
            paint_histogram_chart(
                ctx, t, Rect::new(0.0, 0.0, 256.0, 120.0),
                &[(0, bins.clone()), (1, bins.clone())],
                &["0".into(), "1".into()],
            );
        });
        let poly_count = hist_cmds.iter().filter(|c| matches!(c, DrawCmd::Polyline { vertices, .. } if vertices.len() == 256)).count();
        assert_eq!(poly_count, 2);

        let wave_cmds = paint_with(|ctx, t| {
            paint_waveform_chart(
                ctx, t, Rect::new(0.0, 0.0, 256.0, 120.0),
                Some(20_001),
                &["0".into(), "1".into()],
            );
        });
        assert!(wave_cmds.iter().any(|c| matches!(c, DrawCmd::Image { texture_id: 20_001, .. })));
        assert_eq!(wave_cmds.iter().filter(|c| matches!(c, DrawCmd::TextRun(_))).count(), 2);
    }

    #[test]
    fn stats_plot_and_memory_bar_render_real_data() {
        let samples = vec![4.0, 6.5, 9.2, 7.1, 8.0];
        let plot_cmds = paint_with(|ctx, t| {
            paint_stats_plot_card(ctx, t, Rect::new(0.0, 0.0, 200.0, 46.0), &samples, STATS_FRAME_BUDGET_MS);
        });
        assert!(plot_cmds.iter().any(|c| matches!(c, DrawCmd::Polyline { vertices, .. } if vertices.len() == 5)));

        let meter = Meter::usage(8000, Some(6000), 800, 1200, 2000);
        let bar_cmds = paint_with(|ctx, t| {
            paint_stats_memory_bar(ctx, t, Rect::new(0.0, 0.0, 180.0, 12.0), &meter);
        });
        assert!(bar_cmds.iter().filter(|c| matches!(c, DrawCmd::QuadSdf { .. })).count() >= 5);
    }

    #[test]
    fn size_preset_flat_tile_uses_linear_gradient_and_zero_bg_at_rest() {
        let cmds = paint_with(|ctx, t| {
            let _ = paint_size_preset_tile_flat(ctx, t, Rect::new(0.0, 0.0, 44.0, 44.0), 18.0, "18", false, Interaction::default());
        });
        assert!(!cmds.iter().any(|c| matches!(c, DrawCmd::QuadSdf { .. })));
        assert!(cmds.iter().any(|c| matches!(c, DrawCmd::FillQuad(fq) if matches!(fq.fill, FillStyle::Linear { .. }))));
        assert!(cmds.iter().any(|c| matches!(c, DrawCmd::TextRun(_))));
    }

    #[test]
    fn hdr_swatch_tile_emits_halo_and_selected_outline() {
        let cmds = paint_with(|ctx, t| {
            paint_hdr_swatch_tile(ctx, t, &HdrSwatchTileSpec {
                rect: Rect::new(4.0, 4.0, 24.0, 24.0),
                radii: Radii::uniform(SWATCH_TILE_RADIUS),
                shape: ShapeKind::Squircle,
                linear_rgba: Some([0.8, 0.2, 0.1, 1.0]),
                transparent_checker: false,
                headroom: 4.0,
                rendition: SdrRendition::default(),
                halo_width: SWATCH_FG_HALO,
                selected: true,
                selected_outline: true,
                state: Interaction::default(),
            });
        });
        assert!(cmds.iter().any(|c| matches!(c, DrawCmd::Custom(_))));
        assert_eq!(cmds.iter().filter(|c| matches!(c, DrawCmd::StrokeQuad { .. })).count(), 2);
    }

    #[test]
    fn size_grid_wraps_at_its_measured_label_width_and_keeps_the_last_preset_reachable() {
        let m = &crate::CAPY_METRICS;
        let viewport = Rect::new(8.0, 8.0, 226.0, 92.0);
        let grid = BrushSizeGrid::new(viewport.width, false, true, m);
        let cells: Vec<_> = grid.visible(viewport, 0.0).collect();
        let first = cells[0].2;
        let gap = TileStyle::Small.gap();
        assert_eq!(first.height, layer_ui::BRUSH_SIZE_TILE[1]);
        assert!(first.width >= layer_ui::BRUSH_SIZE_TILE[0]);
        assert_eq!(cells[1].2.x, first.max_x() + gap);
        assert_eq!(cells[grid.columns].2.y, first.max_y() + gap);
        let (last, preset, bounds) = grid.visible(viewport, grid.height() - viewport.height).last().unwrap();
        assert_eq!(last + 1, layer_ui::BRUSH_SIZES.len());
        assert_eq!(Some(&preset.value), layer_ui::BRUSH_SIZES.last());
        assert_eq!(bounds.max_y(), viewport.y + grid.height());
        assert_eq!(BrushSizeGrid::new(viewport.width, false, false, m).height(), 0.0);
    }

    #[test]
    fn shared_layout_helpers_validate_concave_mask_inward_snap_and_dynamic_heights() {
        let layout = layer_ui::ColorPanelLayout::new(200.0).unwrap();
        assert!(layer_ui::ColorPanelLayout::readout_contains(layout.readout, [4.0, 4.0]));
        assert!(!layer_ui::ColorPanelLayout::readout_contains(layout.readout, [90.0, 90.0]));

        let raw = Rect::new(10.2, 20.3, 100.4, 80.5);
        for scale in [1.0, 2.0] {
            let s = snap_rect_inward(raw, scale);
            assert!(s.x >= raw.x && s.y >= raw.y && s.max_x() <= raw.max_x() && s.max_y() <= raw.max_y());
        }

        let m = &crate::CAPY_METRICS;
        let base_stats = stats_content_height(None, m);
        let rich = StatsView {
            rows: vec![layer_ui::StatRow { label: "CPU".into(), value: "1".into(), description: String::new(), tip: Default::default() }; 4],
            memory: layer_ui::MeterSection {
                title: "Mem".into(), note: String::new(), chip: None, tip: Default::default(),
                rows: vec![layer_ui::MeterRow {
                    label: "GPU".into(), chip: None, value: "1/4".into(), warning: false,
                    meter: Some(Meter::usage(4096, Some(3072), 1024, 1500, 2048)), tip: Default::default(),
                }; 2],
            },
            samples: vec![5.0, 6.0], gpu_samples: Vec::new(), resident_bytes: 0, frames: 0, dabs: 0,
            effect_passes: 0, selection_values: 0, selection_previews: 0, budget_ms: STATS_FRAME_BUDGET_MS,
            chart_label: String::new(), chart_after_rows: 2,
        };
        assert!(stats_content_height(Some(&rich), m) > base_stats);
        for stats in [None, Some(&rich)] {
            let rect = Rect::new(8.0, 12.0, 220.0, 400.0);
            let loc = Localizer::shared(layer_ui::UiLanguage::English);
            let mut last_button = None;
            let mut text_bounds = Vec::new();
            let cmds = paint_with(|ctx, theme| {
                paint_stats_panel(ctx, theme, rect, stats, &loc, |bounds, record| match record {
                    StatsRecord::Button => last_button = Some(bounds),
                    StatsRecord::Text(value) => text_bounds.push((bounds, value.to_owned())),
                    StatsRecord::Drawing => {},
                });
            });
            assert_eq!(last_button.unwrap().max_y() + m.spacing.md,
                rect.y + stats_content_height(stats, m));
            for (bounds, value) in text_bounds {
                assert!(cmds.iter().any(|cmd| matches!(cmd, DrawCmd::TextRun(run) if run.rect == bounds && run.text.as_ref() == value)),
                    "inventory text {value} must match its painted bounds {bounds:?}");
            }
        }

        let no_slider = BrushSizeGrid::new(220.0, false, true, m).height();
        let with_slider = BrushSizeGrid::new(220.0, true, true, m).height();
        assert!(with_slider > no_slider && no_slider > 0.0);
    }

    #[test]
    fn palette_visible_rows_exposes_later_rows_when_scrolled_down() {
        let top = palette_visible_rows(0.0, 160.0, 32.0, 60);
        assert!(top.contains(&0) && top.contains(&4));
        let scrolled = palette_visible_rows(1024.0, 160.0, 32.0, 60);
        assert!(scrolled.contains(&32) && scrolled.contains(&36));
        assert!(!scrolled.contains(&0));
    }

    #[test]
    fn paint_palettes_info_row_keeps_name_and_detail_disjoint_and_single_line() {
        let mut rects = (None, None);
        let cmds = paint_with(|ctx, t| {
            rects = paint_palettes_info_row(
                ctx, t, Rect::new(116.0, 200.0, 109.0, 26.0),
                "Foreground color", Some("#2E2E2E"), Interaction::default(),
            );
        });
        let (name_r, detail_r) = (rects.0.expect("name rect"), rects.1.expect("detail rect"));
        assert!(name_r.max_x() <= detail_r.x);
        let runs: Vec<_> = cmds.iter().filter_map(|c| match c { DrawCmd::TextRun(r) => Some(r), _ => None }).collect();
        assert_eq!(runs.len(), 2);
        assert!(runs.iter().all(|r| r.max_lines == Some(1)));
        assert!(runs[1].rect.max_x() <= runs[0].rect.x);
    }

    #[test]
    fn paint_palette_add_tile_paints_input_fill_with_control_radius_and_plus_icon() {
        let theme = CapyTheme::dark_default();
        let cmds = paint_with(|ctx, t| {
            paint_palette_add_tile(ctx, t, Rect::new(0.0, 0.0, 34.0, 34.0), Interaction::default());
        });
        assert!(cmds.iter().any(|c| matches!(
            c,
            DrawCmd::QuadSdf { fill, radii, shape: ShapeKind::Squircle, .. }
                if *fill == theme.palette.text_input_fill.0 && *radii == Radii::uniform(theme.metrics.radius.control)
        )));
        assert!(cmds.iter().any(|c| matches!(c, DrawCmd::Icon { icon, .. } if icon.as_str() == "layer-plus-symbolic")));
    }
}

use ctk::{Border, Button, Checkbox, Grid, Interaction, PaintCtx, Span, place, RingArcSpec, SegmentedControl, SegmentedItem, Separator, ToggleSwitch, visible_rows};
use ctk_scene::{
    Color, Edges, FillStyle, GradientStop, GradientStops, IconId, PolylineVertex, Radii, Rect,
    ShapeKind, StrokeAlign, TextAlign, TextTruncate,
};
use layer_core::color::hdr::SdrRendition;
use layer_ui::parameter_pad::ParameterDialGeometry;
use layer_ui::proof_panel::{SDR_READOUT_ICONS, sdr_pad_values, sdr_tone_pad};
use layer_ui::{
    AdjustmentChoice, ColorHeld, ColorShape, CompareShares, LayerPropertiesView, Localizer, MessageId, Meter, MeterTone, PropertyKind, StatsView, PaletteGridLayout,
    TRANSPARENCY_CHECKER_CELL, TileStyle, brush_size_presets,
};

use crate::CapyMetrics;
use crate::color_shaders::{ColorControlKind, color_control_cmd};
use crate::metrics::{adjustments as am, properties as prm, sizes as sm, stats as stm};
use crate::theme::{CapyButton, CapyCheckbox, CapyMenuButton, CapySeparator, CapyTheme};

pub const SWATCH_TILE_RADIUS: f32 = layer_ui::PANEL_CONTROL_METRICS.control_radius;
pub(crate) const PALETTE_TILE_HOVER_ALPHA: f32 = 0.08;
pub(crate) const MARKER_OUTER_WIDTH: f32 = 4.0;
pub(crate) const MARKER_INNER_WIDTH: f32 = 2.0;
const PALETTE_ADD_RADIUS_EXTRA: f32 = 3.0;
pub const PALETTE_TILE_INSET: f32 = 3.0;
const PALETTE_ADD_ICON: &str = "list-add-symbolic";
pub const SWATCH_FG_HALO: f32 = 3.0;
pub const SWATCH_BG_HALO: f32 = 1.0;
pub const STATS_CHIP_HEIGHT: f32 = 16.0;
pub const PROOF_SEGMENTED_HEIGHT: f32 = 26.0;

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
            radii: Radii::capsule(rect),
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

use layer_ui::PropertyHeaderPart;

fn property_header_rows<'a>(
    props: &'a LayerPropertiesView,
    width: f32,
    m: &CapyMetrics,
    mut visit: impl FnMut(PropertyHeaderPart<'a>, Rect),
) -> usize {
    let (mut x, mut rows) = (0.0, 0usize);
    let choice_metrics = m.choice_field_metrics();
    let group_metrics = m.standard_menu_button_metrics();
    for part in props.header_parts() {
        let desired = match part {
            PropertyHeaderPart::Pages => {
                let text_w = props.pages.iter()
                    .map(|p| super::controls::measure_text_width_shared(&p.label, m.typography.header))
                    .fold(0.0_f32, f32::max)
                    .max(props.page.as_deref().map_or(0.0, |p| {
                        super::controls::measure_text_width_shared(p, m.typography.header)
                    }))
                    .ceil();
                choice_metrics.natural_width(false, text_w, m.control_height)
            }
            PropertyHeaderPart::Resource => width,
            PropertyHeaderPart::Group { label, .. } => {
                let text_w = super::controls::measure_text_width_shared(label, m.typography.header).ceil();
                group_metrics.natural_width(false, text_w, m.control_height)
            }
            PropertyHeaderPart::Command { label, .. } => {
                super::controls::measure_text_width_shared(label, m.typography.caption).ceil() + m.spacing.md * 2.0
            }
        };
        let w = desired.ceil().min(width);
        if rows == 0 || x > 0.0 && x + w > width { x = 0.0; rows += 1; }
        visit(part, Rect::new(x, (rows - 1) as f32 * (m.control_height + m.spacing.sm), w, m.control_height));
        x += w + m.spacing.sm;
    }
    rows
}

pub fn paint_property_histogram<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    series: &[(usize, Vec<f32>)],
    disabled: bool,
) {
    let c = &theme.palette;
    let m = &theme.metrics;
    ctx.declare(rect)
        .fill(c.native_control_fill)
        .radius(m.radius.sm)
        .shape(ctk_scene::ShapeKind::Squircle)
        .border(ctk::Border::new(c.border, 1.0))
        .finish();
    let inner = rect.inset(ctk_scene::Edges::all(4.0));
    if inner.width >= 8.0 && inner.height >= 8.0 {
        super::curve::paint_histogram_series(ctx, theme, inner, series, disabled);
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PropertyImportNoteRects {
    pub box_rect: Rect,
    pub badge: Rect,
    pub text: Rect,
    pub report: Rect,
    pub dismiss: Rect,
}

#[allow(clippy::too_many_arguments)]
pub fn paint_property_import_note<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rects: PropertyImportNoteRects,
    summary: &str,
    report_label: &str,
    report_state: Interaction,
    dismiss_label: &str,
    dismiss_state: Interaction,
) -> (Rect, Rect) {
    let m = &theme.metrics;
    let c = &theme.palette;
    let radii = ctk_scene::Radii::uniform(m.radius.control);
    ctx.declare(rects.box_rect)
        .fill(c.warning.with_alpha(if c.dark { 0.16 } else { 0.12 }))
        .radii(radii)
        .border(ctk::Border::new(c.warning.with_alpha(0.45), 1.0))
        .finish();
    let badge_ink = if c.dark { c.panel_opaque } else { c.accent_fg };
    ctx.declare(rects.badge)
        .fill(c.warning)
        .circle()
        .finish();
    ctx.declare(rects.badge)
        .text("!", ctk::TypeStyle { size: 10.0, line_height: 10.0, weight: 700.0 }, badge_ink, TextAlign::Center)
        .finish();
    ctx.declare(rects.text)
        .text(summary, m.typography.caption, c.view_foreground, TextAlign::Start)
        .text_truncate(ctk_scene::TextTruncate::Ellipsis)
        .max_lines(Some(2))
        .finish();
    let link_pad = m.spacing.xs;
    let _ = paint_flat_button_background(ctx, theme, rects.report, report_state);
    let report_style = ctk::TypeStyle { weight: 600.0, ..m.typography.caption };
    let report_text = Rect::new(
        rects.report.x + link_pad,
        rects.report.y + ((rects.report.height - report_style.line_height) * 0.5).round(),
        (rects.report.width - link_pad * 2.0).max(0.0),
        report_style.line_height,
    );
    ctx.declare(report_text)
        .text(report_label, report_style, c.standalone_accent, TextAlign::Start)
        .text_truncate(ctk_scene::TextTruncate::Ellipsis)
        .max_lines(Some(1))
        .finish();
    let _ = paint_flat_button_background(ctx, theme, rects.dismiss, dismiss_state);
    let dismiss_text = Rect::new(
        rects.dismiss.x + link_pad,
        rects.dismiss.y + ((rects.dismiss.height - m.typography.caption.line_height) * 0.5).round(),
        (rects.dismiss.width - link_pad * 2.0).max(0.0),
        m.typography.caption.line_height,
    );
    ctx.declare(dismiss_text)
        .text(dismiss_label, m.typography.caption, c.secondary_text, TextAlign::Start)
        .text_truncate(ctk_scene::TextTruncate::Ellipsis)
        .max_lines(Some(1))
        .finish();
    (report_text, dismiss_text)
}

pub fn wrapped_caption_lines(text: &str, max_width: f32, style: ctk::TypeStyle, max_lines: usize) -> usize {
    if text.is_empty() || max_lines <= 1 || max_width <= 0.0 {
        return 1;
    }
    if super::controls::measure_text_width_shared(text, style).ceil() <= max_width {
        return 1;
    }
    let space_w = super::controls::measure_text_width_shared(" ", style);
    let mut lines = 1usize;
    let mut line_w = 0.0_f32;
    for word in text.split_whitespace() {
        let word_w = super::controls::measure_text_width_shared(word, style).ceil();
        if line_w > 0.0 && line_w + space_w + word_w > max_width {
            lines += 1;
            if lines >= max_lines {
                return max_lines;
            }
            line_w = word_w;
        } else {
            line_w = if line_w > 0.0 { line_w + space_w + word_w } else { word_w };
        }
        let broken = (line_w / max_width).ceil().max(1.0) - 1.0;
        lines += broken as usize;
        line_w -= broken * max_width;
    }
    lines.min(max_lines)
}

fn property_import_note_height(note: &layer_ui::LayerImportNoteView, content_width: f32, m: &CapyMetrics) -> f32 {
    let pad = m.spacing.sm;
    let badge_sz = 14.0_f32;
    let text_w = (content_width - pad * 2.0 - badge_sz - m.spacing.xs).max(1.0);
    let lines = wrapped_caption_lines(&note.summary, text_w, m.typography.caption, 2);
    let text_h = (m.typography.caption.line_height * lines as f32).max(badge_sz);
    let link_h = m.typography.caption.line_height + m.spacing.xs;
    pad * 2.0 + text_h + m.spacing.xs + link_h
}

pub struct PropertyPanelLayout<'a> {
    pub viewport: Rect,
    pub title: Rect,
    pub layer_type: Option<Rect>,
    pub add_filter: Option<Rect>,
    pub actions: Vec<(PropertyHeaderPart<'a>, Rect)>,
    pub import_note: Option<PropertyImportNoteRects>,
    pub histogram: Option<Rect>,
    pub controls: Rect,
    pub choice_label_width: f32,
    pub content_height: f32,
}
impl<'a> PropertyPanelLayout<'a> {
    pub fn measured_height(props: &LayerPropertiesView, content_width: f32, m: &CapyMetrics) -> f32 {
        let rows = property_header_rows(props, content_width, m, |_, _| {});
        properties_content_height(props, content_width, m, rows)
    }

    pub fn compute(viewport: Rect, props: &'a LayerPropertiesView, theme: &CapyTheme) -> Option<Self> {
        let m = &theme.metrics;
        if viewport.width < prm::MIN_BODY_SIZE || viewport.height < prm::MIN_BODY_SIZE { return None; }
        let inset = Span::inset(m.spacing.panel_inset, prm::MIN_VIEWPORT_SIZE);
        let content = place(viewport, inset, inset);
        let title = Rect::new(content.x, content.y, content.width, m.typography.title.line_height);
        let type_y = title.max_y() + m.spacing.sm;
        let width = props.add_filter.as_ref().map_or(0., |menu| theme.menu_button_natural_width(CapyMenuButton::Standard, ctk::SurfaceTone::Opaque, true, theme.metrics.control_height,
            |text| super::controls::measure_text_width_shared(&menu.title, text).ceil()).min(content.width));
        let layer_type = (!props.layer_type.is_empty()).then(|| Rect::new(content.x, type_y + m.spacing.pad_compact,
            (content.width - width - m.spacing.md).max(prm::LAYER_TYPE_MIN_WIDTH), m.typography.header.line_height));
        let add_filter = props.add_filter.as_ref().map(|_| Rect::new(content.max_x() - width, type_y, width, m.control_height));
        let row_step = m.control_height + m.spacing.sm;
        let actions_y = type_y + if layer_type.is_some() || add_filter.is_some() { row_step } else { 0. };
        let mut actions = Vec::new();
        let action_rows = property_header_rows(props, content.width, m, |part, r| actions.push((part, r.translate(content.x, actions_y))));
        let note_y = actions_y + action_rows as f32 * row_step;
        let (import_note, controls_y) = if let Some(note) = props.import_note.as_ref() {
            let pad = m.spacing.sm;
            let badge_sz = 14.0_f32;
            let inner_x = content.x + pad;
            let text_x = inner_x + badge_sz + m.spacing.xs;
            let text_w = (content.max_x() - pad - text_x).max(1.0);
            let lines = wrapped_caption_lines(&note.summary, text_w, m.typography.caption, 2);
            let text_h = (m.typography.caption.line_height * lines as f32).max(badge_sz);
            let link_h = m.typography.caption.line_height + m.spacing.xs;
            let box_h = pad * 2.0 + text_h + m.spacing.xs + link_h;
            let box_rect = Rect::new(content.x, note_y, content.width, box_h);
            let badge = Rect::new(
                inner_x,
                box_rect.y + pad + (m.typography.caption.line_height - badge_sz) * 0.5,
                badge_sz,
                badge_sz,
            );
            let text = Rect::new(text_x, box_rect.y + pad, text_w, text_h);
            let link_y = text.max_y() + m.spacing.xs;
            let link_pad = m.spacing.xs;
            let link_style = ctk::TypeStyle { weight: 600.0, ..m.typography.caption };
            let report_w = (super::controls::measure_text_width_shared(&note.report_label, link_style).ceil() + link_pad * 2.0)
                .min(text_w + link_pad);
            let report = Rect::new((text_x - link_pad).max(inner_x), link_y, report_w, link_h);
            let dismiss_x = report.max_x() + m.spacing.xs;
            let dismiss_w = (super::controls::measure_text_width_shared(&note.dismiss_label, m.typography.caption).ceil() + link_pad * 2.0)
                .min((box_rect.max_x() - pad - dismiss_x).max(0.0));
            let dismiss = Rect::new(dismiss_x, link_y, dismiss_w, link_h);
            (Some(PropertyImportNoteRects { box_rect, badge, text, report, dismiss }), box_rect.max_y() + m.spacing.sm)
        } else {
            (None, note_y)
        };
        let (histogram, controls_y) = if props.histogram {
            let rect = Rect::new(content.x, controls_y, content.width, prm::LEVELS_HISTOGRAM_HEIGHT);
            (Some(rect), rect.max_y() + m.spacing.sm)
        } else {
            (None, controls_y)
        };
        let controls = Rect::new(content.x, controls_y, content.width, 0.);
        let content_height = properties_content_height(props, content.width, m, action_rows).max(viewport.height);
        let max_choice_label = ((content.width - m.spacing.sm) * 0.45)
            .max(m.control_height)
            .min((content.width - m.control_height - m.spacing.sm).max(0.));
        let choice_label_width = props.controls.iter().filter(|c| matches!(c.kind, PropertyKind::Choice { .. }))
            .map(|c| super::controls::measure_text_width_shared(&c.label, m.typography.body).ceil())
            .fold(0., f32::max).min(max_choice_label);
        Some(Self { viewport, title, layer_type, add_filter, actions, import_note, histogram, controls, choice_label_width, content_height })
    }
}

pub struct PropertyControlRects {
    pub label: Rect,
    pub primary: Rect,
    pub secondary: Option<Rect>,
}
impl PropertyControlRects {
    pub fn compute(row: Rect, control: &layer_ui::PropertyControl, m: &CapyMetrics, choice_label_width: f32) -> Self {
        let label = |width| Rect::new(row.x, row.y + m.spacing.md, width, m.typography.label.line_height);
        let (label, primary, secondary) = match &control.kind {
            PropertyKind::Number { .. } => (Rect::ZERO, Rect::new(row.x, row.y, row.width, m.slider_row_height()), None),
            PropertyKind::Toggle => (label((row.width - (m.prop_toggle_width + m.spacing.xs).max(prm::TOGGLE_TRAIL_RESERVE)).max(prm::TOGGLE_LABEL_MIN_WIDTH)),
                properties_toggle_rect(row.max_x(), row.y, m), None),
            PropertyKind::Choice { .. } => {
                let w = choice_label_width;
                (Rect::new(row.x, row.y, w, m.control_height), Rect::new(row.x + w + m.spacing.sm, row.y,
                    (row.width - w - m.spacing.sm).max(0.), m.control_height), None)
            }
            PropertyKind::Color { .. } => {
                let swatch = properties_swatch_rect(row.max_x(), row.y, m);
                let (swatch, bucket) = if control.color_action.is_some() {
                    let width = m.control_height;
                    (swatch.translate(-width - m.spacing.xs, 0.), Some(Rect::new(swatch.max_x() - width, row.y, width, m.control_height)))
                } else { (swatch, None) };
                (label((row.width - prm::COLOR_TRAIL_RESERVE).max(prm::COLOR_LABEL_MIN_WIDTH)), swatch, bucket)
            }
            PropertyKind::Curve => {
                let plot = Rect::new(row.x, row.y, row.width, prm::CURVE_PLOT_HEIGHT);
                (Rect::new(row.x, plot.max_y() + m.spacing.sm, row.width, m.typography.label.line_height), plot, None)
            }
            PropertyKind::Gradient => (Rect::ZERO, row, None),
            PropertyKind::Action { .. } => (Rect::ZERO, Rect::new(row.x, row.y, row.width, m.control_height), None),
        };
        Self { label, primary, secondary }
    }
}

pub fn visit_font_notes<'a>(control: &'a layer_ui::PropertyControl, row: Rect, m: &CapyMetrics, mut visit: impl FnMut(&'a str, bool, Rect)) -> f32 {
    let Some(font) = &control.font else { return 0. };
    let (caption, top) = (m.typography.caption, row.y + properties_control_height(&control.kind, m));
    let mut y = top;
    for note in &font.notes {
        let height = wrapped_caption_lines(note, row.width, caption, prm::FONT_NOTE_LINES) as f32 * caption.line_height;
        visit(note, false, Rect::new(row.x, y, row.width, height));
        y += height + m.spacing.sm;
    }
    if let Some(label) = &font.original {
        let width = (super::controls::measure_text_width_shared(label, caption).ceil() + m.spacing.md * 2.).min(row.width);
        visit(label, true, Rect::new(row.x, y, width, m.control_height));
        y += m.control_height + m.spacing.sm;
    }
    y - top
}

pub fn properties_control_height(kind: &PropertyKind, m: &CapyMetrics) -> f32 {
    match kind {
        PropertyKind::Number { .. } => m.slider_row_height() + m.spacing.sm,
        PropertyKind::Curve => prm::CURVE_ROW_HEIGHT,
        PropertyKind::Gradient => super::controls::gradient_editor_height(m),
        _ => m.control_height + m.spacing.sm,
    }
}

pub fn visit_property_controls(
    props: &LayerPropertiesView, m: &CapyMetrics, rect: Rect,
    mut visit: impl FnMut(usize, &layer_ui::PropertyControl, Rect, Option<(&str, Rect)>),
) -> f32 {
    let mut y = rect.y;
    let mut previous_section = None;
    for (idx, control) in props.controls.iter().enumerate() {
        let section = control.section.as_deref().filter(|sec| previous_section != Some(*sec)).map(|sec| {
            previous_section = Some(sec);
            let r = Rect::new(rect.x, y + m.spacing.xs, rect.width, m.typography.label.line_height);
            y += prm::SECTION_HEIGHT;
            (sec, r)
        });
        let field = properties_control_height(&control.kind, m);
        let height = field + visit_font_notes(control, Rect::new(rect.x, y, rect.width, field), m, |_, _, _| {});
        visit(idx, control, Rect::new(rect.x, y, rect.width, height), section);
        y += height;
    }
    y - rect.y
}

fn properties_content_height(props: &LayerPropertiesView, content_width: f32, m: &CapyMetrics, action_rows: usize) -> f32 {
    let has_type = !props.layer_type.is_empty() || props.add_filter.is_some();
    let row_gap = m.spacing.sm;
    let note_height = props.import_note.as_ref().map_or(0.0, |note| property_import_note_height(note, content_width, m) + row_gap);
    let hist_height = if props.histogram { prm::LEVELS_HISTOGRAM_HEIGHT + row_gap } else { 0.0 };
    let trailing_gap = if props.controls.last().is_some_and(|c| matches!(c.kind, PropertyKind::Curve | PropertyKind::Gradient)) { 0. } else { row_gap };
    2. * m.spacing.panel_inset + m.typography.title.line_height + row_gap
        + (m.control_height + row_gap) * (usize::from(has_type) + action_rows) as f32
        + note_height
        + hist_height
        + visit_property_controls(props, m, Rect::new(0., 0., content_width, 0.), |_, _, _, _| {}) - trailing_gap
}

#[derive(Clone, Copy, Hash)]
enum StatsSlot { Metric(usize), Plot, Divider, Heading, MemoryMetric(usize), MemoryMeter(usize), Recording, Copy, CrashReport }

fn visit_stats_slots(stats: Option<&StatsView>, crash_report: bool, m: &CapyMetrics, rect: Rect, mut visit: impl FnMut(Rect, StatsSlot)) -> f32 {
    let (rows, chart_after) = stats.map_or((3, 2), |s| (s.rows.len(), s.chart_after_rows.min(s.rows.len())));
    let memory_rows = stats.map_or(&[][..], |s| s.memory.rows.as_slice());
    let plot_h = m.drawer_scaled(stm::PLOT_HEIGHT);
    let mem_bar_h = m.drawer_scaled(stm::MEM_BAR_HEIGHT);
    let line = m.typography.body.line_height;
    let group_gap = m.spacing.md;
    let mut y = rect.y;
    let mut row = |height, gap, slot| {
        visit(Rect::new(rect.x, y, rect.width, height), slot);
        y += height + gap;
    };
    for idx in 0..=rows {
        if idx == chart_after { row(plot_h, group_gap, StatsSlot::Plot); }
        if idx < rows { row(line, group_gap, StatsSlot::Metric(idx)); }
    }
    row(m.spacing.separator, group_gap, StatsSlot::Divider);
    row(line, if memory_rows.is_empty() { group_gap } else { m.spacing.lg }, StatsSlot::Heading);
    for (idx, metric) in memory_rows.iter().enumerate() {
        let gap = if idx + 1 == memory_rows.len() { group_gap } else { m.spacing.lg };
        if metric.meter.is_some() {
            row(line, 3., StatsSlot::MemoryMetric(idx));
            row(mem_bar_h, gap, StatsSlot::MemoryMeter(idx));
        } else {
            row(line, gap, StatsSlot::MemoryMetric(idx));
        }
    }
    row(m.spacing.separator, group_gap, StatsSlot::Divider);
    row(m.control_height, m.spacing.sm, StatsSlot::Recording);
    row(m.control_height, if crash_report { m.spacing.sm } else { 0. }, StatsSlot::Copy);
    if crash_report { row(m.control_height, 0., StatsSlot::CrashReport); }
    y - rect.y
}

pub fn stats_content_height(stats: Option<&StatsView>, crash_report: bool, m: &CapyMetrics) -> f32 {
    visit_stats_slots(stats, crash_report, m, Rect::ZERO, |_, _| {})
}

static SIZE_PRESETS: std::sync::LazyLock<Vec<layer_ui::BrushSizePreset>> =
    std::sync::LazyLock::new(|| brush_size_presets().collect());

pub struct BrushSizeGrid {
    grid: Grid,
    presets: bool,
    slider_height: f32,
    top: f32,
}

impl BrushSizeGrid {
    pub fn new(width: f32, slider: bool, presets: bool, metrics: &CapyMetrics) -> Self {
        let text = metrics.typography.body;
        let label_width = if presets {
            thread_local! {
                #[cfg_attr(target_os = "android", allow(clippy::missing_const_for_thread_local))]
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
        let tile = layer_ui::brush_size_tile([label_width, text.line_height]).map(|v| metrics.drawer_scaled(v));
        let gap = metrics.drawer_scaled(TileStyle::Small.gap());
        let grid = Grid::fixed_cells(width, tile, [gap, gap], None);
        let slider_height = if slider { metrics.drawer_scaled(sm::SLIDER_HEIGHT) } else { 0.0 };
        let top = slider_height + if slider && presets { metrics.spacing.md } else { 0.0 };
        Self { grid, presets, slider_height, top }
    }

    pub fn slider_rect(&self, viewport: Rect) -> Option<Rect> {
        (self.slider_height > 0.0).then(|| Rect::new(viewport.x, viewport.y, viewport.width, self.slider_height))
    }

    pub fn height(&self) -> f32 {
        self.top + if self.presets { self.grid.height(SIZE_PRESETS.len()) } else { 0.0 }
    }

    pub fn visible(&self, viewport: Rect, scroll_y: f32) -> impl Iterator<Item = (usize, &'static layer_ui::BrushSizePreset, Rect)> + '_ {
        let range = if self.presets {
            self.grid.visible_cells(SIZE_PRESETS.len(), scroll_y - self.top, viewport.height)
        } else {
            0..0
        };
        let start = range.start;
        SIZE_PRESETS[range].iter().enumerate().map(move |(offset, preset)| {
            let index = start + offset;
            let cell = self.grid.cell(viewport.width, index).translate(viewport.x, viewport.y + self.top);
            (index, preset, cell)
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaletteSwatchGeometry {
    pub viewport: Rect,
    pub grid_rect: Rect,
    pub grid: PaletteGridLayout,
    pub scroll_id: ctk_scene::ScrollId,
    pub built_offset: f32,
    pub swatch_count: usize,
    pub outer_scroll: bool,
}

impl PaletteSwatchGeometry {
    pub fn sampled(mut self, offsets: &[ctk::ScrollHitOffset]) -> Self {
        self.built_offset -= offsets.iter().find(|o| o.scroll_id == self.scroll_id).map_or(0., |o| o.delta_y);
        self
    }
    pub fn in_outer_scroll(mut self, outer_viewport: Rect, outer_offset: f32) -> Self {
        self.viewport = outer_viewport;
        self.built_offset = outer_offset;
        self.outer_scroll = true;
        self
    }
    pub fn visible_grid(self) -> Rect {
        let grid_h = self.grid.height_for_rows(self.grid.rows_for_cells(self.swatch_count + 1)) as f32;
        Rect::new(self.grid_rect.x, self.grid_rect.y - self.built_offset, self.grid_rect.width, grid_h)
            .intersect(self.viewport)
    }
    pub fn max_scroll(self) -> f32 {
        (self.grid.height_for_rows(self.grid.rows_for_cells(self.swatch_count + 1)) as f32 - self.viewport.height).max(0.0)
    }
    pub fn slot_at(self, pos: [f32; 2]) -> Option<usize> {
        if !self.visible_grid().contains(pos) { return None; }
        let point = [pos[0] - self.grid_rect.x, pos[1] - (self.grid_rect.y - self.built_offset)];
        self.grid.slot_at(point, self.swatch_count + 1)
    }
}

pub struct PalettePanelRects {
    pub history: Rect,
    pub history_divider: Rect,
    pub scroll_vp: Rect,
    pub scroll_divider: Rect,
    pub sel_r: Rect,
    pub info: PaletteInfoRects,
}

impl PalettePanelRects {
    fn grid_outset(m: &CapyMetrics) -> f32 {
        if m.drawer.palette_swatches_flush { m.drawer.palette_tile_inset } else { 0.0 }
    }
    pub fn grid_span(body_width: f32, m: &CapyMetrics) -> (f32, f32) {
        let pad = m.spacing.panel_inset;
        if let Some(wheel_w) = m.drawer.palette_swatch_span {
            let max_w = (body_width - pad * 2.0).max(crate::metrics::palettes::MIN_INNER_WIDTH);
            let grid_w = (wheel_w + m.drawer.palette_tile_inset * 2.0)
                .min(max_w)
                .max(crate::metrics::palettes::MIN_INNER_WIDTH.min(max_w));
            return (((body_width - grid_w) * 0.5).round(), grid_w);
        }
        let grid_pad = pad - Self::grid_outset(m);
        (grid_pad, (body_width - grid_pad * 2.0).max(crate::metrics::palettes::MIN_INNER_WIDTH))
    }
    pub fn grid(body_width: f32, m: &CapyMetrics) -> PaletteGridLayout {
        let (_, grid_w) = Self::grid_span(body_width, m);
        let grid = if m.drawer.palette_swatch_span.is_some() { PaletteGridLayout::paired } else { PaletteGridLayout::new_scaled };
        grid(grid_w.round() as i32, m.drawer.palette_tile, m.drawer.palette_gap)
    }
    pub fn measured_height(grid: PaletteGridLayout, count: usize, m: &CapyMetrics) -> (f32, layer_ui::PanelScrollMeasurement) {
        let rows = grid.rows_for_cells(count).clamp(PaletteGridLayout::VIEWPORT_MIN_ROWS, PaletteGridLayout::VIEWPORT_MAX_ROWS);
        Self::measured_height_for_rows(grid, rows, m)
    }
    pub fn measured_height_for_rows(grid: PaletteGridLayout, rows: usize, m: &CapyMetrics) -> (f32, layer_ui::PanelScrollMeasurement) {
        let pitch = grid.pitch as f32;
        let fixed = m.spacing.panel_inset * 2. + grid.height_for_rows(1) as f32
            + 4. * m.spacing.md + 2. * m.spacing.separator + PaletteInfoRects::height(m);
        (fixed + grid.height_for_rows(rows) as f32, layer_ui::PanelScrollMeasurement { fixed_height: fixed, unit_height: pitch })
    }
    pub fn footer_widths<T, O>(
        ctx: &PaintCtx<'_, T, O>, theme: &CapyTheme,
        palette: &str, name: &str, detail: &str, state: Interaction,
    ) -> [f32; 2] {
        use ctk::style::MenuButtonCatalog;
        const SELECTOR_MAX_CHARS: usize = 14;
        let m = &theme.metrics;
        let style = theme.menu_button_style(CapyMenuButton::PaletteSelector, ctx.tone, state);
        let prefix = palette.char_indices().nth(SELECTOR_MAX_CHARS).map_or(palette, |(end, _)| &palette[..end]);
        let selector = style.metrics.natural_width(false, ctx.measure_text(prefix, style.text, None).width, m.control_height).ceil();
        let info = (ctx.measure_text(name, m.typography.body, None).width + 2. * m.spacing.md)
            .max(ctx.measure_text(detail, m.typography.caption, None).width + m.spacing.md).ceil();
        [selector, info]
    }
    pub fn browser(&self, m: &CapyMetrics) -> super::panel_layout::ListPanelLayout {
        let header = Rect::new(self.history_divider.x, self.history.y, self.history_divider.width, self.history.height);
        let controls = place(header, Span::FILL, Span::start(0., m.control_height));
        let top = controls.max_y() + m.spacing.md;
        let list = Rect::new(controls.x, top, controls.width, (self.scroll_divider.y - m.spacing.md - top).max(0.));
        super::panel_layout::ListPanelLayout { controls, content: list, viewport: list }
    }

    pub fn compute(body: Rect, hist_rows: usize, grid: PaletteGridLayout, swatches: usize, widths: [f32; 2], m: &CapyMetrics) -> Self {
        Self::compute_in(body, hist_rows, grid, swatches, widths, m, false)
    }

    pub fn compute_in(body: Rect, hist_rows: usize, grid: PaletteGridLayout, swatches: usize, [selector, info]: [f32; 2], m: &CapyMetrics, unbounded_grid: bool) -> Self {
        let pad = m.spacing.panel_inset;
        let (x, inner_w) = (body.x + pad, (body.width - pad * 2.0).max(crate::metrics::palettes::MIN_INNER_WIDTH));
        let (grid_off, grid_w) = Self::grid_span(body.width, m);
        let grid_x = body.x + grid_off;
        let footer_height = PaletteInfoRects::height(m);
        let foot_y = body.max_y() - pad - footer_height;
        let sep2_y = foot_y - m.spacing.md - m.spacing.separator;
        let history_room = sep2_y - 2.0 * m.spacing.md - m.spacing.separator - (body.y + pad);
        let fitting = ((history_room + grid.gap as f32) / grid.pitch as f32).floor().max(1.0) as usize;
        let history = Rect::new(grid_x, body.y + pad, grid_w, grid.height_for_rows(hist_rows.min(fitting)) as f32);
        let sep1_y = history.max_y() + m.spacing.md;
        let scroll_y = sep1_y + m.spacing.separator + m.spacing.md;
        let max_grid_h = if unbounded_grid {
            grid.height_for_rows(grid.rows_for_cells(swatches).max(1)) as f32
        } else {
            grid.preferred_viewport_height(swatches) as f32
        };
        let scroll_height = (sep2_y - m.spacing.md - scroll_y).max(0.).min(max_grid_h);
        let scroll_vp = Rect::new(grid_x, scroll_y, grid_w, scroll_height);
        let available = (inner_w - m.spacing.sm).max(0.);
        let min = crate::metrics::palettes::SELECTOR_MIN_WIDTH.min(available);
        let max = (available - crate::metrics::palettes::INFO_MIN_WIDTH).max(min);
        let sel_w = if selector + info <= available { selector } else { available * selector / (selector + info).max(1.) }.clamp(min, max);
        let sel_r = Rect::new(x, foot_y + ((footer_height - m.control_height) * 0.5).floor(), sel_w, m.control_height);
        let info_x = sel_r.max_x() + m.spacing.sm;
        let info = PaletteInfoRects::compute(Rect::new(info_x, foot_y, (body.max_x() - pad - info_x).max(crate::metrics::palettes::INFO_MIN_WIDTH), footer_height), m);
        let divider = |y| Rect::new(x, y, inner_w, m.spacing.separator);
        Self { history, history_divider: divider(sep1_y),
            scroll_vp, scroll_divider: divider(sep2_y), sel_r, info }
    }
}

#[derive(Clone, Copy)]
pub enum PaletteCell<'a> {
    Expand { expanded: bool },
    History { index: usize, color: layer_core::color::RgbColor },
    Empty,
    Saved { palette: u64, value: &'a layer_ui::SavedColor, selected: bool, geometry: PaletteSwatchGeometry },
    Add { palette: u64 },
}

impl PaletteCell<'_> {
    pub fn icon(self) -> Option<&'static str> {
        match self {
            Self::Expand { expanded } => Some(if expanded { "pan-up-symbolic" } else { "pan-down-symbolic" }),
            Self::Add { .. } => Some(PALETTE_ADD_ICON),
            _ => None,
        }
    }
    pub fn paint_ghost<T, O>(
        ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, color: layer_core::color::RgbColor,
        display: (f32, SdrRendition), selected: bool,
    ) {
        let state = Interaction::default().with(Interaction::SELECTED, selected);
        ctk::PickupGhost { rect, removing: false }.paint(ctx, theme, |ctx, rect| {
            paint_palette_swatch_tile(ctx, theme, rect, Some(crate::theme::linear_srgb_from_rgb_color(color)), display.0, display.1, selected, state);
        });
    }
    pub fn paint<T, O>(self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect,
        display: (f32, SdrRendition), state: Interaction,
    ) {
        let (key, color, selected) = match self {
            Self::Expand { expanded } => {
                paint_flat_icon_button(ctx, theme, rect, self.icon().unwrap(), theme.metrics.icon.sm, state.with(Interaction::SELECTED, expanded));
                return;
            }
            Self::Add { .. } => return paint_palette_add_tile(ctx, theme, rect, state),
            Self::History { index, color } => (Some(ctk::hash_key(("palette-history", index))), Some(color), false),
            Self::Saved { palette, value, selected, .. } => (Some(ctk::hash_key(("palette-swatch", palette, value.id))), Some(value.color), selected),
            Self::Empty => (None, None, false),
        };
        let paint_swatch = |ctx: &mut PaintCtx<'_, T, O>, state: Interaction| {
            paint_palette_swatch_tile(ctx, theme, rect, color.map(crate::theme::linear_srgb_from_rgb_color), display.0, display.1,
                selected, state.with(Interaction::SELECTED, selected));
        };
        match key {
            Some(key) => ctx.press_surface(key, rect, state, theme.press(), paint_swatch),
            None => paint_swatch(ctx, state),
        }
    }
}

pub fn palette_choice_rows(count: usize, m: &CapyMetrics) -> ctk::VirtualList {
    let height = m.drawer.tile_scale.map_or_else(
        || (m.typography.body.line_height.max(18.) + 2. * m.spacing.sm).max(m.control_height),
        layer_ui::DrawerScale::row_height,
    );
    ctk::VirtualList::new(count, height, height)
}

pub const PALETTE_PREVIEW_RADIUS: f32 = 3.0;

pub fn paint_palette_choice<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, row: Rect,
    palette: &layer_ui::ColorPalette, display: (f32, SdrRendition), state: Interaction,
) {
    let m = &theme.metrics;
    let ink = if m.drawer.tile_scale.is_some() {
        Button::new(CapyButton::ListRow, row).state(state).paint(ctx, theme);
        if state.contains(Interaction::DISABLED) {
            theme.palette.secondary_text.with_alpha(0.42)
        } else if state.contains(Interaction::SELECTED) {
            theme.palette.accent
        } else {
            theme.palette.text
        }
    } else {
        paint_flat_button_background(ctx, theme, row, state)
    };
    let pad_x = if m.drawer.tile_scale.is_some() { m.drawer.padding } else { m.spacing.sm };
    let content = Rect::new(
        row.x + pad_x,
        row.y + m.spacing.sm,
        (row.width - pad_x * 2.0).max(0.0),
        (row.height - m.spacing.sm * 2.0).max(0.0),
    );
    let colors = layer_ui::ColorLibrary::preview_colors(palette);
    let count = colors.len();
    let swatch_w = m.drawer_scaled(12.0);
    let swatch_h = m.drawer_scaled(18.0).min(content.height);
    let width = (swatch_w * count as f32).min(content.width);
    let preview = place(content, Span::End { inset: 0., size: width }, Span::Center { size: swatch_h });
    let label = place(content, Span::Fill { before: 0., after: width + m.spacing.md, min: 0. },
        Span::Center { size: m.typography.body.line_height });
    ctx.declare(label).text(&palette.name[..], m.typography.body, ink, TextAlign::Start)
        .text_truncate(TextTruncate::Ellipsis).max_lines(Some(1)).finish();
    let preview_radii = Radii::uniform(m.drawer_scaled(PALETTE_PREVIEW_RADIUS));
    ctx.with_clip(preview, preview_radii, |ctx| {
        for (index, color) in colors.enumerate() {
            let dx = width / count as f32;
            let rect = Rect::new(preview.x + index as f32 * dx, preview.y, dx, preview.height);
            let mut spec = HdrSwatchTileSpec::tile(rect, Some(crate::theme::linear_srgb_from_rgb_color(color)),
                display.0, display.1, false, false, state);
            spec.radii = Radii::uniform(0.);
            paint_swatch_fill(ctx, theme, &spec);
        }
    });
}

pub struct PalettePanelPaint<'a> {
    pub rects: PalettePanelRects,
    pub palette: &'a layer_ui::ColorPalette,
    pub name: String,
    pub detail: String,
    grid: PaletteGridLayout,
    history: &'a [layer_core::color::RgbColor],
    expanded: bool,
    pub selected: Option<u64>,
}

pub struct PalettePanelPaintSpec<'a> {
    pub library: &'a layer_ui::ColorLibrary,
    pub colors: &'a layer_ui::ColorState,
    pub localizer: &'a Localizer,
    pub expanded: bool,
    pub selector_state: Interaction,
    pub unbounded_grid: bool,
}

impl<'a> PalettePanelPaint<'a> {
    pub fn compute<T, O>(ctx: &PaintCtx<'_, T, O>, theme: &CapyTheme, body: Rect, spec: PalettePanelPaintSpec<'a>) -> Option<Self> {
        use crate::metrics::palettes::{MIN_BODY_HEIGHT, MIN_BODY_WIDTH};
        if body.width < MIN_BODY_WIDTH || body.height < MIN_BODY_HEIGHT { return None; }
        let m = &theme.metrics;
        let palette = spec.library.active_palette();
        let (selected, name) = spec.library.selected_color_info(spec.colors.definition(), spec.localizer);
        let detail = layer_ui::ColorLibrary::color_detail(spec.colors);
        let grid = PalettePanelRects::grid(body.width, m);
        let widths = PalettePanelRects::footer_widths(ctx, theme, &palette.name, &name, &detail, spec.selector_state);
        let rects = PalettePanelRects::compute_in(body, Self::history_rows(spec.expanded), grid, palette.swatches.len() + 1, widths, m, spec.unbounded_grid);
        Some(Self { rects, palette, name, detail, grid, history: &spec.library.history, expanded: spec.expanded, selected })
    }

    fn history_rows(expanded: bool) -> usize { if expanded { 4 } else { 1 } }
    fn cell(&self, area: Rect, index: usize) -> Rect {
        crate::theme::bounds_to_rect(self.grid.cell(index)).translate(area.x, area.y)
    }
    pub fn history_cells(&self) -> impl Iterator<Item = (Rect, PaletteCell<'a>)> + '_ {
        let cols = self.grid.columns as usize;
        let expand_index = cols.saturating_sub(1);
        let rows = (self.rects.history.height.round() as i32 + self.grid.gap) / self.grid.pitch;
        (0..cols * rows.max(1) as usize).map(move |slot| {
            let cell = if slot == expand_index {
                PaletteCell::Expand { expanded: self.expanded }
            } else {
                let index = slot - usize::from(slot > expand_index);
                self.history.get(index).copied().map_or(PaletteCell::Empty, |color| PaletteCell::History { index, color })
            };
            (self.cell(self.rects.history, slot), cell)
        })
    }
    pub fn scroll_height(&self) -> f32 {
        (self.grid.height_for_rows(self.grid.rows_for_cells(self.palette.swatches.len() + 1)) as f32).max(self.rects.scroll_vp.height)
    }
    pub fn swatch_geometry(&self, scope: ctk::ScrollScope) -> PaletteSwatchGeometry {
        PaletteSwatchGeometry {
            viewport: self.rects.scroll_vp,
            grid_rect: self.rects.scroll_vp,
            grid: self.grid,
            scroll_id: scope.scroll_id,
            built_offset: scope.offset_y,
            swatch_count: self.palette.swatches.len(),
            outer_scroll: false,
        }
    }
    pub fn saved_cells<'b>(&'b self, scope: ctk::ScrollScope, order: Option<&'b [u64]>) -> impl Iterator<Item = (Rect, PaletteCell<'a>)> + 'b {
        let geometry = self.swatch_geometry(scope);
        let swatches = &self.palette.swatches;
        let count = swatches.len() + 1;
        let cols = self.grid.columns as usize;
        let rows = visible_rows(self.grid.rows_for_cells(count), scope.offset_y, self.rects.scroll_vp.height, self.grid.pitch as f32);
        ((rows.start * cols).min(count)..(rows.end * cols).min(count)).map(move |index| {
            let cell = if let Some(original) = swatches.get(index) {
                let value = order.and_then(|order| order.get(index)).and_then(|id| swatches.iter().find(|s| s.id == *id)).unwrap_or(original);
                PaletteCell::Saved { palette: self.palette.id, value, selected: self.selected == Some(value.id), geometry }
            } else { PaletteCell::Add { palette: self.palette.id } };
            (self.cell(self.rects.scroll_vp, index), cell)
        })
    }
}

use super::ElementKind;

pub struct StatsPanelLayout<'a> {
    pub recording: Rect,
    pub copy: Rect,
    pub crash_report: Option<Rect>,
    pub tips: Vec<(Rect, &'a layer_ui::Tip)>,
}

#[allow(clippy::too_many_arguments)]
pub fn paint_stats_panel<'a, T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect,
    stats: Option<&'a StatsView>, crash_report: bool, loc: &Localizer, parent: accesskit::NodeId, mut record: impl FnMut(ElementKind, Rect, Option<&str>),
) -> StatsPanelLayout<'a> {
    let (mut recording, mut copy, mut report) = (Rect::default(), Rect::default(), None);
    let mut tips = Vec::new();
    let mut tip = |r: Rect, tip: Option<&'a layer_ui::Tip>| if let Some(tip) = tip.filter(|tip| !tip.is_empty()) { tips.push((r, tip)); };
    let samples = stats.map_or(&[][..], |s| s.samples.as_slice());
    let budget = stats.map_or(StatsView::FRAME_BUDGET_MS, |s| if s.budget_ms > 0.0 { s.budget_ms } else { StatsView::FRAME_BUDGET_MS });
    let fallback = [("CPU · ms", "—"), ("GPU · ms", "—"), ("FPS", "—")];
    let memory_title = loc.text(MessageId::DIAGNOSTICS_MEMORY_TITLE);
    visit_stats_slots(stats, crash_report, &theme.metrics, rect, |r, slot| match slot {
        StatsSlot::Metric(idx) | StatsSlot::MemoryMetric(idx) => {
            let (group, label, value, chip, warning) = if let StatsSlot::MemoryMetric(_) = slot {
                let row = &stats.unwrap().memory.rows[idx];
                tip(r, Some(&row.tip));
                ("memory", row.label.as_str(), row.value.as_str(), row.chip.as_ref().map(|ch| (ch.label.as_ref(), ch.warning)), row.warning)
            } else {
                tip(r, stats.map(|s| &s.rows[idx].tip));
                let (label, value) = stats.map_or_else(|| fallback[idx], |s| (s.rows[idx].label.as_str(), s.rows[idx].value.as_str()));
                ("metric", label, value, None, false)
            };
            let (caption, number) = paint_stats_metric_row(ctx, theme, r, label, value, chip, warning);
            for (field, painted, text) in [("name", caption, label), ("value", Some(number), value)] {
                let Some(painted) = painted else { continue };
                record(ElementKind::TextRun, painted, Some(text));
                if ctx.declares_a11y() && let Some((world, _)) = ctx.resolve_hit_rect(painted) {
                    let visible = world.intersect(rect);
                    if !visible.is_empty() {
                        let node = ctk::a11y::keyed_node(parent.0, ("stats", slot, field));
                        ctx.a11y(Some(parent), node, || ctk::a11y::label_node(format!("stats-{group}-{idx}-{field}"), text, visible));
                    }
                }
            }
        }
        StatsSlot::Plot => {
            paint_stats_plot(ctx, theme, r, samples, budget);
            record(ElementKind::CustomDrawing, r, None);
        }
        StatsSlot::Divider => Separator { class: CapySeparator::Border, rect: r }.paint(ctx, theme),
        StatsSlot::Heading => {
            let title = stats.map(|s| s.memory.title.as_str()).filter(|t| !t.is_empty()).unwrap_or(memory_title.as_ref());
            let chip = stats.and_then(|s| s.memory.chip.as_ref()).map(|ch| (ch.label.as_ref(), ch.warning));
            let note = stats.map_or("", |s| s.memory.note.as_str());
            tip(r, stats.map(|s| &s.memory.tip));
            paint_stats_section_header(ctx, theme, r, title, note, chip, &mut record);
        }
        StatsSlot::MemoryMeter(idx) => {
            tip(r, stats.map(|s| &s.memory.rows[idx].tip));
            if let Some(meter) = &stats.unwrap().memory.rows[idx].meter {
                paint_stats_memory_bar(ctx, theme, r, meter);
                record(ElementKind::CustomDrawing, r, None);
            }
        }
        StatsSlot::Recording => recording = r,
        StatsSlot::Copy => copy = r,
        StatsSlot::CrashReport => report = Some(r),
    });
    StatsPanelLayout { recording, copy, crash_report: report, tips }
}

pub fn properties_toggle_rect(right: f32, y: f32, m: &CapyMetrics) -> Rect {
    Rect::new(right - m.prop_toggle_width, y + (m.control_height - m.prop_toggle_height) * 0.5, m.prop_toggle_width, m.prop_toggle_height)
}

pub fn paint_property_toggle<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, on: bool, state: Interaction) {
    ToggleSwitch { class: crate::CapyToggle::Panel, rect, on, state }.paint(ctx, theme);
}

pub fn properties_swatch_rect(right: f32, y: f32, m: &CapyMetrics) -> Rect {
    Rect::new(right - prm::SWATCH_WIDTH, y + m.spacing.xs, prm::SWATCH_WIDTH, m.control_height - m.spacing.sm)
}



pub const COMPARE_SPRING: ctk::SpringParams = ctk::SpringParams::new(0.4, 1.0, 1150.0);
const HELD_THUMB_GROWTH: f32 = 0.4;

#[derive(Clone, Copy)]
pub struct ColorWheelHold<'a> {
    pub key: u64,
    pub hold: Option<&'a layer_ui::ColorHold>,
}

impl ColorWheelHold<'_> {
    fn share<T, O>(self, ctx: &mut PaintCtx<'_, T, O>, part: ColorHeld) -> f32 {
        let held = self.hold.is_some_and(|hold| hold.held == part);
        ctx.transition_value((self.key, part), f32::from(u8::from(held)), Some(ctk::Transition::spring(ctk::AnimProp::Scale, COMPARE_SPRING.curve())))
    }
}

fn opaque_linear(color: layer_core::color::RgbColor) -> [f32; 4] {
    let linear = color.linear_in(layer_core::color::RgbSpace::Srgb).unwrap_or(color.rgba);
    [linear[0], linear[1], linear[2], 1.0]
}

#[allow(clippy::too_many_arguments)]
fn paint_color_wheel_markers<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    wheel_r: Rect,
    colors: &layer_ui::ColorState,
    hue: f32,
    live: [f32; 4],
    headroom: f32,
    rendition: SdrRendition,
    hold: ColorWheelHold<'_>,
) -> f32 {
    let Some(geom) = layer_ui::ColorWheelGeometry::new(wheel_r.width) else { return 1. };
    let mr = geom.marker_radius();
    let at = |p: [f32; 2]| [wheel_r.x + p[0], wheel_r.y + p[1]];
    let (ring, intensity) = (hold.share(ctx, ColorHeld::HueRing), hold.share(ctx, ColorHeld::Intensity));
    let shares = CompareShares { centered: hold.share(ctx, ColorHeld::Field), finger: hold.share(ctx, ColorHeld::FingerField) };
    let (center, radius) = geom.compare_circle(colors.wheel_marker(&geom), shares);
    let field_hold = hold.hold.filter(|held| matches!(held.held, ColorHeld::Field | ColorHeld::FingerField));
    let before = field_hold.map_or(live, |held| opaque_linear(held.before));
    paint_split_marker(ctx, theme, at(center), radius, [live, before], headroom, rendition);
    let (hp, hs) = (colors.wheel_hue_marker(&geom, hue), colors.wheel_hue_color_in(hue, layer_core::color::RgbSpace::Srgb));
    let dec = |v: f32| layer_core::color::RgbSpace::Srgb.decode(f64::from(v)) as f32;
    paint_color_marker(ctx, theme, at(hp), mr * (1. + HELD_THUMB_GROWTH * ring), [dec(hs[0]), dec(hs[1]), dec(hs[2]), 1.0], 0.0, rendition);
    1. + HELD_THUMB_GROWTH * intensity
}

pub(super) fn paint_color_wheel_disc<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, rect: Rect,
    colors: &layer_ui::ColorState, headroom: f32, rendition: SdrRendition,
) {
    let hue = colors.wheel_components()[0];
    let shape = match colors.shape { ColorShape::Circle => 0., ColorShape::Square => 1., ColorShape::Triangle => 2. };
    let ok = layer_ui::okhsv_hue_parameters(colors.rgb_space(), hue);
    let gain = if headroom > 0. { colors.hdr_intensity().exp2() } else { 1. };
    paint_color_wheel_cmd(ctx, rect, [hue, shape, gain, headroom, ok[0], ok[1], ok[2], ok[3], rendition.exposure, rendition.headroom, 1., 0.]);
}

#[allow(clippy::too_many_arguments)]
pub fn paint_color_wheel<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect,
    colors: &layer_ui::ColorState, headroom: f32, rendition: SdrRendition, hold: ColorWheelHold<'_>,
) -> f32 {
    let hue = colors.wheel_components()[0];
    paint_color_wheel_disc(ctx, rect, colors, headroom, rendition);
    paint_color_wheel_markers(ctx, theme, rect, colors, hue, opaque_linear(colors.definition()), headroom, rendition, hold)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ColorPanelButton {
    Swatch(layer_ui::ColorSlot),
    Shape(ColorShape, f32),
    Swap,
    Edit,
    Readout,
}

#[derive(Clone, Copy)]
pub struct ColorPanelItem {
    pub rect: Rect,
    pub kind: ColorPanelButton,
}
pub enum ColorPanelPaint {
    Button(Option<&'static str>),
    Readout(Option<(Rect, [Rect; 3])>),
}

impl ColorPanelItem {
    pub fn key(self) -> u64 {
        match self.kind {
            ColorPanelButton::Swatch(slot) => ctk::hash_key((1u8, std::mem::discriminant(&slot))),
            ColorPanelButton::Shape(shape, _) => ctk::hash_key((2u8, std::mem::discriminant(&shape))),
            ColorPanelButton::Swap => ctk::hash_key(3u8),
            ColorPanelButton::Edit => ctk::hash_key((4u8, 0u64)),
            ColorPanelButton::Readout => ctk::hash_key(5u8),
        }
    }
    pub fn circle(self) -> bool { self.kind != ColorPanelButton::Readout }
    pub fn enabled(self, colors: &layer_ui::ColorState) -> bool { self.kind != ColorPanelButton::Edit || !colors.transparent() }
    pub fn label(self, colors: &layer_ui::ColorState, hdr: bool, loc: &Localizer) -> String {
        use layer_ui::ColorSlot::*;
        match self.kind {
            ColorPanelButton::Swatch(slot) => loc.text(match slot {
                Foreground => MessageId::COMMANDS_FOREGROUND_COLOR, Background => MessageId::COMMANDS_BACKGROUND_COLOR,
                Transparent => MessageId::COMMANDS_TRANSPARENT_PAINT, Temporary => unreachable!(),
            }).to_string(),
            ColorPanelButton::Shape(shape, _) => layer_ui::NativeCaption::ColorShape { shape }.message(loc),
            ColorPanelButton::Swap => loc.text(MessageId::COMMANDS_SWAP_FOREGROUND_AND_BACKGROUND).to_string(),
            ColorPanelButton::Edit => loc.text(MessageId::NATIVE_COLOR_EDIT).to_string(),
            ColorPanelButton::Readout => colors.picker_description_localized(layer_core::color::RgbSpace::Srgb, hdr, loc),
        }
    }
    #[allow(clippy::too_many_arguments)]
    pub fn paint<T, O>(self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, colors: &layer_ui::ColorState,
        headroom: f32, rendition: SdrRendition, preview_sdr: bool, state: Interaction) -> ColorPanelPaint {
        use layer_ui::ColorSlot::*;
        match self.kind {
            ColorPanelButton::Swatch(slot) => {
                let lin = crate::theme::linear_srgb_from_rgb_color;
                let (rgba, halo) = match slot {
                    Foreground => (Some(lin(colors.foreground)), SWATCH_FG_HALO),
                    Background => (Some(lin(colors.background)), SWATCH_BG_HALO),
                    Transparent => (None, SWATCH_BG_HALO), Temporary => unreachable!(),
                };
                paint_hdr_swatch_tile(ctx, theme, &HdrSwatchTileSpec::circle(self.rect, rgba, slot == Transparent,
                    headroom, rendition, halo, colors.slot == slot, state));
            }
            ColorPanelButton::Shape(shape, rotation) => paint_color_shape_button(ctx, theme, self.rect, shape, rotation, state),
            ColorPanelButton::Swap => paint_color_utility_button(ctx, theme, self.rect, "layer-color-swap-symbolic", state),
            ColorPanelButton::Edit => {
                paint_color_utility_button(ctx, theme, self.rect, "document-edit-symbolic", state);
                return ColorPanelPaint::Button(Some("document-edit-symbolic"));
            }
            ColorPanelButton::Readout => {
                return ColorPanelPaint::Readout(paint_color_readout(ctx, theme, self.rect, colors, preview_sdr, state));
            }
        }
        ColorPanelPaint::Button(None)
    }
}

impl super::panel_layout::ColorPanelStage {
    pub fn buttons(&self, colors: &layer_ui::ColorState) -> [ColorPanelItem; 8] {
        use layer_ui::ColorSlot::*;
        let layout = &self.layout;
        let item = |r, kind| ColorPanelItem { rect: self.part(r), kind };
        let fg = item(layout.foreground, ColorPanelButton::Swatch(Foreground));
        let bg = item(layout.background, ColorPanelButton::Swatch(Background));
        let [first, second] = if colors.front_swatch() == Background { [fg, bg] } else { [bg, fg] };
        let shapes = colors.other_shapes();
        [first, second, item(layout.transparent, ColorPanelButton::Swatch(Transparent)),
            item(layout.shapes[0], ColorPanelButton::Shape(shapes[0], layout.shape_rotations[0])),
            item(layout.shapes[1], ColorPanelButton::Shape(shapes[1], layout.shape_rotations[1])),
            item(layout.swap, ColorPanelButton::Swap), item(layout.edit, ColorPanelButton::Edit),
            item(layout.readout, ColorPanelButton::Readout)]
    }

    #[allow(clippy::too_many_arguments)]
    pub fn paint_picker<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme,
        colors: &layer_ui::ColorState, headroom: f32, rendition: SdrRendition, ev: f32, range: Option<[f32; 2]>, hold: ColorWheelHold<'_>) -> Option<(Rect, String)> {
        let intensity_thumb = paint_color_wheel(ctx, theme, self.part(self.layout.wheel), colors, headroom, rendition, hold);
        paint_color_hdr_arc_overlay(ctx, theme, self.rect, self.layout.intensity_caption, range?, ev,
            crate::theme::linear_srgb_from_rgb_color(colors.picker_base()), headroom, rendition, intensity_thumb)
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_color_hdr_arc_overlay<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    stage_r: Rect,
    caption: layer_ui::ColorArcCaption,
    range: [f32; 2],
    ev: f32,
    base: [f32; 4],
    headroom: f32,
    rendition: SdrRendition,
    intensity_thumb: f32,
) -> Option<(Rect, String)> {
    let arc = layer_ui::HdrIntensityArc::new(stage_r.width)?;
    let shift = if headroom > 0.0 && headroom <= 1.0 { rendition.exposure } else { 0.0 };
    paint_hdr_arc_cmd(ctx, stage_r, [
        base[0], base[1], base[2], range[0] + shift, range[1] + shift, arc.radius, arc.width,
        arc.end_angle(), arc.center[0], arc.center[1], headroom, rendition.headroom,
    ]);
    let tick = arc.zero_tick(range);
    paint_hdr_zero_tick_segment(ctx, theme, [stage_r.x + tick[0][0], stage_r.y + tick[0][1]], [stage_r.x + tick[1][0], stage_r.y + tick[1][1]]);
    let pt = arc.point(((ev - range[0]) / (range[1] - range[0]).max(0.0001)).clamp(0.0, 1.0));
    let g = ev.exp2();
    paint_color_marker(ctx, theme, [stage_r.x + pt[0], stage_r.y + pt[1]], arc.marker_radius * intensity_thumb, [base[0] * g, base[1] * g, base[2] * g, 1.0], headroom, rendition);
    let ev_text = format!("{ev:+.2} EV");
    let size = caption.font_size;
    let style = wheel_text_style(size, 400.);
    let mut advance = |c: char| wheel_text_width(ctx, c.encode_utf8(&mut [0; 4]), style);
    let digit = ('0'..='9').map(&mut advance).fold(0., f32::max);
    let widths: Vec<_> = ev_text.chars().map(|c| if c.is_ascii_digit() || c == ' ' { digit } else { advance(c) }).collect();
    let mut bounds = Rect::ZERO;
    for (c, [x, y, angle]) in ev_text.chars().zip(caption.glyphs(&widths)) {
        if c != ' ' {
            let ink = paint_arc_glyph(ctx, [stage_r.x + x, stage_r.y + y], angle, size, c, theme.palette.text.with_alpha(0.8));
            bounds = bounds.union(ink);
        }
    }
    Some((bounds, ev_text))
}

pub fn paint_proof_mode_segmented<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    choices: &[(layer_ui::ProofMode, std::sync::Arc<str>, Interaction)],
    selected: layer_ui::ProofMode,
) -> Vec<Rect> {
    let items: Vec<_> = choices.iter().map(|(mode, label, state)| SegmentedItem {
        label: Some(label), icon: None, selected: *mode == selected, state: *state,
    }).collect();
    let mut rects = vec![Rect::ZERO; items.len()];
    SegmentedControl { class: crate::CapySegmented::Flat, rect, items: &items }.paint(ctx, theme, |i, r, _| {
        if let Some(slot) = rects.get_mut(i) { *slot = r; }
    });
    rects
}

#[allow(clippy::too_many_arguments)]
pub struct ProofPrintLayout {
    pub rows: [(layer_ui::proof_panel::PrintProofControl, Option<Rect>, Rect); 5],
    pub status: Option<Rect>,
    pub content_height: f32,
}

impl ProofPrintLayout {
    pub fn height(m: &CapyMetrics, has_status: bool) -> f32 {
        use layer_ui::proof_panel::PrintProofControl as C;
        let count = C::ALL.len();
        m.spacing.xs
            + count as f32 * m.control_height
            + count.saturating_sub(1) as f32 * m.spacing.sm
            + if has_status { m.spacing.sm + m.typography.label.line_height * 2. } else { 0. }
    }
    pub fn compute(content: Rect, m: &CapyMetrics, has_status: bool) -> Self {
        use layer_ui::proof_panel::PrintProofControl as C;
        let label_width = (content.width * 0.36).clamp(44., 88.);
        let rows = std::array::from_fn(|i| {
            let kind = C::ALL[i];
            let y = content.y + m.spacing.xs + i as f32 * (m.control_height + m.spacing.sm);
            let row = Rect::new(content.x, y, content.width, m.control_height);
            if matches!(kind, C::BlackPointCompensation | C::GamutWarning) { (kind, None, row) }
            else {
                let label = place(row, Span::start(0., label_width), Span::Center { size: m.typography.label.line_height });
                let control = place(row, Span::Fill { before: label_width + m.spacing.sm, after: 0., min: 40. }, Span::FILL);
                (kind, Some(label), control)
            }
        });
        let status = has_status.then(|| Rect::new(content.x, rows[4].2.max_y() + m.spacing.sm, content.width, m.typography.label.line_height * 2.));
        Self { rows, status, content_height: Self::height(m, has_status) }
    }
}

pub fn paint_proof_status<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, text: &str) {
    let (style, ink) = super::controls::TextRole::CaptionSecondary.resolve(theme);
    super::controls::paint_text_styled(ctx, rect, text, style, ink, TextAlign::Start, Some(2));
}

pub fn paint_panel_checkbox<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, checked: bool, label: &str, state: Interaction) -> Rect {
    Checkbox { class: CapyCheckbox::Standard, rect, checked, label: Some(label), state }.paint(ctx, theme)
}

pub enum AdjustmentRow<'a> {
    Category(&'a AdjustmentChoice),
    Filter(&'a AdjustmentChoice),
}

pub struct AdjustmentsLayout<'a> {
    items: &'a [AdjustmentChoice],
    show_headings: bool,
    card_height: f32,
    heading_height: f32,
    gap: f32,
    pub content_height: f32,
}

fn adjustment_preview_height(width: f32, m: &CapyMetrics) -> f32 {
    let [w, h] = AdjustmentChoice::PREVIEW_SIZE;
    ((width - 2. * m.spacing.md).max(0.) * h as f32 / w as f32).ceil()
}

impl<'a> AdjustmentsLayout<'a> {
    pub fn compute(items: &'a [AdjustmentChoice], show_headings: bool, width: f32, m: &CapyMetrics) -> Self {
        let label_h = m.typography.header.line_height.max(m.icon.md);
        let card_height = adjustment_preview_height(width, m) + 2. * am::CARD_VERTICAL_PADDING
            + m.spacing.sm + label_h;
        let heading_height = 2. * m.spacing.panel_inset + label_h;
        let gap = m.spacing.xs;
        let headings = if show_headings && !items.is_empty() {
            1 + items.windows(2).filter(|pair| pair[0].category != pair[1].category).count()
        } else { 0 };
        let content_height = headings as f32 * heading_height + items.len() as f32 * card_height
            + (headings + items.len()).saturating_sub(1) as f32 * gap;
        Self { items, show_headings, card_height, heading_height, gap, content_height }
    }

    pub fn first_unit_height(&self) -> f32 {
        if self.items.is_empty() { 0. }
        else if self.show_headings { self.heading_height + self.gap }
        else { self.card_height + self.gap }
    }

    pub fn rows(&self, content: Rect, viewport: Rect, offset: f32) -> impl Iterator<Item = (AdjustmentRow<'a>, Rect, bool)> + '_ {
        let rows = self.items.iter().enumerate().flat_map(|(i, item)| {
            let heading = self.show_headings && (i == 0 || self.items[i - 1].category != item.category);
            heading.then_some((AdjustmentRow::Category(item), self.heading_height)).into_iter()
                .chain(std::iter::once((AdjustmentRow::Filter(item), self.card_height)))
        });
        rows.scan(0., move |y, (row, height)| {
            let rect = Rect::new(content.x, content.y + *y, content.width, height);
            let end = *y + height;
            let visible = rect.max_y() > viewport.y + offset && rect.y < viewport.max_y() + offset;
            let near = rect.max_y() >= viewport.y + offset - self.card_height && rect.y <= viewport.max_y() + offset + self.card_height;
            *y = end + self.gap;
            Some(near.then_some((row, rect, visible)))
        }).flatten()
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
    if spec.shape == ShapeKind::Circle {
        ctx.declare(spec.rect).radii(spec.radii).shape(spec.shape).fill(c.panel_opaque).finish();
        let sample = spec.rect.expand(-spec.halo_width);
        paint_swatch_fill(ctx, theme, &HdrSwatchTileSpec {
            rect: sample, radii: Radii::capsule(sample), ..*spec
        });
        let highlighted = (spec.selected && spec.selected_outline)
            || spec.state.contains(Interaction::HOVER)
            || spec.state.contains(Interaction::PRESSED);
        let (rim_color, rim_width) = if highlighted { (c.text, 2.0) } else { (c.text.with_alpha(0.25), 1.0) };
        ctx.declare(spec.rect)
            .radii(spec.radii)
            .shape(ShapeKind::Circle)
            .stroke(rim_color, rim_width, -rim_width, StrokeAlign::Outside)
            .finish();
    } else {
        if spec.halo_width > 0. {
            ctx.declare(spec.rect).radii(spec.radii).shape(spec.shape)
                .stroke(c.panel_opaque, spec.halo_width, 0., StrokeAlign::Outside).finish();
        }
        paint_swatch_fill(ctx, theme, spec);
        paint_swatch_outline(ctx, theme, spec.rect, spec.radii, spec.shape, spec.selected && spec.selected_outline, spec.state);
    }
}

pub(super) fn paint_swatch_fill<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, spec: &HdrSwatchTileSpec) {
    let c = &theme.palette;
    if spec.transparent_checker {
        let [a, b] = if spec.shape == ShapeKind::Circle {
            layer_ui::TRANSPARENCY_CHECKER.map(|gray| Color::from_rgb_u8(gray.0, 1.).0)
        } else { [c.checker_light.0, c.checker_dark.0] };
        let tile = ctx.declare(spec.rect).fill_style(FillStyle::checker(TRANSPARENCY_CHECKER_CELL, a, b))
            .radii(spec.radii).shape(spec.shape);
        if spec.shape == ShapeKind::Circle { tile.finish(); } else {
            tile.border(Border::new(c.text.with_alpha(0.12), 1.0)).finish();
        }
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
}

fn paint_swatch_outline<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, radii: Radii,
    shape: ShapeKind, selected: bool, state: Interaction,
) {
    let c = &theme.palette;
    let (color, width, offset, align) = if selected {
        (c.accent, 2.0, -2.0, StrokeAlign::Outside)
    } else if state.contains(Interaction::PRESSED) {
        (c.accent, 2.0, 0.0, StrokeAlign::Inside)
    } else if state.contains(Interaction::HOVER) {
        ctx.declare(rect).radii(radii).shape(shape).fill(c.text.with_alpha(PALETTE_TILE_HOVER_ALPHA)).finish();
        return;
    } else { return; };
    ctx.declare(rect).radii(radii).shape(shape).stroke(color, width, offset, align).finish();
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
    let radii = Radii::uniform(theme.metrics.radius.control);
    let inner = rect.inset(Edges::all(theme.metrics.drawer.palette_tile_inset));
    if !inner.is_empty() {
        let mut spec = HdrSwatchTileSpec::tile(inner, linear_rgba, headroom, rendition, selected, true, state);
        spec.radii = radii;
        paint_swatch_fill(ctx, theme, &spec);
    }
    paint_swatch_outline(ctx, theme, rect, radii, ShapeKind::Squircle, selected, state);
}

pub fn paint_palette_add_tile<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    state: Interaction,
) {
    if rect.is_empty() { return; }
    let (c, m) = (&theme.palette, &theme.metrics);
    let inner = rect.inset(Edges::all(m.drawer.palette_tile_inset));
    if inner.is_empty() { return; }
    let disabled = state.contains(Interaction::DISABLED);
    let fill = if disabled {
        c.text_input_fill.with_alpha(0.45)
    } else {
        theme.state_tint(c.text_input_fill, state, 0.08, 0.16)
    };
    let ink = if disabled { c.secondary_text.with_alpha(0.42) } else { c.text };
    ctx.declare(inner)
        .fill(fill)
        .radius(layer_ui::squircle_radius(m.radius.control * layer_ui::LEGACY_CSS_CORNER_FIT + PALETTE_ADD_RADIUS_EXTRA))
        .shape(ShapeKind::Squircle)
        .finish();
    ctx.declare(inner)
        .icon(PALETTE_ADD_ICON, ink, Some(m.icon.sm))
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
    paint_split_marker(ctx, theme, center, radius, [linear_rgba; 2], headroom, rendition);
}

fn paint_split_marker<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    center: [f32; 2],
    radius: f32,
    [top, bottom]: [[f32; 4]; 2],
    headroom: f32,
    rendition: SdrRendition,
) {
    let fill_r = circle_rect(center[0], center[1], radius);
    let fill = |ctx: &mut PaintCtx<'_, T, O>, rgba: [f32; 4]| push_color_control(ctx, fill_r, ColorControlKind::HdrSwatch, [
        rgba[0], rgba[1], rgba[2], rgba[3], radius, 1.0, headroom, TRANSPARENCY_CHECKER_CELL, rendition.exposure, rendition.headroom, 0.0, 0.0,
    ]);
    fill(ctx, bottom);
    if top != bottom {
        ctx.with_clip(Rect::new(fill_r.x, fill_r.y, fill_r.width, radius), Radii::ZERO, |ctx| fill(ctx, top));
    }
    let c = &theme.palette;
    for (outset, width, color) in [(layer_ui::ColorWheelGeometry::MARKER_OUTLINE, 4., c.marker_outer_ring), (1.0, 2., c.marker_inner_ring)] {
        let r = radius + outset;
        ctx.declare(circle_rect(center[0], center[1], r))
            .shape(ShapeKind::Circle)
            .radius(r)
            .border(Border::new(color, width))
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
        .stroke(theme.palette.dial_marker_ring, MARKER_OUTER_WIDTH, 0.0, StrokeAlign::Center)
        .finish();
    ctx.declare(r)
        .radii(radii)
        .stroke(theme.palette.marker_inner_ring, MARKER_INNER_WIDTH, 0.0, StrokeAlign::Center)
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
    let icon_size = theme.metrics.icon.md.min((rect.width * (16. / 24.)).round().max(16.));
    ctx.declare(rect)
        .icon_id(IconId::intern(icon), ink, Some(icon_size))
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
        c.text
    };
    let icon = match shape {
        ColorShape::Circle => "layer-color-circle-symbolic",
        ColorShape::Square => "layer-color-square-symbolic",
        ColorShape::Triangle => "layer-color-triangle-symbolic",
    };
    let icon_size = theme.metrics.icon.md.min((rect.width * (16. / 28.)).round().max(16.));
    ctx.declare(rect).icon(icon, ink, Some(icon_size)).atlas_rotation(rotation_deg).finish();
}

const WHEEL_FONT: ctk_scene::FontFamilyKind = ctk_scene::FontFamilyKind::Named(layer_ui::ColorArcCaption::FONT_FAMILY);

fn wheel_text_width<T, O>(ctx: &PaintCtx<'_, T, O>, text: &str, style: ctk::TypeStyle) -> f32 {
    let style = ctk_scene::TextStyle::from(style).with_family(WHEEL_FONT);
    ctx.measure_styled_text(ctk_scene::TextMeasureRequest::new(text, style)).width
}

fn wheel_text_style(size: f32, weight: f32) -> ctk::TypeStyle {
    ctk::TypeStyle { size, line_height: size * 1.3, weight }
}

fn paint_arc_glyph<T, O>(ctx: &mut PaintCtx<'_, T, O>, baseline: [f32; 2], angle: f32, size: f32, c: char, ink: Color) -> Rect {
    let rect = circle_rect(baseline[0], baseline[1], size);
    ctx.declare(rect).text(c.to_string(), wheel_text_style(size, 400.), ink, TextAlign::Center)
        .text_family(WHEEL_FONT).text_baseline(size).atlas_rotation(angle).glyph_fragment().finish();
    ctk_scene::Rotation::degrees(angle).bounds(rect)
}

fn paint_color_readout<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect,
    colors: &layer_ui::ColorState, preview_sdr: bool, state: Interaction) -> Option<(Rect, [Rect; 3])> {
    let size = rect.width * 2.;
    let font = if theme.metrics.drawer.tile_scale.is_some() {
        layer_ui::ColorArcCaption::drawer_font_size(size)
    } else {
        layer_ui::ColorArcCaption::font_size(size)
    };
    let arc = colors.readout_arc_with_font(rect.width, font, |c, size| {
        wheel_text_width(ctx, c.encode_utf8(&mut [0; 4]), wheel_text_style(size, 400.))
    })?;
    let style = wheel_text_style(font, 700.);
    let ink = if state.contains(Interaction::FOCUSED) { theme.palette.accent } else { theme.palette.text };
    let origin = [rect.x + 2., rect.y + 1.];
    let label = colors.readout_label();
    let label_width = wheel_text_width(ctx, label, style);
    let caption = Rect::new(origin[0], origin[1], rect.width - 2., font * 2.);
    ctx.declare(caption).text(label, style, ink.with_alpha(0.9), TextAlign::Start).text_family(WHEEL_FONT).text_baseline(font).finish();
    if state.contains(Interaction::FOCUSED) {
        ctx.declare(Rect::new(rect.x + 0.25, rect.y + 0.25, label_width + 6.5, font + 5.5))
            .radius(5.75).border(Border::new(ink, 1.5)).finish();
    }
    if colors.readout_out_of_gamut(layer_core::color::RgbSpace::Srgb, preview_sdr) {
        ctx.declare(caption.translate(label_width + 4., 0.)).text("!", style, ink.with_alpha(0.9), TextAlign::Start)
            .text_family(WHEEL_FONT).text_baseline(font).finish();
    }
    let mut readings = [Rect::ZERO; 3];
    for (bounds, marks) in readings.iter_mut().zip(arc.readings()) {
        for &(mark, [x, y, angle]) in marks {
            let [x, y] = [rect.x + x, rect.y + y];
            let part = match mark {
                layer_ui::ColorReadoutMark::Glyph(c) => paint_arc_glyph(ctx, [x, y], angle, arc.font_size, c, ink.with_alpha(0.8)),
                layer_ui::ColorReadoutMark::Channel([r, g, b]) => {
                    let chip = arc.font_size * 0.8;
                    let shift = ctk_scene::Rotation::degrees(angle).vector([0., -arc.font_size * 0.76 + chip * 0.5]);
                    let swatch = circle_rect(x + shift[0], y + shift[1], chip * 0.5);
                    ctx.declare(swatch).icon("layer-color-channel-symbolic", Color::rgba(r, g, b, 1.), None).atlas_rotation(angle).finish();
                    swatch
                }
            };
            *bounds = bounds.union(part);
        }
    }
    Some((caption, readings))
}

pub use layer_ui::{HistogramMenuKind as ScopeMenuKind, HistogramToggleKind as ScopeToggleKind};

pub struct ScopeMenu<'a> {
    pub kind: ScopeMenuKind,
    pub rect: Rect,
    pub title: std::sync::Arc<str>,
    pub label: std::sync::Arc<str>,
    pub choices: &'a [std::sync::Arc<str>],
    pub selected: u8,
}
impl ScopeMenu<'_> {
    pub fn key(&self, waveform: bool) -> u64 {
        ctk::hash_key((if self.kind == ScopeMenuKind::Source { "scope-source" } else { "scope-channel" }, waveform))
    }
}

pub struct ScopeToggle {
    pub kind: ScopeToggleKind,
    pub rect: Rect,
    pub active: bool,
    pub label: std::sync::Arc<str>,
    pub icon: Option<&'static str>,
}

impl ScopeToggle {
    pub fn key(&self) -> u64 {
        match self.kind { ScopeToggleKind::Logarithmic => ctk::hash_key(3u8), ScopeToggleKind::Shadows => ctk::hash_key((4u8, 0usize)), ScopeToggleKind::Highlights => ctk::hash_key((4u8, 1usize)) }
    }
    pub fn name(&self) -> &'static str {
        match self.kind { ScopeToggleKind::Logarithmic => "log", ScopeToggleKind::Shadows => "shadows", ScopeToggleKind::Highlights => "highlights" }
    }
}

pub struct ScopePanelRects {
    pub menus: [Rect; 2],
    pub chart: Rect,
    pub logarithmic: Rect,
    pub status: Rect,
    pub toggles: [Rect; 2],
}

impl ScopePanelRects {
    fn chart_height(m: &CapyMetrics) -> f32 {
        m.drawer_scaled(crate::metrics::histogram::CHART_HEIGHT)
    }

    pub fn measured_height(m: &CapyMetrics, waveform: bool) -> f32 {
        let axis_row = if waveform { 0. } else { m.typography.body.line_height + m.spacing.sm };
        m.spacing.panel_inset * 2. + m.control_height * 3. + Self::chart_height(m)
            + m.spacing.sm * 3. + axis_row
    }

    pub fn compute(body: Rect, m: &CapyMetrics, waveform: bool) -> Option<Self> {
        use crate::metrics::histogram::*;
        if body.width < MIN_BODY_WIDTH || body.height < MIN_BODY_HEIGHT { return None; }
        let pad = m.spacing.panel_inset;
        let gap = m.spacing.sm;
        let content = place(body, Span::inset(pad, MIN_CONTENT_WIDTH), Span::FILL);
        let halves = Grid::new(2, m.control_height).gap(gap, 0.).min_cell(MIN_DROPDOWN_WIDTH);
        let menus = std::array::from_fn(|i| halves.cell(content.width, i).translate(content.x, body.y + pad));
        let chart = Rect::new(content.x, menus[0].max_y() + gap, content.width, Self::chart_height(m));
        let axis = if waveform { 0. } else { m.typography.body.line_height + gap };
        let logarithmic = Rect::new(content.x, chart.max_y() + gap + axis, content.width, m.control_height);
        let y = logarithmic.max_y() + gap;
        let button = m.control_height;
        let toggles = std::array::from_fn(|i| {
            let x = content.max_x() - button - (1 - i) as f32 * (button - m.border.thin);
            Rect::new(x, y, button, button)
        });
        let status = Rect::new(content.x, y, (toggles[0].x - gap - content.x).max(0.), button);
        Some(Self { menus, chart, logarithmic, status, toggles })
    }

    pub fn menu_items<'a>(&self, view: &'a layer_ui::HistogramView, loc: &Localizer) -> [ScopeMenu<'a>; 2] {
        let menu = |kind, rect, title, fallback, choices: &'a [std::sync::Arc<str>], selected: u8| ScopeMenu {
            kind, rect, title: loc.text(title), label: choices.get(selected as usize).cloned().unwrap_or_else(|| loc.text(fallback)), choices, selected,
        };
        [menu(ScopeMenuKind::Source, self.menus[0], MessageId::TOOLBAR_SOURCE, MessageId::COMMANDS_CANVAS, &view.sources, view.source),
            menu(ScopeMenuKind::Channel, self.menus[1], MessageId::NATIVE_COLOR_CHANNEL, MessageId::RESOURCES_PARAMETER_CURVES_CURVE_0, &view.channels, view.channel)]
    }

    pub fn toggle_items(&self, view: &layer_ui::HistogramView, clip: &layer_ui::HistogramView, loc: &Localizer) -> [ScopeToggle; 3] {
        [ScopeToggle { kind: ScopeToggleKind::Logarithmic, rect: self.logarithmic, active: view.logarithmic,
            label: view.labels.first().cloned().unwrap_or_else(|| loc.text(MessageId::NATIVE_COLOR_LOG_COUNTS)), icon: None },
         ScopeToggle { kind: ScopeToggleKind::Shadows, rect: self.toggles[0], active: clip.shadows,
            label: clip.labels.get(1).cloned().unwrap_or_else(|| loc.text(MessageId::RESOURCES_HISTOGRAM_SHADOWS)), icon: Some("layer-tonal-shadows-symbolic") },
         ScopeToggle { kind: ScopeToggleKind::Highlights, rect: self.toggles[1], active: clip.highlights,
            label: clip.labels.get(2).cloned().unwrap_or_else(|| loc.text(MessageId::RESOURCES_HISTOGRAM_HIGHLIGHTS)), icon: Some("layer-tonal-highlights-symbolic") }]
    }

    pub fn paint_toggle<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, item: &ScopeToggle, state: Interaction) -> Option<Rect> {
        if let Some(icon) = item.icon {
            paint_flat_icon_button(ctx, theme, item.rect, icon, theme.metrics.icon.md, state.with(Interaction::SELECTED, item.active));
            None
        } else {
            let m = &theme.metrics;
            let checkbox = Checkbox { class: CapyCheckbox::Standard, rect: item.rect, checked: item.active, label: None, state }.paint(ctx, theme);
            let start = checkbox.max_x() + m.spacing.sm;
            let text = place(item.rect, Span::start(start - item.rect.x, (item.rect.max_x() - start).max(0.)),
                Span::Center { size: m.typography.body.line_height });
            ctx.declare(text).text(item.label.clone(), m.typography.body, theme.palette.text, TextAlign::Start).max_lines(Some(1)).finish();
            Some(text)
        }
    }
}

pub fn paint_histogram_chart<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    series: impl IntoIterator<Item = (usize, Vec<f32>)>,
    axis: &[String; 2],
) -> [Rect; 2] {
    for (channel, bins) in series {
        if bins.iter().any(|&height| height > 0.) {
            ctx.step_area(rect, bins, theme.palette.histogram_colors[channel.min(3)].with_alpha(0.55));
        }
    }
    let m = &theme.metrics;
    let style = m.typography.body;
    let right = ctx.measure_text(&axis[1], style, Some(rect.width)).width.ceil().min(rect.width);
    let y = rect.max_y() + m.spacing.sm;
    let labels = [Rect::new(rect.x, y, rect.width - right, style.line_height),
                  Rect::new(rect.max_x() - right, y, right, style.line_height)];
    for ((bounds, label), align) in labels.into_iter().zip(axis).zip([TextAlign::Start, TextAlign::End]) {
        if !label.is_empty() {
            ctx.declare(bounds).text(label.as_str(), style, theme.palette.text.with_alpha(0.55), align).finish();
        }
    }
    labels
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
    ctx.declare(rect).fill(c.surface_subtle).radius(m.radius.sm).shape(ShapeKind::Squircle).finish();
    let inner = rect.inset(Edges::all(2.));
    if inner.width < 8. || inner.height < 8. { return; }
    for frac in [0.25, 0.5, 0.75] {
        ctx.declare(Rect::new(inner.x, inner.y + inner.height * frac, inner.width, 1.))
            .fill(c.text.with_alpha(0.08)).finish();
    }
    if let Some(tex) = texture_id {
        ctx.with_clip(inner, Radii::uniform(m.radius.sm).inset(1.0), |ctx| {
            ctx.declare(inner).image(tex, [0.0, 0.0, 1.0, 1.0], Color::WHITE).finish();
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

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NavigatorOverviewSpec {
    pub extent: [u32; 2],
    pub outline_linear: [f32; 3],
}

pub const NAVIGATOR_TEXTURE_ID: u64 = 0x4e41_5649_4741_544f;
pub const NAVIGATOR_STAND_IN_TEXTURE_ID: u64 = 0x4e41_5649_4741_5450;
const NAVIGATOR_LIVE_TEXTURE_BASE: u64 = 0x4e41_564c_0000_0000;
const NAVIGATOR_STAND_IN_TEXTURE_BASE: u64 = 0x4e41_5653_0000_0000;

pub const fn navigator_live_texture_id(generation: u64) -> u64 {
    if generation == 0 {
        NAVIGATOR_TEXTURE_ID
    } else {
        NAVIGATOR_LIVE_TEXTURE_BASE | (generation & 0xFFFF_FFFF)
    }
}

pub const fn navigator_stand_in_texture_id(generation: u64) -> u64 {
    if generation == 0 {
        NAVIGATOR_STAND_IN_TEXTURE_ID
    } else {
        NAVIGATOR_STAND_IN_TEXTURE_BASE | (generation & 0xFFFF_FFFF)
    }
}

pub struct NavigatorImage {
    pub generation: u64,
    pub geometry: Option<layer_ui::NavigatorGeometry>,
    pub handoff: Option<(u64, layer_ui::NavigatorGeometry)>,
    pub clip: Rect,
    pub scale: f32,
    pub fallback_texture: Option<u64>,
    pub paper_fill: Color,
}

pub fn paint_navigator_frame<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    state: Interaction, image: NavigatorImage,
) -> Option<ctk::MotionContent<NavigatorOverviewSpec>> {
    if state.contains(Interaction::FOCUS_VISIBLE) {
        ctx.declare(rect)
            .radius(theme.metrics.radius.sm)
            .stroke(theme.palette.accent, 1.5, 0.0, StrokeAlign::Inside)
            .finish();
    }
    let bounds = snap_rect_inward(crate::bounds_to_rect(image.geometry?.image).translate(rect.x, rect.y), image.scale);
    let handoff = image.handoff.map(|(id, g)| {
        (id, snap_rect_inward(crate::bounds_to_rect(g.image).translate(rect.x, rect.y), image.scale))
    });
    let visible = !bounds.intersect(image.clip).is_empty();
    let handoff_visible = handoff.is_some_and(|(_, b)| !b.intersect(image.clip).is_empty());
    let stand_in_id = navigator_stand_in_texture_id(image.generation);
    let stand_in = if visible || handoff_visible {
        if let Some((handoff_id, hb)) = handoff.filter(|_| handoff_visible) {
            ctx.paint_stand_in(hb, ctk::MotionStandIn::Texture { id: handoff_id, uv: [0.0, 0.0, 1.0, 1.0], tint: Color::WHITE });
        } else if handoff.is_none() && visible {
            ctx.paint_stand_in(bounds, ctk::MotionStandIn::Placeholder { fill: image.paper_fill, radii: Radii::ZERO });
            if let Some(id) = image.fallback_texture {
                ctx.paint_stand_in(bounds, ctk::MotionStandIn::Texture { id, uv: [0.0, 0.0, 1.0, 1.0], tint: Color::WHITE });
            }
        }
        if visible {
            ctk::MotionStandIn::Texture { id: stand_in_id, uv: [0.0, 0.0, 1.0, 1.0], tint: Color::WHITE }
        } else {
            ctk::MotionStandIn::None
        }
    } else {
        ctk::MotionStandIn::None
    };
    let [r, g, b, _] = theme.palette.text.0;
    let spec = NavigatorOverviewSpec {
        extent: [bounds.width, bounds.height].map(|side| (side * image.scale).round().max(1.0) as u32),
        outline_linear: [r, g, b].map(layer_core::color::srgb_decode),
    };
    Some(ctx.motion_content(bounds, stand_in, |ctx| {
        if visible {
            ctx.paint_stand_in(bounds, stand_in);
            ctx.declare(bounds).image(if image.generation == 0 { NAVIGATOR_TEXTURE_ID } else { navigator_live_texture_id(image.generation) }, [0.0, 0.0, 1.0, 1.0], Color::WHITE).finish();
        }
        spec
    }))
}

pub fn paint_flat_button_background<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, state: Interaction,
) -> Color {
    paint_flat_button_background_radii(ctx, theme, rect, Radii::uniform(theme.metrics.radius.control), state)
}

pub fn paint_flat_button_background_radii<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, radii: Radii, state: Interaction,
) -> Color {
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
        c.text.with_alpha(0.07)
    } else {
        Color::TRANSPARENT
    };
    if fill.0[3] > 0.001 {
        ctx.declare(rect)
            .fill(fill)
            .radii(radii)
            .shape(ShapeKind::Squircle)
            .finish();
    }
    if disabled {
        c.secondary_text.with_alpha(0.42)
    } else if selected {
        c.accent
    } else {
        c.text
    }
}

pub fn paint_flat_icon_button<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    icon: &str,
    icon_size: f32,
    state: Interaction,
) -> Rect {
    let ink = paint_flat_button_background(ctx, theme, rect, state);
    let glyph = Rect::new(rect.x + ((rect.width - icon_size) * 0.5).floor(),
        rect.y + ((rect.height - icon_size) * 0.5).floor(), icon_size, icon_size);
    ctx.declare(glyph).icon_id(IconId::intern(icon), ink, None).finish();
    glyph
}

pub fn paint_stats_plot<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    samples: &[f32],
    budget_ms: f32,
) {
    if rect.is_empty() { return; }
    let ink = theme.palette.text;
    let (budget_y, points) = StatsView::timing_plot(samples, budget_ms);
    let y = rect.y + budget_y * rect.height - 0.5;
    let mut x = rect.x;
    while x < rect.max_x() {
        ctx.declare(Rect::new(x, y, (rect.max_x() - x).min(3.), 1.)).fill(ink.with_alpha(0.3)).finish();
        x += 6.;
    }
    if samples.len() >= 2 {
        let vertices: Vec<_> = points.map(|[x, y]| PolylineVertex::new(
            [rect.x + x * rect.width, rect.y + y * rect.height], 1.5, ink.with_alpha(0.9).0,
        )).collect();
        ctx.polyline(vertices, false);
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
        let tx = rect.x + (bar.width * limit).round() - 1.;
        ctx.declare(Rect::new(tx, rect.y, 1., rect.height))
            .fill(c.text.with_alpha(0.6))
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
    let pad = theme.metrics.badge_pad_x;
    ctx.declare(Rect::new(rect.x + pad, rect.y + 2.0, (rect.width - 2.0 * pad).max(0.0), (rect.height - 4.0).max(0.0)))
        .text(label, theme.metrics.display.badge, ink, TextAlign::Center)
        .text_truncate(TextTruncate::Ellipsis)
        .finish();
}

fn paint_stats_metric_row<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    label: &str,
    value: &str,
    chip: Option<(&str, bool)>,
    warning: bool,
) -> (Option<Rect>, Rect) {
    let c = &theme.palette;
    let ts = theme.metrics.typography.body;
    let value_style = ctk_scene::TextStyle::from(ts).with_tabular_nums(true);
    let val_w = ctx.measure_styled_text(ctk_scene::TextMeasureRequest::new(value, value_style)).width.ceil().min(rect.width);
    let val_r = Rect::new(rect.max_x() - val_w, rect.y, val_w, rect.height);
    let val_ink = if warning { c.error } else { c.text };
    ctx.declare(val_r)
        .text(value, ts, val_ink, TextAlign::End)
        .text_tabular_nums(true)
        .finish();
    let lead_width = (val_r.x - theme.metrics.spacing.sm - rect.x).max(0.);
    let chip_width = chip.map_or(0., |(s, _)| ctx.measure_text(s, theme.metrics.display.badge, None).width.ceil() + 2.0 * theme.metrics.badge_pad_x);
    let gap = if chip.is_some() { theme.metrics.spacing.md } else { 0. };
    let name_width = ctx.measure_text(label, ts, None).width.ceil().min((lead_width - gap - chip_width).max(0.));
    let label_rect = (name_width > 0.).then(|| Rect::new(rect.x, rect.y, name_width, rect.height));
    if let Some(bounds) = label_rect {
        ctx.declare(bounds).text(label, ts, c.text, TextAlign::Start)
            .text_truncate(TextTruncate::Ellipsis).finish();
    }
    if let Some((label, warn)) = chip {
        let bounds = Rect::new(rect.x + name_width + gap, rect.y + (rect.height - STATS_CHIP_HEIGHT) * 0.5,
            chip_width.min((lead_width - gap).max(0.)), STATS_CHIP_HEIGHT);
        paint_stats_chip(ctx, theme, bounds, label, warn);
    }
    (label_rect, val_r)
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

pub fn paint_proof_dial<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    geom: &ParameterDialGeometry,
    spec: &ProofDialSpec,
    mut record: impl FnMut(ElementKind, Rect, Option<&str>),
) {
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
    let arc_colors = c.proof_arcs;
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
    let reset_rect = Rect::new(ox + geom.reset[0], oy + geom.reset[1], geom.reset[2], geom.reset[3]);
    record(ElementKind::CustomDrawing, spec.dial_rect, Some("proof-dial"));
    record(ElementKind::Button, reset_rect, Some("reset"));
    record(ElementKind::Icon, reset_rect, Some("view-refresh-symbolic"));
    for ((ro, icon), label) in geom_readouts.iter().zip(SDR_READOUT_ICONS).zip(labels) {
        let icon_r = Rect::new(ox + ro.icon[0], oy + ro.icon[1], ro.icon[2], ro.icon[3]);
        ctx.declare(icon_r)
            .icon_id(IconId::intern(icon), ink, Some(ro.icon[2].min(ro.icon[3])))
            .finish();
        let tw = 44.0;
        let text_r = Rect::new(
            ox + ro.text[0] - tw * 0.5,
            oy + ro.text[1] - ts.line_height * 0.75,
            tw,
            ts.line_height,
        );
        ctx.declare(text_r)
            .text(label.as_str(), ts, ink, TextAlign::Center)
            .text_tabular_nums(true)
            .finish();
        record(ElementKind::Icon, icon_r, Some(icon));
        record(ElementKind::TextRun, text_r, Some(&label));
    }
    paint_flat_icon_button(ctx, theme, reset_rect, "view-refresh-symbolic", theme.metrics.icon.sm, spec.reset_state);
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
    let ink = c.text.with_alpha(if state.contains(Interaction::DISABLED) { m.form.disabled_opacity } else { 1.0 });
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
        let radius = if m.drawer.tile_scale.is_some() { m.drawer.row_radius } else { m.radius.surface };
        ctx.declare(rect)
            .fill(fill)
            .radius(radius)
            .shape(ShapeKind::Squircle)
            .finish();
    }
    let inset = layer_ui::BRUSH_SIZE_LABEL_INSET;
    let label_h = m.typography.body.line_height;
    let r = diameter.min(rect.width) * 0.5;
    let cx = rect.x + rect.width * 0.5;
    let cy = rect.y + m.drawer_scaled(layer_ui::BRUSH_SIZE_TILE[0]) * 0.5;
    let circle = circle_rect(cx, cy, r);
    let stops = GradientStops::from_slice(&[
        GradientStop::new(0.4, ink.0),
        GradientStop::new(0.65, c.text.with_alpha(0.20 * ink.0[3]).0),
        GradientStop::new(1.0, c.text.with_alpha(0.0).0),
    ]);
    let gradient_y = (rect.y - circle.y) / circle.height.max(f32::EPSILON);
    ctx.declare(circle)
        .fill_style(FillStyle::linear([0.5, gradient_y], [0.5, gradient_y + rect.height / circle.height.max(f32::EPSILON)], stops))
        .shape(ShapeKind::Circle)
        .radius(r)
        .finish();
    let label_r = Rect::new(rect.x + inset, rect.max_y() - label_h - inset, (rect.width - 2.0 * inset).max(0.0), label_h);
    ctx.declare(label_r).text(label, m.typography.body, ink, TextAlign::Center).finish();
    (circle, label_r)
}

pub fn paint_adjustment_item_row<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    item: &layer_ui::AdjustmentChoice,
    state: Interaction,
    texture: Option<u64>,
) -> (Rect, Rect, Rect) {
    ctx.press_surface(("adjustment", item.id.as_ref()), rect, state, theme.press(), |ctx, state| {
        let c = &theme.palette;
        let m = &theme.metrics;
        let selected = state.contains(Interaction::SELECTED);
        let fill = if selected {
            c.selection
        } else if state.contains(Interaction::PRESSED) {
            c.text.with_alpha(0.12)
        } else if state.contains(Interaction::HOVER) {
            c.text.with_alpha(0.07)
        } else {
            Color::TRANSPARENT
        };
        if fill.0[3] > 0.001 {
            let radius = if m.drawer.tile_scale.is_some() { m.drawer.row_radius } else { m.radius.sm };
            ctx.declare(rect)
                .fill(fill)
                .radius(radius)
                .shape(ShapeKind::Squircle)
                .finish();
        }
        let inner_x = rect.x + m.spacing.md;
        let width = (rect.width - 2. * m.spacing.md).max(0.);
        let prev_r = Rect::new(inner_x, rect.y + am::CARD_VERTICAL_PADDING, width, adjustment_preview_height(rect.width, m));
        if let Some(texture) = texture {
            ctx.declare(prev_r).image(texture, [0., 0., 1., 1.], Color::WHITE).finish();
        }
        let y = prev_r.max_y() + m.spacing.sm;
        let icon_size = m.icon.md;
        let height = m.typography.header.line_height.max(icon_size);
        let icon_r = Rect::new(inner_x, y + (height - icon_size) * 0.5, icon_size, icon_size);
        let ink = if selected { c.accent } else { c.text };
        ctx.declare(icon_r).icon_id(IconId::intern(&item.icon), ink, Some(icon_size)).finish();
        let mut tx = icon_r.max_x() + m.spacing.md;
        if item.animated {
            let size = m.icon.xs;
            let mark = Rect::new(tx, y + (height - size) * 0.5, size, size);
            ctx.declare(mark).icon("layer-animation-symbolic", c.secondary_text, Some(size)).finish();
            tx = mark.max_x() + m.spacing.md;
        }
        let lh = m.typography.header.line_height;
        let text_r = Rect::new(tx, y + (height - lh) * 0.5, (inner_x + width - tx).max(0.), lh);
        ctx.declare(text_r).text(item.label.clone(), m.typography.header, ink, TextAlign::End)
            .text_truncate(TextTruncate::Ellipsis).finish();
        (prev_r, icon_r, text_r)
    })
}

fn paint_stats_section_header<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, title: &str, note: &str,
    chip: Option<(&str, bool)>, record: &mut impl FnMut(ElementKind, Rect, Option<&str>),
) {
    let body = theme.metrics.typography.body;
    let heading = ctk::style::TypeStyle { weight: 600., ..body };
    let gap = theme.metrics.spacing.md;
    let mut right = rect.max_x();
    if let Some((label, warning)) = chip {
        let width = (ctx.measure_text(label, theme.metrics.display.badge, None).width.ceil() + 2.0 * theme.metrics.badge_pad_x).min(rect.width);
        let bounds = Rect::new(right - width, rect.y + (rect.height - STATS_CHIP_HEIGHT) * 0.5, width, STATS_CHIP_HEIGHT);
        paint_stats_chip(ctx, theme, bounds, label, warning);
        right = bounds.x - gap;
    }
    let mut x = rect.x;
    for (text, style, ink) in [(title, heading, theme.palette.text), (note, body, theme.palette.secondary_text)] {
        if text.is_empty() { continue; }
        let width = ctx.measure_text(text, style, None).width.ceil().min((right - x).max(0.));
        if width == 0. { break; }
        let bounds = Rect::new(x, rect.y, width, rect.height);
        ctx.declare(bounds).text(text, style, ink, TextAlign::Start).text_truncate(TextTruncate::Ellipsis).finish();
        record(ElementKind::TextRun, bounds, Some(text));
        x += width + gap;
    }
}

pub fn paint_flat_text_button<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    label: &str,
    state: Interaction,
) {
    let ink = paint_flat_button_background(ctx, theme, rect, state.with(Interaction::SELECTED, false));
    ctx.declare(Rect::new(rect.x + 8.0, rect.y, (rect.width - 16.0).max(0.0), rect.height))
        .text(label, theme.metrics.typography.label, ink, TextAlign::Start)
        .text_truncate(TextTruncate::Ellipsis)
        .finish();
}

pub fn paint_category_icon<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, row: Rect, name: &'static str, gap: f32,
) -> (Rect, Rect) {
    let size = theme.metrics.icon.md;
    let icon = place(row, Span::start(0., size), Span::Center { size });
    ctx.declare(icon).icon_id(IconId::intern(name), theme.palette.text.with_alpha(0.55), Some(size)).finish();
    let tx = icon.max_x() + gap;
    (icon, Rect::new(tx, row.y, (row.max_x() - tx).max(0.), row.height))
}

pub fn paint_category_heading<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, item: &AdjustmentChoice,
) -> (Rect, Rect) {
    let m = &theme.metrics;
    let inner = rect.inset(Edges::all(m.spacing.panel_inset));
    let (icon, label) = paint_category_icon(ctx, theme, inner, item.category_icon, m.spacing.md);
    ctx.declare(label).text(item.category_label.clone(), m.typography.header, theme.palette.text.with_alpha(0.55), TextAlign::Start)
        .text_truncate(TextTruncate::Ellipsis).finish();
    (icon, label)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaletteInfoRects {
    pub name: Rect,
    pub detail: Rect,
}
impl PaletteInfoRects {
    pub fn height(m: &CapyMetrics) -> f32 { m.control_height + (m.typography.caption.size * 1.4).ceil() }
    pub fn compute(rect: Rect, m: &CapyMetrics) -> Self {
        let name = Rect::new(rect.x, rect.y, rect.width, m.control_height);
        let detail = Rect::new(rect.x, name.max_y(), (rect.width - m.spacing.md).max(0.), (rect.height - name.height).max(0.));
        Self { name, detail }
    }
    pub fn paint_detail<T, O>(self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, detail: &str) -> Rect {
        let style = theme.metrics.typography.caption;
        let text = place(self.detail, Span::FILL, Span::Center { size: style.line_height });
        ctx.declare(text).text(detail, style, theme.palette.text.with_alpha(0.55), TextAlign::End)
            .text_truncate(TextTruncate::Ellipsis).max_lines(Some(1)).finish();
        text
    }
    pub fn paint_name<T, O>(self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, title: &str, state: Interaction) -> Rect {
        let m = &theme.metrics;
        let ink = paint_flat_button_background(ctx, theme, self.name, state);
        let text = place(self.name, Span::inset(m.spacing.md, 0.), Span::Center { size: m.typography.body.line_height });
        ctx.declare(text).text(title, m.typography.body, ink, TextAlign::End)
            .text_truncate(TextTruncate::Ellipsis).max_lines(Some(1)).finish();
        text
    }
}

#[cfg(test)]
mod tests {
    use ctk::{Component, Components, Interaction, PaintCtx, SceneAssembly};
    use ctk_scene::{DrawCmd, FillStyle, Radii, Rect, ShapeKind, TransformTree};
    use layer_core::color::hdr::SdrRendition;
    use layer_ui::Meter;
    use layer_ui::parameter_pad::ParameterDialGeometry;

    use super::*;

    #[test]
    fn color_stage_items_keep_overlap_order_stable_keys_and_origin_geometry() {
        use layer_ui::{ColorAction, ColorSlot, ColorStageContact, ColorWheelPart};
        let colors = layer_ui::ColorState::default();
        let stage = super::super::panel_layout::ColorPanelStage::fit(Rect::new(10., 20., 242., 278.), false, &crate::CAPY_METRICS).unwrap();
        let items = stage.buttons(&colors);
        assert_eq!(items[0].kind, ColorPanelButton::Swatch(ColorSlot::Background));
        assert_eq!(items[1].kind, ColorPanelButton::Swatch(ColorSlot::Foreground));
        assert_eq!(items[1].rect, stage.part(stage.layout.foreground));
        assert_eq!(items[1].key(), ctk::hash_key((1u8, std::mem::discriminant(&ColorSlot::Foreground))));
        assert_eq!(items[7].key(), ctk::hash_key(5u8));
        let drag = ColorStageContact::hit([100., 200.], 240., [10., 10., 200., 200.],
            ColorShape::Circle, None, false, [210., 310.]).unwrap();
        assert_eq!(drag.action([230., 350.]), Some(ColorAction::PickWheel { part: ColorWheelPart::Field, point: [120., 140.], size: 200. }));
    }

    fn wheel_stage(width: f32) -> super::super::panel_layout::ColorPanelStage {
        super::super::panel_layout::ColorPanelStage::fit(
            Rect::new(18., 24., width, 310.), false, &crate::CAPY_METRICS,
        ).unwrap()
    }

    fn wheel_button_paint(item: ColorPanelItem, colors: &layer_ui::ColorState) -> Vec<DrawCmd> {
        paint_with(|ctx, theme| { item.paint(ctx, theme, colors, 0., SdrRendition::default(), false, Interaction::NONE); })
    }

    #[test]
    fn color_wheel_paints_the_bold_model_caption_at_the_readout_origin() {
        for mode in [layer_ui::ColorReadout::Shape, layer_ui::ColorReadout::Rgb] {
            let mut colors = layer_ui::ColorState::default();
            colors.readout = mode;
            let item = wheel_stage(242.).buttons(&colors)[7];
            let commands = wheel_button_paint(item, &colors);
            let label = colors.readout_label();
            let caption = commands.iter().find_map(|cmd| match cmd {
                DrawCmd::TextRun(run) if run.text.as_ref() == label => Some(run),
                _ => None,
            }).unwrap_or_else(|| panic!("missing wheel model caption {label}"));
            assert_eq!(caption.font_weight, 700.);
            assert!(commands.iter().filter_map(|cmd| if let DrawCmd::TextRun(run) = cmd { Some(run) } else { None }).all(|run| run.family == WHEEL_FONT));
            assert!((caption.rect.x - (item.rect.x + 2.)).abs() <= 1.);
            assert!((caption.rect.y - item.rect.y).abs() <= 3.);
        }
    }

    #[test]
    fn color_wheel_component_glyphs_follow_the_upper_left_arc_at_each_dock_width() {
        let colors = layer_ui::ColorState::default();
        for width in [162., 242.] {
            let stage = wheel_stage(width);
            let item = stage.buttons(&colors)[7];
            let commands = wheel_button_paint(item, &colors);
            let centers: Vec<_> = commands.iter().filter_map(|cmd| {
                let DrawCmd::TextRun(run) = cmd else { return None };
                let glyph = run.text.as_ref().trim();
                if glyph.len() != 1 || !glyph.as_bytes()[0].is_ascii_digit() { return None; }
                let point = [run.rect.x + run.rect.width * 0.5, run.rect.y + run.rect.height * 0.5];
                let radial = [point[0] - item.rect.max_x(), point[1] - item.rect.max_y()];
                let tangent = run.rotation.vector([1., 0.]);
                assert!((radial[0] * tangent[0] + radial[1] * tangent[1]).abs() < 0.001);
                assert!(radial[0] * tangent[1] - radial[1] * tangent[0] > 0.);
                Some(point)
            }).collect();
            let expected_digits = colors.readout_layout_text().iter().flat_map(|text| text.chars())
                .filter(char::is_ascii_digit).count();
            assert_eq!(centers.len(), expected_digits, "each channel digit needs its own arc position");
            let radius = stage.layout.readout_radius;
            for [x, y] in &centers {
                let distance = (item.rect.max_x() - x).hypot(item.rect.max_y() - y);
                assert!((distance - radius).abs() <= 12., "digit at [{x}, {y}] vs arc radius {radius}");
            }
            let first = centers.first().unwrap();
            let last = centers.last().unwrap();
            assert!(last[0] - first[0] > radius * 0.35 && first[1] - last[1] > radius * 0.35);
        }
    }

    #[test]
    fn color_wheel_hdr_caption_follows_the_lower_arc_in_reading_order() {
        let stage = super::super::panel_layout::ColorPanelStage::fit(
            Rect::new(18., 24., 210., 310.), true, &crate::CAPY_METRICS,
        ).unwrap();
        let colors = layer_ui::ColorState::default();
        let commands = paint_with(|ctx, theme| {
            stage.paint_picker(ctx, theme, &colors, 4., SdrRendition::default(), 1.25, Some([-2., 3.]), ColorWheelHold { key: 0, hold: None });
        });
        let mut text = String::new();
        let caption = stage.layout.intensity_caption;
        for cmd in commands {
            let DrawCmd::TextRun(run) = cmd else { continue };
            text.push_str(&run.text);
            let dx = run.rect.x + run.rect.width * 0.5 - stage.rect.x - caption.center[0];
            let dy = run.rect.y + run.rect.height * 0.5 - stage.rect.y - caption.center[1];
            assert!((dx.hypot(dy) - caption.radius).abs() < 0.001 && dy > 0.);
            let [tx, ty] = run.rotation.vector([1., 0.]);
            assert!((dx * tx + dy * ty).abs() < 0.001 && dx * ty - dy * tx < 0.);
        }
        assert_eq!(text, "+1.25EV");
    }

    #[test]
    fn holding_the_intensity_arc_grows_its_thumb_and_holding_the_ring_does_not() {
        let stage = super::super::panel_layout::ColorPanelStage::fit(Rect::new(18., 24., 210., 310.), true, &crate::CAPY_METRICS).unwrap();
        let colors = layer_ui::ColorState::default();
        let arc = layer_ui::HdrIntensityArc::new(stage.rect.width).unwrap();
        let thumb = arc.point((1.25 + 2.) / 5.);
        let before = layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [1., 0., 0., 1.]).unwrap();
        let outline = |held: ColorHeld| {
            let hold = layer_ui::ColorHold { before, held };
            paint_with(|ctx, theme| {
                stage.paint_picker(ctx, theme, &colors, 4., SdrRendition::default(), 1.25, Some([-2., 3.]), ColorWheelHold { key: 0, hold: Some(&hold) });
            }).into_iter().filter_map(|cmd| match cmd {
                DrawCmd::QuadSdf { rect, shape: ShapeKind::Circle, border_width, .. } if border_width == 2.
                    && near([rect.x + rect.width * 0.5, rect.y + rect.height * 0.5], [stage.rect.x + thumb[0], stage.rect.y + thumb[1]]) => Some(rect.width * 0.5 - 1.),
                _ => None,
            }).collect::<Vec<_>>()
        };
        let grown = |held| match outline(held)[..] { [radius] => radius / arc.marker_radius, ref other => panic!("{held:?}: {other:?}") };
        assert!((grown(ColorHeld::HueRing) - 1.).abs() < 1e-4 && (grown(ColorHeld::Intensity) - 1.4).abs() < 1e-4);
    }

    #[test]
    fn color_wheel_grips_straddle_the_fill_with_four_and_two_pixel_outlines() {
        let colors = layer_ui::ColorState::default();
        let stage = wheel_stage(242.);
        let commands = paint_with(|ctx, theme| {
            stage.paint_picker(ctx, theme, &colors, 0., SdrRendition::default(), 0., None, ColorWheelHold { key: 0, hold: None });
        });
        let wheel = stage.part(stage.layout.wheel);
        let geometry = layer_ui::ColorWheelGeometry::new(wheel.width).unwrap();
        for point in [colors.wheel_hue_marker(&geometry, colors.wheel_components()[0]), colors.wheel_marker(&geometry)] {
            for (outset, width, color) in [(2., 4., [0.,0.,0.,0.5]), (1., 2., [1.;4])] {
                let bounds = circle_rect(wheel.x + point[0], wheel.y + point[1], geometry.marker_radius() + outset);
                assert!(commands.iter().any(|cmd| {
                    let (ink, thickness) = match cmd {
                        DrawCmd::QuadSdf { shape: ShapeKind::Circle, border_color, border_width, .. } => (border_color, border_width),
                        DrawCmd::StrokeQuad { shape: ShapeKind::Circle, color, width, .. } => (color, width),
                        _ => return false,
                    };
                    *ink == color && *thickness == width && cmd.world_bounds(&TransformTree::new()) == bounds
                }), "missing {width}px grip ring at {bounds:?}");
            }
        }
    }

    #[test]
    fn color_wheel_swatch_paint_stays_inside_each_buttons_padding() {
        let colors = layer_ui::ColorState::default();
        for item in wheel_stage(242.).buttons(&colors) {
            let ColorPanelButton::Swatch(slot) = item.kind else { continue };
            let inset = if slot == layer_ui::ColorSlot::Foreground { 3. } else { 1. };
            let commands = wheel_button_paint(item, &colors);
            let rgba = match slot {
                layer_ui::ColorSlot::Foreground => Some(colors.foreground.rgba),
                layer_ui::ColorSlot::Background => Some(colors.background.rgba),
                _ => None,
            };
            let sample = commands.iter().find_map(|cmd| match cmd {
                DrawCmd::QuadSdf { rect, shape: ShapeKind::Circle, fill, .. }
                    if rgba.is_some_and(|wanted| fill.iter().zip(wanted).all(|(a, b)| (a - b).abs() < 0.001)) => Some(*rect),
                DrawCmd::Custom(draw) if crate::color_shaders::is_color_control_cmd(cmd, ColorControlKind::HdrSwatch) => Some(draw.rect),
                DrawCmd::FillQuad(quad) if matches!(quad.fill, FillStyle::Checker { .. }) => Some(quad.rect),
                _ => None,
            }).expect("wheel swatch sample");
            assert_eq!(sample, item.rect.expand(-inset), "{slot:?} sample inside its button");
            if slot == colors.slot {
                let ink = CapyTheme::dark_default().palette.text.0;
                assert!(commands.iter().any(|cmd| matches!(cmd, DrawCmd::StrokeQuad { color, width, .. }
                    if *color == ink && *width == 2. && cmd.world_bounds(&TransformTree::new()) == item.rect)));
            }
        }
    }

    #[test]
    fn color_wheel_buttons_use_the_native_sixteen_pixel_symbols() {
        let colors = layer_ui::ColorState::default();
        let mut missing = Vec::new();
        for item in wheel_stage(182.).buttons(&colors) {
            let expected = match item.kind {
                ColorPanelButton::Shape(ColorShape::Triangle, _) => "layer-color-triangle-symbolic",
                ColorPanelButton::Shape(ColorShape::Square, _) => "layer-color-square-symbolic",
                ColorPanelButton::Shape(ColorShape::Circle, _) => "layer-color-circle-symbolic",
                ColorPanelButton::Edit => "document-edit-symbolic",
                ColorPanelButton::Swap => "layer-color-swap-symbolic",
                _ => continue,
            };
            let commands = wheel_button_paint(item, &colors);
            let angle = if let ColorPanelButton::Shape(_, angle) = item.kind { angle } else { 0. };
            if !commands.iter().any(|cmd| matches!(cmd, DrawCmd::Icon { icon, rect, rotation, .. }
                if icon.as_str() == expected && rect.width == 16. && rect.height == 16. && *rotation == ctk_scene::Rotation::degrees(angle)
            )) {
                missing.push(expected);
            }
        }
        assert!(missing.is_empty(), "missing 16px wheel symbols: {missing:?}");
    }

    #[test]
    fn scaled_color_wheel_scales_controls_and_icons_while_keeping_twelve_px_readout() {
        let colors = layer_ui::ColorState::default();
        for (k, fg, bg, btn, gap, icon) in [
            (1.0_f32, 44.0_f32, 35.0_f32, 24.0_f32, 2.0_f32, 16.0_f32),
            (2.0_f32, 88.0_f32, 70.0_f32, 48.0_f32, 4.0_f32, 32.0_f32),
        ] {
            let scale = layer_ui::DrawerScale::from_factor(k);
            let theme = CapyTheme::dark_default().for_drawer(Some(scale));
            let w = scale.color_drawer_width();
            let stage = super::super::panel_layout::ColorPanelStage::fit(
                Rect::new(0., 0., w, w + 40.),
                false,
                &theme.metrics,
            )
            .unwrap();
            let items = stage.buttons(&colors);
            let find = |pred: fn(&ColorPanelButton) -> bool| items.into_iter().find(|i| pred(&i.kind)).unwrap();
            let fg_item = find(|b| matches!(b, ColorPanelButton::Swatch(layer_ui::ColorSlot::Foreground)));
            let bg_item = find(|b| matches!(b, ColorPanelButton::Swatch(layer_ui::ColorSlot::Background)));
            let edit_item = find(|b| matches!(b, ColorPanelButton::Edit));
            let swap_item = find(|b| matches!(b, ColorPanelButton::Swap));
            let readout_item = find(|b| matches!(b, ColorPanelButton::Readout));
            assert_eq!((fg_item.rect.width, fg_item.rect.height), (fg, fg), "k={k} fg");
            assert_eq!((bg_item.rect.width, bg_item.rect.height), (bg, bg), "k={k} bg");
            assert_eq!((edit_item.rect.width, edit_item.rect.height), (btn, btn), "k={k} edit");
            assert_eq!((swap_item.rect.width, swap_item.rect.height), (btn, btn), "k={k} swap");
            assert_eq!(swap_item.rect.x - bg_item.rect.max_x(), gap, "k={k} swap gap");

            let paint_with_theme = |item: ColorPanelItem| {
                let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
                comps.push(TestComp(Some(|ctx: &mut PaintCtx<'_, (), u8>, t: &CapyTheme| {
                    item.paint(ctx, t, &colors, 0., SdrRendition::default(), false, Interaction::NONE);
                })));
                let mut asm = SceneAssembly::new(TransformTree::new(), [600., 600.], 1., 0., ctk_scene::CornerCurve::SQUIRCLE);
                let mut splice = asm.splice_target();
                comps.build_scene(&theme, [600., 600.], 1., &mut splice);
                asm.list.commands
            };

            for (item, name) in [(edit_item, "document-edit-symbolic"), (swap_item, "layer-color-swap-symbolic")] {
                let cmds = paint_with_theme(item);
                assert!(
                    cmds.iter().any(|c| matches!(c, DrawCmd::Icon { icon: id, rect, .. } if id.as_str() == name && rect.width == icon && rect.height == icon)),
                    "k={k} {name} must paint {icon}px icon"
                );
            }

            let readout_cmds = paint_with_theme(readout_item);
            let runs: Vec<_> = readout_cmds.iter().filter_map(|c| match c {
                DrawCmd::TextRun(run) => Some(run),
                _ => None,
            }).collect();
            assert!(!runs.is_empty(), "k={k} readout must paint text");
            for run in runs {
                assert_eq!(run.font_size, 12.0, "k={k} readout text {:?} must stay 12px", run.text);
            }
        }
        let large_theme = CapyTheme::dark_default().for_drawer(Some(layer_ui::DrawerScale::from_factor(2.0)));
        let readout_font_at = |stage_size: f32| {
            let pad = large_theme.metrics.spacing.panel_inset;
            let stage = super::super::panel_layout::ColorPanelStage::fit(
                Rect::new(0., 0., stage_size + 2. * pad, stage_size + 2. * pad),
                false,
                &large_theme.metrics,
            )
            .unwrap();
            assert_eq!(stage.rect.width, stage_size);
            let readout = stage.buttons(&colors).into_iter().find(|i| matches!(i.kind, ColorPanelButton::Readout)).unwrap();
            let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            comps.push(TestComp(Some(|ctx: &mut PaintCtx<'_, (), u8>, t: &CapyTheme| {
                readout.paint(ctx, t, &colors, 0., SdrRendition::default(), false, Interaction::NONE);
            })));
            let mut asm = SceneAssembly::new(TransformTree::new(), [600., 600.], 1., 0., ctk_scene::CornerCurve::SQUIRCLE);
            let mut splice = asm.splice_target();
            comps.build_scene(&large_theme, [600., 600.], 1., &mut splice);
            let label = colors.readout_label();
            asm.list.commands.iter().find_map(|c| match c {
                DrawCmd::TextRun(run) if run.text.as_ref() == label => Some(run.font_size),
                _ => None,
            }).unwrap()
        };
        let at_240 = readout_font_at(240.0);
        let at_238 = readout_font_at(238.0);
        assert_eq!(at_240, 12.0);
        assert!((at_240 - at_238).abs() < 0.2, "readout font must shrink smoothly across 240->238: {at_240} vs {at_238}");
    }

    #[test]
    fn waveform_log_checkbox_paints_a_visible_check_and_unchecked_histogram_has_none() {
        let loc = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
        let clip = layer_ui::HistogramView::default();
        let icons = crate::capy_icons();
        for checked in [false, true] {
            let mut view = layer_ui::HistogramView::default();
            view.logarithmic = checked;
            let layout = ScopePanelRects::compute(Rect::new(0., 0., 247., 324.), &crate::CAPY_METRICS, checked).unwrap();
            let [log, _, _] = layout.toggle_items(&view, &clip, &loc);
            let commands = paint_with(|ctx, theme| { layout.paint_toggle(ctx, theme, &log, Interaction::NONE); });
            let mut marks = commands.iter().filter_map(|cmd| match cmd {
                DrawCmd::Icon { rect, icon, tint, .. } => Some((rect, icon, tint)), _ => None,
            });
            if checked {
                let (rect, icon, tint) = marks.next().expect("checked scope control has a mark");
                assert_eq!((rect.width, rect.height), (16., 16.));
                assert!(tint[3] > 0.);
                let svg = icons.svg_for_id(*icon).expect("checked scope glyph is in the shipped kit");
                let tree = resvg::usvg::Tree::from_str(svg, &Default::default()).unwrap();
                let mut pixels = resvg::tiny_skia::Pixmap::new(16, 16).unwrap();
                resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut pixels.as_mut());
                for (x, y) in [(4, 8), (6, 10), (11, 5)] { assert!(pixels.pixel(x, y).unwrap().alpha() > 128); }
                assert_eq!(pixels.pixel(4, 4).unwrap().alpha(), 0);
            }
            assert!(marks.next().is_none());
        }
    }

    #[test]
    fn scope_controls_keep_distinct_waveform_log_and_shared_clip_bindings() {
        use layer_ui::{HistogramAction, HistogramView, Localizer, UiLanguage};
        let loc = Localizer::shared(UiLanguage::English);
        let mut view = HistogramView::default(); view.logarithmic = true;
        let mut clip = HistogramView::default(); clip.shadows = true;
        let rects = ScopePanelRects::compute(Rect::new(0., 0., 242., 500.), &crate::CAPY_METRICS, true).unwrap();
        let [log, shadow, highlight] = rects.toggle_items(&view, &clip, &loc);
        assert!(log.active && shadow.active && !highlight.active);
        assert_eq!(log.kind.action(true, false), HistogramAction::WaveformLogarithmic { enabled: false });
        assert_eq!(log.kind.action(false, false), HistogramAction::Logarithmic { enabled: false });
        assert_eq!(shadow.kind.action(true, false), HistogramAction::Shadows { enabled: false });
        assert_eq!(highlight.key(), ctk::hash_key((4u8, 1usize)));
    }

    #[test]
    fn add_filter_hugs_its_icon_label_and_chevron_like_gtk() {
        let props = LayerPropertiesView {
            add_filter: Some(layer_ui::ContextMenu { title: "Add Filter".into(), ..Default::default() }),
            ..Default::default()
        };
        let theme = CapyTheme::default();
        let label = super::super::controls::measure_text_width_shared("Add Filter", theme.metrics.typography.header).ceil();
        let layout = PropertyPanelLayout::compute(Rect::new(1150., 316., 242., 207.), &props, &theme).unwrap();
        assert_eq!(layout.add_filter.map(|r| (r.width, r.max_x())), Some((6. + 16. + 4. + label + 6. + 16. + 6., 1384.)));
    }

    #[test]
    fn properties_measurement_uses_the_same_section_and_row_geometry_as_paint() {
        let make = |section: Option<&str>, kind, value: layer_core::EffectValue| layer_ui::PropertyControl {
            curve: None, gradient: None, paper: None, font: None, page: None, plot: Vec::new(),
            key: String::new(), label: String::new(), section: section.map(str::to_owned),
            section_id: None, kind, default: value.clone(), value, modified: false, color_action: None, reset: None, disabled: false,
        };
        let props = LayerPropertiesView {
            controls: vec![
                make(Some("a"), PropertyKind::Toggle, layer_core::EffectValue::Toggle(true)),
                make(None, PropertyKind::Number { numeric: layer_ui::NumericControl::percent() }, layer_core::EffectValue::Number(0.5)),
                make(Some("a"), PropertyKind::Curve, layer_core::EffectValue::Curve(Vec::new())),
                make(Some("b"), PropertyKind::Toggle, layer_core::EffectValue::Toggle(false)),
            ],
            ..Default::default()
        };
        let m = &crate::CAPY_METRICS;
        let rect = Rect::new(30., 40., 220., 0.);
        let mut rows = Vec::new();
        let mut sections = Vec::new();
        let extent = visit_property_controls(&props, m, rect, |idx, _, row, section| {
            rows.push(row);
            if let Some((_, section)) = section { sections.push((idx, section)); }
        });
        assert_eq!(sections.iter().map(|(idx, _)| *idx).collect::<Vec<_>>(), [0, 3]);
        assert_eq!(rows[0].y, rect.y + prm::SECTION_HEIGHT);
        assert_eq!(rows[1].y, rows[0].max_y());
        assert_eq!(rows[2].y, rows[1].max_y());
        assert_eq!(rows[3].y, rows[2].max_y() + prm::SECTION_HEIGHT);
        assert_eq!(rows[3].max_y() - rect.y, extent);
        assert_eq!(properties_content_height(&props, 260.0, m, 2),
            2. * m.spacing.panel_inset + m.typography.title.line_height + 2. * (m.control_height + m.spacing.sm) + extent);
    }

    #[test]
    fn properties_slider_row_scales_with_slots_without_label_track_overlap() {
        use crate::components::number_row::NumberRowLayout;
        use layer_ui::{DrawerScale, NumericControl, NumericKind};

        let control = |key: &str, label: &str, kind, value: layer_core::EffectValue| layer_ui::PropertyControl {
            curve: None, gradient: None, paper: None, font: None, page: None, plot: Vec::new(),
            key: key.into(), label: label.into(), section: None, section_id: None,
            kind, default: value.clone(), value, modified: false, color_action: None, reset: None, disabled: false,
        };
        let props = LayerPropertiesView {
            title: "Layer 1".into(),
            layer_type: "Paint layer".into(),
            controls: vec![
                control("opacity", "Opacity", PropertyKind::Number { numeric: NumericControl::layer_opacity() }, layer_core::EffectValue::Number(1.0)),
                control("blend_mode", "Blend mode", PropertyKind::Choice { options: vec!["Normal".into()].into() }, layer_core::EffectValue::Choice(0)),
            ],
            enabled: true,
            ..Default::default()
        };
        let cases = [
            ("unscaled", None),
            ("small-1.0", Some(DrawerScale::ONE)),
            ("medium-4/3", Some(DrawerScale::from_tile_height(48.0))),
            ("toolbar-medium-1.5", Some(DrawerScale::from_tile_height(54.0))),
            ("large-5/3", Some(DrawerScale::from_tile_height(60.0))),
            ("toolbar-large-2.0", Some(DrawerScale::from_tile_height(72.0))),
        ];
        for (name, scale) in cases {
            let theme = CapyTheme::dark_default().for_drawer(scale);
            let m = &theme.metrics;
            let slots = m.slider_row_slots();
            let width = scale.map_or(280.0, DrawerScale::layers_drawer_width);
            let inner = width - 2.0 * m.spacing.panel_inset;
            let measured = PropertyPanelLayout::measured_height(&props, inner, m);
            let viewport = Rect::new(0.0, 0.0, width, measured);
            let panel = PropertyPanelLayout::compute(viewport, &props, &theme).expect(name);
            assert_eq!(panel.content_height, measured, "{name}: measured height matches compute");
            let mut rows = Vec::new();
            visit_property_controls(&props, m, panel.controls, |idx, _, row, _| {
                rows.push((idx, row));
            });
            let (op_idx, op_row) = rows[0];
            let (_, blend_row) = rows[1];
            let rects = PropertyControlRects::compute(op_row, &props.controls[op_idx], m, panel.choice_label_width);
            assert_eq!(ctk::SliderRowSlots::GTK.row_height(), crate::components::number_row::NUMBER_ROW_HEIGHT);
            assert_eq!(rects.primary.height, slots.row_height(), "{name}: primary height matches slots.row_height()");
            assert_eq!(rects.primary.height, m.slider_row_height(), "{name}: primary height matches m.slider_row_height()");
            assert_eq!(
                properties_control_height(&props.controls[op_idx].kind, m),
                m.slider_row_height() + m.spacing.sm,
                "{name}: properties_control_height matches slider_row_height + gap"
            );
            let layout = NumberRowLayout::panel(rects.primary, &theme, NumericKind::Slider, 52.0);
            let track = layout.track_rect.expect("slider track");
            assert!(
                layout.label_rect.intersect(track).is_empty(),
                "{name}: label {:?} intersects track {:?} in row {:?} (slots={slots:?})",
                layout.label_rect, track, rects.primary
            );
            assert!(
                track.y - layout.label_rect.max_y() >= 4.0,
                "{name}: label {:?} and track {:?} gap {} < 4 px (row {:?}, slots={slots:?})",
                layout.label_rect, track, track.y - layout.label_rect.max_y(), rects.primary
            );
            assert!(
                rects.primary.height >= layout.label_rect.height + slots.band,
                "{name}: row height {} must fit label ({}) + band ({})",
                rects.primary.height, layout.label_rect.height, slots.band
            );
            assert!(
                layout.label_rect.y >= rects.primary.y && track.max_y() <= rects.primary.max_y(),
                "{name}: label {:?} or track {:?} leaves row {:?}",
                layout.label_rect, track, rects.primary
            );
            assert!(
                layout.readout_rect.y >= rects.primary.y && layout.readout_rect.max_y() <= rects.primary.max_y(),
                "{name}: readout {:?} leaves row {:?}",
                layout.readout_rect, rects.primary
            );
            assert_eq!(
                op_row.height,
                rects.primary.height + m.spacing.sm,
                "{name}: measured row pitch must match primary height + gap"
            );
            assert!(
                rects.primary.max_y() + m.spacing.sm <= blend_row.y + 0.01,
                "{name}: opacity row {:?} crowds blend row {:?}",
                rects.primary, blend_row
            );
        }
    }

    #[test]
    fn long_choice_label_preserves_choice_button_room_in_narrow_panel() {
        let choice = |key: &str, label: &str| layer_ui::PropertyControl {
            curve: None, gradient: None, paper: None, font: None, page: None, plot: Vec::new(),
            key: key.into(), label: label.into(), section: None, section_id: None,
            kind: PropertyKind::Choice { options: vec!["Automatic".into()].into() },
            default: layer_core::EffectValue::Choice(0), value: layer_core::EffectValue::Choice(0),
            modified: false, color_action: None, reset: None, disabled: false,
        };
        let props = LayerPropertiesView {
            controls: vec![
                choice("text_font", "Font"),
                choice("text_punctuation_width", "Punctuation width (mixed)"),
            ],
            ..Default::default()
        };
        let theme = CapyTheme::default();
        let layout = PropertyPanelLayout::compute(Rect::new(0., 0., 230., 400.), &props, &theme).unwrap();
        let content_width = layout.controls.width;
        let rects = PropertyControlRects::compute(
            Rect::new(0., 0., content_width, theme.metrics.control_height),
            &props.controls[0],
            &theme.metrics,
            layout.choice_label_width,
        );
        assert!(rects.primary.width >= content_width * 0.50);
    }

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

    type WheelFill = ([f32; 2], f32, [f32; 4], Option<ctk_scene::ClipId>);

    fn wheel_fills(commands: Vec<DrawCmd>) -> Vec<WheelFill> {
        commands.into_iter().filter_map(|cmd| match cmd {
            DrawCmd::QuadSdf { rect, shape: ShapeKind::Circle, fill, border_width, clip, .. } if fill[3] == 1. && border_width == 0. =>
                Some(([rect.x + rect.width * 0.5, rect.y + rect.height * 0.5], rect.width * 0.5, fill, clip)),
            _ => None,
        }).collect()
    }

    fn near(a: [f32; 2], b: [f32; 2]) -> bool { (a[0] - b[0]).hypot(a[1] - b[1]) < 1e-3 }

    #[test]
    fn a_held_wheel_splits_one_circle_into_the_live_paint_over_the_paint_at_press() {
        use layer_ui::{ColorHold, ColorWheelGeometry};
        let colors = layer_ui::ColorState::default();
        let rect = Rect::new(0., 0., 240., 240.);
        let geom = ColorWheelGeometry::new(240.).unwrap();
        let (marker, small, large) = (colors.wheel_marker(&geom), geom.marker_radius(), geom.compare_radius());
        let red = layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [1., 0., 0., 1.]).unwrap();
        let painted = |held: Option<ColorHeld>| {
            let hold = held.map(|held| ColorHold { before: red, held });
            let mut thumb = 0.;
            let fills = wheel_fills(paint_with(|ctx, theme| {
                thumb = paint_color_wheel(ctx, theme, rect, &colors, 0., SdrRendition::default(), ColorWheelHold { key: 1, hold: hold.as_ref() });
            }));
            (fills, thumb)
        };
        let (idle, thumb) = painted(None);
        assert_eq!((idle.iter().filter(|(center, ..)| near(*center, marker)).count(), thumb), (1, 1.));
        for (held, at) in [(ColorHeld::Field, marker), (ColorHeld::FingerField, [marker[0], marker[1] + small - large])] {
            let (fills, thumb) = painted(Some(held));
            let split: Vec<_> = fills.iter().filter(|(center, radius, ..)| near(*center, at) && *radius == large).collect();
            assert_eq!(split.len(), 2, "{held:?}: the paint at press below, the live paint clipped to the top half: {fills:?}");
            assert_eq!(split[0].2, [1., 0., 0., 1.]);
            assert!(split[0].3.is_none() && split[1].3.is_some());
            assert_eq!(fills.len(), 3, "{held:?}: one circle and the hue thumb, no second marker on the pick: {fills:?}");
            assert_eq!((fills[2].1, thumb), (small, 1.), "{held:?}: the hue thumb stays on top at its size");
        }
        for (held, hue_thumb, arc_thumb) in [(ColorHeld::HueRing, small * 1.4, 1.), (ColorHeld::Intensity, small, 1.4)] {
            let (fills, thumb) = painted(Some(held));
            assert_eq!((fills.len(), fills[0]), (2, idle[0]), "{held:?}: the field marker stays as it rests: {fills:?}");
            assert_eq!((fills[1].1, thumb), (hue_thumb, arc_thumb), "{held:?}: only the held thumb grows");
        }
    }

    struct HeldWheel(std::rc::Rc<std::cell::Cell<Option<layer_ui::ColorHold>>>);
    impl Component for HeldWheel {
        type Key = u8;
        type BuildCtx<'a> = CapyTheme;
        type EventCtx<'a> = ();
        type Target = ();
        type Msg = ();
        fn key(&self) -> u8 { 0 }

        fn build(&mut self, inputs: &mut ctk::BuildInputs<'_, '_, Self>, ctx: &mut PaintCtx<'_, (), u8>) {
            let hold = self.0.get();
            let colors = layer_ui::ColorState::default();
            paint_color_wheel(ctx, inputs.current_frame(), Rect::new(0., 0., 240., 240.), &colors, 0., SdrRendition::default(), ColorWheelHold { key: 1, hold: hold.as_ref() });
        }
    }

    fn held_wheel_frames(reduced: bool, held: ColorHeld, press_ms: u64) -> Vec<(u64, WheelFill, f32)> {
        let theme = CapyTheme::dark_default();
        let hold = std::rc::Rc::new(std::cell::Cell::new(None));
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.set_reduced_motion(reduced);
        comps.push(HeldWheel(hold.clone()));
        let before = layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [1., 0., 0., 1.]).unwrap();
        (0..=1400).step_by(4).map(|ms| {
            hold.set((8..8 + press_ms).contains(&ms).then_some(layer_ui::ColorHold { before, held }));
            let mut asm = SceneAssembly::new(TransformTree::new(), [400.0, 400.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
            comps.build_selected(&theme, ([400.0, 400.0], 1.0), ms * 1_000_000, &mut asm.splice_target(), |_| true, |_, _, _| {});
            let fills = wheel_fills(asm.list.commands);
            (ms, fills[0], fills[fills.len() - 1].1)
        }).collect()
    }

    #[test]
    fn the_held_circle_springs_past_full_size_dips_under_the_marker_and_turns_back_from_a_quick_tap() {
        let geom = layer_ui::ColorWheelGeometry::new(240.).unwrap();
        let (marker, small, large) = (layer_ui::ColorState::default().wheel_marker(&geom), geom.marker_radius(), geom.compare_radius());
        let growth = large - small;
        let radius = |frames: &[(u64, WheelFill, f32)], from: u64, to: u64| frames.iter().filter(|(ms, ..)| (from..to).contains(ms)).map(|(_, fill, _)| fill.1).collect::<Vec<_>>();
        let frames = held_wheel_frames(false, ColorHeld::Field, 600);
        assert!(frames.iter().all(|(_, fill, _)| near(fill.0, marker)), "a pen or mouse circle stays on the marker");
        let held = radius(&frames, 8, 608);
        let peak = held.iter().copied().fold(0., f32::max);
        let peak_ms = 8 + 4 * held.iter().position(|radius| *radius == peak).unwrap() as u64;
        assert!(peak > large + growth * 0.2 && peak < large + growth * 0.3 && (60..140).contains(&peak_ms), "it opens past full size: {peak} at {peak_ms} ms");
        assert!(radius(&frames, 450, 608).iter().all(|radius| (radius - large).abs() < 0.05), "and settles at full size");
        let released = radius(&frames, 608, 1400);
        let dip = released.iter().copied().fold(f32::MAX, f32::min);
        assert!(dip < small - growth * 0.2 && dip > small - growth * 0.35, "it closes under the marker: {dip}");
        assert!(radius(&frames, 1050, 1400).iter().all(|radius| (radius - small).abs() < 0.05), "and settles on the marker");
        let tap = radius(&held_wheel_frames(false, ColorHeld::Field, 40), 0, 1400);
        assert!(tap.iter().copied().fold(0., f32::max) < large - 1., "a quick tap turns back before full size");
        assert!(tap[13] > tap[12] + 0.5, "and keeps its speed through the release: {:?}", &tap[10..16]);
        assert!(tap.windows(2).all(|pair| (pair[1] - pair[0]).abs() < 2.5), "without a jump: {tap:?}");
        let reduced = held_wheel_frames(true, ColorHeld::Field, 600);
        assert!(reduced.iter().all(|(ms, fill, _)| fill.1 == if (8..608).contains(ms) { large } else { small }), "reduced motion snaps");
    }

    #[test]
    fn a_fingers_circle_keeps_its_bottom_edge_and_a_held_ring_grows_only_its_thumb() {
        let geom = layer_ui::ColorWheelGeometry::new(240.).unwrap();
        let (marker, small) = (layer_ui::ColorState::default().wheel_marker(&geom), geom.marker_radius());
        for (ms, fill, _) in held_wheel_frames(false, ColorHeld::FingerField, 600) {
            assert!((fill.0[0] - marker[0]).abs() < 1e-3 && (fill.0[1] + fill.1 - marker[1] - small).abs() < 1e-3, "{ms} ms: the bottom edge stays one marker radius below the pick: {fill:?}");
        }
        let ring = held_wheel_frames(false, ColorHeld::HueRing, 600);
        let thumb = |from: u64, to: u64| ring.iter().filter(|(ms, ..)| (from..to).contains(ms)).map(|(.., thumb)| *thumb).collect::<Vec<_>>();
        assert!(thumb(8, 608).iter().any(|thumb| *thumb > small * 1.44), "the hue thumb bounces");
        assert!(thumb(450, 608).iter().all(|thumb| (thumb - small * 1.4).abs() < 0.01) && thumb(1050, 1400).iter().all(|thumb| (thumb - small).abs() < 0.01));
        assert!(ring.iter().all(|(_, fill, _)| near(fill.0, marker) && fill.1 == small), "the field marker never moves or grows");
    }

    fn paint_with<F: FnOnce(&mut PaintCtx<'_, (), u8>, &CapyTheme)>(f: F) -> Vec<DrawCmd> {
        let theme = CapyTheme::dark_default();
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(TestComp(Some(f)));
        let mut asm = SceneAssembly::new(TransformTree::new(), [400.0, 400.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        let mut splice = asm.splice_target();
        comps.build_scene(&theme, [400.0, 400.0], 1.0, &mut splice);
        asm.list.commands
    }

    #[test]
    fn a_clipped_navigator_requests_its_overview_before_it_paints_it() {
        let mut camera = layer_ui::Camera::new([1000, 500], [1200, 800]);
        camera.center_on([500.0, 250.0]);
        let rect = Rect::new(20., 20., 208., 208.);
        let frame = |clip| {
            let geometry = layer_ui::NavigatorGeometry::new(&camera, [1000, 500], [rect.width, rect.height]);
            let mut spec = None;
            let commands = paint_with(|ctx, theme| {
                spec = paint_navigator_frame(ctx, theme, rect, Interaction::NONE, NavigatorImage {
                    generation: 0, geometry, handoff: None, clip, scale: 1.5, fallback_texture: None, paper_fill: Color::WHITE,
                });
            });
            (spec, commands.iter().any(|cmd| matches!(cmd, DrawCmd::Image { texture_id: NAVIGATOR_TEXTURE_ID, .. })))
        };
        let (hidden, drawn_hidden) = frame(Rect::new(0., 300., 400., 100.));
        let (shown, drawn_shown) = frame(Rect::new(0., 0., 400., 400.));
        assert!(!drawn_hidden && drawn_shown, "only the visible overview is drawn");
        assert!(hidden.is_some() && hidden == shown, "the clipped overview requests the texture it will show");

        let geometry = layer_ui::NavigatorGeometry::new(&camera, [1000, 500], [rect.width, rect.height]);
        let mut moving_demand = None;
        let moving_cmds = paint_with(|ctx, theme| {
            ctx.with_surface_motion(true, |ctx| {
                moving_demand = paint_navigator_frame(ctx, theme, rect, Interaction::NONE, NavigatorImage {
                    generation: 0, geometry, handoff: None, clip: Rect::new(0., 0., 400., 400.), scale: 1.5, fallback_texture: Some(99), paper_fill: Color::WHITE,
                });
            });
        });
        assert!(moving_demand.is_some_and(|d| d.is_stand_in()));
        assert!(!moving_cmds.iter().any(|cmd| matches!(cmd, DrawCmd::Image { texture_id: NAVIGATOR_TEXTURE_ID, .. })));
        assert!(moving_cmds.iter().any(|cmd| matches!(cmd, DrawCmd::Image { texture_id: NAVIGATOR_STAND_IN_TEXTURE_ID, .. })));
        assert!(moving_cmds.iter().any(|cmd| matches!(cmd, DrawCmd::Image { texture_id: 99, .. })));
    }

    #[test]
    fn proof_modes_use_separate_neutral_toggles_with_equal_label_weight() {
        use layer_ui::ProofMode::{Off, Print};
        let choices = [(Off, "Off".into(), Interaction::default()), (Print, "Print".into(), Interaction::default())];
        for selected in [Off, Print] {
            let theme = CapyTheme::dark_default();
            let cmds = paint_with(|ctx, t| {
                let rects = paint_proof_mode_segmented(ctx, t, Rect::new(8., 8., 226., 26.), &choices, selected);
                assert!((rects[1].x - rects[0].max_x() - 3.).abs() < 0.01);
                assert_eq!(rects[0].x, 8.);
                assert_eq!(rects[1].max_x(), 234.);
            });
            let active = cmds.iter().find_map(|cmd| match cmd {
                DrawCmd::QuadSdf { rect, fill, radii, .. } if *fill == theme.palette.native_control_fill.0 => Some((*rect, *radii)),
                _ => None,
            }).expect("selected proof toggle has the neutral control fill");
            assert_eq!(active.1, Radii::uniform(theme.metrics.radius.control));
            assert_eq!(active.0.x < 100., selected == Off);
            assert_eq!(cmds.iter().filter(|cmd| matches!(cmd, DrawCmd::TextRun(run) if run.font_weight == 700.0)).count(), 2);
        }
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
            paint_proof_dial(ctx, t, &geom, &ProofDialSpec {
                dial_rect: Rect::new(0.0, 0.0, 200.0, 200.0),
                texture_id: 20_000,
                texture_ready: true,
                sdr: SdrRendition::default(),
                reset_state: Interaction::default(),
            }, |_, _, _| {});
        });
        let arc_count = cmds.iter().filter(|c| matches!(c, DrawCmd::RingArc { .. })).count();
        assert_eq!(arc_count, 2);
        assert!(cmds.iter().any(|c| matches!(c, DrawCmd::Icon { icon, .. } if icon.as_str() == "view-refresh-symbolic")));
        assert!(!cmds.iter().any(|c| matches!(c, DrawCmd::Icon { icon, .. } if icon.as_str() == "edit-undo-symbolic")));
    }

    #[test]
    fn photo_histogram_empty_plot_leaves_the_panel_surface_visible() {
        let plot = Rect::new(8., 38., 231., 160.);
        let commands = paint_with(|ctx, theme| {
            paint_histogram_chart(ctx, theme, plot, [], &["0".into(), "1".into()]);
        });
        assert!(!commands.iter().any(|cmd| match cmd {
            DrawCmd::QuadSdf { rect, .. } => !rect.intersect(plot).is_empty(),
            DrawCmd::FillQuad(fill) => !fill.rect.intersect(plot).is_empty(),
            _ => false,
        }), "empty histogram painted a plot background or grid");
    }

    #[test]
    fn photo_histogram_places_axis_labels_between_the_bins_and_log_control() {
        let m = &crate::CAPY_METRICS;
        let layout = ScopePanelRects::compute(Rect::new(0., 0., 247., 288.), m, false).unwrap();
        let [left, right] = ["0".to_owned(), "1".to_owned()];
        let commands = paint_with(|ctx, theme| {
            paint_histogram_chart(ctx, theme, layout.chart, [], &[left.clone(), right.clone()]);
        });
        let label = |text: &str| commands.iter().find_map(|cmd| match cmd {
            DrawCmd::TextRun(run) if run.text.as_ref() == text => Some(run),
            _ => None,
        }).unwrap();
        let (low, high) = (label(&left), label(&right));
        let gap = layer_ui::PANEL_CONTROL_SPACING;
        assert_eq!((low.rect.y, high.rect.y), (layout.chart.max_y() + gap, layout.chart.max_y() + gap));
        assert_eq!((low.rect.x, high.rect.max_x()), (layout.chart.x, layout.chart.max_x()));
        assert_eq!((low.align, high.align), (TextAlign::Start, TextAlign::End));
        assert_eq!(layout.logarithmic.y, low.rect.max_y() + gap);
        assert_eq!(layout.logarithmic.height, layer_ui::PANEL_CONTROL_METRICS.control_height);
        assert_eq!(layout.status.y, layout.logarithmic.max_y() + gap);
    }

    #[test]
    fn histogram_renders_256_bins_and_waveform_renders_image_and_axis() {
        let bins: Vec<f32> = (0..256).map(|i| i as f32 / 255.0).collect();
        let hist_cmds = paint_with(|ctx, t| {
            paint_histogram_chart(
                ctx, t, Rect::new(0.0, 0.0, 256.0, 120.0),
                [(0, bins.clone()), (1, bins.clone())],
                &["0".into(), "1".into()],
            );
        });
        for channel in &CapyTheme::dark_default().palette.histogram_colors[..2] {
            let color = channel.with_alpha(0.55).0;
            let plots = hist_cmds.iter().filter_map(|cmd| match cmd {
                DrawCmd::StepArea { rect, heights, color: ink, .. } if *ink == color => Some((rect, heights)),
                _ => None,
            }).collect::<Vec<_>>();
            assert_eq!(plots.len(), 1);
            assert_eq!(*plots[0].0, Rect::new(0., 0., 256., 120.));
            assert_eq!(plots[0].1.as_ref(), bins.as_slice());
        }
        assert!(!hist_cmds.iter().any(|cmd| matches!(cmd, DrawCmd::Polyline { .. })));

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
            paint_stats_plot(ctx, t, Rect::new(0.0, 0.0, 200.0, 46.0), &samples, StatsView::FRAME_BUDGET_MS);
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
        assert_eq!(cells[grid.grid.cols()].2.y, first.max_y() + gap);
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
        let base_stats = stats_content_height(None, false, m);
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
            effect_passes: 0, selection_values: 0, selection_previews: 0, budget_ms: StatsView::FRAME_BUDGET_MS,
            chart_label: String::new(), chart_after_rows: 2, report: String::new(),
        };
        assert!(stats_content_height(Some(&rich), false, m) > base_stats);
        for (stats, width) in [(None, 20.0), (None, 220.0), (Some(&rich), 220.0)] {
            let rect = Rect::new(8.0, 12.0, width, 400.0);
            let loc = Localizer::shared(layer_ui::UiLanguage::English);
            let mut last_button = Rect::default();
            let mut text_bounds = Vec::new();
            let cmds = paint_with(|ctx, theme| {
                last_button = paint_stats_panel(ctx, theme, rect, stats, false, &loc, accesskit::NodeId(1), |kind, bounds, label| {
                    if let (ElementKind::TextRun, Some(value)) = (kind, label) {
                        text_bounds.push((bounds, value.to_owned()));
                    }
                }).copy;
            });
            assert_eq!(last_button.max_y(),
                rect.y + stats_content_height(stats, false, m));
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
    fn palette_visible_cells_use_actual_scroll_scope_and_mounted_swatch_identity() {
        let mut library = layer_ui::ColorLibrary::canonical();
        let colors = layer_ui::ColorState::default();
        let color = colors.definition();
        library.palettes[0].swatches = (2..242).map(|id| layer_ui::SavedColor { id, name: format!("Swatch {id}"), color }).collect();
        library.selected = Some(241);
        let loc = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
        let _ = paint_with(|ctx, theme| {
            let plan = PalettePanelPaint::compute(ctx, theme, Rect::new(0., 0., 242., 278.), PalettePanelPaintSpec {
                library: &library, colors: &colors, localizer: &loc, expanded: false, selector_state: Interaction::default(), unbounded_grid: false,
            }).unwrap();
            let pool = ctk::StableTransformPool::<u32>::new();
            let viewport = plan.rects.scroll_vp;
            let height = plan.scroll_height();
            for (offset, at_end) in [(0., false), (height - viewport.height, true)] {
                ctx.with_scroll(&pool, ctk::ScrollSpec { key: 1, viewport, content_height: height, offset_y: offset, axis: ctk::GestureAxis::Vertical }, |_, _| (), |ctx, scope| {
                    let cells = plan.saved_cells(scope, None).collect::<Vec<_>>();
                    assert!(cells.len() < library.palettes[0].swatches.len());
                    assert_eq!(cells.iter().any(|(_, cell)| matches!(cell, PaletteCell::Add { .. })), at_end);
                    let (rect, cell) = cells.iter().find(|(_, cell)| matches!(cell, PaletteCell::Saved { value, .. } if value.id == if at_end {241} else {2})).unwrap();
                    let PaletteCell::Saved { value, selected, geometry, .. } = cell else { unreachable!() };
                    assert_eq!(*selected, at_end);
                    let pos = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5 - scope.offset_y];
                    assert_eq!(geometry.slot_at(pos), Some((value.id - 2) as usize));
                    cell.paint(ctx, theme, *rect, (0., Default::default()), Interaction::default());
                });
            }
        });
    }

    #[test]
    fn expanded_recent_colors_stop_above_the_palette_footer() {
        let m = &CapyTheme::dark_default().metrics;
        for (height, rows) in [(150.0, 1), (193.0, 2), (400.0, 4)] {
            let body = Rect::new(0.0, 0.0, 364.0, height);
            let grid = PalettePanelRects::grid(body.width, m);
            let rects = PalettePanelRects::compute(body, 4, grid, 18, [80.0, 80.0], m);
            assert_eq!(rects.history.height, grid.height_for_rows(rows) as f32, "{height}");
            assert!(rects.history_divider.max_y() + m.spacing.md <= rects.scroll_divider.y || rows == 1, "{height}: {:?} {:?}", rects.history_divider, rects.scroll_divider);
        }
    }

    #[test]
    fn palette_footer_uses_native_line_boxes_and_menu_direction_in_both_themes() {
        use ctk::style::{MenuButtonCatalog, SurfaceTone};
        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            let m = &theme.metrics;
            let plan = paint_with(|ctx, _| {
                let body = Rect::new(86., 652., 242., 242.);
                let grid = PalettePanelRects::grid(body.width, m);
                let state = Interaction::default();
                let style = theme.menu_button_style(CapyMenuButton::PaletteSelector, SurfaceTone::Opaque, state);
                assert_eq!(style.text, m.typography.body);
                let widths = PalettePanelRects::footer_widths(ctx, &theme, "Ocean Study", "Charcoal", "#2E2E2E", state);
                let rects = PalettePanelRects::compute(body, 1, grid, 18, widths, m);
                assert_eq!(rects.scroll_vp, Rect::new(94., 707., 226., 110.));
                assert_eq!(rects.history_divider, Rect::new(94., 700., 226., 1.));
                assert_eq!(rects.scroll_divider, Rect::new(94., 834., 226., 1.));
                assert_eq!(rects.info.name.y, 841.);
                assert_eq!(rects.info.detail.y, 867.);
                assert_eq!(rects.info.detail.max_y(), 886.);
                assert_eq!(rects.sel_r.y, 850.);
                let menu = super::super::controls::paint_panel_menu(ctx, &theme, CapyMenuButton::PaletteSelector,
                    rects.sel_r, None, "Ocean Study", state, |_, _, _| {});
                assert_eq!(menu.text_rect.x, 100.);
                assert_eq!(menu.chevron_rect.width, 14.);
                let advance = ctx.measure_text("Ocean Study", style.text, None).width.ceil();
                assert_eq!(menu.chevron_rect.x, 100. + advance + 4.);
                let native = ctk::MenuButton::<CapyMenuButton>::layout(Rect::new(94., 850., 120., 26.), false, &style);
                assert_eq!(native.chevron_rect, Rect::new(194., 856., 14., 14.));
                assert_eq!(menu.chevron_rect.x - menu.text_rect.max_x(), 4.);
                let icons = crate::capy_icons();
                assert_eq!(icons.svg(menu.chevron_icon).unwrap(), icons.svg("layer-pan-up-symbolic").unwrap());
                assert_ne!(icons.svg(menu.chevron_icon), icons.svg("pan-down-symbolic"));
                rects.info.paint_name(ctx, &theme, "Charcoal", state);
                rects.info.paint_detail(ctx, &theme, "#2E2E2E");
            });
            let runs: Vec<_> = plan.iter().filter_map(|c| if let DrawCmd::TextRun(r) = c { Some(r) } else { None }).collect();
            assert_eq!(runs[1].font_weight, 400.);
            assert_eq!(runs[1].rect.max_x(), 314.);
            assert_eq!(runs[1].rect.y, 845.);
            assert_eq!(runs[2].font_size, m.typography.caption.size);
            assert_eq!(runs[2].color, theme.palette.text.with_alpha(0.55).0);
        }
    }

    #[test]
    fn palette_info_uses_native_stacked_name_and_detail_without_width_clipping() {
        let m = &crate::CAPY_METRICS;
        let info = PaletteInfoRects::compute(Rect::new(116., 200., 109., PaletteInfoRects::height(m)), m);
        let cmds = paint_with(|ctx, t| {
            info.paint_name(ctx, t, "Charcoal", Interaction::default());
            info.paint_detail(ctx, t, "#2E2E2E");
        });
        assert_eq!(info.name.max_y(), info.detail.y);
        assert!(info.name.width >= info.detail.width);
        let runs: Vec<_> = cmds.iter().filter_map(|c| match c { DrawCmd::TextRun(r) => Some(r), _ => None }).collect();
        assert_eq!(runs.len(), 2);
        assert!(runs.iter().all(|r| r.max_lines == Some(1)));
        assert!(runs[0].rect.max_y() <= runs[1].rect.y);
    }

    #[test]
    fn paint_palette_add_tile_paints_input_fill_with_the_control_radius_plus_three_pixels_and_plus_icon() {
        let theme = CapyTheme::dark_default();
        let cmds = paint_with(|ctx, t| {
            paint_palette_add_tile(ctx, t, Rect::new(0.0, 0.0, 34.0, 34.0), Interaction::default());
        });
        assert!(cmds.iter().any(|c| matches!(
            c,
            DrawCmd::QuadSdf { fill, radii, shape: ShapeKind::Squircle, .. }
                if *fill == theme.palette.text_input_fill.0
                    && *radii == Radii::uniform(layer_ui::squircle_radius(theme.metrics.radius.control * layer_ui::LEGACY_CSS_CORNER_FIT + PALETTE_ADD_RADIUS_EXTRA))
        )));
        assert!(cmds.iter().any(|c| matches!(c, DrawCmd::Icon { icon, rect, .. } if icon.as_str() == "list-add-symbolic" && rect.width == 14.)));
    }

    #[test]
    fn palette_saved_and_history_swatches_shrink_on_contact_while_empty_and_add_stay_fixed() {
        use ctk::{BuildInputs, Component, Components, CompositorMotionState, PodDamageTracker};
        let theme = CapyTheme::dark_default();
        let saved = layer_ui::SavedColor {
            id: 99,
            name: "Coral".into(),
            color: layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0.9, 0.3, 0.2, 1.0]).unwrap(),
        };
        let display = (1.0, SdrRendition::default());
        let scroll_id = ctk_scene::ScrollTree::new().push(ctk_scene::ScrollNode {
            offset: ctk_scene::SyncedScrollOffset::default(),
            content_size: ctk_scene::Size::new(200.0, 200.0),
            viewport_size: ctk_scene::Size::new(200.0, 200.0),
            transform: ctk_scene::TransformId::ROOT,
        });
        let geometry = PaletteSwatchGeometry {
            viewport: Rect::new(0.0, 0.0, 200.0, 200.0),
            grid_rect: Rect::new(0.0, 0.0, 200.0, 200.0),
            grid: PaletteGridLayout::new(200),
            scroll_id,
            built_offset: 0.0,
            swatch_count: 1,
            outer_scroll: false,
        };

        struct Probe<'a> {
            theme: &'a CapyTheme,
            saved: &'a layer_ui::SavedColor,
            display: (f32, SdrRendition),
            geometry: PaletteSwatchGeometry,
        }
        impl Component for Probe<'_> {
            type Key = u8;
            type Target = u8;
            type Msg = ();
            type BuildCtx<'a> = Interaction;
            type EventCtx<'a> = ();
            fn key(&self) -> u8 { 0 }
            fn can_reuse(&self) -> bool { false }
            fn build(&mut self, inputs: &mut BuildInputs<'_, '_, Self>, ctx: &mut PaintCtx<'_, u8, u8>) {
                let state = inputs.read(|&s| s);
                let cells = [
                    PaletteCell::Saved { palette: 7, value: self.saved, selected: false, geometry: self.geometry },
                    PaletteCell::History { index: 2, color: self.saved.color },
                    PaletteCell::Empty,
                    PaletteCell::Add { palette: 7 },
                    PaletteCell::Expand { expanded: false },
                ];
                for (i, cell) in cells.into_iter().enumerate() {
                    cell.paint(ctx, self.theme, Rect::new(i as f32 * 40.0, 0.0, 34.0, 34.0), self.display, state);
                }
            }
        }

        let run = |state: Interaction, reduced: bool| {
            let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            comps.set_reduced_motion(reduced);
            comps.push(Probe { theme: &theme, saved: &saved, display, geometry });
            let mut asm = SceneAssembly::new(TransformTree::new(), [240.0, 60.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
            comps.build_selected(&state, ([240.0, 60.0], 1.0), 10_000_000, &mut asm.splice_target(), |_| true, |_, _, _| {});
            let mut motion = CompositorMotionState::new();
            let (scene, _) = asm.finalize([240.0, 60.0], 1, true, 10_000_000, &mut PodDamageTracker::new(), &mut motion);
            (scene, motion)
        };

        let (scene, motion) = run(Interaction::CONTACT, false);
        let want = theme.press().scale_for(Rect::new(0.0, 0.0, 34.0, 34.0));
        assert_eq!(motion.declared_scales().len(), 2, "only Saved and History swatches shrink");
        assert!(motion.declared_scales().iter().all(|d| (d.target - want).abs() < 1e-5));
        assert!(scene.display_list.commands.iter().any(|c| c.transform() == ctk_scene::TransformId::ROOT));

        let (_, disabled) = run(Interaction::CONTACT | Interaction::DISABLED, false);
        assert!(disabled.declared_scales().is_empty());

        let (_, reduced) = run(Interaction::CONTACT, true);
        assert!(reduced.declared_scales().is_empty());
    }
}

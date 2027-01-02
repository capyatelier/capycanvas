pub mod editor;
pub mod ids;
pub mod mounted;
pub mod overlays;
pub mod phone;
pub mod phone_menu;

use std::sync::Arc;
use ctk::{
    Border, ButtonCatalog, Interaction, PaintCtx, RingArcSpec, SurfaceCatalog, TabBarCatalog,
    TypeStyle, fit_strip, hash_key, with_shared_measurer, strip_natural_width,
    WindowChromeState, WindowControlLabels, WindowControlMetrics,
    WindowControlButton, WindowControlOrder, WINDOW_CONTROL_SPACING,
};
use ctk_scene::{
    Color, FillStyle, GlassMode, GradientStop, GradientStops, PolylineVertex, Radii, Rect,
    ShapeKind, StrokeAlign, TextAlign, TextMeasureRequest, TextStyle, TextTruncate,
};
use layer_ui::{ApplicationMenu, ColorTrackKind, HeaderGeometry, HeaderItem, HeaderMetric, HeaderSize, Localizer, MessageId, CanvasBarItem, CanvasBarMenuId, CanvasBarView, CommandId, ToolOption, Battery, DocumentTabDrag, DocumentTabHit, NoticePlacement};

use crate::components::surface::{GlassTileStateSpec, HeaderChip, header_chip, header_pill, paint_glass_tile_state};
use crate::metrics::header::WORKSPACE_ITEM_MAX_WIDTH;
use super::controls::{ColorPair, ControlGlyph, TileButton, TileSurface, paint_tool_group_marker, tile_radii};
pub(crate) use super::controls::{DISABLED_BAR_ALPHA, bar_button_fill};
pub use super::controls::{CanvasBarButtonDraw, SPLIT_MENU_ARROW_WIDTH, paint_canvas_bar_button, paint_canvas_bar_separator};
#[cfg(test)]
use crate::CAPY_METRICS;
use crate::theme::{CapyButton, CapyMetrics, CapySurface, CapyTabBar, CapyTheme, rect_to_bounds};

pub use ctk_scene::Rect as HeaderRect;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SystemStatus {
    pub clock_text: Option<String>,
    pub battery: Option<layer_ui::Battery>,
}

pub fn window_control_labels(loc: &Localizer) -> WindowControlLabels<Arc<str>> {
    WindowControlLabels {
        minimize: loc.text(MessageId::COMMON_WINDOW_MINIMIZE),
        maximize: loc.text(MessageId::COMMON_WINDOW_MAXIMIZE),
        restore: loc.text(MessageId::COMMON_WINDOW_RESTORE), close: loc.text(MessageId::COMMON_CLOSE),
    }
}
pub fn window_control_metrics(size: HeaderSize) -> WindowControlMetrics {
    WindowControlMetrics { tile: size.tile(), margin: size.item_gap(), spacing: WINDOW_CONTROL_SPACING }
}
pub fn window_control_buttons(
    size: HeaderSize, viewport_width: f32, chrome: WindowChromeState,
) -> Vec<(WindowControlButton, Rect)> { window_control_metrics(size).buttons(viewport_width, chrome) }

pub struct HeaderModel<'a> {
    pub header: &'a layer_ui::HeaderLayout,
    pub loc: &'a Arc<Localizer>,
    pub tabs: &'a [layer_ui::DocumentTab],
    pub workspaces: &'a [layer_ui::WorkspaceChoice],
    pub platform: layer_ui::Platform,
    pub insets: [f32; 3],
    pub fullscreen: bool,
    pub gallery_available: bool,
    pub editing: bool,
    pub has_options: bool,
}

pub fn header_top_inset(chrome: WindowChromeState) -> f32 {
    chrome
        .insets
        .header_clearance()
        .top
        .max(chrome.insets.system_bars.top)
        .max(chrome.insets.cutout.top)
        .max(0.0)
}

pub fn header_measured_height(geometry: &HeaderGeometry, chrome: WindowChromeState) -> f32 {
    geometry.size.height() + geometry.top_inset.max(header_top_inset(chrome))
}

impl HeaderModel<'_> {
    pub fn resolve(&self, viewport_width: f32, chrome: WindowChromeState, m: &CapyMetrics,
        status: Option<&SystemStatus>, order: WindowControlOrder,
    ) -> HeaderGeometry {
        let (projected, item_metrics, insets) = self.measured(chrome, m, status, order);
        let mut geometry = projected.resolve_documents(viewport_width, insets, &item_metrics, self.editing, self.tabs.len().max(1));
        geometry.recovery = projected.needs_recovery(self.editing).then(|| projected.size.recovery_bounds(viewport_width, insets[1]));
        let top = header_top_inset(chrome);
        if top > 0.0 {
            geometry.offset_y(top);
        }
        geometry
    }

    pub fn editor_layout(&self, viewport_width: f32, top_inset: f32, m: &CapyMetrics) -> Option<editor::HeaderEditorLayout> {
        let projected = self.header.projected_for_host(self.platform, self.gallery_available);
        self.editing.then(|| editor::HeaderEditorLayout::resolve(&projected, self.platform, self.loc, m, viewport_width, projected.size.height() + top_inset.max(0.0)))
    }

    pub fn measured(&self, chrome: WindowChromeState, m: &CapyMetrics, status: Option<&SystemStatus>, order: WindowControlOrder,
    ) -> (layer_ui::HeaderLayout, Vec<HeaderMetric>, [f32; 2]) {
        use HeaderItem as I;
        let projected = self.header.projected_for_host(self.platform, self.gallery_available);
        let (size, loc) = (projected.size, self.loc);
        let (fullscreen, editing, docs) = (chrome.fullscreen || self.fullscreen, self.editing, self.tabs.len().max(1));
        let active_tab = layer_ui::DocumentTab::active_or_first(self.tabs);
        let menu_pad = header_end_pad(size.tile(), m.control_height, m.header_menu_bar_pad);
        let menus_w = strip_natural_width(
            menu_pad, m.header_menu_bar_gap, size.tile(),
            ApplicationMenu::ALL.iter().map(|am| header_menu_item_width(am.localized_label(loc).as_ref(), m)),
        );
        let ws_w = header_workspace_switcher_width(self.workspaces.iter().map(|c| header_workspace_item_width(&c.name, m)), self.has_options, m);
        let clock_w = if !fullscreen && !editing { 0.0 }
            else if let Some(t) = status.and_then(|st| st.clock_text.as_deref()) { header_clock_measured_width(t, m) }
            else if status.is_some() && !editing { 0.0 }
            else { m.header_clock_width };
        let battery_w = if (!fullscreen && !editing) || (status.is_some_and(|st| st.battery.is_none()) && !editing) { 0.0 }
            else { size.tile() };
        let item_metrics: Vec<HeaderMetric> = projected.entries().map(|entry| HeaderMetric {
            id: entry.id,
            width: match entry.item {
                I::MenuLabels => menus_w, I::Workspaces => ws_w,
                I::DocumentTitle if docs > 1 => HEADER_MULTI_TAB_BASE_WIDTH,
                I::DocumentTitle => header_single_title_width(&format_single_document_title(active_tab, &loc.text(MessageId::DOCUMENTS_UNTITLED)), m),
                I::Clock => clock_w, I::Battery => battery_w, _ => size.tile(),
            },
        }).collect();
        let native = window_control_metrics(size).insets_for(chrome, order);
        let clear = chrome.insets.header_clearance();
        let safe_area = [clear.left, clear.right];
        let mut insets: [f32; 2] = std::array::from_fn(|i| self.insets[i].max(native[i]).max(safe_area[i]));
        if projected.needs_recovery(editing) { insets[1] += size.recovery_inset(); }
        (projected, item_metrics, insets)
    }
}

pub const HEADER_MULTI_TAB_BASE_WIDTH: f32 = 180.0;
pub const HEADER_OVERFLOW_ICON: &str = "layer-more-symbolic";
const HEADER_WORKSPACE_OPTIONS_WIDTH: f32 = 20.0;

pub fn header_menu_item_width(label: &str, m: &CapyMetrics) -> f32 {
    let w = measure_text_style(label, m.typography.label, None, Some(1))[0];
    (w + m.header_menu_item_pad).ceil()
}

pub fn header_workspace_item_width(name: &str, m: &CapyMetrics) -> f32 {
    let w = measure_text_style(name, m.typography.label, None, Some(1))[0];
    (w + m.header_menu_item_pad).ceil().min(WORKSPACE_ITEM_MAX_WIDTH)
}

pub fn header_workspace_switcher_width(widths: impl IntoIterator<Item = f32>, has_options: bool, m: &CapyMetrics) -> f32 {
    let body = strip_natural_width(0.0, m.header_menu_bar_gap, 0.0, widths)
        .min(layer_ui::WORKSPACE_SWITCHER_MAX_CONTENT_WIDTH as f32);
    let options = if has_options { HEADER_WORKSPACE_OPTIONS_WIDTH + m.header_menu_bar_gap } else { 0.0 };
    (m.spacing.pad_compact * 2.0 + body + options).max(m.header_workspaces_width)
}

pub fn header_single_title_width(title: &str, m: &CapyMetrics) -> f32 {
    let style = TypeStyle { weight: 600.0, ..m.typography.body };
    let w = measure_text_style(title, style, None, Some(1))[0];
    (w + m.header_title_pad).ceil()
}

pub fn header_clock_measured_width(text: &str, m: &CapyMetrics) -> f32 {
    let style = m.typography.body;
    let w = with_shared_measurer(|cached| cached.measure(TextMeasureRequest::new(text, TextStyle::new(style.size)
        .with_weight(style.weight).with_tabular_nums(true)).with_max_lines(Some(1))).width);
    (w + m.header_title_pad).ceil().max(m.header_clock_width)
}

const CAPTION_ALPHA: f32 = 0.80;
const BATTERY_FRAME: f32 = 28.0;
const BATTERY_CONTENT: [f32; 4] = [1.0, 7.75, 26.5, 12.5];
const BATTERY_LEVEL: [f32; 4] = [3.0, 10.0, 20.0, 8.0];
const BATTERY_LEVEL_RADIUS: f32 = 4.0;
const BATTERY_RING_ALPHA: f32 = 0.42;
const BATTERY_CAP_ALPHA: f32 = 0.5;
const TAB_CLOSE_SIZE: f32 = 24.0;
const TAB_CLOSE_ICON_SIZE: f32 = 16.0;
const TAB_DIVIDER_HEIGHT_RATIO: f32 = 0.80;
const TAB_DIVIDER_ALPHA: f32 = 0.15;
const CANVAS_BAR_HEIGHT: f32 = 36.0;
pub const CANVAS_BAR_HEIGHT_PX: f32 = CANVAS_BAR_HEIGHT;
const CANVAS_BAR_CLEARANCE: f32 = 5.0;
pub(super) const BAR_CLEARANCE: f32 = CANVAS_BAR_CLEARANCE;
pub(crate) const CANVAS_BAR_GAP: f32 = layer_ui::TILE_GAP;
pub(crate) const CANVAS_BAR_TEXT_PAD_X: f32 = 10.0;
const CANVAS_BAR_CAPTION_LEADING: f32 = 12.0;
const CANVAS_BAR_CAPTION_TRAILING: f32 = 8.0;
const NOTICE_PAD_X: f32 = 12.0;
const NOTICE_PAD_Y: f32 = 6.0;
const NOTICE_ACTION_GAP: f32 = 6.0;
const NOTICE_ROW_GAP: f32 = 8.0;

fn measure_text_style(text: &str, style: TypeStyle, max_width: Option<f32>, max_lines: Option<u32>) -> [f32; 2] {
    with_shared_measurer(|cached| {
        let ts = TextStyle::new(style.size)
            .with_weight(style.weight)
            .with_line_height(Some(style.line_height / style.size.max(1.0)));
        let s = cached.measure(
            TextMeasureRequest::new(text, ts)
                .with_max_width(max_width)
                .with_max_lines(max_lines),
        );
        [s.width, s.height]
    })
}

#[allow(clippy::too_many_arguments)]
pub fn paint_zen_button<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    icon: &'static str,
    preferred_icon_size: f32,
    state: Interaction,
    content_opacity: f32,
) {
    let radii = tile_radii(rect, None);
    header_chip(ctx, theme, "zen-button", HeaderChip { rect, radii, content_opacity }, state, |ctx| {
        let icon_size = preferred_icon_size.min((rect.width - 2.0).max(theme.metrics.icon.sm)).max(theme.metrics.icon.sm);
        let tint = if state.is_disabled() { theme.palette.text.with_alpha(theme.metrics.field.disabled_opacity) } else { theme.palette.text };
        ctx.declare(rect).icon(icon, tint, Some(icon_size)).finish();
    });
}

fn header_end_pad(height: f32, control_height: f32, min_pad: f32) -> f32 {
    ((height - control_height.min(height)) * 0.5).max(min_pad)
}

fn paint_header_menu_bar<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, compact: Option<(f32, bool)>,
    loc: &Localizer, open: Option<ApplicationMenu>,
    mut on_item: impl FnMut(&mut PaintCtx<'_, T, O>, ApplicationMenu, &str, Rect) -> Interaction,
) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let mut item = |menu, label: &str, r: Rect| {
        let selected = open == Some(menu);
        let state = on_item(ctx, menu, label, r).with(Interaction::SELECTED, selected);
        let style = theme.button_style(CapyButton::Header, ctx.tone, state);
        let radius = if compact.is_some() { layer_ui::tile_corner_radius(r.width, r.height) } else { (r.height * 0.5).min(m.radius.control) };
        let base_fill = if selected && !state.is_disabled() { c.text.with_alpha(0.16) } else { Color::TRANSPARENT };
        paint_glass_tile_state(ctx, theme, r, GlassTileStateSpec {
            radii: Radii::uniform(radius),
            shape: ShapeKind::Squircle,
            base_fill,
            fade_rgb: c.text,
            on_glass: true,
            tint_weights: if selected { [0.0, 0.0] } else { [crate::theme::HEADER_HOVER_TINT, 0.16] },
            border: Border::NONE,
            focus_ring: style.focus_ring,
            transition: style.transition,
        }, state);
        let fg = if state.is_disabled() { c.text.with_alpha(theme.metrics.field.disabled_opacity) } else { c.text };
        if let Some((size, unsaved)) = compact {
            let size = size.min(r.height - 2.0 * m.header_chrome_pad).max(m.icon.sm);
            ctx.declare(r).icon(m.icons.menu, fg, Some(size)).finish();
            if unsaved { ctx.corner_dot(r, theme.palette.text); }
        } else {
            let width = (r.width - m.spacing.lg * 2.0).max(8.0);
            let height = m.typography.label.line_height;
            let text_rect = Rect::new(r.x + (r.width - width) * 0.5, r.y + (r.height - height) * 0.5, width, height);
            ctx.declare(text_rect).text(label, m.typography.label, fg, TextAlign::Center)
                .text_truncate(TextTruncate::Ellipsis).max_lines(Some(1)).finish();
        }
    };
    if compact.is_some() {
        item(ApplicationMenu::Primary, ApplicationMenu::Primary.localized_label(loc).as_ref(), rect);
    } else {
        let height = m.control_height.min(rect.height);
        let pad = header_end_pad(rect.height, height, m.header_menu_bar_pad);
        let strip = Rect::new(rect.x, rect.y + (rect.height - height) * 0.5, rect.width, height);
        let labels = ApplicationMenu::ALL.map(|menu| menu.localized_label(loc));
        let widths = labels.each_ref().map(|label| header_menu_item_width(label, m));
        fit_strip(strip, pad, m.header_menu_bar_gap, 24.0, widths, |idx, r| {
            item(ApplicationMenu::ALL[idx], labels[idx].as_ref(), r);
        });
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkspaceSwitcherTarget { Choice(usize), Compact, Options }

pub struct WorkspaceSwitcherSpec<'a> {
    pub rect: Rect,
    pub compact: bool,
    pub choices: &'a [layer_ui::WorkspaceChoice],
    pub active_idx: Option<usize>,
    pub ready: bool,
    pub fallback_title: &'a str,
    pub has_options: bool,
    pub inherited_ink: Option<Color>,
}

pub fn paint_workspace_switcher<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    spec: &WorkspaceSwitcherSpec<'_>,
    on_item: impl FnMut(&mut PaintCtx<'_, T, O>, WorkspaceSwitcherTarget, Rect) -> Interaction,
) {
    paint_workspace_switcher_with_backing(ctx, theme, spec, 1.0, None::<fn(&mut PaintCtx<'_, T, O>)>, on_item);
}

pub(super) fn paint_workspace_switcher_with_backing<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    spec: &WorkspaceSwitcherSpec<'_>,
    content_opacity: f32,
    compact_backing: Option<impl FnOnce(&mut PaintCtx<'_, T, O>)>,
    mut on_item: impl FnMut(&mut PaintCtx<'_, T, O>, WorkspaceSwitcherTarget, Rect) -> Interaction,
) {
    let (m, c) = (&theme.metrics, &theme.palette);
    if spec.choices.is_empty() {
        if let Some(backing) = compact_backing { backing(ctx); }
        let pad = m.spacing.xl;
        let th = m.typography.label.line_height;
        let tr = Rect::new(
            spec.rect.x + pad,
            spec.rect.y + (spec.rect.height - th) * 0.5,
            (spec.rect.width - pad * 2.0).max(16.0),
            th,
        );
        ctx.with_opacity(content_opacity, |ctx| {
            ctx.declare(tr)
                .text(spec.fallback_title, m.typography.label, c.text, TextAlign::Center)
                .text_truncate(TextTruncate::Ellipsis)
                .max_lines(Some(1))
                .finish();
        });
        return;
    }
    let pill_h = m.control_height.min(spec.rect.height);
    let pad = if spec.compact {
        header_end_pad(spec.rect.height, pill_h, m.spacing.pad_compact)
    } else {
        m.spacing.pad_compact
    };
    let gap = m.header_menu_bar_gap;
    let radius = (pill_h * 0.5).min(m.radius.control);
    if spec.compact {
        let active_name = spec
            .active_idx
            .and_then(|i| spec.choices.get(i).map(|choice| choice.name.as_str()))
            .unwrap_or(spec.fallback_title);
        let pill = Rect::new(
            spec.rect.x + pad,
            spec.rect.y + (spec.rect.height - pill_h) * 0.5,
            (spec.rect.width - pad * 2.0).max(24.0),
            pill_h,
        );
        let state = on_item(ctx, WorkspaceSwitcherTarget::Compact, pill).with(Interaction::DISABLED, !spec.ready);
        let press_rect = if compact_backing.is_some() { spec.rect } else { pill };
        ctx.press_surface("header-workspace-compact", press_rect, state, theme.press(), |ctx, state| {
            if let Some(backing) = compact_backing { backing(ctx); }
            ctx.with_opacity(content_opacity, |ctx| {
                let style = theme.button_style(CapyButton::Pill, ctx.tone, state);
                let base_fill = if state.is_selected() { style.fill } else { Color::TRANSPARENT };
                paint_glass_tile_state(ctx, theme, pill, GlassTileStateSpec {
                    radii: Radii::uniform(radius),
                    shape: style.shape,
                    base_fill,
                    fade_rgb: if state.is_selected() { c.header_selection } else { c.text },
                    on_glass: true,
                    tint_weights: [0.08, 0.16],
                    border: style.border,
                    focus_ring: style.focus_ring,
                    transition: style.transition,
                }, state);
                let chev = m.icon.chevron;
                let chev_r = Rect::new(
                    pill.max_x() - m.spacing.lg - chev,
                    pill.y + (pill.height - chev) * 0.5,
                    chev,
                    chev,
                );
                let text_w = (chev_r.x - pill.x - m.spacing.lg - m.spacing.sm).max(12.0);
                let th = m.typography.label.line_height;
                ctx.declare(Rect::new(
                    pill.x + m.spacing.lg,
                    pill.y + (pill.height - th) * 0.5,
                    text_w,
                    th,
                ))
                .text(active_name, m.typography.label, style.text_color, TextAlign::Start)
                .text_truncate(TextTruncate::Ellipsis)
                .max_lines(Some(1))
                .finish();
                ctx.declare(chev_r).icon(m.icons.dropdown_arrow, style.icon_color, Some(chev)).finish();
            });
        });
        return;
    }
    let strip = Rect::new(
        spec.rect.x,
        spec.rect.y + (spec.rect.height - pill_h) * 0.5,
        spec.rect.width - if spec.has_options { HEADER_WORKSPACE_OPTIONS_WIDTH + gap } else { 0. },
        pill_h,
    );
    let widths: Vec<_> = spec.choices.iter().map(|choice| header_workspace_item_width(&choice.name, m)).collect();
    fit_strip(strip, pad, gap, 24.0, widths.iter().copied(), |idx, pill_rect| {
        let selected = spec.active_idx == Some(idx);
        let state = on_item(ctx, WorkspaceSwitcherTarget::Choice(idx), pill_rect)
            .with(Interaction::SELECTED, selected)
            .with(Interaction::DISABLED, !spec.ready);
        let style = theme.button_style(CapyButton::Pill, ctx.tone, state);
        let fill = ctx.transition_fill(style.fill, style.transition);
        ctx.declare(pill_rect).radius(radius).border(style.border).fill(fill).focus_ring(style.focus_ring).finish();
        let text_w = (pill_rect.width - m.spacing.lg * 2.0).max(12.0);
        let th = m.typography.label.line_height;
        ctx.declare(Rect::new(
            pill_rect.x + (pill_rect.width - text_w) * 0.5,
            pill_rect.y + (pill_rect.height - th) * 0.5,
            text_w,
            th,
        ))
        .text(spec.choices[idx].name.as_str(), m.typography.label, spec.inherited_ink.filter(|_| !selected).unwrap_or(style.text_color), TextAlign::Center)
        .text_truncate(TextTruncate::Ellipsis)
        .max_lines(Some(1))
        .finish();
    });
    if spec.has_options {
        let rect = Rect::new(spec.rect.max_x() - pad - HEADER_WORKSPACE_OPTIONS_WIDTH, strip.y, HEADER_WORKSPACE_OPTIONS_WIDTH, pill_h);
        let state = on_item(ctx, WorkspaceSwitcherTarget::Options, rect).with(Interaction::DISABLED, !spec.ready);
        let style = theme.button_style(CapyButton::Pill, ctx.tone, state);
        let fill = ctx.transition_fill(style.fill, style.transition);
        if fill.0[3] > 0.0 || style.focus_ring.is_some() {
            ctx.declare(rect).radius(radius).fill(fill).focus_ring(style.focus_ring).finish();
        }
        ctx.declare(rect).icon("layer-more-small-symbolic", style.icon_color.with_alpha(style.icon_color.0[3] * 0.7), Some(m.icon.md)).finish();
    }
}

#[derive(Clone, Copy, Debug)]
pub struct DocumentTabDragVisual<'a> {
    pub source_index: usize,
    pub dragged_x: f32,
    pub offsets: &'a [f32],
}

pub enum DocumentTabDragStep {
    Pending,
    Updated,
}

pub enum DocumentTabDropOutcome {
    Reorder { id: String, before_id: Option<String> },
    Select { id: String },
    Cancel,
}

pub struct DocumentTabDragState {
    pub id: String,
    pub source_index: usize,
    motion: ctk::DirectDrag<usize>,
    strip_rect: Rect,
    gap: f32,
    order: Vec<String>,
    drag: Option<DocumentTabDrag>,
    dragged_x: f32,
    target_offsets: Vec<f32>,
    slides: ctk::widget::tab_bar::TabSlideTracker<usize>,
    before_id: Option<String>,
    attached: bool,
    in_place: bool,
}

impl DocumentTabDragState {
    pub fn begin(id: String, order: Vec<String>, origin: [f32; 2], strip_rect: Rect, gap: f32) -> Option<Self> {
        let (source_index, len) = (order.iter().position(|t| t == &id)?, order.len());
        let initial_x = document_tab_rects(strip_rect, len, gap).nth(source_index)?.x;
        let before_id = order.get(source_index + 1).cloned();
        Some(Self {
            id, source_index, motion: ctk::DirectDrag::press(source_index, origin, [initial_x, strip_rect.y], None, 0, 0),
            strip_rect, gap, order, drag: None, dragged_x: initial_x, target_offsets: vec![0.0; len],
            slides: Default::default(), before_id, attached: true, in_place: true,
        })
    }

    pub fn begin_for_tabs(id: &str, tabs: &[layer_ui::DocumentTab], origin: [f32; 2], strip_rect: Rect, gap: f32) -> Option<Self> {
        Self::begin(id.to_owned(), tabs.iter().map(|tab| tab.id.clone()).collect(), origin, strip_rect, gap)
    }

    fn same_order(&self, current_tabs: &[layer_ui::DocumentTab]) -> bool { self.order.iter().map(String::as_str).eq(current_tabs.iter().map(|t| t.id.as_str())) }
    pub fn visual_for(&self, current_tabs: &[layer_ui::DocumentTab], now_ns: u64) -> Option<(usize, f32, Vec<f32>)> { (self.motion.is_dragging() && self.same_order(current_tabs)).then(|| self.visual_snapshot_at(now_ns)) }
    pub fn interpolated_offsets(&self, now_ns: u64) -> Vec<f32> { (0..self.target_offsets.len()).map(|index| self.slides.sample(&index, 0.0, now_ns)).collect() }
    pub fn visual_snapshot_at(&self, now_ns: u64) -> (usize, f32, Vec<f32>) { (self.source_index, self.dragged_x, self.interpolated_offsets(now_ns)) }
    pub fn slide_active_at(&self, now_ns: u64) -> bool { self.motion.is_dragging() && self.slides.is_active(now_ns) }

    pub fn pointer_move(&mut self, event: &ctk::PointerEvent) -> DocumentTabDragStep {
        let (pos, now_ns) = (event.pos, event.now_ns);
        let origin = self.motion.origin();
        if !self.motion.is_dragging() {
            if !event.moved_past(origin) {
                return DocumentTabDragStep::Pending;
            }
            let count = self.order.len();
            if count > 1 && self.strip_rect.width > 0.0 {
                let ids: Vec<u64> = (1..=count as u64).collect();
                let hits: Vec<DocumentTabHit> = ids
                    .iter()
                    .zip(document_tab_rects(self.strip_rect, count, self.gap))
                    .map(|(&uid, rect)| DocumentTabHit { id: uid, bounds: rect_to_bounds(rect) })
                    .collect();
                let source_uid = (self.source_index + 1) as u64;
                self.drag = DocumentTabDrag::new(&ids, source_uid, origin, &hits, rect_to_bounds(self.strip_rect));
            }
        }
        if self.drag.is_some() { self.motion.move_free(pos, event.device_ns, now_ns); }
        if let Some(drag) = &self.drag && let Some(slide) = drag.preview(pos) {
            self.dragged_x = slide.bounds.x;
            self.attached = slide.attached;
            self.in_place = slide.in_place;
            self.before_id = slide
                .before
                .and_then(|uid| self.order.get(uid.saturating_sub(1) as usize).cloned());
            if self.target_offsets != slide.offsets {
                for (index, offset) in slide.offsets.iter().enumerate() { self.slides.set_target(index, *offset, now_ns, false, crate::CAPY_METRICS.motion.tab_slide()); }
                self.target_offsets = slide.offsets;
            }
        }
        DocumentTabDragStep::Updated
    }

    pub fn finish(self, hovered: bool, current_tabs: &[layer_ui::DocumentTab]) -> DocumentTabDropOutcome {
        if self.motion.is_dragging() {
            if self.attached && !self.in_place && self.same_order(current_tabs) {
                DocumentTabDropOutcome::Reorder { id: self.id, before_id: self.before_id }
            } else {
                DocumentTabDropOutcome::Cancel
            }
        } else if hovered {
            DocumentTabDropOutcome::Select { id: self.id }
        } else {
            DocumentTabDropOutcome::Cancel
        }
    }
}

pub struct DocumentTabsSpec<'a> {
    pub rect: Rect,
    pub gap: f32,
    pub tabs: &'a [layer_ui::DocumentTab],
    pub compact: bool,
    pub fallback_title: &'a str,
    pub drag: Option<DocumentTabDragVisual<'a>>,
    pub dim: f32,
}

pub fn format_single_document_title(entry: Option<&layer_ui::DocumentTab>, fallback: &str) -> String {
    let Some(t) = entry else { return fallback.to_owned(); };
    let dot = if t.modified { "• " } else { "" };
    if t.width > 0 && t.height > 0 {
        format!("{dot}{} · {} × {}", t.title, t.width, t.height)
    } else {
        format!("{dot}{}", t.title)
    }
}

pub fn document_tab_rects(strip: Rect, count: usize, gap: f32) -> impl Iterator<Item = Rect> {
    let width = ((strip.width - gap * count.saturating_sub(1) as f32) / count.max(1) as f32).max(0.0);
    (0..count).map(move |idx| Rect::new(strip.x + idx as f32 * (width + gap), strip.y, width, strip.height))
}

pub fn document_tab_close_rect(tab_rect: Rect) -> Option<Rect> {
    let close_size = TAB_CLOSE_SIZE.min((tab_rect.height - 4.0).max(16.0));
    let inset = ((tab_rect.height - close_size) * 0.5).max(2.0);
    if tab_rect.width < close_size + inset * 2.0 + 24.0 {
        return None;
    }
    Some(Rect::new(
        tab_rect.max_x() - inset - close_size,
        tab_rect.y + (tab_rect.height - close_size) * 0.5,
        close_size,
        close_size,
    ))
}

pub fn paint_document_tabs<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    spec: &DocumentTabsSpec<'_>,
    mut tab_state: impl FnMut(&mut PaintCtx<'_, T, O>, usize, Rect, Option<Rect>) -> (Interaction, Interaction),
) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let rect = spec.rect;
    let pill_r = rect.height * 0.5;
    if spec.tabs.len() <= 1 {
        let single_title = format_single_document_title(spec.tabs.first(), spec.fallback_title);
        let style = TypeStyle { weight: 600.0, ..m.typography.body };
        let (pad_x, pad_y) = (m.header_title_pad * 0.5, m.header_title_pad_y);
        let content = Rect::new(rect.x + pad_x, rect.y + pad_y, (rect.width - 2.0 * pad_x).max(0.0), (rect.height - 2.0 * pad_y).max(0.0));
        let tw = content.width.max(16.0);
        let th = style.line_height;
        ctx.with_opacity(spec.dim, |ctx| ctx.declare(Rect::new(content.x, content.y + (content.height - th) * 0.5, tw, th))
            .text(single_title, style, c.text, TextAlign::Center)
            .text_truncate(TextTruncate::Ellipsis)
            .max_lines(Some(1))
            .finish());
        return;
    }
    if spec.compact {
        ctx.with_opacity(spec.dim, |ctx| {
            let active_idx = spec.tabs.iter().position(|t| t.active).unwrap_or(0);
            let active = &spec.tabs[active_idx];
            let (st, _) = tab_state(ctx, active_idx, rect, None);
            let style = theme.tab_bar_style(CapyTabBar::Document, ctx.tone, st.with(Interaction::SELECTED, false));
            let fill = ctx.transition_fill(style.tab_fill, style.transition);
            ctx.declare(rect).radius(pill_r).fill(fill).focus_ring(style.focus_ring).finish();
            let label = if active.modified { format!("• {}", active.title) } else { active.title.to_owned() };
            let chev = m.icon.chevron;
            let chev_r = Rect::new(rect.max_x() - m.spacing.xl - chev, rect.y + (rect.height - chev) * 0.5, chev, chev);
            let tw = (chev_r.x - rect.x - m.spacing.xl - m.spacing.sm).max(12.0);
            let th = m.typography.body.line_height;
            ctx.declare(Rect::new(rect.x + m.spacing.xl, rect.y + (rect.height - th) * 0.5, tw, th))
                .text(label, m.typography.body, c.text, TextAlign::Center)
                .text_truncate(TextTruncate::Ellipsis)
                .max_lines(Some(1))
                .finish();
            ctx.declare(chev_r).icon(m.icons.dropdown_arrow, c.text, Some(chev)).finish();
        });
        return;
    }

    let count = spec.tabs.len();
    let mut resolved = Vec::with_capacity(count);
    for ((idx, tab), mut r) in spec.tabs.iter().enumerate().zip(document_tab_rects(rect, count, spec.gap)) {
        if let Some(drag) = spec.drag {
            r.x = if idx == drag.source_index { drag.dragged_x }
                else { r.x + drag.offsets.get(idx).copied().unwrap_or(0.0) };
        }
        let (st, close_st) = tab_state(ctx, idx, r, document_tab_close_rect(r));
        resolved.push((r, st.with(Interaction::SELECTED, tab.active), close_st));
    }

    let divider_h = (rect.height * TAB_DIVIDER_HEIGHT_RATIO).max(8.0);
    let divider_y = rect.y + (rect.height - divider_h) * 0.5;
    let drag_src = spec.drag.map(|d| d.source_index);
    let tab_is_idle = |idx: usize| {
        if drag_src == Some(idx) {
            return false;
        }
        let st = resolved[idx].1;
        let close_st = resolved[idx].2;
        !st.is_selected() && !st.is_hovered() && !st.is_pressed() && !close_st.is_hovered() && !close_st.is_pressed()
    };
    for idx in 0..count.saturating_sub(1) {
        if tab_is_idle(idx) && tab_is_idle(idx + 1) {
            let div_x = (resolved[idx].0.max_x() + resolved[idx + 1].0.x) * 0.5 - 0.5;
            ctx.with_opacity(spec.dim, |ctx| ctx.declare(Rect::new(div_x, divider_y, 1.0, divider_h))
                .fill(c.text.with_alpha(c.text.0[3] * TAB_DIVIDER_ALPHA))
                .finish());
        }
    }

    let paint_one = |ctx: &mut PaintCtx<'_, T, O>, idx: usize, draw_rect: Rect| {
        let tab = &spec.tabs[idx];
        let (_, state, close_state) = resolved[idx];
        let tab_style = theme.tab_bar_style(CapyTabBar::Document, ctx.tone, state);
        if tab_style.selected_contrast.is_some() {
            let radii = Radii::uniform(pill_r);
            ctx.declare(draw_rect)
                .radii(radii)
                .glass_or_contrast(c.document_tab_glass, tab_style.selected_contrast, GlassMode::CanvasBlur)
                .finish();
        }
        ctx.with_opacity(spec.dim, |ctx| {
            ctx.declare(draw_rect).radius(pill_r).fill(tab_style.tab_fill).focus_ring(tab_style.focus_ring).finish();
            let close_r = document_tab_close_rect(draw_rect);
            let select_right = close_r.map_or(draw_rect.max_x(), |cr| cr.x);
            let text_w = (select_right - draw_rect.x - 2.0 * m.header_tab_select_pad).max(16.0);
            let th = tab_style.text.line_height;
            let title = if tab.modified { format!("• {}", tab.title) } else { tab.title.to_owned() };
            ctx.declare(Rect::new(
                draw_rect.x + m.header_tab_select_pad,
                draw_rect.y + (draw_rect.height - th) * 0.5,
                text_w,
                th,
            ))
            .text(title, tab_style.text, tab_style.text_color, TextAlign::Center)
            .text_truncate(TextTruncate::Ellipsis)
            .max_lines(Some(1))
            .finish();

            if let Some(cr) = close_r {
                let close_fill_target = theme.state_tint(Color::TRANSPARENT, close_state, 0.10, 0.16);
                let close_style = theme.button_style(CapyButton::Header, ctx.tone, close_state);
                ctx.declare(cr).shape(close_style.shape).radius(cr.width * 0.5).fill(close_fill_target).focus_ring(close_style.focus_ring).finish();
                ctx.declare(cr)
                    .icon(m.icons.window_close, c.text, Some(TAB_CLOSE_ICON_SIZE))
                    .finish();
            }
        });
    };

    let paint_order = |ctx: &mut PaintCtx<'_, T, O>| {
        for (idx, (r, _, _)) in resolved.iter().enumerate() {
            if drag_src != Some(idx) { paint_one(ctx, idx, *r); }
        }
        if let Some(idx) = drag_src.filter(|&idx| idx < count) { paint_one(ctx, idx, resolved[idx].0); }
    };
    if spec.drag.is_some() { ctx.with_clip(rect, Radii::uniform(pill_r), paint_order); }
    else { paint_order(ctx); }
}

pub(crate) fn paint_header_divider<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, slot: Rect) -> Rect {
    let (m, c) = (&theme.metrics, &theme.palette);
    let x = (slot.x + slot.width * 0.5).floor();
    let line = Rect::new(x, slot.y + m.header_divider_inset, m.spacing.separator, (slot.height - 2.0 * m.header_divider_inset).max(m.spacing.separator));
    ctx.declare(line).fill(c.text.with_alpha(c.text.0[3] * m.header_divider_alpha)).finish();
    line
}

pub fn paint_header_clock<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    text: &str,
) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let pad = m.header_title_pad * 0.5;
    let th = m.typography.body.line_height;
    let tr = Rect::new(
        rect.x + pad,
        rect.y + (rect.height - th) * 0.5,
        (rect.width - pad * 2.0).max(8.0),
        th,
    );
    ctx.declare(tr)
        .text(text, m.typography.body, c.text, TextAlign::Center)
        .text_tabular_nums(true)
        .text_truncate(TextTruncate::Ellipsis)
        .max_lines(Some(1))
        .finish();
}

#[derive(Clone, Copy, Debug)]
pub struct BatteryGlyph {
    pub rect: Rect,
    pub battery: Battery,
    pub icon_size: f32,
}

impl BatteryGlyph {
    pub fn paint<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme) {
        let c = &theme.palette;
        let percent = self.battery.percent.min(100) as f32;
        let charging = self.battery.charging;
        let dpr = ctx.device_scale().max(0.1);
        let snap = |v: f32| (v * dpr).round() / dpr;
        let fit = (self.icon_size / 20.0)
            .min((self.rect.height - 4.0).max(8.0) / BATTERY_CONTENT[3])
            .min((self.rect.width - 4.0).max(16.0) / BATTERY_CONTENT[2])
            .max(0.5);
        let side = (BATTERY_FRAME * fit * dpr).round().max(1.0) / dpr;
        let s = side / BATTERY_FRAME;
        let fx = snap(self.rect.x + self.rect.width * 0.5 - (BATTERY_CONTENT[0] + BATTERY_CONTENT[2] * 0.5) * s);
        let fy = snap(self.rect.y + self.rect.height * 0.5 - (BATTERY_CONTENT[1] + BATTERY_CONTENT[3] * 0.5) * s);
        let frame = Rect::new(fx, fy, side, side);
        let icon = |ctx: &mut PaintCtx<'_, T, O>, name: &'static str, tint: Color| ctx.declare(frame).icon(name, tint, None).finish();
        let empty_low = self.battery.low && !charging && percent == 0.0;
        let ring = if empty_low { c.error } else { c.text.with_alpha(BATTERY_RING_ALPHA) };
        icon(ctx, if charging { "battery-ring-charging" } else { "battery-ring" }, ring);
        icon(ctx, "battery-cap", c.text.with_alpha(BATTERY_CAP_ALPHA));
        let fill = if charging { c.histogram_colors[1] } else if self.battery.low { c.error } else { c.text };
        let [lx, ly, lw, lh] = BATTERY_LEVEL.map(|v| v * s);
        let level_px = (lw * dpr * percent / 100.0).round();
        let level_px = if percent > 0.0 { level_px.max(1.0) } else { 0.0 };
        if level_px > 0.0 {
            let x = fx + lx;
            let w = snap(x + level_px / dpr) - x;
            let level = Rect::new(x, fy + ly, w, lh);
            ctx.with_clip(level, Radii::uniform((BATTERY_LEVEL_RADIUS * s).min(w * 0.5)), |ctx| {
                icon(ctx, if charging { "battery-level-charging" } else { "battery-level" }, fill)
            });
        }
        if charging {
            icon(ctx, "battery-bolt", c.text);
        }
    }
}

pub fn paint_battery_glyph<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    battery: Battery,
    icon_size: f32,
) {
    BatteryGlyph { rect, battery, icon_size }.paint(ctx, theme);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PhoneFooterTarget {
    Command(CommandId),
    Segment { group: &'static str, index: usize },
    Menu(CanvasBarMenuId),
}

#[derive(Clone, Copy, Debug)]
pub enum CanvasBarTarget<'a> {
    Command(CommandId),
    Segment { group: &'static str, index: usize, last: bool, choice: &'a layer_ui::ToolSetItem },
    Menu(CanvasBarMenuId),
}

impl CanvasBarTarget<'_> {
    pub fn footer_target(self) -> PhoneFooterTarget {
        match self {
            Self::Command(command) => PhoneFooterTarget::Command(command),
            Self::Segment { group, index, .. } => PhoneFooterTarget::Segment { group, index },
            Self::Menu(menu) => PhoneFooterTarget::Menu(menu),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct CanvasBarControlSpec<'a> {
    pub target: CanvasBarTarget<'a>,
    pub name: &'a str,
    pub disabled_reason: Option<&'a str>,
    pub checked: Option<bool>,
    pub enabled: bool,
    label: &'a str,
    icon: Option<&'static str>,
    icon_only: bool,
    separated: bool,
    accent: bool,
}

impl<'a> CanvasBarControlSpec<'a> {
    fn more(label: &'a str) -> Self {
        Self {
            target: CanvasBarTarget::Menu(CanvasBarMenuId::More), label, name: label,
            disabled_reason: None, checked: None, enabled: true, icon: Some("layer-more-symbolic"), icon_only: true,
            separated: false, accent: false,
        }
    }

    fn visit(item: &'a CanvasBarItem, mut push: impl FnMut(Self)) {
        if let Some(menu) = item.dropdown() {
            push(Self {
                target: CanvasBarTarget::Menu(menu.menu), label: menu.caption, name: menu.label, checked: None,
                disabled_reason: (!menu.enabled && menu.tooltip != menu.label).then_some(menu.tooltip),
                icon: menu.icon, icon_only: item.icon_only, enabled: menu.enabled, separated: item.separated, accent: item.accent,
            });
            return;
        }
        match &item.option {
            ToolOption::Action { state, checkable, .. } => {
                let icon = item.icon.or(state.icon);
                let fallback = item.label.is_empty() && icon.is_none();
                push(Self {
                    target: CanvasBarTarget::Command(state.id), name: &state.label,
                    label: if fallback { &state.label } else { &item.label },
                    disabled_reason: state.disabled_reason.as_deref(), icon, icon_only: item.icon_only && !fallback, checked: checkable.then_some(state.selected),
                    enabled: state.enabled, separated: item.separated, accent: item.accent,
                });
            }
            ToolOption::Choice { id, items, segmented: true, .. } => {
                for (index, choice) in items.iter().enumerate() {
                    let icon = (!choice.icon.is_empty()).then_some(choice.icon);
                    push(Self {
                        target: CanvasBarTarget::Segment { group: id, index, last: index + 1 == items.len(), choice },
                        disabled_reason: choice.disabled_reason.as_deref(), name: &choice.label, label: &choice.label, checked: Some(choice.selected),
                        icon, icon_only: item.icon_only && icon.is_some(),
                        enabled: choice.enabled, separated: index == 0 && item.separated, accent: item.accent && items.len() == 1,
                    });
                }
            }
            _ => {}
        }
    }

    fn text_padding(&self) -> f32 {
        if matches!(self.target, CanvasBarTarget::Segment { .. }) && !self.accent { 8.0 } else { CANVAS_BAR_TEXT_PAD_X }
    }

    fn measured_width(&self, theme: &CapyTheme) -> f32 {
        if self.icon_only { return CANVAS_BAR_HEIGHT; }
        let m = &theme.metrics;
        let text_w = measure_text_style(self.label, m.typography.label, None, Some(1))[0];
        let icon_w = if self.icon.is_some() { m.icon.md + m.spacing.md } else { 0.0 };
        let menu_w = if matches!(self.target, CanvasBarTarget::Menu(_)) { m.icon.chevron + m.spacing.sm } else { 0.0 };
        (text_w + icon_w + menu_w + self.text_padding() * 2.0).max(CANVAS_BAR_HEIGHT).ceil()
    }

    fn outer(&self) -> (f32, f32) {
        let (leading, trailing) = match self.target {
            CanvasBarTarget::Segment { index, last, .. } => (index == 0, last),
            _ => (!self.icon_only, !self.icon_only),
        };
        let clear = |show| if show { CANVAS_BAR_CLEARANCE } else { 0.0 };
        (clear(leading), clear(trailing))
    }

    fn space_before(&self, first: bool) -> f32 {
        let group_gap = if first || matches!(self.target, CanvasBarTarget::Segment { index: 1.., .. }) { 0.0 } else { CANVAS_BAR_GAP };
        group_gap + if self.separated { layer_ui::TOOLBAR_DIVIDER_SIZE + CANVAS_BAR_GAP } else { 0.0 }
    }

    pub fn label(&self) -> &'a str { self.label }
    pub fn icon(&self) -> Option<&'static str> { self.icon }
    pub fn icon_only(&self) -> bool { self.icon_only }
    pub fn accent(&self) -> bool { self.accent }

    pub fn bar_button_draw(&self, transition_key: u64) -> CanvasBarButtonDraw<'a> {
        CanvasBarButtonDraw {
            label: self.label,
            icon: self.icon,
            icon_only: self.icon_only,
            accent: self.accent,
            selected: self.checked == Some(true),
            enabled: self.enabled,
            has_menu: matches!(self.target, CanvasBarTarget::Menu(_)),
            menu_marker: false,
            text_padding: self.text_padding(),
            transition_key,
        }
    }

    pub fn width(&self, theme: &CapyTheme, first: bool) -> f32 {
        let (left, right) = self.outer();
        self.space_before(first) + left + self.measured_width(theme) + right
    }
}

pub fn canvas_bar_completion_controls(bar: &CanvasBarView) -> Vec<CanvasBarControlSpec<'_>> {
    let mut controls = Vec::with_capacity(bar.completion.len());
    for item in &bar.completion {
        CanvasBarControlSpec::visit(item, |control| controls.push(control));
    }
    controls
}

pub fn canvas_bar_has_footer_controls(bar: &CanvasBarView) -> bool {
    if !canvas_bar_completion_controls(bar).is_empty() {
        return true;
    }
    let mut found = false;
    for item in &bar.items {
        CanvasBarControlSpec::visit(item, |_| found = true);
        if found {
            return true;
        }
    }
    false
}

pub fn canvas_bar_fitted_footer_controls<'a>(
    bar: &'a CanvasBarView,
    theme: &CapyTheme,
    avail_width: f32,
) -> (Vec<CanvasBarControlSpec<'a>>, Vec<CanvasBarControlSpec<'a>>) {
    let completion = canvas_bar_completion_controls(bar);
    let gap = theme.metrics.spacing.sm;
    let btn_h = theme.metrics.control_height;
    let completion_w = completion.iter().enumerate().fold(0.0_f32, |acc, (i, c)| {
        acc + if i > 0 { gap } else { 0.0 } + c.width(theme, true).max(btn_h)
    });
    let mut remaining = (avail_width - completion_w - if completion.is_empty() { 0.0 } else { gap }).max(0.0);
    let mut leading = Vec::new();
    for item in &bar.items {
        let mut group = Vec::new();
        CanvasBarControlSpec::visit(item, |control| group.push(control));
        if group.is_empty() {
            continue;
        }
        let group_w = group.iter().enumerate().fold(0.0_f32, |acc, (i, c)| {
            acc + if i > 0 { CANVAS_BAR_GAP } else { 0.0 } + c.width(theme, i == 0).max(btn_h)
        });
        let needed = group_w + if leading.is_empty() { 0.0 } else { gap };
        if needed <= remaining + 0.5 {
            remaining = (remaining - needed).max(0.0);
            leading.extend(group);
        }
    }
    (leading, completion)
}

pub fn canvas_bar_controls<'a>(bar: &'a CanvasBarView, shown: usize, more: Option<&'a str>) -> Vec<CanvasBarControlSpec<'a>> {
    let mut controls = Vec::with_capacity(shown + bar.completion.len() + usize::from(more.is_some()));
    for item in bar.items.iter().take(shown) { CanvasBarControlSpec::visit(item, |control| controls.push(control)); }
    controls.extend(more.map(CanvasBarControlSpec::more));
    for item in &bar.completion { CanvasBarControlSpec::visit(item, |control| controls.push(control)); }
    controls
}

fn canvas_bar_caption_width(theme: &CapyTheme, caption: Option<&str>) -> f32 {
    caption.filter(|s| !s.is_empty()).map_or(0.0, |text|
        measure_text_style(text, theme.metrics.typography.label, None, Some(1))[0].ceil()
        + CANVAS_BAR_CAPTION_LEADING + CANVAS_BAR_CAPTION_TRAILING)
}

pub fn fitted_canvas_bar_caption<'a>(theme: &CapyTheme, caption: &'a str, width: f32) -> std::borrow::Cow<'a, str> {
    let fits = |text: &str| canvas_bar_caption_width(theme, Some(text)) <= width;
    if fits(caption) { return caption.into(); }
    caption.char_indices().skip(1).map(|(end, _)| format!("{}…", caption[..end].trim_end())).take_while(|text| fits(text)).last().unwrap_or_default().into()
}

pub fn canvas_bar_tile_rect(slot: Rect, index: usize) -> Rect {
    let side = slot.height;
    Rect::new(slot.x + index as f32 * (side + CANVAS_BAR_GAP), slot.y, side, side)
}

pub(super) struct OptionWidthSpec<'a> {
    pub option: &'a ToolOption,
    pub face: Option<layer_ui::CanvasBarFace>,
    pub icon: Option<&'static str>,
    pub icon_only: bool,
    pub label: &'a str,
    pub has_setting: bool,
    pub has_menu: bool,
    pub lone_slider: bool,
    pub toolbar: bool,
    pub tile_size: f32,
    pub lane_height: f32,
}

pub(super) fn measure_option_width(spec: &OptionWidthSpec<'_>, theme: &CapyTheme, loc: &Localizer) -> f32 {
    let m = &theme.metrics;
    let clearance = ((spec.lane_height - m.control_height) * 0.5).max(CANVAS_BAR_CLEARANCE);
    let extra_clearance = (clearance - CANVAS_BAR_CLEARANCE).max(0.0) * 2.0;
    let text_w = |text: &str| measure_text_style(text, m.typography.label, None, Some(1))[0].ceil();
    let choice_text_w = |text: &str| {
        let w = text_w(text);
        if spec.toolbar { w.min((text_w("0") * 16.0).ceil()) } else { w }
    };
    let num_w = |text: &str| with_shared_measurer(|cached| {
        let style = TextStyle::new(m.typography.label.size)
            .with_weight(m.typography.label.weight)
            .with_tabular_nums(true);
        cached.measure(TextMeasureRequest::new(text, style).with_max_lines(Some(1))).width.ceil()
    });
    let face = spec.face;
    let slider_w = |numeric: &layer_ui::NumericControl, label: &str| {
        let val_w = numeric.width_samples(true).iter().map(|s| num_w(s)).fold(num_w("888"), f32::max);
        let base = match face {
            Some(layer_ui::CanvasBarFace::ColorTrack(_)) => return (116.0 + val_w + 18.0).max(148.0).ceil(),
            Some(layer_ui::CanvasBarFace::ScalarGlyph) => (m.icon.md + m.spacing.md + val_w + CANVAS_BAR_TEXT_PAD_X * 2.0 + CANVAS_BAR_CLEARANCE * 2.0).max(96.0) + extra_clearance,
            _ => (text_w(label) + m.spacing.md + val_w + CANVAS_BAR_TEXT_PAD_X * 2.0 + CANVAS_BAR_CLEARANCE * 2.0).max(118.0) + extra_clearance,
        };
        if spec.lone_slider { base.max(240.0 + extra_clearance).ceil() } else { base.ceil() }
    };
    let tiles_w = |count: usize| {
        let count = count.max(1);
        count as f32 * spec.tile_size + count.saturating_sub(1) as f32 * CANVAS_BAR_GAP
    };
    let dropdown_w = |widest: f32| {
        ((widest + m.icon.chevron + m.spacing.sm + CANVAS_BAR_TEXT_PAD_X * 2.0 + CANVAS_BAR_CLEARANCE * 2.0).max(CANVAS_BAR_HEIGHT) + extra_clearance).ceil()
    };
    match spec.option {
        ToolOption::Numeric(field) => match face {
            Some(layer_ui::CanvasBarFace::Count) => {
                let val_w = field.numeric.width_samples(true).iter().map(|s| num_w(s)).fold(num_w("888"), f32::max);
                let count_w = [1.0, 5.0, field.numeric.max as f32]
                    .into_iter()
                    .filter_map(|v| layer_ui::format_bar_count(field.id, v, loc))
                    .map(|s| num_w(&s))
                    .fold(val_w, f32::max);
                (spec.tile_size * 2.0 + CANVAS_BAR_GAP * 2.0 + (count_w + CANVAS_BAR_TEXT_PAD_X * 2.0).max(32.0)).ceil()
            }
            _ => slider_w(&field.numeric, &field.label),
        },
        ToolOption::Range { bounds: [lo, hi], .. } => {
            let end_w = |field: &layer_ui::ToolSetting| {
                field.numeric.width_samples(false).iter().map(|s| num_w(s)).fold(0.0_f32, f32::max)
            };
            let range_w = end_w(lo) + num_w(" – ") + end_w(hi);
            let base = (range_w + m.spacing.md * 4.0 + CANVAS_BAR_TEXT_PAD_X * 2.0 + CANVAS_BAR_CLEARANCE * 2.0).max(132.0) + extra_clearance;
            if spec.lone_slider { base.max(240.0 + extra_clearance).ceil() } else { base.ceil() }
        }
        ToolOption::Gradient(_) => (150.0 + clearance * 2.0).ceil(),
        ToolOption::Checklist { label, items, .. } => {
            if face == Some(layer_ui::CanvasBarFace::Toggle) && items.len() == 1 {
                if spec.icon_only && spec.icon.is_some() { return spec.tile_size; }
                let caption = if spec.label.is_empty() { items[0].label.as_ref() } else { spec.label };
                if !spec.icon_only && text_w(caption) + m.spacing.sm * 2.0 <= spec.tile_size {
                    return spec.tile_size;
                }
                return ((text_w(caption) + CANVAS_BAR_TEXT_PAD_X * 2.0 + CANVAS_BAR_CLEARANCE * 2.0).max(CANVAS_BAR_HEIGHT) + extra_clearance).ceil();
            }
            let icon_w = if spec.icon.is_some() { m.icon.md + m.spacing.md } else { 0.0 };
            dropdown_w(text_w(label) + icon_w)
        }
        ToolOption::Choice { label, segmented, items, .. } => {
            if face == Some(layer_ui::CanvasBarFace::Caption) {
                return ((text_w(label) + CANVAS_BAR_TEXT_PAD_X * 2.0 + CANVAS_BAR_CLEARANCE * 2.0).max(CANVAS_BAR_HEIGHT) + extra_clearance).ceil();
            }
            if face == Some(layer_ui::CanvasBarFace::ColorDots) {
                return tiles_w(items.len());
            }
            if face == Some(layer_ui::CanvasBarFace::ToneStrip) {
                let count = items.len().max(1);
                return (count as f32 * m.control_height + count.saturating_sub(1) as f32 * TONE_SWATCH_GAP + CANVAS_BAR_CLEARANCE * 2.0).ceil();
            }
            let icon = spec.icon.or_else(|| items.first().and_then(|c| (!c.icon.is_empty()).then_some(c.icon)));
            let is_mode_tiles = match face {
                Some(f) => f == layer_ui::CanvasBarFace::ChoiceMode,
                None => *segmented,
            };
            if spec.icon_only && icon.is_some() {
                tiles_w(if is_mode_tiles { items.len() } else { 1 })
            } else if !is_mode_tiles && spec.has_setting {
                let draws_icon = spec.toolbar || *segmented || face != Some(layer_ui::CanvasBarFace::ChoiceWord);
                let icon_w = if draws_icon && icon.is_some() { m.icon.md + m.spacing.md } else { 0.0 };
                dropdown_w(items.iter().map(|c| choice_text_w(&c.label)).fold(choice_text_w(spec.label), f32::max) + icon_w)
            } else {
                let caption = if spec.label.is_empty() { items.first().map_or("", |c| c.label.as_ref()) } else { spec.label };
                let icon_w = if icon.is_some() { m.icon.md + m.spacing.md } else { 0.0 };
                ((choice_text_w(caption) + icon_w + CANVAS_BAR_TEXT_PAD_X * 2.0 + CANVAS_BAR_CLEARANCE * 2.0).max(CANVAS_BAR_HEIGHT) + extra_clearance).ceil()
            }
        }
        ToolOption::Property { control, .. } => match &control.kind {
            layer_ui::PropertyKind::Number { numeric } => {
                slider_w(numeric, if spec.label.is_empty() { control.label.as_str() } else { spec.label })
            }
            layer_ui::PropertyKind::Choice { options } => dropdown_w(options.iter().map(|c| text_w(c)).fold(0.0_f32, f32::max)),
            layer_ui::PropertyKind::Toggle | layer_ui::PropertyKind::Color { .. } => spec.tile_size,
            layer_ui::PropertyKind::Gradient => (150.0 + clearance * 2.0).ceil(),
            layer_ui::PropertyKind::Curve => 240.0,
            layer_ui::PropertyKind::Action { .. } => (text_w(&control.label) + CANVAS_BAR_TEXT_PAD_X * 2.0 + CANVAS_BAR_CLEARANCE * 2.0).ceil(),
        },
        ToolOption::Levels { .. } => 300.0,
        ToolOption::Button { item, .. } => {
            let icon = spec.icon.or_else(|| (!item.icon.is_empty()).then_some(item.icon));
            if spec.icon_only && icon.is_some() {
                spec.tile_size
            } else {
                let caption = if spec.label.is_empty() { item.label.as_ref() } else { spec.label };
                let icon_w = if icon.is_some() { m.icon.md + m.spacing.md } else { 0.0 };
                ((text_w(caption) + icon_w + CANVAS_BAR_TEXT_PAD_X * 2.0 + CANVAS_BAR_CLEARANCE * 2.0).max(CANVAS_BAR_HEIGHT) + extra_clearance).ceil()
            }
        }
        ToolOption::Action { state, checkable, .. } => {
            let text_toggle = !spec.icon_only && face == Some(layer_ui::CanvasBarFace::Toggle) && !spec.label.is_empty();
            let icon = (!text_toggle).then(|| spec.icon.or(state.icon)).flatten();
            if spec.icon_only && icon.is_some() {
                if spec.has_menu { spec.tile_size + SPLIT_MENU_ARROW_WIDTH } else { spec.tile_size }
            } else {
                let caption = if spec.label.is_empty() { state.label.as_ref() } else { spec.label };
                if text_toggle && text_w(caption) + m.spacing.sm * 2.0 <= spec.tile_size {
                    return spec.tile_size;
                }
                let icon_w = if icon.is_some() { m.icon.md + m.spacing.md } else if *checkable && spec.toolbar { m.control_height } else { 0.0 };
                ((text_w(caption) + icon_w + CANVAS_BAR_TEXT_PAD_X * 2.0 + CANVAS_BAR_CLEARANCE * 2.0).max(CANVAS_BAR_HEIGHT) + extra_clearance).ceil()
            }
        }
    }
}

pub fn settings_item_width(item: &CanvasBarItem, theme: &CapyTheme, loc: &Localizer, lone_slider: bool) -> f32 {
    measure_option_width(&OptionWidthSpec {
        option: &item.option,
        face: item.setting.as_ref().map(|s| s.face),
        icon: item.icon,
        icon_only: item.icon_only,
        label: item.label.as_ref(),
        has_setting: item.setting.is_some(),
        has_menu: item.menu.is_some(),
        lone_slider,
        toolbar: false,
        tile_size: CANVAS_BAR_HEIGHT,
        lane_height: CANVAS_BAR_HEIGHT,
    }, theme, loc)
}

pub fn canvas_bar_measure(bar: &CanvasBarView, theme: &CapyTheme, loc: &Localizer) -> layer_ui::CanvasBarMeasure {
    let settings = bar.context.kind.is_settings();
    let visible: Vec<_> = bar.items.iter().filter(|i| {
        !matches!(i.setting_id(), Some("filter-scope" | layer_ui::BRUSH_GUIDES_SETTING_ID)) && !i.is_caption()
    }).collect();
    let lone_slider = settings
        && visible.len() == 1
        && matches!(visible[0].setting.as_ref().map(|s| s.face), Some(layer_ui::CanvasBarFace::ScalarGlyph | layer_ui::CanvasBarFace::ScalarName));
    let group = |items: &[CanvasBarItem], lone: bool| items.iter().map(|item| {
        if settings { settings_item_width(item, theme, loc, lone) } else {
            let mut width = 0.0;
            CanvasBarControlSpec::visit(item, |control| width += control.width(theme, width == 0.0));
            width
        }
    }).collect();
    layer_ui::CanvasBarMeasure {
        context: bar.context, label: canvas_bar_caption_width(theme, bar.label.as_deref()), items: group(&bar.items, lone_slider),
        completion: group(&bar.completion, false),
        more: if bar.context.kind == layer_ui::CanvasBarKind::Picker || settings && bar.key.is_none() { 0.0 } else { CANVAS_BAR_HEIGHT },
        height: CANVAS_BAR_HEIGHT, gap: CANVAS_BAR_GAP, padding: 0.0,
    }
}

pub fn measure_canvas_action_bar(theme: &CapyTheme, caption: Option<&str>, items: &[CanvasBarControlSpec<'_>]) -> [f32; 2] {
    let width = items.iter().fold(canvas_bar_caption_width(theme, caption), |width, control| width + control.width(theme, width == 0.0));
    [width.ceil(), CANVAS_BAR_HEIGHT]
}

pub fn canvas_bar_editor_opener(bar: Option<Rect>, viewport: [f32; 2]) -> Rect {
    bar.map_or_else(
        || Rect::new(
            (viewport[0] * 0.5 - CANVAS_BAR_HEIGHT * 0.5).max(0.0),
            (viewport[1] - CANVAS_BAR_HEIGHT - 12.0).max(0.0),
            CANVAS_BAR_HEIGHT,
            CANVAS_BAR_HEIGHT,
        ),
        |r| Rect::new((r.max_x() - r.height).max(r.x), r.y, r.height.min(r.width), r.height),
    )
}

pub fn canvas_bar_surface_radius(rect: Rect) -> f32 {
    rect.height.min(CANVAS_BAR_HEIGHT) * 0.5
}

pub fn paint_canvas_bar_surface_with_radius<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, radius: f32) {
    header_pill(ctx, theme, CapySurface::HeaderWorkspaces, rect, Radii::uniform(radius));
    ctx.record_damage(rect);
}

pub fn paint_canvas_bar_surface<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect) {
    paint_canvas_bar_surface_with_radius(ctx, theme, rect, canvas_bar_surface_radius(rect));
}

pub fn brush_loading_bar_size(label: &str, theme: &CapyTheme, with_progress: bool) -> [f32; 2] {
    let text_w = ctk::with_shared_measurer(|measurer| {
        measurer.measure(ctk_scene::TextMeasureRequest::new(label, theme.metrics.typography.label.into())).width
    });
    let pad_x = (CANVAS_BAR_HEIGHT * 0.5).max(CANVAS_BAR_TEXT_PAD_X);
    let min_w = if with_progress { 148.0 } else { CANVAS_BAR_HEIGHT };
    [(text_w + pad_x * 2.0).max(min_w).ceil(), CANVAS_BAR_HEIGHT]
}

pub fn paint_brush_loading_content<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    label: &str,
    progress: Option<f32>,
) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let style = m.typography.label;
    let pad_x = (rect.height * 0.5).min(rect.width * 0.25);
    let inner_w = (rect.width - pad_x * 2.0).max(0.0);
    if let Some(progress) = progress {
        let track_h = 2.0;
        let track_y = rect.max_y() - 5.0;
        let track = Rect::new(rect.x + pad_x, track_y, inner_w, track_h);
        let radii = Radii::uniform(track_h * 0.5);
        ctx.declare(track).radii(radii).fill(c.text.with_alpha(0.16)).finish();
        let fill_w = track.width * progress.clamp(0.0, 1.0);
        if fill_w > 0.0 {
            ctx.declare(Rect::new(track.x, track.y, fill_w, track.height))
                .radii(radii)
                .fill(c.accent)
                .finish();
        }
        let text_r = Rect::new(
            rect.x + pad_x,
            rect.y + ((track_y - rect.y - style.line_height) * 0.5).max(0.0),
            inner_w,
            style.line_height,
        );
        ctx.declare(text_r).text(label, style, c.text, TextAlign::Center).max_lines(Some(1)).finish();
    } else {
        let text_r = Rect::new(
            rect.x + pad_x,
            rect.y + ((rect.height - style.line_height) * 0.5).max(0.0),
            inner_w,
            style.line_height,
        );
        ctx.declare(text_r).text(label, style, c.text, TextAlign::Center).max_lines(Some(1)).finish();
    }
}

pub fn canvas_bar_control_rect(slot: Rect, theme: &CapyTheme) -> Rect {
    let h = theme.metrics.control_height.min(slot.height);
    let pad = ((slot.height - h) * 0.5).max(0.0);
    Rect::new(slot.x + pad, slot.y + pad, (slot.width - pad * 2.0).max(0.0), h)
}

pub fn canvas_bar_button_rect(slot: Rect, theme: &CapyTheme, icon_only: bool) -> Rect {
    if icon_only { slot } else { canvas_bar_control_rect(slot, theme) }
}

pub fn canvas_bar_button_radii(rect: Rect, theme: &CapyTheme, icon_only: bool) -> Radii {
    if icon_only { Radii::capsule(rect) } else { Radii::uniform(theme.metrics.radius.control.min(rect.height * 0.5)) }
}

pub fn canvas_bar_count_rects(slot: Rect, theme: &CapyTheme) -> (Rect, Rect, Rect) {
    let (side, h) = (slot.height, theme.metrics.control_height.min(slot.height));
    let dec = Rect::new(slot.x, slot.y, side, side);
    let inc = Rect::new(slot.max_x() - side, slot.y, side, side);
    let readout = Rect::new(dec.max_x() + CANVAS_BAR_GAP, slot.y + (slot.height - h) * 0.5, (inc.x - dec.max_x() - CANVAS_BAR_GAP * 2.0).max(0.0), h);
    (dec, readout, inc)
}

pub const TONE_SWATCH_GAP: f32 = 2.0;

pub fn canvas_bar_tone_rects(slot: Rect, count: usize, theme: &CapyTheme) -> Vec<Rect> {
    let bar = canvas_bar_control_rect(slot, theme);
    let count = count.max(1);
    let total_gap = TONE_SWATCH_GAP * (count - 1) as f32;
    let side = ((bar.width - total_gap) / count as f32).min(bar.height).max(1.0);
    let used = side * count as f32 + total_gap;
    let start_x = bar.x + ((bar.width - used) * 0.5).max(0.0);
    let y = bar.y + (bar.height - side) * 0.5;
    (0..count)
        .map(|i| Rect::new(start_x + i as f32 * (side + TONE_SWATCH_GAP), y, side, side))
        .collect()
}

pub fn paint_canvas_bar_tone_swatch<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    icon: &'static str,
    state: Interaction,
) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let (fill, glyph) = c.tonal_swatch(icon);
    let radii = Radii::uniform(m.radius.control.min(rect.height * 0.35));
    let border = if state.is_selected() {
        Border::new(c.accent, m.border.emphasis)
    } else if state.is_focus_visible() {
        Border::new(c.accent, m.border.selected)
    } else if state.is_hovered() || state.is_pressed() {
        Border::new(c.text.with_alpha(0.45), m.border.standard)
    } else {
        Border::new(c.text.with_alpha(0.18), m.border.standard)
    };
    ctx.declare(rect).radii(radii).fill(fill).border(border).finish();
    if let Some(ink) = glyph {
        let sz = m.icon.sm.min((rect.width - 6.0).max(8.0));
        let icon_r = Rect::new(
            rect.x + ((rect.width - sz) * 0.5).round(),
            rect.y + ((rect.height - sz) * 0.5).round(),
            sz,
            sz,
        );
        ctx.declare(icon_r).icon(icon, ink, Some(sz)).finish();
    }
}

pub fn canvas_bar_color_track_rects(slot: Rect, theme: &CapyTheme, numeric: &layer_ui::NumericControl) -> (Rect, Rect) {
    let bar = canvas_bar_control_rect(slot, theme);
    let m = &theme.metrics;
    let readout_w = with_shared_measurer(|cached| {
        let style = TextStyle::new(m.typography.label.size).with_weight(m.typography.label.weight).with_tabular_nums(true);
        numeric.width_samples(true).iter()
            .map(|s| cached.measure(TextMeasureRequest::new(s, style).with_max_lines(Some(1))).width.ceil())
            .fold(28.0_f32, f32::max)
    }).min((bar.width * 0.40).max(24.0));
    let pad_x = 6.0;
    let readout_r = Rect::new((bar.max_x() - pad_x - readout_w).max(bar.x), bar.y, readout_w.min(bar.width), bar.height);
    let track_r = Rect::new(bar.x + pad_x, bar.y, (readout_r.x - bar.x - pad_x - 6.0).max(12.0), bar.height);
    (track_r, readout_r)
}

pub fn color_track_thumb_diameter(strip_hit: Rect) -> f32 {
    14.0_f32.min(strip_hit.height - 2.0).max(8.0)
}

pub fn color_track_travel_rect(strip_hit: Rect) -> Rect {
    let thumb_d = color_track_thumb_diameter(strip_hit);
    Rect::new(strip_hit.x + thumb_d * 0.5, strip_hit.y, (strip_hit.width - thumb_d).max(1.0), strip_hit.height)
}

pub struct ColorTrackDraw<'a> {
    pub strip_hit: Rect,
    pub travel: Rect,
    pub readout_rect: Rect,
    pub kind: ColorTrackKind,
    pub zero: Option<f32>,
    pub thumb: ctk_scene::TransformId,
    pub readout: &'a str,
    pub state: Interaction,
}

pub fn paint_canvas_bar_color_track<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    draw: ColorTrackDraw<'_>,
) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let strip_h = 10.0_f32.min(draw.strip_hit.height);
    let strip_r = Rect::new(
        draw.strip_hit.x,
        draw.strip_hit.y + (draw.strip_hit.height - strip_h) * 0.5,
        draw.strip_hit.width,
        strip_h,
    );
    let alpha = if draw.state.is_disabled() { DISABLED_BAR_ALPHA } else { 1.0 };
    let stops: Vec<_> = crate::theme::color_track_stops(draw.kind)
        .iter()
        .map(|&(p, col)| GradientStop::new(p, col.with_alpha(alpha).0))
        .collect();
    ctx.declare(strip_r)
        .radii(Radii::uniform(strip_h * 0.5))
        .fill_style(FillStyle::linear([0.0, 0.5], [1.0, 0.5], GradientStops::from_slice(&stops)))
        .border(Border::new(c.text.with_alpha(0.22 * alpha), 1.0))
        .finish();
    if let Some(zero) = draw.zero {
        let zx = (draw.travel.x + draw.travel.width * zero.clamp(0.0, 1.0)).round();
        ctx.declare(Rect::new(zx, strip_r.y - 2.0, 1.0, strip_h + 4.0))
            .fill(c.text.with_alpha(0.45 * alpha))
            .finish();
    }
    let thumb_d = color_track_thumb_diameter(draw.strip_hit);
    let thumb_r = Rect::new(
        draw.travel.x - thumb_d * 0.5,
        draw.travel.y + (draw.travel.height - thumb_d) * 0.5,
        thumb_d,
        thumb_d,
    );
    let border_col = if draw.state.is_pressed() || draw.state.is_focus_visible() {
        c.accent
    } else {
        c.text.with_alpha(0.55)
    };
    ctx.with_transform(draw.thumb, |ctx| {
        ctx.declare(thumb_r)
            .circle()
            .fill(Color::WHITE.with_alpha(alpha))
            .border(Border::new(border_col.with_alpha(alpha), if draw.state.is_pressed() { 2.0 } else { 1.5 }))
            .finish();
    });
    if !draw.readout.is_empty() {
        let th = m.typography.label.line_height;
        let tr = Rect::new(
            draw.readout_rect.x,
            draw.readout_rect.y + (draw.readout_rect.height - th) * 0.5,
            draw.readout_rect.width,
            th,
        );
        ctx.declare(tr)
            .text(draw.readout, m.typography.label, c.text.with_alpha(0.85 * alpha), TextAlign::End)
            .text_tabular_nums(true)
            .max_lines(Some(1))
            .finish();
    }
}

pub fn paint_canvas_bar_track_pill<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    bar_rect: Rect,
    anchor: Rect,
    viewport: Rect,
    label: &str,
    readout: &str,
) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let text = format!("{label}  {readout}");
    let tw = ctx.measure_styled_text(TextMeasureRequest::new(&text, TextStyle::from(m.typography.label).with_tabular_nums(true))).width.ceil();
    let pad_x = 10.0;
    let h = 24.0;
    let w = (tw + pad_x * 2.0).min((viewport.width - 16.0).max(40.0));
    let x = (anchor.x + (anchor.width - w) * 0.5).clamp(viewport.x + 8.0, (viewport.max_x() - 8.0 - w).max(viewport.x + 8.0));
    let y = (bar_rect.y - h - 6.0).max(viewport.y + 8.0);
    let rect = Rect::new(x, y, w, h);
    let style = theme.surface_style(CapySurface::Overlay, ctx.tone);
    ctx.glass_surface(rect, Radii::uniform(h * 0.5), ShapeKind::Squircle, style, GlassMode::CanvasBlur);
    let th = m.typography.label.line_height;
    ctx.declare(Rect::new(rect.x + pad_x, rect.y + (h - th) * 0.5, (w - pad_x * 2.0).max(4.0), th))
        .text(text.as_str(), m.typography.label, c.text, TextAlign::Center)
        .text_tabular_nums(true)
        .text_truncate(TextTruncate::Ellipsis)
        .max_lines(Some(1))
        .finish();
}

pub fn paint_canvas_bar_color_dot<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    role: layer_ui::ColorDotRole,
    state: Interaction,
    menu_marker: bool,
) {
    let c = &theme.palette;
    let fill = bar_button_fill(theme, false, state.is_selected(), state);
    ctx.declare(rect).radii(Radii::capsule(rect)).fill(fill).finish();
    let alpha = if state.is_disabled() { DISABLED_BAR_ALPHA } else { 1.0 };
    let d = 16.0_f32.min(rect.width.min(rect.height) - 10.0).max(8.0);
    let dot_r = Rect::new(rect.x + (rect.width - d) * 0.5, rect.y + (rect.height - d) * 0.5, d, d);
    match role {
        layer_ui::ColorDotRole::Spectrum => {
            let colors = crate::theme::COLOR_DOT_SPECTRUM;
            let step = std::f32::consts::TAU / colors.len() as f32;
            let center = [dot_r.x + d * 0.5, dot_r.y + d * 0.5];
            for (i, color) in colors.into_iter().enumerate() {
                ctx.ring_arc(RingArcSpec {
                    center,
                    radius: d * 0.5,
                    thickness: 3.5,
                    start_angle: i as f32 * step - std::f32::consts::FRAC_PI_2,
                    sweep_angle: step + 0.04,
                    round_caps: false,
                    align: StrokeAlign::Inside,
                    color: color.with_alpha(alpha),
                });
            }
        }
        layer_ui::ColorDotRole::Tone => {
            let [light, dark] = crate::theme::TONE_DOT_SPLIT;
            let stops = GradientStops::from_slice(&[
                GradientStop::new(0.49, light.with_alpha(alpha).0),
                GradientStop::new(0.51, dark.with_alpha(alpha).0),
            ]);
            ctx.declare(dot_r)
                .circle()
                .fill_style(FillStyle::linear([0.0, 0.0], [1.0, 1.0], stops))
                .border(Border::new(c.text.with_alpha(0.32 * alpha), 1.0))
                .finish();
        }
        solid => {
            ctx.declare(dot_r)
                .circle()
                .fill(crate::theme::color_dot_color(solid).with_alpha(alpha))
                .border(Border::new(c.text.with_alpha(0.28 * alpha), 1.0))
                .finish();
        }
    }
    if state.is_selected() {
        let ring = Rect::new(dot_r.x - 2.5, dot_r.y - 2.5, dot_r.width + 5.0, dot_r.height + 5.0);
        ctx.declare(ring).circle().border(Border::new(c.accent, 1.5)).finish();
    }
    if menu_marker {
        paint_tool_group_marker(ctx, theme, rect, c.text.with_alpha(alpha));
    }
}

pub fn paint_canvas_bar_color_swatch<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    color: Option<layer_core::color::RgbColor>,
    display: super::charts::ColorDisplay,
    state: Interaction,
) {
    let c = &theme.palette;
    let fill = bar_button_fill(theme, false, false, state);
    ctx.declare(rect).radii(Radii::capsule(rect)).fill(fill).finish();
    let d = 20.0_f32.min(rect.width.min(rect.height) - 8.0).max(10.0);
    let sw = Rect::new(rect.x + (rect.width - d) * 0.5, rect.y + (rect.height - d) * 0.5, d, d);
    let alpha = if state.is_disabled() { DISABLED_BAR_ALPHA } else { 1.0 };
    ctx.declare(sw)
        .circle()
        .fill(crate::theme::swatch_color(color, display, alpha))
        .border(Border::new(c.text.with_alpha(0.32 * alpha), 1.0))
        .finish();
}

pub fn paint_canvas_bar_caption<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, text: &str) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let th = m.typography.label.line_height;
    let tr = Rect::new(
        rect.x + CANVAS_BAR_TEXT_PAD_X,
        rect.y + (rect.height - th) * 0.5,
        (rect.width - CANVAS_BAR_TEXT_PAD_X * 2.0).max(8.0),
        th,
    );
    ctx.declare(tr)
        .text(text, m.typography.label, c.text.with_alpha(CAPTION_ALPHA), TextAlign::Center)
        .text_truncate(TextTruncate::Ellipsis)
        .max_lines(Some(1))
        .finish();
}

const LEVELS_PLOT_PAD_X: f32 = 8.0;

pub fn levels_marker_xs(rect: Rect, model: &layer_ui::LevelsBarModel) -> [f32; 3] {
    let x0 = rect.x + LEVELS_PLOT_PAD_X;
    let w = (rect.width - LEVELS_PLOT_PAD_X * 2.0).max(1.0);
    model.marker_positions().map(|t| x0 + t * w)
}

pub fn levels_t_for_x(rect: Rect, x: f32) -> f32 {
    ((x - (rect.x + LEVELS_PLOT_PAD_X)) / (rect.width - LEVELS_PLOT_PAD_X * 2.0).max(1.0)).clamp(0.0, 1.0)
}

pub fn paint_canvas_bar_levels_plot<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    series: impl IntoIterator<Item = (usize, Vec<f32>)>,
    model: &layer_ui::LevelsBarModel,
    active_marker: Option<layer_ui::LevelsMarkerRole>,
) {
    let c = &theme.palette;
    let pad = LEVELS_PLOT_PAD_X;
    let marker_h = 16.0;
    let hist_r = Rect::new(rect.x + pad, rect.y + 4.0, (rect.width - pad * 2.0).max(8.0), (rect.height - marker_h - 6.0).max(16.0));
    crate::components::charts::paint_histogram_chart(ctx, theme, hist_r, series, &[String::new(), String::new()]);
    let base_y = hist_r.max_y() + 1.0;
    ctx.declare(Rect::new(hist_r.x, base_y, hist_r.width, 1.0))
        .fill(c.text.with_alpha(if model.enabled() { 0.35 } else { 0.15 }))
        .finish();
    let xs = levels_marker_xs(rect, model);
    let tri_w = 14.0;
    let tri_h = 12.0;
    let ramp: Vec<f32> = (0..15).map(|i| 1.0 - ((i as f32 - 7.0).abs() / 7.0)).collect();
    let styles = crate::theme::LEVELS_MARKER_COLORS;
    for (role, (&mx, (fill, stroke))) in layer_ui::LevelsMarkerRole::ALL.into_iter().zip(xs.iter().zip(styles)) {
        let alpha = if model.marker(role).enabled { 1.0 } else { DISABLED_BAR_ALPHA };
        let top_y = base_y + 2.0;
        let tri_r = Rect::new(mx - tri_w * 0.5, top_y, tri_w, tri_h);
        ctx.step_area(tri_r, ramp.clone(), fill.with_alpha(alpha));
        let active = active_marker == Some(role);
        let outline = if active { c.accent } else { stroke }.with_alpha(alpha);
        let stroke_w = if active { 2.0 } else { 1.25 };
        ctx.polyline(
            vec![
                PolylineVertex::new([mx, top_y], stroke_w, outline.0),
                PolylineVertex::new([mx + tri_w * 0.5, top_y + tri_h], stroke_w, outline.0),
                PolylineVertex::new([mx - tri_w * 0.5, top_y + tri_h], stroke_w, outline.0),
            ],
            true,
        );
    }
}

pub fn fit_canvas_action_bar<'a>(
    theme: &CapyTheme,
    bar_width: f32,
    caption: Option<&str>,
    items: &mut [CanvasBarControlSpec<'a>],
) -> (f32, f32, bool) {
    let mut natural_w = measure_canvas_action_bar(theme, caption, items)[0];
    let mut collapsed = false;
    if caption.is_some_and(|s| !s.is_empty()) && natural_w > bar_width {
        for item in items.iter_mut() {
            if !item.icon_only && item.icon.is_some() {
                item.icon_only = true;
                collapsed = true;
            }
        }
        if collapsed {
            natural_w = measure_canvas_action_bar(theme, caption, items)[0];
        }
    }
    let scale = (bar_width / natural_w.max(1.0)).min(1.0);
    (natural_w, scale, collapsed)
}

pub fn paint_canvas_action_bar<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    bar_rect: Rect,
    caption: Option<&str>,
    items: &[CanvasBarControlSpec<'_>],
    mut on_item: impl FnMut(&mut PaintCtx<'_, T, O>, usize, Rect) -> (Interaction, u64),
) {
    if items.is_empty() || bar_rect.is_empty() {
        return;
    }
    let (m, c) = (&theme.metrics, &theme.palette);
    let mut items = items.to_vec();
    let (natural_w, scale, collapsed) = fit_canvas_action_bar(theme, bar_rect.width, caption, &mut items);
    let bar_rect = if collapsed && natural_w < bar_rect.width {
        Rect::new(bar_rect.x + (bar_rect.width - natural_w) * 0.5, bar_rect.y, natural_w, bar_rect.height)
    } else {
        bar_rect
    };
    paint_canvas_bar_surface(ctx, theme, bar_rect);

    let mut x = bar_rect.x;
    let mut first = true;
    if let Some(cap) = caption.filter(|s| !s.is_empty()) {
        let cw = canvas_bar_caption_width(theme, Some(cap));
        let th = m.typography.label.line_height;
        let text_rect = Rect::new(x + CANVAS_BAR_CAPTION_LEADING * scale, bar_rect.y + (bar_rect.height - th) * 0.5,
            (cw - CANVAS_BAR_CAPTION_LEADING - CANVAS_BAR_CAPTION_TRAILING) * scale, th);
        ctx.declare(text_rect).text(cap, m.typography.label, c.text.with_alpha(CAPTION_ALPHA), TextAlign::Start)
            .text_truncate(TextTruncate::Ellipsis).max_lines(Some(1)).finish();
        x += cw * scale;
        first = false;
    }

    for (idx, item) in items.iter().enumerate() {
        x += item.space_before(first) * scale;
        first = false;
        if item.separated {
            paint_canvas_bar_separator(ctx, theme, x, bar_rect.y, bar_rect.height, scale);
        }
        let (left, right) = item.outer();
        x += left * scale;
        let w = item.measured_width(theme) * scale;
        let is_icon_tile = item.icon_only;
        let tile_h = if is_icon_tile { bar_rect.height } else { m.control_height.min(bar_rect.height) };
        let item_rect = Rect::new(x, bar_rect.y + (bar_rect.height - tile_h) * 0.5, w, tile_h);
        let has_menu = matches!(item.target, CanvasBarTarget::Menu(_));
        let (interaction, key) = on_item(ctx, idx, item_rect);
        let selected = item.checked.unwrap_or(interaction.is_selected());
        let draw = CanvasBarButtonDraw {
            label: item.label, icon: item.icon, icon_only: is_icon_tile, accent: item.accent,
            selected, enabled: item.enabled, has_menu,
            menu_marker: is_icon_tile && has_menu && !matches!(item.target, CanvasBarTarget::Menu(CanvasBarMenuId::More)),
            text_padding: item.text_padding(), transition_key: key,
        };
        match item.target {
            CanvasBarTarget::Segment { index, last, .. } => {
                let radii = canvas_bar_button_radii(item_rect, theme, is_icon_tile).squared([index > 0, !last, !last, index > 0]);
                super::controls::paint_canvas_bar_button_radii(ctx, theme, item_rect, radii, draw, interaction);
            }
            _ => paint_canvas_bar_button(ctx, theme, item_rect, draw, interaction),
        }
        x += w + right * scale;
    }
}

#[derive(Clone, Copy, Debug)]
pub struct NoticeActionSpec<'a> {
    pub label: &'a str,
    pub accent: bool,
    pub enabled: bool,
}

fn measure_notice_action_width(theme: &CapyTheme, label: &str) -> f32 {
    let w = measure_text_style(label, theme.metrics.typography.label, None, Some(1))[0];
    (w + CANVAS_BAR_TEXT_PAD_X * 2.0).max(44.0).ceil()
}

pub struct NoticeLayout {
    pub rect: Rect,
    pub text_rect: Rect,
    pub action_rects: Vec<Rect>,
    pub max_lines: u32,
}

impl NoticeLayout {
    fn paint<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, message: &str, error: bool) {
        let (m, c) = (&theme.metrics, &theme.palette);
        let mut surface = theme.surface_style(CapySurface::Overlay, ctx.tone);
        if error { surface.border = Border::new(c.error.with_alpha(0.45), m.border.standard); }
        ctx.glass_surface(self.rect, Radii::uniform(m.radius.surface), ShapeKind::Squircle, surface, GlassMode::CanvasBlur);
        if error { ctx.declare(self.rect).radius(m.radius.surface).fill(c.destructive_fill).finish(); }
        ctx.record_damage(self.rect);
        ctx.declare(self.text_rect).text(message, m.typography.body, c.text, TextAlign::Start)
            .max_lines(Some(self.max_lines)).finish();
    }
}

fn layout_canvas_notice<'a>(
    theme: &CapyTheme,
    text: &str,
    labels: impl Iterator<Item = &'a str>,
    placement: NoticePlacement,
) -> NoticeLayout {
    let m = &theme.metrics;
    let max_w = placement.max_width.max(120.0);
    let content_max_w = (max_w - NOTICE_PAD_X * 2.0).max(48.0);
    let action_widths: Vec<f32> = labels.map(|label| measure_notice_action_width(theme, label)).collect();
    let actions_w = if action_widths.is_empty() {
        0.0
    } else {
        action_widths.iter().sum::<f32>() + NOTICE_ACTION_GAP * (action_widths.len() - 1) as f32
    };
    let single_text = measure_text_style(text, m.typography.body, None, Some(1));
    let beside = !text.contains('\n') && placement.actions_beside(single_text[0], content_max_w, actions_w, NOTICE_ROW_GAP);
    let btn_h = m.control_height;

    if beside {
        let text_w = single_text[0].min((content_max_w - if actions_w > 0.0 { actions_w + NOTICE_ROW_GAP } else { 0.0 }).max(32.0));
        let inner_w = text_w + if actions_w > 0.0 { NOTICE_ROW_GAP + actions_w } else { 0.0 };
        let w = (inner_w + NOTICE_PAD_X * 2.0).min(max_w).ceil();
        let text_h = single_text[1].max(m.typography.body.line_height);
        let h = (text_h.max(if actions_w > 0.0 { btn_h } else { 0.0 }) + NOTICE_PAD_Y * 2.0)
            .max(CANVAS_BAR_HEIGHT)
            .ceil();
        let rect = Rect::new((placement.x - w * 0.5).round(), (placement.y - h).round(), w, h);
        let text_rect = Rect::new(rect.x + NOTICE_PAD_X, rect.y + (rect.height - text_h) * 0.5, text_w, text_h);
        let mut ax = rect.max_x() - NOTICE_PAD_X - actions_w;
        let ay = rect.y + (rect.height - btn_h) * 0.5;
        let mut action_rects = Vec::with_capacity(action_widths.len());
        for bw in action_widths {
            action_rects.push(Rect::new(ax, ay, bw, btn_h));
            ax += bw + NOTICE_ACTION_GAP;
        }
        NoticeLayout { rect, text_rect, action_rects, max_lines: 1 }
    } else {
        let wrapped = measure_text_style(text, m.typography.body, Some(content_max_w), Some(6));
        let text_w = wrapped[0].min(content_max_w).max(32.0);
        let text_h = wrapped[1].max(m.typography.body.line_height);
        let inner_w = text_w.max(actions_w).min(content_max_w);
        let w = (inner_w + NOTICE_PAD_X * 2.0).min(max_w).ceil();
        let actions_row_h = if actions_w > 0.0 { NOTICE_ROW_GAP + btn_h } else { 0.0 };
        let h = (NOTICE_PAD_Y * 2.0 + text_h + actions_row_h).max(CANVAS_BAR_HEIGHT).ceil();
        let rect = Rect::new((placement.x - w * 0.5).round(), (placement.y - h).round(), w, h);
        let text_rect = Rect::new(rect.x + NOTICE_PAD_X, rect.y + NOTICE_PAD_Y, (rect.width - NOTICE_PAD_X * 2.0).max(32.0), text_h);
        let ay = text_rect.max_y() + NOTICE_ROW_GAP;
        let scale = if actions_w > (rect.width - NOTICE_PAD_X * 2.0) && actions_w > 1.0 {
            ((rect.width - NOTICE_PAD_X * 2.0).max(32.0) / actions_w).min(1.0)
        } else {
            1.0
        };
        let total_scaled = actions_w * scale;
        let mut ax = rect.max_x() - NOTICE_PAD_X - total_scaled;
        let mut action_rects = Vec::with_capacity(action_widths.len());
        for bw in action_widths {
            let sw = (bw * scale).max(28.0);
            action_rects.push(Rect::new(ax, ay, sw, btn_h));
            ax += sw + NOTICE_ACTION_GAP * scale;
        }
        NoticeLayout { rect, text_rect, action_rects, max_lines: 6 }
    }
}

fn paint_notice_action_button<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    action: &NoticeActionSpec<'_>,
    state: Interaction,
) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let effective = state.with(Interaction::DISABLED, !action.enabled);
    let fill_target = bar_button_fill(theme, action.accent, false, effective);
    let style = theme.button_style(CapyButton::Header, ctx.tone, effective);
    let radius = m.radius.control.min(rect.height * 0.5);
    ctx.declare(rect).radius(radius).fill(fill_target).focus_ring(style.focus_ring).finish();
    let fg_base = if action.accent { c.accent_fg } else { c.text };
    let fg = if action.enabled { fg_base } else { fg_base.with_alpha(DISABLED_BAR_ALPHA) };
    let th = m.typography.label.line_height;
    ctx.declare(Rect::new(
        rect.x + CANVAS_BAR_TEXT_PAD_X * 0.5,
        rect.y + (rect.height - th) * 0.5,
        (rect.width - CANVAS_BAR_TEXT_PAD_X).max(8.0),
        th,
    ))
    .text(action.label, m.typography.label, fg, TextAlign::Center)
    .text_truncate(TextTruncate::Ellipsis)
    .max_lines(Some(1))
    .finish();
}

pub struct StatusBanner<'a> {
    pub message: &'a str,
    pub actions: &'a [NoticeActionSpec<'a>],
    pub error: bool,
}

pub fn paint_status_banner<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    banner: StatusBanner<'_>,
    placement: NoticePlacement,
    mut on_action: impl FnMut(&mut PaintCtx<'_, T, O>, usize, Rect) -> Interaction,
) -> Rect {
    let layout = layout_canvas_notice(theme, banner.message, banner.actions.iter().map(|action| action.label), placement);
    layout.paint(ctx, theme, banner.message, banner.error);
    for (idx, (action, &rect)) in banner.actions.iter().zip(&layout.action_rects).enumerate() {
        let state = on_action(ctx, idx, rect);
        paint_notice_action_button(ctx, theme, rect, action, state);
    }
    layout.rect
}

#[cfg(test)]
mod tests {
    use super::*;
    use ctk::{Component, Components, SceneAssembly};
    use ctk_scene::{DrawCmd, GlassMode, TransformTree};

    struct PaintHarness<F>(Option<F>);

    impl<F: FnOnce(&mut PaintCtx<'_, ctk::LocalHit, u8>)> Component for PaintHarness<F> {
        type Key = u8;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        type Target = ctk::LocalHit;
        type Msg = ();

        fn key(&self) -> u8 { 1 }

        fn build(&mut self, _: &mut ctk::BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, ctk::LocalHit, u8>) {
            if let Some(f) = self.0.take() {
                f(out);
            }
        }
    }

    fn capture_cmds(viewport: [f32; 2], f: impl FnOnce(&mut PaintCtx<'_, ctk::LocalHit, u8>)) -> Vec<DrawCmd> {
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        let mut f = Some(f);
        comps.sync_order(&[1u8], |_| PaintHarness(f.take()));
        let mut assembly = SceneAssembly::new(TransformTree::new(), viewport, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        let mut target = assembly.splice_target();
        comps.build_scene(&(), viewport, 1.0, &mut target);
        assembly.list.commands
    }

    #[test]
    fn canvas_bar_color_swatch_stays_on_unity_shoulder_at_headroom_one_and_four() {
        use layer_core::color::{RgbColor, RgbSpace};
        let theme = CapyTheme::dark_default();
        let base = RgbColor::new(RgbSpace::Srgb, [1.0, 84.0 / 255.0, 63.0 / 255.0, 1.0]).unwrap().linear_in(RgbSpace::Srgb).unwrap();
        let red_plus_2 = RgbColor::from_linear(RgbSpace::Srgb, [base[0] * 4.0, base[1] * 4.0, base[2] * 4.0, 1.0]).unwrap();
        for headroom in [1.0, 4.0] {
            let display = crate::components::charts::ColorDisplay::new(RgbSpace::Srgb, true, headroom);
            let cmds = capture_cmds([120.0, 60.0], |ctx| {
                paint_canvas_bar_color_swatch(ctx, &theme, Rect::new(8.0, 8.0, 36.0, 36.0), Some(red_plus_2), display, Interaction::NONE);
            });
            let swatch_fill = cmds.iter().find_map(|cmd| match cmd {
                DrawCmd::QuadSdf { shape: ShapeKind::Circle, fill, .. } => Some(*fill),
                _ => None,
            }).expect("canvas bar swatch circle");
            let u8s = [swatch_fill[0], swatch_fill[1], swatch_fill[2]].map(|v| (v * 255.0).round() as u8);
            for c in 0..3 {
                assert!(u8s[c].abs_diff([253, 83, 62][c]) <= 1, "headroom={headroom} swatch={u8s:?}");
            }
        }
    }

    #[test]
    fn a_track_pill_keeps_its_percent_sign_and_its_width_at_every_value() {
        let theme = CapyTheme::dark_default();
        let mut widths = std::collections::HashMap::new();
        for value in 0..=100 {
            let cmds = capture_cmds([400.0, 200.0], |ctx| paint_canvas_bar_track_pill(
                ctx, &theme, Rect::new(0.0, 100.0, 400.0, 40.0), Rect::new(150.0, 110.0, 100.0, 20.0), Rect::new(0.0, 0.0, 400.0, 200.0), "Tint", &format!("{value} %")));
            let width = crate::components::fitted_text_width(&cmds, &format!("Tint  {value} %"));
            assert_eq!(*widths.entry(value.to_string().len()).or_insert(width), width, "the pill holds its width at {value} %");
        }
    }

    #[test]
    fn hovered_header_chips_show_hover_glass_over_their_pill_without_a_tint() {
        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            let rules = theme.palette.header_glass.unwrap();
            let rect = Rect::new(6.0, 6.0, 36.0, 36.0);
            let hovered = capture_cmds([800.0, 600.0], |ctx| {
                paint_zen_button(ctx, &theme, rect, "capy-looking-up", 31.0, Interaction::HOVER, 1.0);
            });
            let bodies = |cmds: &[DrawCmd]| -> Vec<_> {
                cmds.iter().filter_map(|cmd| match cmd {
                    DrawCmd::GlassPanel { mode, contrast, tint, .. } => Some((*mode, *contrast, tint[3])),
                    _ => None,
                }).collect()
            };
            assert_eq!(bodies(&hovered), [(GlassMode::CanvasBlur, Some(rules.pill), 1.0), (GlassMode::CanvasBlur, Some(rules.hover), 1.0)]);
            assert!(!hovered.iter().any(|cmd| matches!(cmd, DrawCmd::QuadSdf { fill, .. } if fill[3] > 0.0)), "no text tint over the glass");
            let pressed = capture_cmds([800.0, 600.0], |ctx| {
                paint_zen_button(ctx, &theme, rect, "capy-looking-up", 31.0, Interaction::HOVER | Interaction::PRESSED, 1.0);
            });
            assert_eq!(bodies(&pressed), [(GlassMode::CanvasBlur, Some(rules.pill), 1.0), (GlassMode::CanvasBlur, Some(rules.hover), 1.0)]);
            assert!(!pressed.iter().any(|cmd| matches!(cmd, DrawCmd::QuadSdf { fill, .. } if fill[3] > 0.0)), "pressed glass chip holds probed hover rule without competing text tint");
            let selected = capture_cmds([800.0, 600.0], |ctx| {
                paint_zen_button(ctx, &theme, rect, "capy-looking-up", 31.0, Interaction::HOVER | Interaction::SELECTED, 1.0);
            });
            assert!(!selected.iter().any(|cmd| matches!(cmd, DrawCmd::GlassPanel { contrast: Some(c), .. } if c.step.is_some())),
                "selected chip clears hover glass");
        }
    }

    #[test]
    fn glass_tiles_hold_hover_glass_through_press_shrink_only_action_controls_and_clear_stale_hover() {

        #[derive(Clone, Copy)]
        struct TileState {
            theme: CapyTheme,
            selected: bool,
        }
        struct TileProbe;
        impl ctk::Component for TileProbe {
            type Key = u8;
            type BuildCtx<'a> = TileState;
            type EventCtx<'a> = ();
            type Target = u8;
            type Msg = ();
            fn key(&self) -> u8 { 1 }
            fn build(&mut self, inputs: &mut ctk::BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, u8, u8>) {
                let TileState { theme, selected } = *inputs.current_frame();
                let tile_rect = Rect::new(10.0, 10.0, 36.0, 36.0);
                let neighbor_rect = Rect::new(56.0, 10.0, 36.0, 36.0);
                let menu_rect = Rect::new(102.0, 10.0, 56.0, 36.0);
                let disc_rect = Rect::new(170.0, 10.0, 36.0, 36.0);
                for r in [tile_rect, neighbor_rect, menu_rect] {
                    header_pill(out, &theme, CapySurface::HeaderBar, r, Radii::capsule(r));
                }
                let st = out.interaction_for_owned(&1u8, &1u8, None).with(Interaction::SELECTED, selected);
                TileButton::new(tile_rect, ControlGlyph::static_symbol("settings"), 20.0, st, TileSurface::Glass { on_title_bar: true }).paint(out, &theme);
                out.hit_unconditional(tile_rect, 1u8);
                let neighbor_st = out.interaction_for_owned(&1u8, &2u8, None);
                TileButton::new(neighbor_rect, ControlGlyph::static_symbol("settings"), 20.0, neighbor_st, TileSurface::Glass { on_title_bar: true }).paint(out, &theme);
                out.hit_unconditional(neighbor_rect, 2u8);
                let loc = Localizer::shared(layer_ui::UiLanguage::English);
                paint_header_menu_bar(out, &theme, menu_rect, None, &loc, selected.then_some(ApplicationMenu::File), |out, _, _, r| {
                    out.hit_unconditional(r, 3u8);
                    out.interaction_for_owned(&1u8, &3u8, None)
                });
                let chrome = WindowChromeState { control_shape: ctk::WindowControlShape::Disc, ..Default::default() };
                let metrics = window_control_metrics(HeaderSize::Medium);
                let buttons = [(WindowControlButton::Close, disc_rect)];
                mounted::paint_caption_controls(out, &theme, chrome, metrics, &buttons, |out, _, r| {
                    out.hit_unconditional(r, 4u8);
                    out.interaction_for_owned(&1u8, &4u8, None)
                });
            }
            fn handle(
                &mut self, _: &mut (), _: Option<&ctk::RoutedHit<u8, u8>>, _: Rect,
                input: ctk::ComponentInput<'_, u8, u8>,
            ) -> ctk::Update<()> {
                match input {
                    ctk::ComponentInput::Pointer(ev, _) if ev.phase == ctk::PointerPhase::Down => ctk::Update::consumed().with_capture(),
                    ctk::ComponentInput::Pointer(ev, _) if ev.phase == ctk::PointerPhase::Up => ctk::Update::consumed().with_release(),
                    _ => ctk::Update::ignored(),
                }
            }
        }

        let hover_strength_at = |cmds: &[DrawCmd], rect: Rect, hover_rule: ctk_scene::GlassContrast| -> f32 {
            cmds.iter().find_map(|cmd| match *cmd {
                DrawCmd::GlassPanel { rect: r, contrast: Some(c), tint, .. }
                    if c == hover_rule && r.intersect(rect).width > 0.0 && r.intersect(rect).height > 0.0 => Some(tint[3]),
                _ => None,
            }).unwrap_or(0.0)
        };
        let quad_fill_at = |cmds: &[DrawCmd], rect: Rect| -> Option<[f32; 4]> {
            cmds.iter().find_map(|cmd| match *cmd {
                DrawCmd::QuadSdf { rect: r, fill, .. }
                    if fill[3] > 0.0 && r.intersect(rect).width > 0.0 && r.intersect(rect).height > 0.0 => Some(fill),
                _ => None,
            })
        };

        let vp = [300.0, 80.0];
        let tile_rect = Rect::new(10.0, 10.0, 36.0, 36.0);
        let neighbor_rect = Rect::new(56.0, 10.0, 36.0, 36.0);
        let disc_rect = Rect::new(170.0, 10.0, 36.0, 36.0);
        let center = |r: Rect| [r.x + r.width * 0.5, r.y + r.height * 0.5];

        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            let hover_rule = theme.palette.header_glass.unwrap().hover;
            for reduced in [false, true] {
                let mut comps = ctk::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
                comps.set_reduced_motion(reduced);
                comps.push(TileProbe);
                let step = |comps: &mut ctk::Components<TileProbe>, selected: bool, now_ns: u64| {
                    let mut asm = ctk::SceneAssembly::new(ctk_scene::TransformTree::new(), vp, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
                    comps.build_selected(&TileState { theme, selected }, (vp, 1.0), now_ns, &mut asm.splice_target(), |_| true, |_, _, _| {});
                    (asm.list.commands, asm.hits)
                };
                let (rest, _) = step(&mut comps, false, 0);
                assert_eq!(hover_strength_at(&rest, tile_rect, hover_rule), 0.0);
                assert_eq!(hover_strength_at(&rest, neighbor_rect, hover_rule), 0.0);

                comps.set_hover(Some((1, 1)));
                let _ = step(&mut comps, false, 100_000_000);
                let (hovered, hits) = step(&mut comps, false, 300_000_000);
                let h_strength = hover_strength_at(&hovered, tile_rect, hover_rule);
                assert!((h_strength - 1.0).abs() < 1e-3, "reduced={reduced}: hover strength={h_strength}");
                assert!(quad_fill_at(&hovered, tile_rect).is_none());

                let down = ctk::PointerEvent::mouse(ctk::MouseButton::Primary, ctk::PointerPhase::Down, center(tile_rect), vp, 305_000_000);
                let _ = comps.route_pointer(&mut (), &hits, down);
                for ms in [305u64, 340, 380, 420, 520] {
                    let (cmds, _) = step(&mut comps, false, ms * 1_000_000);
                    let cur = hover_strength_at(&cmds, tile_rect, hover_rule);
                    assert!((cur - 1.0).abs() < 1e-3,
                        "dark={} reduced={reduced} t={ms}: press strength dipped {cur}", theme.palette.dark);
                    assert!(quad_fill_at(&cmds, tile_rect).is_none(),
                        "dark={} reduced={reduced} t={ms}: no competing text tint during press", theme.palette.dark);
                    assert_eq!(hover_strength_at(&cmds, neighbor_rect, hover_rule), 0.0, "neighbor stays at rest");
                }

                let up = ctk::PointerEvent::mouse(ctk::MouseButton::Primary, ctk::PointerPhase::Up, center(tile_rect), vp, 610_000_000);
                let _ = comps.route_pointer(&mut (), &hits, up);
                let _ = step(&mut comps, false, 610_000_000);
                let (released, hits) = step(&mut comps, false, 900_000_000);
                assert!((hover_strength_at(&released, tile_rect, hover_rule) - 1.0).abs() < 1e-3);
                assert!(quad_fill_at(&released, tile_rect).is_none());

                let re_down = ctk::PointerEvent::mouse(ctk::MouseButton::Primary, ctk::PointerPhase::Down, center(tile_rect), vp, 910_000_000);
                let _ = comps.route_pointer(&mut (), &hits, re_down);
                let _ = step(&mut comps, false, 910_000_000);
                let (re_entered, hits) = step(&mut comps, false, 1_200_000_000);
                assert!((hover_strength_at(&re_entered, tile_rect, hover_rule) - 1.0).abs() < 1e-3);
                assert!(quad_fill_at(&re_entered, tile_rect).is_none());

                let re_up = ctk::PointerEvent::mouse(ctk::MouseButton::Primary, ctk::PointerPhase::Up, center(tile_rect), vp, 1_210_000_000);
                let _ = comps.route_pointer(&mut (), &hits, re_up);
                let _ = step(&mut comps, true, 1_210_000_000);
                let (selected_cmds, _) = step(&mut comps, true, 1_500_000_000);
                assert_eq!(hover_strength_at(&selected_cmds, tile_rect, hover_rule), 0.0, "selection clears stale hover immediately");
                assert!(quad_fill_at(&selected_cmds, tile_rect).is_some(), "selected tile shows one selection fill");

                let _ = step(&mut comps, false, 1_505_000_000);
                let (after_deselect, hits) = step(&mut comps, false, 1_540_000_000);
                if !reduced {
                    let s = hover_strength_at(&after_deselect, tile_rect, hover_rule);
                    assert!(s < 1.0, "stale hover was cleared so deselect ramps from 0, got {s}");
                    if let Some(fill) = quad_fill_at(&after_deselect, tile_rect) {
                        let sel = theme.palette.header_selection.0;
                        assert!((fill[0] - sel[0]).abs() < 0.02 && (fill[1] - sel[1]).abs() < 0.02 && (fill[2] - sel[2]).abs() < 0.02,
                            "fading off selection keeps selection RGB without dark wash: {fill:?} vs {sel:?}");
                    }
                }

                comps.set_hover(Some((1, 4)));
                let _ = step(&mut comps, false, 1_800_000_000);
                let (disc_hover, _) = step(&mut comps, false, 2_000_000_000);
                assert!((hover_strength_at(&disc_hover, disc_rect, hover_rule) - 1.0).abs() < 1e-3);
                assert!(quad_fill_at(&disc_hover, disc_rect).is_none());
                let disc_down = ctk::PointerEvent::mouse(ctk::MouseButton::Primary, ctk::PointerPhase::Down, center(disc_rect), vp, 2_010_000_000);
                let _ = comps.route_pointer(&mut (), &hits, disc_down);
                let _ = step(&mut comps, false, 2_010_000_000);
                let (disc_press, _) = step(&mut comps, false, 2_300_000_000);
                assert!((hover_strength_at(&disc_press, disc_rect, hover_rule) - 1.0).abs() < 1e-3);
                assert!(quad_fill_at(&disc_press, disc_rect).is_none(), "glass disc window control holds hover glass without competing fill");
            }
        }

        let loc = Localizer::shared(layer_ui::UiLanguage::English);
        let workspaces = [
            layer_ui::WorkspaceChoice { id: "paint".into(), name: "Paint".into() },
            layer_ui::WorkspaceChoice { id: "draw".into(), name: "Draw".into() },
        ];
        let tabs = [
            layer_ui::DocumentTab { id: "a".into(), title: "One".into(), location: String::new(), active: true, modified: false, width: 100, height: 100 },
            layer_ui::DocumentTab { id: "b".into(), title: "Two".into(), location: String::new(), active: false, modified: false, width: 100, height: 100 },
        ];
        let header = layer_ui::HeaderLayout::for_platform(layer_ui::Platform::Gtk);
        let settings_id = header.entries().find(|e| e.item == HeaderItem::Settings).unwrap().id;
        let ws_id = header.entries().find(|e| e.item == HeaderItem::Workspaces).unwrap().id;
        let model = HeaderModel {
            header: &header, loc: &loc, tabs: &tabs, workspaces: &workspaces,
            platform: layer_ui::Platform::Gtk, insets: [0.; 3], fullscreen: false, gallery_available: true, editing: false, has_options: false,
        };
        let frame = mounted::HeaderPaintFrame {
            viewport: [1400.0, 800.0], theme: CapyTheme::dark_default(), chrome: Default::default(),
            zen_effect: ctk_scene::EffectId::ROOT, want_inventory: false, system_status: Default::default(),
            window_control_order: Default::default(),
        };
        let geom = model.resolve(frame.viewport[0], frame.chrome, &CAPY_METRICS, None, frame.window_control_order);
        let mount_and_probe = |compact_ws: bool, drawer: Option<(u32, layer_ui::DrawerSource)>, contact_part: mounted::HeaderPart, reduced: bool| {
            let mut g = geom.clone();
            if compact_ws && !g.compact.contains(&ws_id) { g.compact.push(ws_id); }
            let mount = ctk::MountId::new(ctk::WidgetId::next(), ctk::MountGeneration::INITIAL);
            let target = ctk::LocalHit::probe(mount, contact_part.part_key());
            struct HeaderProbe<'a> {
                mount: ctk::MountId,
                frame: &'a mounted::HeaderPaintFrame,
                model: &'a HeaderModel<'a>,
                geom: &'a HeaderGeometry,
                drawer: Option<(u32, layer_ui::DrawerSource)>,
            }
            impl ctk::Component for HeaderProbe<'_> {
                type Key = u8;
                type BuildCtx<'a> = ();
                type EventCtx<'a> = ();
                type Target = ctk::LocalHit;
                type Msg = ();
                fn key(&self) -> u8 { 1 }
                fn build(&mut self, _: &mut ctk::BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, ctk::LocalHit, u8>) {
                    let content = mounted::HeaderContent {
                        unsaved_mark: None,
                        drag: None, edit_drag: None, canvas_info: false,
                        model: HeaderModel {
                            header: self.model.header, loc: self.model.loc, tabs: self.model.tabs,
                            workspaces: self.model.workspaces, platform: self.model.platform, insets: self.model.insets,
                            fullscreen: self.model.fullscreen, gallery_available: self.model.gallery_available,
                            editing: self.model.editing, has_options: self.model.has_options,
                        },
                        active_workspace: Some("paint"), workspace_fallback: MessageId::WORKSPACE_WORKSPACES,
                        workspace_ready: true, settings_open: false, zen_mode: false, zen_icon: "capy-looking-up",
                        geometry: self.geom, tools: &[], header_offers: None, color_pair: None,
                        drawer: self.drawer, fixed_settings: false, zen_hidden: false, open_menu: None,
                    };
                    let _ = mounted::mount_header(out, 1, self.mount, self.frame, Some(content));
                }
                fn handle(
                    &mut self, _: &mut (), _: Option<&ctk::RoutedHit<ctk::LocalHit, u8>>, _: Rect,
                    input: ctk::ComponentInput<'_, ctk::LocalHit, u8>,
                ) -> ctk::Update<()> {
                    match input {
                        ctk::ComponentInput::Pointer(ev, _) if ev.phase == ctk::PointerPhase::Down => ctk::Update::consumed().with_capture(),
                        _ => ctk::Update::ignored(),
                    }
                }
            }
            let mut comps = ctk::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            comps.set_reduced_motion(reduced);
            comps.push(HeaderProbe { mount, frame: &frame, model: &model, geom: &g, drawer });
            let mut rest_asm = ctk::SceneAssembly::new(ctk_scene::TransformTree::new(), frame.viewport, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
            comps.build_selected(&(), (frame.viewport, 1.0), 0, &mut rest_asm.splice_target(), |_| true, |_, _, _| {});
            let rest_rect = rest_asm.hits.iter().find_map(|(r, h)| (*h == target).then_some(*r)).expect("target hit");
            let down = ctk::PointerEvent::mouse(
                ctk::MouseButton::Primary, ctk::PointerPhase::Down,
                [rest_rect.x + rest_rect.width * 0.5, rest_rect.y + rest_rect.height * 0.5],
                frame.viewport, 10_000_000,
            );
            let _ = comps.route_pointer(&mut (), &rest_asm.hits, down);
            let mut asm = ctk::SceneAssembly::new(ctk_scene::TransformTree::new(), frame.viewport, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
            comps.build_selected(&(), (frame.viewport, 1.0), 10_000_000, &mut asm.splice_target(), |_| true, |_, _, _| {});
            let pressed_rect = asm.hits.iter().find_map(|(r, h)| (*h == target).then_some(*r));
            (asm.declared_scales.len(), rest_rect, pressed_rect)
        };

        let (settings_scales, rest_settings_hit, pressed_settings_hit) =
            mount_and_probe(false, None, mounted::HeaderPart::Item { id: settings_id, item: HeaderItem::Settings }, false);
        assert_eq!(settings_scales, 1, "standalone header action shrinks on press");
        assert_eq!(pressed_settings_hit, Some(rest_settings_hit), "hit rect stays fixed during shrink-on-press");

        let (zen_scales, _, _) = mount_and_probe(false, None, mounted::HeaderPart::ZenButton, false);
        assert_eq!(zen_scales, 1, "actionable zen chip shrinks on press");

        let (compact_ws_scales, _, _) = mount_and_probe(true, None, mounted::HeaderPart::WorkspaceCompact, false);
        assert_eq!(compact_ws_scales, 1, "compact workspace switcher shrinks on press");

        let (menu_label_scales, _, _) = mount_and_probe(false, None, mounted::HeaderPart::MenuButton(ApplicationMenu::File), false);
        assert_eq!(menu_label_scales, 0, "menubar labels stay steady on press");

        let (doc_tab_scales, _, _) = mount_and_probe(false, None, mounted::HeaderPart::DrawingTab { id: "b".into() }, false);
        assert_eq!(doc_tab_scales, 0, "document tabs stay steady on press");

        let (ws_tab_scales, _, _) = mount_and_probe(false, None, mounted::HeaderPart::WorkspaceSwitch { id: "draw".into() }, false);
        assert_eq!(ws_tab_scales, 0, "expanded workspace switcher tabs stay steady on press");

        let (wc_scales, _, _) = mount_and_probe(false, None, mounted::HeaderPart::WindowControl(WindowControlButton::Close), false);
        assert_eq!(wc_scales, 0, "window controls stay steady on press");

        let settings_bounds = geom.items.iter().find(|i| i.id == settings_id).unwrap().bounds;
        let drawer_source = layer_ui::DrawerSource {
            anchor: settings_bounds,
            direction: layer_ui::Edge::Bottom,
        };
        let (connected_scales, _, _) = mount_and_probe(false, Some((settings_id, drawer_source)), mounted::HeaderPart::Item { id: settings_id, item: HeaderItem::Settings }, false);
        assert_eq!(connected_scales, 0, "connected drawer seam stays steady on press");

        let (reduced_scales, _, _) = mount_and_probe(false, None, mounted::HeaderPart::Item { id: settings_id, item: HeaderItem::Settings }, true);
        assert_eq!(reduced_scales, 0, "reduced motion suppresses scale");
    }

    #[test]
    fn footer_chip_uses_title_bar_glass_at_rest_hover_and_press() {
        let glass_bodies = |cmds: &[DrawCmd]| -> Vec<_> {
            cmds.iter().filter_map(|cmd| match cmd {
                DrawCmd::GlassPanel { mode, contrast, tint, border_width, border_color, .. } =>
                    Some((*mode, *contrast, *tint, *border_width, *border_color)),
                _ => None,
            }).collect()
        };
        let quads = |cmds: &[DrawCmd]| -> Vec<_> {
            cmds.iter().filter_map(|cmd| match cmd {
                DrawCmd::QuadSdf { fill, border_width, .. } if fill[3] > 0.0 => Some((*fill, *border_width)),
                _ => None,
            }).collect()
        };
        let rect = Rect::new(10.0, 10.0, 110.0, 30.0);
        for kind in [layer_ui::Theme::Light, layer_ui::Theme::Dark] {
            for (transparency, _) in layer_ui::Transparency::CHOICES {
                let settings = layer_ui::Settings { transparency, ..Default::default() };
                for hc in [false, true] {
                    let theme = CapyTheme::for_theme(&settings, kind, layer_ui::Platform::Gtk).with_high_contrast(hc);
                    for state in [Interaction::NONE, Interaction::HOVER, Interaction::HOVER | Interaction::PRESSED] {
                        let footer = capture_cmds([800.0, 600.0], |ctx| {
                            crate::components::surface::status_bubble_pill(ctx, &theme, rect, "100% · 0°", state);
                        });
                        let zen = capture_cmds([800.0, 600.0], |ctx| {
                            paint_zen_button(ctx, &theme, Rect::new(6.0, 6.0, 36.0, 36.0), "capy-looking-up", 31.0, state, 1.0);
                        });
                        assert_eq!(glass_bodies(&footer), glass_bodies(&zen), "{kind:?} {transparency:?} hc={hc} {state:?}");
                        assert_eq!(quads(&footer), quads(&zen), "{kind:?} {transparency:?} hc={hc} {state:?}");
                    }
                    if let Some(rules) = theme.palette.header_glass {
                        let rest = capture_cmds([800.0, 600.0], |ctx| {
                            crate::components::surface::status_bubble_pill(ctx, &theme, rect, "100% · 0°", Interaction::NONE);
                        });
                        assert_eq!(glass_bodies(&rest).iter().map(|b| b.1).collect::<Vec<_>>(), [Some(rules.pill)]);
                        let hover = capture_cmds([800.0, 600.0], |ctx| {
                            crate::components::surface::status_bubble_pill(ctx, &theme, rect, "100% · 0°", Interaction::HOVER);
                        });
                        assert_eq!(glass_bodies(&hover).iter().map(|b| b.1).collect::<Vec<_>>(), [Some(rules.pill), Some(rules.hover)]);
                        assert!(quads(&hover).is_empty(), "{kind:?} {transparency:?} hc={hc}: no tint quad on hover");
                    }
                }
            }
        }
    }

    #[test]
    fn a_hovered_compact_workspace_switcher_shows_hover_glass_without_a_tint() {
        let theme = CapyTheme::light_default();
        let choices = [layer_ui::WorkspaceChoice { id: "paint".into(), name: "Paint".into() }];
        let spec = WorkspaceSwitcherSpec { rect: Rect::new(0.0, 0.0, 160.0, 40.0), compact: true, choices: &choices, active_idx: Some(0),
            ready: true, fallback_title: "Paint", has_options: true, inherited_ink: None };
        let cmds = capture_cmds([800.0, 600.0], |ctx| {
            paint_workspace_switcher(ctx, &theme, &spec, |_, target, _| match target {
                WorkspaceSwitcherTarget::Compact => Interaction::HOVER,
                _ => Interaction::NONE,
            });
        });
        assert!(cmds.iter().any(|cmd| matches!(cmd, DrawCmd::GlassPanel { contrast: Some(c), .. } if c.step.is_some())), "hover glass");
        assert!(!cmds.iter().any(|cmd| matches!(cmd, DrawCmd::QuadSdf { fill, .. } if fill[3] > 0.0)), "no text tint over the glass");
    }

    #[test]
    fn an_inactive_window_dims_the_capy_icon_but_keeps_its_glass_like_the_other_pills() {
        let theme = CapyTheme::light_default();
        let cmds = capture_cmds([800.0, 600.0], |ctx| {
            paint_zen_button(ctx, &theme, Rect::new(6.0, 6.0, 36.0, 36.0), "capy-looking-up", 31.0, Interaction::default(), 0.5);
        });
        let effect = |want: fn(&DrawCmd) -> bool| cmds.iter().find(|cmd| want(cmd)).map(DrawCmd::effect).unwrap();
        assert_eq!(effect(|cmd| matches!(cmd, DrawCmd::GlassPanel { .. })), ctk_scene::EffectId::ROOT, "the pill keeps full strength");
        assert_ne!(effect(|cmd| matches!(cmd, DrawCmd::Icon { .. })), ctk_scene::EffectId::ROOT, "the icon dims");
    }

    #[test]
    fn zen_button_uses_neutral_chip_and_capy_icon_size_in_normal_and_zen_modes() {
        let theme = CapyTheme::dark_default();
        let rect = Rect::new(6.0, 6.0, 36.0, 36.0);
        let rest = capture_cmds([800.0, 600.0], |ctx| {
            paint_zen_button(ctx, &theme, rect, "capy-looking-up", 31.0, Interaction::default(), 1.0);
        });
        let zen_selected = capture_cmds([800.0, 600.0], |ctx| {
            paint_zen_button(ctx, &theme, rect, "capy-looking-up", 31.0, Interaction::SELECTED, 1.0);
        });
        assert_eq!(rest.len(), 2);
        assert_eq!(zen_selected.len(), 2);
        assert!(rest.iter().any(|c| matches!(c,
            DrawCmd::GlassPanel { shape: ShapeKind::Squircle, radii, .. } if *radii == Radii::uniform(18.0))));
        let has_accent_quad = zen_selected.iter().any(|c| match c {
            DrawCmd::QuadSdf { fill, .. } => *fill == theme.palette.accent.0,
            _ => false,
        });
        assert!(!has_accent_quad);
        let icon_w = rest.iter().find_map(|c| match c {
            DrawCmd::Icon { rect, .. } => Some(rect.width),
            _ => None,
        });
        assert_eq!(icon_w, Some(31.0));
    }

    #[test]
    fn native_header_natural_text_width_rounds_full_label_and_centers_title_in_both_themes() {
        let tabs = [layer_ui::DocumentTab { id: "9".into(), title: "A long illustrative drawing — 空を描く".into(),
            active: true, modified: true, location: String::new(), width: 1234, height: 5678 }];
        let caption = format_single_document_title(tabs.first(), "Untitled");
        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            let m = &theme.metrics;
            for label in ["F", "File", "編集", "Extra long workspace label"] {
                let natural = (measure_text_style(label, m.typography.label, None, Some(1))[0]
                    + m.header_menu_item_pad).ceil();
                assert_eq!(header_menu_item_width(label, m), natural);
                assert_eq!(header_workspace_item_width(label, m), natural.min(WORKSPACE_ITEM_MAX_WIDTH));
            }
            let style = TypeStyle { weight: 600.0, ..m.typography.body };
            let width = header_single_title_width(&caption, m);
            let text_w = measure_text_style(&caption, style, None, Some(1))[0].ceil();
            assert_eq!(width, text_w + 16.0);
            assert!(width > 280.0, "the shared header allocator, not an intrinsic width clamp, handles long titles");
            let rect = Rect::new(100.0, 6.0, width, HeaderSize::Small.tile());
            let cmds = capture_cmds([1200.0, 600.0], |ctx| {
                paint_document_tabs(ctx, &theme, &DocumentTabsSpec { rect, gap: HeaderSize::Small.gap(), tabs: &tabs, compact: false, fallback_title: "Untitled", drag: None, dim: 1.0 },
                    |_, _, _, _| (Interaction::default(), Interaction::default()));
            });
            let run = cmds.iter().find_map(|command| match command {
                DrawCmd::TextRun(run) if run.text.as_ref() == caption.as_str() => Some(run),
                _ => None,
            }).unwrap();
            assert_eq!(run.rect.width, text_w);
            assert_eq!(run.rect.x, rect.x + 8.0);
            assert_eq!(run.rect.y + run.rect.height * 0.5, rect.y + rect.height * 0.5);
        }
    }

    fn mounted_workspace_header(frame: &mounted::HeaderPaintFrame, model: HeaderModel<'_>, geometry: &HeaderGeometry,
        active_workspace: Option<&str>) -> (Vec<DrawCmd>, Option<Rect>) {
        let mut receipt = None;
        let cmds = capture_cmds(frame.viewport, |out| {
            let mount = out.mount_id(&1).unwrap();
            let content = mounted::HeaderContent { geometry, model, unsaved_mark: None, drag: None, edit_drag: None, canvas_info: true, tools: &[], header_offers: None, color_pair: None, active_workspace,
                workspace_fallback: MessageId::WORKSPACE_WORKSPACES, workspace_ready: true, settings_open: false,
                zen_mode: false, zen_icon: "capy-looking-up", drawer: None, fixed_settings: false, zen_hidden: false, open_menu: None };
            receipt = mounted::mount_header(out, 1, mount, frame, Some(content)).1.workspace_switcher;
        });
        (cmds, receipt)
    }

    #[test]
    fn sketch_header_paints_a_native_sized_options_glyph_in_the_workspace_ink() {
        let header = layer_ui::HeaderLayout::painter_for_platform(layer_ui::Platform::Gtk);
        let loc = Localizer::shared(layer_ui::UiLanguage::English);
        let workspaces = layer_ui::WorkspacePreset::ALL.map(|p| layer_ui::WorkspaceChoice { id: p.name().into(), name: p.name().into() });
        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            let model = HeaderModel { header: &header, loc: &loc, tabs: &[], workspaces: &workspaces,
                platform: layer_ui::Platform::Gtk, insets: [0.; 3], fullscreen: false, gallery_available: true, editing: false, has_options: true };
            let frame = mounted::HeaderPaintFrame { viewport: [1440., 900.], theme, chrome: Default::default(),
                zen_effect: ctk_scene::EffectId::ROOT, want_inventory: true, system_status: Default::default(),
                window_control_order: WindowControlOrder::from_decoration_layout(":close").unwrap() };
            let geometry = model.resolve(frame.viewport[0], frame.chrome, &theme.metrics, None, frame.window_control_order);
            let (cmds, well) = mounted_workspace_header(&frame, model, &geometry, Some("Sketch"));
            let well = well.unwrap();
            let (rect, tint) = cmds.iter().find_map(|cmd| match cmd {
                DrawCmd::Icon { rect, icon, tint, .. } if icon.as_str() == "layer-more-small-symbolic"
                    && well.contains([rect.x, rect.y]) => Some((*rect, *tint)),
                _ => None,
            }).expect("painted workspace options icon");
            assert_eq!(tint, theme.palette.text.with_alpha(0.7).0);
            assert_eq!(rect, Rect::new(well.max_x() - 23., 24., 16., 16.));
        }
    }

    #[test]
    fn header_items_stay_clear_of_the_horizontal_safe_area() {
        let header = layer_ui::HeaderLayout::painter_for_platform(layer_ui::Platform::Ios);
        let loc = Localizer::shared(layer_ui::UiLanguage::English);
        let model = HeaderModel { header: &header, loc: &loc, tabs: &[], workspaces: &[],
            platform: layer_ui::Platform::Ios, insets: [0.; 3], fullscreen: false, gallery_available: true, editing: false, has_options: true };
        let safe_area = ctk::EdgeInsets { top: 0., right: 40., bottom: 0., left: 72. };
        let chrome = WindowChromeState::default().with_insets(ctk::WindowInsets { safe_area, ..Default::default() });
        let metrics = CapyTheme::light_default().metrics;
        let bare = model.resolve(1376., WindowChromeState::default(), &metrics, None, WindowControlOrder::from_decoration_layout("").unwrap());
        let inset = model.resolve(1376., chrome, &metrics, None, WindowControlOrder::from_decoration_layout("").unwrap());
        let span = |geometry: &HeaderGeometry| geometry.items.iter().fold((f32::MAX, f32::MIN), |(lo, hi), item|
            (lo.min(item.bounds.x), hi.max(item.bounds.x + item.bounds.width)));
        assert!(span(&bare).0 < 72.);
        assert!(span(&inset).0 >= 72.);
        assert!(span(&inset).1 <= 1376. - 40.);
    }

    #[test]
    fn tool_group_marker_matches_native_content_bounds_and_foreground() {
        use crate::components::controls::ToolbarButton;
        let header = layer_ui::HeaderLayout::painter_for_platform(layer_ui::Platform::Gtk);
        let loc = Localizer::shared(layer_ui::UiLanguage::English);
        let model = || HeaderModel { header: &header, loc: &loc, tabs: &[], workspaces: &[],
            platform: layer_ui::Platform::Gtk, insets: [0.; 3], fullscreen: false, gallery_available: true, editing: false, has_options: true };
        let choice = layer_ui::canonical_tool_choice(layer_ui::ToolbarControl::Command { command: CommandId::Select });
        let items = [CanvasBarControlSpec {
            target: CanvasBarTarget::Menu(CanvasBarMenuId::Named(layer_ui::CanvasBarMenu::Copy)),
            icon: Some("copy"), icon_only: true, label: "Copy", name: "Copy", disabled_reason: None,
            separated: false, accent: false, checked: None, enabled: true,
        }, CanvasBarControlSpec::more("More")];
        let markers = |cmds: &[DrawCmd]| cmds.iter().filter_map(|cmd| match cmd {
            DrawCmd::Icon { rect, icon, tint, .. } if icon.as_str() == "layer-tool-group-symbolic" => Some((*rect, *tint)),
            _ => None,
        }).collect::<Vec<_>>();
        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            let ink = theme.palette.text.0;
            let frame = mounted::HeaderPaintFrame { viewport: [1440., 900.], theme, chrome: Default::default(),
                zen_effect: ctk_scene::EffectId::ROOT, want_inventory: false, system_status: Default::default(),
                window_control_order: WindowControlOrder::from_decoration_layout(":close").unwrap() };
            let mut geometry = model().resolve(frame.viewport[0], frame.chrome, &theme.metrics, None, frame.window_control_order);
            let select = header.entries().find(|e| e.item == HeaderItem::Tool { control: choice.control }).unwrap();
            let cell = crate::bounds_to_rect(geometry.items.iter().find(|p| p.id == select.id).unwrap().bounds);
            assert!(geometry.bars.iter().any(|bar| bar.items.contains(&select.id)));
            for padding in [0., 4.] {
                let cmds = mounted_workspace_header(&frame, model(), &geometry, None).0;
                let marker = Rect::new(cell.max_x() - 16. - padding, cell.max_y() - 16. - padding, 16., 16.);
                assert!(markers(&cmds).contains(&(marker, ink)), "Sketch header {marker:?}");
                geometry.bars.retain(|bar| !bar.items.contains(&select.id));
            }

            let mut inventory = Vec::new();
            let cmds = capture_cmds(frame.viewport, |ctx| {
                let colors = ColorPair::new(&Default::default(), 1.);
                for (y, state) in [(48., Interaction::SELECTED), (90., Interaction::DISABLED)] {
                    let rect = Rect::new(6., y, 36., 36.);
                    let tile = ToolbarButton { key: 0, rect, style: layer_ui::TileStyle::Small, state, drawer_source: None };
                    tile.paint(ctx, &theme, &choice, colors, |_, r, name| {
                        if name == Some("layer-tool-group-symbolic") { inventory.push(r); }
                    });
                }
                let size = measure_canvas_action_bar(&theme, None, &items);
                let bar = Rect::new(578., 818., size[0], size[1]);
                paint_canvas_action_bar(ctx, &theme, bar, None, &items,
                    |_, index, _| (Interaction::NONE, index as u64));
            });
            let tiles = [Rect::new(26., 68., 16., 16.), Rect::new(26., 110., 16., 16.)];
            assert_eq!(inventory, tiles);
            assert_eq!(markers(&cmds), [(tiles[0], ink), (tiles[1], ink), (Rect::new(598., 838., 16., 16.), ink)]);
        }
    }

    #[test]
    fn grouped_workspace_inventory_reports_the_choice_well_inside_the_bar() {
        let header = layer_ui::HeaderLayout::painter_for_platform(layer_ui::Platform::Gtk);
        let loc = Localizer::shared(layer_ui::UiLanguage::English);
        let workspaces = [layer_ui::WorkspaceChoice { id: "Sketch".into(), name: "Sketch".into() }];
        let model = HeaderModel { header: &header, loc: &loc, tabs: &[], workspaces: &workspaces,
            platform: layer_ui::Platform::Gtk, insets: [0.; 3], fullscreen: false, gallery_available: true, editing: false, has_options: false };
        let frame = mounted::HeaderPaintFrame {
            viewport: [1400., 800.], theme: CapyTheme::light_default(), chrome: Default::default(),
            zen_effect: ctk_scene::EffectId::ROOT, want_inventory: true, system_status: Default::default(),
            window_control_order: Default::default(),
        };
        let mut geometry = model.resolve(frame.viewport[0], frame.chrome, &CAPY_METRICS, None, frame.window_control_order);
        let item = header.entries().find(|e| e.item == HeaderItem::Workspaces).unwrap();
        let cell = crate::bounds_to_rect(geometry.items.iter().find(|i| i.id == item.id).unwrap().bounds);
        let bar = Rect::new(cell.x - 20., cell.y, cell.width + 20., cell.height);
        geometry.bars.push(layer_ui::HeaderBar { bounds: rect_to_bounds(bar), items: vec![item.id], overflow: None });
        let (cmds, receipt) = mounted_workspace_header(&frame, model, &geometry, None);
        let contrast_at = |at: Rect| cmds.iter().find_map(|cmd| match cmd {
            DrawCmd::GlassPanel { rect, contrast, .. } if *rect == at => Some(*contrast), _ => None });
        let well = Rect::new(cell.x, 14., cell.width, 36.);
        assert!(cmds.iter().any(|cmd| matches!(cmd, DrawCmd::GlassPanel { rect, radii, .. }
            if *rect == well && *radii == Radii::uniform(18.))));
        let rules = frame.theme.palette.header_glass.unwrap();
        assert_eq!((contrast_at(bar), contrast_at(well)), (Some(Some(rules.pill)), Some(Some(rules.switcher))));
        assert_eq!(receipt, Some(well));
    }

    #[test]
    fn window_control_discs_keep_the_gtk_icon_padding_at_every_bar_size() {
        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            for size in HeaderSize::ALL {
                let metrics = window_control_metrics(size);
                let cmds = capture_cmds([1200., 800.], |ctx| {
                    ctk::WindowControls { class_standard: crate::theme::CapyWindowControl::Standard,
                        class_close: crate::theme::CapyWindowControl::Close, metrics, viewport_width: 1200., chrome: Default::default() }
                        .paint_ordered(ctx, &theme, WindowControlOrder::RIGHT, |_, _, _| Interaction::NONE);
                });
                let buttons = metrics.buttons(1200., Default::default());
                let discs: Vec<_> = cmds.iter().filter_map(|cmd| match cmd {
                    DrawCmd::QuadSdf { rect, shape: ShapeKind::Circle, .. } => Some(*rect),
                    _ => None,
                }).collect();
                assert_eq!(discs.len(), buttons.len(), "{size:?}");
                for (disc, (_, button)) in discs.iter().zip(&buttons) {
                    assert_eq!([disc.width, disc.height], [24., 24.], "{size:?}");
                    assert_eq!([disc.x + 12., disc.y + 12.], [button.x + button.width * 0.5, button.y + button.height * 0.5], "{size:?}");
                }
            }
        }
    }

    #[test]
    fn workspace_switcher_nat_width_includes_options_and_scroller_cap_once() {
        let m = &CAPY_METRICS;
        let pad = m.spacing.pad_compact * 2.0;
        let gap = m.header_menu_bar_gap;
        assert_eq!(header_workspace_switcher_width([32.0, 34.0], true, m), m.header_workspaces_width);
        assert_eq!(header_workspace_switcher_width([60.0, 70.0, 80.0], true, m),
            pad + 60.0 + 70.0 + 80.0 + gap * 3.0 + HEADER_WORKSPACE_OPTIONS_WIDTH);
        assert_eq!(header_workspace_switcher_width([120.0; 5], true, m),
            pad + layer_ui::WORKSPACE_SWITCHER_MAX_CONTENT_WIDTH as f32 + gap + HEADER_WORKSPACE_OPTIONS_WIDTH);
    }

    #[test]
    fn document_tabs_paint_single_weight600_and_multi_with_idle_dividers_close_and_drag_offset() {
        let theme = CapyTheme::dark_default();
        let rect = Rect::new(100.0, 6.0, 600.0, 36.0);
        let single_tab = [layer_ui::DocumentTab { id: "1".into(), title: "Sketch".into(), active: true, modified: true, location: String::new(), width: 1920, height: 1080 }];
        let single_cmds = capture_cmds([1000.0, 600.0], |ctx| {
            paint_document_tabs(
                ctx,
                &theme,
                &DocumentTabsSpec { rect, gap: 0.0, tabs: &single_tab, compact: false, fallback_title: "Untitled", drag: None, dim: 1.0 },
                |_, _, _, _| (Interaction::default(), Interaction::default()),
            );
        });
        assert!(single_cmds.iter().any(|c| matches!(
            c,
            DrawCmd::TextRun(run) if run.text.as_ref() == "• Sketch · 1920 × 1080" && (run.font_weight - 600.0).abs() < 1.0
        )));

        let multi = [
            layer_ui::DocumentTab { id: "1".into(), title: "One".into(), active: true, modified: false, location: String::new(), width: 800, height: 600 },
            layer_ui::DocumentTab { id: "2".into(), title: "Two".into(), active: false, modified: false, location: String::new(), width: 800, height: 600 },
            layer_ui::DocumentTab { id: "3".into(), title: "Three".into(), active: false, modified: true, location: String::new(), width: 800, height: 600 },
        ];
        let mut close_count = 0usize;
        let mut tab_rects = Vec::new();
        let gap = HeaderSize::Small.gap();
        let multi_cmds = capture_cmds([1000.0, 600.0], |ctx| {
            paint_document_tabs(
                ctx,
                &theme,
                &DocumentTabsSpec { rect, gap, tabs: &multi, compact: false, fallback_title: "Untitled", drag: None, dim: 1.0 },
                |_, _, tab_r, close_r| {
                    tab_rects.push(tab_r);
                    if close_r.is_some() {
                        close_count += 1;
                    }
                    (Interaction::default(), Interaction::default())
                },
            );
        });
        assert_eq!(close_count, 3);
        assert_eq!(tab_rects.first().map(|r| r.x), Some(rect.x));
        assert!((tab_rects[2].max_x() - rect.max_x()).abs() < 0.01, "the tabs fill the strip: {tab_rects:?}");
        assert!(tab_rects.windows(2).all(|pair| (pair[1].x - pair[0].max_x() - gap).abs() < 0.01 && (pair[1].width - pair[0].width).abs() < 0.01),
            "equal tabs separated by the title bar's tile gap: {tab_rects:?}");
        assert_eq!(multi_cmds.iter().filter(|command| matches!(command,
            DrawCmd::Icon { icon, rect, tint, .. } if icon.as_str() == theme.metrics.icons.window_close
                && rect.width == 16.0 && rect.height == 16.0 && *tint == theme.palette.text.0)).count(), 3);
        let dividers: Vec<f32> = multi_cmds.iter().filter_map(|c| match c {
            DrawCmd::QuadSdf { rect: r, .. } if (r.width - 1.0).abs() < 0.01 && (r.height - 36.0 * 0.8).abs() < 0.5 => Some(r.x + 0.5),
            _ => None,
        }).collect();
        assert_eq!(dividers.len(), 1);
        assert!((dividers[0] - (tab_rects[1].max_x() + tab_rects[2].x) * 0.5).abs() < 0.01, "the idle divider sits in the gap's centre");

        let hovered_cmds = capture_cmds([1000.0, 600.0], |ctx| {
            paint_document_tabs(
                ctx,
                &theme,
                &DocumentTabsSpec { rect, gap, tabs: &multi, compact: false, fallback_title: "Untitled", drag: None, dim: 1.0 },
                |_, idx, _, _| {
                    let st = if idx == 1 { Interaction::HOVER } else { Interaction::default() };
                    (st, Interaction::default())
                },
            );
        });
        let hovered_dividers = hovered_cmds.iter().filter(|c| matches!(
            c,
            DrawCmd::QuadSdf { rect: r, .. } if (r.width - 1.0).abs() < 0.01
        )).count();
        assert_eq!(hovered_dividers, 0);
    }

    #[test]
    fn the_header_clock_renders_tabular_nums_inside_its_slot() {
        let theme = CapyTheme::dark_default();
        let clock_cmds = capture_cmds([800.0, 600.0], |ctx| {
            paint_header_clock(ctx, &theme, Rect::new(0.0, 0.0, 64.0, 36.0), "14:25");
        });
        assert!(clock_cmds.iter().any(|c| matches!(
            c,
            DrawCmd::TextRun(run) if run.text.as_ref() == "14:25" && run.tabular_nums
        )));
        let m = &theme.metrics;
        let width = header_clock_measured_width("12:58 AM", m);
        let fit = capture_cmds([800.0, 600.0], |ctx| paint_header_clock(ctx, &theme, Rect::new(0.0, 0.0, width, 36.0), "12:58 AM"));
        let tabular = with_shared_measurer(|cached| cached.measure(TextMeasureRequest::new("12:58 AM", TextStyle::new(m.typography.body.size)
            .with_weight(m.typography.body.weight).with_tabular_nums(true))).width);
        assert!(fit.iter().any(|c| matches!(c, DrawCmd::TextRun(run) if run.text.as_ref() == "12:58 AM"
            && run.rect.x == m.header_title_pad * 0.5 && run.rect.width >= tabular)),
            "the clock slot fits its tabular time inside GTK's 8 px padding without an ellipsis");
    }

    fn battery_scene(dpr: f32, size: HeaderSize, battery: Battery) -> ctk_scene::SceneTransaction {
        let theme = CapyTheme::dark_default();
        let rect = Rect::new(0.25, 0.5, size.tile(), size.tile());
        SceneAssembly::standalone([80.0, 80.0], dpr, layer_ui::CAPY_CORNER_CURVE, |ctx| {
            paint_battery_glyph(ctx, &theme, rect, battery, size.icon() as f32);
        })
    }

    fn battery_icons(tx: &ctk_scene::SceneTransaction) -> Vec<(&str, [f32; 4], Option<Rect>)> {
        tx.display_list.commands.iter().filter_map(|c| match c {
            DrawCmd::Icon { icon, tint, clip, .. } => Some((icon.as_str(), *tint, clip.and_then(|id| tx.clips.get(id)).map(|node| node.rect))),
            _ => None,
        }).collect()
    }

    #[test]
    fn the_charging_battery_cuts_its_bolt_out_of_the_outline_and_fill_without_a_number() {
        let palette = CapyTheme::dark_default().palette;
        let names = |battery| battery_icons(&battery_scene(2.0, HeaderSize::Small, battery)).into_iter().map(|(name, ..)| name.to_owned()).collect::<Vec<_>>();
        assert_eq!(names(Battery { percent: 82, charging: true, low: false }), ["battery-ring-charging", "battery-cap", "battery-level-charging", "battery-bolt"]);
        assert_eq!(names(Battery { percent: 82, charging: false, low: false }), ["battery-ring", "battery-cap", "battery-level"]);
        let tx = battery_scene(2.0, HeaderSize::Small, Battery { percent: 82, charging: true, low: false });
        assert!(!tx.display_list.commands.iter().any(|c| matches!(c, DrawCmd::TextRun(_))));
        let tint = |battery, name: &str| battery_icons(&battery_scene(2.0, HeaderSize::Small, battery)).into_iter().find(|(n, ..)| *n == name).map(|(_, tint, _)| tint);
        assert_eq!(tint(Battery { percent: 5, charging: true, low: true }, "battery-level-charging"), Some(palette.histogram_colors[1].0), "charging wins over low");
        assert_eq!(tint(Battery { percent: 5, charging: false, low: true }, "battery-level"), Some(palette.error.0));
        assert_eq!(tint(Battery { percent: 0, charging: false, low: true }, "battery-ring"), Some(palette.error.0), "an empty battery outlines itself in red");
        assert_eq!(tint(Battery { percent: 0, charging: false, low: true }, "battery-level"), None);
        for battery in [Battery { percent: 0, charging: false, low: true }, Battery { percent: 100, charging: true, low: false }] {
            assert_eq!(tint(battery, "battery-cap"), Some(palette.text.with_alpha(0.5).0), "the cap stays neutral");
        }
    }

    #[test]
    fn the_battery_level_fills_whole_device_pixels_from_one_pixel_up() {
        for dpr in [1.0f32, 2.0, 3.0] {
            for size in HeaderSize::ALL {
                let mut last = 0.0;
                for percent in 0..=100 {
                    let tx = battery_scene(dpr, size, Battery { percent, charging: false, low: false });
                    let icons = battery_icons(&tx);
                    let frame = tx.display_list.commands.iter().find_map(|c| match c { DrawCmd::Icon { rect, .. } => Some(*rect), _ => None }).unwrap();
                    for edge in [frame.x, frame.y, frame.max_x(), frame.max_y()] {
                        assert!(((edge * dpr) - (edge * dpr).round()).abs() < 1e-3, "{size:?} {dpr}x: the battery frame {frame:?} sits between pixels");
                    }
                    let clip = icons.iter().find(|(name, ..)| *name == "battery-level").map(|(.., clip)| clip.unwrap());
                    let px = clip.map_or(0.0, |clip| clip.width * dpr);
                    if let Some(clip) = clip {
                        let right = clip.max_x() * dpr;
                        assert!((right - right.round()).abs() < 1e-3, "{size:?} {dpr}x {percent}%: the level ends between pixels at {right}");
                    }
                    let level = 20.0 * (frame.width / 28.0);
                    let want = if percent == 0 { 0.0 } else { (level * dpr * percent as f32 / 100.0).round().max(1.0) };
                    let slack = if size == HeaderSize::Small { 0.02 } else { 0.51 };
                    assert!((px - want).abs() < slack && (percent == 0) == (px == 0.0), "{size:?} {dpr}x {percent}%: the level covers {px} device pixels, expected {want}");
                    assert!(px >= last, "{size:?} {dpr}x {percent}%: the level shrank");
                    last = px;
                }
            }
        }
        let width = |percent| battery_icons(&battery_scene(3.0, HeaderSize::Small, Battery { percent, charging: false, low: true }))
            .into_iter().find_map(|(name, _, clip)| (name == "battery-level").then(|| (clip.unwrap().width * 3.0).round()));
        assert_eq!([1, 5, 10].map(width), [Some(1.0), Some(3.0), Some(6.0)], "1%, 5% and 10% stay apart on a 3x screen");
    }

    #[test]
    fn canvas_action_bar_and_stacked_notices_render_glass_tiles_separators_and_actions() {
        let theme = CapyTheme::dark_default();
        let items = [
            CanvasBarControlSpec {
                target: CanvasBarTarget::Command(CommandId::TransformFlipHorizontal), label: "Flip", name: "Flip", disabled_reason: None,
                icon: Some("flip-horizontal"), icon_only: true, separated: false, accent: false,
                checked: Some(true), enabled: true,
            },
            CanvasBarControlSpec {
                target: CanvasBarTarget::Command(CommandId::ApplyTransform), label: "Apply", name: "Apply", disabled_reason: None,
                icon: None, icon_only: false, separated: true, accent: true, checked: None, enabled: true,
            },
        ];
        with_shared_measurer(|measurer| { measurer.fonts().wait_until_ready(); measurer.sync_fonts(); });
        let mut label = items[1];
        label.label = "iiiiiiiiii";
        let narrow = measure_canvas_action_bar(&theme, None, &[label]);
        label.label = "WWWWWWWWWW";
        assert!(measure_canvas_action_bar(&theme, None, &[label])[0] > narrow[0]);
        let size = measure_canvas_action_bar(&theme, Some("Transform"), &items);
        assert_eq!(size[1], 36.0);
        assert!(size[0] > 100.0);
        let caption = |width| fitted_canvas_bar_caption(&theme, "Selection 3", width);
        assert_eq!([caption(400.0), caption(20.0)], ["Selection 3", ""]);
        let short = caption(70.0);
        assert!(short.starts_with("Se") && short.ends_with('…') && canvas_bar_caption_width(&theme, Some(&short)) <= 70.0, "{short}");
        let bar_rect = Rect::new(200.0, 500.0, size[0], size[1]);
        let mut notice_r = Rect::ZERO;
        let mut err_r = Rect::ZERO;
        let mut restart_r = Rect::ZERO;
        let cmds = capture_cmds([1000.0, 600.0], |ctx| {
            paint_canvas_action_bar(
                ctx,
                &theme,
                bar_rect,
                Some("Transform"),
                &items,
                |_, index, _| (Interaction::default(), index as u64),
            );
            let base_p = NoticePlacement::resolve(
                [1000.0, 600.0],
                layer_ui::Bounds { x: 0.0, y: 48.0, width: 1000.0, height: 552.0 },
                layer_ui::Bounds::default(),
                &[],
            )
            .above(Some(layer_ui::Bounds { x: bar_rect.x, y: bar_rect.y, width: bar_rect.width, height: bar_rect.height }));
            let actions = [NoticeActionSpec { label: "New Paint Layer", accent: true, enabled: true }];
            notice_r = paint_status_banner(ctx, &theme, StatusBanner { message: "Layer is locked", actions: &actions, error: false },
                base_p, |_, _, _| Interaction::HOVER);
            let err_p = base_p.above_notice(Some(crate::rect_to_bounds(notice_r)));
            let restart = [NoticeActionSpec { label: "Restart Canvas", accent: true, enabled: true }];
            err_r = paint_status_banner(ctx, &theme, StatusBanner { message: "GPU device lost", actions: &restart, error: true },
                err_p, |_, _, rect| { restart_r = rect; Interaction::default() });
        });
        assert!(cmds.iter().any(|c| matches!(c, DrawCmd::GlassPanel { .. })));
        assert!(cmds.iter().any(|c| matches!(c, DrawCmd::ShadowSdf { .. })));
        assert!(cmds.iter().any(|c| matches!(c, DrawCmd::Icon { icon, .. } if icon.as_str() == "flip-horizontal")));
        assert!(cmds.iter().any(|c| matches!(c, DrawCmd::QuadSdf { rect: r, .. } if (r.width - 1.0).abs() < 0.01 && r.height == layer_ui::DIVIDER_LENGTH)));
        assert!(notice_r.max_y() <= bar_rect.y - NoticePlacement::MARGIN + 1.0);
        assert!(err_r.max_y() <= notice_r.y - NoticePlacement::MARGIN + 1.0);
        assert!(!restart_r.is_empty());
    }

    #[test]
    fn a_notice_with_a_reason_on_its_second_line_shows_both_lines() {
        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            let placement = NoticePlacement::resolve([1000.0, 600.0], layer_ui::Bounds { x: 0.0, y: 0.0, width: 1000.0, height: 600.0 }, layer_ui::Bounds::default(), &[])
                .above(None);
            let line = theme.metrics.typography.body.line_height;
            let one = layout_canvas_notice(&theme, "Could not export the image.", std::iter::empty(), placement);
            let two = layout_canvas_notice(&theme, "Could not export the image.\nToo large for this device's available memory", std::iter::empty(), placement);
            assert_eq!(one.max_lines, 1);
            assert!(two.max_lines >= 2);
            assert!(two.text_rect.height >= 2.0 * line - 0.5, "{} < two lines of {line}", two.text_rect.height);
        }
    }

    #[test]
    fn floating_bar_word_menus_and_text_checks_measure_only_what_they_draw() {
        let loc = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
        let choice = |segmented: bool, icon: &'static str| layer_ui::ToolOption::Choice {
            id: "blend", label: "Blend".into(), segmented, labeled: true,
            columns: None, beside: None, before: None, heading: None, reset: None,
            items: ["Normal", "Multiply"].into_iter().enumerate().map(|(i, label)| layer_ui::ToolSetItem {
                enabled: true, disabled_reason: None, tooltip: None, label: label.into(), icon,
                action: layer_ui::UiAction::Invoke { command: CommandId::Select }, tap_action: None,
                selected: i == 0, preview: None, changed: false,
            }).collect(),
        };
        let action = |checkable: bool| layer_ui::ToolOption::Action {
            state: layer_ui::CommandState {
                id: CommandId::Select, checkable, icon: None, label: "Center on clicks".into(), enabled: true,
                disabled_reason: None, selected: true, shortcut: String::new(), tooltip: String::new(), bindings: Vec::new(),
            },
            checkable,
            menu: None,
        };
        let item = |option, icon| {
            let mut item = CanvasBarItem::plain(option, "".into());
            item.icon = icon;
            item.setting = Some(layer_ui::CanvasBarSetting {
                id: "blend".into(), face: layer_ui::CanvasBarFace::ChoiceWord, row: layer_ui::CanvasBarRow::Bottom, dot_roles: Vec::new(),
            });
            item
        };
        let measure = |option: &layer_ui::ToolOption, icon, toolbar, theme: &CapyTheme| measure_option_width(&OptionWidthSpec {
            option, face: Some(layer_ui::CanvasBarFace::ChoiceWord), icon, icon_only: false, label: "",
            has_setting: true, has_menu: false, lone_slider: false, toolbar, tile_size: CANVAS_BAR_HEIGHT, lane_height: CANVAS_BAR_HEIGHT,
        }, theme, &loc);
        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            let icon_w = theme.metrics.icon.md + theme.metrics.spacing.md;
            let plain_menu = settings_item_width(&item(choice(false, ""), None), &theme, &loc, false);
            assert_eq!(settings_item_width(&item(choice(false, "blend-multiply"), None), &theme, &loc, false), plain_menu);
            assert_eq!(settings_item_width(&item(choice(false, "blend-multiply"), Some("blend-multiply")), &theme, &loc, false), plain_menu);
            assert_eq!(
                settings_item_width(&item(choice(true, "blend-multiply"), None), &theme, &loc, false),
                (settings_item_width(&item(choice(true, ""), None), &theme, &loc, false) + icon_w).ceil(),
                "a menu that shows its item's icon reserves room for it",
            );
            let text_action = settings_item_width(&item(action(false), None), &theme, &loc, false);
            assert_eq!(settings_item_width(&item(action(true), None), &theme, &loc, false), text_action);

            assert_eq!(measure(&choice(false, "blend-multiply"), None, true, &theme), (measure(&choice(false, ""), None, true, &theme) + icon_w).ceil());
            assert_eq!(measure(&action(true), None, true, &theme), (measure(&action(false), None, true, &theme) + theme.metrics.control_height).ceil());
        }
    }

    #[test]
    fn title_bar_divider_starts_on_the_slot_centre_pixel() {
        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            let m = theme.metrics;
            for slot in [Rect::new(100.0, 4.0, 8.0, 36.0), Rect::new(57.0, 6.0, 9.0, 48.0)] {
                let cmds = capture_cmds([200.0, 80.0], |ctx| { paint_header_divider(ctx, &theme, slot); });
                let line = cmds.iter().find_map(|c| match c { DrawCmd::QuadSdf { rect, .. } => Some(*rect), _ => None }).expect("divider");
                assert_eq!(line, Rect::new((slot.x + slot.width * 0.5).floor(), slot.y + m.header_divider_inset, m.spacing.separator,
                    slot.height - 2.0 * m.header_divider_inset), "{slot:?}");
            }
        }
    }

    #[test]
    fn tone_strip_and_range_settings_bar_measurement_and_painting() {
        let loc = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
        let mut ctrls = layer_ui::TonalOptions { tone: 7, ..Default::default() }.controls(&loc);
        ctrls.truncate(2);
        let base_bounds: [layer_ui::ToolSetting; 2] = ctrls.try_into().unwrap();
        let mk_bounds = |min: f64, max: f64, unit: &'static str| {
            let mut b = base_bounds.clone();
            for field in &mut b {
                field.numeric = layer_ui::NumericControl::number(min, max, 0.1, 1).unit(unit);
            }
            b
        };
        let mk_item = |id: &str, face, option, label: &str| {
            let mut item = CanvasBarItem::plain(option, label.into());
            item.icon_only = matches!(face, layer_ui::CanvasBarFace::ToneStrip);
            item.setting = Some(layer_ui::CanvasBarSetting {
                id: id.into(),
                face,
                row: layer_ui::CanvasBarRow::Bottom,
                dot_roles: Vec::new(),
            });
            item
        };
        let short_range = mk_item(
            "tonal",
            layer_ui::CanvasBarFace::ScalarName,
            layer_ui::ToolOption::Range {
                id: "tonal",
                label: "Range".into(),
                bounds: mk_bounds(0.0, 1.0, ""),
            },
            "Range",
        );
        let wide_range = mk_item(
            "tonal",
            layer_ui::CanvasBarFace::ScalarName,
            layer_ui::ToolOption::Range {
                id: "tonal",
                label: "Range".into(),
                bounds: mk_bounds(-12.0, 12.0, " stops"),
            },
            "Range",
        );

        let icons = ["tonal-shadows", "tonal-mid-shadows", "tonal-midtones", "tonal-mid-highlights", "tonal-highlights", "tonal-bright-hdr", "tonal-custom"];
        let mk_tones = |count: usize| {
            let items = icons[..count].iter().enumerate().map(|(i, &icon)| layer_ui::ToolSetItem {
                label: icon.into(),
                icon,
                selected: i == 2,
                enabled: true,
                disabled_reason: None,
                tooltip: None,
                action: layer_ui::UiAction::Invoke { command: CommandId::TonalSelect },
                tap_action: None,
                preview: None,
                changed: false,
            }).collect();
            mk_item(
                "tonal-tones",
                layer_ui::CanvasBarFace::ToneStrip,
                layer_ui::ToolOption::Choice {
                    id: "tonal-tones",
                    label: "Tones".into(),
                    segmented: true,
                    labeled: true,
                    columns: None,
                    beside: None,
                    before: None,
                    heading: None,
                    reset: None,
                    items,
                },
                "Tones",
            )
        };

        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            let narrow_w = settings_item_width(&short_range, &theme, &loc, false);
            let wide_w = settings_item_width(&wide_range, &theme, &loc, false);
            assert!(wide_w > narrow_w, "range width follows width_samples(false): {wide_w} <= {narrow_w}");

            let w6 = settings_item_width(&mk_tones(6), &theme, &loc, false);
            let w7 = settings_item_width(&mk_tones(7), &theme, &loc, false);
            assert!(w7 > w6, "HDR 7-tone strip is wider than SDR 6-tone strip");

            let slot = Rect::new(20.0, 20.0, w7, CANVAS_BAR_HEIGHT);
            let rects = canvas_bar_tone_rects(slot, 7, &theme);
            assert_eq!(rects.len(), 7);
            for pair in rects.windows(2) {
                assert!(pair[1].x >= pair[0].max_x() + TONE_SWATCH_GAP - 0.01);
            }
            let cmds = capture_cmds([400.0, 80.0], |ctx| {
                for (i, (&icon, rect)) in icons.iter().zip(&rects).enumerate() {
                    let state = Interaction::default().with(Interaction::SELECTED, i == 2);
                    paint_canvas_bar_tone_swatch(ctx, &theme, *rect, icon, state);
                }
            });
            assert!(cmds.iter().any(|c| matches!(c, DrawCmd::Icon { icon, .. } if icon.as_str() == "tonal-bright-hdr")));
            assert!(cmds.iter().any(|c| matches!(c, DrawCmd::Icon { icon, .. } if icon.as_str() == "tonal-custom")));
            assert!(cmds.iter().any(|c| matches!(c, DrawCmd::QuadSdf { border_width, border_color, .. } if *border_width == theme.metrics.border.emphasis && *border_color == theme.palette.accent.0)));
        }
    }

    #[test]
    fn canvas_bars_draw_the_workspace_switcher_surface_in_light_dark_high_contrast_and_off() {
        let mut themes = Vec::new();
        for base in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            themes.extend([base, base.with_high_contrast(true)]);
        }
        for variant in [layer_ui::Theme::Light, layer_ui::Theme::Dark] {
            let pal = layer_ui::Settings { transparency: layer_ui::Transparency::Off, ..Default::default() }
                .palette(variant, layer_ui::Platform::Gtk, None);
            let off = CapyTheme::from_palette(&pal, variant == layer_ui::Theme::Dark);
            themes.extend([off, off.with_high_contrast(true)]);
        }
        for bar in [Rect::new(40.0, 20.0, 220.0, CANVAS_BAR_HEIGHT), Rect::new(40.0, 20.0, 320.0, 2.0 * CANVAS_BAR_HEIGHT + CANVAS_BAR_GAP)] {
            for theme in &themes {
                let bar_cmds = capture_cmds([400.0, 120.0], |ctx| paint_canvas_bar_surface(ctx, theme, bar));
                let switcher_cmds = capture_cmds([400.0, 120.0], |ctx| {
                    header_pill(ctx, theme, CapySurface::HeaderWorkspaces, bar, Radii::uniform(CANVAS_BAR_HEIGHT * 0.5));
                });
                let label = format!("{bar:?} dark={} hc={} glass={}", theme.palette.dark, theme.high_contrast, theme.palette.header_glass.is_some());
                assert!(!bar_cmds.is_empty(), "{label}");
                assert!(!bar_cmds.iter().any(|c| matches!(c, DrawCmd::ShadowSdf { color, .. } if color[3] > 0.0)), "{label} has no drop shadow");
                assert_eq!(bar_cmds, switcher_cmds, "{label}");
            }
        }
    }

    #[test]
    fn tablet_header_respects_top_safe_area_inset_without_changing_desktop() {
        let header = layer_ui::HeaderLayout::painter_for_platform(layer_ui::Platform::Android);
        let loc = Localizer::shared(layer_ui::UiLanguage::English);
        let workspaces = [layer_ui::WorkspaceChoice { id: "Sketch".into(), name: "Sketch".into() }];
        let model = HeaderModel {
            header: &header,
            loc: &loc,
            tabs: &[],
            workspaces: &workspaces,
            platform: layer_ui::Platform::Android,
            insets: [0.; 3],
            fullscreen: false,
            gallery_available: true,
            editing: false,
            has_options: false,
        };
        let desktop_chrome = WindowChromeState::default();
        let mut tablet_chrome = WindowChromeState::default();
        tablet_chrome.insets.system_bars.top = 28.0;

        let base = model.resolve(1200.0, desktop_chrome, &CAPY_METRICS, None, WindowControlOrder::default());
        let shifted = model.resolve(1200.0, tablet_chrome, &CAPY_METRICS, None, WindowControlOrder::default());

        assert_eq!(base.top_inset, 0.0);
        assert_eq!(shifted.top_inset, 28.0);
        assert_eq!(base.total_height(), base.size.height());
        assert_eq!(shifted.total_height(), base.size.height() + 28.0);
        assert_eq!(header_measured_height(&base, desktop_chrome), base.total_height());
        assert_eq!(header_measured_height(&shifted, tablet_chrome), shifted.total_height());
        assert!(!base.items.is_empty());
        assert_eq!(base.items.len(), shifted.items.len());
        for (a, b) in base.items.iter().zip(&shifted.items) {
            assert_eq!(b.bounds.y, a.bounds.y + 28.0);
        }
        assert_eq!(shifted.zen_button.y, base.zen_button.y + 28.0);
        for (a, b) in base.bars.iter().zip(&shifted.bars) {
            assert_eq!(b.bounds.y, a.bounds.y + 28.0);
        }
    }

    #[test]
    fn title_bar_menu_labels_and_compact_workspaces_keep_concentric_end_insets() {
        let theme = CapyTheme::light_default();
        with_shared_measurer(|measure| {
            measure.fonts().wait_until_ready();
            measure.sync_fonts();
        });
        let loc = Localizer::shared(layer_ui::UiLanguage::English);
        let workspaces = [
            layer_ui::WorkspaceChoice { id: "Sketch".into(), name: "Sketch".into() },
            layer_ui::WorkspaceChoice { id: "Paint".into(), name: "Paint".into() },
            layer_ui::WorkspaceChoice { id: "Vector".into(), name: "Vector".into() },
        ];
        let mut small_menu_widths = Vec::new();
        let mut small_compact_inner = 0.0_f32;
        for size in [layer_ui::HeaderSize::Small, layer_ui::HeaderSize::Medium, layer_ui::HeaderSize::Large] {
            let mut header = layer_ui::HeaderLayout::default();
            header.size = size;
            let menu_id = header.entries().find(|e| e.item == layer_ui::HeaderItem::MenuLabels).unwrap().id;
            let model = HeaderModel {
                header: &header,
                loc: &loc,
                tabs: &[],
                workspaces: &workspaces,
                platform: layer_ui::Platform::Gtk,
                insets: [0.; 3],
                fullscreen: false,
                gallery_available: true,
                editing: false,
                has_options: false,
            };
            let resolved = model.resolve(1600.0, WindowChromeState::default(), &CAPY_METRICS, None, WindowControlOrder::default());
            assert!(!resolved.compact.contains(&menu_id), "{size:?} menu labels stay uncollapsed");
            let menu_rect = crate::bounds_to_rect(resolved.items.iter().find(|m| m.id == menu_id).unwrap().bounds);
            let outer_r = menu_rect.height * 0.5;
            let mut item_rects = Vec::new();
            let _ = capture_cmds([1600.0, 120.0], |ctx| {
                paint_header_menu_bar(ctx, &theme, menu_rect, None, &loc, None, |_, _, _, r| {
                    item_rects.push(r);
                    Interaction::NONE
                });
            });
            assert_eq!(item_rects.len(), ApplicationMenu::ALL.len());
            let first = item_rects[0];
            let last = *item_rects.last().unwrap();
            let left_gap = first.x - menu_rect.x;
            let right_gap = menu_rect.max_x() - last.max_x();
            let top_gap = first.y - menu_rect.y;
            let bottom_gap = menu_rect.max_y() - first.max_y();
            let inner_r = theme.metrics.radius.control.min(first.height * 0.5);
            assert!((left_gap - top_gap).abs() < 0.01, "{size:?} menu left {left_gap} != top {top_gap}");
            assert!((right_gap - bottom_gap).abs() < 0.01, "{size:?} menu right {right_gap} != bottom {bottom_gap}");
            assert!((outer_r - (inner_r + left_gap)).abs() < 0.01, "{size:?} menu outer {outer_r} != {inner_r} + {left_gap}");
            if size == layer_ui::HeaderSize::Small {
                small_menu_widths = item_rects.iter().map(|r| r.width).collect();
            } else {
                for (i, r) in item_rects.iter().enumerate() {
                    assert!(
                        (r.width - small_menu_widths[i]).abs() < 0.01,
                        "{size:?} menu label {i} squeezed from {} to {}",
                        small_menu_widths[i],
                        r.width,
                    );
                }
            }

            let mut crowded = layer_ui::HeaderLayout::default();
            crowded.size = size;
            let tool = layer_ui::HeaderItem::Tool { control: layer_ui::ToolbarControl::Command { command: CommandId::DrawingBrush } };
            crowded.add(layer_ui::HeaderZone::Right, None, &[tool; 6]).unwrap();
            let ws_id = crowded.entries().find(|e| e.item == layer_ui::HeaderItem::Workspaces).unwrap().id;
            let ws_model = HeaderModel { header: &crowded, ..model };
            let ws_resolved = ws_model.resolve(720.0, WindowChromeState::default(), &CAPY_METRICS, None, WindowControlOrder::default());
            assert!(ws_resolved.compact.contains(&ws_id), "{size:?} workspaces compacted");
            let ws_rect = crate::bounds_to_rect(ws_resolved.items.iter().find(|m| m.id == ws_id).unwrap().bounds);
            let ws_outer_r = ws_rect.height * 0.5;
            let mut compact_rect = None;
            let _ = capture_cmds([600.0, 120.0], |ctx| {
                paint_workspace_switcher(
                    ctx,
                    &theme,
                    &WorkspaceSwitcherSpec {
                        rect: ws_rect,
                        compact: true,
                        choices: &workspaces,
                        active_idx: Some(0),
                        ready: true,
                        fallback_title: "Workspaces",
                        has_options: false,
                        inherited_ink: None,
                    },
                    |_, target, r| {
                        if target == WorkspaceSwitcherTarget::Compact {
                            compact_rect = Some(r);
                        }
                        Interaction::NONE
                    },
                );
            });
            let compact_rect = compact_rect.expect("compact switcher pill");
            let ws_left = compact_rect.x - ws_rect.x;
            let ws_right = ws_rect.max_x() - compact_rect.max_x();
            let ws_top = compact_rect.y - ws_rect.y;
            let ws_bottom = ws_rect.max_y() - compact_rect.max_y();
            let ws_inner_r = theme.metrics.radius.control.min(compact_rect.height * 0.5);
            assert!((ws_left - ws_top).abs() < 0.01, "{size:?} compact ws left {ws_left} != top {ws_top}");
            assert!((ws_right - ws_bottom).abs() < 0.01, "{size:?} compact ws right {ws_right} != bottom {ws_bottom}");
            assert!((ws_outer_r - (ws_inner_r + ws_left)).abs() < 0.01, "{size:?} compact ws outer {ws_outer_r} != {ws_inner_r} + {ws_left}");
            if size == layer_ui::HeaderSize::Small {
                small_compact_inner = compact_rect.width;
            } else {
                assert!(
                    (compact_rect.width - small_compact_inner).abs() < 0.01,
                    "{size:?} compact ws inner width shrank from {small_compact_inner} to {}",
                    compact_rect.width,
                );
            }
        }
    }

    #[test]
    fn canvas_bar_control_rect_centers_control_in_slot() {
        let theme = CapyTheme::light_default();
        let slot = Rect::new(81.0, 843.0, 212.0, CANVAS_BAR_HEIGHT);
        assert_eq!(canvas_bar_control_rect(slot, &theme), Rect::new(slot.x + 5.0, slot.y + 5.0, slot.width - 10.0, 26.0));
    }

    #[test]
    fn match_picture_prompts_fit_whole_in_every_language_at_412_and_360() {
        use ctk_scene::DrawCmd;
        use layer_ui::{
            Bounds, CanvasBarContext, CanvasBarItem, CanvasBarKind, CanvasBarPlacement,
            CanvasBarView, CommandId, CommandState, Localizer, MessageId, ToolOption, UiLanguage,
        };
        let theme = CapyTheme::light_default();
        let plain = [
            MessageId::TOOL_PERSPECTIVE_MATCH_FIRST,
            MessageId::TOOL_PERSPECTIVE_MATCH_SECOND,
            MessageId::TOOL_PERSPECTIVE_MATCH_OTHER_SIDE,
            MessageId::TOOL_PERSPECTIVE_MATCH_UPRIGHTS,
            MessageId::TOOL_PERSPECTIVE_MATCH_DONE,
            MessageId::TOOL_PERSPECTIVE_MARK_SQUARE_PROMPT,
            MessageId::TOOL_PERSPECTIVE_ADD_POINT_PROMPT,
            MessageId::TOOL_PERSPECTIVE_ADD_LINE_PROMPT,
        ];
        let named = [
            MessageId::TOOL_PERSPECTIVE_MATCH_DIRECTION_FIRST,
            MessageId::TOOL_PERSPECTIVE_MATCH_DIRECTION_SECOND,
        ];
        let dir_ids = [
            MessageId::TOOL_PERSPECTIVE_LEFT,
            MessageId::TOOL_PERSPECTIVE_RIGHT,
            MessageId::TOOL_PERSPECTIVE_UPRIGHT,
        ];
        let button = |id: CommandId, label: std::sync::Arc<str>, icon: Option<&'static str>, accent: bool| {
            let state = CommandState {
                id,
                label: label.clone(),
                icon,
                enabled: true,
                checkable: false,
                selected: false,
                disabled_reason: None,
                shortcut: String::new(),
                tooltip: String::new(),
                bindings: Vec::new(),
            };
            let mut item = CanvasBarItem::plain(ToolOption::Action { state, checkable: false, menu: None }, label);
            item.accent = accent;
            item.icon = icon;
            item
        };
        let mut cases = Vec::new();
        for lang in UiLanguage::ALL {
            let loc = Localizer::shared(lang);
            let cancel_text = loc.text(MessageId::TOOLBAR_CANCEL);
            let done_text = loc.text(MessageId::COMMON_DONE);
            let mut prompts: Vec<String> = plain.iter().map(|&id| loc.text(id).to_string()).collect();
            for &id in &named {
                for &dir in &dir_ids {
                    let dir_name = loc.text(dir);
                    let mut args = layer_ui::FluentArgs::new();
                    args.set("name", dir_name.as_ref());
                    prompts.push(loc.format(id, &args));
                }
            }
            for s in prompts.iter().map(String::as_str).chain([cancel_text.as_ref(), done_text.as_ref()]) {
                let _ = measure_text_style(s, theme.metrics.typography.label, None, Some(1));
            }
            cases.push((lang, loc, cancel_text, done_text, prompts));
        }
        with_shared_measurer(|measurer| {
            measurer.fonts().wait_idle();
            measurer.sync_fonts();
        });
        assert!(
            measure_text_style("WWWWWWWWWW", theme.metrics.typography.label, None, Some(1))[0]
                > measure_text_style("iiiiiiiiii", theme.metrics.typography.label, None, Some(1))[0]
        );
        let mut failures = Vec::new();
        for (lang, loc, cancel_text, done_text, prompts) in &cases {
            for prompt in prompts {
                let bar = CanvasBarView {
                    context: CanvasBarContext { generation: 1, kind: CanvasBarKind::Picker },
                    key: None,
                    mode: layer_ui::BarMode::Standard,
                    label: Some(prompt.as_str().into()),
                    items: Vec::new(),
                    entries: Vec::new(),
                    completion: vec![
                        button(CommandId::CancelTransform, cancel_text.clone(), Some("close"), false),
                        button(CommandId::ApplyTransform, done_text.clone(), Some("check"), true),
                    ],
                    resettable: false,
                    placement: CanvasBarPlacement::BottomEdge,
                    anchor: None,
                };
                let measure = canvas_bar_measure(&bar, &theme, loc);
                assert_eq!(measure.more, 0.0, "{lang:?} prompt bar has no More slot");
                let desired_w = measure.label + measure.gap
                    + measure.completion.iter().map(|w| w + measure.gap).sum::<f32>();
                for viewport_w in [412.0f32, 360.0] {
                    let area = Bounds { x: 0.0, y: 0.0, width: viewport_w, height: 800.0 };
                    let (placed, _) = layer_ui::place_canvas_bar(
                        area, &[], None, [desired_w, CANVAS_BAR_HEIGHT], CanvasBarPlacement::BottomEdge,
                    );
                    let mut specs = canvas_bar_controls(&bar, 0, None);
                    let (natural_w, scale, collapsed) = fit_canvas_action_bar(&theme, placed.width, bar.label.as_deref(), &mut specs);
                    if (scale - 1.0).abs() >= 1e-5 || natural_w > placed.width {
                        failures.push(format!(
                            "{lang:?} at {viewport_w}px: {prompt:?} overflowed ({natural_w} > {})",
                            placed.width
                        ));
                        continue;
                    }
                    let rect = Rect::new(placed.x, 0.0, placed.width, CANVAS_BAR_HEIGHT);
                    let cmds = capture_cmds([viewport_w, 60.0], |ctx| {
                        paint_canvas_action_bar(ctx, &theme, rect, bar.label.as_deref(), &canvas_bar_controls(&bar, 0, None), |_, idx, _| (Interaction::NONE, idx as u64));
                    });
                    let mut saw_prompt = false;
                    let mut saw_close_icon = false;
                    let mut saw_check_icon = false;
                    let mut saw_cancel_text = false;
                    let mut saw_done_text = false;
                    for cmd in &cmds {
                        match cmd {
                            DrawCmd::TextRun(run) => {
                                let real_w = with_shared_measurer(|m| {
                                    let req = TextMeasureRequest::new(&run.text, run.style()).with_max_lines(Some(1));
                                    m.measure(req).width
                                });
                                if real_w > run.rect.width + 0.5 {
                                    failures.push(format!(
                                        "{lang:?} at {viewport_w}px (prompt {prompt:?}): {:?} real font width {real_w:.1} > rect {:.1}",
                                        run.text, run.rect.width
                                    ));
                                }
                                if run.text.as_ref() == prompt.as_str() { saw_prompt = true; }
                                if run.text.as_ref() == cancel_text.as_ref() { saw_cancel_text = true; }
                                if run.text.as_ref() == done_text.as_ref() { saw_done_text = true; }
                            }
                            DrawCmd::Icon { icon, .. } => {
                                if icon.as_ref() == "close" { saw_close_icon = true; }
                                if icon.as_ref() == "check" { saw_check_icon = true; }
                            }
                            _ => {}
                        }
                    }
                    if !saw_prompt {
                        failures.push(format!("{lang:?} at {viewport_w}px: missing prompt {prompt:?}"));
                    }
                    if collapsed {
                        if !saw_close_icon || !saw_check_icon || saw_cancel_text || saw_done_text {
                            failures.push(format!("{lang:?} at {viewport_w}px: expected icon-only Cancel/Done for {prompt:?}"));
                        }
                    } else if !saw_cancel_text || !saw_done_text {
                        failures.push(format!("{lang:?} at {viewport_w}px: expected text Cancel/Done for {prompt:?}"));
                    }
                }
            }
        }
        assert!(failures.is_empty(), "Prompt fit failures ({}):\n{}", failures.len(), failures.join("\n"));
    }
}

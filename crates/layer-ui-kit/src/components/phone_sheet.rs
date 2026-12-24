use ctk::{Border, Interaction, PaintCtx, hash_key, with_shared_measurer};
use ctk_scene::{
    CornerCurve, GlassMode, Radii, Rect, TextAlign, TextMeasureRequest, TextStyle, TextTruncate,
    TransformId,
};
use layer_ui::{
    CanvasBarView, Edge, PhoneGridInsertPreview, PhoneLayout, PhoneSheetPolicy, PhoneTileKind,
    PhoneTileView, ToolbarControl,
};

use super::controls::{
    ColorPair, ControlGlyph, TileButton, TileSurface, paint_canvas_bar_button_radii, paint_separator, tile_radii,
};
use super::header::{
    BAR_CLEARANCE, CANVAS_BAR_GAP, CANVAS_BAR_HEIGHT_PX, CANVAS_BAR_TEXT_PAD_X,
    CanvasBarControlSpec, canvas_bar_button_radii, canvas_bar_control_rect,
    canvas_bar_fitted_footer_controls, paint_canvas_bar_surface,
};
use super::surface::{dock_panel_shell, header_pill};
use crate::theme::{CAPY_METRICS, CapySeparator, CapySurface, CapyTheme, bounds_to_rect};

pub const EDGE_SHEET_GRIP_LENGTH: f32 = 32.0;
pub const EDGE_SHEET_GRIP_THICKNESS: f32 = 3.0;
pub const EDGE_SHEET_GRIP_INSET: f32 = 4.0;
pub const EDGE_SHEET_GRIP_HIT_DEPTH: f32 = 18.0;
pub const EDGE_SHEET_GRIP_HIT_SPAN_MIN: f32 = 72.0;
pub const EDGE_SHEET_GRIP_HIT_SPAN_MAX: f32 = 128.0;
pub const EDGE_SHEET_GRIP_ALPHA: f32 = 0.32;
pub const EDGE_SHEET_FILTER_FOOTER_HEIGHT: f32 = 48.0;
pub const MIN_INSERT_TOOLS_FORM_HEIGHT: f32 = 140.0;
pub const MIN_INSERT_TOOLS_FORM_WIDTH: f32 = 200.0;
const MIN_PREVIEW_TILE_SIZE: f32 = 16.0;
const ALERT_MIN_WIDTH: f32 = 240.0;
const ALERT_MIN_HEIGHT: f32 = 120.0;
const ALERT_MIN_INNER_WIDTH: f32 = 80.0;
const PAGER_MIN_STRIDE_PORTRAIT: f32 = 160.0;
const PAGER_MIN_STRIDE_LANDSCAPE: f32 = 120.0;

pub const WORKSPACE_NAME_BAR_HEIGHT: f32 = CANVAS_BAR_HEIGHT_PX;
const WORKSPACE_NAME_BAR_MIN_WIDTH: f32 = 96.0;
const CAPY_ICON_RATIO: f32 = 440.0 / 512.0;

pub const fn edge_sheet_axis_sign(edge: Edge) -> (usize, f32) {
    match edge {
        Edge::Bottom => (1, -1.0),
        Edge::Top => (1, 1.0),
        Edge::Right => (0, -1.0),
        Edge::Left => (0, 1.0),
    }
}

pub fn edge_sheet_scroll_parent(policy: &PhoneSheetPolicy, revision: u64) -> Option<ctk::ScrollParentDecl> {
    if !policy.show_grip || policy.layout.full_page {
        return None;
    }
    let (axis, sign) = edge_sheet_axis_sign(policy.edge);
    let axis = if axis == 0 { ctk::GestureAxis::Horizontal } else { ctk::GestureAxis::Vertical };
    Some(ctk::ScrollParentDecl { axis, sign, revision })
}

pub const fn edge_sheet_slide_offset(edge: Edge, closed_delta: f32) -> [f32; 2] {
    match edge {
        Edge::Bottom => [0.0, closed_delta],
        Edge::Top => [0.0, -closed_delta],
        Edge::Right => [closed_delta, 0.0],
        Edge::Left => [-closed_delta, 0.0],
    }
}

pub const fn phone_pager_axis(landscape: bool) -> usize {
    if landscape { 1 } else { 0 }
}

pub fn phone_pager_stride(phone: &PhoneLayout) -> f32 {
    if phone.landscape {
        phone.viewport[1].max(PAGER_MIN_STRIDE_LANDSCAPE)
    } else {
        phone.viewport[0].max(PAGER_MIN_STRIDE_PORTRAIT)
    }
}

pub fn phone_pager_settle_spec(count: usize, active: usize, stride: f32) -> ctk::SettleSpec {
    let motion = CAPY_METRICS.phone_motion;
    let neighbors = layer_ui::phone_pager_neighbors(count, Some(active));
    let band = stride * motion.workspace_pager_resistance;
    let mut stops = Vec::with_capacity(3);
    if neighbors.is_some_and(|n| n.next.is_some()) {
        stops.push(-stride);
    }
    stops.push(0.0);
    if neighbors.is_some_and(|n| n.previous.is_some()) {
        stops.push(stride);
    }
    let mut spec = ctk::SettleSpec::stops(
        stops,
        motion.workspace_pager_spring,
        motion.workspace_pager_fling,
    );
    if neighbors.is_none_or(|n| n.next.is_none()) {
        spec = spec.overshooting_below(band);
    }
    if neighbors.is_none_or(|n| n.previous.is_none()) {
        spec = spec.overshooting_above(band);
    }
    spec.no_overshoot()
}

pub fn phone_menu_swipe_settle_spec(width: f32) -> ctk::SettleSpec {
    ctk::SettleSpec::stops(
        vec![0.0, width.max(1.0)],
        CAPY_METRICS.motion.navigation,
        CAPY_METRICS.phone_motion.menu_back_fling,
    )
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EdgeSheetSample {
    pub edge: Edge,
    pub open_rect: Rect,
    pub visible_rect: Rect,
    pub grip_rect: Option<Rect>,
    pub grip_hit: Option<Rect>,
    pub content_rect: Rect,
    pub open_content_rect: Rect,
    pub layout_content_rect: Rect,
    pub footer_rect: Option<Rect>,
    pub inner_radii: Radii,
    pub outer_radii: Radii,
    pub show_grip: bool,
    pub closed_travel: f32,
    pub offset: [f32; 2],
    bottom_clearance: f32,
    effective_padding: [f32; 4],
    footer_height: f32,
    open_frame_size: [f32; 2],
    expanded_frame_size: [f32; 2],
}

impl EdgeSheetSample {
    pub fn grip_band_hit(&self, band: f32) -> Option<Rect> {
        let grip = self.grip_hit?;
        let depth = band.max(0.0);
        let clipped = match self.edge {
            Edge::Bottom => Rect::new(grip.x, grip.y, grip.width, grip.height.min(depth)),
            Edge::Top => {
                let h = grip.height.min(depth);
                Rect::new(grip.x, grip.max_y() - h, grip.width, h)
            }
            Edge::Right => Rect::new(grip.x, grip.y, grip.width.min(depth), grip.height),
            Edge::Left => {
                let w = grip.width.min(depth);
                Rect::new(grip.max_x() - w, grip.y, w, grip.height)
            }
        };
        (!clipped.is_empty()).then_some(clipped)
    }

    pub fn closed_travel_for(edge: Edge, viewport: [f32; 2], open_rect: Rect) -> f32 {
        match edge {
            Edge::Bottom => (viewport[1] - open_rect.y).max(open_rect.height),
            Edge::Top => open_rect.max_y().max(open_rect.height),
            Edge::Right => (viewport[0] - open_rect.x).max(open_rect.width),
            Edge::Left => open_rect.max_x().max(open_rect.width),
        }
    }

    pub fn surface_rect(&self) -> Rect {
        self.open_rect.translate(self.offset[0], self.offset[1])
    }

    pub fn footer_height(&self) -> f32 {
        self.footer_height
    }

    pub fn end_inset(&self) -> f32 {
        if self.footer_height > 0.0 { 0.0 } else { (self.bottom_clearance - self.effective_padding[3]).max(0.0) }
    }

    pub fn fixed_content_rect(&self) -> Rect {
        Rect { height: (self.content_rect.height - self.end_inset()).max(0.0), ..self.content_rect }
    }

    pub fn scroll_bottom_extra(&self, content: Rect, theme: &CapyTheme) -> [f32; 2] {
        let pad = theme.metrics.drawer.padding;
        let row_r = theme.metrics.drawer.row_radius;
        let margin = (self.open_rect.max_y() - content.max_y()).max(0.0);
        [
            (self.outer_radii.0[3] - row_r - margin - pad).max(self.end_inset()),
            (self.outer_radii.0[2] - row_r - margin - pad).max(self.end_inset()),
        ]
    }

    pub fn hit_body<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, target: T) -> ctk_scene::NodeId {
        ctx.hit_unconditional_shaped(
            self.open_rect,
            ctk_scene::ShapeKind::Squircle,
            self.outer_radii,
            ctk_scene::CursorIcon::Default,
            target,
        )
    }

    fn grip_rects(edge: Edge, r: Rect) -> (Rect, Rect) {
        let vertical_edge = matches!(edge, Edge::Left | Edge::Right);
        let along = if vertical_edge { r.height } else { r.width };
        let across = if vertical_edge { r.width } else { r.height };
        let len = EDGE_SHEET_GRIP_LENGTH.min(along);
        let thick = EDGE_SHEET_GRIP_THICKNESS.min(across);
        let span = (along * 0.5).clamp(EDGE_SHEET_GRIP_HIT_SPAN_MIN, EDGE_SHEET_GRIP_HIT_SPAN_MAX).min(along);
        let depth = EDGE_SHEET_GRIP_HIT_DEPTH.min(across);
        match edge {
            Edge::Bottom => (
                Rect::new(r.x + (r.width - len) * 0.5, r.y + EDGE_SHEET_GRIP_INSET, len, thick),
                Rect::new(r.x + (r.width - span) * 0.5, r.y, span, depth),
            ),
            Edge::Top => (
                Rect::new(r.x + (r.width - len) * 0.5, r.max_y() - EDGE_SHEET_GRIP_INSET - thick, len, thick),
                Rect::new(r.x + (r.width - span) * 0.5, r.max_y() - depth, span, depth),
            ),
            Edge::Right => (
                Rect::new(r.x + EDGE_SHEET_GRIP_INSET, r.y + (r.height - len) * 0.5, thick, len),
                Rect::new(r.x, r.y + (r.height - span) * 0.5, depth, span),
            ),
            Edge::Left => (
                Rect::new(r.max_x() - EDGE_SHEET_GRIP_INSET - thick, r.y + (r.height - len) * 0.5, thick, len),
                Rect::new(r.max_x() - depth, r.y + (r.height - span) * 0.5, depth, span),
            ),
        }
    }

    fn rect_for_extent(edge: Edge, anchor: Rect, extent: f32) -> Rect {
        let extent = extent.max(1.0);
        match edge {
            Edge::Bottom => Rect::new(anchor.x, anchor.max_y() - extent, anchor.width, extent),
            Edge::Top => Rect::new(anchor.x, anchor.y, anchor.width, extent),
            Edge::Right => Rect::new(anchor.max_x() - extent, anchor.y, extent, anchor.height),
            Edge::Left => Rect::new(anchor.x, anchor.y, extent, anchor.height),
        }
    }

    fn slide_base_rect(policy: &PhoneSheetPolicy, slide_extent: f32) -> Rect {
        if policy.layout.full_page {
            return bounds_to_rect(policy.layout.full_bounds);
        }
        let open = bounds_to_rect(policy.layout.open);
        let exp_ext = Self::extent_of(policy.edge, bounds_to_rect(policy.layout.expanded)).max(Self::extent_of(policy.edge, open));
        Self::rect_for_extent(policy.edge, open, slide_extent.clamp(1.0, exp_ext))
    }

    fn base_rect(policy: &PhoneSheetPolicy) -> Rect {
        if policy.layout.full_page {
            bounds_to_rect(policy.layout.full_bounds)
        } else if policy.stops.len() > 2 && policy.initial_stop + 1 == policy.stops.len() {
            bounds_to_rect(policy.layout.expanded)
        } else {
            bounds_to_rect(policy.layout.open)
        }
    }

    pub fn base_extent(policy: &PhoneSheetPolicy) -> f32 {
        Self::extent_of(policy.edge, Self::base_rect(policy))
    }

    fn extent_of(edge: Edge, rect: Rect) -> f32 {
        let (axis, _) = edge_sheet_axis_sign(edge);
        (if axis == 1 { rect.height } else { rect.width }).max(1.0)
    }

    fn leading_edge(edge: Edge, rect: Rect) -> f32 {
        match edge {
            Edge::Bottom => rect.y,
            Edge::Top => rect.max_y(),
            Edge::Right => rect.x,
            Edge::Left => rect.max_x(),
        }
    }

    fn placement(viewport: [f32; 2], policy: &PhoneSheetPolicy, base_rect: Rect, travel_extent: f32) -> (Rect, [f32; 2]) {
        let edge = policy.edge;
        let base_extent = Self::extent_of(edge, base_rect);
        let closed_travel = Self::closed_travel_for(edge, viewport, base_rect);
        if policy.layout.full_page {
            let delta = ((1.0 - (travel_extent / base_extent).min(1.0)) * closed_travel).max(0.0);
            (base_rect, edge_sheet_slide_offset(edge, delta))
        } else if travel_extent <= base_extent + 0.5 {
            let delta = if travel_extent >= 0.0 {
                (1.0 - (travel_extent / base_extent).min(1.0)) * closed_travel
            } else {
                closed_travel - travel_extent
            };
            (base_rect, edge_sheet_slide_offset(edge, delta))
        } else {
            (Self::rect_for_extent(edge, base_rect, travel_extent), [0.0, 0.0])
        }
    }

    pub fn reveal_gap(viewport: [f32; 2], policy: &PhoneSheetPolicy) -> f32 {
        let open = bounds_to_rect(policy.layout.open);
        if policy.layout.full_page { 0.0 } else { Self::closed_travel_for(policy.edge, viewport, open) - Self::extent_of(policy.edge, open) }
    }

    pub fn leading_edge_slide(viewport: [f32; 2], policy: &PhoneSheetPolicy, slide_extent: f32, travel_extent: f32) -> f32 {
        let (frame, [dx, dy]) = Self::placement(viewport, policy, Self::slide_base_rect(policy, slide_extent), travel_extent);
        Self::leading_edge(policy.edge, frame.translate(dx, dy))
    }

    pub fn travel_for_leading_edge(viewport: [f32; 2], policy: &PhoneSheetPolicy, slide_extent: f32, leading_edge: f32) -> f32 {
        let base_rect = Self::slide_base_rect(policy, slide_extent);
        let base_extent = Self::extent_of(policy.edge, base_rect);
        let (_, sign) = edge_sheet_axis_sign(policy.edge);
        let beyond = (leading_edge - Self::leading_edge(policy.edge, base_rect)) * sign;
        if beyond >= 0.0 {
            base_extent + if policy.layout.full_page { 0.0 } else { beyond }
        } else {
            (base_extent * (1.0 + beyond / Self::closed_travel_for(policy.edge, viewport, base_rect))).max(0.0)
        }
    }

    fn build(
        viewport: [f32; 2],
        policy: &PhoneSheetPolicy,
        base_rect: Rect,
        travel_extent: f32,
        show_grip: bool,
        footer_height: f32,
        theme: &CapyTheme,
    ) -> Self {
        let edge = policy.edge;
        let full_page = policy.layout.full_page;
        let closed_travel = Self::closed_travel_for(edge, viewport, base_rect);
        let (frame_rect, offset) = Self::placement(viewport, policy, base_rect, travel_extent);

        let inner = theme.metrics.radius.surface;
        let [tl, tr, br, bl] = policy.layout.corner_radii;
        let (inner_radii, outer_radii) = if full_page {
            (Radii::ZERO, Radii::ZERO)
        } else {
            (Radii::uniform(inner), Radii::new(tl, tr, br, bl))
        };

        let show_grip = show_grip && !full_page;
        let (effective_padding, pad_b) = Self::body_padding(policy, frame_rect);
        let surface_rect = frame_rect.translate(offset[0], offset[1]);
        let visible_rect = surface_rect.intersect(Rect::from_size(viewport));
        let (grip_rect, grip_hit) = if show_grip && !surface_rect.is_empty() {
            let (g, h) = Self::grip_rects(edge, surface_rect);
            (Some(g), Some(h))
        } else {
            (None, None)
        };
        let (content_rect, footer_rect) = Self::split_body(surface_rect, effective_padding, pad_b, footer_height);
        let (open_frame_size, expanded_frame_size) = if full_page {
            let full = bounds_to_rect(policy.layout.full_bounds);
            ([full.width, full.height], [full.width, full.height])
        } else if matches!(policy.kind, layer_ui::PhoneSheetKind::Alert) {
            ([base_rect.width, base_rect.height], [base_rect.width, base_rect.height])
        } else {
            let open = bounds_to_rect(policy.layout.open);
            let expanded = if policy.two_stop { open } else { bounds_to_rect(policy.layout.expanded) };
            ([open.width, open.height], [expanded.width, expanded.height])
        };
        let open_content_rect = Self::fixed_body_rect(
            [content_rect.x, content_rect.y],
            open_frame_size,
            effective_padding,
            pad_b,
            footer_height,
        );
        let layout_content_rect = Self::fixed_body_rect(
            [content_rect.x, content_rect.y],
            expanded_frame_size,
            effective_padding,
            pad_b,
            footer_height,
        );

        Self {
            edge,
            open_rect: frame_rect,
            visible_rect,
            grip_rect,
            grip_hit,
            content_rect,
            open_content_rect,
            layout_content_rect,
            footer_rect,
            inner_radii,
            outer_radii,
            show_grip,
            closed_travel,
            offset,
            bottom_clearance: pad_b,
            effective_padding,
            footer_height: footer_height.max(0.0),
            open_frame_size,
            expanded_frame_size,
        }
    }

    fn fixed_body_rect(origin: [f32; 2], frame_size: [f32; 2], padding: [f32; 4], clearance: f32, footer_height: f32) -> Rect {
        let (body, _) = Self::split_body(
            Rect::new(0.0, 0.0, frame_size[0], frame_size[1]),
            padding,
            clearance,
            footer_height,
        );
        Rect::new(origin[0], origin[1], body.width, body.height)
    }

    fn split_body(r: Rect, padding: [f32; 4], clearance: f32, footer_height: f32) -> (Rect, Option<Rect>) {
        let [pad_l, pad_t, pad_r, scroll_pad_b] = padding;
        let pad_b = if footer_height > 0.0 { scroll_pad_b.max(clearance) } else { scroll_pad_b };
        let inner_x = r.x + pad_l;
        let inner_y = r.y + pad_t;
        let inner_w = (r.width - pad_l - pad_r).max(0.0);
        let inner_h = (r.height - pad_t - pad_b).max(0.0);
        let footer_h = if footer_height > 0.0 { footer_height.min(inner_h) } else { 0.0 };
        let content_h = (inner_h - footer_h).max(0.0);
        let content = Rect::new(inner_x, inner_y, inner_w, content_h);
        let footer = (footer_h > 0.0 && inner_w > 0.0).then_some(Rect::new(inner_x, inner_y + content_h, inner_w, footer_h));
        (content, footer)
    }

    pub fn from_policy_slide(
        viewport: [f32; 2],
        policy: &PhoneSheetPolicy,
        slide_extent: f32,
        travel_extent: f32,
        footer_height: f32,
        theme: &CapyTheme,
    ) -> Self {
        Self::build(
            viewport,
            policy,
            Self::slide_base_rect(policy, slide_extent),
            travel_extent,
            policy.show_grip,
            footer_height,
            theme,
        )
    }

    pub fn from_policy(
        viewport: [f32; 2],
        policy: &PhoneSheetPolicy,
        travel_extent: f32,
        footer_height: f32,
        theme: &CapyTheme,
    ) -> Self {
        Self::from_policy_slide(
            viewport,
            policy,
            Self::base_extent(policy),
            travel_extent,
            footer_height,
            theme,
        )
    }

    pub fn uses_vertical_expanded_viewport(policy: &PhoneSheetPolicy) -> bool {
        !policy.layout.full_page && matches!(policy.edge, Edge::Bottom | Edge::Top)
    }

    pub fn menu_built_extents(policy: &PhoneSheetPolicy, slide_extent: f32, live_extent: f32) -> (f32, f32) {
        if Self::uses_vertical_expanded_viewport(policy) {
            let expanded = policy.stops.last().copied().unwrap_or(1.0).max(1.0);
            (expanded, expanded)
        } else {
            (slide_extent, Self::retained_extent_for(policy, slide_extent, live_extent))
        }
    }

    fn body_padding(policy: &PhoneSheetPolicy, frame_rect: Rect) -> ([f32; 4], f32) {
        let [pad_l, pad_t, pad_r, pad_b] = if policy.layout.full_page { [0.0; 4] } else { policy.layout.content_padding.map(|v| v.max(0.0)) };
        ([pad_l, pad_t, pad_r, policy.layout.bottom_scroll_margin().max(frame_rect.max_y() - policy.layout.keyboard_top)], pad_b)
    }

    pub fn menu_content_width(viewport: [f32; 2], policy: &PhoneSheetPolicy, slide_extent: f32, live_extent: f32) -> f32 {
        let (built_slide, built_ext) = Self::menu_built_extents(policy, slide_extent, live_extent);
        let (frame_rect, _) = Self::placement(viewport, policy, Self::slide_base_rect(policy, built_slide), built_ext);
        let (padding, clearance) = Self::body_padding(policy, frame_rect);
        Self::split_body(frame_rect, padding, clearance, 0.0).0.width
    }

    pub fn menu_samples(viewport: [f32; 2], policy: &PhoneSheetPolicy, slide_extent: f32, live_extent: f32, footer_height: f32, theme: &CapyTheme) -> MenuSheetSamples {
        let live = Self::from_policy_slide(viewport, policy, slide_extent, live_extent, footer_height, theme);
        let (built_slide, built_ext) = Self::menu_built_extents(policy, slide_extent, live_extent);
        let built = Self::from_policy_slide(viewport, policy, built_slide, built_ext, footer_height, theme);
        MenuSheetSamples { built, live }
    }

    pub fn retained_extent_for(policy: &PhoneSheetPolicy, slide_extent: f32, live_extent: f32) -> f32 {
        let base_ext = Self::extent_of(policy.edge, Self::slide_base_rect(policy, slide_extent));
        if policy.layout.full_page || live_extent <= base_ext + 0.5 {
            base_ext
        } else {
            live_extent.max(base_ext)
        }
    }

    pub fn retained_extent(policy: &PhoneSheetPolicy, live_extent: f32) -> f32 {
        Self::retained_extent_for(policy, Self::base_extent(policy), live_extent)
    }

    pub fn for_retained_slide(
        viewport: [f32; 2],
        policy: &PhoneSheetPolicy,
        slide_extent: f32,
        live_extent: f32,
        footer_height: f32,
        theme: &CapyTheme,
    ) -> Self {
        Self::from_policy_slide(
            viewport,
            policy,
            slide_extent,
            Self::retained_extent_for(policy, slide_extent, live_extent),
            footer_height,
            theme,
        )
    }

    pub fn for_retained(
        viewport: [f32; 2],
        policy: &PhoneSheetPolicy,
        live_extent: f32,
        footer_height: f32,
        theme: &CapyTheme,
    ) -> Self {
        Self::for_retained_slide(
            viewport,
            policy,
            Self::base_extent(policy),
            live_extent,
            footer_height,
            theme,
        )
    }

    pub fn live_offset_slide(
        viewport: [f32; 2],
        policy: &PhoneSheetPolicy,
        slide_extent: f32,
        live_extent: f32,
        theme: &CapyTheme,
    ) -> (Rect, [f32; 2]) {
        let sample = Self::from_policy_slide(viewport, policy, slide_extent, live_extent, 0.0, theme);
        (sample.visible_rect, sample.offset)
    }

    pub fn live_offset(
        viewport: [f32; 2],
        policy: &PhoneSheetPolicy,
        live_extent: f32,
        theme: &CapyTheme,
    ) -> (Rect, [f32; 2]) {
        Self::live_offset_slide(viewport, policy, Self::base_extent(policy), live_extent, theme)
    }

    pub fn for_alert(
        viewport: [f32; 2],
        policy: &PhoneSheetPolicy,
        content_height: f32,
        theme: &CapyTheme,
    ) -> Self {
        let layout = &policy.layout;
        let gap = PhoneLayout::SHEET_EDGE_GAP;
        let pad_y = layout.content_padding[1] + layout.content_padding[3];
        let max_h = (viewport[1] - gap * 2.0).max(1.0);
        let width = alert_outer_width(viewport, policy);
        let open_rect = if layout.full_page {
            bounds_to_rect(layout.full_bounds)
        } else if matches!(policy.edge, Edge::Left | Edge::Right) {
            let h = (content_height + pad_y).clamp(ALERT_MIN_HEIGHT, max_h);
            let x = if policy.edge == Edge::Left { gap } else { (viewport[0] - gap - width).max(gap) };
            Rect::new(x, ((viewport[1] - h) * 0.5).max(gap), width, h)
        } else {
            let h = (content_height + pad_y).clamp(ALERT_MIN_HEIGHT, max_h);
            Rect::new(layout.open.x, (viewport[1] - gap - h).max(gap), width, h)
        };
        let open_extent = if matches!(policy.edge, Edge::Left | Edge::Right) {
            open_rect.width
        } else {
            open_rect.height
        };
        Self::build(
            viewport,
            policy,
            open_rect,
            open_extent,
            false,
            0.0,
            theme,
        )
    }

    pub fn with_footer_height(&self, footer_height: f32) -> Self {
        let footer_height = footer_height.max(0.0);
        if (self.footer_height - footer_height).abs() <= f32::EPSILON {
            return *self;
        }
        let (content_rect, footer_rect) = Self::split_body(self.surface_rect(), self.effective_padding, self.bottom_clearance, footer_height);
        let open_content_rect = Self::fixed_body_rect(
            [content_rect.x, content_rect.y],
            self.open_frame_size,
            self.effective_padding,
            self.bottom_clearance,
            footer_height,
        );
        let layout_content_rect = Self::fixed_body_rect(
            [content_rect.x, content_rect.y],
            self.expanded_frame_size,
            self.effective_padding,
            self.bottom_clearance,
            footer_height,
        );
        Self { content_rect, open_content_rect, layout_content_rect, footer_rect, footer_height, ..*self }
    }

    pub fn local_untranslated(&self) -> Self {
        let [dx, dy] = [-self.offset[0], -self.offset[1]];
        Self {
            grip_rect: self.grip_rect.map(|r| r.translate(dx, dy)),
            grip_hit: self.grip_hit.map(|r| r.translate(dx, dy)),
            content_rect: self.content_rect.translate(dx, dy),
            open_content_rect: self.open_content_rect.translate(dx, dy),
            layout_content_rect: self.layout_content_rect.translate(dx, dy),
            footer_rect: self.footer_rect.map(|r| r.translate(dx, dy)),
            offset: [0.0, 0.0],
            ..*self
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct MenuSheetSamples { pub built: EdgeSheetSample, pub live: EdgeSheetSample }

impl MenuSheetSamples {
    pub fn content_clip_radii(sample: &EdgeSheetSample) -> Radii {
        let [tl, tr, br, bl] = sample.outer_radii.0;
        match (sample.footer_rect.is_some(), sample.edge) {
            (true, Edge::Bottom) => Radii::new(tl, tr, 0.0, 0.0),
            (true, Edge::Top) => Radii::new(0.0, 0.0, br, bl),
            _ => sample.outer_radii,
        }
    }
    pub fn content_translation(&self) -> [f32; 2] {
        [self.live.content_rect.x - self.built.content_rect.x, self.live.content_rect.y - self.built.content_rect.y]
    }
    pub fn content_live_clip(&self, viewport: [f32; 2]) -> (Rect, Radii) {
        let tx = self.content_translation();
        (self.live.content_rect.intersect(Rect::from_size(viewport)).translate(-tx[0], -tx[1]), Self::content_clip_radii(&self.live))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EdgeSheetRetainedKey {
    pub retiring: bool,
    pub extent_bits: u32,
    pub filter_covered: bool,
}

pub fn edge_sheet_filter_covered(
    policy: &PhoneSheetPolicy,
    slide_extent: f32,
    live_extent: f32,
    phone: &PhoneLayout,
    filter_bar_bounds: Option<layer_ui::Bounds>,
    theme: &CapyTheme,
) -> bool {
    let Some(bar) = filter_bar_bounds else {
        return false;
    };
    let (coverage_rect, _) =
        EdgeSheetSample::live_offset_slide(phone.viewport, policy, slide_extent, live_extent, theme);
    phone.filter_try_covered_by_sheet(crate::rect_to_bounds(coverage_rect), bar)
}

pub fn edge_sheet_retained_key(
    policy: &PhoneSheetPolicy,
    retiring: bool,
    slide_extent: f32,
    live_extent: f32,
    phone: &PhoneLayout,
    filter_bar_bounds: Option<layer_ui::Bounds>,
    theme: &CapyTheme,
) -> EdgeSheetRetainedKey {
    let filter_covered = edge_sheet_filter_covered(
        policy,
        slide_extent,
        live_extent,
        phone,
        filter_bar_bounds,
        theme,
    );
    EdgeSheetRetainedKey {
        retiring,
        extent_bits: EdgeSheetSample::retained_extent_for(policy, slide_extent, live_extent).to_bits(),
        filter_covered,
    }
}

fn alert_outer_width(viewport: [f32; 2], policy: &PhoneSheetPolicy) -> f32 {
    let layout = &policy.layout;
    let gap = PhoneLayout::SHEET_EDGE_GAP;
    if layout.full_page {
        layout.full_bounds.width
    } else if matches!(policy.edge, Edge::Left | Edge::Right) {
        layout.open.width.max(ALERT_MIN_WIDTH).min((viewport[0] - gap * 2.0).max(1.0))
    } else {
        layout.open.width
    }
}

pub fn alert_inner_width(viewport: [f32; 2], policy: &PhoneSheetPolicy, inset: f32) -> f32 {
    let outer = alert_outer_width(viewport, policy);
    let pad_x = if policy.layout.full_page {
        0.0
    } else {
        policy.layout.content_padding[0].max(0.0) + policy.layout.content_padding[2].max(0.0)
    };
    (outer - pad_x - inset * 2.0).max(ALERT_MIN_INNER_WIDTH)
}

pub fn sheet_inner_width(policy: &PhoneSheetPolicy, inset: f32) -> f32 {
    let outer = if policy.layout.full_page { policy.layout.full_bounds.width } else { policy.layout.open.width };
    let pad_x = if policy.layout.full_page {
        0.0
    } else {
        policy.layout.content_padding[0].max(0.0) + policy.layout.content_padding[2].max(0.0)
    };
    (outer - pad_x - inset * 2.0).max(ALERT_MIN_INNER_WIDTH)
}

pub fn sheet_natural_extent(
    policy: &PhoneSheetPolicy,
    content_width: f32,
    content_height: f32,
    extra_margin: f32,
    _theme: &CapyTheme,
) -> f32 {
    let pad = if policy.layout.full_page { [0.0; 4] } else { policy.layout.content_padding.map(|v| v.max(0.0)) };
    match policy.edge {
        Edge::Left | Edge::Right => content_width + pad[0] + pad[2] + extra_margin,
        Edge::Bottom | Edge::Top => content_height + pad[1] + pad[3] + extra_margin,
    }
}

pub fn phone_sheet_grip_a11y_node(label: &str, bounds: Rect) -> accesskit::Node {
    let mut node = ctk::a11y::labeled_button("phone-sheet-grip", label, bounds);
    node.add_action(accesskit::Action::Collapse);
    node
}

pub fn paint_edge_sheet_grip<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, sample: &EdgeSheetSample) {
    if let Some(grip) = sample.grip_rect.filter(|g| !g.is_empty()) {
        ctx.declare(grip).pill().fill(theme.palette.text.with_alpha(EDGE_SHEET_GRIP_ALPHA)).finish();
    }
}

pub fn paint_edge_sheet_shell<T, O, R>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, sample: &EdgeSheetSample,
    transform: Option<TransformId>, mode: GlassMode, content: impl FnOnce(&mut PaintCtx<'_, T, O>, Rect, &EdgeSheetSample) -> R) -> R
{
    let paint_in = |ctx: &mut PaintCtx<'_, T, O>, rect: Rect, local: &EdgeSheetSample| {
        if rect.is_empty() { return content(ctx, rect, local); }
        dock_panel_shell(ctx, theme, CapySurface::Sheet, (rect, local.outer_radii), mode, false, &[]);
        ctx.with_clip(rect, local.outer_radii, |ctx| content(ctx, rect, local))
    };
    match transform {
        Some(tx) => { let local = sample.local_untranslated(); ctx.with_transform(tx, |ctx| paint_in(ctx, sample.open_rect, &local)) }
        None => paint_in(ctx, sample.surface_rect(), sample),
    }
}

pub fn paint_edge_sheet<T, O, R>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, sample: &EdgeSheetSample,
    transform: Option<TransformId>, mode: GlassMode, content: impl FnOnce(&mut PaintCtx<'_, T, O>, &EdgeSheetSample) -> R) -> R
{
    paint_edge_sheet_shell(ctx, theme, sample, transform, mode, |ctx, rect, local| {
        let out = content(ctx, local);
        if !rect.is_empty() { paint_edge_sheet_grip(ctx, theme, local); }
        out
    })
}

pub fn paint_edge_sheet_filter_footer<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    footer: Rect,
    bar: &CanvasBarView,
    mut bind: impl FnMut(&mut PaintCtx<'_, T, O>, usize, &CanvasBarControlSpec<'_>, Rect) -> Interaction,
) {
    if footer.is_empty() {
        return;
    }
    let unscaled = theme.without_drawer_scale();
    let theme = &unscaled;
    let m = &theme.metrics;
    let pad_x = m.spacing.md;
    let avail_w = (footer.width - pad_x * 2.0).max(0.0);
    let (leading, completion) = canvas_bar_fitted_footer_controls(bar, theme, avail_w);
    if leading.is_empty() && completion.is_empty() {
        return;
    }
    let sep_h = m.spacing.separator;
    paint_separator(ctx, theme, Rect::new(footer.x, footer.y, footer.width, sep_h), CapySeparator::Border);

    let gap = m.spacing.sm;
    let btn_h = m.control_height.min((footer.height - sep_h).max(1.0));
    let btn_y = footer.y + sep_h + ((footer.height - sep_h - btn_h) * 0.5).max(0.0);

    let mut right = footer.max_x() - pad_x;
    let mut right_placed = Vec::with_capacity(completion.len());
    for (idx, control) in completion.iter().enumerate().rev() {
        let btn_w = control.width(theme, true).max(btn_h).min((right - footer.x - pad_x).max(btn_h));
        right -= btn_w;
        right_placed.push((leading.len() + idx, control, Rect::new(right, btn_y, btn_w, btn_h)));
        right -= gap;
    }

    let mut left = footer.x + pad_x;
    let mut left_placed = Vec::with_capacity(leading.len());
    for (idx, control) in leading.iter().enumerate() {
        let step_gap = if idx == 0 {
            0.0
        } else if matches!(control.target, super::header::CanvasBarTarget::Segment { index: 1.., .. }) {
            CANVAS_BAR_GAP
        } else {
            gap
        };
        let btn_w = control.width(theme, idx == 0).max(btn_h);
        if left + step_gap + btn_w > right + 0.5 {
            break;
        }
        left += step_gap;
        left_placed.push((idx, control, Rect::new(left, btn_y, btn_w, btn_h)));
        left += btn_w;
    }

    if let Some(title) = bar.label.as_deref().filter(|t| !t.is_empty()) {
        let title_x = if left_placed.is_empty() { footer.x + pad_x } else { left + gap };
        let avail = (right - title_x).max(0.0);
        if avail > 20.0 {
            let lh = m.typography.label.line_height;
            let y = footer.y + sep_h + ((footer.height - sep_h - lh) * 0.5).max(0.0);
            ctx.declare(Rect::new(title_x, y, avail, lh))
                .text(title, m.typography.label, theme.palette.text, TextAlign::Start)
                .text_truncate(TextTruncate::Ellipsis)
                .max_lines(Some(1))
                .finish();
        }
    }

    for (index, control, rect) in left_placed.into_iter().chain(right_placed.into_iter().rev()) {
        let radii = match control.target {
            super::header::CanvasBarTarget::Segment { index: seg_idx, last, .. } => {
                canvas_bar_button_radii(rect, theme, false).squared([seg_idx > 0, !last, !last, seg_idx > 0])
            }
            _ => Radii::capsule(rect),
        };
        let interaction = bind(ctx, index, control, rect);
        let mut draw = control.bar_button_draw(hash_key(("edge-sheet-filter-footer", index)));
        draw.selected = control.checked.unwrap_or(interaction.is_selected());
        paint_canvas_bar_button_radii(ctx, theme, rect, radii, draw, interaction);
    }
}

#[allow(clippy::too_many_arguments)]
pub fn mount_edge_sheet_filter_footer_controls<O: Copy + Eq + std::hash::Hash>(
    out: &mut PaintCtx<'_, ctk::LocalHit, O>,
    owner: O,
    theme: &CapyTheme,
    footer: Rect,
    bar: &CanvasBarView,
    open_menu: Option<layer_ui::CanvasBarMenuId>,
    mut parent: ctk::paint::ButtonParent<'_>,
    id_prefix: &str,
    mut bind_part: impl FnMut(
        layer_ui::CanvasBarContext,
        super::header::CanvasBarTarget<'_>,
        bool,
    ) -> Option<(ctk::LocalHit, accesskit::NodeId)>,
) {
    paint_edge_sheet_filter_footer(out, theme, footer, bar, |out, index, control, rect| {
        let Some((hit, node)) = bind_part(bar.context, control.target, control.enabled) else {
            return Interaction::DISABLED;
        };
        let expanded = match control.target {
            super::header::CanvasBarTarget::Menu(id) => Some(open_menu == Some(id)),
            _ => None,
        };
        let button_parent = match &mut parent {
            ctk::paint::ButtonParent::Node(id) => ctk::paint::ButtonParent::Node(*id),
            ctk::paint::ButtonParent::Children(list) => ctk::paint::ButtonParent::Children(list),
        };
        ctk::paint::MountedButton { hit, node, enabled: control.enabled }
            .bind(out, owner, rect, button_parent, || {
                let mut a11y = ctk::a11y::labeled_button(format!("{id_prefix}-{index}"), control.name, rect);
                if let Some(reason) = control.disabled_reason {
                    a11y.set_description(reason);
                }
                if let Some(checked) = control.checked {
                    a11y.set_toggled(ctk::a11y::toggled(checked));
                }
                if let Some(expanded) = expanded {
                    a11y.set_has_popup(accesskit::HasPopup::Menu);
                    a11y.set_expanded(expanded);
                }
                a11y
            })
            .with(Interaction::SELECTED, expanded == Some(true))
            .with(Interaction::DISABLED, !control.enabled)
    });
}

pub const WORKSPACE_NAME_BAR_FADE: ctk::Transition = ctk::Transition::new(
    ctk::AnimProp::Opacity,
    CAPY_METRICS.motion.ease_out,
    CAPY_METRICS.motion.standard,
);

const WORKSPACE_NAME_DOT_SIZE: f32 = 3.0;
const WORKSPACE_NAME_DOT_GAP: f32 = 2.5;
const WORKSPACE_NAME_DOT_STEP: f32 = WORKSPACE_NAME_DOT_SIZE + WORKSPACE_NAME_DOT_GAP;
const WORKSPACE_NAME_DOT_BOTTOM_INSET: f32 = 4.0;
const WORKSPACE_NAME_TOP_INSET: f32 = 4.0;
const WORKSPACE_NAME_DOT_TEXT_GAP: f32 = 3.0;

fn workspace_name_dots_width(count: usize) -> f32 {
    if count < 2 { 0.0 } else { count as f32 * WORKSPACE_NAME_DOT_SIZE + (count - 1) as f32 * WORKSPACE_NAME_DOT_GAP }
}

fn workspace_name_dots_rect(slot: Rect, count: usize) -> Rect {
    if count < 2 { return Rect::ZERO; }
    let width = workspace_name_dots_width(count);
    let x = slot.x + (slot.width - width) * 0.5;
    let y = slot.max_y() - WORKSPACE_NAME_DOT_BOTTOM_INSET - WORKSPACE_NAME_DOT_SIZE;
    Rect::new(x, y, width, WORKSPACE_NAME_DOT_SIZE)
}

fn workspace_name_control_rect(slot: Rect, theme: &CapyTheme, paged: bool) -> Rect {
    if !paged {
        return canvas_bar_control_rect(slot, theme);
    }
    let avail_h = (slot.height
        - WORKSPACE_NAME_TOP_INSET
        - WORKSPACE_NAME_DOT_TEXT_GAP
        - WORKSPACE_NAME_DOT_SIZE
        - WORKSPACE_NAME_DOT_BOTTOM_INSET)
        .max(0.0);
    let h = theme.metrics.control_height.min(avail_h);
    let bar_r = slot.height.min(CANVAS_BAR_HEIGHT_PX) * 0.5;
    let pad_x = (bar_r - h * 0.5).max(BAR_CLEARANCE).min(slot.width * 0.25);
    Rect::new(slot.x + pad_x, slot.y + WORKSPACE_NAME_TOP_INSET, (slot.width - pad_x * 2.0).max(0.0), h)
}

fn paint_workspace_name_dots<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, slot: Rect, active: usize, count: usize) {
    let dots = workspace_name_dots_rect(slot, count);
    if dots.is_empty() { return; }
    let mut x = dots.x;
    for i in 0..count {
        ctx.declare(Rect::new(x, dots.y, WORKSPACE_NAME_DOT_SIZE, WORKSPACE_NAME_DOT_SIZE))
            .circle()
            .fill(theme.palette.text.with_alpha(if i == active { 0.85 } else { 0.30 }))
            .finish();
        x += WORKSPACE_NAME_DOT_STEP;
    }
}

fn paint_workspace_name_dots_retained<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    slot: Rect,
    count: usize,
    active_transform: TransformId,
) {
    let dots = workspace_name_dots_rect(slot, count);
    if dots.is_empty() { return; }
    let mut x = dots.x;
    for _ in 0..count {
        ctx.declare(Rect::new(x, dots.y, WORKSPACE_NAME_DOT_SIZE, WORKSPACE_NAME_DOT_SIZE))
            .circle()
            .fill(theme.palette.text.with_alpha(0.30))
            .finish();
        x += WORKSPACE_NAME_DOT_STEP;
    }
    ctx.with_transform(active_transform, |ctx| {
        ctx.declare(Rect::new(dots.x, dots.y, WORKSPACE_NAME_DOT_SIZE, WORKSPACE_NAME_DOT_SIZE))
            .circle()
            .fill(theme.palette.text.with_alpha(0.85))
            .finish();
    });
}

pub fn workspace_name_label_step(bar: Rect, vertical: bool) -> f32 {
    if vertical { bar.height } else { bar.width }
}

pub const fn workspace_name_dot_step() -> f32 {
    WORKSPACE_NAME_DOT_STEP
}

pub fn workspace_name_label_offset(bar: Rect, cursor: f32, vertical: bool) -> f32 {
    -cursor * workspace_name_label_step(bar, vertical)
}

pub fn workspace_name_dot_offset(count: usize, cursor: f32) -> f32 {
    cursor.clamp(0.0, count.saturating_sub(1) as f32) * workspace_name_dot_step()
}

fn workspace_name_text_base(bar: Rect, theme: &CapyTheme, paged: bool) -> (Radii, Rect, Rect) {
    let m = &theme.metrics;
    let radii = Radii::uniform(bar.height.min(CANVAS_BAR_HEIGHT_PX) * 0.5);
    let control = workspace_name_control_rect(bar, theme, paged);
    let lh = m.typography.label.line_height.min(control.height);
    let base_text = Rect::new(
        control.x,
        control.y + (control.height - lh) * 0.5,
        control.width.max(8.0),
        lh,
    );
    (radii, control, base_text)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NameBarFade {
    pub started_ns: u64,
    pub from: f32,
    pub to: f32,
}

impl NameBarFade {
    pub fn key_bits(self) -> (u64, u32, u32) {
        (self.started_ns, self.from.to_bits(), self.to.to_bits())
    }

    pub fn from_key_bits((started_ns, from_bits, to_bits): (u64, u32, u32)) -> Self {
        Self { started_ns, from: f32::from_bits(from_bits), to: f32::from_bits(to_bits) }
    }

    pub fn declared_opacity(
        self,
        key: u64,
        effect: ctk_scene::EffectId,
        rect: Rect,
        viewport: [f32; 2],
    ) -> ctk::DeclaredOpacity {
        let damage = CAPY_METRICS
            .elevation
            .shadow_bounds(rect, false)
            .intersect(Rect::from_size(viewport));
        ctk::DeclaredOpacity {
            key,
            effect,
            from: self.from,
            to: self.to,
            damage,
            transition: WORKSPACE_NAME_BAR_FADE,
            started_ns: self.started_ns,
        }
    }

    pub fn declare<T, O>(
        self,
        out: &mut PaintCtx<'_, T, O>,
        key: u64,
        rect: Rect,
        viewport: [f32; 2],
        paint: impl FnOnce(&mut PaintCtx<'_, T, O>),
    ) {
        let effect = out.alloc_effect(self.from);
        out.declare_opacity(self.declared_opacity(key, effect, rect, viewport));
        out.with_effect(effect, paint);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum NameBarPhase {
    #[default]
    Hidden,
    FadingIn { start_ns: u64, end_ns: u64, from_bits: u32, fade_out_at_ns: Option<u64> },
    Active,
    Holding { fade_start_ns: u64 },
    FadingOut { start_ns: u64, end_ns: u64 },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WorkspaceNameBarState {
    phase: NameBarPhase,
    measure_key: u64,
    max_name_width: f32,
    locked_rect: Option<Rect>,
}

impl WorkspaceNameBarState {
    pub fn new() -> Self { Self::default() }
    pub const fn fade_transition() -> ctk::Transition { WORKSPACE_NAME_BAR_FADE }
    pub fn locked_rect(&self) -> Option<Rect> { self.locked_rect }
    pub fn lock_rect(&mut self, rect: Rect) {
        if !rect.is_empty() {
            self.locked_rect = Some(rect);
        }
    }
    pub fn resolve_rect(&mut self, candidate: Option<Rect>, area: Rect, theme: &CapyTheme, names: &[&str]) -> Rect {
        if let Some(rect) = self.locked_rect.filter(|r| !r.is_empty()) {
            return rect;
        }
        let rect = candidate
            .filter(|r| !r.is_empty())
            .unwrap_or_else(|| self.place(area, theme, names));
        if self.phase != NameBarPhase::Hidden && !rect.is_empty() {
            self.locked_rect = Some(rect);
        }
        rect
    }
    pub fn begin_swipe(&mut self) { self.phase = NameBarPhase::Active; }
    pub fn begin_swipe_at(&mut self, now_ns: u64, reduced: bool) {
        let from = self.opacity(now_ns, reduced);
        let fade_ns = Self::fade_duration_ns();
        if reduced || fade_ns == 0 || from >= 1.0 - 1e-4 {
            self.phase = NameBarPhase::Active;
        } else {
            self.phase = NameBarPhase::FadingIn {
                start_ns: now_ns,
                end_ns: now_ns.saturating_add(fade_ns),
                from_bits: from.to_bits(),
                fade_out_at_ns: None,
            };
        }
    }
    pub fn arm_hold(&mut self, settle_ns: u64) {
        self.arm_hold_after_settle(settle_ns, CAPY_METRICS.phone_motion.name_bar_hold_ns);
    }
    pub fn arm_hold_after_settle(&mut self, settle_ns: u64, hold_ns: u64) {
        let fade_start_ns = settle_ns.saturating_add(hold_ns);
        match self.phase {
            NameBarPhase::FadingIn { start_ns, end_ns, from_bits, .. } if settle_ns < end_ns => {
                self.phase = NameBarPhase::FadingIn {
                    start_ns,
                    end_ns,
                    from_bits,
                    fade_out_at_ns: Some(fade_start_ns.max(end_ns)),
                };
            }
            _ => {
                self.phase = NameBarPhase::Holding { fade_start_ns };
            }
        }
    }
    pub fn hide(&mut self) {
        self.phase = NameBarPhase::Hidden;
        self.locked_rect = None;
    }
    pub fn is_active(&self) -> bool {
        matches!(self.phase, NameBarPhase::Active | NameBarPhase::FadingIn { fade_out_at_ns: None, .. })
    }
    pub fn is_holding(&self) -> bool {
        matches!(self.phase, NameBarPhase::Holding { .. } | NameBarPhase::FadingIn { fade_out_at_ns: Some(_), .. })
    }

    fn fade_duration_ns() -> u64 { Self::fade_transition().duration.as_nanos() as u64 }

    pub fn fade_started_ns(&self) -> Option<u64> {
        match self.phase {
            NameBarPhase::FadingOut { start_ns, .. } => Some(start_ns),
            _ => None,
        }
    }

    pub fn active_fade(&self) -> Option<NameBarFade> {
        match self.phase {
            NameBarPhase::FadingIn { start_ns, from_bits, .. } => Some(NameBarFade {
                started_ns: start_ns,
                from: f32::from_bits(from_bits),
                to: 1.0,
            }),
            NameBarPhase::FadingOut { start_ns, .. } => Some(NameBarFade {
                started_ns: start_ns,
                from: 1.0,
                to: 0.0,
            }),
            _ => None,
        }
    }

    pub fn settings_bar_fade(&self) -> Option<NameBarFade> {
        self.active_fade().map(|fade| NameBarFade {
            started_ns: fade.started_ns,
            from: (1.0 - fade.from).clamp(0.0, 1.0),
            to: (1.0 - fade.to).clamp(0.0, 1.0),
        })
    }

    pub fn next_deadline_ns(&self) -> Option<u64> {
        match self.phase {
            NameBarPhase::Hidden | NameBarPhase::Active => None,
            NameBarPhase::FadingIn { end_ns, .. } => Some(end_ns),
            NameBarPhase::Holding { fade_start_ns } => Some(fade_start_ns),
            NameBarPhase::FadingOut { end_ns, .. } => Some(end_ns),
        }
    }

    pub fn wake_at_ns(&self) -> Option<u64> {
        self.next_deadline_ns()
    }

    pub fn opacity(&self, now_ns: u64, reduced: bool) -> f32 {
        match self.phase {
            NameBarPhase::Hidden => 0.0,
            NameBarPhase::Active => 1.0,
            NameBarPhase::FadingIn { start_ns, end_ns, from_bits, .. } => {
                if reduced || now_ns >= end_ns {
                    return 1.0;
                }
                let from = f32::from_bits(from_bits).clamp(0.0, 1.0);
                let eased = Self::fade_transition()
                    .progress(now_ns.saturating_sub(start_ns))
                    .unwrap_or(1.0);
                (from + (1.0 - from) * eased).clamp(0.0, 1.0)
            }
            NameBarPhase::Holding { fade_start_ns } | NameBarPhase::FadingOut { start_ns: fade_start_ns, .. } => {
                if now_ns < fade_start_ns { return 1.0; }
                if reduced { return 0.0; }
                let eased = Self::fade_transition()
                    .progress(now_ns.saturating_sub(fade_start_ns))
                    .unwrap_or(1.0);
                (1.0 - eased).clamp(0.0, 1.0)
            }
        }
    }

    pub fn settings_bar_opacity(&self, now_ns: u64, reduced: bool) -> f32 {
        (1.0 - self.opacity(now_ns, reduced)).clamp(0.0, 1.0)
    }

    pub fn is_visible(&self, now_ns: u64, reduced: bool) -> bool {
        self.opacity(now_ns, reduced) > 0.001 || (!reduced && self.active_fade().is_some())
    }

    pub fn is_fading(&self, now_ns: u64, reduced: bool) -> bool {
        if reduced {
            return false;
        }
        match self.phase {
            NameBarPhase::FadingIn { end_ns, .. } => now_ns < end_ns,
            NameBarPhase::Holding { fade_start_ns } | NameBarPhase::FadingOut { start_ns: fade_start_ns, .. } => {
                now_ns >= fade_start_ns && now_ns < fade_start_ns.saturating_add(Self::fade_duration_ns())
            }
            _ => false,
        }
    }

    pub fn step(&mut self, now_ns: u64, reduced: bool) -> bool {
        let mut changed = false;
        if let NameBarPhase::FadingIn { end_ns, fade_out_at_ns, .. } = self.phase
            && (reduced || now_ns >= end_ns)
        {
            self.phase = match fade_out_at_ns {
                Some(fade_start_ns) => NameBarPhase::Holding { fade_start_ns },
                None => NameBarPhase::Active,
            };
            changed = true;
        }
        match self.phase {
            NameBarPhase::Holding { fade_start_ns } if now_ns >= fade_start_ns => {
                let fade_ns = Self::fade_duration_ns();
                let end_ns = fade_start_ns.saturating_add(fade_ns);
                if reduced || fade_ns == 0 || now_ns >= end_ns {
                    self.phase = NameBarPhase::Hidden;
                    self.locked_rect = None;
                } else {
                    self.phase = NameBarPhase::FadingOut { start_ns: fade_start_ns, end_ns };
                }
                true
            }
            NameBarPhase::FadingOut { end_ns, .. } if reduced || now_ns >= end_ns => {
                self.phase = NameBarPhase::Hidden;
                self.locked_rect = None;
                true
            }
            _ => changed,
        }
    }

    pub fn place(&mut self, area: Rect, theme: &CapyTheme, names: &[&str]) -> Rect {
        let label = theme.metrics.typography.label;
        let key = hash_key((names, label.size.to_bits(), label.weight.to_bits(), label.line_height.to_bits()));
        if self.measure_key != key || self.measure_key == 0 {
            self.max_name_width = with_shared_measurer(|cached| {
                let style = TextStyle::new(label.size)
                    .with_weight(label.weight)
                    .with_line_height(Some(label.line_height / label.size.max(1.0)));
                names.iter().fold(0.0_f32, |widest, name| {
                    widest.max(cached.measure(TextMeasureRequest::new(name, style).with_max_lines(Some(1))).width.ceil())
                })
            });
            self.measure_key = key;
        }
        let dots_w = workspace_name_dots_width(names.len());
        let width = (self.max_name_width.max(dots_w) + CANVAS_BAR_TEXT_PAD_X * 2.0)
            .max(WORKSPACE_NAME_BAR_MIN_WIDTH);
        let height = WORKSPACE_NAME_BAR_HEIGHT.min(area.height.max(0.0));
        let (placed, _) = layer_ui::place_canvas_bar(
            crate::theme::rect_to_bounds(area),
            &[],
            None,
            [width, height],
            layer_ui::CanvasBarPlacement::BottomEdge,
        );
        bounds_to_rect(placed)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn paint_in_rect<T, O>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &CapyTheme,
        bar: Rect,
        names: &[&str],
        active: usize,
        offset_pages: f32,
        vertical: bool,
        opacity: f32,
    ) -> Rect {
        let opacity = opacity.clamp(0.0, 1.0);
        if opacity <= 0.001 || names.is_empty() || bar.is_empty() {
            return bar;
        }
        let count = names.len();
        let active = active.min(count - 1);
        let (m, c) = (&theme.metrics, &theme.palette);
        let (radii, _control, base_text) = workspace_name_text_base(bar, theme, count >= 2);
        let stride = workspace_name_label_step(bar, vertical);
        let cursor = active as f32 + offset_pages;
        let first = (cursor.floor() as isize).clamp(0, (count - 1) as isize) as usize;
        let last = (cursor.ceil() as isize).clamp(0, (count - 1) as isize) as usize;
        let dot_active = cursor.round().clamp(0.0, (count - 1) as f32) as usize;

        ctx.with_opacity(opacity, |ctx| {
            paint_canvas_bar_surface(ctx, theme, bar);
            ctx.with_clip(bar, radii, |ctx| {
                for (index, &name) in names.iter().enumerate().take(last + 1).skip(first) {
                    let shift = (index as f32 - cursor) * stride;
                    let slot = if vertical { base_text.translate(0.0, shift) } else { base_text.translate(shift, 0.0) };
                    ctx.declare(slot)
                        .text(name, m.typography.label, c.text, TextAlign::Center)
                        .text_truncate(TextTruncate::Ellipsis)
                        .max_lines(Some(1))
                        .finish();
                }
                paint_workspace_name_dots(ctx, theme, bar, dot_active, count);
            });
        });
        bar
    }

    #[allow(clippy::too_many_arguments)]
    pub fn paint_in_rect_retained<T, O>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &CapyTheme,
        bar: Rect,
        names: &[&str],
        vertical: bool,
        label_transform: TransformId,
        dot_transform: TransformId,
    ) -> Rect {
        if names.is_empty() || bar.is_empty() {
            return bar;
        }
        let count = names.len();
        let (m, c) = (&theme.metrics, &theme.palette);
        let (radii, control, base_text) = workspace_name_text_base(bar, theme, count >= 2);
        let step = workspace_name_label_step(bar, vertical);

        paint_canvas_bar_surface(ctx, theme, bar);
        ctx.with_clip(bar, radii, |ctx| {
            ctx.with_clip(control, Radii::ZERO, |ctx| {
                ctx.with_transform(label_transform, |ctx| {
                    for (index, &name) in names.iter().enumerate() {
                        let shift = index as f32 * step;
                        let slot = if vertical { base_text.translate(0.0, shift) } else { base_text.translate(shift, 0.0) };
                        ctx.declare(slot)
                            .text(name, m.typography.label, c.text, TextAlign::Center)
                            .text_truncate(TextTruncate::Ellipsis)
                            .max_lines(Some(1))
                            .finish();
                    }
                });
            });
            paint_workspace_name_dots_retained(ctx, theme, bar, count, dot_transform);
        });
        bar
    }

    #[allow(clippy::too_many_arguments)]
    pub fn paint<T, O>(
        &mut self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &CapyTheme,
        area: Rect,
        names: &[&str],
        active: usize,
        offset_pages: f32,
        vertical: bool,
        opacity: f32,
    ) -> Rect {
        let bar = self.place(area, theme, names);
        self.paint_in_rect(ctx, theme, bar, names, active, offset_pages, vertical, opacity)
    }
}

fn tile_view_glyph(tile: &PhoneTileView, colors: Option<ColorPair>) -> ControlGlyph {
    match colors.filter(|_| {
        tile.tile.as_ref().is_some_and(|v| v.resolved_control == ToolbarControl::Color)
            || tile.kind == PhoneTileKind::Control(ToolbarControl::Color)
    }) {
        Some(pair) => ControlGlyph::Colors(pair),
        None => ControlGlyph::static_symbol(tile.icon.unwrap_or("menu")),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn paint_phone_grid_content<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    grid_rect: Rect,
    tiles: &[PhoneTileView],
    tile_rects: &[Rect],
    tile_size: f32,
    icon_size: f32,
    capy_icon_size: f32,
    lifted: Option<usize>,
    lifted_removing: bool,
    colors: Option<ColorPair>,
    mut state_for: impl FnMut(&mut PaintCtx<'_, T, O>, usize, &PhoneTileView, Rect) -> Interaction,
) -> Radii {
    if grid_rect.is_empty() { return Radii::ZERO; }
    let radii = tile_radii(Rect::from_size([tile_size; 2]), None);
    header_pill(ctx, theme, CapySurface::HeaderBar, grid_rect, radii);
    let mut draw_one = |ctx: &mut PaintCtx<'_, T, O>, index: usize, tile: &PhoneTileView, rect: Rect, is_lifted: bool| {
        let state = state_for(ctx, index, tile, rect)
            .with(Interaction::SELECTED, tile.selected)
            .with(Interaction::DISABLED, !tile.enabled);
        let has_variants = tile.tile.as_ref().is_some_and(|v| v.has_variants);
        let sz = if tile.kind == PhoneTileKind::Capy { capy_icon_size } else { icon_size };
        let button = TileButton {
            variant_marker: has_variants.then_some(rect),
            sheet_open: tile.sheet_open,
            ..TileButton::new(rect, tile_view_glyph(tile, colors), sz, state, TileSurface::Glass { on_title_bar: true })
        };
        let ghost = is_lifted.then(|| ctk::PickupGhost { rect, removing: lifted_removing }.begin(ctx, theme));
        button.pressed(ctx, theme, ("phone-tile", tile.id), |ctx, button| { button.paint(ctx, theme); });
        if let Some(scope) = ghost { scope.end(ctx); }
    };
    ctx.with_clip(grid_rect, radii, |ctx| {
        for (index, tile) in tiles.iter().enumerate() {
            if lifted == Some(index) { continue; }
            let Some(&rect) = tile_rects.get(index).filter(|r| !r.is_empty()) else { continue };
            draw_one(ctx, index, tile, rect, false);
        }
    });
    if let Some(index) = lifted
        && let Some(tile) = tiles.get(index)
        && let Some(&rect) = tile_rects.get(index).filter(|r| !r.is_empty())
    {
        draw_one(ctx, index, tile, rect, true);
    }
    radii
}

#[derive(Clone, Copy)]
pub struct PhoneGridPreviewSpec<'a> {
    pub bounds: Rect,
    pub preview: &'a PhoneGridInsertPreview,
    pub color_pair: Option<ColorPair>,
    pub max_cols: usize,
    pub landscape: bool,
    pub swapped: bool,
    pub drag: Option<PhoneGridPreviewDrag>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PhoneGridPreviewDrag {
    pub insert_index: usize,
    pub offset: [f32; 2],
}

#[derive(Clone, Debug, PartialEq)]
pub struct PhoneGridPreviewLayout {
    pub cols: usize,
    pub rows: usize,
    pub tile_size: f32,
    pub tile_gap: f32,
    pub grid_rect: Rect,
    pub tile_rects: Vec<Rect>,
    pub insert_index: usize,
    pub inserted_count: usize,
}

impl PhoneGridPreviewLayout {
    pub fn preferred_height(
        preview: &PhoneGridInsertPreview,
        max_cols: usize,
        available_width: f32,
        landscape: bool,
    ) -> f32 {
        let (cols, rows) = preview.shape_for_max_cols(max_cols.max(1));
        if cols == 0 || rows == 0 { return PhoneLayout::TILE_SIZE; }
        let (vis_cols, vis_rows) = if landscape { (rows, cols) } else { (cols, rows) };
        let natural_w = vis_cols as f32 * PhoneLayout::TILE_STEP - PhoneLayout::TILE_GAP;
        let natural_h = vis_rows as f32 * PhoneLayout::TILE_STEP - PhoneLayout::TILE_GAP;
        let scale = if available_width > 0.0 { (available_width / natural_w.max(1.0)).min(1.0) } else { 1.0 };
        (natural_h * scale).ceil()
    }

    pub fn insert_tools_preview_height(
        preview: &PhoneGridInsertPreview,
        max_cols: usize,
        available_width: f32,
        page_height: f32,
        landscape: bool,
        theme: &CapyTheme,
    ) -> f32 {
        let overhead = theme.metrics.form.header_height + theme.metrics.spacing.sm + theme.metrics.spacing.md;
        let max_preview = (page_height - overhead - MIN_INSERT_TOOLS_FORM_HEIGHT).max(0.0);
        if max_preview < MIN_PREVIEW_TILE_SIZE {
            return 0.0;
        }
        Self::preferred_height(preview, max_cols, available_width, landscape).min(max_preview)
    }

    pub fn insert_tools_split(
        body: Rect,
        preview: &PhoneGridInsertPreview,
        max_cols: usize,
        landscape: bool,
        swapped: bool,
        theme: &CapyTheme,
    ) -> (Option<Rect>, Rect) {
        if body.is_empty() {
            return (None, Rect::ZERO);
        }
        let gap = theme.metrics.spacing.md;
        if !landscape {
            let max_preview = (body.height - gap - MIN_INSERT_TOOLS_FORM_HEIGHT).max(0.0);
            if max_preview < MIN_PREVIEW_TILE_SIZE {
                return (None, body);
            }
            let prev_h = Self::preferred_height(preview, max_cols, body.width, false).min(max_preview);
            if prev_h <= 0.0 {
                return (None, body);
            }
            let prev_r = Rect::new(body.x, body.y, body.width, prev_h);
            let form_y = prev_r.max_y() + gap;
            let form_r = Rect::new(body.x, form_y, body.width, (body.max_y() - form_y).max(0.0));
            return (Some(prev_r), form_r);
        }

        let (cols, rows) = preview.shape_for_max_cols(max_cols.max(1));
        if cols == 0 || rows == 0 || body.height < MIN_PREVIEW_TILE_SIZE {
            return (None, body);
        }
        let max_col_w = (body.width * 0.30)
            .max(PhoneLayout::TILE_SIZE)
            .min((body.width - gap - MIN_INSERT_TOOLS_FORM_WIDTH).max(0.0));
        if max_col_w < MIN_PREVIEW_TILE_SIZE {
            return (None, body);
        }
        let (vis_cols, vis_rows) = (rows, cols);
        let natural_w = vis_cols as f32 * PhoneLayout::TILE_STEP - PhoneLayout::TILE_GAP;
        let natural_h = vis_rows as f32 * PhoneLayout::TILE_STEP - PhoneLayout::TILE_GAP;
        let scale = if natural_h > 0.0 { (body.height / natural_h).min(1.0) } else { 1.0 };
        let min_gap = PhoneLayout::TILE_GAP * (MIN_PREVIEW_TILE_SIZE / PhoneLayout::TILE_SIZE);
        let min_col_w = vis_cols as f32 * MIN_PREVIEW_TILE_SIZE + vis_cols.saturating_sub(1) as f32 * min_gap;
        let col_w = (natural_w * scale).ceil().max(min_col_w).min(max_col_w);
        let form_w = (body.width - col_w - gap).max(0.0);
        if swapped {
            let form_r = Rect::new(body.x, body.y, form_w, body.height);
            let prev_r = Rect::new(form_r.max_x() + gap, body.y, col_w, body.height);
            (Some(prev_r), form_r)
        } else {
            let prev_r = Rect::new(body.x, body.y, col_w, body.height);
            let form_r = Rect::new(prev_r.max_x() + gap, body.y, form_w, body.height);
            (Some(prev_r), form_r)
        }
    }

    pub fn compute(
        bounds: Rect,
        preview: &PhoneGridInsertPreview,
        max_cols: usize,
        landscape: bool,
        swapped: bool,
    ) -> Self {
        let (cols, rows) = preview.shape_for_max_cols(max_cols.max(1));
        if cols == 0 || rows == 0 || bounds.is_empty() {
            return Self {
                cols, rows, tile_size: 0.0, tile_gap: 0.0, grid_rect: Rect::ZERO,
                tile_rects: Vec::new(), insert_index: preview.insert_index, inserted_count: preview.inserted_count,
            };
        }
        let (vis_cols, total_vis_rows) = if landscape { (rows, cols) } else { (cols, rows) };
        let min_gap = PhoneLayout::TILE_GAP * (MIN_PREVIEW_TILE_SIZE / PhoneLayout::TILE_SIZE);
        let max_fit_rows = ((bounds.height + min_gap) / (MIN_PREVIEW_TILE_SIZE + min_gap)).floor() as usize;
        if max_fit_rows == 0 {
            return Self {
                cols: vis_cols, rows: 0, tile_size: 0.0, tile_gap: 0.0, grid_rect: Rect::ZERO,
                tile_rects: vec![Rect::ZERO; preview.tiles.len()],
                insert_index: preview.insert_index, inserted_count: preview.inserted_count,
            };
        }
        let vis_rows = total_vis_rows.min(max_fit_rows);
        let focus_index = preview.insert_index.min(preview.tiles.len().saturating_sub(1));
        let focus_row = layer_ui::phone_grid_cell_position(focus_index, cols, rows, landscape, swapped).1;
        let row_start = if vis_rows < total_vis_rows {
            focus_row.saturating_sub(vis_rows / 2).min(total_vis_rows - vis_rows)
        } else {
            0
        };
        let row_end = row_start + vis_rows;

        let natural_w = vis_cols as f32 * PhoneLayout::TILE_STEP - PhoneLayout::TILE_GAP;
        let natural_h = vis_rows as f32 * PhoneLayout::TILE_STEP - PhoneLayout::TILE_GAP;
        let scale = (bounds.width / natural_w.max(1.0)).min(bounds.height / natural_h.max(1.0)).min(1.0);
        let tile_size = (PhoneLayout::TILE_SIZE * scale).max(MIN_PREVIEW_TILE_SIZE);
        let tile_gap = PhoneLayout::TILE_GAP * scale;
        let step = tile_size + tile_gap;
        let grid_w = vis_cols as f32 * tile_size + vis_cols.saturating_sub(1) as f32 * tile_gap;
        let grid_h = vis_rows as f32 * tile_size + vis_rows.saturating_sub(1) as f32 * tile_gap;
        let grid_rect = Rect::new(bounds.x + (bounds.width - grid_w) * 0.5, bounds.y + (bounds.height - grid_h) * 0.5, grid_w, grid_h);
        let tile_rects = (0..preview.tiles.len())
            .map(|i| {
                let (x_idx, y_idx) = layer_ui::phone_grid_cell_position(i, cols, rows, landscape, swapped);
                if y_idx < row_start || y_idx >= row_end {
                    Rect::ZERO
                } else {
                    Rect::new(grid_rect.x + x_idx as f32 * step, grid_rect.y + (y_idx - row_start) as f32 * step, tile_size, tile_size)
                }
            })
            .collect();
        Self { cols: vis_cols, rows: vis_rows, tile_size, tile_gap, grid_rect, tile_rects, insert_index: preview.insert_index, inserted_count: preview.inserted_count }
    }
}

pub fn paint_phone_grid_preview<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    spec: &PhoneGridPreviewSpec<'_>,
) -> PhoneGridPreviewLayout {
    let layout = PhoneGridPreviewLayout::compute(spec.bounds, spec.preview, spec.max_cols, spec.landscape, spec.swapped);
    if layout.grid_rect.is_empty() { return layout; }
    let (m, c) = (&theme.metrics, &theme.palette);
    let radii = tile_radii(Rect::from_size([layout.tile_size; 2]), None);
    super::form::paint_card(ctx, theme, layout.grid_rect, radii.0[0]);
    ctx.record_damage(layout.grid_rect);
    let inserted = |index: usize| (spec.preview.insert_index..spec.preview.insert_index + spec.preview.inserted_count).contains(&index);
    ctx.with_clip(layout.grid_rect, radii, |ctx| {
        for index in (0..spec.preview.tiles.len()).filter(|&index| spec.drag.is_none() || !inserted(index)) {
            paint_preview_tile(ctx, theme, spec, &layout, index);
        }
        if spec.preview.inserted_count == 0 && !layout.tile_rects.is_empty() {
            let bar_w = m.drop_hint_border;
            let marker = if let Some(&cell) = layout.tile_rects.get(spec.preview.insert_index) {
                if spec.landscape {
                    Rect::new(cell.x + m.spacing.xs, cell.y, (cell.width - m.spacing.xs * 2.0).max(4.0), bar_w)
                } else {
                    Rect::new(cell.x, cell.y + m.spacing.xs, bar_w, (cell.height - m.spacing.xs * 2.0).max(4.0))
                }
            } else if let Some(&last) = layout.tile_rects.last() {
                if spec.landscape {
                    Rect::new(last.x + m.spacing.xs, (last.max_y() - bar_w).max(last.y), (last.width - m.spacing.xs * 2.0).max(4.0), bar_w)
                } else {
                    Rect::new((last.max_x() - bar_w).max(last.x), last.y + m.spacing.xs, bar_w, (last.height - m.spacing.xs * 2.0).max(4.0))
                }
            } else {
                Rect::ZERO
            };
            let marker = clear_rounded_corners(marker, layout.grid_rect, radii.0[0], ctx.corner_curve(), !spec.landscape);
            if !marker.is_empty() { ctx.declare(marker).pill().fill(c.accent).finish(); }
        }
    });
    layout
}

pub fn paint_phone_grid_preview_lifted<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, spec: &PhoneGridPreviewSpec<'_>, layout: &PhoneGridPreviewLayout) {
    if spec.drag.is_none() || layout.grid_rect.is_empty() { return; }
    for index in spec.preview.insert_index..spec.preview.insert_index + spec.preview.inserted_count {
        paint_preview_tile(ctx, theme, spec, layout, index);
    }
}

fn paint_preview_tile<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, spec: &PhoneGridPreviewSpec<'_>, layout: &PhoneGridPreviewLayout, index: usize) {
    let (from, count) = (spec.preview.insert_index, spec.preview.inserted_count);
    let inserted = (from..from + count).contains(&index);
    let rect = match spec.drag {
        Some(drag) if inserted => layout.tile_rects[index].translate(drag.offset[0], drag.offset[1]),
        Some(drag) => {
            let existing = if index < from { index } else { index - count };
            layout.tile_rects.get(if existing < drag.insert_index { existing } else { existing + count }).copied().unwrap_or(Rect::ZERO)
        }
        None => layout.tile_rects[index],
    };
    if rect.is_empty() { return; }
    let tile = &spec.preview.tiles[index];
    let scale = (layout.tile_size / PhoneLayout::TILE_SIZE).clamp(0.35, 1.0);
    let size = if tile.kind == PhoneTileKind::Capy { layout.tile_size * CAPY_ICON_RATIO } else { layer_ui::HeaderSize::Medium.icon() as f32 * scale };
    let has_variants = tile.tile.as_ref().is_some_and(|v| v.has_variants);
    let state = Interaction::default().with(Interaction::SELECTED, inserted).with(Interaction::DISABLED, !tile.enabled);
    let lifted = spec.drag.is_some() && inserted;
    let button = TileButton {
        variant_marker: has_variants.then_some(rect),
        ..TileButton::new(rect, tile_view_glyph(tile, spec.color_pair), size, state, TileSurface::Glass { on_title_bar: true })
    };
    let ghost = lifted.then(|| ctk::PickupGhost { rect, removing: false }.begin(ctx, theme));
    button.paint(ctx, theme);
    if let Some(scope) = ghost { scope.end(ctx); }
    if inserted && !lifted {
        ctx.declare(rect).radii(tile_radii(rect, None)).border(Border::new(theme.palette.accent, theme.metrics.border.emphasis)).finish();
    }
}

fn clear_rounded_corners(bar: Rect, grid: Rect, radius: f32, curve: CornerCurve, upright: bool) -> Rect {
    let [near, far] = if upright { [bar.y - grid.y, grid.max_y() - bar.max_y()] } else { [bar.x - grid.x, grid.max_x() - bar.max_x()] };
    let inset = radius * curve.inset_at((radius - near.min(far)) / radius.max(f32::EPSILON));
    if upright {
        Rect::new(bar.x.max(grid.x + inset).min(grid.max_x() - inset - bar.width), bar.y, bar.width, bar.height)
    } else {
        Rect::new(bar.x, bar.y.max(grid.y + inset).min(grid.max_y() - inset - bar.height), bar.width, bar.height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::capture;
    use ctk_scene::{DrawCmd, ShapeKind};
    use layer_ui::{CommandId, DockLayout, PhoneSheetKind, WorkspacePreset};

    const MS: u64 = 1_000_000;

    fn phone_layout(viewport: [f32; 2], safe: [f32; 4], corners: [f32; 4], swapped: bool) -> PhoneLayout {
        let dock = DockLayout::default();
        PhoneLayout::resolve(&dock, WorkspacePreset::Painter, viewport, safe, safe, corners, [0.0; 2], [0; 2], swapped, false)
            .expect("phone layout")
    }

    #[test]
    fn edge_sheet_sample_clears_gap_retains_frame_computes_corners_grip_and_alert() {
        let theme = CapyTheme::dark_default();
        let inner = theme.metrics.radius.surface;
        let sheet_radius = PhoneLayout::drawer_scale().corner_radius();
        let pad = PhoneLayout::drawer_scale().padding();

        let portrait = phone_layout([390.0, 844.0], [0.0, 0.0, 0.0, 34.0], [44.0; 4], false);
        let policy = portrait.sheet_policy(PhoneSheetKind::Menu, None, false);
        let open_extent = policy.stops[policy.initial_stop];
        let open = EdgeSheetSample::from_policy(portrait.viewport, &policy, open_extent, 52.0, &theme);
        assert_eq!(open.edge, Edge::Bottom);
        assert_eq!(open.offset, [0.0, 0.0]);
        assert_eq!(open.outer_radii, Radii::new(sheet_radius, sheet_radius, 36.0, 36.0));
        assert_eq!(open.inner_radii, Radii::uniform(inner));
        assert_eq!(open.content_rect.y, open.open_rect.y);
        let grip = open.grip_rect.expect("grip");
        assert_eq!([grip.width, grip.height], [EDGE_SHEET_GRIP_LENGTH, EDGE_SHEET_GRIP_THICKNESS]);
        assert!((grip.y - open.open_rect.y - EDGE_SHEET_GRIP_INSET).abs() < 0.01);
        assert!(grip.max_y() <= open.open_rect.y + pad);
        let hit = open.grip_hit.expect("grip hit");
        assert!(hit.contains([grip.x + grip.width * 0.5, grip.y + grip.height * 0.5]));
        assert!(hit.x > open.open_rect.x && hit.max_x() < open.open_rect.max_x());
        assert_eq!(hit.height, EDGE_SHEET_GRIP_HIT_DEPTH);
        let band = open.grip_band_hit(pad).expect("grip band hit");
        assert_eq!(band.y, open.open_rect.y);
        assert_eq!(band.height, pad);
        assert!(band.contains([grip.x + grip.width * 0.5, grip.y + grip.height * 0.5]));
        assert_eq!(open.footer_rect.expect("footer").height, 52.0);
        assert!(open.content_rect.max_y() <= open.footer_rect.unwrap().y + 0.5);

        let half = EdgeSheetSample::from_policy(portrait.viewport, &policy, open_extent * 0.5, 52.0, &theme);
        assert_eq!(half.open_rect, open.open_rect);
        assert!(half.offset[1] > 0.0);

        let closed = EdgeSheetSample::from_policy(portrait.viewport, &policy, 0.0, 52.0, &theme);
        assert!(closed.visible_rect.is_empty());
        assert!(closed.surface_rect().y >= portrait.viewport[1] - 0.5);

        let expanded_extent = *policy.stops.last().expect("expanded stop");
        let hold_above_open = open_extent + 10.0;
        assert_eq!(EdgeSheetSample::retained_extent(&policy, 0.0), open_extent);
        assert_eq!(EdgeSheetSample::retained_extent(&policy, open_extent * 0.5), open_extent);
        assert_eq!(EdgeSheetSample::retained_extent(&policy, open_extent), open_extent);
        assert_eq!(EdgeSheetSample::retained_extent(&policy, hold_above_open), hold_above_open);
        assert_eq!(EdgeSheetSample::retained_extent(&policy, expanded_extent), expanded_extent);
        assert_eq!(EdgeSheetSample::retained_extent(&policy, expanded_extent + 24.0), expanded_extent + 24.0);
        let retained_half = EdgeSheetSample::for_retained(portrait.viewport, &policy, open_extent * 0.5, 52.0, &theme);
        assert_eq!(retained_half.open_rect, open.open_rect);
        assert_eq!(retained_half.offset, [0.0, 0.0]);
        let retained_hold = EdgeSheetSample::for_retained(
            portrait.viewport,
            &policy,
            hold_above_open,
            EDGE_SHEET_FILTER_FOOTER_HEIGHT,
            &theme,
        );
        assert_eq!(retained_hold.open_rect.height, hold_above_open);
        assert_eq!(retained_hold.offset, [0.0, 0.0]);
        let hold_footer = retained_hold.footer_rect.expect("held footer");
        assert!(hold_footer.max_y() <= portrait.viewport[1], "held footer {hold_footer:?} fell below viewport");
        assert_eq!(retained_hold.open_rect.max_y(), open.open_rect.max_y());
        let (hold_vis, hold_off) = EdgeSheetSample::live_offset(portrait.viewport, &policy, hold_above_open, &theme);
        assert_eq!(hold_off, [0.0, 0.0]);
        assert_eq!(hold_vis, retained_hold.visible_rect);
        let (closed_vis, closed_off) = EdgeSheetSample::live_offset(portrait.viewport, &policy, 0.0, &theme);
        assert_eq!((closed_vis, closed_off), (closed.visible_rect, closed.offset));
        let (half_vis, half_off) = EdgeSheetSample::live_offset(portrait.viewport, &policy, open_extent * 0.5, &theme);
        assert_eq!((half_vis, half_off), (half.visible_rect, half.offset));
        let (open_vis, open_off) = EdgeSheetSample::live_offset(portrait.viewport, &policy, open_extent, &theme);
        assert_eq!((open_vis, open_off), (open.visible_rect, [0.0, 0.0]));

        let search_policy = portrait.sheet_policy(PhoneSheetKind::CommandSearch, None, false);
        assert!(search_policy.starts_expanded);
        let search_expanded = *search_policy.stops.last().expect("search expanded stop");
        let search_open = search_policy.stops[1];
        let mut prev_top = f32::INFINITY;
        for travel in [0.0, 100.0, search_open, search_open + 1.0, search_expanded] {
            let sample = EdgeSheetSample::from_policy(portrait.viewport, &search_policy, travel, 0.0, &theme);
            let retained = EdgeSheetSample::for_retained(portrait.viewport, &search_policy, travel, 0.0, &theme);
            let (vis, off) = EdgeSheetSample::live_offset(portrait.viewport, &search_policy, travel, &theme);
            let placed = retained.open_rect.translate(off[0], off[1]);
            assert_eq!(placed, sample.surface_rect());
            assert_eq!(vis, sample.visible_rect);
            if travel == 0.0 {
                assert!(vis.is_empty(), "search at travel 0 must hide completely: {vis:?}");
            } else {
                assert!(placed.y < prev_top, "search top must decrease monotonically at travel {travel}: {} vs {prev_top}", placed.y);
            }
            prev_top = placed.y;
        }

        let wide_land = phone_layout([844.0, 390.0], [0.0; 4], [0.0; 4], false);
        let wide_policy = wide_land.sheet_policy(PhoneSheetKind::Menu, None, false);
        let wide_open = wide_policy.stops[wide_policy.initial_stop];
        let open_left = EdgeSheetSample::live_offset(wide_land.viewport, &wide_policy, wide_open, &theme).0.x;
        let filter_bar = layer_ui::Bounds {
            x: open_left - 180.0,
            y: 342.0,
            width: 176.0,
            height: 40.0,
        };
        let key_frame0 = edge_sheet_retained_key(&wide_policy, false, wide_open, 0.0, &wide_land, Some(filter_bar), &theme);
        let key_open = edge_sheet_retained_key(&wide_policy, false, wide_open, wide_open, &wide_land, Some(filter_bar), &theme);
        let key_hold = edge_sheet_retained_key(&wide_policy, false, wide_open, wide_open + 10.0, &wide_land, Some(filter_bar), &theme);
        assert!(!key_frame0.filter_covered);
        assert!(!key_open.filter_covered);
        assert_eq!(key_frame0, key_open);
        assert!(key_hold.filter_covered);
        assert_ne!(key_hold, key_open);

        let portrait_bar = layer_ui::Bounds { x: 100.0, y: 780.0, width: 190.0, height: 40.0 };
        let p_frame0 = edge_sheet_retained_key(&policy, false, open_extent, 0.0, &portrait, Some(portrait_bar), &theme);
        let p_near = edge_sheet_retained_key(&policy, false, open_extent, 10.0, &portrait, Some(portrait_bar), &theme);
        let p_touch = edge_sheet_retained_key(&policy, false, open_extent, 60.0, &portrait, Some(portrait_bar), &theme);
        let p_open = edge_sheet_retained_key(&policy, false, open_extent, open_extent, &portrait, Some(portrait_bar), &theme);
        assert!(!p_frame0.filter_covered);
        assert!(!p_near.filter_covered);
        assert!(p_touch.filter_covered);
        assert!(p_open.filter_covered);
        assert_ne!(p_frame0, p_open);

        for vp in [[390.0, 844.0], [844.0, 390.0]] {
            let layout = phone_layout(vp, [0.0; 4], [0.0; 4], false);
            let sp = layout.sheet_policy(PhoneSheetKind::CommandSearch, None, false);
            assert!(sp.starts_expanded);
            let s_open = sp.stops[1];
            let s_exp = *sp.stops.last().expect("search expanded");
            let mid = (s_open + s_exp) * 0.5;
            let (vis0, _) = EdgeSheetSample::live_offset_slide(vp, &sp, s_exp, 0.0, &theme);
            assert!(vis0.is_empty(), "vp={vp:?} search must be empty at travel 0");
            for &(slide_ext, live_ext) in &[
                (s_exp, s_exp),
                (s_open, s_exp),
                (s_open, mid),
                (s_open, s_open),
                (s_open, mid),
                (s_open, s_exp),
            ] {
                let retained = EdgeSheetSample::for_retained_slide(
                    vp,
                    &sp,
                    slide_ext,
                    live_ext,
                    EDGE_SHEET_FILTER_FOOTER_HEIGHT,
                    &theme,
                );
                let (vis, off) = EdgeSheetSample::live_offset_slide(vp, &sp, slide_ext, live_ext, &theme);
                let placed = retained.open_rect.translate(off[0], off[1]);
                assert_eq!(off, [0.0, 0.0], "vp={vp:?} slide={slide_ext} live={live_ext} must stay anchored");
                assert_eq!(vis, placed);
                assert!(placed.x >= 0.0 && placed.y >= 0.0, "vp={vp:?} placed={placed:?}");
                assert!(placed.max_x() <= vp[0] && placed.max_y() <= vp[1], "vp={vp:?} placed={placed:?}");
                let footer = retained.footer_rect.expect("search footer").translate(off[0], off[1]);
                assert!(footer.x >= 0.0 && footer.y >= 0.0, "vp={vp:?} footer={footer:?}");
                assert!(footer.max_x() <= vp[0] && footer.max_y() <= vp[1], "vp={vp:?} footer={footer:?}");
            }
            let (close_vis0, _) = EdgeSheetSample::live_offset_slide(vp, &sp, s_open, 0.0, &theme);
            assert!(close_vis0.is_empty(), "vp={vp:?} closing from open must clear viewport at 0");
        }

        let menu_spec = phone_menu_swipe_settle_spec(320.0);
        assert_eq!(menu_spec.snaps, ctk::SnapPoints::Points(vec![0.0, 320.0]));
        assert_eq!(menu_spec.free, [0.0, 320.0]);

        for swapped in [false, true] {
            let land = phone_layout([844.0, 390.0], [20.0, 0.0, 20.0, 12.0], [40.0; 4], swapped);
            let lp = land.sheet_policy(PhoneSheetKind::Menu, None, false);
            let lc = EdgeSheetSample::from_policy(land.viewport, &lp, 0.0, 0.0, &theme);
            assert!(lc.visible_rect.is_empty(), "swapped={swapped} must clear gap at 0");
            let lo = EdgeSheetSample::from_policy(land.viewport, &lp, lp.stops[lp.initial_stop], 0.0, &theme);
            let lgrip = lo.grip_hit.expect("landscape grip hit");
            let lpill = lo.grip_rect.expect("landscape grip pill");
            let lband = lo.grip_band_hit(pad).expect("landscape grip band");
            assert!(lband.contains([lpill.x + lpill.width * 0.5, lpill.y + lpill.height * 0.5]));
            assert_eq!(lo.content_rect.y, lo.open_rect.y);
            if swapped {
                assert_eq!(lo.content_rect.max_x(), lo.open_rect.max_x());
                assert_eq!(lgrip.max_x(), lo.open_rect.max_x());
                assert_eq!(lband.width, pad);
            } else {
                assert_eq!(lo.content_rect.x, lo.open_rect.x);
                assert_eq!(lgrip.x, lo.open_rect.x);
                assert_eq!(lband.width, pad);
            }
            let expected_pad_x = lp.layout.content_padding[0] + lp.layout.content_padding[2];
            assert_eq!(
                sheet_natural_extent(&lp, 260.0, 500.0, 16.0, &theme),
                260.0 + expected_pad_x + 16.0
            );
        }
        assert_eq!(
            sheet_natural_extent(&policy, 260.0, 500.0, 16.0, &theme),
            500.0 + policy.layout.content_padding[1] + policy.layout.content_padding[3] + 16.0
        );

        let updated_footer = open.with_footer_height(100.0);
        assert_eq!(updated_footer.footer_height(), 100.0);
        assert_eq!(updated_footer.footer_rect.expect("resized footer").height, 100.0);
        assert_eq!(updated_footer.content_rect.max_y(), updated_footer.footer_rect.unwrap().y);

        let mut top_policy = policy.clone();
        top_policy.edge = Edge::Top;
        top_policy.closed_travel = 208.0;
        top_policy.layout.edge = Edge::Top;
        top_policy.layout.corner_radii = [32.0, 32.0, inner, inner];
        top_policy.layout.open = layer_ui::Bounds { x: 8.0, y: 8.0, width: 374.0, height: 200.0 };
        top_policy.layout.expanded = layer_ui::Bounds { x: 8.0, y: 8.0, width: 374.0, height: 300.0 };
        let top_closed = EdgeSheetSample::from_policy([390.0, 844.0], &top_policy, 0.0, 0.0, &theme);
        assert!(top_closed.visible_rect.is_empty());
        assert!(top_closed.surface_rect().max_y() <= 0.5);
        let top_open = EdgeSheetSample::from_policy([390.0, 844.0], &top_policy, 200.0, 0.0, &theme);
        assert_eq!(top_open.outer_radii, Radii::new(32.0, 32.0, inner, inner));
        assert!(top_open.grip_rect.expect("top grip").y > top_open.open_rect.y);
        assert_eq!(top_open.grip_hit.expect("top grip hit").max_y(), top_open.open_rect.max_y());
        assert_eq!(top_open.grip_band_hit(pad).expect("top grip band").height, pad);

        let mut kb_policy = policy.clone();
        kb_policy.layout.corner_radii = [inner; 4];
        let kb_open = EdgeSheetSample::from_policy(portrait.viewport, &kb_policy, open_extent, 0.0, &theme);
        assert_eq!(kb_open.outer_radii, Radii::uniform(inner));

        let mut alert_policy = portrait.sheet_policy(PhoneSheetKind::Alert, None, false);
        alert_policy.layout.corner_radii = [inner; 4];
        let alert = EdgeSheetSample::for_alert(portrait.viewport, &alert_policy, 180.0, &theme);
        assert!(!alert.show_grip && alert.grip_rect.is_none() && alert.grip_hit.is_none());
        assert_eq!(alert.content_rect.y, alert.open_rect.y);
        assert_eq!(alert.offset, [0.0, 0.0]);
        assert_eq!(alert.outer_radii, Radii::uniform(inner));
        assert_eq!(alert_inner_width(portrait.viewport, &alert_policy, 16.0), alert.content_rect.width - 32.0);
        assert_eq!(alert_inner_width([120.0, 200.0], &alert_policy, 200.0), ALERT_MIN_INNER_WIDTH);

        let (_, cmds) = capture([390.0, 844.0], |ctx| {
            paint_edge_sheet(ctx, &theme, &open, None, GlassMode::CanvasBlur, |_, _| ())
        });
        assert!(cmds.iter().any(|c| matches!(c, DrawCmd::GlassPanel { shape: ShapeKind::Squircle, .. })));
        assert!(cmds.iter().any(|c| matches!(c, DrawCmd::QuadSdf { rect, shape: ShapeKind::Circle, .. } if *rect == grip)));

        let sheet_tx = TransformId::press_slot(1);
        let (_, tx_cmds) = capture([390.0, 844.0], |ctx| {
            paint_edge_sheet(ctx, &theme, &half, Some(sheet_tx), GlassMode::CanvasBlur, |_, local| {
                assert_eq!(local.offset, [0.0, 0.0]);
                assert_eq!(local.content_rect, open.content_rect);
            })
        });
        assert!(tx_cmds.iter().any(|c| matches!(c, DrawCmd::GlassPanel { rect, transform, .. } if *rect == open.open_rect && *transform == sheet_tx)));
    }

    #[test]
    fn workspace_name_bar_state_holds_after_settle_fades_and_paints_surface_and_dots() {
        let theme = CapyTheme::dark_default();
        let names = ["Sketch", "Paint", "Photo"];
        let area = Rect::new(0.0, 120.0, 390.0, 700.0);
        let mut state = WorkspaceNameBarState::new();
        assert!(!state.is_visible(0, false));
        state.begin_swipe();
        assert!(state.is_active());
        assert_eq!(state.opacity(10 * MS, false), 1.0);
        assert_eq!(state.next_deadline_ns(), None);
        assert_eq!(state.fade_started_ns(), None);

        let settle_ns = 300 * MS;
        let hold_ns = theme.metrics.phone_motion.name_bar_hold_ns;
        state.arm_hold(settle_ns);
        let fade_start = settle_ns + hold_ns;
        assert_eq!(state.opacity(fade_start - MS, false), 1.0);
        assert_eq!(state.next_deadline_ns(), Some(fade_start));
        assert_eq!(state.fade_started_ns(), None);
        assert!(state.step(fade_start, false));
        assert_eq!(state.fade_started_ns(), Some(fade_start));
        let fade_end = state.next_deadline_ns().expect("fade end deadline");
        assert!(fade_end > fade_start);
        let mid = fade_start + 90 * MS;
        let mid_op = state.opacity(mid, false);
        assert!(mid_op > 0.0 && mid_op < 1.0);
        assert!(state.is_fading(mid, false));
        assert_eq!(state.opacity(fade_start, true), 0.0);
        assert!(state.step(fade_end, false));
        assert_eq!(state.next_deadline_ns(), None);
        assert_eq!(state.fade_started_ns(), None);
        assert!(!state.is_visible(fade_end, false));

        let (bar_rect, cmds) = capture([390.0, 844.0], |ctx| {
            state.paint(ctx, &theme, area, &names, 1, 0.25, false, 1.0)
        });
        assert_eq!(bar_rect.height, WORKSPACE_NAME_BAR_HEIGHT);
        assert_eq!(bar_rect.height, super::super::header::CANVAS_BAR_HEIGHT_PX);
        assert!(cmds.iter().any(|c| matches!(c, DrawCmd::GlassPanel { rect, .. } if *rect == bar_rect)));
        let texts: Vec<&str> = cmds.iter().filter_map(|c| match c { DrawCmd::TextRun(r) => Some(r.text.as_ref()), _ => None }).collect();
        assert!(texts.contains(&"Paint") && texts.contains(&"Photo"));

        let shared_bar = Rect::new(81.0, 843.0, 250.0, super::super::header::CANVAS_BAR_HEIGHT_PX);
        let (painted_rect, shared_cmds) = capture([412.0, 891.0], |ctx| {
            state.paint_in_rect(ctx, &theme, shared_bar, &names, 0, 0.0, false, 1.0)
        });
        assert_eq!(painted_rect, shared_bar);
        let expected_control = workspace_name_control_rect(shared_bar, &theme, true);
        let expected_dots = workspace_name_dots_rect(shared_bar, names.len());
        let text_run = shared_cmds.iter().find_map(|c| match c { DrawCmd::TextRun(r) => Some(r), _ => None }).expect("name text run");
        assert!(text_run.rect.y >= expected_control.y - 0.5 && text_run.rect.max_y() <= expected_control.max_y() + 0.5);
        let dot_ys: Vec<f32> = shared_cmds.iter().filter_map(|c| match c {
            DrawCmd::QuadSdf { rect, shape: ShapeKind::Circle, .. } => Some(rect.y),
            _ => None,
        }).collect();
        assert_eq!(dot_ys.len(), names.len());
        assert!(dot_ys.iter().all(|&y| (y - expected_dots.y).abs() < 0.01));

        let mut cross = WorkspaceNameBarState::new();
        let start_ns = 100 * MS;
        cross.begin_swipe_at(start_ns, false);
        assert!(cross.is_active());
        assert_eq!(cross.active_fade().map(|f| f.started_ns), Some(start_ns));
        assert!(cross.is_visible(start_ns, false));
        let locked = cross.resolve_rect(Some(shared_bar), area, &theme, &names);
        assert_eq!(locked, shared_bar);
        assert_eq!(cross.resolve_rect(None, area, &theme, &names), shared_bar);
        let label_tx = TransformId::press_slot(11);
        let dot_tx = TransformId::press_slot(12);
        let (ret_rect, ret_cmds) = capture([412.0, 891.0], |ctx| {
            cross.paint_in_rect_retained(ctx, &theme, locked, &names, false, label_tx, dot_tx)
        });
        assert_eq!(ret_rect, locked);
        let ret_texts: Vec<(&str, TransformId)> = ret_cmds.iter().filter_map(|c| match c {
            DrawCmd::TextRun(r) => Some((r.text.as_ref(), r.transform)),
            _ => None,
        }).collect();
        assert_eq!(ret_texts, vec![("Sketch", label_tx), ("Paint", label_tx), ("Photo", label_tx)]);
        assert_eq!(
            ret_cmds.iter().filter(|c| matches!(c, DrawCmd::QuadSdf { shape: ShapeKind::Circle, transform, .. } if *transform == dot_tx)).count(),
            1
        );
        assert_eq!(workspace_name_label_offset(locked, 1.0, false), -locked.width);
        assert_eq!(workspace_name_dot_offset(names.len(), 1.0), workspace_name_dot_step());
        let fade_in_end = cross.next_deadline_ns().expect("fade-in end");
        let in_fade = cross.active_fade().expect("active fade-in");
        let set_in_fade = cross.settings_bar_fade().expect("settings fade-out");
        assert!((in_fade.from + set_in_fade.from - 1.0).abs() < 1e-6);
        assert!((in_fade.to + set_in_fade.to - 1.0).abs() < 1e-6);
        assert_eq!(in_fade.started_ns, set_in_fade.started_ns);
        for step in 0..=10 {
            let t = start_ns + (fade_in_end - start_ns) * step / 10;
            let sum = cross.opacity(t, false) + cross.settings_bar_opacity(t, false);
            assert!((sum - 1.0).abs() < 1e-5, "fade-in step {step}: sum={sum}");
        }
        cross.arm_hold(start_ns + 50 * MS);
        assert!(cross.is_holding());
        assert!(cross.step(fade_in_end, false));
        let hold_end = cross.next_deadline_ns().expect("hold end");
        assert!(hold_end >= fade_in_end);
        assert!(cross.step(hold_end, false));
        let fade_out_end = cross.next_deadline_ns().expect("fade-out end");
        let out_fade = cross.active_fade().expect("active fade-out");
        let set_out_fade = cross.settings_bar_fade().expect("settings fade-in");
        assert!((out_fade.from + set_out_fade.from - 1.0).abs() < 1e-6);
        assert!((out_fade.to + set_out_fade.to - 1.0).abs() < 1e-6);
        for step in 0..=10 {
            let t = hold_end + (fade_out_end - hold_end) * step / 10;
            let sum = cross.opacity(t, false) + cross.settings_bar_opacity(t, false);
            assert!((sum - 1.0).abs() < 1e-5, "fade-out step {step}: sum={sum}");
        }
        let mid_out = hold_end + (fade_out_end - hold_end) / 2;
        let expected_mid = cross.opacity(mid_out, false);
        cross.begin_swipe_at(mid_out, false);
        let rebound = cross.active_fade().expect("rebound fade-in");
        assert!((rebound.from - expected_mid).abs() < 1e-5);
        assert_eq!(rebound.to, 1.0);
        let rebound_set = cross.settings_bar_fade().expect("rebound settings fade");
        assert!((rebound.from + rebound_set.from - 1.0).abs() < 1e-5);
        cross.hide();
        assert_eq!(cross.locked_rect(), None);
    }

    #[test]
    fn phone_pager_stride_spans_full_viewport_page_extent() {
        let dock = layer_ui::DockLayout::default();
        let portrait = PhoneLayout::resolve(
            &dock,
            layer_ui::WorkspacePreset::Painter,
            [390.0, 844.0],
            [0.0; 4],
            [0.0; 4],
            [0.0; 4],
            [0.0; 2],
            [0; 2],
            false,
            false,
        )
        .expect("portrait phone layout");
        let landscape = PhoneLayout::resolve(
            &dock,
            layer_ui::WorkspacePreset::Painter,
            [844.0, 390.0],
            [0.0; 4],
            [0.0; 4],
            [0.0; 4],
            [0.0; 2],
            [0; 2],
            false,
            false,
        )
        .expect("landscape phone layout");
        assert_eq!(phone_pager_stride(&portrait), 390.0);
        assert_eq!(phone_pager_stride(&landscape), 390.0);
        assert!(phone_pager_settle_spec(3, 1, 390.0).no_overshoot);
        assert!(!phone_menu_swipe_settle_spec(390.0).no_overshoot);
    }

    fn shapes_at(cmds: &[DrawCmd], at: Rect) -> Vec<(Radii, ShapeKind)> {
        cmds.iter().filter_map(|cmd| match *cmd {
            DrawCmd::QuadSdf { rect, radii, shape, .. } | DrawCmd::GlassPanel { rect, radii, shape, .. } if rect == at => Some((radii, shape)),
            _ => None,
        }).collect()
    }

    fn variant_tile_view(control: ToolbarControl) -> layer_ui::TileView {
        layer_ui::TileView {
            slider_style: Default::default(), menu: true, double_click: None, has_variants: true, tears_bubble: false,
            resolved_control: control, id: None, choice: layer_ui::canonical_tool_choice(control), enabled: false,
            tooltip: String::new(), disabled_reason: None, component: None,
        }
    }

    #[test]
    fn phone_grid_tiles_pill_and_insert_preview_round_at_half_the_tile_size_in_light_and_dark() {
        let grid = Rect::new(20.0, 20.0, 98.0, 48.0);
        let rects = [Rect::new(20.0, 20.0, 48.0, 48.0), Rect::new(70.0, 20.0, 48.0, 48.0)];
        let tiles = [
            PhoneTileView { id: 1, kind: PhoneTileKind::Capy, icon: Some("capy"), label: "Capy".into(), selected: true, enabled: true, sheet_open: false, tile: None },
            PhoneTileView { id: 2, kind: PhoneTileKind::Menu, icon: Some("menu"), label: "Menu".into(), selected: true, enabled: true, sheet_open: true, tile: None },
        ];
        let preview = PhoneGridInsertPreview {
            cols: 3,
            rows: 1,
            tiles: [PhoneTileKind::Capy, PhoneTileKind::Menu, PhoneTileKind::Control(ToolbarControl::Color)].into_iter()
                .map(|kind| PhoneTileView { id: 0, kind, icon: Some("menu"), label: String::new(), selected: false, enabled: true, sheet_open: false, tile: None })
                .collect(),
            insert_index: 1,
            inserted_count: 1,
        };
        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            let (_, cmds) = capture([390.0, 844.0], |ctx| {
                paint_phone_grid_content(ctx, &theme, grid, &tiles, &rects, PhoneLayout::TILE_SIZE, 28.0, 41.0, None, false, None, |_, _, _, _| Interaction::default())
            });
            for at in std::iter::once(grid).chain(rects) {
                let shapes = shapes_at(&cmds, at);
                assert!(!shapes.is_empty(), "{at:?} draws nothing");
                assert!(shapes.iter().all(|&s| s == (Radii::uniform(24.0), ShapeKind::Squircle)), "{at:?}: {shapes:?}");
            }
            for (bounds, full) in [(Rect::new(0.0, 0.0, 300.0, 100.0), true), (Rect::new(0.0, 0.0, 90.0, 100.0), false)] {
                let spec = PhoneGridPreviewSpec { bounds, preview: &preview, color_pair: None, max_cols: 3, landscape: false, swapped: false, drag: None };
                let (layout, cmds) = capture([390.0, 844.0], |ctx| paint_phone_grid_preview(ctx, &theme, &spec));
                let want = Radii::uniform(layout.tile_size / 2.0);
                assert_eq!(full, want == Radii::uniform(24.0), "{layout:?}");
                for at in [layout.grid_rect, layout.tile_rects[1]] {
                    let shapes = shapes_at(&cmds, at);
                    assert!(!shapes.is_empty(), "preview {at:?} draws nothing");
                    assert!(shapes.iter().all(|&s| s == (want, ShapeKind::Squircle)), "preview {at:?}: {shapes:?}");
                }
            }
        }
    }

    #[test]
    fn disabled_phone_tiles_dim_by_the_disabled_token_and_keep_their_variant_marker() {
        let grid = Rect::new(20.0, 20.0, 98.0, 48.0);
        let rects = [Rect::new(20.0, 20.0, 48.0, 48.0), Rect::new(70.0, 20.0, 48.0, 48.0)];
        let brush = ToolbarControl::Command { command: CommandId::DrawingBrush };
        let tiles = [
            PhoneTileView { id: 1, kind: PhoneTileKind::Control(brush), icon: Some("plain"), label: String::new(), selected: false, enabled: false, sheet_open: false, tile: None },
            PhoneTileView { id: 2, kind: PhoneTileKind::Control(brush), icon: Some("variants"), label: String::new(), selected: false, enabled: false, sheet_open: false, tile: Some(variant_tile_view(brush)) },
        ];
        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            let (_, cmds) = capture([390.0, 844.0], |ctx| {
                paint_phone_grid_content(ctx, &theme, grid, &tiles, &rects, PhoneLayout::TILE_SIZE, 28.0, 41.0, None, false, None, |_, _, _, _| Interaction::default())
            });
            let alpha_of = |name: &str| cmds.iter().find_map(|cmd| match cmd {
                DrawCmd::Icon { icon, tint, .. } if icon.as_str() == name => Some(tint[3]),
                _ => None,
            }).unwrap_or_else(|| panic!("{name} icon"));
            assert_eq!(alpha_of("plain"), theme.metrics.field.disabled_opacity);
            assert_eq!(alpha_of("variants"), theme.metrics.field.disabled_opacity);
            assert_eq!(alpha_of("layer-tool-group-symbolic"), theme.palette.text.0[3]);
        }
    }

    #[test]
    fn phone_grid_content_and_insert_preview_paint_faces_underlines_and_landing_border() {
        let theme = CapyTheme::dark_default();
        let grid = Rect::new(20.0, 20.0, 98.0, 48.0);
        let rects = [Rect::new(20.0, 20.0, 48.0, 48.0), Rect::new(70.0, 20.0, 48.0, 48.0)];
        let tiles = [
            PhoneTileView { id: 1, kind: PhoneTileKind::Capy, icon: Some("capy"), label: "Capy".into(), selected: true, enabled: true, sheet_open: true, tile: None },
            PhoneTileView { id: 2, kind: PhoneTileKind::Menu, icon: Some("menu"), label: "Menu".into(), selected: false, enabled: true, sheet_open: false, tile: None },
        ];
        let (_, cmds) = capture([390.0, 844.0], |ctx| {
            paint_phone_grid_content(ctx, &theme, grid, &tiles, &rects, PhoneLayout::TILE_SIZE, 24.0, 41.0, None, false, None, |_, _, _, _| Interaction::default())
        });
        assert!(cmds.iter().any(|c| matches!(c, DrawCmd::GlassPanel { rect, shape: ShapeKind::Squircle, .. } if *rect == grid)));
        assert!(cmds.iter().any(|c| matches!(c, DrawCmd::QuadSdf { rect, fill, .. } if *rect == rects[0] && *fill == theme.palette.header_selection.0)));
        assert!(cmds.iter().any(|c| matches!(c, DrawCmd::QuadSdf { fill, shape: ShapeKind::Circle, .. } if *fill == theme.palette.accent.0)));

        let preview = PhoneGridInsertPreview {
            cols: 4,
            rows: 2,
            tiles: [
                PhoneTileKind::Capy,
                PhoneTileKind::Menu,
                PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::DrawingBrush }),
                PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::Eraser }),
                PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::Select }),
                PhoneTileKind::Control(ToolbarControl::Color),
                PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::Crop }),
                PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::DrawingBrush }),
            ].into_iter().map(|kind| PhoneTileView { id: 0, kind, icon: Some("menu"), label: String::new(), selected: false, enabled: true, sheet_open: false, tile: None }).collect(),
            insert_index: 6,
            inserted_count: 1,
        };
        let (layout, pcmds) = capture([390.0, 844.0], |ctx| {
            paint_phone_grid_preview(
                ctx,
                &theme,
                &PhoneGridPreviewSpec {
                    bounds: Rect::new(16.0, 20.0, 340.0, 120.0),
                    preview: &preview,
                    color_pair: None,
                    max_cols: 7,
                    landscape: false,
                    swapped: false,
                    drag: None,
                },
            )
        });
        assert_eq!((layout.cols, layout.rows), (4, 2));
        assert!(layout.tile_rects[1].x > layout.tile_rects[0].x);
        assert_eq!(layout.tile_rects[1].y, layout.tile_rects[0].y);
        let landing = layout.tile_rects[6];
        assert!(pcmds.iter().any(|c| matches!(c, DrawCmd::QuadSdf { rect, border_color, border_width, .. } if *rect == landing && *border_color == theme.palette.accent.0 && *border_width > 0.0)));

        let land = PhoneGridPreviewLayout::compute(Rect::new(16.0, 20.0, 240.0, 240.0), &preview, 7, true, false);
        assert_eq!((land.cols, land.rows), (2, 4));
        assert_eq!(land.tile_rects[1].x, land.tile_rects[0].x);
        assert!(land.tile_rects[1].y > land.tile_rects[0].y);
        assert!(land.tile_rects[4].x > land.tile_rects[0].x);
        assert_eq!(land.tile_rects[4].y, land.tile_rects[0].y);

        let swapped = PhoneGridPreviewLayout::compute(Rect::new(16.0, 20.0, 240.0, 240.0), &preview, 7, true, true);
        assert_eq!((swapped.cols, swapped.rows), (2, 4));
        assert_eq!(swapped.tile_rects[1].x, swapped.tile_rects[0].x);
        assert!(swapped.tile_rects[1].y > swapped.tile_rects[0].y);
        assert!(swapped.tile_rects[4].x < swapped.tile_rects[0].x);

        let seven = PhoneGridInsertPreview {
            cols: 7,
            rows: 1,
            tiles: preview.tiles[..7].to_vec(),
            insert_index: 5,
            inserted_count: 1,
        };
        let page_h = 390.0;
        let inner_w = 844.0 - theme.metrics.form.sheet_margin * 2.0;
        let capped_h = PhoneGridPreviewLayout::insert_tools_preview_height(&seven, 7, inner_w, page_h, true, &theme);
        let form_h = page_h - theme.metrics.form.header_height - theme.metrics.spacing.sm - capped_h - theme.metrics.spacing.md;
        assert!(capped_h > 0.0);
        assert!(form_h >= MIN_INSERT_TOOLS_FORM_HEIGHT - 0.5, "form height {form_h} < min");
        let land_seven = PhoneGridPreviewLayout::compute(Rect::new(16.0, 52.0, inner_w, capped_h), &seven, 7, true, false);
        assert!(land_seven.grid_rect.height <= capped_h + 0.5);
        assert!(!land_seven.tile_rects[5].is_empty());

        let tight = PhoneGridPreviewLayout::compute(Rect::new(16.0, 52.0, inner_w, 56.0), &seven, 7, true, false);
        assert!(tight.grid_rect.height <= 56.5);
        assert!(tight.rows < 7 && tight.rows >= 1);
        assert!(!tight.tile_rects[5].is_empty());

        let pad = theme.metrics.form.sheet_margin;
        let body_top = theme.metrics.form.header_height + theme.metrics.spacing.sm;
        let portrait_body = Rect::new(pad, body_top, 390.0 - pad * 2.0, 844.0 - body_top);
        let (p_prev, p_form) = PhoneGridPreviewLayout::insert_tools_split(portrait_body, &seven, 6, false, false, &theme);
        let p_prev = p_prev.expect("portrait preview rect");
        assert_eq!(p_prev.width, portrait_body.width);
        assert_eq!(p_form.width, portrait_body.width);
        assert!(p_prev.max_y() <= p_form.y);
        assert!(p_form.height >= MIN_INSERT_TOOLS_FORM_HEIGHT);

        let land_body = Rect::new(pad, body_top, 844.0 - pad * 2.0, 390.0 - body_top);
        let (l_prev, l_form) = PhoneGridPreviewLayout::insert_tools_split(land_body, &seven, 7, true, false, &theme);
        let l_prev = l_prev.expect("landscape left preview rect");
        assert!(l_prev.max_x() <= l_form.x);
        assert_eq!(l_form.y, land_body.y);
        assert_eq!(l_form.height, land_body.height);
        let l_layout = PhoneGridPreviewLayout::compute(l_prev, &seven, 7, true, false);
        assert!(!l_layout.grid_rect.is_empty());
        assert!(l_layout.grid_rect.x >= l_prev.x - 0.5 && l_layout.grid_rect.max_x() <= l_prev.max_x() + 0.5);
        assert!(l_layout.grid_rect.y >= l_prev.y - 0.5 && l_layout.grid_rect.max_y() <= l_prev.max_y() + 0.5);

        let (s_prev, s_form) = PhoneGridPreviewLayout::insert_tools_split(land_body, &seven, 7, true, true, &theme);
        let s_prev = s_prev.expect("landscape swapped right preview rect");
        assert!(s_form.max_x() <= s_prev.x);
        assert_eq!(s_form.y, land_body.y);
        assert_eq!(s_form.height, land_body.height);
        let s_layout = PhoneGridPreviewLayout::compute(s_prev, &seven, 7, true, true);
        assert!(!s_layout.grid_rect.is_empty());
        assert!(s_layout.grid_rect.x >= s_prev.x - 0.5 && s_layout.grid_rect.max_x() <= s_prev.max_x() + 0.5);
        assert!(s_layout.grid_rect.y >= s_prev.y - 0.5 && s_layout.grid_rect.max_y() <= s_prev.max_y() + 0.5);

        let narrow_land = Rect::new(pad, body_top, 180.0, 390.0 - body_top);
        assert_eq!(PhoneGridPreviewLayout::insert_tools_split(narrow_land, &seven, 7, true, false, &theme), (None, narrow_land));
    }

    #[test]
    fn insert_markers_at_the_preview_ends_stay_inside_its_rounded_corners() {
        let theme = CapyTheme::dark_default();
        let tile = |kind| PhoneTileView { id: 0, kind, icon: Some("menu"), label: String::new(), selected: false, enabled: true, sheet_open: false, tile: None };
        let tiles: Vec<_> = [PhoneTileKind::Capy, PhoneTileKind::Menu, PhoneTileKind::Control(ToolbarControl::Color)].into_iter().map(tile).collect();
        for (landscape, bounds) in [(false, Rect::new(16.0, 20.0, 340.0, 80.0)), (true, Rect::new(16.0, 20.0, 80.0, 300.0))] {
            for insert_index in [0, tiles.len()] {
                let preview = PhoneGridInsertPreview { cols: 3, rows: 1, tiles: tiles.clone(), insert_index, inserted_count: 0 };
                let spec = PhoneGridPreviewSpec { bounds, preview: &preview, color_pair: None, max_cols: 3, landscape, swapped: false, drag: None };
                let ((layout, curve), cmds) = capture([390.0, 844.0], |ctx| (paint_phone_grid_preview(ctx, &theme, &spec), ctx.corner_curve()));
                let marker = cmds.iter().find_map(|cmd| match cmd {
                    DrawCmd::QuadSdf { rect, fill, shape: ShapeKind::Circle, .. } if *fill == theme.palette.accent.0 => Some(*rect),
                    _ => None,
                }).expect("insert marker");
                let radii = tile_radii(Rect::from_size([layout.tile_size; 2]), None);
                let inner = marker.expand(-0.05);
                for corner in [[inner.x, inner.y], [inner.max_x(), inner.y], [inner.x, inner.max_y()], [inner.max_x(), inner.max_y()]] {
                    assert!(ctk_scene::rect_contains_shape(layout.grid_rect, ShapeKind::Squircle, radii, corner, curve),
                        "landscape {landscape} insert {insert_index}: marker {marker:?} corner {corner:?} is cut by the preview's corners {:?}", layout.grid_rect);
                }
            }
        }
    }

    #[test]
    fn filter_footer_mounts_fitted_scope_and_completion_controls() {
        let theme = CapyTheme::dark_default();
        let scope = layer_ui::CanvasBarItem {
            option: layer_ui::ToolOption::Choice {
                id: "filter-scope",
                label: std::sync::Arc::from("Scope"),
                segmented: false,
                labeled: true,
                columns: None,
                beside: None,
                before: None,
                heading: None,
                items: vec![layer_ui::ToolSetItem {
                    label: std::sync::Arc::from("Layer"),
                    tooltip: None,
                    icon: "",
                    selected: true,
                    enabled: true,
                    disabled_reason: None,
                    action: layer_ui::UiAction::Invoke { command: CommandId::DrawingBrush },
                    tap_action: None,
                    preview: None,
                    changed: false,
                }],
            },
            label: std::sync::Arc::from("Layer"),
            accent: false,
            menu: None,
            icon: None,
            icon_only: false,
            separated: false,
            setting: None,
        };
        let btn = |id: CommandId, icon: &'static str, name: &str, accent: bool| layer_ui::CanvasBarItem {
            option: layer_ui::ToolOption::Action {
                state: layer_ui::CommandState {
                    id,
                    checkable: false,
                    icon: Some(icon),
                    label: std::sync::Arc::from(name),
                    enabled: true,
                    disabled_reason: None,
                    selected: false,
                    shortcut: String::new(),
                    tooltip: name.to_owned(),
                    bindings: Vec::new(),
                },
                checkable: false,
            },
            label: std::sync::Arc::from(""),
            accent,
            menu: None,
            icon: Some(icon),
            icon_only: true,
            separated: false,
            setting: None,
        };
        let bar = CanvasBarView {
            context: layer_ui::CanvasBarContext { generation: 1, kind: layer_ui::CanvasBarKind::Settings },
            key: Some(std::sync::Arc::from("filter/blur")),
            label: Some("Gaussian Blur".to_owned()),
            items: vec![scope],
            resettable: false,
            entries: Vec::new(),
            completion: vec![
                btn(CommandId::Crop, "window-close-symbolic", "Cancel", false),
                btn(CommandId::DrawingBrush, "object-select-symbolic", "Apply", true),
            ],
            placement: layer_ui::CanvasBarPlacement::BottomEdge,
            anchor: None,
        };
        let mut targets = Vec::new();
        let (_, cmds) = capture([390.0, 844.0], |ctx| {
            paint_edge_sheet_filter_footer(ctx, &theme, Rect::new(8.0, 700.0, 374.0, EDGE_SHEET_FILTER_FOOTER_HEIGHT), &bar, |_, _, control, _| {
                targets.push(control.target.footer_target());
                Interaction::default()
            });
        });
        assert_eq!(targets.len(), 3);
        assert!(targets.contains(&super::super::header::PhoneFooterTarget::Menu(layer_ui::CanvasBarMenuId::Choice("filter-scope"))));
        assert!(targets.contains(&super::super::header::PhoneFooterTarget::Command(CommandId::Crop)));
        assert!(targets.contains(&super::super::header::PhoneFooterTarget::Command(CommandId::DrawingBrush)));
        assert!(cmds.iter().any(|c| matches!(c, DrawCmd::TextRun(r) if r.text.as_ref() == "Layer")));
    }

    #[test]
    fn scroll_bottom_extra_clears_larger_screen_following_corners_without_changing_concentric_ones() {
        let theme = CapyTheme::dark_default().for_drawer(Some(PhoneLayout::drawer_scale()));
        let base_policy = |corners: [f32; 4], safe: [f32; 4], viewport: [f32; 2]| {
            let phone = phone_layout(viewport, safe, corners, false);
            let policy = phone.sheet_policy(
                PhoneSheetKind::Drawer(layer_ui::PhoneDrawerAnchor::Sheet),
                None,
                false,
            );
            (phone, policy)
        };

        let (phone_flat, policy_flat) = base_policy([0.0; 4], [0.0; 4], [390.0, 844.0]);
        let flat = EdgeSheetSample::from_policy(phone_flat.viewport, &policy_flat, EdgeSheetSample::base_extent(&policy_flat), 0.0, &theme);
        assert_eq!(flat.scroll_bottom_extra(flat.content_rect, &theme), [0.0, 0.0]);

        let (phone_ios_no_safe, policy_ios_no_safe) = base_policy([55.0; 4], [0.0; 4], [390.0, 844.0]);
        let ios_no_safe = EdgeSheetSample::from_policy(phone_ios_no_safe.viewport, &policy_ios_no_safe, EdgeSheetSample::base_extent(&policy_ios_no_safe), 0.0, &theme);
        assert_eq!(ios_no_safe.scroll_bottom_extra(ios_no_safe.content_rect, &theme), [8.0, 8.0]);

        let (phone_ios_port, policy_ios_port) = base_policy([55.0; 4], [0.0, 59.0, 0.0, 34.0], [390.0, 844.0]);
        let ios_port = EdgeSheetSample::from_policy(phone_ios_port.viewport, &policy_ios_port, EdgeSheetSample::base_extent(&policy_ios_port), 0.0, &theme);
        assert_eq!(ios_port.scroll_bottom_extra(ios_port.content_rect, &theme), [11.0, 11.0]);

        let (phone_ios_land, policy_ios_land) = base_policy([55.0; 4], [59.0, 0.0, 59.0, 21.0], [844.0, 390.0]);
        let ios_land = EdgeSheetSample::from_policy(phone_ios_land.viewport, &policy_ios_land, EdgeSheetSample::base_extent(&policy_ios_land), 0.0, &theme);
        assert_eq!(ios_land.scroll_bottom_extra(ios_land.content_rect, &theme), [0.0, 8.0]);

        let with_footer = EdgeSheetSample::from_policy(phone_ios_no_safe.viewport, &policy_ios_no_safe, EdgeSheetSample::base_extent(&policy_ios_no_safe), EDGE_SHEET_FILTER_FOOTER_HEIGHT, &theme);
        assert_eq!(with_footer.scroll_bottom_extra(with_footer.content_rect, &theme), [0.0, 0.0]);
    }

    #[test]
    fn edge_sheet_policy_content_rects_are_invariant_across_all_travels_and_overshoot() {
        let theme = CapyTheme::dark_default();
        for (viewport, swapped) in [
            ([390.0, 844.0], false),
            ([844.0, 390.0], false),
            ([844.0, 390.0], true),
        ] {
            let layout = phone_layout(viewport, [0.0; 4], [0.0; 4], swapped);
            let policy = layout.sheet_policy(
                PhoneSheetKind::Drawer(layer_ui::PhoneDrawerAnchor::Sheet),
                None,
                false,
            );
            let open_ext = policy.stops[1];
            let expanded_ext = *policy.stops.last().expect("expanded stop");
            let base = EdgeSheetSample::from_policy(viewport, &policy, open_ext, 0.0, &theme);
            let base_surface = base.surface_rect();
            let base_open_local = base.open_content_rect.translate(-base_surface.x, -base_surface.y);
            let base_layout_local = base.layout_content_rect.translate(-base_surface.x, -base_surface.y);
            assert_eq!(base.open_content_rect, base.content_rect);
            assert!(base_layout_local.width >= base_open_local.width && base_layout_local.height >= base_open_local.height);

            for travel in [
                0.0,
                open_ext * 0.25,
                open_ext * 0.5,
                open_ext * 0.75,
                open_ext,
                (open_ext + expanded_ext) * 0.5,
                expanded_ext,
                expanded_ext + 60.0,
            ] {
                let sample = EdgeSheetSample::from_policy(viewport, &policy, travel, 0.0, &theme);
                let surf = sample.surface_rect();
                assert_eq!(sample.open_content_rect.translate(-surf.x, -surf.y), base_open_local);
                assert_eq!(sample.layout_content_rect.translate(-surf.x, -surf.y), base_layout_local);
                let local = sample.local_untranslated();
                assert_eq!(local.open_content_rect.translate(-local.open_rect.x, -local.open_rect.y), base_open_local);
                assert_eq!(local.layout_content_rect.translate(-local.open_rect.x, -local.open_rect.y), base_layout_local);
            }
        }
    }
}

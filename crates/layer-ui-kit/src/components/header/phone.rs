use super::*;
use super::ids::*;
use super::mounted::{ChromeControl, ChromeMount, paint_caption_backing, paint_caption_controls, part_node};
use accesskit::{Node, NodeId, Role};
use ctk::a11y::{ak_rect, container_node, toggle_button};
use ctk::paint::ButtonParent;
use ctk::{LocalHit, MountId, PartTable};
use ctk_scene::{CursorIcon, EffectId, ShapeKind, TransformId};
use layer_ui::{
    Axis, Edge, PhoneBarView, PhoneLayout, PhoneTileKind, PhoneTileView, SliderBookmark,
    TileStyle, ToolbarNumericBinding,
};
use crate::components::brush_slider::{
    BrushSliderGeometry, BrushSliderPreviewMountSpec, BrushSliderPreviewSpec,
    PhoneEdgeSliderLayout, PreviewSwipe, mount_brush_slider_preview, paint_phone_edge_slider_layout,
};
use crate::components::phone_sheet::paint_phone_grid_content;
use crate::bounds_to_rect;

pub const PHONE_BAR_NODE_ID: NodeId = NodeId(80_600);
pub const PHONE_SLIDER_SHADOW_PAD: f32 = 21.0;
const PHONE_PART_BASE: u64 = 80_700;

pub fn phone_sliders_damage_rect(layout: &PhoneLayout, viewport: [f32; 2]) -> Rect {
    let vp = Rect::from_size(viewport);
    [0, 1].into_iter()
        .map(|i| bounds_to_rect(layout.slider_rect(i)))
        .filter(|r| !r.is_empty())
        .fold(Rect::ZERO, |acc, r| acc.union(r.expand(PHONE_SLIDER_SHADOW_PAD).intersect(vp)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PhonePart {
    Grid,
    Title,
    Tile(u32),
    Slider(usize),
    SliderTrack(usize),
    SliderPreview,
    SliderBookmark(usize),
    WindowControl(WindowControlButton),
}

impl PhonePart {
    pub fn key(&self) -> u64 { hash_key(("phone-bar", *self)) }
    pub fn node(&self) -> NodeId {
        match self {
            Self::WindowControl(button) => part_node(&super::mounted::HeaderPart::WindowControl(*button)),
            _ => ctk::a11y::keyed_node(PHONE_PART_BASE, self.key()),
        }
    }
}

impl ChromeControl for PhonePart {
    fn key(&self) -> u64 { PhonePart::key(self) }
    fn focus_node(&self) -> Option<NodeId> { Some(self.node()) }
}

pub fn phone_slider_interaction_rect(layout: &PhoneLayout) -> Rect {
    let raw = bounds_to_rect(layout.slider_interaction_rect);
    if raw.is_empty() { Rect::from_size(layout.viewport) } else { raw }
}

pub fn phone_slider_layout(layout: &PhoneLayout, rect: Rect, fill: f32) -> PhoneEdgeSliderLayout {
    PhoneEdgeSliderLayout::compute(
        rect,
        phone_slider_interaction_rect(layout),
        fill,
    )
}

pub fn phone_slider_layouts(
    layout: &PhoneLayout,
    rects: [Rect; 2],
    fills: [f32; 2],
) -> ([PhoneEdgeSliderLayout; 2], [PhoneEdgeSliderLayout; 2]) {
    let active = std::array::from_fn(|index| phone_slider_layout(layout, rects[index], fills[index]));
    let rest = std::array::from_fn(|index| {
        phone_slider_layout(layout, bounds_to_rect(layout.slider_rect(index)), fills[index])
    });
    (active, rest)
}

pub fn phone_slider_open_rect(layout: &PhoneLayout, index: usize) -> Rect {
    let active = bounds_to_rect(layout.slider_active_rect(index));
    if active.is_empty() { bounds_to_rect(layout.slider_rect(index)) } else { active }
}

fn phone_slider_second_tap_rects(layout: &PhoneLayout, index: usize, fill: f32, tap: ctk::SecondTap) -> [Rect; 2] {
    let rail = phone_slider_layout(layout, phone_slider_open_rect(layout, index), fill);
    [rail.track_peek_hit, rail.touch_thumb_hit].map(|area| area.intersect(Rect::new(area.x, tap.at[1] - tap.reach, area.width, tap.reach * 2.0)))
}

pub fn phone_slider_geometry_in(layout: &PhoneLayout, rect: Rect) -> BrushSliderGeometry {
    phone_slider_layout(layout, rect, 0.5).geometry
}

pub fn phone_slider_geometry(layout: &PhoneLayout, index: usize) -> BrushSliderGeometry {
    phone_slider_geometry_in(layout, bounds_to_rect(layout.slider_rect(index)))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PhoneGridReorder {
    pub from: usize,
    pub target: usize,
    pub ghost: Rect,
    pub removing: bool,
}

pub fn phone_grid_tile_rects(
    layout: &PhoneLayout,
    count: usize,
    reorder: Option<PhoneGridReorder>,
) -> Vec<Rect> {
    let mut rects: Vec<Rect> = (0..count)
        .map(|index| layout.tiles.get(index).copied().map(bounds_to_rect).unwrap_or(Rect::ZERO))
        .collect();
    if let Some(drag) = reorder.filter(|d| d.from < count) {
        let keys: Vec<usize> = (0..count).collect();
        if let Some(mut arrangement) = ctk::Arrangement::lift(&keys, vec![drag.from], drag.from) {
            let before = arrangement.before_for_slot(drag.target);
            arrangement.move_before(before);
            for (cell, tile_index) in arrangement.order().into_iter().enumerate() {
                if let Some(slot_bounds) = layout.tiles.get(cell) {
                    rects[tile_index] = bounds_to_rect(*slot_bounds);
                }
            }
        }
        rects[drag.from] = drag.ghost;
    }
    rects
}

pub fn phone_slider_preview_free_rect(layout: &PhoneLayout) -> Rect {
    let viewport = Rect::from_size(layout.viewport);
    let safe = bounds_to_rect(layout.safe_content_rect);
    let base = if safe.is_empty() { viewport } else { safe };
    let pad = PhoneLayout::SLIDER_EDGE_GAP;
    let mut left = base.x.max(pad);
    let mut top = base.y.max(pad);
    let mut right = base.max_x().min((layout.viewport[0] - pad).max(left));
    let bottom = base.max_y().min((layout.viewport[1] - pad).max(top));

    for pill in layout.window_pills.into_iter().flatten().map(bounds_to_rect).filter(|r| !r.is_empty()) {
        let clear_top = pill.max_y() + PhoneLayout::WINDOW_PILL_GAP;
        if bottom - clear_top >= PhoneLayout::SHEET_MIN_EXPANDED {
            top = top.max(clear_top);
        }
    }

    let rails = [layout.size, layout.strength, layout.size_active, layout.strength_active]
        .into_iter()
        .map(bounds_to_rect)
        .filter(|r| !r.is_empty());
    match layout.slider_edge {
        Edge::Right => {
            if let Some(min_x) = rails.map(|r| r.x).reduce(f32::min) {
                right = right.min((min_x - PhoneLayout::SLIDER_EDGE_GAP).max(left));
            }
        }
        Edge::Left => {
            if let Some(max_x) = rails.map(|r| r.max_x()).reduce(f32::max) {
                left = left.max((max_x + PhoneLayout::SLIDER_EDGE_GAP).min(right));
            }
        }
        _ => {}
    }

    let grid = bounds_to_rect(layout.grid);
    if !grid.is_empty() && !layout.hidden {
        if !layout.landscape {
            let clear_top = grid.max_y() + PhoneLayout::WINDOW_PILL_GAP;
            if bottom - clear_top >= PhoneLayout::SHEET_MIN_EXPANDED {
                top = top.max(clear_top);
            }
        } else if layout.swapped {
            let clear_right = grid.x - PhoneLayout::WINDOW_PILL_GAP;
            if clear_right - left >= PhoneLayout::SHEET_MIN_EXPANDED {
                right = right.min(clear_right);
            }
        } else {
            let clear_left = grid.max_x() + PhoneLayout::WINDOW_PILL_GAP;
            if right - clear_left >= PhoneLayout::SHEET_MIN_EXPANDED {
                left = left.max(clear_left);
            }
        }
    }

    Rect::new(left, top, (right - left).max(1.0), (bottom - top).max(1.0))
}

pub fn phone_sliders_translation(layout: &PhoneLayout, sheet_progress: f32) -> [f32; 2] {
    let rest_w = layout.size.width.max(layout.strength.width);
    if rest_w <= 0.0 {
        return [0.0, 0.0];
    }
    let shift = (rest_w + PhoneLayout::SLIDER_EDGE_GAP + PhoneLayout::SLIDER_SLIDE_IN)
        * sheet_progress.clamp(0.0, 1.0);
    match layout.slider_edge {
        Edge::Left => [-shift, 0.0],
        Edge::Right => [shift, 0.0],
        _ => [0.0, 0.0],
    }
}

pub struct PhoneSliderMountEntry<'a> {
    pub binding: ToolbarNumericBinding,
    pub rect: Rect,
    pub takes_open_presses: bool,
    pub fill: f32,
    pub value: f32,
    pub value_text: &'a str,
    pub title: &'a str,
    pub bookmarks: &'a [SliderBookmark],
    pub thumb_transform: TransformId,
}

pub struct PhoneSliderPreviewMount<'a> {
    pub index: usize,
    pub generation: u64,
    pub show_bookmark: bool,
    pub stamp_texture: Option<(u64, u32, u32, f32, bool)>,
    pub view_scale: f32,
    pub body_filter: ctk_scene::HitPointerFilter,
    pub on_screen: bool,
    pub swipe: &'a PreviewSwipe,
    pub localizer: &'a Localizer,
}

pub struct PhoneSlidersContent<'a> {
    pub layout: &'a PhoneLayout,
    pub entries: [Option<PhoneSliderMountEntry<'a>>; 2],
    pub root_transform: TransformId,
    pub effect: EffectId,
    pub preview: Option<PhoneSliderPreviewMount<'a>>,
    pub second_tap: Option<(usize, ctk::SecondTap, u64)>,
}

pub struct PhoneGridNeighbor<'a> {
    pub grid_rect: Rect,
    pub tiles: &'a [PhoneTileView],
    pub tile_rects: &'a [Rect],
    pub color_pair: Option<ColorPair>,
    pub transform: TransformId,
    pub offset: [f32; 2],
}

pub struct PhoneBarContent<'a> {
    pub layout: &'a PhoneLayout,
    pub view: &'a PhoneBarView,
    pub grid_offers: Option<&'a layer_ui::Offers>,
    pub reorder: Option<PhoneGridReorder>,
    pub grid_transform: Option<TransformId>,
    pub grid_offset: [f32; 2],
    pub neighbor_grid: Option<PhoneGridNeighbor<'a>>,
    pub color_pair: Option<ColorPair>,
    pub unsaved: bool,
    pub chrome: WindowChromeState,
    pub window_control_order: WindowControlOrder,
    pub loc: &'a Localizer,
}

pub fn phone_window_control_metrics() -> WindowControlMetrics {
    window_control_metrics(HeaderSize::Medium)
}

fn phone_side_controls(layout: &PhoneLayout, order: WindowControlOrder, chrome: WindowChromeState) -> [Vec<(WindowControlButton, Rect)>; 2] {
    let metrics = phone_window_control_metrics();
    std::array::from_fn(|side| layout.native_control(side, 0).map(bounds_to_rect).map_or_else(Vec::new, |group| {
        metrics.layout_side_in(side, group, chrome, order).as_slice().to_vec()
    }))
}

pub fn phone_native_controls(layout: &PhoneLayout, order: WindowControlOrder, chrome: WindowChromeState) -> Vec<(WindowControlButton, Rect)> {
    phone_side_controls(layout, order, chrome).into_iter().flatten().collect()
}

pub fn mount_phone_bar<O: Copy + Eq + std::hash::Hash>(
    out: &mut PaintCtx<'_, LocalHit, O>,
    owner: O,
    mount: MountId,
    theme: &CapyTheme,
    content: &PhoneBarContent<'_>,
) -> PartTable<PhonePart> {
    let layout = content.layout;
    let mut controls = ChromeMount::new(owner, mount);
    let mut children = Vec::new();

    let mut painted = Rect::ZERO;
    let mut a11y_rect = Rect::ZERO;
    if let Some(neighbor) = &content.neighbor_grid
        && !neighbor.grid_rect.is_empty()
    {
        painted = painted.union(neighbor.grid_rect.translate(neighbor.offset[0], neighbor.offset[1]));
        out.with_transform(neighbor.transform, |out| {
            paint_phone_grid_content(
                out,
                theme,
                neighbor.grid_rect,
                neighbor.tiles,
                neighbor.tile_rects,
                layout.tile,
                layout.icon,
                layout.capy_icon,
                None,
                false,
                neighbor.color_pair,
                content.unsaved,
                |_, _, _, _| Interaction::default(),
            );
        });
    }

    let grid_rect = bounds_to_rect(layout.grid);
    if !grid_rect.is_empty() {
        let [gx, gy] = content.grid_offset;
        painted = painted.union(grid_rect.translate(gx, gy));
        a11y_rect = a11y_rect.union(grid_rect);
        let tile_rects = phone_grid_tile_rects(layout, content.view.tiles.len(), content.reorder);
        let lifted = content.reorder.map(|drag| drag.from).filter(|&i| i < tile_rects.len());
        let lifted_removing = content.reorder.is_some_and(|drag| drag.removing);
        if let Some(index) = lifted
            && let Some(&rect) = tile_rects.get(index)
            && !rect.is_empty()
        {
            painted = painted.union(rect.translate(gx, gy));
            a11y_rect = a11y_rect.union(rect);
        }

        let mut paint_active_grid = |out: &mut PaintCtx<'_, LocalHit, O>| {
            out.with_steer(Some(ctk_scene::SteerTarget::keep(layer_ui::steer_phone_bar())), |out| {
            if layout.hidden {
                for (tile_view, &rect) in content.view.tiles.iter().zip(tile_rects.iter()) {
                    if rect.is_empty() {
                        continue;
                    }
                    out.record_damage(rect);
                    let state = bind_grid_tile(out, &mut controls, &mut children, content.grid_offers, tile_view, rect)
                        .with(Interaction::DISABLED, !tile_view.enabled);
                    super::paint_zen_button(
                        out,
                        theme,
                        rect,
                        tile_view.icon.unwrap_or("menu"),
                        layout.capy_icon,
                        state,
                        1.0,
                    );
                }
                return;
            }
            let grid_radii = tile_radii(Rect::from_size([layout.tile; 2]), None);
            let grid_hit = controls.hit(PhonePart::Grid);
            let grid_node = out.hit_unconditional_shaped(
                grid_rect,
                ShapeKind::Squircle,
                grid_radii,
                CursorIcon::Default,
                grid_hit,
            );
            paint_phone_grid_content(
                out,
                theme,
                grid_rect,
                &content.view.tiles,
                &tile_rects,
                layout.tile,
                layout.icon,
                layout.capy_icon,
                lifted,
                lifted_removing,
                content.color_pair,
                content.unsaved,
                |out, index, tile_view, rect| {
                    if lifted == Some(index) {
                        bind_grid_tile(out, &mut controls, &mut children, content.grid_offers, tile_view, rect)
                    } else {
                        out.with_hit_parent(Some(grid_node), |out| {
                            bind_grid_tile(out, &mut controls, &mut children, content.grid_offers, tile_view, rect)
                        })
                    }
                },
            );
            });
        };
        if let Some(tx) = content.grid_transform {
            out.with_transform(tx, paint_active_grid);
        } else {
            paint_active_grid(out);
        }
    }

    let side_buttons = phone_side_controls(layout, content.window_control_order, content.chrome);
    for (side, buttons) in side_buttons.iter().enumerate() {
        if let Some(pill) = layout.window_pills[side].map(bounds_to_rect).filter(|r| !r.is_empty()) {
            if !content.chrome.fullscreen { out.window_drag_hit(pill, controls.hit(PhonePart::Title)); }
            (painted, a11y_rect) = (painted.union(pill), a11y_rect.union(pill));
        }
        paint_caption_backing(out, theme, content.chrome, layout.viewport, HeaderSize::Medium, buttons, true);
    }
    let (labels, metrics, dim) = (std::cell::LazyCell::new(|| window_control_labels(content.loc)), phone_window_control_metrics(), theme.backdrop_content_opacity(out, "header"));
    out.with_opacity(dim, |out| for buttons in &side_buttons {
        let bounds = paint_caption_controls(out, theme, content.chrome, metrics, buttons, |out, button, rect| {
            controls.button(PhonePart::WindowControl(button), true)
                .bind(out, owner, rect, ButtonParent::Children(&mut children), || ctk::a11y::action_button(labels.label_for(button, content.chrome.maximized), rect))
        });
        (painted, a11y_rect) = (painted.union(bounds), a11y_rect.union(bounds));
    });

    out.set_base_rect(painted, false);
    if out.declares_a11y() && (!children.is_empty() || !a11y_rect.is_empty()) {
        let label = content.loc.text(MessageId::NATIVE_HEADER_APPLICATION_HEADER);
        out.a11y(Some(DRAWING_WORKSPACE_ROOT_NODE_ID), PHONE_BAR_NODE_ID, || {
            container_node(Role::Toolbar, "phone-bar", label.as_ref(), ak_rect(a11y_rect), children)
        });
    }
    controls.parts
}

pub fn phone_slider_steer(index: usize) -> ctk_scene::SteerKey {
    ctk_scene::SteerKey::hashed(0x41, &[index as u8])
}

pub fn mount_phone_sliders<O: Copy + Eq + std::hash::Hash>(
    out: &mut PaintCtx<'_, LocalHit, O>,
    owner: O,
    mount: MountId,
    theme: &CapyTheme,
    content: &PhoneSlidersContent<'_>,
) -> (PartTable<PhonePart>, Rect) {
    let layout = content.layout;
    let mut controls = ChromeMount::new(owner, mount);
    let viewport = Rect::from_size(layout.viewport);
    let rects = content.entries.each_ref().map(|entry| entry.as_ref().map_or(Rect::ZERO, |e| e.rect));
    let fills = content.entries.each_ref().map(|entry| entry.as_ref().map_or(0.0, |e| e.fill));
    let (active_layouts, rest_layouts) = phone_slider_layouts(layout, rects, fills);
    out.set_root_transform(content.root_transform);

    let mut painted = Rect::ZERO;
    let mut hit_layouts = active_layouts;
    out.with_transform(content.root_transform, |out| {
        if let Some((index, tap, generation)) = content.second_tap {
            let [track, thumb] = phone_slider_second_tap_rects(layout, index, fills[index], tap);
            let hit = controls.hit(PhonePart::SliderTrack(index));
            let entry = crate::components::brush_slider::brush_slider_preview_entry(
                generation,
                phone_slider_steer(index),
                None,
            );
            out.in_popup(entry, |out| {
                out.hit_unconditional(track, hit);
                out.hit_touch_only(thumb, hit);
            });
        }
        out.with_effect(content.effect, |out| {
            for (index, entry) in content.entries.iter().enumerate() {
                let Some(entry) = entry else {
                    continue;
                };
                if entry.rect.is_empty() {
                    continue;
                }
                let active_layout = active_layouts[index];
                let mut hit_layout = active_layout.covering(&rest_layouts[index]);
                if entry.takes_open_presses {
                    hit_layout = hit_layout.covering(&phone_slider_layout(layout, phone_slider_open_rect(layout, index), entry.fill));
                }
                hit_layouts[index] = hit_layout;
                let part = PhonePart::Slider(index);
                let a11y_rect = entry.rect.intersect(viewport);
                let state = out.with_steer(Some(ctk_scene::SteerTarget::keep(phone_slider_steer(index))), |out| {
                    if !hit_layout.track_peek_hit.is_empty() {
                        let track_hit = controls.hit(PhonePart::SliderTrack(index));
                        out.hit_unconditional(hit_layout.track_peek_hit, track_hit);
                    }
                    controls.button(part, true).bind_split(
                        out,
                        owner,
                        hit_layout.touch_thumb_hit,
                        hit_layout.drawn_thumb,
                        ButtonParent::Node(PHONE_BAR_NODE_ID),
                        || {
                            let mut node = Node::new(Role::Slider);
                            node.set_author_id(format!("phone-slider-{index}"));
                            node.set_label(entry.title);
                            node.set_value(entry.value_text);
                            node.set_bounds(ak_rect(a11y_rect));
                            node
                        },
                    )
                });
                paint_phone_edge_slider_layout(
                    out,
                    theme,
                    active_layout,
                    entry.binding,
                    entry.bookmarks,
                    entry.thumb_transform,
                    state,
                );
                painted = painted.union(entry.rect.expand(PHONE_SLIDER_SHADOW_PAD).intersect(viewport));
            }
        });

        if let Some(preview) = &content.preview
            && let Some(Some(entry)) = content.entries.get(preview.index)
            && !entry.rect.is_empty()
        {
            let bookmarked = entry.bookmarks.iter().any(|b| b.selected);
            let bm_part = PhonePart::SliderBookmark(preview.index);
            let bm_probe = LocalHit::probe(mount, bm_part.key());
            let bm_state = out.interaction_for_owned(&owner, &bm_probe, Some(bm_part.node()));
            let card_hit = controls.hit(PhonePart::SliderPreview);
            let _ = mount_brush_slider_preview(
                out,
                theme,
                &BrushSliderPreviewMountSpec {
                    preview: BrushSliderPreviewSpec {
                        control: PhoneLayout::SLIDERS[preview.index],
                        tile_style: TileStyle::Medium,
                        axis: Axis::Vertical,
                        value: entry.value,
                        handle_rect: active_layouts[preview.index].drawn_thumb,
                        strip_rect: entry.rect,
                        viewport,
                        free_rect: Some(phone_slider_preview_free_rect(layout)),
                        stamp_texture: preview.stamp_texture,
                        view_scale: preview.view_scale,
                        show_bookmark: preview.show_bookmark,
                        bookmarked,
                        bookmark_state: bm_state,
                        on_screen: preview.on_screen,
                        localizer: preview.localizer,
                    },
                    generation: preview.generation,
                    steer: phone_slider_steer(preview.index),
                    swipe: preview.swipe,
                    body_filter: preview.body_filter,
                },
                card_hit,
                |out, painted, label| {
                    let _ = controls.button(bm_part, true).bind(
                        out,
                        owner,
                        painted.rect,
                        ButtonParent::Node(PHONE_BAR_NODE_ID),
                        || ctk::a11y::labeled_button("slider-bookmark", label, painted.rect),
                    );
                },
            );
        }
    });

    out.set_base_rect(painted, false);
    (controls.parts, painted)
}

fn bind_grid_tile<O: Copy + Eq + std::hash::Hash>(
    out: &mut PaintCtx<'_, LocalHit, O>,
    controls: &mut ChromeMount<O, PhonePart>,
    children: &mut Vec<NodeId>,
    grid_offers: Option<&layer_ui::Offers>,
    tile_view: &PhoneTileView,
    rect: Rect,
) -> Interaction {
    let has_variants = tile_view.tile.as_ref().is_some_and(|view| view.has_variants);
    let enabled = tile_view.enabled || has_variants;
    let Some(offers) = grid_offers else {
        return Interaction::NONE.with(Interaction::DISABLED, !enabled);
    };
    let offered = offers.offers_phone_tile(tile_view.id);
    let interactive = enabled && offered;
    let owner = controls.owner;
    let part = PhonePart::Tile(tile_view.id);
    let state = controls
        .button(part, interactive)
        .bind(out, owner, rect, ButtonParent::Children(children), || {
            let mut node = match tile_view.kind {
                PhoneTileKind::Capy => {
                    toggle_button("phone-capy", tile_view.label.as_str(), rect, tile_view.selected, enabled)
                }
                PhoneTileKind::Menu => {
                    let mut node = toggle_button(
                        "phone-menu-tile",
                        tile_view.label.as_str(),
                        rect,
                        tile_view.sheet_open,
                        enabled,
                    );
                    node.set_has_popup(accesskit::HasPopup::Menu);
                    node
                }
                PhoneTileKind::Control(_) => {
                    let tooltip = tile_view
                        .tile
                        .as_ref()
                        .map_or(tile_view.label.as_str(), |view| view.tooltip.as_str());
                    let mut node = toggle_button(
                        format!("phone-tool-{}", tile_view.id),
                        tooltip,
                        rect,
                        tile_view.selected,
                        enabled,
                    );
                    if tile_view.tile.as_ref().is_some_and(|view| view.menu) {
                        node.set_has_popup(accesskit::HasPopup::Menu);
                    }
                    node
                }
            };
            node.add_action(accesskit::Action::ShowContextMenu);
            node
        });
    if interactive {
        state
    } else {
        Interaction::NONE.with(Interaction::DISABLED, !enabled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ctk_scene::DrawCmd;
    use layer_ui::{DockLayout, PhoneLayout, ToolbarControl, UiLanguage, WorkspacePreset};

    struct Probe<F>(Option<F>);

    impl<F: FnOnce(&mut PaintCtx<'_, LocalHit, u8>)> ctk::Component for Probe<F> {
        type Key = u8;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        type Target = LocalHit;
        type Msg = ();
        fn key(&self) -> u8 { 0 }
        fn build(&mut self, _: &mut ctk::BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, LocalHit, u8>) {
            if let Some(f) = self.0.take() {
                f(out);
            }
        }
    }

    fn capture_local<R>(
        size: [f32; 2],
        f: impl FnOnce(&mut PaintCtx<'_, LocalHit, u8>) -> R,
    ) -> (R, Vec<DrawCmd>) {
        let mut out = None;
        let mut comps = ctk::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(Probe(Some(|ctx: &mut PaintCtx<'_, LocalHit, u8>| {
            out = Some(f(ctx));
        })));
        let mut assembly = ctk::SceneAssembly::new(ctk_scene::TransformTree::new(), size, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        let mut target = assembly.splice_target();
        comps.build_scene(&(), size, 1.0, &mut target);
        (out.unwrap(), assembly.list.commands)
    }

    fn sample_tile(id: u32, kind: PhoneTileKind, icon: &'static str) -> PhoneTileView {
        PhoneTileView {
            id,
            kind,
            icon: Some(icon),
            label: format!("tile-{id}"),
            selected: false,
            enabled: true,
            sheet_open: false,
            tile: None,
        }
    }

    fn test_phone_layout(viewport: [f32; 2], swapped: bool) -> PhoneLayout {
        let dock = DockLayout::default();
        PhoneLayout::resolve(
            &dock,
            WorkspacePreset::Painter,
            viewport,
            [0.0; 4],
            [0.0; 4],
            [0.0; 4],
            [0.0; 2],
            [0; 2],
            swapped,
            false,
        )
        .expect("phone layout")
    }

    fn test_phone_bar_view(tiles: Vec<PhoneTileView>, tool_settings_bar: bool) -> PhoneBarView {
        PhoneBarView {
            tiles,
            tools: Vec::new(),
            capy: std::sync::Arc::from("Capy"),
            menu: std::sync::Arc::from("Menu"),
            tool_settings_bar,
        }
    }

    #[test]
    fn pager_grid_transform_isolates_grid_and_neighbor_from_sliders_and_window_controls() {
        let theme = CapyTheme::dark_default();
        let loc = Localizer::shared(UiLanguage::English);
        let dock = DockLayout::default();
        let chrome = WindowChromeState::default();
        let order = WindowControlOrder::default();
        let native = phone_window_control_metrics().side_widths(chrome, order);
        let native_counts = order.side_counts(chrome).map(|c| c as u32);
        let layout = PhoneLayout::resolve(
            &dock,
            WorkspacePreset::Painter,
            [390.0, 844.0],
            [0.0; 4],
            [0.0; 4],
            [0.0; 4],
            native,
            native_counts,
            false,
            false,
        )
        .expect("phone layout");
        let view = test_phone_bar_view(
            vec![
                sample_tile(1, PhoneTileKind::Capy, "capy"),
                sample_tile(2, PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::DrawingBrush }), "tool-brush"),
                sample_tile(3, PhoneTileKind::Menu, "menu"),
            ],
            true,
        );
        let neighbor_tiles = vec![
            sample_tile(10, PhoneTileKind::Capy, "capy"),
            sample_tile(11, PhoneTileKind::Menu, "menu"),
        ];
        let (_, _, n_grid, n_tile_bounds, _) = layout.grid_for_count(neighbor_tiles.len());
        let n_tile_rects: Vec<Rect> = n_tile_bounds.into_iter().map(bounds_to_rect).collect();
        let size_rect = bounds_to_rect(layout.size);
        let strength_rect = bounds_to_rect(layout.strength);
        let grid_tx = TransformId::press_slot(1);
        let neighbor_tx = TransformId::press_slot(2);

        let content = PhoneBarContent {
            unsaved: false,
            layout: &layout,
            view: &view,
            grid_offers: None,
            reorder: None,
            grid_transform: Some(grid_tx),
            grid_offset: [0.0, 0.0],
            neighbor_grid: Some(PhoneGridNeighbor {
                grid_rect: bounds_to_rect(n_grid),
                tiles: &neighbor_tiles,
                tile_rects: &n_tile_rects,
                color_pair: None,
                transform: neighbor_tx,
                offset: [390.0, 0.0],
            }),
            color_pair: None,
            chrome: WindowChromeState::default(),
            window_control_order: WindowControlOrder::default(),
            loc: &loc,
        };
        let sliders_content = PhoneSlidersContent {
            layout: &layout,
            entries: [
                Some(PhoneSliderMountEntry {
                    binding: ToolbarNumericBinding::BrushSize,
                    rect: size_rect,
                    takes_open_presses: false,
                    fill: 0.5,
                    value: 24.0,
                    value_text: "24 px",
                    title: "Size",
                    bookmarks: &[],
                    thumb_transform: TransformId::ROOT,
                }),
                Some(PhoneSliderMountEntry {
                    binding: ToolbarNumericBinding::BrushStrength,
                    rect: strength_rect,
                    takes_open_presses: false,
                    fill: 0.8,
                    value: 0.8,
                    value_text: "80 %",
                    title: "Opacity",
                    bookmarks: &[],
                    thumb_transform: TransformId::ROOT,
                }),
            ],
            root_transform: TransformId::ROOT,
            effect: EffectId::ROOT,
            second_tap: None,
            preview: None,
        };
        let ((parts, _slider_parts), commands) = capture_local([390.0, 844.0], |ctx| {
            let bar_parts = mount_phone_bar(
                ctx,
                0,
                MountId::new(ctk::WidgetId::next(), ctk::MountGeneration::INITIAL),
                &theme,
                &content,
            );
            let (slider_parts, _) = mount_phone_sliders(
                ctx,
                1,
                MountId::new(ctk::WidgetId::next(), ctk::MountGeneration::INITIAL),
                &theme,
                &sliders_content,
            );
            (bar_parts, slider_parts)
        });

        let grid_rect = bounds_to_rect(layout.grid);
        let n_grid_rect = bounds_to_rect(n_grid);
        let pill_rect = bounds_to_rect(layout.window_pill().expect("window pill"));
        assert!(commands.iter().any(|cmd| matches!(
            *cmd,
            DrawCmd::GlassPanel { rect, transform, .. } if rect == grid_rect && transform == grid_tx
        )));
        assert!(commands.iter().any(|cmd| matches!(
            *cmd,
            DrawCmd::GlassPanel { rect, transform, .. } if rect == n_grid_rect && transform == neighbor_tx
        )));
        let close_rects: Vec<Rect> = phone_native_controls(&layout, WindowControlOrder::default(), WindowChromeState::default())
            .into_iter()
            .map(|(_, r)| r)
            .collect();
        assert!(!close_rects.is_empty());
        assert!(!commands.iter().any(|cmd| matches!(
            *cmd,
            DrawCmd::GlassPanel { rect, .. } if rect == pill_rect
        )));
        for cr in &close_rects {
            assert!(commands.iter().any(|cmd| matches!(
                *cmd,
                DrawCmd::GlassPanel { rect, shape: ShapeKind::Circle, transform, .. }
                    if transform == TransformId::ROOT && cr.contains([rect.x + rect.width * 0.5, rect.y + rect.height * 0.5])
            )));
        }
        assert!(commands.iter().any(|cmd| matches!(
            *cmd,
            DrawCmd::GlassRail { transform, .. } if transform == TransformId::ROOT
        )));
        assert!(!commands.iter().any(|cmd| matches!(
            *cmd,
            DrawCmd::GlassRail { transform, .. } if transform == grid_tx || transform == neighbor_tx
        )));
        assert_eq!(close_rects[0].height, PhoneLayout::WINDOW_PILL_HEIGHT);
        assert!(parts.find_hit(MountId::new(ctk::WidgetId::next(), ctk::MountGeneration::INITIAL), |_| false).is_none());
        assert!(!commands.iter().any(|cmd| match *cmd {
            DrawCmd::GlassPanel { rect, transform, .. } | DrawCmd::QuadSdf { rect, transform, .. } | DrawCmd::Icon { rect, transform, .. } => {
                (transform == grid_tx || transform == neighbor_tx)
                    && close_rects.iter().any(|cr| cr.contains([rect.x + rect.width * 0.5, rect.y + rect.height * 0.5]))
            }
            _ => false,
        }));
    }

    #[test]
    fn phone_bar_publishes_split_slider_hits_clamped_to_safe_rect_and_reorder_and_preview_free_rect() {
        let theme = CapyTheme::dark_default();
        let loc = Localizer::shared(UiLanguage::English);
        let dock = DockLayout::default();
        let chrome = WindowChromeState::default();
        let order = WindowControlOrder::default();
        let native = phone_window_control_metrics().side_widths(chrome, order);
        let native_counts = order.side_counts(chrome).map(|c| c as u32);
        let portrait = PhoneLayout::resolve(
            &dock,
            WorkspacePreset::Painter,
            [390.0, 844.0],
            [0.0, 44.0, 0.0, 34.0],
            [0.0, 44.0, 0.0, 34.0],
            [44.0; 4],
            native,
            native_counts,
            false,
            true,
        )
        .expect("portrait layout");
        let view = test_phone_bar_view(
            vec![
                sample_tile(1, PhoneTileKind::Capy, "capy"),
                sample_tile(2, PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::DrawingBrush }), "tool-brush"),
                sample_tile(3, PhoneTileKind::Menu, "menu"),
            ],
            true,
        );
        let ghost = Rect::new(120.0, 140.0, 48.0, 48.0);
        let reordered = phone_grid_tile_rects(
            &portrait,
            3,
            Some(PhoneGridReorder { from: 0, target: 2, ghost, removing: false }),
        );
        assert_eq!(reordered[0], ghost);
        assert_eq!(reordered[1], bounds_to_rect(portrait.tiles[0]));
        assert_eq!(reordered[2], bounds_to_rect(portrait.tiles[1]));

        let bar_mount = MountId::new(ctk::WidgetId::next(), ctk::MountGeneration::INITIAL);
        let slider_mount = MountId::new(ctk::WidgetId::next(), ctk::MountGeneration::INITIAL);
        let mut comps = ctk::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        let content = PhoneBarContent {
            unsaved: false,
            layout: &portrait,
            view: &view,
            grid_offers: None,
            reorder: None,
            grid_transform: None,
            grid_offset: [0.0, 0.0],
            neighbor_grid: None,
            color_pair: None,
            chrome: WindowChromeState::default(),
            window_control_order: WindowControlOrder::default(),
            loc: &loc,
        };
        let sliders_content = PhoneSlidersContent {
            layout: &portrait,
            entries: [
                Some(PhoneSliderMountEntry {
                    binding: ToolbarNumericBinding::BrushSize,
                    rect: bounds_to_rect(portrait.size_active),
                    takes_open_presses: false,
                    fill: 0.5,
                    value: 24.0,
                    value_text: "24 px",
                    title: "Size",
                    bookmarks: &[],
                    thumb_transform: TransformId::ROOT,
                }),
                Some(PhoneSliderMountEntry {
                    binding: ToolbarNumericBinding::BrushStrength,
                    rect: bounds_to_rect(portrait.strength),
                    takes_open_presses: false,
                    fill: 0.5,
                    value: 0.5,
                    value_text: "50 %",
                    title: "Opacity",
                    bookmarks: &[],
                    thumb_transform: TransformId::ROOT,
                }),
            ],
            root_transform: TransformId::ROOT,
            effect: EffectId::ROOT,
            second_tap: None,
            preview: Some(PhoneSliderPreviewMount {
                index: 0,
                generation: 1,
                show_bookmark: true,
                stamp_texture: None,
                view_scale: 1.0,
                body_filter: ctk_scene::HitPointerFilter::All,
                on_screen: false,
                swipe: &PreviewSwipe::new(),
                localizer: &loc,
            }),
        };
        let mut bar_parts_out = None;
        let mut slider_parts_out = None;
        comps.push(Probe(Some(|ctx: &mut PaintCtx<'_, LocalHit, u8>| {
            bar_parts_out = Some(mount_phone_bar(ctx, 0, bar_mount, &theme, &content));
            slider_parts_out = Some(mount_phone_sliders(ctx, 1, slider_mount, &theme, &sliders_content));
        })));
        let mut assembly = ctk::SceneAssembly::new(ctk_scene::TransformTree::new(), portrait.viewport, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        let mut target = assembly.splice_target();
        comps.build_scene(&(), portrait.viewport, 1.0, &mut target);
        let bar_parts = bar_parts_out.unwrap();
        let (slider_parts, painted) = slider_parts_out.unwrap();
        assert!(!painted.is_empty());

        let rest_l = phone_slider_layout(&portrait, bounds_to_rect(portrait.size), 0.5);
        let active_l = phone_slider_layout(&portrait, bounds_to_rect(portrait.size_active), 0.5);
        let env = active_l.covering(&rest_l);
        let rest_thumb_pt = [rest_l.drawn_thumb.x + rest_l.drawn_thumb.width * 0.5, rest_l.drawn_thumb.y + rest_l.drawn_thumb.height * 0.5];
        let touch_margin_pt = [env.touch_thumb_hit.x + 2.0, env.touch_thumb_hit.y + 2.0];
        let mouse = ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary };
        let touch = ctk::PointerSource::Touch { id: 1 };
        let mouse_hit = assembly.hits.hit_test_owned_for(rest_thumb_pt, mouse).expect("mouse rest thumb hit");
        assert_eq!(slider_parts.get(mouse_hit.2.local), Some(&PhonePart::Slider(0)));
        let touch_hit = assembly.hits.hit_test_owned_for(touch_margin_pt, touch).expect("touch thumb hit");
        assert_eq!(slider_parts.get(touch_hit.2.local), Some(&PhonePart::Slider(0)));
        let mouse_margin = assembly.hits.hit_test_owned_for(touch_margin_pt, mouse);
        assert_ne!(mouse_margin.and_then(|h| slider_parts.get(h.2.local)), Some(&PhonePart::Slider(0)));

        let pill = bounds_to_rect(portrait.window_pill().expect("portrait window pill"));
        let drag_pt = [pill.x + 4.0, pill.y + pill.height * 0.5];
        let drag_hit = assembly.hits.hit_test_owned_for(drag_pt, mouse).expect("pill drag hit");
        assert_eq!(bar_parts.get(drag_hit.2.local), Some(&PhonePart::Title));

        assert_eq!(phone_sliders_translation(&portrait, 0.0), [0.0, 0.0]);
        assert!(phone_sliders_translation(&portrait, 1.0)[0] > 0.0);
        let portrait_swapped = test_phone_layout([390.0, 844.0], true);
        assert!(phone_sliders_translation(&portrait_swapped, 1.0)[0] < 0.0);

        let landscape = PhoneLayout::resolve(
            &dock,
            WorkspacePreset::Painter,
            [891.0, 412.0],
            [0.0; 4],
            [0.0; 4],
            [0.0; 4],
            native,
            native_counts,
            false,
            true,
        )
        .expect("landscape layout");
        assert!(phone_sliders_translation(&landscape, 1.0)[0] > 0.0);
        let free = phone_slider_preview_free_rect(&landscape);
        let l_pill = bounds_to_rect(landscape.window_pill().expect("landscape pill"));
        let l_grid = bounds_to_rect(landscape.grid);
        assert!(free.intersect(l_pill).is_empty(), "free {free:?} must clear pill {l_pill:?}");
        assert!(free.intersect(l_grid).is_empty(), "free {free:?} must clear grid {l_grid:?}");
    }

    #[test]
    fn portrait_side_gesture_inset_keeps_resting_track_and_thumb_touch_targets_usable() {
        let theme = CapyTheme::dark_default();
        for swapped in [false, true] {
            let mut layout = test_phone_layout([390.0, 844.0], swapped);
            layout.gesture_insets = [24.0, 0.0, 24.0, 0.0];
            layout.safe_content_rect = layer_ui::Bounds { x: 24.0, y: 0.0, width: 342.0, height: 844.0 };
            layout.slider_interaction_rect = layer_ui::Bounds { x: 0.0, y: 0.0, width: 390.0, height: 844.0 };
            if swapped {
                layout.size_active.x = 24.0;
                layout.strength_active.x = 24.0;
            } else {
                layout.size_active.x = 390.0 - 24.0 - PhoneLayout::SLIDER_WIDTH;
                layout.strength_active.x = layout.size_active.x;
            }
            let interaction = phone_slider_interaction_rect(&layout);
            assert_eq!(interaction.x, 0.0);
            assert_eq!(interaction.max_x(), 390.0);
            assert!(layout.safe_content_rect.x >= 24.0);

            let size_rect = bounds_to_rect(layout.slider_rect(0));
            let strength_rect = bounds_to_rect(layout.slider_rect(1));
            let fills = [0.5, 0.5];
            let (active_layouts, rest_layouts) = phone_slider_layouts(&layout, [size_rect, strength_rect], fills);
            assert!(!active_layouts[0].track_peek_hit.is_empty());
            assert!(!active_layouts[1].track_peek_hit.is_empty());
            assert_eq!(active_layouts, rest_layouts);

            let slider_mount = MountId::new(ctk::WidgetId::next(), ctk::MountGeneration::INITIAL);
            let sliders_content = PhoneSlidersContent {
                layout: &layout,
                entries: [
                    Some(PhoneSliderMountEntry {
                        binding: ToolbarNumericBinding::BrushSize,
                        rect: size_rect,
                        takes_open_presses: false,
                        fill: fills[0],
                        value: 24.0,
                        value_text: "24 px",
                        title: "Size",
                        bookmarks: &[],
                        thumb_transform: TransformId::ROOT,
                    }),
                    Some(PhoneSliderMountEntry {
                        binding: ToolbarNumericBinding::BrushStrength,
                        rect: strength_rect,
                        takes_open_presses: false,
                        fill: fills[1],
                        value: 0.5,
                        value_text: "50 %",
                        title: "Opacity",
                        bookmarks: &[],
                        thumb_transform: TransformId::ROOT,
                    }),
                ],
                root_transform: TransformId::ROOT,
                effect: EffectId::ROOT,
                second_tap: None,
                preview: None,
            };
            let mut slider_parts_out = None;
            let mut comps = ctk::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            comps.push(Probe(Some(|ctx: &mut PaintCtx<'_, LocalHit, u8>| {
                slider_parts_out = Some(mount_phone_sliders(ctx, 1, slider_mount, &theme, &sliders_content));
            })));
            let mut assembly = ctk::SceneAssembly::new(ctk_scene::TransformTree::new(), layout.viewport, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
            let mut target = assembly.splice_target();
            comps.build_scene(&(), layout.viewport, 1.0, &mut target);
            let (slider_parts, _) = slider_parts_out.unwrap();

            let touch = ctk::PointerSource::Touch { id: 7 };
            let visible_x = if swapped { 10.0 } else { 380.0 };
            let thumb_cy = active_layouts[0].drawn_thumb.y + active_layouts[0].drawn_thumb.height * 0.5;
            let thumb_pt = [visible_x, thumb_cy];
            let track_pt = [visible_x, size_rect.y + 8.0];

            let mounted_thumb = assembly.hits.hit_test_owned_for(thumb_pt, touch).expect("mounted touch thumb hit");
            assert_eq!(slider_parts.get(mounted_thumb.2.local), Some(&PhonePart::Slider(0)));
            let mounted_track = assembly.hits.hit_test_owned_for(track_pt, touch).expect("mounted touch track hit");
            assert_eq!(slider_parts.get(mounted_track.2.local), Some(&PhonePart::SliderTrack(0)));
        }
    }

    #[test]
    fn split_window_control_order_paints_two_glass_pills_with_ctk_chrome_metrics() {
        let theme = CapyTheme::dark_default();
        let loc = Localizer::shared(UiLanguage::English);
        let dock = DockLayout::default();
        let order = WindowControlOrder::from_decoration_layout("close:minimize,maximize").expect("split order");
        let metrics = phone_window_control_metrics();
        let view = test_phone_bar_view(
            vec![
                sample_tile(1, PhoneTileKind::Capy, "capy"),
                sample_tile(2, PhoneTileKind::Menu, "menu"),
            ],
            false,
        );

        for (shape, expected_btn_w, expected_spacing) in [
            (ctk::WindowControlShape::Disc, HeaderSize::Medium.tile(), WINDOW_CONTROL_SPACING),
            (ctk::WindowControlShape::Caption, ctk::CAPTION_BUTTON_WIDTH, 0.0),
        ] {
            let chrome = WindowChromeState { control_shape: shape, ..WindowChromeState::default() };
            let native = metrics.side_widths(chrome, order);
            let native_counts = order.side_counts(chrome).map(|c| c as u32);
            let layout = PhoneLayout::resolve(
                &dock,
                WorkspacePreset::Painter,
                [390.0, 844.0],
                [0.0; 4],
                [0.0; 4],
                [0.0; 4],
                native,
                native_counts,
                false,
                true,
            )
            .expect("split pill layout");
            let left_pill = bounds_to_rect(layout.window_pills[0].expect("left pill"));
            let right_pill = bounds_to_rect(layout.window_pills[1].expect("right pill"));
            assert!(left_pill.max_x() < right_pill.x);

            let bar_mount = MountId::new(ctk::WidgetId::next(), ctk::MountGeneration::INITIAL);
            let content = PhoneBarContent {
                unsaved: false,
                layout: &layout,
                view: &view,
                grid_offers: None,
                reorder: None,
                grid_transform: None,
                grid_offset: [0.0, 0.0],
                neighbor_grid: None,
                color_pair: None,
                chrome,
                window_control_order: order,
                loc: &loc,
            };
            let mut bar_parts_out = None;
            let mut comps = ctk::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            comps.push(Probe(Some(|ctx: &mut PaintCtx<'_, LocalHit, u8>| {
                bar_parts_out = Some(mount_phone_bar(ctx, 0, bar_mount, &theme, &content));
            })));
            let mut assembly = ctk::SceneAssembly::new(ctk_scene::TransformTree::new(), layout.viewport, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
            let mut target = assembly.splice_target();
            comps.build_scene(&(), layout.viewport, 1.0, &mut target);
            let bar_parts = bar_parts_out.unwrap();

            let placed = phone_native_controls(&layout, order, chrome);
            assert_eq!(placed.len(), 3);
            assert_eq!(placed[0].0, WindowControlButton::Close);
            assert_eq!(placed[1].0, WindowControlButton::Minimize);
            assert_eq!(placed[2].0, WindowControlButton::Maximize);

            if shape == ctk::WindowControlShape::Disc {
                assert!(!assembly.list.commands.iter().any(|cmd| matches!(
                    *cmd,
                    DrawCmd::GlassPanel { rect, .. } if rect == left_pill || rect == right_pill
                )));
                for &(_, btn_rect) in &placed {
                    assert!(assembly.list.commands.iter().any(|cmd| matches!(
                        *cmd,
                        DrawCmd::GlassPanel { rect, radii, shape: ShapeKind::Circle, mode: ctk_scene::GlassMode::CanvasBlur, transform, .. }
                            if transform == TransformId::ROOT
                                && btn_rect.contains([rect.x + rect.width * 0.5, rect.y + rect.height * 0.5])
                                && (rect.width - rect.height).abs() < 0.01
                                && radii == Radii::uniform(rect.width * 0.5)
                    )));
                }
            } else {
                let left_group = placed[0].1;
                let right_group = placed[1].1.union(placed[2].1);
                assert!(assembly.list.commands.iter().any(|cmd| matches!(
                    *cmd,
                    DrawCmd::GlassPanel { rect, transform, .. } if rect == left_group && transform == TransformId::ROOT
                )));
                assert!(assembly.list.commands.iter().any(|cmd| matches!(
                    *cmd,
                    DrawCmd::GlassPanel { rect, transform, .. } if rect == right_group && transform == TransformId::ROOT
                )));
            }
            assert!((placed[0].1.width - expected_btn_w).abs() < 0.01);
            assert!((placed[1].1.width - expected_btn_w).abs() < 0.01);
            assert!((placed[2].1.width - expected_btn_w).abs() < 0.01);
            assert!((placed[2].1.x - placed[1].1.max_x() - expected_spacing).abs() < 0.01);
            assert!(placed[0].1.x >= left_pill.x && placed[0].1.max_x() <= left_pill.max_x());
            assert!(placed[1].1.x >= right_pill.x && placed[2].1.max_x() <= right_pill.max_x());

            let mouse = ctk::PointerSource::Mouse { button: ctk::MouseButton::Primary };
            for (button, rect) in &placed {
                let center = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
                let hit = assembly.hits.hit_test_owned_for(center, mouse).expect("window button hit");
                assert_eq!(bar_parts.get(hit.2.local), Some(&PhonePart::WindowControl(*button)));
            }
            let grip_pt = [right_pill.x + PhoneLayout::WINDOW_PILL_PAD + 2.0, right_pill.y + right_pill.height * 0.5];
            let title_hit = assembly.hits.hit_test_owned_for(grip_pt, mouse).expect("right pill grip hit");
            assert_eq!(bar_parts.get(title_hit.2.local), Some(&PhonePart::Title));

            let free = phone_slider_preview_free_rect(&layout);
            assert!(free.intersect(left_pill).is_empty());
            assert!(free.intersect(right_pill).is_empty());
        }
    }

    #[test]
    fn phone_slider_accessibility_values_do_not_double_units() {
        let theme = CapyTheme::dark_default();
        let loc = Localizer::shared(UiLanguage::English);
        let layout = test_phone_layout([390.0, 844.0], false);
        let view = test_phone_bar_view(
            vec![
                sample_tile(1, PhoneTileKind::Capy, "capy"),
                sample_tile(2, PhoneTileKind::Menu, "menu"),
            ],
            false,
        );
        let (size_fill, size_text) = crate::components::number_row::resolve_slider_fill_and_text(
            &ToolbarNumericBinding::BrushSize.numeric(),
            14.0,
        );
        let (strength_fill, strength_text) = crate::components::number_row::resolve_slider_fill_and_text(
            &ToolbarNumericBinding::BrushStrength.numeric(),
            1.0,
        );
        let size_rect = bounds_to_rect(layout.slider_rect(0));
        let strength_rect = bounds_to_rect(layout.slider_rect(1));
        let bar_mount = MountId::new(ctk::WidgetId::next(), ctk::MountGeneration::INITIAL);
        let slider_mount = MountId::new(ctk::WidgetId::next(), ctk::MountGeneration::INITIAL);
        let bar_content = PhoneBarContent {
            unsaved: false,
            layout: &layout,
            view: &view,
            grid_offers: None,
            reorder: None,
            grid_transform: None,
            grid_offset: [0.0, 0.0],
            neighbor_grid: None,
            color_pair: None,
            chrome: WindowChromeState::default(),
            window_control_order: WindowControlOrder::default(),
            loc: &loc,
        };
        let sliders_content = PhoneSlidersContent {
            layout: &layout,
            entries: [
                Some(PhoneSliderMountEntry {
                    binding: ToolbarNumericBinding::BrushSize,
                    rect: size_rect,
                    takes_open_presses: false,
                    fill: size_fill,
                    value: 14.0,
                    value_text: size_text.as_str(),
                    title: "Size",
                    bookmarks: &[],
                    thumb_transform: TransformId::ROOT,
                }),
                Some(PhoneSliderMountEntry {
                    binding: ToolbarNumericBinding::BrushStrength,
                    rect: strength_rect,
                    takes_open_presses: false,
                    fill: strength_fill,
                    value: 1.0,
                    value_text: strength_text.as_str(),
                    title: "Strength",
                    bookmarks: &[],
                    thumb_transform: TransformId::ROOT,
                }),
            ],
            root_transform: TransformId::ROOT,
            effect: EffectId::ROOT,
            second_tap: None,
            preview: None,
        };

        let mut comps = ctk::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.set_accessibility_active(true);
        comps.push(Probe(Some(|ctx: &mut PaintCtx<'_, LocalHit, u8>| {
            let _ = mount_phone_bar(ctx, 0, bar_mount, &theme, &bar_content);
            let _ = mount_phone_sliders(ctx, 1, slider_mount, &theme, &sliders_content);
        })));
        let mut assembly = ctk::SceneAssembly::new(ctk_scene::TransformTree::new(), layout.viewport, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        {
            let mut target = assembly.splice_target();
            comps.build_scene(&(), layout.viewport, 1.0, &mut target);
        }
        let mut tree = ctk::a11y::TreeBuilder::new(ROOT_NODE_ID, ROOT_NODE_ID);
        tree.push_child(ROOT_NODE_ID, DRAWING_WORKSPACE_ROOT_NODE_ID, Node::new(Role::GenericContainer));
        let update = comps.build_accessibility(&(), tree, Node::new(Role::Window));

        let (_, size_node) = update
            .nodes
            .iter()
            .find(|(id, _)| *id == PhonePart::Slider(0).node())
            .expect("size slider a11y node");
        assert_eq!(size_node.role(), Role::Slider);
        assert_eq!(size_node.value(), Some("14 px"));
        assert!(!size_node.value().unwrap().contains("pxpx"));

        let (_, strength_node) = update
            .nodes
            .iter()
            .find(|(id, _)| *id == PhonePart::Slider(1).node())
            .expect("strength slider a11y node");
        assert_eq!(strength_node.role(), Role::Slider);
        assert_eq!(strength_node.value(), Some("100 %"));
        assert!(!strength_node.value().unwrap().contains("%%"));
    }

    #[test]
    fn back_mask_and_android_exclusions_contain_resting_slider_touch_rects_on_both_sides() {
        let dock = DockLayout::default();
        let eps = 0.05_f32;
        for swapped in [false, true] {
            let mut layout = PhoneLayout::resolve(
                &dock,
                WorkspacePreset::Painter,
                [390.0, 844.0],
                [0.0; 4],
                [0.0; 4],
                [0.0; 4],
                [0.0; 2],
                [0; 2],
                swapped,
                false,
            )
            .expect("portrait layout");
            layout.gesture_insets = [24.0, 0.0, 24.0, 0.0];
            layout.safe_content_rect = layer_ui::Bounds { x: 24.0, y: 0.0, width: 342.0, height: 844.0 };
            layout.slider_interaction_rect = layer_ui::Bounds { x: 0.0, y: 0.0, width: 390.0, height: 844.0 };
            let rest_rects = [bounds_to_rect(layout.slider_rect(0)), bounds_to_rect(layout.slider_rect(1))];

            for fills in [[0.5, 0.5], [0.0, 1.0], [1.0, 0.0]] {
                let (_, rest_layouts) = phone_slider_layouts(&layout, rest_rects, fills);
                let mask = layout.edge_mask_for_fills(true, fills);
                let exclusions = layout.android_exclusion_rects_for_fills(false, true, fills, 2.0);
                assert!(!exclusions.is_empty());

                for index in 0..2 {
                    let u_hit = layout.slider_hit_geometry(index, fills[index]);
                    assert_eq!(rest_layouts[index].drawn_thumb, bounds_to_rect(u_hit.drawn_thumb));
                    assert_eq!(rest_layouts[index].touch_thumb_hit, bounds_to_rect(u_hit.touch_thumb_hit));
                    assert_eq!(rest_layouts[index].track_peek_hit, bounds_to_rect(u_hit.track_hit));

                    for (kind, rect) in [
                        ("touch_thumb_hit", rest_layouts[index].touch_thumb_hit),
                        ("track_peek_hit", rest_layouts[index].track_peek_hit),
                    ] {
                        assert!(!rect.is_empty(), "swapped={swapped} slider={index} {kind} empty");
                        let corners = [
                            [rect.x + eps, rect.y + eps],
                            [rect.max_x() - eps, rect.y + eps],
                            [rect.x + eps, rect.max_y() - eps],
                            [rect.max_x() - eps, rect.max_y() - eps],
                        ];
                        for pt in corners {
                            assert!(
                                mask.blocks_point(pt),
                                "swapped={swapped} fills={fills:?} slider={index} {kind} corner {pt:?} outside mask {mask:?}"
                            );
                            assert!(
                                exclusions.iter().any(|b| b.contains(pt[0], pt[1])),
                                "swapped={swapped} fills={fills:?} slider={index} {kind} corner {pt:?} outside android exclusions {exclusions:?}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn phone_zen_capy_button_matches_desktop_paint_zen_button_in_light_and_dark() {
        let loc = Localizer::shared(UiLanguage::English);
        let mut layout = test_phone_layout([390.0, 844.0], false);
        let zen_rect = Rect::new(PhoneLayout::SIDE_MARGIN, PhoneLayout::SIDE_MARGIN, PhoneLayout::TILE_SIZE, PhoneLayout::TILE_SIZE);
        layout.hidden = true;
        layout.grid = crate::theme::rect_to_bounds(zen_rect);
        layout.tiles = vec![crate::theme::rect_to_bounds(zen_rect)];

        let mut capy_tile = sample_tile(1, PhoneTileKind::Capy, "layer-capy-symbolic");
        capy_tile.selected = true;
        let view = test_phone_bar_view(vec![capy_tile], false);
        let content = PhoneBarContent {
            unsaved: false,
            layout: &layout,
            view: &view,
            grid_offers: None,
            reorder: None,
            grid_transform: None,
            grid_offset: [0.0, 0.0],
            neighbor_grid: None,
            color_pair: None,
            chrome: WindowChromeState::default(),
            window_control_order: WindowControlOrder::default(),
            loc: &loc,
        };
        let bar_mount = MountId::new(ctk::WidgetId::next(), ctk::MountGeneration::INITIAL);

        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            let (_, phone_cmds) = capture_local(layout.viewport, |ctx| {
                let _ = mount_phone_bar(ctx, 0, bar_mount, &theme, &content);
            });
            let (_, desktop_cmds) = capture_local(layout.viewport, |ctx| {
                super::paint_zen_button(
                    ctx,
                    &theme,
                    zen_rect,
                    "layer-capy-symbolic",
                    layout.capy_icon,
                    Interaction::default(),
                    1.0,
                );
            });
            assert_eq!(phone_cmds, desktop_cmds, "dark={}", theme.palette.dark);
            assert!(phone_cmds.iter().any(|cmd| matches!(cmd, DrawCmd::GlassPanel { rect, .. } if *rect == zen_rect)));
            let accent = theme.palette.accent.0;
            let header_sel = theme.palette.header_selection.0;
            assert!(!phone_cmds.iter().any(|cmd| matches!(
                cmd,
                DrawCmd::QuadSdf { fill, .. } if *fill == accent || *fill == header_sel
            )));
        }
    }

    #[test]
    fn phone_bar_base_rect_covers_translated_active_and_neighbor_grids() {
        let theme = CapyTheme::dark_default();
        let loc = Localizer::shared(UiLanguage::English);
        let layout = test_phone_layout([390.0, 844.0], false);
        let view = test_phone_bar_view(
            vec![
                sample_tile(1, PhoneTileKind::Capy, "capy"),
                sample_tile(2, PhoneTileKind::Menu, "menu"),
            ],
            true,
        );
        let grid_rect = bounds_to_rect(layout.grid);
        let neighbor_rect = grid_rect;
        let active_off = [-140.0, 0.0];
        let neighbor_off = [250.0, 0.0];
        let tile_rects: Vec<Rect> = layout.tiles.iter().take(2).copied().map(bounds_to_rect).collect();
        struct OffsetProbe<'a> {
            mount: MountId,
            theme: &'a CapyTheme,
            layout: &'a PhoneLayout,
            view: &'a PhoneBarView,
            tile_rects: &'a [Rect],
            neighbor_rect: Rect,
            loc: &'a Localizer,
        }
        impl ctk::Component for OffsetProbe<'_> {
            type Key = u8;
            type BuildCtx<'a> = ([f32; 2], [f32; 2]);
            type EventCtx<'a> = ();
            type Target = LocalHit;
            type Msg = ();
            fn key(&self) -> u8 { 0 }
            fn build(&mut self, inputs: &mut ctk::BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, LocalHit, u8>) {
                let (off, n_off) = inputs.read(|&(a, b)| ((a[0].to_bits(), a[1].to_bits()), (b[0].to_bits(), b[1].to_bits())));
                let off = [f32::from_bits(off.0), f32::from_bits(off.1)];
                let n_off = [f32::from_bits(n_off.0), f32::from_bits(n_off.1)];
                let frame_content = PhoneBarContent {
                    unsaved: false,
                    layout: self.layout,
                    view: self.view,
                    grid_offers: None,
                    reorder: None,
                    grid_transform: Some(TransformId::press_slot(1)),
                    grid_offset: off,
                    neighbor_grid: Some(PhoneGridNeighbor {
                        grid_rect: self.neighbor_rect,
                        tiles: &self.view.tiles,
                        tile_rects: self.tile_rects,
                        color_pair: None,
                        transform: TransformId::press_slot(2),
                        offset: n_off,
                    }),
                    color_pair: None,
                    chrome: WindowChromeState::default(),
                    window_control_order: WindowControlOrder::default(),
                    loc: self.loc,
                };
                inputs.publish((out, self.mount, self.theme, &frame_content), |_, (out, mount, theme, content)| {
                    let _ = mount_phone_bar(out, 0, mount, theme, content);
                });
            }
        }
        let bar_mount = MountId::new(ctk::WidgetId::next(), ctk::MountGeneration::INITIAL);
        let mut damage = ctk::PodDamageTracker::new();
        let mut motion = ctk::CompositorMotionState::default();
        let viewport = layout.viewport;
        let mut comps = ctk::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(OffsetProbe {
            mount: bar_mount,
            theme: &theme,
            layout: &layout,
            view: &view,
            tile_rects: &tile_rects,
            neighbor_rect,
            loc: &loc,
        });
        let elevation = theme.metrics.elevation;
        let run_frame = |comps: &mut ctk::Components<OffsetProbe<'_>>, offsets: ([f32; 2], [f32; 2]), damage: &mut ctk::PodDamageTracker, motion: &mut ctk::CompositorMotionState| {
            damage.begin_frame();
            let mut assembly = ctk::SceneAssembly::new(ctk_scene::TransformTree::new(), viewport, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
            {
                let mut target = assembly.splice_target();
                comps.build_selected(
                    &offsets,
                    (viewport, 1.0),
                    0,
                    &mut target,
                    |_| true,
                    |comp, subtree, translation| {
                        damage.record_subtree(ctk::Component::key(comp), subtree, translation, &elevation, 0.0);
                    },
                );
            }
            assembly.finalize(viewport, 1, false, 0, damage, motion).0
        };
        let _ = run_frame(&mut comps, ([0.0, 0.0], [390.0, 0.0]), &mut damage, &mut motion);
        let tx = run_frame(&mut comps, (active_off, neighbor_off), &mut damage, &mut motion);
        let clip = Rect::from_size(viewport);
        let expected_active = grid_rect.translate(active_off[0], active_off[1]).intersect(clip);
        let expected_neighbor = neighbor_rect.translate(neighbor_off[0], neighbor_off[1]).intersect(clip);
        assert!(!tx.full_redraw);
        let damaged = tx.dirty_rects.into_iter().fold(Rect::ZERO, Rect::union);
        assert!(damaged.x <= expected_active.x + 0.5 && damaged.max_x() >= expected_active.max_x() - 0.5, "damage {damaged:?} must cover active {expected_active:?}");
        assert!(damaged.x <= expected_neighbor.x + 0.5 && damaged.max_x() >= expected_neighbor.max_x() - 0.5, "damage {damaged:?} must cover neighbor {expected_neighbor:?}");
    }

    #[test]
    fn phone_disc_window_controls_match_desktop_circular_glass_in_portrait_and_landscape() {
        let loc = Localizer::shared(UiLanguage::English);
        let dock = DockLayout::default();
        let chrome = WindowChromeState {
            control_shape: ctk::WindowControlShape::Disc,
            ..WindowChromeState::default()
        };
        let order = WindowControlOrder::from_decoration_layout(":minimize,maximize,close").unwrap();
        let metrics = phone_window_control_metrics();
        let native = metrics.side_widths(chrome, order);
        let native_counts = order.side_counts(chrome).map(|c| c as u32);
        let view = test_phone_bar_view(
            vec![
                sample_tile(1, PhoneTileKind::Capy, "capy"),
                sample_tile(2, PhoneTileKind::Menu, "menu"),
            ],
            false,
        );

        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            let desktop_vp = [1440.0, 900.0];
            let header_mount = MountId::new(ctk::WidgetId::next(), ctk::MountGeneration::INITIAL);
            let frame = super::mounted::HeaderPaintFrame {
                want_inventory: false,
                theme,
                viewport: desktop_vp,
                chrome,
                window_control_order: order,
                system_status: SystemStatus::default(),
                zen_effect: EffectId::ROOT,
            };
            let mut desktop_comps = ctk::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            desktop_comps.push(Probe(Some(|ctx: &mut PaintCtx<'_, LocalHit, u8>| {
                let _ = super::mounted::mount_header(ctx, 0, header_mount, &frame, None);
            })));
            let mut desktop_asm = ctk::SceneAssembly::new(ctk_scene::TransformTree::new(), desktop_vp, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
            let mut desktop_target = desktop_asm.splice_target();
            desktop_comps.build_scene(&(), desktop_vp, 1.0, &mut desktop_target);
            let desktop_layout = window_control_metrics(HeaderSize::Small).layout_ordered(desktop_vp[0], chrome, order);
            let desktop_close = desktop_layout.as_slice().iter().find(|(b, _)| *b == WindowControlButton::Close).unwrap().1;
            let (d_rect, d_radii, d_shape, d_mode, d_tint, d_contrast) = desktop_asm.list.commands.iter().find_map(|cmd| match *cmd {
                DrawCmd::GlassPanel { rect, radii, shape, mode, tint, contrast, .. }
                    if desktop_close.contains([rect.x + rect.width * 0.5, rect.y + rect.height * 0.5]) && rect.width < desktop_close.width =>
                {
                    Some((rect, radii, shape, mode, tint, contrast))
                }
                _ => None,
            }).expect("desktop close circular glass backing");

            for viewport in [[390.0, 844.0], [844.0, 390.0]] {
                let layout = PhoneLayout::resolve(
                    &dock,
                    WorkspacePreset::Painter,
                    viewport,
                    [0.0; 4],
                    [0.0; 4],
                    [0.0; 4],
                    native,
                    native_counts,
                    false,
                    true,
                )
                .expect("phone layout");
                let pill = bounds_to_rect(layout.window_pill().expect("window pill"));
                let bar_mount = MountId::new(ctk::WidgetId::next(), ctk::MountGeneration::INITIAL);
                let content = PhoneBarContent {
                    unsaved: false,
                    layout: &layout,
                    view: &view,
                    grid_offers: None,
                    reorder: None,
                    grid_transform: None,
                    grid_offset: [0.0, 0.0],
                    neighbor_grid: None,
                    color_pair: None,
                    chrome,
                    window_control_order: order,
                    loc: &loc,
                };
                let mut comps = ctk::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
                comps.push(Probe(Some(|ctx: &mut PaintCtx<'_, LocalHit, u8>| {
                    let _ = mount_phone_bar(ctx, 0, bar_mount, &theme, &content);
                })));
                let mut asm = ctk::SceneAssembly::new(ctk_scene::TransformTree::new(), viewport, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
                let mut target = asm.splice_target();
                comps.build_scene(&(), viewport, 1.0, &mut target);

                assert!(
                    !asm.list.commands.iter().any(|cmd| matches!(*cmd, DrawCmd::GlassPanel { rect, .. } if rect == pill)),
                    "vp={viewport:?}: Disc phone controls must not paint a rounded-rect wrapper pill"
                );
                for (button, btn_rect) in phone_native_controls(&layout, order, chrome) {
                    let discs: Vec<_> = asm.list.commands.iter().filter_map(|cmd| match *cmd {
                        DrawCmd::GlassPanel { rect, radii, shape, mode, tint, contrast, .. }
                            if btn_rect.contains([rect.x + rect.width * 0.5, rect.y + rect.height * 0.5]) =>
                        {
                            Some((rect, radii, shape, mode, tint, contrast))
                        }
                        _ => None,
                    }).collect();
                    assert_eq!(discs.len(), 1, "vp={viewport:?} {button:?}: expected one circular backing disc");
                    let (p_rect, p_radii, p_shape, p_mode, p_tint, p_contrast) = discs[0];
                    assert!((p_rect.width - d_rect.width).abs() < 0.01 && (p_rect.height - d_rect.height).abs() < 0.01);
                    assert_eq!(p_radii, d_radii);
                    assert_eq!(p_shape, d_shape);
                    assert_eq!(p_mode, d_mode);
                    assert_eq!(p_tint, d_tint);
                    assert_eq!(p_contrast, d_contrast);
                }
            }
        }
    }

    #[test]
    fn mount_phone_sliders_expands_painted_damage_bounds_for_rail_shadows_on_both_edges() {
        let theme = CapyTheme::dark_default();
        let dock = DockLayout::default();
        let viewport = [390.0, 844.0];
        for swapped in [false, true] {
            let layout = PhoneLayout::resolve(
                &dock,
                WorkspacePreset::Painter,
                viewport,
                [0.0; 4],
                [0.0; 4],
                [0.0; 4],
                [0.0; 2],
                [0; 2],
                swapped,
                false,
            )
            .expect("phone layout");
            let rest0 = bounds_to_rect(layout.slider_rect(0));
            let rest1 = bounds_to_rect(layout.slider_rect(1));
            let active0 = bounds_to_rect(layout.slider_active_rect(0));
            let active1 = bounds_to_rect(layout.slider_active_rect(1));
            for [r0, r1] in [[rest0, rest1], [active0, active1]] {
                let entries = [
                    Some(PhoneSliderMountEntry {
                        binding: ToolbarNumericBinding::BrushSize,
                        rect: r0,
                        takes_open_presses: false,
                        fill: 0.5,
                        value: 24.0,
                        value_text: "24",
                        title: "Size",
                        bookmarks: &[],
                        thumb_transform: TransformId::ROOT,
                    }),
                    Some(PhoneSliderMountEntry {
                        binding: ToolbarNumericBinding::BrushStrength,
                        rect: r1,
                        takes_open_presses: false,
                        fill: 0.5,
                        value: 100.0,
                        value_text: "100%",
                        title: "Strength",
                        bookmarks: &[],
                        thumb_transform: TransformId::ROOT,
                    }),
                ];
                let content = PhoneSlidersContent {
                    layout: &layout,
                    entries,
                    root_transform: TransformId::ROOT,
                    effect: EffectId::ROOT,
                    second_tap: None,
                    preview: None,
                };
                let ((_, painted), _) = capture_local(viewport, |ctx| {
                    mount_phone_sliders(
                        ctx,
                        0,
                        MountId::new(ctk::WidgetId::next(), ctk::MountGeneration::INITIAL),
                        &theme,
                        &content,
                    )
                });
                let vp = Rect::from_size(viewport);
                let expected = r0.expand(21.0).intersect(vp).union(r1.expand(21.0).intersect(vp));
                assert_eq!(painted, expected);
            }
        }
    }

    #[test]
    fn landscape_slider_preview_clears_sibling_rail_on_both_edges_and_keeps_own_rail_offset() {
        let theme = CapyTheme::dark_default();
        let loc = Localizer::shared(UiLanguage::English);
        let touch = ctk::PointerSource::Touch { id: 1 };
        let mount_preview = |layout: &PhoneLayout, preview_index: usize| {
            let size_rect = bounds_to_rect(layout.slider_active_rect(0));
            let strength_rect = bounds_to_rect(layout.slider_active_rect(1));
            let slider_mount = MountId::new(ctk::WidgetId::next(), ctk::MountGeneration::INITIAL);
            let content = PhoneSlidersContent {
                layout,
                entries: [
                    Some(PhoneSliderMountEntry {
                        binding: ToolbarNumericBinding::BrushSize,
                        rect: size_rect,
                        takes_open_presses: false,
                        fill: 0.5,
                        value: 24.0,
                        value_text: "24 px",
                        title: "Size",
                        bookmarks: &[],
                        thumb_transform: TransformId::ROOT,
                    }),
                    Some(PhoneSliderMountEntry {
                        binding: ToolbarNumericBinding::BrushStrength,
                        rect: strength_rect,
                        takes_open_presses: false,
                        fill: 0.5,
                        value: 0.5,
                        value_text: "50 %",
                        title: "Strength",
                        bookmarks: &[],
                        thumb_transform: TransformId::ROOT,
                    }),
                ],
                root_transform: TransformId::ROOT,
                effect: EffectId::ROOT,
                second_tap: None,
                preview: Some(PhoneSliderPreviewMount {
                    index: preview_index,
                    generation: 1,
                    show_bookmark: true,
                    stamp_texture: None,
                    view_scale: 1.0,
                    body_filter: ctk_scene::HitPointerFilter::All,
                    on_screen: false,
                    swipe: &PreviewSwipe::new(),
                    localizer: &loc,
                }),
            };
            let mut parts_out = None;
            let mut comps = ctk::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            comps.push(Probe(Some(|ctx: &mut PaintCtx<'_, LocalHit, u8>| {
                parts_out = Some(mount_phone_sliders(ctx, 1, slider_mount, &theme, &content).0);
            })));
            let mut assembly = ctk::SceneAssembly::new(
                ctk_scene::TransformTree::new(),
                layout.viewport,
                1.0,
                0.0,
                ctk_scene::CornerCurve::SQUIRCLE,
            );
            let mut target = assembly.splice_target();
            comps.build_scene(&(), layout.viewport, 1.0, &mut target);
            let card = assembly.list.commands.iter().find_map(|cmd| match *cmd {
                DrawCmd::GlassPanel { rect, shape: ShapeKind::Superellipse, .. } => Some(rect),
                _ => None,
            }).expect("preview card superellipse");
            (parts_out.unwrap(), assembly, card)
        };

        for swapped in [false, true] {
            let layout = test_phone_layout([891.0, 412.0], swapped);
            assert!(layout.landscape);
            let rail_rects = [bounds_to_rect(layout.slider_active_rect(0)), bounds_to_rect(layout.slider_active_rect(1))];
            assert!(!rail_rects[0].is_empty() && !rail_rects[1].is_empty());
            let (active_layouts, _) = phone_slider_layouts(&layout, rail_rects, [0.5, 0.5]);

            let free = phone_slider_preview_free_rect(&layout);
            assert!(free.intersect(rail_rects[0]).is_empty(), "swapped={swapped}: free {free:?} must clear size rail {:?}", rail_rects[0]);
            assert!(free.intersect(rail_rects[1]).is_empty(), "swapped={swapped}: free {free:?} must clear strength rail {:?}", rail_rects[1]);

            for preview_index in [0usize, 1usize] {
                let sibling = 1 - preview_index;
                let (parts, assembly, card) = mount_preview(&layout, preview_index);

                assert!(
                    card.intersect(rail_rects[sibling]).is_empty(),
                    "swapped={swapped} preview={preview_index}: card {card:?} must not intersect sibling rail {:?}",
                    rail_rects[sibling],
                );
                assert!(
                    card.intersect(active_layouts[sibling].touch_thumb_hit).is_empty(),
                    "swapped={swapped} preview={preview_index}: card {card:?} must not intersect sibling thumb hit {:?}",
                    active_layouts[sibling].touch_thumb_hit,
                );
                if swapped {
                    let expected_x = rail_rects[1].max_x() + PhoneLayout::SLIDER_EDGE_GAP;
                    assert!((card.x - expected_x).abs() < 0.5, "swapped=true preview={preview_index}: card.x {} != {expected_x}", card.x);
                } else {
                    let expected_max_x = rail_rects[0].x - PhoneLayout::SLIDER_EDGE_GAP;
                    assert!((card.max_x() - expected_max_x).abs() < 0.5, "swapped=false preview={preview_index}: card.max_x() {} != {expected_max_x}", card.max_x());
                }

                let sibling_thumb = active_layouts[sibling].drawn_thumb;
                let sibling_pt = [
                    sibling_thumb.x + sibling_thumb.width * 0.5,
                    sibling_thumb.y + sibling_thumb.height * 0.5,
                ];
                let hit = assembly.hits.hit_test_owned_for(sibling_pt, touch).expect("sibling thumb hit");
                assert_eq!(
                    parts.get(hit.2.local),
                    Some(&PhonePart::Slider(sibling)),
                    "swapped={swapped} preview={preview_index}: tapping sibling knob must hit sibling slider, not preview card",
                );
            }
        }

        for swapped in [false, true] {
            let layout = test_phone_layout([390.0, 844.0], swapped);
            assert!(!layout.landscape);
            let size_rect = bounds_to_rect(layout.slider_active_rect(0));
            let (_, _, card) = mount_preview(&layout, 0);
            if swapped {
                let expected_x = size_rect.max_x() + PhoneLayout::SLIDER_EDGE_GAP;
                assert!((card.x - expected_x).abs() < 0.5, "portrait swapped=true card.x {} != {expected_x}", card.x);
            } else {
                let expected_max_x = size_rect.x - PhoneLayout::SLIDER_EDGE_GAP;
                assert!((card.max_x() - expected_max_x).abs() < 0.5, "portrait swapped=false card.max_x() {} != {expected_max_x}", card.max_x());
            }
        }
    }
}

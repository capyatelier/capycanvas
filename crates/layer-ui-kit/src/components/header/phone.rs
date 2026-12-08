use super::*;
use super::ids::*;
use super::mounted::{ChromeControl, ChromeMount, part_node};
use accesskit::{Node, NodeId, Role};
use ctk::a11y::{ak_rect, container_node, toggle_button};
use ctk::paint::ButtonParent;
use ctk::{LocalHit, MountId, PartTable, WindowControls};
use ctk_scene::TransformId;
use layer_ui::{Axis, DrawerSource, Edge, PhoneBarView, PhoneLayout, TileStyle, TileView, ToolbarControl, ToolbarNumericBinding, ToolbarSliderStyle};
use crate::components::brush_slider::{BrushSliderGeometry, BrushSliderMount, BrushWedgeSlider};
use crate::components::controls::paint_toolbar_divider;
use crate::components::surface::header_pill;
use crate::{CapyWindowControl, bounds_to_rect};

pub const PHONE_BAR_NODE_ID: NodeId = NodeId(80_600);
const PHONE_PART_BASE: u64 = 80_700;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PhonePart { Bar(usize), Title, Capy, Gallery, Tool(u32), Settings, Slider(usize), WindowControl(WindowControlButton) }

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

pub fn phone_slider_geometry(layout: &PhoneLayout, index: usize) -> BrushSliderGeometry {
    let rect = bounds_to_rect([layout.size, layout.strength][index.min(1)]);
    let axis = if layout.edge == Edge::Top { Axis::Horizontal } else { Axis::Vertical };
    BrushSliderGeometry {
        stretch_distance: layout.slider_stretch_distance(),
        ..BrushSliderGeometry::compute(rect, axis, TileStyle::Medium, ToolbarSliderStyle::default(), BrushSliderMount::Standalone)
    }
}

pub struct PhoneSlider<'a> {
    pub binding: ToolbarNumericBinding,
    pub value_text: &'a str,
    pub unit: &'a str,
    pub title: &'a str,
    pub thumb: TransformId,
    pub enabled: bool,
}

pub struct PhoneBarContent<'a> {
    pub layout: &'a PhoneLayout,
    pub view: &'a PhoneBarView,
    pub tools: &'a [Rect],
    pub lifted: Option<usize>,
    pub sliders: [PhoneSlider<'a>; 2],
    pub capy_icon: &'static str,
    pub drawer: Option<(Option<u32>, DrawerSource)>,
    pub capy_source: Option<DrawerSource>,
    pub color_pair: Option<ColorPair>,
    pub chrome: WindowChromeState,
    pub window_control_order: WindowControlOrder,
    pub loc: &'a Localizer,
}

pub fn phone_native_controls(layout: &PhoneLayout, order: WindowControlOrder, chrome: WindowChromeState) -> Vec<(WindowControlButton, Rect)> {
    (0..2).flat_map(|side| {
        let buttons = order.side(side, chrome);
        let count = buttons.clone().count();
        buttons.enumerate().filter_map(move |(index, button)| {
            let rect = if layout.edge == Edge::Top {
                let group = layout.native_control(side, 0)?;
                let width = group.width / count.max(1) as f32;
                Rect::new(group.x + width * index as f32, group.y, width, group.height)
            } else { bounds_to_rect(layout.native_control(side, index as u32)?) };
            Some((button, rect))
        })
    }).collect()
}

pub fn mount_phone_bar<O: Copy + Eq + std::hash::Hash>(
    out: &mut PaintCtx<'_, LocalHit, O>, owner: O, mount: MountId, theme: &CapyTheme, content: &PhoneBarContent<'_>, glass: GlassState,
) -> PartTable<PhonePart> {
    let layout = content.layout;
    let mut controls = ChromeMount::new(owner, mount);
    let mut children = Vec::new();
    let vertical = layout.edge != Edge::Top;
    let bars: [Option<ctk_scene::NodeId>; 2] = std::array::from_fn(|side| {
        let rect = bounds_to_rect(layout.bars[side]);
        (!rect.is_empty()).then(|| {
            let hit = controls.hit(PhonePart::Bar(side));
            out.hit_unconditional_shaped(rect, ctk_scene::ShapeKind::Squircle, ctk_scene::Radii::ZERO, ctk_scene::CursorIcon::Default, hit)
        })
    });
    let bar_of = |rect: Rect| layout.bars.iter().position(|bar| bar.contains(rect.x + rect.width * 0.5, rect.y + rect.height * 0.5))
        .and_then(|side| bars[side]);
    let title = bounds_to_rect(layout.title);
    if !title.is_empty() { let hit = controls.hit(PhonePart::Title); out.hit_unconditional(title, hit); }
    let mut painted = Rect::ZERO;
    for chip in layout.chips {
        let rect = bounds_to_rect(chip);
        if rect.is_empty() { continue; }
        let joined = content.drawer.map(|(_, source)| source).into_iter().chain(content.capy_source)
            .fold([false; 4], |joined, source| std::array::from_fn(|corner| joined[corner] || source.corners(chip)[corner]));
        let radii = ctk::connected_radii(rect.width.min(rect.height) * 0.5, joined);
        header_pill(out, theme, CapySurface::HeaderBar, rect, radii, glass);
        out.record_damage(rect);
        painted = painted.union(rect);
    }
    for (index, view) in content.view.tools.iter().enumerate() {
        let Some(&rect) = content.tools.get(index) else { continue };
        if rect.is_empty() { continue; }
        if view.choice.control == ToolbarControl::Divider {
            paint_toolbar_divider(out, theme, rect, vertical);
            continue;
        }
        let Some(id) = view.id else { continue };
        let hit_rect = if content.lifted.is_some() { rect } else { bounds_to_rect(layout.tool_hits[index]) };
        let source = content.drawer.filter(|(tool, _)| *tool == Some(id)).map(|(_, source)| source);
        let ghost = (content.lifted == Some(index)).then(|| ctk::PickupGhost { rect, removing: false }.begin(out, theme));
        out.with_hit_parent(bar_of(rect), |out| paint_tile(out, theme, &mut controls, &mut children, PhonePart::Tool(id), rect, hit_rect, view, layout.icon, source, content.color_pair));
        if let Some(scope) = ghost { scope.end(out); }
    }
    let gallery = bounds_to_rect(layout.gallery);
    if !gallery.is_empty() {
        out.with_hit_parent(bar_of(gallery), |out| paint_tile(out, theme, &mut controls, &mut children, PhonePart::Gallery, gallery,
            bounds_to_rect(layout.gallery_hit), &content.view.gallery, layout.icon, None, None));
    }
    let settings_source = content.drawer.filter(|(tool, _)| tool.is_none()).map(|(_, source)| source);
    let settings = bounds_to_rect(layout.settings);
    if !settings.is_empty() {
        out.with_hit_parent(bar_of(settings), |out| paint_tile(out, theme, &mut controls, &mut children, PhonePart::Settings, settings,
            bounds_to_rect(layout.settings_hit), &content.view.settings, layout.icon, settings_source, None));
    }
    for (index, slider) in content.sliders.iter().enumerate() {
        let rect = bounds_to_rect([layout.size, layout.strength][index]);
        if rect.is_empty() { continue; }
        let part = PhonePart::Slider(index);
        let state = controls.button(part, slider.enabled).bind(out, owner, rect, ButtonParent::Children(&mut children), || {
            let mut node = Node::new(Role::Slider);
            node.set_author_id(format!("phone-slider-{index}"));
            node.set_label(slider.title);
            node.set_value(format!("{}{}", slider.value_text, slider.unit));
            node.set_bounds(ak_rect(rect));
            node
        }).with(Interaction::DISABLED, !slider.enabled);
        BrushWedgeSlider {
            binding: slider.binding, geom: phone_slider_geometry(layout, index), tile_style: TileStyle::Medium,
            value_text: slider.value_text, unit: slider.unit, title: slider.title, bookmarks: &[],
            thumb_transform: slider.thumb, state, cap_state: Interaction::NONE,
        }.paint(out, theme);
    }
    let capy = bounds_to_rect(layout.capy);
    if !capy.is_empty() {
        let state = out.with_hit_parent(bar_of(capy), |out| controls.button(PhonePart::Capy, true).bind(out, owner, bounds_to_rect(layout.capy_target),
            ButtonParent::Children(&mut children), || toggle_button("phone-capy", content.view.capy.as_ref(), capy, false, true)));
        match content.capy_source {
            Some(source) => paint_header_tool_tile(out, theme, &HeaderToolTileSpec {
                rect: capy, glyph: ControlGlyph::Symbol(content.capy_icon), icon_size: layout.capy_icon, state,
                drawer_source: Some(source), group_marker_content: None,
            }),
            None => paint_zen_button(out, theme, capy, content.capy_icon, layout.capy_icon, state, GlassState::STILL),
        }
    }
    let window_controls = WindowControls {
        class_standard: CapyWindowControl::Standard, class_close: CapyWindowControl::PhoneClose,
        metrics: window_control_metrics(HeaderSize::Medium), viewport_width: 0.0, chrome: content.chrome,
    };
    let labels = window_control_labels(content.loc);
    for (button, rect) in phone_native_controls(layout, content.window_control_order, content.chrome) {
        let label = labels.label_for(button, content.chrome.maximized).to_owned();
        let state = out.with_hit_parent(bar_of(rect), |out| controls.button(PhonePart::WindowControl(button), true).bind(out, owner, rect,
            ButtonParent::Children(&mut children), || ctk::a11y::action_button(label, rect)));
        window_controls.paint_button(out, theme, button, rect, state);
        painted = painted.union(rect);
    }
    out.set_base_rect(painted, false);
    if out.declares_a11y() && !children.is_empty() {
        let label = content.loc.text(MessageId::NATIVE_HEADER_APPLICATION_HEADER);
        out.a11y(Some(DRAWING_WORKSPACE_ROOT_NODE_ID), PHONE_BAR_NODE_ID, || container_node(Role::Toolbar, "phone-bar", label.as_ref(), ak_rect(painted), children));
    }
    controls.parts
}

#[allow(clippy::too_many_arguments)]
fn paint_tile<O: Copy + Eq + std::hash::Hash>(
    out: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, controls: &mut ChromeMount<O, PhonePart>, children: &mut Vec<NodeId>,
    part: PhonePart, rect: Rect, hit: Rect, view: &TileView, icon: f32, source: Option<DrawerSource>, colors: Option<ColorPair>,
) {
    let enabled = view.enabled || view.has_variants;
    let owner = controls.owner;
    let state = controls.button(part, enabled).bind(out, owner, hit, ButtonParent::Children(children), || {
        let author_id = match part {
            PhonePart::Gallery => "phone-gallery".to_owned(),
            PhonePart::Settings => "phone-tool-settings".to_owned(),
            PhonePart::Tool(id) => format!("phone-tool-{id}"),
            _ => format!("phone-tool-{}", view.id.map_or_else(|| "settings".to_owned(), |id| id.to_string())),
        };
        let mut node = toggle_button(author_id, view.tooltip.as_str(), rect, view.choice.selected, enabled);
        if view.menu { node.set_has_popup(accesskit::HasPopup::Menu); }
        node
    }).with(Interaction::SELECTED, view.choice.selected).with(Interaction::DISABLED, !view.enabled);
    let glyph = match colors.filter(|_| view.resolved_control == ToolbarControl::Color) {
        Some(pair) => ControlGlyph::Colors(pair),
        None => ControlGlyph::Symbol(view.choice.icon),
    };
    paint_header_tool_tile(out, theme, &HeaderToolTileSpec {
        rect, glyph, icon_size: icon, state, drawer_source: source, group_marker_content: view.has_variants.then_some(rect),
    });
}

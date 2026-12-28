pub(crate) mod canvas; pub(crate) mod panels; pub(crate) mod popups;

use accesskit::{Node, NodeId, Role};
use ctk::a11y::{TreeBuilder, keyed_node, viewport_ak_rect};
pub(crate) use ctk::a11y::label_node;
use ctk::{MountId, Update};
use layer_ui::{Panel, UiAction};
use crate::{hit::ComponentKey, host::HostState, panels::AppIntent};

pub use layer_ui_kit::components::header::ids::*;
pub const DRAWING_CANVAS_NODE_ID: NodeId = NodeId(8);

pub const CANVAS_VIEW_INFO_NODE_ID: NodeId = NodeId(10); pub const CANVAS_CAMERA_NODE_ID: NodeId = NodeId(11);

pub const NAVIGATOR_OVERVIEW_NODE_ID: NodeId = NodeId(22); pub const LAYER_NEW_NODE_ID: NodeId = NodeId(23);
pub const LAYER_DELETE_NODE_ID: NodeId = NodeId(24); pub const TOOL_DRAWER_NODE_ID: NodeId = NodeId(25);
pub const LAYER_BLEND_NODE_ID: NodeId = NodeId(26);
pub fn quick_menu_drawer_node_id() -> NodeId { keyed_node(TOOL_DRAWER_NODE_ID.0, "quick-menu") }
pub fn settings_bar_sheet_node_id() -> NodeId { keyed_node(SETTINGS_BAR_NODE_ID.0, "sheet") }

pub fn divider_node_id(id: u32) -> NodeId { NodeId(DIVIDER_BASE + u64::from(id)) }
pub(crate) fn divider_of(node: NodeId) -> Option<u32> {
    (DIVIDER_BASE..COLUMN_DRAWER_BASE).contains(&node.0).then(|| (node.0 - DIVIDER_BASE) as u32)
}

pub const PANEL_GROUP_BASE: u64 = 1_000;
pub const GROUP_GRIP_BASE: u64 = 5_000; pub const PANEL_TABLIST_OFFSET: u64 = 10_000;
pub const DIVIDER_BASE: u64 = 15_000; pub const COLUMN_DRAWER_BASE: u64 = 18_000;
pub const COLUMN_ICON_BASE: u64 = 19_000; pub const PANEL_TAB_BASE: u64 = 20_000;
pub const SLIDER_BASE: u64 = 30_000; pub const SLIDER_INPUT_BASE: u64 = 35_000;
pub const LAYERS_LIST_NODE_ID: NodeId = NodeId(40_000); pub const LAYER_ROW_BASE: u64 = 40_100;
pub const LAYER_RENAME_NODE_ID: NodeId = NodeId(49_999);
pub fn reading_popover_node_id() -> NodeId { keyed_node(WORKSPACE_CONTAINER_NODE_ID.0, ("reading", "popover")) }
pub fn reading_input_node_id() -> NodeId { keyed_node(WORKSPACE_CONTAINER_NODE_ID.0, ("reading", "input")) }
pub fn reading_base_node_id() -> NodeId { keyed_node(WORKSPACE_CONTAINER_NODE_ID.0, ("reading", "base")) }
pub fn reading_error_node_id() -> NodeId { keyed_node(WORKSPACE_CONTAINER_NODE_ID.0, ("reading", "error")) }
pub fn reading_button_node_id(part: u64) -> NodeId { keyed_node(WORKSPACE_CONTAINER_NODE_ID.0, ("reading", "button", part)) }
pub const COLOR_WHEEL_NODE_ID: NodeId = NodeId(50_000); pub const HDR_ARC_NODE_ID: NodeId = NodeId(50_001);
pub const CURVE_PLOT_BASE: u64 = 52_000; pub const TOOL_GROUP_BASE: u64 = 55_000;
pub const BRUSHES_LIST_NODE_ID: NodeId = NodeId(60_000); pub const BRUSH_ROW_BASE: u64 = 60_100;
pub const TOOLBAR_TILE_BASE: u64 = 65_000; pub const POPUP_MENU_NODE_ID: NodeId = NodeId(70_000);
pub const POPUP_ITEM_BASE: u64 = 70_100; pub const TOOLTIP_NODE_ID: NodeId = NodeId(79_000);

pub fn slider_node_id(panel: Panel, id: &crate::SliderId) -> NodeId { keyed_node(SLIDER_BASE, (panel, id)) }
pub fn slider_input_node_id(panel: Panel, id: &crate::SliderId) -> NodeId { keyed_node(SLIDER_INPUT_BASE, (panel, id)) }
pub fn toolbar_tile_node_id(panel: Panel, tile_id: u32) -> NodeId { keyed_node(TOOLBAR_TILE_BASE, (panel, tile_id)) }
pub fn panel_tab_node_id(group: u32, panel: Panel) -> NodeId { keyed_node(PANEL_TAB_BASE, (group, panel)) }
pub fn column_icon_node_id(col: u32, group: u32, panel: Panel) -> NodeId { keyed_node(COLUMN_ICON_BASE, (col, group, panel)) }
pub fn layer_row_node_id(mount: MountId, epoch: u64, id: u64) -> NodeId { keyed_node(LAYER_ROW_BASE, (mount, epoch, id)) }

pub(crate) fn panel_slug(panel: Panel) -> String { String::from(panel) }
pub(crate) fn action_update(action: UiAction) -> Update<AppIntent> { Update::intent(AppIntent::from(action)) }

pub(crate) fn new_tree_builder(state: &HostState) -> (TreeBuilder<ComponentKey>, Node) {
    let (loc, vp_rect) = (state.localizer(), viewport_ak_rect(state.last_viewport));
    let label = layer_ui::bootstrap_view(&loc).drawing_workspace;
    let mut tree = TreeBuilder::new(ROOT_NODE_ID, DRAWING_CANVAS_NODE_ID)
        .with_toolkit("Capy Canvas", env!("CARGO_PKG_VERSION"));
    let group_node = || {
        let mut n = Node::new(Role::Group);
        n.set_label(label.as_ref()); n.set_bounds(vp_rect); n
    };
    let mut workspace = group_node();
    if state.snapshot.as_deref().is_some_and(|s| s.launch.visible) {
        workspace.set_busy();
    }
    tree.push_child(ROOT_NODE_ID, DRAWING_WORKSPACE_ROOT_NODE_ID, workspace);
    tree.push_child(DRAWING_WORKSPACE_ROOT_NODE_ID, WORKSPACE_CONTAINER_NODE_ID, group_node());
    let mut root = Node::new(Role::Window);
    root.set_label(crate::header::window_title(state.snapshot.as_deref(), &loc));
    root.set_bounds(vp_rect);
    (tree, root)
}

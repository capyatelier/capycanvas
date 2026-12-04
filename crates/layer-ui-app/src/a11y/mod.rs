pub(crate) mod canvas; pub(crate) mod panels; pub(crate) mod popups;

use accesskit::{ActionRequest, Node, NodeId, Role, TreeUpdate};
use ctk::a11y::{TreeBuilder, keyed_node, slugify_camel, viewport_ak_rect};
pub(crate) use ctk::a11y::{label_node, labeled_tab, union_non_empty};
use ctk::{MountId, Update};
use layer_ui::{CommandId, Panel, UiAction};
use crate::{hit::ComponentKey, host::{HostState, UiEventOutcome, WorkspaceHost}, panels::AppIntent};

pub const ROOT_NODE_ID: NodeId = NodeId(1); pub const HEADER_NODE_ID: NodeId = NodeId(2);
pub const ZEN_NODE_ID: NodeId = NodeId(3); pub const WINDOW_MINIMIZE_NODE_ID: NodeId = NodeId(4);
pub const WINDOW_MAXIMIZE_NODE_ID: NodeId = NodeId(5); pub const WINDOW_CLOSE_NODE_ID: NodeId = NodeId(6);
pub const DRAWING_WORKSPACE_ROOT_NODE_ID: NodeId = NodeId(7);
pub const DRAWING_CANVAS_NODE_ID: NodeId = NodeId(8);
pub const WORKSPACE_CONTAINER_NODE_ID: NodeId = NodeId(9);
pub const CANVAS_VIEW_INFO_NODE_ID: NodeId = NodeId(10); pub const CANVAS_CAMERA_NODE_ID: NodeId = NodeId(11);
pub const DRAWING_TABS_NODE_ID: NodeId = NodeId(12); pub const CANVAS_ACTION_BAR_NODE_ID: NodeId = NodeId(13);
pub const CANVAS_NOTICE_NODE_ID: NodeId = NodeId(14); pub const CANVAS_NOTICE_TEXT_NODE_ID: NodeId = NodeId(15);
pub const CANVAS_STATUS_NODE_ID: NodeId = NodeId(16); pub const COMMAND_BAR_NODE_ID: NodeId = NodeId(17);
pub const COMMAND_SEARCH_NODE_ID: NodeId = NodeId(18); pub const COMMAND_SEARCH_RUN_NODE_ID: NodeId = NodeId(19);
pub const COMMAND_SEARCH_CLOSE_NODE_ID: NodeId = NodeId(20);
pub const COMMAND_RESULTS_NODE_ID: NodeId = NodeId(21);
pub const NAVIGATOR_OVERVIEW_NODE_ID: NodeId = NodeId(22); pub const LAYER_NEW_NODE_ID: NodeId = NodeId(23);
pub const LAYER_DELETE_NODE_ID: NodeId = NodeId(24); pub const TOOL_DRAWER_NODE_ID: NodeId = NodeId(25);
pub const LAYER_BLEND_NODE_ID: NodeId = NodeId(26);

pub const HEADER_MENU_BASE: u64 = 100; pub const DRAWING_TAB_BASE: u64 = 200;
pub const WORKSPACE_SWITCH_BASE: u64 = 300; pub const COMMAND_RESULT_BASE: u64 = 400;
pub const CANVAS_BAR_ITEM_BASE: u64 = 600; pub const PANEL_GROUP_BASE: u64 = 1_000;
pub const GROUP_GRIP_BASE: u64 = 5_000; pub const PANEL_TABLIST_OFFSET: u64 = 10_000;
pub const DIVIDER_BASE: u64 = 15_000; pub const COLUMN_DRAWER_BASE: u64 = 18_000;
pub const COLUMN_ICON_BASE: u64 = 19_000; pub const PANEL_TAB_BASE: u64 = 20_000;
pub const SLIDER_BASE: u64 = 30_000; pub const SLIDER_INPUT_BASE: u64 = 35_000;
pub const LAYERS_LIST_NODE_ID: NodeId = NodeId(40_000); pub const LAYER_ROW_BASE: u64 = 40_100;
pub const LAYER_NAME_BASE: u64 = 42_000; pub const LAYER_SELECTION_BASE: u64 = 44_000;
pub const LAYER_VISIBILITY_BASE: u64 = 46_000;
pub const LAYER_RENAME_RUN_NODE_ID: NodeId = NodeId(49_998);
pub const LAYER_RENAME_NODE_ID: NodeId = NodeId(49_999);
pub const COLOR_WHEEL_NODE_ID: NodeId = NodeId(50_000); pub const HDR_ARC_NODE_ID: NodeId = NodeId(50_001);
pub const CURVE_PLOT_BASE: u64 = 52_000; pub const TOOL_GROUP_BASE: u64 = 55_000;
pub const BRUSHES_LIST_NODE_ID: NodeId = NodeId(60_000); pub const BRUSH_ROW_BASE: u64 = 60_100;
pub const TOOLBAR_TILE_BASE: u64 = 65_000; pub const POPUP_MENU_NODE_ID: NodeId = NodeId(70_000);
pub const POPUP_ITEM_BASE: u64 = 70_100; pub const TOOLTIP_NODE_ID: NodeId = NodeId(79_000);
pub const CLOSE_CONFIRM_DIALOG_NODE_ID: NodeId = NodeId(80_000);
pub const CLOSE_CONFIRM_CANCEL_NODE_ID: NodeId = NodeId(80_001);
pub const CLOSE_CONFIRM_DISCARD_NODE_ID: NodeId = NodeId(80_002);
pub const CLOSE_CONFIRM_SAVE_NODE_ID: NodeId = NodeId(80_003);
pub const WORKSPACE_CLOSE_DIALOG_NODE_ID: NodeId = NodeId(80_100);
pub const WORKSPACE_CLOSE_KEEP_OPEN_NODE_ID: NodeId = NodeId(80_101);
pub const WORKSPACE_CLOSE_DISCARD_NODE_ID: NodeId = NodeId(80_102);
pub const HOST_ALERT_NODE_ID: NodeId = NodeId(80_200);

pub fn slider_node_id(panel: Panel, id: &crate::SliderId) -> NodeId { keyed_node(SLIDER_BASE, (panel, id)) }
pub fn slider_input_node_id(panel: Panel, id: &crate::SliderId) -> NodeId { keyed_node(SLIDER_INPUT_BASE, (panel, id)) }
pub fn toolbar_tile_node_id(panel: Panel, tile_id: u32) -> NodeId { keyed_node(TOOLBAR_TILE_BASE, (panel, tile_id)) }
pub fn panel_tab_node_id(group: u32, panel: Panel) -> NodeId { keyed_node(PANEL_TAB_BASE, (group, panel)) }
pub fn column_icon_node_id(col: u32, group: u32, panel: Panel) -> NodeId { keyed_node(COLUMN_ICON_BASE, (col, group, panel)) }
pub fn layer_row_node_id(mount: MountId, doc: Option<&str>, id: u64) -> NodeId { keyed_node(LAYER_ROW_BASE, (mount, doc, id)) }
pub fn layer_name_node_id(mount: MountId, doc: Option<&str>, id: u64) -> NodeId { keyed_node(LAYER_NAME_BASE, (mount, doc, id)) }
pub fn layer_selection_node_id(mount: MountId, doc: Option<&str>, id: u64) -> NodeId { keyed_node(LAYER_SELECTION_BASE, (mount, doc, id)) }
pub fn layer_visibility_node_id(mount: MountId, doc: Option<&str>, id: u64) -> NodeId { keyed_node(LAYER_VISIBILITY_BASE, (mount, doc, id)) }

pub(crate) fn command_id_slug(command: CommandId) -> String { slugify_camel(&format!("{command:?}")) }
pub(crate) fn panel_slug(panel: Panel) -> String { String::from(panel) }
pub(crate) fn action_update(action: UiAction) -> Update<AppIntent> { Update::intent(AppIntent::Ui(action)) }
pub(crate) fn maybe_action_update(action: Option<UiAction>) -> Update<AppIntent> {
    action.map(action_update).unwrap_or_else(Update::ignored)
}

pub(crate) fn new_tree_builder(state: &HostState) -> (TreeBuilder<ComponentKey>, Node) {
    let (loc, vp_rect) = (state.localizer(), viewport_ak_rect(state.last_viewport));
    let label = layer_ui::bootstrap_view(&loc).drawing_workspace;
    let mut tree = TreeBuilder::new(ROOT_NODE_ID, DRAWING_CANVAS_NODE_ID)
        .with_toolkit("Capy Canvas", env!("CARGO_PKG_VERSION"));
    let group_node = || {
        let mut n = Node::new(Role::Group);
        n.set_label(label.as_ref()); n.set_bounds(vp_rect); n
    };
    tree.push_child(ROOT_NODE_ID, DRAWING_WORKSPACE_ROOT_NODE_ID, group_node());
    tree.push_child(DRAWING_WORKSPACE_ROOT_NODE_ID, WORKSPACE_CONTAINER_NODE_ID, group_node());
    let mut root = Node::new(Role::Window);
    root.set_label(crate::header::window_title(state.snapshot.as_deref(), &loc));
    root.set_bounds(vp_rect);
    (tree, root)
}

pub fn build_tree_update(host: &WorkspaceHost) -> TreeUpdate { host.build_accessibility_tree() }
pub fn apply_accessibility_action(host: &mut WorkspaceHost, req: ActionRequest, now_ns: u64) -> UiEventOutcome {
    host.apply_accessibility_action(req, now_ns)
}

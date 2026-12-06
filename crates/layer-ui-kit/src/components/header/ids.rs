use accesskit::NodeId;
use ctk::a11y::{keyed_node, slugify_camel};
use layer_ui::CommandId;

pub const ROOT_NODE_ID: NodeId = NodeId(1);
pub const HEADER_NODE_ID: NodeId = NodeId(2);
pub const ZEN_NODE_ID: NodeId = NodeId(3);
pub const WINDOW_MINIMIZE_NODE_ID: NodeId = NodeId(4);
pub const WINDOW_MAXIMIZE_NODE_ID: NodeId = NodeId(5);
pub const WINDOW_CLOSE_NODE_ID: NodeId = NodeId(6);
pub const DRAWING_WORKSPACE_ROOT_NODE_ID: NodeId = NodeId(7);
pub const WORKSPACE_CONTAINER_NODE_ID: NodeId = NodeId(9);
pub const DRAWING_TABS_NODE_ID: NodeId = NodeId(12);
pub const CANVAS_ACTION_BAR_NODE_ID: NodeId = NodeId(13);
pub const CANVAS_NOTICE_NODE_ID: NodeId = NodeId(14);
pub const CANVAS_NOTICE_TEXT_NODE_ID: NodeId = NodeId(15);
pub const CANVAS_STATUS_NODE_ID: NodeId = NodeId(16);
pub const COMMAND_BAR_NODE_ID: NodeId = NodeId(17);
pub const COMMAND_SEARCH_NODE_ID: NodeId = NodeId(18);
pub const COMMAND_SEARCH_RUN_NODE_ID: NodeId = NodeId(19);
pub const COMMAND_SEARCH_CLOSE_NODE_ID: NodeId = NodeId(20);
pub const COMMAND_RESULTS_NODE_ID: NodeId = NodeId(21);
pub const HEADER_MENU_BASE: u64 = 100;
pub const DRAWING_TAB_BASE: u64 = 200;
pub const COMMAND_RESULT_BASE: u64 = 400;
pub const CANVAS_BAR_ITEM_BASE: u64 = 600;
pub const TOOLBAR_PROMPT_ACTION_BASE: u64 = 80_400;
pub const CLOSE_CONFIRM_DIALOG_NODE_ID: NodeId = NodeId(80_000);
pub const CLOSE_CONFIRM_CANCEL_NODE_ID: NodeId = NodeId(80_001);
pub const CLOSE_CONFIRM_DISCARD_NODE_ID: NodeId = NodeId(80_002);
pub const CLOSE_CONFIRM_SAVE_NODE_ID: NodeId = NodeId(80_003);
pub const WORKSPACE_CLOSE_DIALOG_NODE_ID: NodeId = NodeId(80_100);
pub const WORKSPACE_CLOSE_KEEP_OPEN_NODE_ID: NodeId = NodeId(80_101);
pub const WORKSPACE_CLOSE_DISCARD_NODE_ID: NodeId = NodeId(80_102);
pub const PAGE_DIALOG_NODE_ID: NodeId = NodeId(80_200);
pub fn page_dialog_node(layer: usize) -> NodeId { NodeId(PAGE_DIALOG_NODE_ID.0 + layer as u64) }
pub const PROGRESS_DIALOG_NODE_ID: NodeId = NodeId(80_300);
pub const PROGRESS_NODE_ID: NodeId = NodeId(80_301);
pub const PROGRESS_CANCEL_NODE_ID: NodeId = NodeId(80_302);
pub const TOOLBAR_PROMPT_DIALOG_NODE_ID: NodeId = NodeId(80_103);
pub const SESSION_RECOVERY_DIALOG_NODE_ID: NodeId = NodeId(80_110);
pub const SESSION_RECOVERY_LATER_NODE_ID: NodeId = NodeId(80_111);
pub const SESSION_RECOVERY_DISCARD_NODE_ID: NodeId = NodeId(80_112);
pub const SESSION_RECOVERY_RETRY_NODE_ID: NodeId = NodeId(80_113);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FloatingPanelId {
    BrushSettings,
    Calibration,
}

impl FloatingPanelId {
    pub const fn node(self) -> NodeId { NodeId(80_500 + self as u64) }
}

pub fn drawing_tab_node_id(id: &str) -> NodeId { keyed_node(DRAWING_TAB_BASE, id) }
pub fn command_id_slug(command: CommandId) -> String { slugify_camel(&format!("{command:?}")) }

#[cfg(test)]
mod floating_panel_tests {
    use super::*;

    #[test]
    fn floating_panels_have_distinct_dialog_nodes_apart_from_other_dialogs() {
        const ALL: [FloatingPanelId; 2] = [FloatingPanelId::BrushSettings, FloatingPanelId::Calibration];
        let fixed = [PAGE_DIALOG_NODE_ID, PROGRESS_DIALOG_NODE_ID, TOOLBAR_PROMPT_DIALOG_NODE_ID, WORKSPACE_CLOSE_DIALOG_NODE_ID];
        for (index, panel) in ALL.into_iter().enumerate() {
            assert!(!fixed.contains(&panel.node()));
            assert!(ALL[index + 1..].iter().all(|other| other.node() != panel.node()));
        }
    }
}

mod canvas;
mod header;
mod panels;
mod popups;
mod toolbars;

use std::collections::HashSet;
use std::fmt;
use std::sync::Arc;

use accesskit::{
    Action, ActionRequest, Node, NodeId, Rect as AkRect, Role, Toggled, TreeId, TreeInfo,
    TreeUpdate,
};
use ctk_scene::Rect;
use layer_ui::{CommandId, Localizer, Panel, UiAction, UiLanguage, UiSnapshot};
use serde::Serialize;

use crate::host::{UiEventOutcome, WorkspaceHost};
use panels::{SliderEntry, collect_sliders};

pub const ROOT_NODE_ID: NodeId = NodeId(1);
pub const HEADER_NODE_ID: NodeId = NodeId(2);
pub const ZEN_NODE_ID: NodeId = NodeId(3);
pub const WINDOW_MINIMIZE_NODE_ID: NodeId = NodeId(4);
pub const WINDOW_MAXIMIZE_NODE_ID: NodeId = NodeId(5);
pub const WINDOW_CLOSE_NODE_ID: NodeId = NodeId(6);
pub const DRAWING_WORKSPACE_ROOT_NODE_ID: NodeId = NodeId(7);
pub const DRAWING_CANVAS_NODE_ID: NodeId = NodeId(8);
pub const WORKSPACE_CONTAINER_NODE_ID: NodeId = NodeId(9);
pub const CANVAS_VIEW_INFO_NODE_ID: NodeId = NodeId(10);
pub const CANVAS_CAMERA_NODE_ID: NodeId = NodeId(11);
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
pub const NAVIGATOR_OVERVIEW_NODE_ID: NodeId = NodeId(22);
pub const LAYER_NEW_NODE_ID: NodeId = NodeId(23);
pub const LAYER_DELETE_NODE_ID: NodeId = NodeId(24);
pub const TOOL_DRAWER_NODE_ID: NodeId = NodeId(25);

pub const HEADER_MENU_BASE: u64 = 100;
pub const DRAWING_TAB_BASE: u64 = 200;
pub const WORKSPACE_SWITCH_BASE: u64 = 300;
pub const COMMAND_RESULT_BASE: u64 = 400;
pub const CANVAS_BAR_ITEM_BASE: u64 = 600;
pub const PANEL_GROUP_BASE: u64 = 1_000;
pub const GROUP_GRIP_BASE: u64 = 5_000;
pub const PANEL_TABLIST_OFFSET: u64 = 10_000;
pub const DIVIDER_BASE: u64 = 15_000;
pub const COLUMN_DRAWER_BASE: u64 = 18_000;
pub const COLUMN_ICON_BASE: u64 = 19_000;
pub const PANEL_TAB_BASE: u64 = 20_000;
pub const SLIDER_BASE: u64 = 30_000;
pub const SLIDER_INPUT_BASE: u64 = 35_000;
pub const LAYERS_LIST_NODE_ID: NodeId = NodeId(40_000);
pub const LAYER_ROW_BASE: u64 = 40_100;
pub const LAYER_NAME_BASE: u64 = 42_000;
pub const LAYER_SELECTION_BASE: u64 = 44_000;
pub const LAYER_VISIBILITY_BASE: u64 = 46_000;
pub const LAYER_RENAME_RUN_NODE_ID: NodeId = NodeId(49_998);
pub const LAYER_RENAME_NODE_ID: NodeId = NodeId(49_999);
pub const COLOR_WHEEL_NODE_ID: NodeId = NodeId(50_000);
pub const HDR_ARC_NODE_ID: NodeId = NodeId(50_001);
pub const CURVE_PLOT_BASE: u64 = 52_000;
pub const TOOL_GROUP_BASE: u64 = 55_000;
pub const BRUSHES_LIST_NODE_ID: NodeId = NodeId(60_000);
pub const BRUSH_ROW_BASE: u64 = 60_100;
pub const TOOLBAR_TILE_BASE: u64 = 65_000;
pub const POPUP_MENU_NODE_ID: NodeId = NodeId(70_000);
pub const POPUP_ITEM_BASE: u64 = 70_100;
pub const TOOLTIP_NODE_ID: NodeId = NodeId(79_000);
pub const CLOSE_CONFIRM_DIALOG_NODE_ID: NodeId = NodeId(80_000);
pub const CLOSE_CONFIRM_CANCEL_NODE_ID: NodeId = NodeId(80_001);
pub const CLOSE_CONFIRM_DISCARD_NODE_ID: NodeId = NodeId(80_002);
pub const CLOSE_CONFIRM_SAVE_NODE_ID: NodeId = NodeId(80_003);
pub const WORKSPACE_CLOSE_DIALOG_NODE_ID: NodeId = NodeId(80_100);
pub const WORKSPACE_CLOSE_KEEP_OPEN_NODE_ID: NodeId = NodeId(80_101);
pub const WORKSPACE_CLOSE_DISCARD_NODE_ID: NodeId = NodeId(80_102);
pub const HOST_ALERT_NODE_ID: NodeId = NodeId(80_200);

#[derive(Debug)]
struct VariantStringError;

impl fmt::Display for VariantStringError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("expected unit enum variant")
    }
}

impl std::error::Error for VariantStringError {}

impl serde::ser::Error for VariantStringError {
    fn custom<T: fmt::Display>(_msg: T) -> Self {
        Self
    }
}

struct VariantStringSerializer;

impl serde::Serializer for VariantStringSerializer {
    type Ok = String;
    type Error = VariantStringError;
    type SerializeSeq = serde::ser::Impossible<String, VariantStringError>;
    type SerializeTuple = serde::ser::Impossible<String, VariantStringError>;
    type SerializeTupleStruct = serde::ser::Impossible<String, VariantStringError>;
    type SerializeTupleVariant = serde::ser::Impossible<String, VariantStringError>;
    type SerializeMap = serde::ser::Impossible<String, VariantStringError>;
    type SerializeStruct = serde::ser::Impossible<String, VariantStringError>;
    type SerializeStructVariant = serde::ser::Impossible<String, VariantStringError>;

    fn serialize_str(self, v: &str) -> Result<Self::Ok, Self::Error> {
        Ok(v.to_owned())
    }

    fn serialize_unit_variant(
        self,
        _name: &'static str,
        _variant_index: u32,
        variant: &'static str,
    ) -> Result<Self::Ok, Self::Error> {
        Ok(variant.to_owned())
    }

    fn serialize_bool(self, _: bool) -> Result<Self::Ok, Self::Error> { Err(VariantStringError) }
    fn serialize_i8(self, _: i8) -> Result<Self::Ok, Self::Error> { Err(VariantStringError) }
    fn serialize_i16(self, _: i16) -> Result<Self::Ok, Self::Error> { Err(VariantStringError) }
    fn serialize_i32(self, _: i32) -> Result<Self::Ok, Self::Error> { Err(VariantStringError) }
    fn serialize_i64(self, _: i64) -> Result<Self::Ok, Self::Error> { Err(VariantStringError) }
    fn serialize_u8(self, _: u8) -> Result<Self::Ok, Self::Error> { Err(VariantStringError) }
    fn serialize_u16(self, _: u16) -> Result<Self::Ok, Self::Error> { Err(VariantStringError) }
    fn serialize_u32(self, _: u32) -> Result<Self::Ok, Self::Error> { Err(VariantStringError) }
    fn serialize_u64(self, _: u64) -> Result<Self::Ok, Self::Error> { Err(VariantStringError) }
    fn serialize_f32(self, _: f32) -> Result<Self::Ok, Self::Error> { Err(VariantStringError) }
    fn serialize_f64(self, _: f64) -> Result<Self::Ok, Self::Error> { Err(VariantStringError) }
    fn serialize_char(self, _: char) -> Result<Self::Ok, Self::Error> { Err(VariantStringError) }
    fn serialize_bytes(self, _: &[u8]) -> Result<Self::Ok, Self::Error> { Err(VariantStringError) }
    fn serialize_none(self) -> Result<Self::Ok, Self::Error> { Err(VariantStringError) }
    fn serialize_some<T: ?Sized + Serialize>(self, _: &T) -> Result<Self::Ok, Self::Error> { Err(VariantStringError) }
    fn serialize_unit(self) -> Result<Self::Ok, Self::Error> { Err(VariantStringError) }
    fn serialize_unit_struct(self, _: &'static str) -> Result<Self::Ok, Self::Error> { Err(VariantStringError) }
    fn serialize_newtype_struct<T: ?Sized + Serialize>(self, _: &'static str, _: &T) -> Result<Self::Ok, Self::Error> { Err(VariantStringError) }
    fn serialize_newtype_variant<T: ?Sized + Serialize>(self, _: &'static str, _: u32, _: &'static str, _: &T) -> Result<Self::Ok, Self::Error> { Err(VariantStringError) }
    fn serialize_seq(self, _: Option<usize>) -> Result<Self::SerializeSeq, Self::Error> { Err(VariantStringError) }
    fn serialize_tuple(self, _: usize) -> Result<Self::SerializeTuple, Self::Error> { Err(VariantStringError) }
    fn serialize_tuple_struct(self, _: &'static str, _: usize) -> Result<Self::SerializeTupleStruct, Self::Error> { Err(VariantStringError) }
    fn serialize_tuple_variant(self, _: &'static str, _: u32, _: &'static str, _: usize) -> Result<Self::SerializeTupleVariant, Self::Error> { Err(VariantStringError) }
    fn serialize_map(self, _: Option<usize>) -> Result<Self::SerializeMap, Self::Error> { Err(VariantStringError) }
    fn serialize_struct(self, _: &'static str, _: usize) -> Result<Self::SerializeStruct, Self::Error> { Err(VariantStringError) }
    fn serialize_struct_variant(self, _: &'static str, _: u32, _: &'static str, _: usize) -> Result<Self::SerializeStructVariant, Self::Error> { Err(VariantStringError) }
}

pub(crate) fn command_id_slug(command: CommandId) -> String {
    command
        .serialize(VariantStringSerializer)
        .unwrap_or_else(|_| format!("{command:?}").to_lowercase())
}

fn panel_slug(panel: Panel) -> String {
    String::from(panel)
}

fn ak_rect(r: Rect) -> AkRect {
    AkRect::new(
        f64::from(r.x),
        f64::from(r.y),
        f64::from(r.max_x()),
        f64::from(r.max_y()),
    )
}

fn rect_from_arr(a: [f32; 4]) -> Rect {
    Rect::new(a[0], a[1], a[2], a[3])
}

fn union_non_empty(acc: Rect, rect: Rect) -> Rect {
    if acc.is_empty() { rect } else { acc.union(rect) }
}

fn toggled(on: bool) -> Toggled {
    if on { Toggled::True } else { Toggled::False }
}

fn set_click_enabled(node: &mut Node, enabled: bool) {
    if enabled {
        node.add_action(Action::Click);
        node.add_action(Action::Focus);
    } else {
        node.set_disabled();
    }
}

fn action_button(label: impl Into<String>, bounds: Rect) -> Node {
    let mut btn = Node::new(Role::Button);
    btn.set_label(label);
    btn.set_bounds(ak_rect(bounds));
    btn.add_action(Action::Click);
    btn.add_action(Action::Focus);
    btn
}

fn labeled_button(
    author_id: impl Into<String>,
    label: impl Into<String>,
    bounds: Rect,
) -> Node {
    let mut btn = action_button(label, bounds);
    btn.set_author_id(author_id);
    btn
}

fn labeled_tab(
    author_id: impl Into<String>,
    label: impl Into<String>,
    bounds: AkRect,
) -> Node {
    let mut tab = Node::new(Role::Tab);
    tab.set_author_id(author_id);
    tab.set_label(label);
    tab.set_bounds(bounds);
    tab.add_action(Action::Click);
    tab.add_action(Action::Focus);
    tab
}

fn text_run_node(text: String, bounds: Rect) -> Node {
    let lengths: Vec<u8> = text.chars().map(|c| c.len_utf8() as u8).collect();
    let mut run = Node::new(Role::TextRun);
    run.set_value(text);
    run.set_character_lengths(lengths);
    run.set_bounds(ak_rect(bounds));
    run
}

fn action_outcome(action: UiAction) -> UiEventOutcome {
    UiEventOutcome {
        actions: vec![action],
        consumed: true,
        needs_rebuild: true,
        a11y_changed: true,
        ..UiEventOutcome::default()
    }
}

fn maybe_action_outcome(action: Option<UiAction>) -> UiEventOutcome {
    action.map(action_outcome).unwrap_or_default()
}

struct TreeBuilder<'a> {
    host: &'a WorkspaceHost,
    vp: [f32; 2],
    vp_rect: AkRect,
    snap: Option<&'a UiSnapshot>,
    loc: Arc<Localizer>,
    nodes: Vec<(NodeId, Node)>,
    seen: HashSet<NodeId>,
    sliders: Vec<SliderEntry>,
    emitted_sliders: HashSet<usize>,
    tile_seq: u64,
    modal_focus: Option<NodeId>,
    popup_focus: Option<NodeId>,
    rename_focus: Option<NodeId>,
    search_focus: Option<NodeId>,
}

impl<'a> TreeBuilder<'a> {
    fn new(host: &'a WorkspaceHost) -> Self {
        let vp = host.last_viewport();
        let vp_rect = AkRect::new(0.0, 0.0, f64::from(vp[0]), f64::from(vp[1]));
        let snap = host.snapshot().map(|s| s.as_ref());
        let loc = snap
            .map(|s| s.settings.localization.clone())
            .unwrap_or_else(|| Localizer::shared(UiLanguage::English));
        let sliders = collect_sliders(host);
        Self {
            host,
            vp,
            vp_rect,
            snap,
            loc,
            nodes: Vec::new(),
            seen: HashSet::new(),
            sliders,
            emitted_sliders: HashSet::new(),
            tile_seq: 0,
            modal_focus: None,
            popup_focus: None,
            rename_focus: None,
            search_focus: None,
        }
    }

    fn push_node(&mut self, id: NodeId, node: Node) -> bool {
        if self.seen.insert(id) {
            self.nodes.push((id, node));
            true
        } else {
            false
        }
    }

    fn push_child(&mut self, id: NodeId, node: Node, children: &mut Vec<NodeId>) -> bool {
        if self.push_node(id, node) {
            children.push(id);
            true
        } else {
            false
        }
    }

    fn finish(mut self, root_children: Vec<NodeId>, title: String) -> TreeUpdate {
        let mut root = Node::new(Role::Window);
        root.set_label(title);
        root.set_bounds(self.vp_rect);
        root.set_children(root_children);
        self.push_node(ROOT_NODE_ID, root);

        let focus = self
            .modal_focus
            .or(self.popup_focus)
            .or(self.rename_focus)
            .or(self.search_focus)
            .or_else(|| {
                self.host
                    .focused_a11y_node()
                    .filter(|id| self.seen.contains(id))
            })
            .unwrap_or(DRAWING_CANVAS_NODE_ID);

        let mut tree = TreeInfo::new(ROOT_NODE_ID);
        tree.toolkit_name = Some("Capy Canvas".to_owned());
        tree.toolkit_version = Some(env!("CARGO_PKG_VERSION").to_owned());

        TreeUpdate {
            nodes: self.nodes,
            tree: Some(tree),
            tree_id: TreeId::ROOT,
            focus,
        }
    }
}

pub fn build_tree_update(host: &WorkspaceHost) -> TreeUpdate {
    let mut ctx = TreeBuilder::new(host);
    let bootstrap = layer_ui::bootstrap_view(&ctx.loc);
    let modal_open =
        host.pending_close_confirm().is_some() || host.workspace_close_recovery_open();

    let mut workspace_root_children = Vec::new();
    canvas::emit_drawing_canvas(
        &mut ctx,
        bootstrap.drawing_canvas.as_ref(),
        modal_open,
        &mut workspace_root_children,
    );

    let mut workspace_children = Vec::new();
    canvas::emit_view_info(&mut ctx, &mut workspace_children);
    panels::emit_workspace_panels(&mut ctx, &mut workspace_children);
    popups::emit_drawers(&mut ctx, &mut workspace_children);
    panels::emit_remaining_sliders(&mut ctx, &mut workspace_children);
    canvas::emit_canvas_bar_and_notice(&mut ctx, &mut workspace_children);

    let mut workspace_container = Node::new(Role::Group);
    workspace_container.set_label(bootstrap.drawing_workspace.as_ref());
    workspace_container.set_bounds(ctx.vp_rect);
    workspace_container.set_children(workspace_children);
    ctx.push_node(WORKSPACE_CONTAINER_NODE_ID, workspace_container);
    workspace_root_children.push(WORKSPACE_CONTAINER_NODE_ID);

    header::emit_header(&mut ctx, &mut workspace_root_children);
    canvas::emit_host_status(&mut ctx, &mut workspace_root_children);
    popups::emit_command_search(&mut ctx, &mut workspace_root_children);

    let mut workspace_root = Node::new(Role::Group);
    workspace_root.set_label(bootstrap.drawing_workspace.as_ref());
    workspace_root.set_bounds(ctx.vp_rect);
    workspace_root.set_children(workspace_root_children);
    ctx.push_node(DRAWING_WORKSPACE_ROOT_NODE_ID, workspace_root);

    let mut root_children = vec![DRAWING_WORKSPACE_ROOT_NODE_ID];
    popups::emit_overlays(&mut ctx, &mut root_children);

    let title = header::window_title(ctx.snap, &ctx.loc);
    ctx.finish(root_children, title)
}

pub fn apply_accessibility_action(
    host: &mut WorkspaceHost,
    req: ActionRequest,
    now_ns: u64,
) -> UiEventOutcome {
    if req.action == Action::Focus {
        host.set_focused_a11y_node(Some(req.target_node));
        return UiEventOutcome {
            consumed: true,
            a11y_changed: true,
            ..UiEventOutcome::default()
        };
    }

    header::apply_action(host, &req, now_ns)
        .or_else(|| canvas::apply_action(host, &req))
        .or_else(|| popups::apply_action(host, &req))
        .or_else(|| toolbars::apply_action(host, &req))
        .or_else(|| panels::apply_action(host, &req))
        .unwrap_or_default()
}

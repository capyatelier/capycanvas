mod canvas;
mod header;
mod panels;
mod popups;
mod toolbars;

use std::fmt;
use std::sync::Arc;

use accesskit::{Action, ActionRequest, Node, NodeId, Rect as AkRect, Role, TreeUpdate};
use ctk::a11y::{Region, TreeBuilder};
use ctk_scene::Rect;
use layer_ui::{CommandId, Localizer, Panel, UiAction, UiLanguage, UiSnapshot};
use serde::Serialize;

use crate::host::{UiEventOutcome, WorkspaceHost};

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

fn rect_from_arr(a: [f32; 4]) -> Rect {
    Rect::new(a[0], a[1], a[2], a[3])
}

fn union_non_empty(acc: Rect, rect: Rect) -> Rect {
    if acc.is_empty() { rect } else { acc.union(rect) }
}

pub(super) fn labeled_tab(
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

pub(super) struct EmitCtx<'a> {
    pub(super) host: &'a WorkspaceHost,
    pub(super) vp: [f32; 2],
    pub(super) vp_rect: AkRect,
    pub(super) snap: Option<&'a UiSnapshot>,
    pub(super) loc: Arc<Localizer>,
}

impl<'a> EmitCtx<'a> {
    fn new(host: &'a WorkspaceHost) -> Self {
        let vp = host.last_viewport();
        let vp_rect = AkRect::new(0.0, 0.0, f64::from(vp[0]), f64::from(vp[1]));
        let snap = host.snapshot().map(|s| s.as_ref());
        let loc = snap
            .map(|s| s.settings.localization.clone())
            .unwrap_or_else(|| Localizer::shared(UiLanguage::English));
        Self {
            host,
            vp,
            vp_rect,
            snap,
            loc,
        }
    }
}

pub(super) struct ActionCtx<'a> {
    pub(super) host: &'a mut WorkspaceHost,
    pub(super) now_ns: u64,
}

fn with_regions<'e, 'a, T>(
    f: impl FnOnce(&mut [&mut dyn Region<EmitCtx<'e>, ActionCtx<'a>, UiEventOutcome>]) -> T,
) -> T {
    let mut canvas = canvas::CanvasRegion;
    let mut header = header::HeaderRegion;
    let mut popups = popups::PopupsRegion;
    let mut panels = panels::PanelsRegion;
    let mut toolbars = toolbars::ToolbarsRegion;
    let mut regions: [&mut dyn Region<EmitCtx<'e>, ActionCtx<'a>, UiEventOutcome>; 5] = [
        &mut canvas,
        &mut header,
        &mut popups,
        &mut panels,
        &mut toolbars,
    ];
    f(&mut regions)
}

pub fn build_tree_update(host: &WorkspaceHost) -> TreeUpdate {
    let ctx = EmitCtx::new(host);
    let bootstrap = layer_ui::bootstrap_view(&ctx.loc);
    let mut tree = TreeBuilder::new(ROOT_NODE_ID, DRAWING_CANVAS_NODE_ID)
        .with_toolkit("Capy Canvas", env!("CARGO_PKG_VERSION"))
        .with_requested_focus(host.focused_a11y_node());

    let mut workspace_root = Node::new(Role::Group);
    workspace_root.set_label(bootstrap.drawing_workspace.as_ref());
    workspace_root.set_bounds(ctx.vp_rect);
    tree.push_child(ROOT_NODE_ID, DRAWING_WORKSPACE_ROOT_NODE_ID, workspace_root);

    let mut workspace_container = Node::new(Role::Group);
    workspace_container.set_label(bootstrap.drawing_workspace.as_ref());
    workspace_container.set_bounds(ctx.vp_rect);
    tree.push_child(
        DRAWING_WORKSPACE_ROOT_NODE_ID,
        WORKSPACE_CONTAINER_NODE_ID,
        workspace_container,
    );

    with_regions(|regions| tree.emit_regions(regions, &ctx));

    let mut root = Node::new(Role::Window);
    root.set_label(header::window_title(ctx.snap, &ctx.loc));
    root.set_bounds(ctx.vp_rect);
    let built = tree.finish(root);
    host.set_a11y_owners(built.owners);
    built.update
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

    let owners = std::mem::take(host.a11y_owners_mut());
    let outcome = with_regions(|regions| {
        let mut ctx = ActionCtx { host, now_ns };
        owners.route_action(regions, &mut ctx, &req)
    })
    .unwrap_or_default();
    *host.a11y_owners_mut() = owners;
    outcome
}

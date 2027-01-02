use super::{CanvasBarTarget, NoticeActionSpec, StatusBanner, canvas_bar_controls, fitted_canvas_bar_caption, measure_canvas_action_bar, paint_canvas_action_bar, paint_status_banner};
use super::ids as a11y;
use super::mounted::{ChromeMount, ChromeControl};
use ctk::paint::ButtonParent;
use accesskit::{NodeId, Role};
use ctk::a11y::{ak_rect, container_node, labeled_button, labeled_node, toggled};
use ctk::{AlertContent, AlertSpacing, DialogAlign, DialogCatalog, DialogFooter, DialogFrame, DialogHeaderBar, DialogHeaderButton, DialogMotion, DialogPage, DialogResponse, ScrollAreaKey, ScrollView,
    DialogScrollArea, DialogSlot, DialogStyle, DialogSurface, Interaction, LocalHit, MountId, PaintCtx, SearchDialog, SearchDialogIds, SearchResult, SearchResultsScroll, StableTransformPool, hash_key};
use crate::components::field::FieldMount;
use crate::components::form::{
    BrushTypeFooter, Form, FormBinding, FormPart, FormStyle, FormTarget, StripScroll,
    paint_brush_type_footer,
};
use crate::components::phone_sheet::{
    EdgeSheetSample, alert_inner_width, mount_edge_sheet_filter_footer_controls, paint_edge_sheet,
    sheet_inner_width, sheet_natural_extent,
};
use ctk::{BoxShadow, TypeStyle};
use ctk_scene::{Edges, GlassMode, TextAlign};
use crate::components::progress::Progress;
use std::hash::Hash;
use layer_ui::{PhoneLayout, PhoneSheetKind, PhoneSheetPolicy, RestoreCause, RestoreChoice};
use ctk_scene::{Radii, Rect, TransformId};
use layer_ui::{ALERT_RESPONSE_GAP, AlertMetrics, Bounds, COMMAND_SEARCH_STYLE, CanvasBarContext, CanvasBarMenuId, CanvasBarView,
    CloseDecision, CommandSearchView, DialogEscape, DialogPresentation, Localizer, MessageId, NoticeActionId, NoticePlacement};
use crate::{CapyButton, CapyClass, CapyDialog, CapyMenuButton, CapyTextInput, CapyTheme, bounds_to_rect, rect_to_bounds};
use crate::metrics::brush_settings_header as bsh;

const NOTICE_ACTION_NODE_BASE: u64 = a11y::CANVAS_BAR_ITEM_BASE + 200;
const RESTART_CANVAS_NODE_ID: NodeId = NodeId(a11y::CANVAS_BAR_ITEM_BASE + 300);
const COPY_ERROR_NODE_ID: NodeId = NodeId(a11y::CANVAS_BAR_ITEM_BASE + 301);
const WORKSPACE_STATUS_NODE_BASE: u64 = a11y::CANVAS_BAR_ITEM_BASE + 310;
const FORM_NODE_BASE: u64 = a11y::CANVAS_BAR_ITEM_BASE + 400;
const COLOR_STRIP_NODE_ID: NodeId = NodeId(a11y::CANVAS_BAR_ITEM_BASE + 320);
const IMPORT_COMPARE_BACK_NODE_ID: NodeId = NodeId(a11y::CANVAS_BAR_ITEM_BASE + 321);
const IMPORT_COMPARE_BAR_NODE_ID: NodeId = NodeId(a11y::CANVAS_BAR_ITEM_BASE + 322);
const GALLERY_IMPORT_CANCEL_NODE_ID: NodeId = NodeId(a11y::CANVAS_BAR_ITEM_BASE + 323);
const GALLERY_IMPORT_PROGRESS_NODE_ID: NodeId = NodeId(a11y::CANVAS_BAR_ITEM_BASE + 324);
const FLOATING_PANEL_MIN_WIDTH: f32 = 200.0;

#[derive(Clone, Debug, PartialEq)]
pub enum OverlayPart<A, I = ()> {
    CanvasBarAction { key: u64, context: CanvasBarContext, action: A, enabled: bool },
    CanvasBarMenu { key: u64, context: CanvasBarContext, id: CanvasBarMenuId, enabled: bool },
    NoticeAction { notice_id: u64, action_id: NoticeActionId, enabled: bool },
    RestartCanvas,
    CopyError,
    WorkspaceStatusAction { action: layer_ui::ManagerAction },
    DialogScrim, DialogCard, EdgeSheetBody,
    CloseConfirmAction { id: u32, decision: CloseDecision },
    WindowAnswer { serial: u64, proceed: bool },
    SessionRecoveryAction { serial: u64, choice: RestoreChoice },
    CommandSearchInput, CommandSearchClose,
    CommandSearchResult(String),
    Form(FormPart<I>),
    DialogBody(ScrollAreaKey),
    ProgressCancel { job: u64 },
    LaunchCover,
    ColorStrip,
    ImportCompareBack,
    GalleryImportCancel,
}
impl<A, I: Hash> OverlayPart<A, I> {
    pub fn gesture_offers(&self, source: ctk::PointerSource) -> Option<ctk::GestureOffers> {
        match self {
            Self::Form(FormPart { target: FormTarget::Grip(_) | FormTarget::CardGrip(_), .. }) => Some(crate::drag_roles::grab_handle(source)),
            Self::Form(FormPart { target: FormTarget::Card(_), .. }) => Some(crate::drag_roles::hold_pickup(source)),
            Self::Form(FormPart { target: FormTarget::Slider, .. }) => crate::drag_roles::slider(source, false),
            Self::Form(FormPart { target: FormTarget::Readout, .. }) => crate::drag_roles::readout(source, false),
            Self::Form(FormPart { target: FormTarget::Surface, .. }) => Some(ctk::GestureOffers::direct_surface()),
            Self::Form(_) => Some(ctk::GestureOffers::TAP_YIELDING_DRAGS),
            Self::CommandSearchClose | Self::CommandSearchResult(_)
            | Self::CanvasBarAction { .. } => crate::drag_roles::button_in_scroll(source),
            _ => None,
        }
    }
    pub fn node(&self) -> Option<NodeId> {
        match self {
            Self::CanvasBarAction { .. } | Self::CanvasBarMenu { .. } => Some(ctk::a11y::keyed_node(a11y::CANVAS_BAR_ITEM_BASE, self.part_key())),
            Self::NoticeAction { .. } => Some(ctk::a11y::keyed_node(NOTICE_ACTION_NODE_BASE, self.part_key())),
            Self::RestartCanvas => Some(RESTART_CANVAS_NODE_ID),
            Self::CopyError => Some(COPY_ERROR_NODE_ID),
            Self::WorkspaceStatusAction { action } => Some(NodeId(WORKSPACE_STATUS_NODE_BASE + match action {
                layer_ui::ManagerAction::RetryStorage => 0,
                layer_ui::ManagerAction::SaveAsNew => 1,
                layer_ui::ManagerAction::IgnoreConflict => 3,
                layer_ui::ManagerAction::RecoverInterrupted => 4,
                _ => 5,
            })),
            Self::CloseConfirmAction { decision, .. } => Some(match decision {
                CloseDecision::Cancel => a11y::CLOSE_CONFIRM_CANCEL_NODE_ID,
                CloseDecision::Discard => a11y::CLOSE_CONFIRM_DISCARD_NODE_ID,
                CloseDecision::Save => a11y::CLOSE_CONFIRM_SAVE_NODE_ID,
            }),
            Self::WindowAnswer { serial, proceed } => Some(a11y::window_answer_node(*serial, *proceed)),
            Self::SessionRecoveryAction { choice, .. } => Some(a11y::session_recovery_node(*choice)),
            Self::CommandSearchResult(_) => Some(ctk::a11y::keyed_node(a11y::COMMAND_RESULT_BASE, self.part_key())),
            Self::CommandSearchClose => Some(a11y::COMMAND_SEARCH_CLOSE_NODE_ID),
            Self::CommandSearchInput => Some(a11y::COMMAND_SEARCH_NODE_ID),
            Self::Form(_) => Some(ctk::a11y::keyed_node(FORM_NODE_BASE, self.part_key())),
            Self::ProgressCancel { .. } => Some(a11y::PROGRESS_CANCEL_NODE_ID),
            Self::ColorStrip => Some(COLOR_STRIP_NODE_ID),
            Self::ImportCompareBack => Some(IMPORT_COMPARE_BACK_NODE_ID),
            Self::GalleryImportCancel => Some(GALLERY_IMPORT_CANCEL_NODE_ID),
            _ => None,
        }
    }
    pub fn part_key(&self) -> u64 {
        match self {
            Self::CanvasBarAction { key, .. } | Self::CanvasBarMenu { key, .. } => hash_key((1u8, *key)),
            Self::DialogScrim => hash_key(2u8),
            Self::CloseConfirmAction { id, decision } => hash_key((3u8, *id, std::mem::discriminant(decision))),
            Self::DialogCard => hash_key(4u8),
            Self::EdgeSheetBody => hash_key(23u8),
            Self::WindowAnswer { serial, proceed } => hash_key((5u8, *serial, *proceed)),
            Self::SessionRecoveryAction { serial, choice } => hash_key((18u8, *serial, std::mem::discriminant(choice))),
            Self::CommandSearchInput => hash_key(7u8),
            Self::CommandSearchClose => hash_key(8u8),
            Self::CommandSearchResult(id) => hash_key((9u8, id.as_str())),
            Self::NoticeAction { notice_id, action_id, .. } => {
                hash_key((11u8, *notice_id, std::mem::discriminant(action_id)))
            }
            Self::RestartCanvas => hash_key(12u8),
            Self::CopyError => hash_key(20u8),
            Self::WorkspaceStatusAction { action } => hash_key(("workspace-status", std::mem::discriminant(action))),
            Self::Form(part) => hash_key((13u8, part)),
            Self::DialogBody(_) => hash_key(14u8),
            Self::ProgressCancel { job } => hash_key((15u8, *job)),
            Self::LaunchCover => hash_key(17u8),
            Self::ColorStrip => hash_key(19u8),
            Self::ImportCompareBack => hash_key(21u8),
            Self::GalleryImportCancel => hash_key(22u8),
        }
    }
}

impl<A, I: Hash> ChromeControl for OverlayPart<A, I> {
    fn key(&self) -> u64 { self.part_key() }
    fn focus_node(&self) -> Option<NodeId> { self.node() }
}

pub struct CanvasOverlayView<'a> {
    pub theme: &'a CapyTheme,
    pub loc: &'a Localizer,
    pub notice: Option<&'a layer_ui::Notice>,
    pub error: Option<ErrorBanner<'a>>,
    pub workspace: Option<&'a layer_ui::ManagerStatus>,
    pub file_drop: Option<&'a str>,
    pub placement: NoticePlacement,
    pub bar: Option<&'a CanvasBarView>,
    pub presentation: Option<layer_ui::CanvasBarPresentation>,
    pub has_more: bool,
    pub open_menu: Option<CanvasBarMenuId>,
    pub notice_transform: TransformId,
    pub strip: Option<ColorStrip<'a>>,
    pub import_compare: Option<&'a layer_ui::ImportCompareBarView>,
    pub gallery_import_progress: Option<&'a layer_ui::gallery::GalleryImportProgressView>,
}

pub struct ColorStrip<'a> {
    pub view: &'a layer_ui::ColorStripView,
    pub colors: [ctk_scene::Color; 2],
    pub tip: &'a str,
    pub area: Rect,
    pub avoid: &'a [[f32; 2]],
    pub corner: layer_ui::ColorStripCorner,
}

impl ColorStrip<'_> {
    fn paint<O: Copy + Eq + Hash, A, I: Hash>(&self, out: &mut PaintCtx<'_, LocalHit, O>, controls: &mut ChromeMount<O, OverlayPart<A, I>>, theme: &CapyTheme) -> (Rect, layer_ui::ColorStripCorner) {
        let f = &theme.metrics.form;
        let style = theme.dialog_style(CapyDialog::Strip, out.tone, Interaction::NONE);
        let [patch_w, patch_h, radius] = f.strip_patch;
        let [pad_y, pad_x] = f.strip_pad;
        let [content_gap, column_gap, line_gap] = f.strip_gap;
        let values = self.view.values.join("  ");
        let dim = style.body_color.with_alpha(style.body_color.0[3] * f.dim_opacity);
        let lines = [(self.view.hex.as_str(), style.heading, style.heading_color, self.view.intensity.as_deref()), (self.view.label, style.body, dim, Some(values.as_str()))];
        let measure = |out: &PaintCtx<'_, LocalHit, O>, text: &str, style: TypeStyle| out.measure_styled_text(ctk_scene::TextMeasureRequest::new(text,
            ctk_scene::TextStyle::from(style).with_tabular_nums(true))).width.ceil();
        let widths = lines.map(|(lead, lead_style, _, trail)| [measure(out, lead, lead_style), trail.map_or(0.0, |text| measure(out, text, style.body))]);
        let text_w = widths.iter().map(|[lead, trail]| lead + trail + if *trail > 0.0 { column_gap } else { 0.0 }).fold(0.0, f32::max);
        let size = [f.strip_width.max(pad_x * 2.0 + patch_w * 2.0 + content_gap + text_w), patch_h.max(style.body.line_height * 2.0 + line_gap) + pad_y * 2.0];
        let area = [self.area.x, self.area.y, self.area.width, self.area.height];
        let placement = layer_ui::ColorStripPlacement::new(area, size, 1.0, self.avoid, self.corner);
        let rect = Rect::new(placement.origin[0], placement.origin[1], size[0], size[1]);
        let owner = controls.owner;
        let state = controls.button(OverlayPart::ColorStrip, true)
            .bind(out, owner, rect, ButtonParent::Node(a11y::DRAWING_WORKSPACE_ROOT_NODE_ID), || labeled_button("edit-color-strip", self.tip, rect));
        let shadow = style.shadows[0];
        out.declare(rect).radius(style.radius).shape(ctk_scene::ShapeKind::Squircle).shadow(ctk::Shadow { color: shadow.color, offset: shadow.offset, blur_radius: shadow.blur }).finish();
        ctk::Button::new(CapyButton::ColorStrip, rect).state(state).paint(out, theme);
        let pair = Rect::new(rect.x + pad_x, rect.y + ((size[1] - patch_h) * 0.5).round(), patch_w * 2.0, patch_h);
        for (index, color) in self.colors.into_iter().enumerate() {
            let corners = if index == 0 { Radii::new(radius, 0.0, 0.0, radius) } else { Radii::new(0.0, radius, radius, 0.0) };
            out.declare(Rect::new(pair.x + patch_w * index as f32, pair.y, patch_w, patch_h)).radii(corners).fill(color).finish();
        }
        out.declare(pair).radius(radius).border(ctk::Border::new(theme.palette.border, theme.metrics.border.thin)).finish();
        let text_x = pair.max_x() + content_gap;
        let right = rect.max_x() - pad_x;
        let top = rect.y + ((size[1] - style.body.line_height * 2.0 - line_gap) * 0.5).round();
        for (row, ((lead, lead_style, lead_color, trail), [lead_w, trail_w])) in lines.into_iter().zip(widths).enumerate() {
            let y = top + row as f32 * (style.body.line_height + line_gap);
            out.declare(Rect::new(text_x, y, lead_w, style.body.line_height)).text(lead, lead_style, lead_color, TextAlign::Start)
                .text_tabular_nums(true).max_lines(Some(1)).finish();
            if let Some(text) = trail {
                out.declare(Rect::new(right - trail_w, y, trail_w, style.body.line_height)).text(text, style.body, style.body_color, TextAlign::End)
                    .text_tabular_nums(true).max_lines(Some(1)).finish();
            }
        }
        (rect, placement.corner)
    }
}

#[derive(Clone, Copy)]
pub struct ErrorBanner<'a> {
    pub message: &'a str,
    pub copied: bool,
}

fn paint_error_banner<O: Copy + Eq + std::hash::Hash, A, I: Hash>(
    out: &mut PaintCtx<'_, LocalHit, O>,
    controls: &mut ChromeMount<O, OverlayPart<A, I>>,
    theme: &CapyTheme,
    loc: &Localizer,
    error: ErrorBanner<'_>,
    placement: NoticePlacement,
) -> Rect {
    let owner = controls.owner;
    let restart_label = layer_ui::bootstrap_view(loc).restart_canvas;
    let copy_label = loc.text(if error.copied { MessageId::NATIVE_COLOR_COPIED } else { MessageId::COMMAND_COPY });
    let actions = [NoticeActionSpec { label: copy_label.as_ref(), accent: false, enabled: true }, NoticeActionSpec { label: restart_label.as_ref(), accent: true, enabled: true }];
    let painted = paint_status_banner(out, theme, StatusBanner { message: error.message, actions: &actions, error: true }, placement, |out, idx, rect| {
        let (part, node, label) = if idx == 0 { (OverlayPart::CopyError, "copy-error", copy_label.as_ref()) } else { (OverlayPart::RestartCanvas, "restart-canvas", restart_label.as_ref()) };
        controls.button(part, true)
            .bind(out, owner, rect, ButtonParent::Node(a11y::DRAWING_WORKSPACE_ROOT_NODE_ID),
                || labeled_button(node, label, rect))
    });
    out.a11y_owned(
        Some(a11y::DRAWING_WORKSPACE_ROOT_NODE_ID),
        a11y::CANVAS_STATUS_NODE_ID,
        owner,
        || ctk::a11y::label_node("canvas-status", error.message, painted),
    );
    painted
}

pub struct NoticeToast<'a> {
    pub notice: &'a layer_ui::Notice,
    pub placement: NoticePlacement,
    pub transform: TransformId,
}

fn paint_notice_toast<O: Copy + Eq + std::hash::Hash, A, I: Hash>(
    out: &mut PaintCtx<'_, LocalHit, O>,
    controls: &mut ChromeMount<O, OverlayPart<A, I>>,
    theme: &CapyTheme,
    toast: NoticeToast<'_>,
    parent: NodeId,
) -> Rect {
    let owner = controls.owner;
    let notice = toast.notice;
    let mut children = Vec::new();
    if out.declares_a11y() { children.push(a11y::CANVAS_NOTICE_TEXT_NODE_ID); }
    let specs: Vec<_> = notice.actions.iter().map(|action| NoticeActionSpec { label: &action.label, accent: action.accent, enabled: action.enabled }).collect();
    let motion = theme.metrics.motion.toast([0.0, 1.0]);
    let nr = out.surface(("notice", notice.id), motion, toast.transform, [0.0, 0.0], |out| {
        paint_status_banner(out, theme, StatusBanner { message: &notice.text, actions: &specs, error: false }, toast.placement, |out, idx, btn_rect| {
            let act = &notice.actions[idx];
            let part = OverlayPart::NoticeAction { notice_id: notice.id, action_id: act.id, enabled: act.enabled };
            controls.button(part, act.enabled)
                .bind(out, owner, btn_rect, ButtonParent::Children(&mut children), || {
                    let mut node = labeled_node(Role::Button, format!("canvas-notice-action-{idx}"), act.label.as_str(), Some(btn_rect));
                    if let Some(reason) = &act.reason { node.set_description(reason.as_str()); }
                    node
                })
        })
    });
    out.a11y_owned(None, a11y::CANVAS_NOTICE_TEXT_NODE_ID, owner, || {
        ctk::a11y::label_node("canvas-notice-text", notice.text.as_str(), nr)
    });
    out.a11y_owned(Some(parent), a11y::CANVAS_NOTICE_NODE_ID, owner, || {
        let mut node = container_node(Role::Status, "canvas-notice", notice.name.as_str(), ak_rect(nr), children);
        node.set_description(notice.text.as_str());
        node
    });
    nr
}

fn paint_workspace_status<O: Copy + Eq + std::hash::Hash, A, I: Hash>(
    out: &mut PaintCtx<'_, LocalHit, O>,
    controls: &mut ChromeMount<O, OverlayPart<A, I>>,
    theme: &CapyTheme,
    status: &layer_ui::ManagerStatus,
    placement: NoticePlacement,
) -> Rect {
    let owner = controls.owner;
    let specs: Vec<_> = status.actions.iter()
        .map(|action| NoticeActionSpec { label: action.label.as_str(), accent: action.primary, enabled: action.enabled })
        .collect();
    let rect = paint_status_banner(out, theme, StatusBanner { message: &status.text, actions: &specs, error: status.error }, placement, |out, idx, rect| {
        let action = &status.actions[idx];
        controls.button(OverlayPart::WorkspaceStatusAction { action: action.action.clone() }, action.enabled)
            .bind(out, owner, rect, ButtonParent::Node(a11y::DRAWING_WORKSPACE_ROOT_NODE_ID), || labeled_button("workspace-status-action", &action.label, rect))
    });
    out.a11y_owned(Some(a11y::DRAWING_WORKSPACE_ROOT_NODE_ID), NodeId(WORKSPACE_STATUS_NODE_BASE + 2), owner,
        || ctk::a11y::label_node("workspace-status", &status.text, rect));
    rect
}

pub fn mount_canvas_overlay<O: Copy + Eq + std::hash::Hash, A, I: Hash>(
    out: &mut PaintCtx<'_, LocalHit, O>, owner: O, mount: MountId, view: CanvasOverlayView<'_>, bind: impl Fn(CanvasBarContext, CanvasBarTarget<'_>, bool) -> OverlayPart<A, I>,
) -> (ctk::PartTable<OverlayPart<A, I>>, Option<layer_ui::ColorStripCorner>, Option<Rect>) {
    let (loc, theme) = (view.loc, view.theme);
    let mut controls = ChromeMount::new(owner, mount);
    let mut bounds = Rect::ZERO;
    let (bar_rect, bar_more) = view.bar
        .and_then(|bar| paint_canvas_bar(out, &mut controls, bar, &view, bind))
        .map_or((None, None), |(r, more)| (Some(r), more));
    if let Some(r) = bar_rect {
        bounds = bounds.union(r);
        out.record_damage(r);
    }

    let base_notice = view.placement.above(bar_rect.map(rect_to_bounds));
    let notice_rect = view.notice.map(|notice| {
        let nr = paint_notice_toast(
            out,
            &mut controls,
            theme,
            NoticeToast { notice, placement: base_notice, transform: view.notice_transform },
            a11y::WORKSPACE_CONTAINER_NODE_ID,
        );
        bounds = bounds.union(nr);
        nr
    });

    let mut stacked = notice_rect;
    if let Some(err) = view.error {
        let err_rect = paint_error_banner(out, &mut controls, theme, loc, err, base_notice.above_notice(stacked.map(rect_to_bounds)));
        bounds = bounds.union(err_rect);
        stacked = Some(err_rect);
    }

    if let Some(status) = view.workspace {
        let placement = base_notice.above_notice(stacked.map(rect_to_bounds));
        let rect = paint_workspace_status(out, &mut controls, theme, status, placement);
        bounds = bounds.union(rect);
        stacked = Some(rect);
    }

    let corner = view.strip.as_ref().map(|strip| {
        let (rect, corner) = strip.paint(out, &mut controls, theme);
        out.record_damage(rect);
        bounds = bounds.union(rect);
        corner
    });

    if let Some(compare) = view.import_compare {
        let placement = base_notice.above_notice(stacked.map(rect_to_bounds));
        let actions = [NoticeActionSpec { label: &compare.back_label, accent: true, enabled: true }];
        let rect = paint_status_banner(out, theme, StatusBanner { message: &compare.label, actions: &actions, error: false }, placement, |out, _, btn_rect| {
            controls.button(OverlayPart::ImportCompareBack, true)
                .bind(out, owner, btn_rect, ButtonParent::Node(a11y::DRAWING_WORKSPACE_ROOT_NODE_ID),
                    || labeled_button("import-compare-back", compare.back_label.as_ref(), btn_rect))
        });
        out.a11y_owned(
            Some(a11y::DRAWING_WORKSPACE_ROOT_NODE_ID),
            IMPORT_COMPARE_BAR_NODE_ID,
            owner,
            || ctk::a11y::label_node("import-compare-bar", compare.label.as_ref(), rect),
        );
        bounds = bounds.union(rect);
        out.record_damage(rect);
        stacked = Some(rect);
    }

    if let Some(progress) = view.gallery_import_progress {
        let placement = base_notice.above_notice(stacked.map(rect_to_bounds));
        let actions = [NoticeActionSpec { label: &progress.cancel_label, accent: false, enabled: true }];
        let mut children = Vec::new();
        let rect = paint_status_banner(
            out,
            theme,
            StatusBanner { message: &progress.label, actions: &actions, error: false },
            placement,
            |out, _, btn_rect| {
                controls
                    .button(OverlayPart::GalleryImportCancel, true)
                    .bind(out, owner, btn_rect, ButtonParent::Children(&mut children), || {
                        labeled_button("canvas-gallery-import-cancel", progress.cancel_label.as_ref(), btn_rect)
                    })
            },
        );
        out.a11y_owned(
            Some(a11y::DRAWING_WORKSPACE_ROOT_NODE_ID),
            GALLERY_IMPORT_PROGRESS_NODE_ID,
            owner,
            || {
                let mut node = container_node(
                    Role::Status,
                    "canvas-gallery-import-progress",
                    progress.label.as_str(),
                    ak_rect(rect),
                    children,
                );
                node.set_description(progress.label.as_str());
                node
            },
        );
        bounds = bounds.union(rect);
        out.record_damage(rect);
        stacked = Some(rect);
    }

    if let Some(hint) = view.file_drop {
        let placement = base_notice.above_notice(stacked.map(rect_to_bounds));
        let rect = paint_status_banner(out, theme, StatusBanner { message: hint, actions: &[], error: false }, placement, |_, _, _| Interaction::default());
        out.a11y_owned(Some(a11y::DRAWING_WORKSPACE_ROOT_NODE_ID), NodeId(ctk::hash_key("file-drop-hint")), owner,
            || ctk::a11y::label_node("file-drop-hint", hint, rect));
        bounds = bounds.union(rect);
    }

    out.set_base_rect(bounds, false);
    (controls.parts, corner, bar_more)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecoveryOffer {
    Drawing(RestoreCause),
    SetAside,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecoveryPrompt { pub serial: u64, pub offer: RecoveryOffer }

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WindowAsk { Save { heading: String, several: bool }, Workspace }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowQuestion { pub serial: u64, pub asks: WindowAsk }

#[derive(Clone, Debug, PartialEq)]
pub enum AlertPrompt {
    CloseConfirm { id: u32, heading: String, kept: bool },
    Window(std::sync::Arc<WindowQuestion>),
    SessionRecovery(std::sync::Arc<RecoveryPrompt>),
}

impl AlertPrompt {
    pub fn top(pending: Option<(u32, String, bool)>, window: Option<std::sync::Arc<WindowQuestion>>, session: Option<std::sync::Arc<RecoveryPrompt>>) -> Option<Self> {
        window.map(Self::Window).or_else(|| pending.map(|(id, heading, kept)| Self::CloseConfirm { id, heading, kept })).or_else(|| session.map(Self::SessionRecovery))
    }

    pub fn responses<A, I>(&self) -> Vec<OverlayPart<A, I>> {
        match self {
            Self::CloseConfirm { id, .. } => [CloseDecision::Cancel, CloseDecision::Discard, CloseDecision::Save]
                .map(|decision| OverlayPart::CloseConfirmAction { id: *id, decision }).into(),
            Self::Window(question) => [false, true].map(|proceed| OverlayPart::WindowAnswer { serial: question.serial, proceed }).into(),
            Self::SessionRecovery(prompt) => match &prompt.offer {
                RecoveryOffer::Drawing(cause) if cause.copy().is_some() => vec![RestoreChoice::Later, RestoreChoice::Discard, RestoreChoice::Retry, RestoreChoice::Copy],
                RecoveryOffer::Drawing(_) => vec![RestoreChoice::Later, RestoreChoice::Discard, RestoreChoice::Retry],
                RecoveryOffer::SetAside => vec![RestoreChoice::Later, RestoreChoice::Discard],
            }.into_iter().map(|choice| OverlayPart::SessionRecoveryAction { serial: prompt.serial, choice }).collect(),
        }
    }

    fn default_response(&self) -> usize {
        match self {
            Self::CloseConfirm { .. } => 2,
            Self::Window(question) => usize::from(question.asks != WindowAsk::Workspace),
            Self::SessionRecovery(prompt) => match &prompt.offer { RecoveryOffer::Drawing(cause) => if cause.copy().is_some() { 3 } else { 2 }, RecoveryOffer::SetAside => 0 },
        }
    }

    pub fn escape<A, I>(&self, escape: DialogEscape) -> Option<OverlayPart<A, I>> {
        (escape == DialogEscape::Cancel).then(|| self.responses().swap_remove(0))
    }

    pub fn activate<A, I: Hash>(&self, focused: Option<NodeId>) -> OverlayPart<A, I> {
        let mut responses = self.responses();
        let index = responses.iter().position(|part| focused.is_some() && part.node() == focused)
            .unwrap_or(self.default_response());
        responses.swap_remove(index)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageButtonKind { Text, Back, Close, Search { active: bool } }

pub struct PageButton<'a, I> {
    pub item: FormPart<I>,
    pub label: &'a str,
    pub icon: Option<&'static str>,
    pub kind: PageButtonKind,
    pub class: CapyButton,
    pub enabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneKind { Sidebar, TopBar }

pub struct PageSidebar<'a, I> {
    pub kind: PaneKind,
    pub title: &'a str,
    pub start: Option<PageButton<'a, I>>,
    pub bar: Option<Form<'a, I>>,
    pub form: Form<'a, I>,
}

pub struct PageFooter<'a, I> {
    pub lead: Form<'a, I>,
    pub buttons: Vec<PageButton<'a, I>>,
}

impl<I> Default for PageFooter<'_, I> {
    fn default() -> Self { Self { lead: Form { blocks: Vec::new() }, buttons: Vec::new() } }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PageHeight { #[default] Natural, Content }

pub struct PageDialog<'a, I, K> {
    pub class: CapyDialog,
    pub name: &'a str,
    pub title: &'a str,
    pub subtitle: Option<&'a str>,
    pub intent: layer_ui::DialogIntent,
    pub natural: [f32; 2],
    pub height: PageHeight,
    pub presentation: DialogPresentation,
    pub start: Option<PageButton<'a, I>>,
    pub end: Option<PageButton<'a, I>>,
    pub footer: PageFooter<'a, I>,
    pub side: Option<PageSidebar<'a, I>>,
    pub form: Form<'a, I>,
    pub style: FormStyle,
    pub scroll: &'a ScrollView,
    pub pool: &'a StableTransformPool<K>,
    pub scroll_key: K,
    pub slider_key: fn(u64) -> K,
    pub scrollbars: &'a ctk::ScrollbarReveal,
    pub page: DialogPage,
    pub stack: Option<(ctk::StackTransition, ctk::PageSwipe)>,
}

pub const FLOATING_TOGGLE_BAR_HEIGHT: f32 = 32.0;

fn floating_toggle_bar_height(theme: &CapyTheme) -> f32 {
    if theme.metrics.drawer.tile_scale.is_some() {
        FLOATING_TOGGLE_BAR_HEIGHT.max(44.0)
    } else {
        FLOATING_TOGGLE_BAR_HEIGHT
    }
}

pub struct FloatingToggleBar<'a, I> {
    pub toggle: FormPart<I>,
    pub label: &'a str,
    pub active: bool,
    pub status: Option<&'a str>,
}

pub type StripOffset<'a> = dyn Fn(f32, f32, f32, Option<(f32, f32)>) -> f32 + 'a;

#[derive(Clone, Copy)]
pub enum TitleButton<I> { Rename(FormPart<I>), Menu(FormPart<I>) }

pub struct FloatingPanel<'a, I, K> {
    pub id: a11y::FloatingPanelId,
    pub bounds: Rect,
    pub narrow: bool,
    pub modal: bool,
    pub start: Option<PageButton<'a, I>>,
    pub eyebrow: &'a str,
    pub title: &'a str,
    pub title_tooltip: &'a str,
    pub title_part: Option<FormPart<I>>,
    pub name: Option<(FormPart<I>, &'a ctk::TextField)>,
    pub name_error: Option<&'a str>,
    pub title_button: Option<TitleButton<I>>,
    pub search: Option<(FormPart<I>, &'a ctk::TextField, &'a str)>,
    pub search_clear: Option<PageButton<'a, I>>,
    pub grip: FormPart<I>,
    pub tools: Vec<PageButton<'a, I>>,
    pub tool_rule_before: Option<usize>,
    pub side: Option<PanelRail<'a, I>>,
    pub form_head: Option<Form<'a, I>>,
    pub form: Form<'a, I>,
    pub form_style: FormStyle,
    pub scroll: &'a ScrollView,
    pub rail_scroll: Option<(&'a ScrollView, K)>,
    pub strip: Option<(&'a ScrollView, K, &'a StripOffset<'a>)>,
    pub pool: &'a StableTransformPool<K>,
    pub scroll_key: K,
    pub slider_key: fn(u64) -> K,
    pub scrollbars: &'a ctk::ScrollbarReveal,
    pub pad: Option<FloatingPad<'a>>,
    pub toggle_bar: Option<FloatingToggleBar<'a, I>>,
    pub motion: DialogMotion,
    pub page: DialogPage,
    pub stack: Option<DialogPage>,
    pub footer: PanelFooter<'a, I>,
    pub end_inset: f32,
}

pub struct FloatingBodyMount<'a, O, A, I> {
    controls: &'a mut ChromeMount<O, OverlayPart<A, I>>,
    dialog: NodeId,
    toggle_folded: bool,
}

impl<O: Copy, A, I: Hash> FloatingBodyMount<'_, O, A, I> {
    pub fn owner(&self) -> O { self.controls.owner }
    pub fn dialog(&self) -> NodeId { self.dialog }
    pub fn hit(&mut self, part: OverlayPart<A, I>) -> LocalHit { self.controls.hit(part) }
    pub fn tipped_hit(&mut self, part: OverlayPart<A, I>, tip: &str) -> LocalHit { self.controls.tipped_hit(part, tip) }
    pub fn form_hit(&mut self, part: FormPart<I>, tip: &str) -> (LocalHit, NodeId) {
        let overlay = OverlayPart::Form(part);
        let node = overlay.node().expect("form parts have nodes");
        (self.controls.tipped_hit(overlay, tip), node)
    }
    pub fn form_hit_no_tip(&mut self, part: FormPart<I>) -> (LocalHit, NodeId) {
        let overlay = OverlayPart::Form(part);
        let node = overlay.node().expect("form parts have nodes");
        (self.controls.hit(overlay), node)
    }
    pub fn declare_form_tip(&mut self, part: FormPart<I>, tip: &str) {
        self.controls.parts.declare_tip(&OverlayPart::<A, I>::Form(part).key(), tip);
    }
}

pub struct PanelFooter<'a, I> {
    pub buttons: Vec<PageButton<'a, I>>,
    pub lead: usize,
}

pub struct FloatingPad<'a> {
    pub texture: Option<u64>,
    pub in_color: bool,
    pub ground: bool,
    pub erase_cutout: bool,
    pub hint: &'a str,
}

pub fn brush_header_height_for(m: &crate::CapyMetrics) -> f32 {
    if m.drawer.tile_scale.is_some() {
        return m.drawer.header_height;
    }
    let [top, _, bottom, _] = m.form.panel_header_pad;
    (top + (m.display.eyebrow.line_height + m.display.brush_name.line_height).max(m.control_height) + bottom).max(55.0)
}

impl<I, K> FloatingPanel<'_, I, K> {
    fn drawer_header(theme: &CapyTheme) -> bool {
        theme.metrics.drawer.tile_scale.is_some()
    }

    fn header_height(&self, theme: &CapyTheme) -> f32 {
        let m = &theme.metrics;
        if self.is_full_bleed() || Self::drawer_header(theme) {
            return Self::brush_header_height(theme);
        }
        (m.display.eyebrow.line_height + m.display.brush_name.line_height).max(m.control_height) + m.spacing.sm
    }

    pub fn brush_header_height(theme: &CapyTheme) -> f32 {
        brush_header_height_for(&theme.metrics)
    }

    fn frame(&self, theme: &CapyTheme, bounds: Rect) -> DialogFrame {
        let m = &theme.metrics;
        let inset = if Self::drawer_header(theme) {
            m.drawer.padding
        } else if self.narrow {
            m.spacing.lg
        } else {
            m.spacing.lg.max(layer_ui::DrawerScale::dialog().padding())
        };
        let (inset, gap) = if self.is_full_bleed() { (0.0, 0.0) } else { (inset, m.spacing.md) };
        DialogFrame { area: bounds, width: bounds.width, align: DialogAlign::Fill, inset, gap }
    }

    const TOGGLE_FOLD_BODY_MIN: f32 = 120.0;

    pub fn pad_strip_height(theme: &CapyTheme) -> f32 {
        theme.metrics.drawer.tile_scale.map_or(layer_ui::BRUSH_SETTINGS_STRIP_HEIGHT, layer_ui::DrawerScale::brush_preview_height)
    }

    pub fn pad_fits_in(theme: &CapyTheme, bounds: Rect) -> bool {
        let body_height = (bounds.height - Self::brush_header_height(theme)).max(0.0);
        body_height >= Self::pad_strip_height(theme) + 10.0 + Self::TOGGLE_FOLD_BODY_MIN
    }

    pub fn pad_rect(theme: &CapyTheme, bounds: Rect) -> Rect {
        if !Self::pad_fits_in(theme, bounds) {
            return Rect::ZERO;
        }
        let top = Self::brush_header_height(theme);
        let inset_x = if theme.metrics.drawer.tile_scale.is_some() { theme.metrics.drawer.padding } else { 12.0 };
        Rect::new(bounds.x + inset_x, bounds.y + top, (bounds.width - inset_x * 2.0).max(0.0), Self::pad_strip_height(theme))
    }

    pub fn pad_text_rects(theme: &CapyTheme, area: Rect, hint: &str, toggle: Option<&str>) -> [Rect; 2] {
        let width = |text: &str| ctk::with_shared_measurer(|m| m.measure(ctk_scene::TextMeasureRequest::new(text, theme.metrics.typography.caption.into())).width.ceil());
        [
            if hint.is_empty() { Rect::ZERO } else { pad_hint_rect(theme, area, width(hint)) },
            toggle.map_or(Rect::ZERO, |text| pad_toggle_rect(theme, area, width(text))),
        ]
    }

    pub fn collapsed_extent(theme: &CapyTheme, width: f32) -> [f32; 2] {
        [width.max(FLOATING_PANEL_MIN_WIDTH), Self::brush_header_height(theme)]
    }

    fn is_full_bleed(&self) -> bool {
        self.form_style == FormStyle::BrushColumn && (self.side.is_some() || self.stack.is_some())
    }

    fn slots(&self, theme: &CapyTheme) -> [f32; 2] {
        let m = &theme.metrics;
        let footer = match (self.footer.buttons.is_empty(), Self::drawer_header(theme)) {
            (true, _) => 0.0,
            (false, true) => m.form.field_height,
            (false, false) => m.control_height,
        };
        if self.is_full_bleed() {
            return [Self::brush_header_height(theme), footer];
        }
        let pad = self.pad.as_ref().map_or(0.0, |_| m.spacing.sm + Self::pad_strip_height(theme));
        let header = if Self::drawer_header(theme) { self.header_height(theme) - m.drawer.padding - m.spacing.md } else { self.header_height(theme) };
        [header + pad, footer]
    }

    pub fn natural_width(&self, ctx: &PaintCtx<'_, LocalHit, impl Sized>, theme: &CapyTheme) -> f32 where I: Copy + Eq + Hash {
        let form = self.form.natural_width(ctx, theme, self.form_style).max(self.form.inline_width(ctx, theme, self.form_style));
        (form + 2.0 * self.frame(theme, self.bounds).inset).ceil()
    }

    pub fn natural_height(&self, ctx: &PaintCtx<'_, LocalHit, impl Sized>, theme: &CapyTheme) -> f32 where I: Copy + Eq + Hash {
        let [header, footer] = self.slots(theme);
        let full_bleed = self.is_full_bleed();
        let pad_extra = if full_bleed {
            self.pad.as_ref().map_or_else(
                || self.toggle_bar.as_ref().map_or(0.0, |_| floating_toggle_bar_height(theme) + 1.0),
                |_| Self::pad_strip_height(theme) + 10.0,
            )
        } else {
            0.0
        };
        let mut frame = self.frame(theme, Rect::new(0.0, 0.0, self.bounds.width, f32::MAX));
        frame.align = DialogAlign::Top;
        let width = frame.layout([header, 0.0, footer]).body.width;
        frame.layout([header, pad_extra + self.form.height(ctx, theme, width, self.form_style), footer]).card.height
    }
}

pub struct PanelRail<'a, I> {
    pub width: f32,
    pub form: Form<'a, I>,
    pub footer: Option<BrushTypeFooter<'a, I>>,
}

const PINNED_HEAD_ROOM: f32 = 120.0;

struct PaneForms<'p, 'a, I, K> {
    side: Option<&'p Form<'a, I>>,
    rail: Option<f32>,
    rail_footer: Option<&'p BrushTypeFooter<'a, I>>,
    form_head: Option<&'p Form<'a, I>>,
    form: &'p Form<'a, I>,
    scroll: &'p ScrollView,
    pool: &'p StableTransformPool<K>,
    scroll_key: &'p K,
    slider_key: fn(u64) -> K,
    scrollbars: &'p ctk::ScrollbarReveal,
    parent: NodeId,
    stacked: bool,
    style: FormStyle,
    form_style: FormStyle,
    page: Option<DialogPage>,
    rows: Option<ctk::ListMotion>,
    rail_scroll: Option<(&'p ScrollView, &'p K)>,
    strip: Option<(&'p ScrollView, &'p K, &'p StripOffset<'p>)>,
    toggle_bar: Option<&'p FloatingToggleBar<'a, I>>,
    end_inset: f32,
}

impl<'p, 'a, I, K> PaneForms<'p, 'a, I, K> {
    fn of_page(page: &'p PageDialog<'a, I, K>, dialog: NodeId) -> Self {
        Self { side: page.side.as_ref().map(|side| &side.form), rail: None, rail_footer: None, form_head: None, form: &page.form, scroll: page.scroll, pool: page.pool, scroll_key: &page.scroll_key,
            slider_key: page.slider_key, scrollbars: page.scrollbars, parent: dialog, stacked: false, style: page.style, form_style: page.style, page: Some(page.page), rows: None, rail_scroll: None, strip: None, toggle_bar: None, end_inset: 0.0 }
    }
}

pub struct ProgressDialog<'a> {
    pub progress: Progress,
    pub cancel: Option<(&'a str, u64)>,
}

impl<'a> ProgressDialog<'a> {
    pub fn for_job(job: &layer_ui::snapshot::RequestProgress, cancel: &'a str, now_ns: u64) -> Self {
        let amount = crate::components::progress::ProgressAmount::pulse_at(now_ns);
        Self { progress: Progress { title: job.title.clone(), amount }, cancel: job.cancellable.then_some((cancel, job.job)) }
    }
}

pub struct CommandSearchPaint<'a, K> {
    pub view: &'a CommandSearchView,
    pub state: &'a ctk::SearchDialogState,
    pub pool: &'a StableTransformPool<K>,
    pub scroll_key: K,
    pub scrollbars: &'a ctk::ScrollbarReveal,
}

pub struct DialogView<'a, I = (), K = ()> {
    pub area: Bounds,
    pub viewport: [f32; 2],
    pub presentation: DialogPresentation,
    pub notice: Option<NoticeToast<'a>>,
    pub error: Option<(ErrorBanner<'a>, NoticePlacement)>,
    pub workspace: Option<(&'a layer_ui::ManagerStatus, NoticePlacement)>,
    pub search: Option<CommandSearchPaint<'a, K>>,
    pub alert: Option<AlertPrompt>,
    pub pages: Vec<PageDialog<'a, I, K>>,
    pub progress: Option<ProgressDialog<'a>>,
    pub transforms: &'a dyn Fn(NodeId) -> TransformId,
}

impl<I, K> DialogView<'_, I, K> {
    fn motion(&self, dialog: NodeId, presentation: DialogPresentation) -> DialogMotion {
        let present = match presentation {
            DialogPresentation::Floating(_) => ctk::Presented::Floating,
            DialogPresentation::Page(_) => ctk::Presented::Page,
            DialogPresentation::CanvasPanel(_) => ctk::Presented::BottomSheet,
        };
        DialogMotion { transform: (self.transforms)(dialog), present, pull: None }
    }
}

pub fn mount_dialogs<O: Copy + Eq + std::hash::Hash, A, I: Copy + Eq + Hash, K: Clone + Eq + Hash>(
    out: &mut PaintCtx<'_, LocalHit, O>, owner: O, mount: MountId, loc: &Localizer, theme: &CapyTheme, view: DialogView<'_, I, K>, missing_images: &mut Vec<u64>,
) -> ctk::PartTable<OverlayPart<A, I>> {
    let mut controls = ChromeMount::new(owner, mount);
    let mut view = view;
    let notice_rect = view.notice.take().map(|toast| {
        paint_notice_toast(out, &mut controls, theme, toast, a11y::DRAWING_WORKSPACE_ROOT_NODE_ID)
    });
    let error_rect = view.error.map(|(error, placement)| {
        paint_error_banner(out, &mut controls, theme, loc, error, placement.above_notice(notice_rect.map(rect_to_bounds)))
    });
    let workspace_rect = view.workspace.take().map(|(status, placement)| {
        let placement = placement.above_notice(error_rect.or(notice_rect).map(rect_to_bounds));
        paint_workspace_status(out, &mut controls, theme, status, placement)
    });
    let bodies: Vec<_> = view.pages.iter_mut().map(|page| if alert_frame(page).is_some() { page.form.lead_note() } else { "" }).collect();
    for (layer, (page, body)) in view.pages.iter().zip(bodies).enumerate() { paint_page(out, &mut controls, page, body, a11y::page_dialog_node(layer), &view, loc, theme, missing_images); }
    if let Some(search) = &view.search { paint_command_search(out, &mut controls, search, &view, loc, theme); }
    if let Some(progress) = &view.progress { paint_progress(out, &mut controls, progress, &view, theme); }
    if let Some(prompt) = &view.alert { paint_alert(out, &mut controls, prompt, &view, loc, theme); }
    if view.search.is_some() || view.alert.is_some() || !view.pages.is_empty() || view.progress.is_some() {
        out.set_base_rect(Rect::new(0.0, 0.0, view.viewport[0], view.viewport[1]), false);
    } else if let Some(shown) = [notice_rect, error_rect, workspace_rect].into_iter().flatten().reduce(Rect::union) {
        out.set_base_rect(shown, false);
    }
    controls.parts
}

pub fn presented_frame(
    presentation: DialogPresentation, viewport: [f32; 2], width: f32, inset: f32, gap: f32,
    heights: impl FnOnce(f32) -> [f32; 3],
) -> DialogFrame {
    presented_frame_aligned(presentation, viewport, width, inset, gap, DialogAlign::Center, heights)
}

fn presented_frame_aligned(
    presentation: DialogPresentation, viewport: [f32; 2], width: f32, inset: f32, gap: f32, align: DialogAlign,
    heights: impl FnOnce(f32) -> [f32; 3],
) -> DialogFrame {
    let screen = Rect::new(0.0, 0.0, viewport[0], viewport[1]);
    let frame = |area: Rect, width: f32, align| DialogFrame { area, width, align, inset, gap };
    match presentation {
        DialogPresentation::Floating(visible) => {
            let natural = frame(screen, width, align);
            let card = natural.layout(heights(natural.content_width())).card;
            let fitted = bounds_to_rect(layer_ui::fit_floating_bounds(rect_to_bounds(card), viewport, visible));
            if fitted == card { natural } else { frame(fitted, fitted.width, DialogAlign::Top) }
        }
        DialogPresentation::Page(bounds) => frame(bounds_to_rect(bounds), bounds.width, DialogAlign::Fill),
        DialogPresentation::CanvasPanel(_) => {
            let natural = frame(screen, width, DialogAlign::Center);
            let area = presentation.bounds(|| {
                let card = natural.layout(heights(natural.content_width())).card;
                [card.width, card.height]
            }).map_or(screen, bounds_to_rect);
            frame(area, area.width, DialogAlign::Fill)
        }
    }
}

fn page_frame(presentation: DialogPresentation, viewport: [f32; 2], natural: [f32; 2], inset: f32, gap: f32) -> DialogFrame {
    let area = match presentation {
        DialogPresentation::Floating(visible) => {
            let [width, height] = [0, 1].map(|axis| layer_ui::floating_dialog_width(viewport[axis], natural[axis]));
            let placed = Bounds {
                x: ((viewport[0] - width) * 0.5).round(),
                y: ((viewport[1] - height) * 0.5).round(),
                width,
                height,
            };
            bounds_to_rect(layer_ui::fit_floating_bounds(placed, viewport, visible))
        }
        DialogPresentation::Page(bounds) | DialogPresentation::CanvasPanel(bounds) => bounds_to_rect(bounds),
    };
    DialogFrame { area, width: area.width, align: DialogAlign::Fill, inset, gap }
}

fn alert_frame<I, K>(page: &PageDialog<'_, I, K>) -> Option<bool> {
    match (page.intent.role, page.intent.frame, page.presentation) {
        (layer_ui::DialogRole::CanvasPanel, _, _) => Some(false),
        (_, layer_ui::DialogFrame::Alert { prefer_wide }, DialogPresentation::Floating(_) | DialogPresentation::CanvasPanel(_)) => Some(prefer_wide),
        _ => None,
    }
}

struct PageChrome { plain: bool, header: f32, pad: [f32; 3], title: f32, footer_top: f32 }

impl PageChrome {
    fn of<I, K>(page: &PageDialog<'_, I, K>, theme: &CapyTheme) -> Self {
        let f = &theme.metrics.form;
        let plain = page.intent.frame == layer_ui::DialogFrame::Plain && page.presentation.is_floating();
        let margin = if page.style == FormStyle::Preferences { f.page_margin } else { f.sheet_margin };
        let title = if plain && !page.title.is_empty() { page_title_style(theme).line_height + f.page_title_gap } else { 0.0 };
        let footer_top = if page.intent.frame == layer_ui::DialogFrame::Plain { theme.metrics.spacing.separator + f.footer_rule_pad } else { f.footer_pad[0] };
        let header_h = page_header_height(page, theme);
        if plain { Self { plain, header: 0.0, pad: f.page_pad, title, footer_top } } else { Self { plain, header: header_h, pad: [margin; 3], title, footer_top } }
    }

    fn buttons<'p, 'a, I, K>(&self, page: &'p PageDialog<'a, I, K>) -> Vec<&'p PageButton<'a, I>> {
        if !self.plain { return page.footer.buttons.iter().collect(); }
        page.start.iter().chain(&page.footer.buttons).chain(&page.end).collect()
    }

    fn footer<O, I: Copy + Eq + Hash, K>(&self, ctx: &PaintCtx<'_, LocalHit, O>, page: &PageDialog<'_, I, K>, theme: &CapyTheme, width: f32) -> f32 {
        let f = &theme.metrics.form;
        if page.footer.lead.blocks.is_empty() && self.buttons(page).is_empty() { return 0.0; }
        let lead = page.footer.lead.height(ctx, theme, (width - f.footer_pad[1] * 2.0).max(0.0), page.style);
        self.footer_top + lead.max(f.field_height) + f.footer_pad[2]
    }
}

fn page_title_style(theme: &CapyTheme) -> TypeStyle { theme.metrics.typography.title }

fn page_header_height<I, K>(page: &PageDialog<'_, I, K>, theme: &CapyTheme) -> f32 {
    let f = &theme.metrics.form;
    let header = if page.presentation.is_floating() { 2.0 * (f.nav_row_margin + f.nav_row_pad + theme.metrics.icon.md * 0.5) } else { f.header_height };
    if page.subtitle.is_some_and(|s| !s.is_empty()) { header.max(54.0) } else { header }
}

fn page_natural<O, I: Copy + Eq + Hash, K>(ctx: &PaintCtx<'_, LocalHit, O>, page: &PageDialog<'_, I, K>, theme: &CapyTheme) -> [f32; 2] {
    let chrome = PageChrome::of(page, theme);
    if page.height == PageHeight::Natural { return page.natural; }
    let footer = chrome.footer(ctx, page, theme, page.natural[0]);
    let [top, side, bottom] = chrome.pad;
    let content = page.form.height(ctx, theme, (page.natural[0] - side * 2.0).max(0.0), page.style);
    [page.natural[0], (chrome.header + top + chrome.title + content + bottom + footer).min(page.natural[1])]
}

fn alert_spacing(theme: &CapyTheme, viewport: [f32; 2]) -> AlertSpacing {
    theme.metrics.form.alert_spacing[usize::from(layer_ui::alert_dialog_short(viewport[1]))]
}

#[allow(clippy::too_many_arguments)]
fn paint_page<'p, O: Copy + Eq + std::hash::Hash, A, I: Copy + Eq + Hash, K: Clone + Eq + Hash>(
    out: &mut PaintCtx<'_, LocalHit, O>, controls: &mut ChromeMount<O, OverlayPart<A, I>>,
    page: &PageDialog<'p, I, K>, body: &'p str, dialog: NodeId, view: &DialogView<'_, I, K>, loc: &Localizer, theme: &CapyTheme, missing_images: &mut Vec<u64>,
) {
    let (viewport, motion) = (view.viewport, page_motion(page, dialog, view));
    let surface = PageSurface { dialog, viewport, motion };
    if let Some(prefer_wide) = alert_frame(page) {
        return paint_alert_page(out, controls, page, body, surface, loc, theme, prefer_wide, missing_images);
    }
    let [scrim, card] = [OverlayPart::DialogScrim, OverlayPart::DialogCard].map(|part| controls.hit(part));
    page_surface::<O, A, I, K>(out, page, dialog, viewport, motion, controls.owner, [scrim, card], theme)
        .paint(out, theme, |ctx, style, slot, rect| if slot == DialogSlot::Body { paint_dialog_body(ctx, controls, page, dialog, rect, style, loc, theme, missing_images) });
}

fn page_motion<I, K>(page: &PageDialog<'_, I, K>, dialog: NodeId, view: &DialogView<'_, I, K>) -> DialogMotion {
    let motion = view.motion(dialog, page.presentation);
    let present = if page.intent.role == layer_ui::DialogRole::CanvasPanel { ctk::Presented::BottomSheet } else { motion.present };
    DialogMotion { present, ..motion }
}

#[allow(clippy::too_many_arguments)]
fn page_surface<'p, O, A, I: Copy + Eq + Hash, K>(
    out: &PaintCtx<'_, LocalHit, O>, page: &'p PageDialog<'_, I, K>, dialog: NodeId, viewport: [f32; 2], motion: DialogMotion, owner: O,
    [scrim, card]: [LocalHit; 2], theme: &CapyTheme,
) -> DialogSurface<'p, CapyDialog, LocalHit, O> {
    let frame = page_frame(page.presentation, viewport, page_natural(out, page, theme), 0.0, 0.0);
    let layout = frame.layout([0.0, frame.area.height, 0.0]);
    let initial = page.end.as_ref().or(page.start.as_ref()).map_or(dialog, |b| OverlayPart::<A, I>::Form(b.item).node().expect("form parts have nodes"));
    DialogSurface {
        class: page.class, viewport, layout, role: Role::Dialog, author: "page-dialog", label: page.name, description: "",
        parent: a11y::ROOT_NODE_ID, dialog, initial_focus: initial, modal: true, scrim, card, owner, motion,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn paint_page_surface<O: Copy + Eq + Hash, A, I: Copy + Eq + Hash, K: Clone + Eq + Hash>(
    out: &mut PaintCtx<'_, LocalHit, O>, parts: &mut ctk::PartTable<OverlayPart<A, I>>, owner: O, mount: MountId,
    page: &PageDialog<'_, I, K>, dialog: NodeId, view: &DialogView<'_, I, K>, theme: &CapyTheme,
    body: impl FnOnce(&mut PaintCtx<'_, LocalHit, O>, &mut ctk::PartTable<OverlayPart<A, I>>, Rect),
) {
    let [scrim, card] = [OverlayPart::DialogScrim, OverlayPart::DialogCard].map(|part| reg_overlay(parts, mount, part));
    let mut body = Some(body);
    page_surface::<O, A, I, K>(out, page, dialog, view.viewport, page_motion(page, dialog, view), owner, [scrim, card], theme)
        .paint(out, theme, |ctx, _, slot, rect| if slot == DialogSlot::Body && let Some(body) = body.take() { body(ctx, parts, rect) });
}

fn header_button<'p, A, I: Copy + Hash>(
    hit: &mut impl FnMut(OverlayPart<A, I>) -> LocalHit, button: &PageButton<'p, I>, theme: &CapyTheme, pane: bool,
) -> DialogHeaderButton<'p, CapyButton> {
    let header = if pane { CapyButton::PaneHeader } else { CapyButton::Header };
    let part = OverlayPart::Form(button.item);
    let f = &theme.metrics.form;
    let (icon, class, inset) = match button.kind {
        PageButtonKind::Text if button.icon.is_some() => (button.icon, button.class, 0.0),
        PageButtonKind::Text if button.class == CapyButton::Standard => (None, CapyButton::Raised, 0.0),
        PageButtonKind::Text if button.class == CapyButton::Accent => (None, CapyButton::Suggested, 0.0),
        PageButtonKind::Text => (None, button.class, 0.0),
        PageButtonKind::Back => (Some(theme.metrics.icons.submenu_back), header, 0.0),
        PageButtonKind::Close => (Some(theme.metrics.icons.window_close), CapyButton::WindowClose, (f.header_button - f.close_diameter) * 0.5),
        PageButtonKind::Search { active } => (Some("system-search-symbolic"), if active { CapyButton::Raised } else { header }, 0.0),
    };
    DialogHeaderButton { label: button.label, icon, inset, class, node: part.node().expect("form parts have nodes"), hit: hit(part), enabled: button.enabled }
}

struct PageHeader<'p, I> {
    title: &'p str,
    subtitle: Option<&'p str>,
    dialog: NodeId,
    buttons: [Option<&'p PageButton<'p, I>>; 2],
    pane: bool,
}

#[derive(Clone, Copy)]
struct PageSurface {
    dialog: NodeId,
    viewport: [f32; 2],
    motion: DialogMotion,
}

fn paint_page_header<'p, O: Copy + Eq + Hash, A, I: Copy + Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>, owner: O, hit: &mut impl FnMut(OverlayPart<A, I>) -> LocalHit, rect: Rect,
    PageHeader { title, subtitle, dialog, buttons: [start, end], pane }: PageHeader<'p, I>, style: &ctk::DialogStyle, theme: &CapyTheme,
) {
    let pad = ((rect.height - theme.metrics.form.header_button) * 0.5).max(0.0);
    let bar = Rect::new(rect.x + pad, rect.y + pad, (rect.width - pad * 2.0).max(0.0), rect.height - pad * 2.0);
    let (start, end) = (start.map(|b| header_button(hit, b, theme, pane)), end.map(|b| header_button(hit, b, theme, pane)));
    let style = if pane { ctk::DialogStyle { heading_color: theme.palette.view_foreground, ..*style } } else { *style };
    let opacity = theme.backdrop_content_opacity(ctx, ("header", pane));
    ctx.with_opacity(opacity, |ctx| DialogHeaderBar { title, subtitle, start, end, dialog, owner }.paint(ctx, theme, &style, bar));
}

#[allow(clippy::too_many_arguments)]
pub fn paint_page_header_bar<O: Copy + Eq + Hash, A, I: Copy + Hash, K>(
    ctx: &mut PaintCtx<'_, LocalHit, O>, parts: &mut ctk::PartTable<OverlayPart<A, I>>, owner: O, mount: MountId,
    dialog: NodeId, page: &PageDialog<'_, I, K>, rect: Rect, theme: &CapyTheme,
) {
    let style = theme.dialog_style(page.class, ctx.tone, Interaction::NONE);
    let header = PageHeader { title: page.title, subtitle: page.subtitle, dialog, buttons: [page.start.as_ref(), page.end.as_ref()], pane: false };
    paint_page_header(ctx, owner, &mut |part| reg_overlay(parts, mount, part), rect, header, &style, theme);
}

fn alert_response(class: CapyButton) -> CapyButton {
    match class {
        CapyButton::Standard => CapyButton::Response,
        CapyButton::Accent => CapyButton::ResponseSuggested,
        other => other,
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_alert_page<'p, O: Copy + Eq + std::hash::Hash, A, I: Copy + Eq + Hash, K: Clone + Eq + Hash>(
    out: &mut PaintCtx<'_, LocalHit, O>, controls: &mut ChromeMount<O, OverlayPart<A, I>>,
    page: &PageDialog<'p, I, K>, body: &'p str, PageSurface { dialog, viewport, motion }: PageSurface, loc: &Localizer, theme: &CapyTheme, prefer_wide: bool, missing_images: &mut Vec<u64>,
) {
    let panel = page.intent.role == layer_ui::DialogRole::CanvasPanel;
    let sheet = panel || matches!(page.presentation, DialogPresentation::CanvasPanel(_));
    let class = if panel { CapyDialog::Sheet } else { CapyDialog::Alert };
    let style = theme.dialog_style(class, out.tone, Interaction::NONE);
    let responses: Vec<_> = page.start.iter().chain(&page.end).chain(&page.footer.buttons).map(|button| {
        let part = OverlayPart::Form(button.item);
        DialogResponse { label: button.label, class: alert_response(button.class), node: part.node().expect("form parts have nodes"), hit: controls.hit(part), enabled: button.enabled }
    }).collect();
    let owner = controls.owner;
    let spacing = alert_spacing(theme, viewport);
    let mut content = AlertContent { heading: page.title, body, responses: &responses, gap: ALERT_RESPONSE_GAP, stacked: false, spacing, dialog, owner };
    let widths = content.widths(out, theme, &style);
    let padding = spacing.inset * 2.0;
    let metrics = AlertMetrics {
        minimum: widths.responses.iter().copied().fold(0.0, f32::max) + padding,
        natural: widths.heading.max(widths.body).max(page.form.natural_width(out, theme, page.style)) + padding,
        heading: widths.heading + padding,
        responses: widths.responses,
    };
    let alert = layer_ui::alert_dialog_layout(viewport, &metrics, theme.metrics.typography.body.size / layer_ui::UI_TEXT_PX, prefer_wide);
    content.stacked = alert.stacked;
    let child = !page.form.blocks.is_empty();
    let heights = |width: f32| {
        let [message, _, footer] = content.heights(out, &style, width, child);
        [message, page.form.height(out, theme, width, page.style), footer]
    };
    let presentation = page.presentation;
    let width = if sheet { alert.width.min(theme.metrics.form.sheet_width) } else { alert.width };
    let align = if sheet && presentation.is_floating() { ctk::DialogAlign::Bottom } else { DialogAlign::Center };
    let frame = presented_frame_aligned(presentation, viewport, width, spacing.inset, 0.0, align, heights);
    let layout = frame.layout(heights(frame.content_width()));
    let travel = (viewport[1] - layout.card.y).max(1.0);
    let pull = page.stack.map(|(_, swipe)| swipe).filter(|_| sheet).and_then(|swipe| {
        let ctk::PageSwipe::Active { settle, back, .. } = swipe else { return None };
        let offset = out.present_settle(("sheet-pull", dialog.0), settle);
        let dismiss = (back == Some(true)).then_some((settle, travel));
        Some(ctk::DialogPull { transform: page.pool.id_for((page.slider_key)(hash_key(("sheet-pull", dialog.0)))), offset, dismiss })
    });
    let motion = DialogMotion { pull, ..motion };
    let own = &responses[..usize::from(page.start.is_some()) + usize::from(page.end.is_some())];
    let initial = own.iter().rev().find(|response| response.enabled && response.class != CapyButton::Destructive)
        .or(responses.first()).map_or(dialog, |response| response.node);
    DialogSurface {
        class, viewport, layout, role: Role::AlertDialog, author: "page-dialog", label: page.name, description: body,
        parent: a11y::ROOT_NODE_ID, dialog, initial_focus: initial, modal: true,
        scrim: controls.hit(OverlayPart::DialogScrim), card: controls.hit(OverlayPart::DialogCard), owner, motion,
    }.paint(out, theme, |ctx, style, slot, rect| match slot {
        DialogSlot::Body => paint_page_body(ctx, controls, &PaneForms::of_page(page, dialog), layout.body, loc, theme, style, missing_images),
        _ => content.paint(ctx, theme, style, slot, rect),
    });
}

#[allow(clippy::too_many_arguments)]
fn paint_page_body<O: Copy + Eq + std::hash::Hash, A, I: Copy + Eq + Hash, K: Clone + Eq + Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>, controls: &mut ChromeMount<O, OverlayPart<A, I>>,
    page: &PaneForms<'_, '_, I, K>, body: Rect, loc: &Localizer, theme: &CapyTheme, style: &DialogStyle, missing_images: &mut Vec<u64>,
) {
    let owner = controls.owner;
    let gap = theme.metrics.spacing.lg;
    let form_style = page.form_style;
    let brush_panel = form_style == FormStyle::BrushColumn;
    let width = page.rail.unwrap_or((body.width * 0.32).clamp(120.0, 220.0)).min(body.width);
    let pane = page.side.filter(|_| !page.stacked).map(|_| Rect::new(body.x, body.y, width, body.height));
    let chip_inset = theme.metrics.form.chip_row_inset;
    let stacked_head = page.side.filter(|_| page.stacked && brush_panel).map(|side| {
        let width = (body.width - 2.0 * chip_inset).max(0.0);
        let h = side.height(ctx, theme, width, page.style);
        (side, width, h)
    });
    let pinned_head = stacked_head.filter(|(_, _, h)| body.height >= h + 40.0);
    let head = pinned_head.map(|(side, width, h)| (side, Rect::new(body.x + chip_inset, body.y + 8.0, width, h)));
    let content = match (pane, head) {
        (Some(pane), _) if brush_panel => Rect::new(pane.max_x(), body.y, (body.width - pane.width).max(0.0), body.height),
        (Some(pane), _) => Rect::new(pane.max_x() + gap, body.y, (body.width - pane.width - gap).max(0.0), body.height),
        (None, Some((_, head))) => Rect::new(body.x, head.max_y() + 8.0, body.width, (body.max_y() - head.max_y() - 8.0).max(0.0)),
        (None, None) => body,
    };
    let [col_pad_x, col_pad_top, col_pad_bottom] = if brush_panel {
        if theme.metrics.drawer.tile_scale.is_some() {
            let p = theme.metrics.drawer.padding;
            [p, p, p]
        } else {
            [12.0, 8.0, 16.0]
        }
    } else {
        [0.0; 3]
    };
    let form_width = (content.width - 2.0 * col_pad_x).max(0.0);
    let form_head = page.form_head.map(|form| (form, col_pad_top + form.height(ctx, theme, form_width, form_style)));
    let pinned_form_head = form_head.filter(|(_, height)| content.height >= height + PINNED_HEAD_ROOM);
    let form_head_at = |x: f32, y: f32, height: f32| Rect::new(x + col_pad_x, y + col_pad_top, form_width, height - col_pad_top);
    let (content, form_head_rect) = match pinned_form_head {
        Some((_, height)) => (Rect::new(content.x, content.y + height, content.width, content.height - height), Some(form_head_at(content.x, content.y, height))),
        None => (content, None),
    };
    let leading = if pinned_head.is_none() {
        page.side.filter(|_| page.stacked).map(|side| {
            let w = if brush_panel { (content.width - 2.0 * chip_inset).max(0.0) } else { form_width };
            (side, side.height(ctx, theme, w, page.style))
        })
    } else {
        None
    };
    let bar_h = floating_toggle_bar_height(theme);
    let toggle_h = page.toggle_bar.as_ref().map_or(0.0, |_| bar_h + 1.0);
    let above_head = toggle_h + leading.map_or(0.0, |(_, height)| height + if brush_panel { 16.0 } else { gap });
    let lead = above_head + form_head.filter(|_| pinned_form_head.is_none()).map_or(0.0, |(_, height)| height);
    let height = lead + col_pad_top + page.form.height(ctx, theme, form_width, form_style) + col_pad_bottom + page.end_inset;
    let target = controls.hit(OverlayPart::DialogBody(page.scroll.key()));
    let rail_target = page.rail_scroll.map(|(view, key)| (view, key, controls.hit(OverlayPart::DialogBody(view.key()))));
    let strip = page.strip.map(|(view, key, offset)| (view, key, offset, controls.hit(OverlayPart::DialogBody(view.key()))));
    let scroll_toggle = page.toggle_bar.map(|bar| {
        let toggle_overlay = OverlayPart::Form(bar.toggle);
        let toggle_node = toggle_overlay.node().expect("toggle bar checkbox has a node");
        let toggle_hit = controls.hit(toggle_overlay);
        (bar, toggle_hit, toggle_node)
    });
    let mut bind = |part: FormPart<I>, tip: &str| {
        let part = OverlayPart::Form(part);
        let node = part.node().expect("form parts have nodes");
        (controls.tipped_hit(part, tip), node)
    };
    let (pool, slider_key) = (page.pool, page.slider_key);
    let mut thumb = |ctx: &mut PaintCtx<'_, LocalHit, O>, part: FormPart<I>, track: Rect, fill: f32|
        ctx.slider_thumb(pool, slider_key(hash_key(part)), track, false, fill);
    let row_tx = |ctx: &mut PaintCtx<'_, LocalHit, O>, key: u64, offset: f32|
        ctx.alloc_transform(pool, slider_key(hash_key(("form-row", key))), [0.0, offset], [1.0, 1.0]);
    let rows = |form: &str| page.rows.map(|motion| crate::components::form::FormRows {
        list: hash_key((page.parent, form, page.page.map(|page| page.key))),
        motion,
        transform: &row_tx,
    });
    if let (Some(side), Some(pane)) = (page.side, pane) {
        let [pad_x, pad_y] = if brush_panel { theme.metrics.form.panel_rail_pad } else { [0.0; 2] };
        let side_w = (pane.width - 2.0 * pad_x).max(0.0);
        let footer_h = page.rail_footer.map_or(0.0, |footer| footer.height(ctx, theme, side_w, true));
        let rail_vp = if footer_h > 0.0 {
            Rect::new(pane.x, pane.y, pane.width, (pane.height - footer_h - pad_y).max(0.0))
        } else {
            pane
        };
        let side_h = side.height(ctx, theme, side_w, page.style) + 2.0 * pad_y;
        if let Some((rail_view, rail_key, rail_hit)) = rail_target {
            let rail_area = DialogScrollArea { pool: page.pool, key: rail_key.clone(), class: CapyClass, viewport: rail_vp, content_height: side_h, scrollbars: page.scrollbars };
            rail_view.paint(ctx, theme, rail_area, rail_hit, |ctx, rect| {
                let inner = Rect::new(rect.x + pad_x, rect.y + pad_y, side_w, (rect.height - 2.0 * pad_y).max(0.0));
                side.paint(ctx, theme, inner, page.style, &mut FormBinding { owner, parent: page.parent, clip: rail_vp, bind: &mut bind, thumb: &mut thumb, rows: rows("side"), strip: None, loc, missing_images: Some(missing_images), top_fade: brush_panel });
            });
        } else {
            let side_area = Rect::new(rail_vp.x + pad_x, rail_vp.y + pad_y, side_w, (rail_vp.height - 2.0 * pad_y).max(0.0));
            side.paint(ctx, theme, side_area, page.style, &mut FormBinding { owner, parent: page.parent, clip: rail_vp, bind: &mut bind, thumb: &mut thumb, rows: rows("side"), strip: None, loc, missing_images: Some(missing_images), top_fade: false });
        }
        if let Some(footer) = page.rail_footer {
            let footer_rect = Rect::new(pane.x + pad_x, rail_vp.max_y(), side_w, footer_h);
            paint_brush_type_footer(
                ctx,
                theme,
                footer_rect,
                footer,
                &mut FormBinding { owner, parent: page.parent, clip: pane, bind: &mut bind, thumb: &mut thumb, rows: None, strip: None, loc, missing_images: Some(missing_images), top_fade: false },
                true,
            );
        }
    }
    if let Some((side, head)) = head {
        let mut begin_strip = |ctx: &mut PaintCtx<'_, LocalHit, O>, viewport: Rect, content: f32, selected: Option<(f32, f32)>| {
            let (view, key, offset, target) = strip.expect("strip binding comes with its scroll");
            ctx.begin_scroll(pool, ctk::ScrollSpec { key: key.clone(), viewport, content_height: content, offset_y: offset(view.offset_y(), viewport.width, content, selected), axis: ctk::GestureAxis::Horizontal }, |_, _| target)
        };
        let strip_scroll: Option<&mut StripScroll<'_, O>> = strip.map(|_| &mut begin_strip as &mut StripScroll<'_, O>);
        side.paint(ctx, theme, head, page.style, &mut FormBinding { owner, parent: page.parent, clip: head, bind: &mut bind, thumb: &mut thumb, rows: rows("side"), strip: strip_scroll, loc, missing_images: Some(missing_images), top_fade: false });
    }
    if let (Some((form, _)), Some(rect)) = (form_head, form_head_rect) {
        form.paint(ctx, theme, rect, form_style, &mut FormBinding { owner, parent: page.parent, clip: rect, bind: &mut bind, thumb: &mut thumb, rows: rows("head"), strip: None, loc, missing_images: Some(missing_images), top_fade: false });
    }
    let area = DialogScrollArea { pool: page.pool, key: page.scroll_key.clone(), class: CapyClass, viewport: content, content_height: height,
        scrollbars: page.scrollbars };
    let scrolled = |ctx: &mut PaintCtx<'_, LocalHit, O>| page.scroll.paint(ctx, theme, area, target, |ctx, rect| {
        if let Some((bar, toggle_hit, toggle_node)) = scroll_toggle {
            let bar_rect = Rect::new(rect.x, rect.y, rect.width, bar_h);
            paint_floating_toggle_bar_mounted(ctx, owner, page.parent, theme, bar_rect, bar, toggle_hit, toggle_node);
            ctx.declare(Rect::new(rect.x, bar_rect.max_y(), rect.width, 1.0)).fill(theme.palette.sidebar_border).finish();
        }
        if let Some((side, height)) = leading {
            let (lx, ly, lw) = if brush_panel {
                (rect.x + chip_inset, rect.y + toggle_h + 8.0, (rect.width - 2.0 * chip_inset).max(0.0))
            } else {
                (rect.x, rect.y + toggle_h, rect.width)
            };
            let top = Rect::new(lx, ly, lw, height);
            let mut begin_strip = |ctx: &mut PaintCtx<'_, LocalHit, O>, viewport: Rect, content_w: f32, selected: Option<(f32, f32)>| {
                let (view, key, offset, target) = strip.expect("strip binding comes with its scroll");
                ctx.begin_scroll(pool, ctk::ScrollSpec { key: key.clone(), viewport, content_height: content_w, offset_y: offset(view.offset_y(), viewport.width, content_w, selected), axis: ctk::GestureAxis::Horizontal }, |_, _| target)
            };
            let strip_scroll: Option<&mut StripScroll<'_, O>> = (brush_panel && strip.is_some()).then_some(&mut begin_strip as &mut StripScroll<'_, O>);
            side.paint(ctx, theme, top, page.style, &mut FormBinding { owner, parent: page.parent, clip: content, bind: &mut bind, thumb: &mut thumb, rows: rows("side"), strip: strip_scroll, loc, missing_images: Some(missing_images), top_fade: brush_panel });
        }
        if let (Some((form, height)), None) = (form_head, form_head_rect) {
            form.paint(ctx, theme, form_head_at(rect.x, rect.y + above_head, height), form_style, &mut FormBinding { owner, parent: page.parent, clip: content, bind: &mut bind, thumb: &mut thumb, rows: rows("head"), strip: None, loc, missing_images: Some(missing_images), top_fade: brush_panel });
        }
        let rest = Rect::new(rect.x + col_pad_x, rect.y + lead + col_pad_top, (rect.width - 2.0 * col_pad_x).max(0.0), (rect.height - lead - col_pad_top - col_pad_bottom).max(0.0));
        page.form.paint(ctx, theme, rest, form_style, &mut FormBinding { owner, parent: page.parent, clip: content, bind: &mut bind, thumb: &mut thumb, rows: rows("form"), strip: None, loc, missing_images: Some(missing_images), top_fade: brush_panel });
    });
    match page.page {
        Some(motion) => motion.paint(ctx, style, content, scrolled),
        None => scrolled(ctx),
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_dialog_body<O: Copy + Eq + std::hash::Hash, A, I: Copy + Eq + Hash, K: Clone + Eq + Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>, controls: &mut ChromeMount<O, OverlayPart<A, I>>,
    page: &PageDialog<'_, I, K>, dialog: NodeId, card: Rect, style: &ctk::DialogStyle, loc: &Localizer, theme: &CapyTheme, missing_images: &mut Vec<u64>,
) {
    let owner = controls.owner;
    let (f, c) = (&theme.metrics.form, &theme.palette);
    let header = page_header_height(page, theme);
    let sidebar = page.side.as_ref().filter(|side| side.kind == PaneKind::Sidebar)
        .map(|side| (side, Rect::new(card.x, card.y, f.sidebar_width(card.width).min(card.width), card.height)));
    let pane = sidebar.map_or(card, |(_, r)| Rect::new(r.max_x(), card.y, card.max_x() - r.max_x(), card.height));
    let target = controls.hit(OverlayPart::DialogBody(page.scroll.key()));
    let bind = |controls: &mut ChromeMount<O, OverlayPart<A, I>>, part: FormPart<I>, tip: &str| {
        let part = OverlayPart::Form(part);
        let node = part.node().expect("form parts have nodes");
        (controls.tipped_hit(part, tip), node)
    };
    let (pool, slider_key) = (page.pool, page.slider_key);
    let mut thumb = |ctx: &mut PaintCtx<'_, LocalHit, O>, part: FormPart<I>, track: Rect, fill: f32|
        ctx.slider_thumb(pool, slider_key(hash_key(part)), track, false, fill);
    if let Some((side, r)) = sidebar {
        let radius = style.radius;
        let sidebar = theme.backdrop_sidebar(ctx, "sidebar");
        ctx.declare(r).shape(style.shape).radii(Radii::new(radius, 0.0, 0.0, radius)).fill(sidebar).finish();
        ctx.declare(Rect::new(r.max_x() - 1.0, r.y, 1.0, r.height)).fill(c.sidebar_border).finish();
        let bar = Rect::new(r.x, r.y, r.width - 1.0, header);
        paint_page_header(ctx, owner, &mut |part| controls.hit(part), bar, PageHeader { title: side.title, subtitle: None, dialog, buttons: [side.start.as_ref(), None], pane: true }, style, theme);
        let mut top = bar.max_y() + f.sidebar_pad;
        if let Some(search) = &side.bar {
            let width = (r.width - 2.0 * f.nav_row_margin).max(0.0);
            let rect = Rect::new(r.x + f.nav_row_margin, top, width, search.height(ctx, theme, width, FormStyle::Preferences));
            search.paint(ctx, theme, rect, FormStyle::Preferences,
                &mut FormBinding { owner, parent: dialog, clip: rect, bind: &mut |part, tip| bind(controls, part, tip), thumb: &mut thumb, rows: None, strip: None, loc, missing_images: Some(missing_images), top_fade: false });
            top = rect.max_y() + f.sidebar_bar_gap;
        }
        let list = Rect::new(r.x, top, r.width, (r.max_y() - top).max(0.0));
        side.form.paint(ctx, theme, list, FormStyle::Preferences,
            &mut FormBinding { owner, parent: dialog, clip: list, bind: &mut |part, tip| bind(controls, part, tip), thumb: &mut thumb, rows: None, strip: None, loc, missing_images: Some(missing_images), top_fade: false });
    }
    let mut paint_pane = |ctx: &mut PaintCtx<'_, LocalHit, O>, still: bool| {
        let chrome = PageChrome::of(page, theme);
        let header = chrome.header;
        if !chrome.plain {
            paint_page_header(ctx, owner, &mut |part| controls.hit(part), Rect::new(pane.x, pane.y, pane.width, header),
                PageHeader { title: page.title, subtitle: page.subtitle, dialog, buttons: [page.start.as_ref(), page.end.as_ref()], pane: false }, style, theme);
        }
        let footer = chrome.footer(ctx, page, theme, pane.width);
        let top_bar = page.side.as_ref().filter(|side| side.kind == PaneKind::TopBar).map(|side| {
            let [pad_y, pad_x] = f.top_bar_pad;
            let width = (pane.width - pad_x * 2.0).min(f.top_bar_width).max(0.0);
            let rect = Rect::new(pane.x + ((pane.width - width) * 0.5).floor(), pane.y + header + pad_y, width, side.form.height(ctx, theme, width, page.style));
            side.form.paint(ctx, theme, rect, page.style,
                &mut FormBinding { owner, parent: dialog, clip: rect, bind: &mut |part, tip| bind(controls, part, tip), thumb: &mut thumb, rows: None, strip: None, loc, missing_images: Some(missing_images), top_fade: false });
            rect.height + pad_y * 2.0
        }).unwrap_or(0.0);
        let header = header + top_bar;
        if footer > 0.0 {
            if chrome.footer_top > f.footer_pad[0] {
                ctx.declare(Rect::new(pane.x, pane.max_y() - footer, pane.width, theme.metrics.spacing.separator)).fill(c.border).finish();
            }
            let top = pane.max_y() - footer + chrome.footer_top;
            let row = Rect::new(pane.x + f.footer_pad[1], top, (pane.width - f.footer_pad[1] * 2.0).max(0.0), footer - chrome.footer_top - f.footer_pad[2]);
            let responses: Vec<_> = chrome.buttons(page).into_iter().map(|button| {
                let part = OverlayPart::Form(button.item);
                let class = if button.class == CapyButton::Accent { CapyButton::Suggested } else { CapyButton::Raised };
                DialogResponse { label: button.label, class, node: part.node().expect("form parts have nodes"), hit: controls.hit(part), enabled: button.enabled }
            }).collect();
            let buttons = DialogFooter { responses: &responses, lead: 0, gap: f.footer_gap, dialog, owner };
            let lead = Rect::new(row.x, row.y, (row.width - buttons.width(ctx, theme) - f.footer_gap).max(0.0), row.height);
            let lead_height = page.footer.lead.height(ctx, theme, lead.width, page.style);
            page.footer.lead.paint(ctx, theme, Rect::new(lead.x, lead.y + ((lead.height - lead_height) * 0.5).round(), lead.width, lead_height), page.style,
                &mut FormBinding { owner, parent: dialog, clip: lead, bind: &mut |part, tip| bind(controls, part, tip), thumb: &mut thumb, rows: None, strip: None, loc, missing_images: Some(missing_images), top_fade: false });
            buttons.paint(ctx, theme, style, Rect::new(row.x, row.y + ((row.height - f.field_height) * 0.5).round(), row.width, f.field_height));
        }
        let content = Rect::new(pane.x, pane.y + header, pane.width, (pane.height - header - footer).max(0.0));
        let [top, side, bottom] = chrome.pad;
        let width = match page.style {
            FormStyle::Preferences => layer_ui::preferences_content_width(content.width, 0.0),
            FormStyle::Sheet | FormStyle::ToolSheet | FormStyle::Compact | FormStyle::Picker | FormStyle::Panel | FormStyle::BrushColumn => (content.width - side * 2.0).max(0.0),
        };
        let heading = Rect::new(content.x + ((content.width - width) * 0.5).floor(), content.y + top, width, chrome.title);
        let (body, form_top) = if chrome.title > 0.0 {
            let y = heading.max_y().min(content.max_y());
            (Rect::new(content.x, y, content.width, (content.max_y() - y).max(0.0)), 0.0)
        } else {
            (content, top)
        };
        let column = Rect::new(heading.x, body.y + form_top, width, body.height);
        let height = page.form.height(ctx, theme, width, page.style) + form_top + bottom;
        let area = DialogScrollArea { pool: page.pool, key: page.scroll_key.clone(), class: CapyClass, viewport: body, content_height: height,
            scrollbars: page.scrollbars };
        page.page.paint_in(ctx, style, content, still, |ctx| {
            if chrome.title > 0.0 {
                let title = page_title_style(theme);
                ctx.with_clip(content, Radii::ZERO, |ctx| {
                    ctx.declare(Rect::new(heading.x, heading.y, heading.width, title.line_height)).text(page.title, title, style.heading_color, TextAlign::Center).max_lines(Some(1)).finish();
                });
            }
            page.scroll.paint(ctx, theme, area, target, |ctx, _| {
                page.form.paint(ctx, theme, column, page.style,
                    &mut FormBinding { owner, parent: dialog, clip: body, bind: &mut |part, tip| bind(controls, part, tip), thumb: &mut thumb, rows: None, strip: None, loc, missing_images: Some(missing_images), top_fade: false });
            });
        });
        if !chrome.plain && page.scroll.offset_y() > 0.0 {
            let sep = theme.metrics.spacing.separator;
            ctx.declare(Rect::new(body.x, body.y, body.width, sep))
                .fill(theme.header_edge_rule(style.surface_fill))
                .finish();
            let bar = Rect::new(pane.x, pane.y, pane.width, header);
            let shadow = [BoxShadow { color: c.raised_bar, offset: [0.0, 2.0], blur: 4.0, spread: 0.0 }];
            ctx.with_clip(Rect::new(body.x, body.y + sep, body.width, theme.metrics.spacing.sm), Radii::ZERO, |ctx| {
                ctx.box_shadows(bar, Radii::ZERO, &shadow);
            });
        }
    };
    match page.stack {
        Some((transition, swipe)) => {
            let radii = if sidebar.is_some() { Radii::new(0.0, style.radius, style.radius, 0.0) } else { Radii::uniform(style.radius) };
            let look = transition.with_cover(ctk::StackCover::from_dialog(style, transition, radii));
            ctk::PageStack {
                stack: hash_key(("page-dialog", dialog.0)), page: page.page, swipe, look, pool: page.pool, key: page.slider_key,
            }.paint(ctx, &style.motion, pane, |ctx, _| paint_pane(ctx, true))
        }
        None => paint_pane(ctx, false),
    }
}


fn paint_floating_toggle_bar<O: Copy + Eq + std::hash::Hash, A, I: Copy + Eq + Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>,
    controls: &mut ChromeMount<O, OverlayPart<A, I>>,
    dialog: NodeId,
    theme: &CapyTheme,
    rect: Rect,
    bar: &FloatingToggleBar<'_, I>,
) {
    let toggle_overlay = OverlayPart::Form(bar.toggle);
    let toggle_node = toggle_overlay.node().expect("toggle bar checkbox has a node");
    let toggle_hit = controls.hit(toggle_overlay);
    paint_floating_toggle_bar_mounted(ctx, controls.owner, dialog, theme, rect, bar, toggle_hit, toggle_node);
}

#[allow(clippy::too_many_arguments)]
fn paint_floating_toggle_bar_mounted<O: Copy + Eq + std::hash::Hash, I>(
    ctx: &mut PaintCtx<'_, LocalHit, O>,
    owner: O,
    dialog: NodeId,
    theme: &CapyTheme,
    rect: Rect,
    bar: &FloatingToggleBar<'_, I>,
    toggle_hit: LocalHit,
    toggle_node: NodeId,
) {
    let m = &theme.metrics;
    let pad_x = 12.0;
    let inner = Rect::new(rect.x + pad_x, rect.y, (rect.width - 2.0 * pad_x).max(0.0), rect.height);
    let right = inner.max_x();
    let caption = m.typography.caption;
    let scaled = m.drawer.tile_scale.is_some();
    let box_sz = m.histogram_checkbox_size;
    let label_w = ctx.measure_text(bar.label, caption, None).width.ceil();
    let toggle_w = (box_sz + PAD_OVERLAY_GAP + label_w).min(inner.width);
    let toggle_rect = Rect::new(inner.x, rect.y, toggle_w, rect.height);
    let toggle_hit_rect = if scaled {
        let hit_w = toggle_rect.width.max(44.0).min(inner.width.max(toggle_rect.width));
        let hit_h = toggle_rect.height.max(44.0).min(rect.height);
        Rect::new(inner.x, rect.y + (rect.height - hit_h) * 0.5, hit_w, hit_h)
    } else {
        toggle_rect
    };
    let state = ctk::paint::MountedButton { hit: toggle_hit, node: toggle_node, enabled: true }
        .bind(ctx, owner, toggle_hit_rect, ctk::paint::ButtonParent::Node(dialog), || {
            let mut a11y = ctk::a11y::labeled_node(Role::CheckBox, "", bar.label, Some(toggle_hit_rect));
            a11y.set_toggled(ctk::a11y::toggled(bar.active));
            if let Some(status) = bar.status {
                a11y.set_description(status);
            }
            a11y
        });
    let box_rect = Rect::new(inner.x, rect.y + ((rect.height - box_sz) * 0.5).round(), box_sz.min(toggle_w), box_sz);
    ctk::Checkbox { class: crate::CapyCheckbox::Compact, rect: box_rect, checked: bar.active, label: None, state }
        .paint(ctx, theme);
    let text_x = box_rect.max_x() + PAD_OVERLAY_GAP;
    let text_w = (toggle_rect.max_x() - text_x).max(0.0);
    if text_w > 4.0 {
        let text_rect = Rect::new(text_x, rect.y + ((rect.height - caption.line_height) * 0.5).round(), text_w, caption.line_height);
        ctx.declare(text_rect)
            .text(bar.label, caption, theme.palette.text, ctk_scene::TextAlign::Start)
            .text_truncate(ctk_scene::TextTruncate::Ellipsis)
            .max_lines(Some(1))
            .finish();
    }
    if let Some(status) = bar.status {
        let status_x = toggle_rect.max_x() + 8.0;
        let status_w = (right - status_x).max(0.0);
        if status_w > 12.0 {
            let status_rect = Rect::new(status_x, rect.y + ((rect.height - caption.line_height) * 0.5).round(), status_w, caption.line_height);
            ctx.declare(status_rect)
                .text(status, caption, theme.palette.secondary_text, ctk_scene::TextAlign::End)
                .text_truncate(ctk_scene::TextTruncate::Ellipsis)
                .max_lines(Some(1))
                .finish();
        }
    }
}

const PAD_OVERLAY_INSET_X: f32 = 11.0;
const PAD_OVERLAY_INSET_Y: f32 = 6.0;
const PAD_OVERLAY_GAP: f32 = 6.0;

fn pad_overlay_inset(theme: &CapyTheme) -> [f32; 2] {
    let radius = theme.metrics.form.pad_radius;
    [PAD_OVERLAY_INSET_X.max((radius * 0.5).round()), PAD_OVERLAY_INSET_Y.max((radius * 0.25).round())]
}

fn pad_hint_rect(theme: &CapyTheme, area: Rect, text_w: f32) -> Rect {
    let [inset_x, inset_y] = pad_overlay_inset(theme);
    let max_w = (area.width - inset_x * 2.0).max(0.0);
    Rect::new(area.x + inset_x, area.y + inset_y, text_w.min(max_w), theme.metrics.typography.caption.line_height)
}

fn pad_toggle_rect(theme: &CapyTheme, area: Rect, text_w: f32) -> Rect {
    let [inset_x, inset_y] = pad_overlay_inset(theme);
    let box_sz = theme.metrics.histogram_checkbox_size;
    let max_w = (area.width - inset_x * 2.0).max(0.0);
    let content_h = box_sz.max(theme.metrics.typography.caption.line_height);
    let content_w = (box_sz + PAD_OVERLAY_GAP + text_w).min(max_w);
    Rect::new(area.max_x() - inset_x - content_w, area.max_y() - inset_y - content_h, content_w, content_h)
}

fn paint_floating_pad<O>(ctx: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, area: Rect, pad: &FloatingPad<'_>) {
    let m = &theme.metrics;
    let radii = ctk_scene::Radii::uniform(m.form.pad_radius);
    ctx.declare(area).radii(radii).fill(theme.palette.brush_pad_fill).finish();
    if let Some(texture) = pad.texture && area.width > 0.0 && area.height > 0.0 {
        if pad.erase_cutout {
            let inset = [(area.width * 0.04).round().max(PAD_OVERLAY_INSET_X), (area.height * 0.22).round()];
            crate::components::controls::paint_eraser_cutout_band(ctx, theme, area, [0.0, 0.0, 1.0, 1.0], inset, texture, 1.0);
        } else {
            let ink = if pad.in_color { ctk_scene::Color::WHITE } else { theme.palette.brush_ink };
            ctx.declare(area).radii(radii).image(texture, [0.0, 0.0, 1.0, 1.0], ink).finish();
        }
    }
    if !pad.hint.is_empty() {
        let style = m.typography.caption;
        let hint_rect = pad_hint_rect(theme, area, f32::INFINITY);
        if hint_rect.width > 4.0 {
            let hint = |ctx: &mut PaintCtx<'_, LocalHit, O>, ink| {
                ctx.declare(hint_rect)
                    .text(pad.hint, style, ink, ctk_scene::TextAlign::Start)
                    .text_truncate(ctk_scene::TextTruncate::Ellipsis)
                    .max_lines(Some(1))
                    .finish();
            };
            if pad.ground && pad.texture.is_some() {
                let split = area.x + area.width * 0.5;
                let painted = Rect::new(area.x, area.y, split - area.x, area.height);
                let clear = Rect::new(split, area.y, area.max_x() - split, area.height);
                ctx.with_clip(painted, ctk_scene::Radii::ZERO, |ctx| hint(ctx, theme.palette.text));
                ctx.with_clip(clear, ctk_scene::Radii::ZERO, |ctx| hint(ctx, theme.palette.secondary_text));
            } else {
                hint(ctx, theme.palette.secondary_text);
            }
        }
    }
}

fn paint_floating_pad_toggle<O: Copy + Eq + std::hash::Hash, A, I: Copy + Eq + Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>,
    controls: &mut ChromeMount<O, OverlayPart<A, I>>,
    dialog: NodeId,
    theme: &CapyTheme,
    area: Rect,
    bar: &FloatingToggleBar<'_, I>,
) {
    let m = &theme.metrics;
    let owner = controls.owner;
    let label_style = m.typography.caption;
    let box_sz = m.histogram_checkbox_size;
    let text = bar.status.unwrap_or(bar.label);
    let content_rect = pad_toggle_rect(theme, area, ctx.measure_text(text, label_style, None).width.ceil());
    let [content_w, content_h] = [content_rect.width, content_rect.height];

    let toggle_overlay = OverlayPart::Form(bar.toggle);
    let toggle_node = toggle_overlay.node().expect("toggle bar checkbox has a node");
    let toggle_hit = controls.hit(toggle_overlay);
    let [inset_x, inset_y] = pad_overlay_inset(theme);
    let hit_w = (content_w + inset_x).max(44.0).min(area.width);
    let hit_h = (content_h + inset_y).max(44.0).min(area.height);
    let toggle_hit_rect = Rect::new((area.max_x() - hit_w).max(area.x), (area.max_y() - hit_h).max(area.y), hit_w, hit_h);
    let state = ctk::paint::MountedButton { hit: toggle_hit, node: toggle_node, enabled: true }
        .bind(ctx, owner, toggle_hit_rect, ctk::paint::ButtonParent::Node(dialog), || {
            let mut a11y = ctk::a11y::labeled_node(Role::CheckBox, "", bar.label, Some(toggle_hit_rect));
            a11y.set_toggled(ctk::a11y::toggled(bar.active));
            if let Some(status) = bar.status {
                a11y.set_description(status);
            }
            a11y
        });

    let box_rect = Rect::new(
        content_rect.x,
        content_rect.y + ((content_rect.height - box_sz) * 0.5).round(),
        box_sz.min(content_rect.width),
        box_sz,
    );
    ctk::Checkbox { class: crate::CapyCheckbox::Strip, rect: box_rect, checked: bar.active, label: None, state }
        .paint(ctx, theme);
    let text_x = box_rect.max_x() + PAD_OVERLAY_GAP;
    let avail_w = (content_rect.max_x() - text_x).max(0.0);
    if avail_w > 4.0 {
        let text_rect = Rect::new(
            text_x,
            content_rect.y + ((content_rect.height - label_style.line_height) * 0.5).round(),
            avail_w,
            label_style.line_height,
        );
        let ink = if bar.active && bar.status.is_none() { theme.palette.text } else { theme.palette.secondary_text };
        ctx.declare(text_rect)
            .text(text, label_style, ink, ctk_scene::TextAlign::Start)
            .text_truncate(ctk_scene::TextTruncate::Ellipsis)
            .max_lines(Some(1))
            .finish();
    }
}

#[derive(Clone, Copy)]
pub enum PanelHost {
    Floating { viewport: [f32; 2] },
    Embedded { parent: NodeId, grip: Option<Rect>, phone_sheet: bool },
}

#[allow(clippy::too_many_arguments)]
pub fn mount_panel<O: Copy + Eq + std::hash::Hash, A, I: Copy + Eq + Hash, K: Clone + Eq + Hash>(
    out: &mut PaintCtx<'_, LocalHit, O>, owner: O, mount: MountId, loc: &Localizer, theme: &CapyTheme, panel: &FloatingPanel<'_, I, K>, host: PanelHost, missing_images: &mut Vec<u64>,
) -> ctk::PartTable<OverlayPart<A, I>> {
    let dialog = match host {
        PanelHost::Floating { .. } => panel.id.node(),
        PanelHost::Embedded { parent, .. } => parent,
    };
    let m = &theme.metrics;
    let pane = PaneForms { side: panel.side.as_ref().map(|rail| &rail.form), rail: panel.side.as_ref().map(|rail| rail.width), rail_footer: panel.side.as_ref().and_then(|rail| rail.footer.as_ref()), form_head: panel.form_head.as_ref(), form: &panel.form, scroll: panel.scroll, pool: panel.pool, scroll_key: &panel.scroll_key,
        slider_key: panel.slider_key, scrollbars: panel.scrollbars, parent: dialog, stacked: panel.narrow, style: FormStyle::Panel, form_style: panel.form_style,
        page: Some(panel.page), rows: Some(m.motion.list()),
        rail_scroll: panel.rail_scroll.as_ref().map(|(view, key)| (*view, key)),
        strip: panel.strip.as_ref().map(|(view, key, offset)| (*view, key, *offset)),
        toggle_bar: None, end_inset: if panel.footer.buttons.is_empty() { panel.end_inset } else { 0.0 } };
    mount_panel_inner(out, owner, mount, theme, panel, host, true, |ctx, body_mount, content, style| {
        let mut pane = pane;
        if body_mount.toggle_folded {
            pane.toggle_bar = panel.toggle_bar.as_ref();
        }
        paint_page_body(ctx, body_mount.controls, &pane, content, loc, theme, style, missing_images);
    })
}

#[allow(clippy::too_many_arguments)]
pub fn mount_panel_with_body<O: Copy + Eq + std::hash::Hash, A, I: Copy + Eq + Hash, K: Clone + Eq + Hash, F>(
    out: &mut PaintCtx<'_, LocalHit, O>,
    owner: O,
    mount: MountId,
    theme: &CapyTheme,
    panel: &FloatingPanel<'_, I, K>,
    host: PanelHost,
    body: F,
) -> ctk::PartTable<OverlayPart<A, I>>
where
    F: FnOnce(&mut PaintCtx<'_, LocalHit, O>, &mut FloatingBodyMount<'_, O, A, I>, Rect, &DialogStyle),
{
    mount_panel_inner(out, owner, mount, theme, panel, host, false, body)
}

#[allow(clippy::too_many_arguments)]
fn mount_panel_inner<O: Copy + Eq + std::hash::Hash, A, I: Copy + Eq + Hash, K: Clone + Eq + Hash, F>(
    out: &mut PaintCtx<'_, LocalHit, O>,
    owner: O,
    mount: MountId,
    theme: &CapyTheme,
    panel: &FloatingPanel<'_, I, K>,
    host: PanelHost,
    allow_fold_toggle: bool,
    body: F,
) -> ctk::PartTable<OverlayPart<A, I>>
where
    F: FnOnce(&mut PaintCtx<'_, LocalHit, O>, &mut FloatingBodyMount<'_, O, A, I>, Rect, &DialogStyle),
{
    let mut controls = ChromeMount::new(owner, mount);
    let m = &theme.metrics;
    let (caption, heading) = (m.display.eyebrow, m.display.brush_name);
    let full_bleed = panel.is_full_bleed();
    let header_height = panel.header_height(theme);
    let drawer_header = FloatingPanel::<I, K>::drawer_header(theme);
    let header_edge = if drawer_header { panel.frame(theme, panel.bounds).inset } else { 0.0 };
    let [header_slot, footer_height] = panel.slots(theme);
    let layout = panel.frame(theme, panel.bounds).layout([header_slot, panel.bounds.height, footer_height]);
    let footer: Vec<_> = panel.footer.buttons.iter().map(|button| {
        let part = OverlayPart::Form(button.item);
        DialogResponse { label: button.label, class: button.class, node: part.node().expect("form parts have nodes"), hit: controls.hit(part), enabled: button.enabled }
    }).collect();
    let start_btn = panel.start.as_ref().map(|btn| {
        let part = OverlayPart::Form(btn.item);
        (btn, part.node().expect("form parts have nodes"), controls.tipped_hit(part, btn.label))
    });
    let phone_sheet = matches!(host, PanelHost::Embedded { phone_sheet: true, .. });
    let mut tool_rule_before = panel.tool_rule_before;
    let mut tools = Vec::with_capacity(panel.tools.len());
    for (raw_index, tool) in panel.tools.iter().enumerate() {
        if phone_sheet && tool.kind == PageButtonKind::Close {
            if let Some(rule) = &mut tool_rule_before && raw_index < *rule {
                *rule = rule.saturating_sub(1);
            }
            continue;
        }
        let part = OverlayPart::Form(tool.item);
        tools.push((tool, part.node().expect("form parts have nodes"), controls.hit(part)));
    }
    let draggable_grip = matches!(host, PanelHost::Floating { .. });
    let grip = draggable_grip.then(|| controls.hit(OverlayPart::Form(panel.grip)));
    let embedded_grip = match host {
        PanelHost::Embedded { grip: Some(rect), .. } => Some((rect, controls.hit(OverlayPart::Form(panel.grip)))),
        _ => None,
    };
    let title_button = panel.title_button.map(|button| {
        let (TitleButton::Rename(part) | TitleButton::Menu(part)) = button;
        let part = OverlayPart::<A, I>::Form(part);
        (button, part.node().expect("form parts have nodes"), controls.tipped_hit(part, panel.title_tooltip))
    });
    let title_hover = panel.title_button.is_none().then_some(panel.title_part).flatten().filter(|_| !panel.title_tooltip.is_empty())
        .map(|part| controls.tipped_hit(OverlayPart::Form(part), panel.title_tooltip));
    let name = panel.name.map(|(part, field)| (field, OverlayPart::<A, I>::Form(part).node().expect("form parts have nodes"), controls.hit(OverlayPart::Form(part))));
    let header_search = panel.search.map(|(part, field, placeholder)| {
        let overlay = OverlayPart::<A, I>::Form(part);
        (field, overlay.node().expect("form parts have nodes"), controls.hit(overlay), placeholder)
    });
    let search_clear = panel.search_clear.as_ref().map(|btn| {
        let part = OverlayPart::<A, I>::Form(btn.item);
        (btn, part.node().expect("form parts have nodes"), controls.tipped_hit(part, btn.label))
    });
    let stack_id = panel.id.node();
    let dialog = match host {
        PanelHost::Floating { .. } => stack_id,
        PanelHost::Embedded { parent, .. } => parent,
    };
    let initial = tools.last().map_or(dialog, |(_, node, _)| *node);
    let scrim = matches!(host, PanelHost::Floating { .. }).then(|| controls.hit(OverlayPart::DialogScrim));
    let card = match host {
        PanelHost::Floating { .. } => controls.hit(OverlayPart::DialogCard),
        PanelHost::Embedded { .. } => controls.hit(OverlayPart::EdgeSheetBody),
    };
    let mut body = Some(body);
    let name_error_anchor = std::cell::Cell::new(None::<(Rect, Rect)>);
    let mut paint_slot = |ctx: &mut PaintCtx<'_, LocalHit, O>, style: &DialogStyle, slot: DialogSlot, rect: Rect| match slot {
        DialogSlot::Header => {
            if !full_bleed
                && let Some(pad) = panel
                    .pad
                    .as_ref()
                    .filter(|_| FloatingPanel::<I, K>::pad_fits_in(theme, panel.bounds))
            {
                paint_floating_pad(
                    ctx,
                    theme,
                    FloatingPanel::<I, K>::pad_rect(theme, panel.bounds),
                    pad,
                );
            }
            let full = Rect::new(rect.x - header_edge, rect.y - header_edge, rect.width + 2.0 * header_edge, header_height);
            if let Some(grip) = grip {
                ctx.hit_unconditional(full, grip);
            }
            let [pad_top, pad_right, pad_bottom, pad_left] = m.form.panel_header_pad;
            let rect = if full_bleed || drawer_header {
                Rect::new(full.x + pad_left, full.y + pad_top, (full.width - pad_left - pad_right).max(0.0), (full.height - pad_top - pad_bottom).max(0.0))
            } else {
                let [inset_left, inset_right] = [m.form.panel_header_pad[3], m.form.panel_header_pad[1]].map(|pad| pad - m.spacing.lg);
                Rect::new(full.x + inset_left, full.y, (full.width - inset_left - inset_right).max(0.0), full.height)
            };
            let [side, button_radius] = match panel.id {
                a11y::FloatingPanelId::Calibration if !drawer_header => m.form.utility_button,
                a11y::FloatingPanelId::Calibration | a11y::FloatingPanelId::BrushSettings => m.form.panel_header_button,
            };
            let side = side.min(rect.height);
            let hit_side = if drawer_header { m.drawer.header_button_hit } else { side };
            let hit_h = hit_side.min(full.height);
            let slot_gap = if drawer_header { (side + m.spacing.xs - hit_side).max(0.0) } else { m.spacing.xs };
            let mut left = rect.x;
            if let Some((btn, node, hit)) = start_btn {
                let hit_r = if drawer_header {
                    Rect::new(left, full.y + (full.height - hit_h) * 0.5, hit_side, hit_h)
                } else {
                    Rect::new(left, rect.y + (rect.height - side) * 0.5, side, side)
                };
                let r = if drawer_header {
                    Rect::new(hit_r.x + (hit_r.width - side) * 0.5, hit_r.y + (hit_r.height - side) * 0.5, side, side)
                } else {
                    hit_r
                };
                let state = ctk::paint::MountedButton { hit, node, enabled: btn.enabled }
                    .bind(ctx, owner, if drawer_header { hit_r } else { r }, ctk::paint::ButtonParent::Node(dialog), || ctk::a11y::action_button(btn.label, if drawer_header { hit_r } else { r }));
                let icon = btn.icon.or(match btn.kind { PageButtonKind::Back => Some(m.icons.submenu_back), _ => None });
                let button = ctk::Button::new(btn.class, r).radius(button_radius).state(state.with(Interaction::DISABLED, !btn.enabled));
                match icon { Some(icon) => button.icon(icon).paint(ctx, theme), None => button.label(btn.label).paint(ctx, theme) };
                left = hit_r.max_x() + if drawer_header { slot_gap.max(bsh::BACK_GAP) } else { bsh::BACK_GAP };
            }
            let mut right = rect.max_x();
            let mut placed = Vec::with_capacity(tools.len());
            for index in (0..tools.len()).rev() {
                right -= hit_side;
                let hit_r = Rect::new(right, full.y + (full.height - hit_h) * 0.5, hit_side, hit_h);
                let r = if drawer_header {
                    Rect::new(hit_r.x + (hit_r.width - side) * 0.5, hit_r.y + (hit_r.height - side) * 0.5, side, side)
                } else {
                    Rect::new(right, rect.y + (rect.height - side) * 0.5, side, side)
                };
                let rule = (tool_rule_before == Some(index)).then(|| {
                    let rule_h = bsh::RULE_HEIGHT.min(rect.height);
                    let rule_x = right - bsh::RULE_MARGIN - 1.0;
                    right = rule_x - bsh::RULE_MARGIN;
                    Rect::new(rule_x, rect.y + ((rect.height - rule_h) * 0.5).round(), 1.0, rule_h)
                });
                if rule.is_none() { right -= slot_gap; }
                placed.push((hit_r, r, rule));
            }
            for ((tool, node, hit), (hit_r, r, rule)) in tools.iter().zip(placed.into_iter().rev()) {
                if let Some(rule) = rule { ctx.declare(rule).fill(theme.palette.border).finish(); }
                let target = if drawer_header { hit_r } else { r };
                let state = ctk::paint::MountedButton { hit: *hit, node: *node, enabled: tool.enabled }
                    .bind(ctx, owner, target, ctk::paint::ButtonParent::Node(dialog), || ctk::a11y::action_button(tool.label, target));
                let disabled = state.with(Interaction::DISABLED, !tool.enabled);
                if tool.kind == PageButtonKind::Close {
                    let diameter = m.form.close_diameter.min(r.width).min(r.height);
                    let close_r = Rect::new(r.x + (r.width - diameter) * 0.5, r.y + (r.height - diameter) * 0.5, diameter, diameter);
                    ctk::Button::new(CapyButton::WindowClose, close_r)
                        .state(disabled)
                        .icon(m.icons.window_close)
                        .paint(ctx, theme);
                } else {
                    let button = ctk::Button::new(tool.class, r).radius(button_radius).state(disabled);
                    match tool.icon { Some(icon) => button.icon(icon).paint(ctx, theme), None => button.label(tool.label).paint(ctx, theme) };
                }
            }
            let title_gap = if drawer_header { m.drawer.padding } else { m.spacing.md };
            let free = (right - left - title_gap).max(0.0);
            if let Some((field, node, hit, placeholder)) = header_search {
                let field_h = m.control_height.max(32.0).min(rect.height);
                let field_w = if search_clear.is_some() {
                    let extra_gap = if drawer_header { (m.drawer.padding - slot_gap).max(0.0) } else { m.spacing.xs };
                    (right - left - extra_gap).max(0.0)
                } else {
                    free
                };
                let field_rect = Rect::new(left, rect.y + (rect.height - field_h) * 0.5, field_w, field_h);
                let clear_side = search_clear.map_or(0.0, |_| field_h.min(field_rect.width));
                let mount = FieldMount { hit, node, owner, parent: dialog, rect: field_rect, clip: full };
                let state = mount.bind(ctx, Some(field), true);
                ctk::TextFieldView {
                    class: CapyTextInput::Field,
                    field,
                    rect: field_rect,
                    state,
                    placeholder: Some(placeholder),
                    invalid: false,
                }.paint_with_trailing(ctx, theme, clear_side);
                mount.declare(ctx, field, "", placeholder, false);
                if let Some((clear_btn, clear_node, clear_hit)) = search_clear && clear_side > 0.0 {
                    let clear_rect = Rect::new(field_rect.max_x() - clear_side, field_rect.y, clear_side, field_h);
                    let clear_hit_r = if drawer_header {
                        let w = clear_side.max(44.0).min(field_rect.width);
                        let h = field_h.max(44.0).min(full.height);
                        Rect::new(field_rect.max_x() - w, full.y + (full.height - h) * 0.5, w, h)
                    } else {
                        clear_rect
                    };
                    let clear_state = ctk::paint::MountedButton { hit: clear_hit, node: clear_node, enabled: clear_btn.enabled }
                        .bind(ctx, owner, clear_hit_r, ctk::paint::ButtonParent::Node(dialog), || ctk::a11y::action_button(clear_btn.label, clear_hit_r));
                    let visual_r = clear_rect.inset(ctk_scene::Edges::all(2.0));
                    ctk::Button::new(CapyButton::Standard, visual_r).radius(button_radius).state(clear_state).paint(ctx, theme);
                    let icon = clear_btn.icon.unwrap_or("layer-window-close-symbolic");
                    let icon_size = m.icon.sm.min(visual_r.width.min(visual_r.height));
                    let alpha = if clear_state.is_hovered() || clear_state.is_pressed() || clear_state.is_focus_visible() { 1.0 } else { 0.70 };
                    let icon_r = Rect::new(clear_rect.x + ((clear_rect.width - icon_size) * 0.5).round(), clear_rect.y + ((clear_rect.height - icon_size) * 0.5).round(), icon_size, icon_size);
                    ctx.declare(icon_r).icon_id(ctk_scene::IconId::intern(icon), theme.palette.text.with_alpha(theme.palette.text.0[3] * alpha), Some(icon_size)).finish();
                }
            } else {
                let has_eyebrow = !panel.eyebrow.is_empty();
                let drawer_title = (full_bleed || drawer_header) && !has_eyebrow;
                let heading = if drawer_title { m.drawer.title } else { heading };
                let title_x = if drawer_title { full.x + m.drawer.title_inset(panel.narrow) } else { left };
                let title_free = (right - title_x - title_gap).max(0.0);
                let fixed_title = !drawer_title && panel.id == a11y::FloatingPanelId::BrushSettings && !panel.narrow;
                let title_w = if fixed_title { title_free.min(bsh::TITLES_WIDTH) } else { title_free };
                let titles = Rect::new(title_x, rect.y + (rect.height - caption.line_height - heading.line_height) * 0.5,
                    title_w, caption.line_height);
                if has_eyebrow {
                    ctx.declare(titles).text(panel.eyebrow, caption, style.body_color, ctk_scene::TextAlign::Start).max_lines(Some(1)).finish();
                }
                let title_y = if has_eyebrow {
                    titles.max_y()
                } else {
                    rect.y + (rect.height - heading.line_height) * 0.5
                };
                let title = Rect::new(titles.x, title_y, titles.width, heading.line_height);
                match name {
                    Some((field, node, hit)) => {
                        let invalid = panel.name_error.is_some();
                        let field_rect = Rect::new(title.x, title.y - m.spacing.xs, title.width.min(280.0), heading.line_height + m.spacing.xs * 2.0);
                        let mount = FieldMount { hit, node, owner, parent: dialog, rect: field_rect, clip: rect };
                        let state = mount.bind(ctx, Some(field), true);
                        ctk::TextFieldView { class: CapyTextInput::Field, field, rect: field_rect, state, placeholder: None, invalid }.paint(ctx, theme);
                        if panel.name_error.is_some() {
                            name_error_anchor.set(Some((rect, field_rect)));
                        }
                        mount.declare(ctx, field, "", panel.title, invalid);
                    }
                    None if !panel.title.is_empty() => {
                        let width = ctx.measure_text(panel.title, heading, None).width.ceil().min(title.width);
                        match title_button {
                            Some((TitleButton::Menu(_), node, hit)) => {
                                let menu = ctk::MenuButtonCatalog::menu_button_style(theme, CapyMenuButton::Title, ctx.tone, Interaction::NONE).metrics;
                                let height = m.control_height.min(rect.height);
                                let natural = menu.natural_width(false, width, height);
                                let button = Rect::new(title.x - menu.pad_x, rect.y + (rect.height - height) * 0.5, natural.min(right - title.x + menu.pad_x), height);
                                let state = ctk::paint::MountedButton { hit, node, enabled: true }.bind(ctx, owner, button, ctk::paint::ButtonParent::Node(dialog), || {
                                    let mut described = ctk::a11y::action_button(panel.title, button);
                                    described.set_has_popup(accesskit::HasPopup::Menu);
                                    described
                                });
                                ctk::MenuButton { class: CapyMenuButton::Title, rect: button, icon: None, label: panel.title, state }.paint(ctx, theme);
                                return;
                            }
                            Some((TitleButton::Rename(_), node, hit)) => {
                                let target = Rect::new(title.x, title.y, width, title.height);
                                ctk::paint::MountedControl { hit, spec: ctk::paint::MountedFocus::Button.control(node, ctk_scene::CursorIcon::Text),
                                    shape: ctk::paint::MountedHitShape::Rect }.bind(ctx, owner, target, rect);
                                if ctx.declares_a11y() {
                                    ctx.a11y_owned(Some(dialog), node, owner, || ctk::a11y::action_button(panel.title, target));
                                }
                            }
                            None => if let Some(hit) = title_hover { ctx.hit(Rect::new(title.x, title.y, width, title.height), hit); },
                        }
                        ctx.declare(title).text(panel.title, heading, style.heading_color, ctk_scene::TextAlign::Start)
                            .text_truncate(ctk_scene::TextTruncate::Ellipsis).max_lines(Some(1)).finish();
                    }
                    None => {}
                }
            }
        }
        DialogSlot::Body => {
            let paint_inner = |ctx: &mut PaintCtx<'_, LocalHit, O>, controls: &mut ChromeMount<O, OverlayPart<A, I>>, body_rect: Rect, style: &DialogStyle, body: &mut Option<F>| {
                let show_pad = panel.pad.is_some()
                    && FloatingPanel::<I, K>::pad_fits_in(theme, panel.bounds);
                let after_pad = if full_bleed {
                    if let Some(pad) = panel.pad.as_ref().filter(|_| show_pad) {
                        let pad_inset_x = if m.drawer.tile_scale.is_some()
                            || (m.drawer.padding - crate::CAPY_METRICS.drawer.padding).abs() > f32::EPSILON
                        {
                            m.drawer.padding
                        } else {
                            12.0
                        };
                        let pad_area = Rect::new(
                            body_rect.x + pad_inset_x,
                            body_rect.y,
                            (body_rect.width - pad_inset_x * 2.0).max(0.0),
                            FloatingPanel::<I, K>::pad_strip_height(theme),
                        );
                        paint_floating_pad(ctx, theme, pad_area, pad);
                        if let Some(bar) = panel.toggle_bar.as_ref() {
                            paint_floating_pad_toggle(ctx, controls, dialog, theme, pad_area, bar);
                        }
                        let next_y = pad_area.max_y() + 10.0;
                        Rect::new(body_rect.x, next_y, body_rect.width, (body_rect.max_y() - next_y).max(0.0))
                    } else {
                        body_rect
                    }
                } else {
                    body_rect
                };
                let fallback_toggle = (!show_pad).then_some(panel.toggle_bar.as_ref()).flatten();
                let bar_h = floating_toggle_bar_height(theme);
                let min_pin_height = if allow_fold_toggle {
                    FloatingPanel::<I, K>::TOGGLE_FOLD_BODY_MIN + bar_h + 1.0
                } else {
                    bar_h + 1.0
                };
                let pin_toggle = fallback_toggle.is_some()
                    && (after_pad.height >= min_pin_height
                        || (allow_fold_toggle
                            && after_pad.height >= bar_h + 1.0
                            && after_pad.height < FloatingPanel::<I, K>::TOGGLE_FOLD_BODY_MIN));
                let content_rect = if pin_toggle && let Some(bar) = fallback_toggle {
                    let bar_rect = Rect::new(after_pad.x, after_pad.y, after_pad.width, bar_h);
                    paint_floating_toggle_bar(ctx, controls, dialog, theme, bar_rect, bar);
                    let rule_y = bar_rect.max_y();
                    ctx.declare(Rect::new(after_pad.x, rule_y, after_pad.width, 1.0)).fill(theme.palette.sidebar_border).finish();
                    Rect::new(after_pad.x, rule_y + 1.0, after_pad.width, (after_pad.max_y() - rule_y - 1.0).max(0.0))
                } else {
                    after_pad
                };
                if let Some(paint_body) = body.take() {
                    let mut body_mount = FloatingBodyMount {
                        controls,
                        dialog,
                        toggle_folded: fallback_toggle.is_some() && !pin_toggle,
                    };
                    paint_body(ctx, &mut body_mount, content_rect, style);
                }
            };
            match panel.stack {
                Some(page) => {
                    let bottom = if panel.footer.buttons.is_empty() { style.radius } else { 0.0 };
                    ctk::PageStack {
                        stack: hash_key(("floating-panel", stack_id.0)),
                        page,
                        swipe: ctk::PageSwipe::Rest,
                        look: ctk::StackLook::Slide { vertical: false, radii: Radii::new(0.0, 0.0, bottom, bottom) },
                        pool: panel.pool,
                        key: panel.slider_key,
                    }.paint(ctx, &style.motion, layout.body, |ctx, _| {
                        paint_inner(ctx, &mut controls, layout.body, style, &mut body);
                    })
                }
                None => paint_inner(ctx, &mut controls, layout.body, style, &mut body),
            }
        }
        DialogSlot::Footer => DialogFooter { responses: &footer, lead: panel.footer.lead, gap: m.spacing.md, dialog, owner }.paint(ctx, theme, style, rect),
    };
    let paint_adornments = |ctx: &mut PaintCtx<'_, LocalHit, O>| {
        if let (Some(error), Some((header_rect, field_rect))) = (panel.name_error, name_error_anchor.get()) {
            let err_style = m.typography.caption;
            let max_w = (header_rect.width - (field_rect.x - header_rect.x)).clamp(160.0, 300.0);
            let measured = ctx.measure_text(error, err_style, Some((max_w - 16.0).max(40.0)));
            let pill = Rect::new(field_rect.x, field_rect.max_y() + 4.0, (measured.width.ceil() + 16.0).min(max_w), measured.height.ceil() + 8.0);
            let radius = m.form.name_error_radius;
            ctx.box_shadows(pill, Radii::uniform(radius), &[
                BoxShadow { color: theme.palette.shadow.with_alpha(0.18), offset: [0.0, 1.0], blur: 5.0, spread: 0.0 },
            ]);
            ctx.declare(pill).radii(Radii::uniform(radius)).fill(theme.palette.card)
                .border(ctk::Border::new(theme.palette.destructive, 1.0)).finish();
            ctx.declare(Rect::new(pill.x + 8.0, pill.y + 4.0, (pill.width - 16.0).max(0.0), measured.height.ceil()))
                .text(error, err_style, theme.palette.destructive, ctk_scene::TextAlign::Start).max_lines(None).finish();
        }
    };
    let class = if panel.narrow && matches!(host, PanelHost::Embedded { .. }) { CapyDialog::FloatingSheet } else { CapyDialog::Floating };
    match host {
        PanelHost::Floating { viewport } => {
            DialogSurface {
                class, viewport, layout, role: Role::Dialog, author: "floating-panel", label: panel.title, description: "",
                parent: a11y::ROOT_NODE_ID, dialog, initial_focus: initial, modal: panel.modal,
                scrim: scrim.expect("floating panel scrim"), card, owner, motion: panel.motion,
            }.paint_with_adornment(out, theme, paint_slot, |ctx, _| paint_adornments(ctx));
            out.set_base_rect(panel.bounds, false);
        }
        PanelHost::Embedded { .. } => {
            let style = theme.dialog_style(class, out.tone, Interaction::NONE);
            let body_region = out.hit_unconditional_shaped(panel.bounds, ctk_scene::ShapeKind::Squircle, Radii::ZERO, ctk_scene::CursorIcon::Default, card);
            out.stamp_owner(owner);
            out.with_hit_parent(Some(body_region), |out| {
                if let Some((grip_rect, grip_hit)) = embedded_grip {
                    for shape in [layout.header, grip_rect] {
                        out.hit_unconditional_cursor(shape, ctk_scene::CursorIcon::Grab, grip_hit);
                        out.stamp_owner(owner);
                    }
                }
                paint_slot(out, &style, DialogSlot::Header, layout.header);
                paint_slot(out, &style, DialogSlot::Body, layout.body);
                if !footer.is_empty() && !layout.footer.is_empty() {
                    paint_slot(out, &style, DialogSlot::Footer, layout.footer);
                }
                paint_adornments(out);
            });
            out.stamp_owner(owner);
        }
    }
    controls.parts
}

fn paint_progress<O: Copy + Eq + std::hash::Hash, A, I: Hash, K>(
    out: &mut PaintCtx<'_, LocalHit, O>, controls: &mut ChromeMount<O, OverlayPart<A, I>>,
    dialog: &ProgressDialog<'_>, view: &DialogView<'_, I, K>, theme: &CapyTheme,
) {
    let viewport = view.viewport;
    let style = theme.dialog_style(CapyDialog::Alert, out.tone, Interaction::NONE);
    let responses: Vec<_> = dialog.cancel.iter().map(|(label, job)| {
        let part = OverlayPart::ProgressCancel { job: *job };
        DialogResponse { label, class: alert_response(CapyButton::Standard), node: part.node().expect("cancel has a node"), hit: controls.hit(part), enabled: true }
    }).collect();
    let owner = controls.owner;
    let spacing = alert_spacing(theme, viewport);
    let content = AlertContent { heading: "", body: "", responses: &responses, gap: ALERT_RESPONSE_GAP, stacked: false, spacing, dialog: a11y::PROGRESS_DIALOG_NODE_ID, owner };
    let bar = Progress::height(theme, out.tone);
    let heights = [0.0, bar, content.heights(out, &style, 0.0, true)[2]];
    let frame = presented_frame(view.presentation, viewport, layer_ui::floating_dialog_width(viewport[0], 360.0), spacing.inset, 0.0, |_| heights);
    DialogSurface {
        class: CapyDialog::Alert, viewport, layout: frame.layout(heights), role: Role::AlertDialog, author: "progress-dialog",
        label: &dialog.progress.title, description: "", parent: a11y::ROOT_NODE_ID, dialog: a11y::PROGRESS_DIALOG_NODE_ID,
        initial_focus: responses.first().map_or(a11y::PROGRESS_DIALOG_NODE_ID, |r| r.node), modal: true,
        scrim: controls.hit(OverlayPart::DialogScrim), card: controls.hit(OverlayPart::DialogCard), owner,
        motion: view.motion(a11y::PROGRESS_DIALOG_NODE_ID, view.presentation),
    }.paint(out, theme, |ctx, style, slot, rect| match slot {
        DialogSlot::Body => dialog.progress.paint(ctx, theme, rect, [a11y::PROGRESS_DIALOG_NODE_ID, a11y::PROGRESS_NODE_ID]),
        _ => content.paint(ctx, theme, style, slot, rect),
    });
}

fn reg_overlay<A, I: Hash>(
    parts: &mut ctk::PartTable<OverlayPart<A, I>>,
    mount: MountId,
    part: OverlayPart<A, I>,
) -> LocalHit {
    parts.register_hit(mount, part.part_key(), part)
}

fn reg_overlay_tipped<A, I: Hash>(
    parts: &mut ctk::PartTable<OverlayPart<A, I>>,
    mount: MountId,
    part: OverlayPart<A, I>,
    tip: &str,
) -> LocalHit {
    let key = part.part_key();
    let hit = parts.register_hit(mount, key, part);
    parts.declare_tip(&key, tip);
    hit
}

fn resolve_alert_prompt(prompt: &AlertPrompt, loc: &Localizer) -> (String, String, NodeId, Vec<(String, CapyButton)>) {
    match prompt {
        AlertPrompt::CloseConfirm { heading, kept, .. } => {
            let spec = layer_ui::new_document_spec(loc);
            let save = loc.text(MessageId::COMMON_SAVE);
            let body = if *kept { loc.text(MessageId::DOCUMENTS_DISCARDED_DESCRIPTION) } else { spec.unsaved_description };
            (
                heading.clone(),
                body.to_string(),
                a11y::CLOSE_CONFIRM_DIALOG_NODE_ID,
                vec![
                    (spec.cancel.to_string(), CapyButton::Standard),
                    (spec.discard.to_string(), CapyButton::Destructive),
                    (save.to_string(), CapyButton::Accent),
                ],
            )
        }
        AlertPrompt::Window(question) => {
            let copy = layer_ui::bootstrap_view(loc);
            let (heading, detail, cancel, proceed) = match &question.asks {
                WindowAsk::Save { heading, several } => (heading.clone(), String::new(), loc.text(MessageId::COMMON_CANCEL),
                    (loc.text(if *several { MessageId::GALLERY_SAVE_ALL } else { MessageId::COMMON_SAVE }), CapyButton::Accent)),
                WindowAsk::Workspace => (copy.recovery.workspace_not_saved.to_string(), copy.recovery.close_save_failed.to_string(), copy.common.keep_open,
                    (copy.recovery.close_without_saving, CapyButton::Destructive)),
            };
            (heading, detail, a11y::WINDOW_QUESTION_DIALOG_NODE_ID, vec![(cancel.to_string(), CapyButton::Standard), (proceed.0.to_string(), proceed.1)])
        }
        AlertPrompt::SessionRecovery(session) => {
            let copy = layer_ui::bootstrap_view(loc);
            let labels = prompt.responses::<(), ()>().iter().enumerate().filter_map(|(index, part)| {
                let OverlayPart::SessionRecoveryAction { choice, .. } = part else { return None };
                let label = match (choice, &session.offer) {
                    (RestoreChoice::Later, _) => &copy.recovery.later,
                    (RestoreChoice::Discard, RecoveryOffer::Drawing(_)) => &copy.recovery.discard_unsaved,
                    (RestoreChoice::Discard, RecoveryOffer::SetAside) => &copy.recovery.discard,
                    (RestoreChoice::Retry, _) => &copy.recovery.retry,
                    (RestoreChoice::Copy, _) => &copy.recovery.open_copy,
                };
                let class = match choice {
                    RestoreChoice::Discard => CapyButton::Destructive,
                    RestoreChoice::Retry | RestoreChoice::Copy if index == prompt.default_response() => CapyButton::Accent,
                    _ => CapyButton::Standard,
                };
                Some((label.to_string(), class))
            }).collect();
            let detail = match &session.offer {
                RecoveryOffer::Drawing(cause) => cause.explanation(loc),
                RecoveryOffer::SetAside => copy.recovery.list_unreadable.to_string(),
            };
            (copy.recovery.title.to_string(), detail, a11y::SESSION_RECOVERY_DIALOG_NODE_ID, labels)
        }
    }
}

#[derive(Clone, Copy)]
struct AlertColumns { responses: f32, heights: [f32; 2] }

impl AlertColumns {
    fn fitting<O: Copy + Eq + Hash>(
        out: &PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, style: &DialogStyle, content: &AlertContent<'_, CapyButton, O>, [narrow, wide]: [f32; 2], room: f32,
    ) -> Option<Self> {
        let [message, _, footer] = content.heights(out, style, narrow, false);
        if !content.stacked || message + footer <= room + 0.5 { return None; }
        let responses = content.widths(out, theme, style).responses.into_iter().fold(0.0, f32::max);
        let [message_beside, _, _] = content.heights(out, style, (wide - responses - content.spacing.inset).max(1.0), false);
        let columns = Self { responses, heights: [message_beside, footer - content.spacing.before_responses] };
        (columns.height() < message + footer).then_some(columns)
    }
    fn height(self) -> f32 { self.heights[0].max(self.heights[1]) }
    fn slots(self, area: Rect, spacing: &AlertSpacing) -> [Rect; 2] {
        let [message, responses] = self.heights.map(|height| area.y + (area.height - height) * 0.5);
        [
            Rect::new(area.x, message, area.width - self.responses - spacing.inset, self.heights[0]),
            Rect::new(area.max_x() - self.responses, responses - spacing.before_responses, self.responses, self.heights[1] + spacing.before_responses),
        ]
    }
}

fn paint_alert<O: Copy + Eq + std::hash::Hash, A, I: Hash, K>(
    out: &mut PaintCtx<'_, LocalHit, O>, controls: &mut ChromeMount<O, OverlayPart<A, I>>,
    prompt: &AlertPrompt, view: &DialogView<'_, I, K>, loc: &Localizer, theme: &CapyTheme,
) {
    let (heading, body, dialog, labels) = resolve_alert_prompt(prompt, loc);
    let responses: Vec<_> = prompt.responses::<A, I>().into_iter().zip(&labels).map(|(part, (label, class))| {
        let node = part.node().expect("alert responses have accessible nodes");
        DialogResponse { label: label.as_str(), class: alert_response(*class), hit: controls.hit(part), node, enabled: true }
    }).collect();
    let viewport = view.viewport;
    let style = theme.dialog_style(CapyDialog::Alert, out.tone, Interaction::NONE);
    let owner = controls.owner;
    let spacing = alert_spacing(theme, viewport);
    let mut content = AlertContent { heading: &heading, body: &body, responses: &responses, gap: ALERT_RESPONSE_GAP, stacked: false, spacing, dialog, owner };
    let widths = content.widths(out, theme, &style);
    let padding = spacing.inset * 2.0;
    let metrics = AlertMetrics {
        minimum: widths.responses.iter().copied().fold(0.0, f32::max) + padding,
        natural: widths.heading.max(widths.body) + padding,
        heading: widths.heading + padding,
        responses: widths.responses,
    };
    let alert = layer_ui::alert_dialog_layout(viewport, &metrics, theme.metrics.typography.body.size / layer_ui::UI_TEXT_PX, false);
    content.stacked = alert.stacked;
    let frame = presented_frame(view.presentation, viewport, alert.width, spacing.inset, 0.0,
        |width| content.heights(out, &style, width, false));
    let wide = (metrics.natural + metrics.minimum - spacing.inset).min(view.presentation.visible().width - PhoneLayout::SHEET_EDGE_GAP * 2.0);
    let layout = match AlertColumns::fitting(out, theme, &style, &content, [frame.content_width(), wide - padding], frame.area.height - padding) {
        None => frame.layout(content.heights(out, &style, frame.content_width(), false)),
        Some(columns) => {
            let heights = [columns.height(), 0.0, 0.0];
            let layout = presented_frame(view.presentation, viewport, wide, spacing.inset, 0.0, |_| heights).layout(heights);
            let [header, footer] = columns.slots(layout.header, &spacing);
            ctk::DialogLayout { header, footer, ..layout }
        }
    };
    DialogSurface {
        class: CapyDialog::Alert, viewport, layout, role: Role::AlertDialog, author: "", label: &heading, description: &body,
        parent: a11y::ROOT_NODE_ID, dialog, initial_focus: responses[prompt.default_response()].node, modal: true,
        scrim: controls.hit(OverlayPart::DialogScrim), card: controls.hit(OverlayPart::DialogCard), owner,
        motion: view.motion(dialog, view.presentation),
    }.paint(out, theme, |ctx, style, slot, rect| content.paint(ctx, theme, style, slot, rect));
}

fn paint_canvas_bar<O: Copy + Eq + std::hash::Hash, A, I: Hash>(
    out: &mut PaintCtx<'_, LocalHit, O>, controls: &mut ChromeMount<O, OverlayPart<A, I>>,
    bar: &CanvasBarView, view: &CanvasOverlayView<'_>, bind: impl Fn(CanvasBarContext, CanvasBarTarget<'_>, bool) -> OverlayPart<A, I>,
) -> Option<(Rect, Option<Rect>)> {
    let (owner, loc, theme) = (controls.owner, view.loc, view.theme);
    let layout = view.presentation.filter(|p| p.context == bar.context)?.layout?;
    let bar_rect = bounds_to_rect(layout.bounds);
    if bar_rect.is_empty() { return None; }
    let more = view.has_more.then(|| loc.text(MessageId::COMMON_MORE));
    let specs = canvas_bar_controls(bar, layout.items, more.as_deref());
    if specs.is_empty() { return None; }
    let caption = bar.label.as_deref().map(|label| if layout.items == 0 { label.into() } else {
        fitted_canvas_bar_caption(theme, label, bar_rect.width - measure_canvas_action_bar(theme, None, &specs)[0])
    });

    let declare = out.declares_a11y();
    let mut bar_children = if declare { Vec::with_capacity(specs.len()) } else { Vec::new() };
    let mut bar_a11y_bounds = Rect::ZERO;
    let mut more_rect = None;
    paint_canvas_action_bar(out, theme, bar_rect, caption.as_deref(), &specs, |out, idx, r| {
        let entry = &specs[idx];
        if matches!(entry.target, CanvasBarTarget::Menu(CanvasBarMenuId::More)) {
            more_rect = Some(r);
        }
        let expanded = match entry.target { CanvasBarTarget::Menu(id) => Some(view.open_menu == Some(id)), _ => None };
        let part = bind(bar.context, entry.target, entry.enabled);
        let key = part.part_key();
        let steer = matches!(entry.target, CanvasBarTarget::Menu(CanvasBarMenuId::More))
            .then_some(ctk_scene::SteerTarget::keep(layer_ui::steer_bar_strip(layer_ui::CanvasBarSlot::Command)));
        let st = out.with_steer(steer, |out| controls.button(part, entry.enabled)
            .bind(out, owner, r, ButtonParent::Children(&mut bar_children), || {
                let author = match entry.target {
                    CanvasBarTarget::Command(command) => format!("canvas-bar-{}", a11y::command_id_slug(command)),
                    CanvasBarTarget::Segment { group, index, .. } => format!("canvas-bar-choice-{group}-{index}"),
                    CanvasBarTarget::Menu(CanvasBarMenuId::Named(menu)) => format!("canvas-bar-menu-{}", menu.id()),
                    CanvasBarTarget::Menu(CanvasBarMenuId::Choice(id)) => format!("canvas-bar-choice-{id}"),
                    CanvasBarTarget::Menu(CanvasBarMenuId::Property(id)) => format!("canvas-bar-property-{id}"),
                    CanvasBarTarget::Menu(CanvasBarMenuId::More) => "canvas-bar-more".into(),
                };
                let mut node = labeled_node(Role::Button, author, entry.name, Some(r));
                if let Some(reason) = entry.disabled_reason { node.set_description(reason); }
                if let Some(checked) = entry.checked { node.set_toggled(toggled(checked)); }
                if let Some(expanded) = expanded {
                    node.set_has_popup(accesskit::HasPopup::Menu);
                    node.set_expanded(expanded);
                }
                bar_a11y_bounds = ctk::a11y::union_non_empty(bar_a11y_bounds, r);
                node
            }));
        (st.with(Interaction::SELECTED, expanded == Some(true)), key)
    });
    if !bar_children.is_empty() {
        let bar_label = loc.text(MessageId::NATIVE_COLOR_CANVAS_ACTIONS);
        out.a11y_owned(Some(a11y::WORKSPACE_CONTAINER_NODE_ID), a11y::CANVAS_ACTION_BAR_NODE_ID, owner, || {
            container_node(Role::Toolbar, "canvas-action-bar", bar_label.as_ref(), ak_rect(bar_a11y_bounds), bar_children)
        });
    }
    Some((bar_rect, more_rect))
}

const PHONE_SEARCH_ROW_GAP: f32 = 2.0;

enum SearchHostMode {
    Floating { viewport: [f32; 2], visible: Bounds, placed: Rect, transform: TransformId },
    Embedded { viewport: [f32; 2], rect: Rect, compact_rows: bool, retiring: bool },
}

#[allow(clippy::too_many_arguments)]
fn paint_command_search_with_mode<O: Copy + Eq + std::hash::Hash, A, I: Hash, K: Clone + Eq + Hash>(
    out: &mut PaintCtx<'_, LocalHit, O>,
    parts: &mut ctk::PartTable<OverlayPart<A, I>>,
    owner: O,
    mount: MountId,
    paint: &CommandSearchPaint<'_, K>,
    loc: &Localizer,
    theme: &CapyTheme,
    mode: SearchHostMode,
) {
    let search = paint.view;
    let dialog_theme;
    let (theme, viewport, frame, transform, row_gap) = match mode {
        SearchHostMode::Floating { viewport, placed, transform, .. } => {
            dialog_theme = theme.for_drawer(Some(layer_ui::DrawerScale::ONE));
            let d = &dialog_theme.metrics.drawer;
            let frame = DialogFrame { area: placed, width: placed.width, align: DialogAlign::Top, inset: d.padding, gap: d.set_row_gap };
            (&dialog_theme, viewport, frame, transform, d.set_row_gap)
        }
        SearchHostMode::Embedded { viewport, rect, .. } => (
            theme,
            viewport,
            DialogFrame {
                area: rect,
                width: rect.width,
                align: DialogAlign::Top,
                inset: theme.metrics.drawer.padding,
                gap: COMMAND_SEARCH_STYLE.gap as f32,
            },
            TransformId::ROOT,
            PHONE_SEARCH_ROW_GAP,
        ),
    };
    let default_in = loc.text(MessageId::NATIVE_SEARCH_SEARCH_COMMANDS);
    let input_label = search.parameter.as_ref().map_or(default_in.as_ref(), |p| p.label.as_str());
    let enter_value = loc.text(MessageId::NATIVE_SEARCH_ENTER_VALUE);
    let placeholder = if search.parameter.is_some() { enter_value.as_ref() } else { default_in.as_ref() };
    let (title, close, results, no_matches) = (
        loc.text(MessageId::NATIVE_SEARCH_TITLE), loc.text(MessageId::NATIVE_SEARCH_CLOSE_SEARCH),
        loc.text(MessageId::COMMANDS_COMMANDS), loc.text(MessageId::NATIVE_SEARCH_NO_MATCHES),
    );
    let show_results = search.parameter.is_none();
    let target = if !show_results { None } else if search.results.is_empty() { Some(no_matches.as_ref()) } else { search.target().map(|target| target.label.as_str()) };
    let announcement = target.into_iter().chain([search.detail.as_str()]).filter(|text| !text.is_empty()).collect::<Vec<_>>().join(". ");
    let mut dialog = SearchDialog {
        class: CapyDialog::Search,
        viewport,
        frame,
        row_h: if matches!(mode, SearchHostMode::Embedded { compact_rows: true, .. }) {
            layer_ui::DrawerScale::ONE.row_height()
        } else {
            theme.metrics.drawer.set_row_height
        },
        row_gap,
        field_class: if matches!(mode, SearchHostMode::Floating { .. }) { CapyTextInput::CommandBar } else { CapyTextInput::Field },
        state: paint.state,
        results: SearchResultsScroll {
            pool: paint.pool, key: paint.scroll_key.clone(), class: CapyClass, scrollbars: paint.scrollbars,
            hit: reg_overlay(parts, mount, OverlayPart::DialogBody(paint.state.results().key())),
        },
        unit: search.parameter.as_ref().and_then(|p| p.parameter.as_ref()).map_or("", |p| p.numeric.unit.as_str()),
        detail: &search.detail,
        empty: no_matches.as_ref(),
        dialog_title: title.as_ref(),
        input_label,
        placeholder,
        close_label: close.as_ref(),
        results_label: results.as_ref(),
        announcement: &announcement,
        selected: search.selected,
        show_results,
        result_count: search.results.len(),
        scrim: reg_overlay(parts, mount, OverlayPart::DialogScrim),
        card: reg_overlay(parts, mount, OverlayPart::DialogCard),
        input_hit: reg_overlay(parts, mount, OverlayPart::CommandSearchInput),
        close_hit: matches!(mode, SearchHostMode::Floating { .. })
            .then(|| reg_overlay(parts, mount, OverlayPart::CommandSearchClose)),
        owner,
        transform,
        ids: SearchDialogIds {
            parent: a11y::DRAWING_WORKSPACE_ROOT_NODE_ID,
            dialog: a11y::COMMAND_BAR_NODE_ID,
            input: a11y::COMMAND_SEARCH_NODE_ID,
            close: a11y::COMMAND_SEARCH_CLOSE_NODE_ID,
            results: a11y::COMMAND_RESULTS_NODE_ID,
            dialog_author: "command-bar",
            input_author: "command-search",
            close_author: "command-search-close",
            results_author: "command-results",
            result_prefix: "command-result-",
        },
    };
    if let SearchHostMode::Floating { visible, .. } = mode {
        let (area, margin) = (dialog.frame.area, theme.metrics.drawer.padding);
        dialog.frame.area.height = (area.height - margin).max(0.0);
        let lift = dialog.layout_for(out, theme, layer_ui::COMMAND_SEARCH_RESULT_LIMIT, 1).body_overflow
            .min(area.y - COMMAND_SEARCH_STYLE.top_min as f32).max(0.0);
        dialog.frame.area = Rect::new(area.x, area.y - lift, area.width, (area.height - margin).max(0.0) + lift);
        let card = dialog.layout(out, theme).card;
        let reserve = dialog.layout_for(out, theme, if show_results { layer_ui::COMMAND_SEARCH_RESULT_LIMIT } else { 0 }, 1).card;
        let natural = Rect::new(card.x, card.y, card.width, card.height.max(reserve.height));
        let fitted = bounds_to_rect(layer_ui::fit_floating_bounds(rect_to_bounds(natural), viewport, visible));
        if fitted != natural {
            dialog.frame.area = fitted;
        }
    }
    let mut make_result = |index: usize| {
        let cmd = &search.results[index];
        let part = OverlayPart::CommandSearchResult(cmd.id.clone());
        let node = part.node().unwrap();
        SearchResult {
            label: cmd.label.as_str(),
            location: cmd.location.as_str(),
            shortcut: cmd.shortcut.as_str(),
            description: cmd.disabled_reason.as_deref().unwrap_or(&cmd.description),
            checked: cmd.selected,
            enabled: cmd.enabled,
            hit: reg_overlay(parts, mount, part),
            node,
        }
    };
    match mode {
        SearchHostMode::Floating { .. } => dialog.paint(out, theme, make_result),
        SearchHostMode::Embedded { retiring: false, .. } => {
            let _ = dialog.paint_embedded(out, theme, make_result);
        }
        SearchHostMode::Embedded { retiring: true, .. } => {
            let layout = dialog.layout(out, theme);
            let style = theme.dialog_style(CapyDialog::Search, out.tone, Interaction::default());
            dialog.paint_body(out, theme, &style, layout, &mut make_result);
        }
    }
}

fn paint_command_search<O: Copy + Eq + std::hash::Hash, A, I: Hash, K: Clone + Eq + Hash>(
    out: &mut PaintCtx<'_, LocalHit, O>, controls: &mut ChromeMount<O, OverlayPart<A, I>>,
    search: &CommandSearchPaint<'_, K>, view: &DialogView<'_, I, K>, loc: &Localizer, theme: &CapyTheme,
) {
    let placed = bounds_to_rect(COMMAND_SEARCH_STYLE.placement(view.viewport, view.area, false));
    let owner = controls.owner;
    let mount = controls.id;
    paint_command_search_with_mode(
        out,
        &mut controls.parts,
        owner,
        mount,
        search,
        loc,
        theme,
        SearchHostMode::Floating {
            viewport: view.viewport,
            visible: view.presentation.visible(),
            placed,
            transform: (view.transforms)(a11y::COMMAND_BAR_NODE_ID),
        },
    );
}

#[allow(clippy::too_many_arguments)]
pub fn paint_command_search_body<O: Copy + Eq + std::hash::Hash, A, I: Hash, K: Clone + Eq + Hash>(
    out: &mut PaintCtx<'_, LocalHit, O>,
    parts: &mut ctk::PartTable<OverlayPart<A, I>>,
    owner: O,
    mount: MountId,
    viewport: [f32; 2],
    rect: Rect,
    search: &CommandSearchPaint<'_, K>,
    loc: &Localizer,
    theme: &CapyTheme,
    compact_rows: bool,
    retiring: bool,
) {
    if rect.is_empty() {
        return;
    }
    paint_command_search_with_mode(
        out,
        parts,
        owner,
        mount,
        search,
        loc,
        theme,
        SearchHostMode::Embedded { viewport, rect, compact_rows, retiring },
    );
}

#[allow(clippy::too_many_arguments)]
pub fn mount_edge_sheet_filter_footer<O: Copy + Eq + Hash, A, I: Hash>(
    out: &mut PaintCtx<'_, LocalHit, O>,
    parts: &mut ctk::PartTable<OverlayPart<A, I>>,
    owner: O,
    mount: MountId,
    theme: &CapyTheme,
    footer: Rect,
    bar: &CanvasBarView,
    open_menu: Option<CanvasBarMenuId>,
    parent: NodeId,
    bind: impl Fn(CanvasBarContext, CanvasBarTarget<'_>, bool) -> Option<OverlayPart<A, I>>,
) {
    mount_edge_sheet_filter_footer_controls(
        out,
        owner,
        theme,
        footer,
        bar,
        open_menu,
        ButtonParent::Node(parent),
        "edge-sheet-filter-footer",
        |context, target, enabled| {
            let part = bind(context, target, enabled)?;
            let node = part.node().expect("filter footer part node");
            Some((reg_overlay(parts, mount, part), node))
        },
    );
}

#[allow(clippy::too_many_arguments)]
pub fn paint_page_form_scroll<O: Copy + Eq + Hash, A, I: Copy + Eq + Hash, K: Clone + Eq + Hash>(
    out: &mut PaintCtx<'_, LocalHit, O>,
    parts: &mut ctk::PartTable<OverlayPart<A, I>>,
    owner: O,
    mount: MountId,
    dialog: NodeId,
    page: &PageDialog<'_, I, K>,
    body_rect: Rect,
    form_height: f32,
    loc: &Localizer,
    theme: &CapyTheme,
    missing_images: &mut Vec<u64>,
) {
    let scroll_hit = reg_overlay(parts, mount, OverlayPart::DialogBody(page.scroll.key()));
    let area = DialogScrollArea {
        pool: page.pool,
        key: page.scroll_key.clone(),
        class: CapyClass,
        viewport: body_rect,
        content_height: form_height,
        scrollbars: page.scrollbars,
    };
    let mut bind = |part: FormPart<I>, tip: &str| {
        let ov = OverlayPart::Form(part);
        let node = ov.node().expect("form parts have nodes");
        (reg_overlay_tipped(parts, mount, ov, tip), node)
    };
    let (pool, slider_key) = (page.pool, page.slider_key);
    let mut thumb = |ctx: &mut PaintCtx<'_, LocalHit, O>, part: FormPart<I>, track: Rect, fill: f32| {
        ctx.slider_thumb(pool, slider_key(hash_key(part)), track, false, fill)
    };
    page.scroll.paint(out, theme, area, scroll_hit, |ctx, r| {
        page.form.paint(
            ctx,
            theme,
            r,
            page.style,
            &mut FormBinding {
                owner,
                parent: dialog,
                clip: body_rect,
                bind: &mut bind,
                thumb: &mut thumb,
                rows: None,
                strip: None,
                loc,
                missing_images: Some(missing_images),
                top_fade: false,
            },
        );
    });
}

fn page_alert_responses<'a, A, I: Copy + Hash, K>(
    parts: &mut ctk::PartTable<OverlayPart<A, I>>,
    mount: MountId,
    page: &'a PageDialog<'a, I, K>,
) -> Vec<DialogResponse<'a, CapyButton>> {
    page.start
        .iter()
        .chain(&page.end)
        .chain(&page.footer.buttons)
        .map(|button| {
            let part = OverlayPart::Form(button.item);
            let node = part.node().expect("form parts have nodes");
            DialogResponse {
                label: button.label,
                class: alert_response(button.class),
                node,
                hit: reg_overlay(parts, mount, part),
                enabled: button.enabled,
            }
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn prepare_sheet_alert<'a, O: Copy + Eq + Hash>(
    out: &mut PaintCtx<'_, LocalHit, O>,
    owner: O,
    viewport: [f32; 2],
    theme: &CapyTheme,
    class: CapyDialog,
    dialog: NodeId,
    heading: &'a str,
    body: &'a str,
    responses: &'a [DialogResponse<'a, CapyButton>],
    natural_width: f32,
    prefer_wide: bool,
) -> (DialogStyle, AlertSpacing, AlertContent<'a, CapyButton, O>) {
    let style = theme.dialog_style(class, out.tone, Interaction::default());
    let spacing = alert_spacing(theme, viewport);
    let mut content = AlertContent {
        heading,
        body,
        responses,
        gap: ALERT_RESPONSE_GAP,
        stacked: false,
        spacing,
        dialog,
        owner,
    };
    let widths = content.widths(out, theme, &style);
    let pad = spacing.inset * 2.0;
    let metrics = AlertMetrics {
        minimum: widths.responses.iter().copied().fold(0.0, f32::max) + pad,
        natural: widths.heading.max(widths.body).max(natural_width) + pad,
        heading: widths.heading + pad,
        responses: widths.responses,
    };
    content.stacked = layer_ui::alert_dialog_layout(
        viewport,
        &metrics,
        theme.metrics.typography.body.size / layer_ui::UI_TEXT_PX,
        prefer_wide,
    )
    .stacked;
    (style, spacing, content)
}

#[allow(clippy::too_many_arguments)]
fn paint_alert_slot_rects<O: Copy + Eq + Hash, A, I: Hash>(
    out: &mut PaintCtx<'_, LocalHit, O>,
    parts: &mut ctk::PartTable<OverlayPart<A, I>>,
    theme: &CapyTheme,
    style: &DialogStyle,
    content: &AlertContent<'_, CapyButton, O>,
    area: Rect,
    inset: f32,
    has_body: bool,
    measured_slots: Option<(f32, [f32; 2])>,
    header_grip: Option<LocalHit>,
    paint_body: impl FnOnce(&mut PaintCtx<'_, LocalHit, O>, &mut ctk::PartTable<OverlayPart<A, I>>, Rect),
) {
    let inner = area.inset(Edges::all(inset));
    let width = inner.width.max(40.0);
    let [h_msg, h_foot] = match measured_slots {
        Some((measured_w, slots)) if (width - measured_w).abs() <= 0.5 => slots,
        _ => {
            let [h_msg, _, h_foot] = content.heights(out, style, width, has_body);
            [h_msg, h_foot]
        }
    };
    let header_r = Rect::new(inner.x, inner.y, inner.width, h_msg);
    if let Some(grip) = header_grip
        && !header_r.is_empty()
    {
        out.hit_unconditional(header_r, grip);
    }
    let footer_r = Rect::new(inner.x, (inner.max_y() - h_foot).max(header_r.max_y()), inner.width, h_foot);
    let body_r = Rect::new(inner.x, header_r.max_y(), inner.width, (footer_r.y - header_r.max_y()).max(0.0));
    if header_r.height > 0.0 {
        content.paint(out, theme, style, DialogSlot::Header, header_r);
    }
    if body_r.height > 0.0 && has_body {
        paint_body(out, parts, body_r);
    }
    if footer_r.height > 0.0 {
        content.paint(out, theme, style, DialogSlot::Footer, footer_r);
    }
}

struct SheetAlertFrameSpec<'a> {
    dialog: NodeId,
    author: &'a str,
    heading: &'a str,
    body: &'a str,
    responses: &'a [DialogResponse<'a, CapyButton>],
    initial: NodeId,
    prefer_wide: bool,
    body_height: f32,
    has_body: bool,
}

#[allow(clippy::too_many_arguments)]
fn paint_gripless_alert_sheet<O: Copy + Eq + Hash, A, I: Hash>(
    out: &mut PaintCtx<'_, LocalHit, O>,
    parts: &mut ctk::PartTable<OverlayPart<A, I>>,
    owner: O,
    mount: MountId,
    phone: &PhoneLayout,
    theme: &CapyTheme,
    spec: &SheetAlertFrameSpec<'_>,
    paint_body: impl FnOnce(&mut PaintCtx<'_, LocalHit, O>, &mut ctk::PartTable<OverlayPart<A, I>>, Rect),
) {
    let (style, spacing, mut content) = prepare_sheet_alert(
        out,
        owner,
        phone.viewport,
        theme,
        CapyDialog::Alert,
        spec.dialog,
        spec.heading,
        spec.body,
        spec.responses,
        0.0,
        spec.prefer_wide,
    );
    let policy = phone.sheet_policy(PhoneSheetKind::Alert, None, false);
    let [inner_w, wide] = [false, true].map(|fill| alert_inner_width(phone.viewport, &policy, fill, spacing.inset));
    content.stacked |= layer_ui::alert_responses_stacked(&content.widths(out, theme, &style).responses, ALERT_RESPONSE_GAP, inner_w);
    let [msg_h, _, foot_h] = content.heights(out, &style, inner_w, spec.has_body);
    let edges = spacing.inset * 2.0 + policy.layout.content_padding[1] + policy.layout.content_padding[3];
    let room = phone.viewport[1] - PhoneLayout::SHEET_EDGE_GAP * 2.0 - edges;
    let columns = (!spec.has_body).then(|| AlertColumns::fitting(out, theme, &style, &content, [inner_w, wide], room)).flatten();
    let content_h = columns.map_or(msg_h + spec.body_height + foot_h, AlertColumns::height) + spacing.inset * 2.0;
    let sample = EdgeSheetSample::for_alert(phone.viewport, &policy, columns.is_some(), content_h, theme);
    let full = Rect::from_size(phone.viewport);
    out.declare(full).fill(theme.palette.scrim).finish();
    out.hit_unconditional(full, reg_overlay(parts, mount, OverlayPart::DialogScrim));
    let card_hit = reg_overlay(parts, mount, OverlayPart::DialogCard);
    paint_edge_sheet(out, theme, &sample, ctk::SurfaceSlot(0), None, GlassMode::CanvasBlur, |out, local| {
        out.hit_unconditional(local.surface_rect(), card_hit);
        out.with_modal_focus(
            ctk::ModalFocus { scope: ctk::FocusScopeId::modal(spec.dialog), initial: spec.initial },
            |out| {
                if let Some(columns) = columns {
                    let area = local.fixed_content_rect().inset(Edges::all(spacing.inset));
                    for (slot, rect) in [DialogSlot::Header, DialogSlot::Footer].into_iter().zip(columns.slots(area, &spacing)) {
                        content.paint(out, theme, &style, slot, rect);
                    }
                    return;
                }
                paint_alert_slot_rects(
                    out,
                    parts,
                    theme,
                    &style,
                    &content,
                    local.fixed_content_rect(),
                    spacing.inset,
                    spec.has_body,
                    Some((inner_w, [msg_h, foot_h])),
                    None,
                    paint_body,
                );
            },
        );
    });
    out.a11y_owned(Some(a11y::ROOT_NODE_ID), spec.dialog, owner, || {
        let mut node = container_node(
            Role::AlertDialog,
            spec.author,
            spec.heading,
            ak_rect(sample.visible_rect),
            Vec::new(),
        );
        node.set_modal();
        if !spec.body.is_empty() {
            node.set_description(spec.body);
        }
        node
    });
    out.set_base_rect(full, false);
}

#[allow(clippy::too_many_arguments)]
pub fn paint_alert_prompt_sheet<O: Copy + Eq + Hash, A, I: Hash>(
    out: &mut PaintCtx<'_, LocalHit, O>,
    parts: &mut ctk::PartTable<OverlayPart<A, I>>,
    owner: O,
    mount: MountId,
    phone: &PhoneLayout,
    loc: &Localizer,
    theme: &CapyTheme,
    prompt: &AlertPrompt,
) {
    let (heading, body, dialog, labels) = resolve_alert_prompt(prompt, loc);
    let responses: Vec<_> = prompt
        .responses::<A, I>()
        .into_iter()
        .zip(&labels)
        .map(|(part, (label, class))| {
            let node = part.node().expect("alert node");
            DialogResponse {
                label: label.as_str(),
                class: alert_response(*class),
                node,
                hit: reg_overlay(parts, mount, part),
                enabled: true,
            }
        })
        .collect();
    let initial = responses.get(prompt.default_response()).map_or(dialog, |r| r.node);
    paint_gripless_alert_sheet(
        out,
        parts,
        owner,
        mount,
        phone,
        theme,
        &SheetAlertFrameSpec {
            dialog,
            author: "",
            heading: &heading,
            body: &body,
            responses: &responses,
            initial,
            prefer_wide: false,
            body_height: 0.0,
            has_body: false,
        },
        |_, _, _| {},
    );
}

#[allow(clippy::too_many_arguments)]
pub fn paint_progress_sheet<O: Copy + Eq + Hash, A, I: Hash>(
    out: &mut PaintCtx<'_, LocalHit, O>,
    parts: &mut ctk::PartTable<OverlayPart<A, I>>,
    owner: O,
    mount: MountId,
    phone: &PhoneLayout,
    theme: &CapyTheme,
    progress: &ProgressDialog<'_>,
) {
    let responses: Vec<_> = progress
        .cancel
        .iter()
        .map(|(label, job)| {
            let part = OverlayPart::ProgressCancel { job: *job };
            DialogResponse {
                label,
                class: alert_response(CapyButton::Standard),
                node: part.node().expect("cancel node"),
                hit: reg_overlay(parts, mount, part),
                enabled: true,
            }
        })
        .collect();
    let dialog = a11y::PROGRESS_DIALOG_NODE_ID;
    let bar_h = Progress::height(theme, out.tone);
    paint_gripless_alert_sheet(
        out,
        parts,
        owner,
        mount,
        phone,
        theme,
        &SheetAlertFrameSpec {
            dialog,
            author: "progress-dialog",
            heading: &progress.progress.title,
            body: "",
            responses: &responses,
            initial: responses.first().map_or(dialog, |r| r.node),
            prefer_wide: false,
            body_height: bar_h,
            has_body: true,
        },
        |out, _, rect| {
            progress.progress.paint(out, theme, rect, [dialog, a11y::PROGRESS_NODE_ID]);
        },
    );
}

#[allow(clippy::too_many_arguments)]
pub fn paint_page_alert_sheet<O: Copy + Eq + Hash, A, I: Copy + Eq + Hash, K: Clone + Eq + Hash>(
    out: &mut PaintCtx<'_, LocalHit, O>,
    parts: &mut ctk::PartTable<OverlayPart<A, I>>,
    owner: O,
    mount: MountId,
    phone: &PhoneLayout,
    loc: &Localizer,
    theme: &CapyTheme,
    layer: usize,
    page: &PageDialog<'_, I, K>,
    missing_images: &mut Vec<u64>,
) {
    let dialog = a11y::page_dialog_node(layer);
    let responses = page_alert_responses(parts, mount, page);
    let own = &responses[..usize::from(page.start.is_some()) + usize::from(page.end.is_some())];
    let initial = own
        .iter()
        .rev()
        .find(|r| r.enabled && r.class != CapyButton::Destructive)
        .or(responses.first())
        .map_or(dialog, |r| r.node);
    let spacing = alert_spacing(theme, phone.viewport);
    let policy = phone.sheet_policy(PhoneSheetKind::Alert, None, false);
    let inner_w = alert_inner_width(phone.viewport, &policy, false, spacing.inset);
    let has_child = !page.form.blocks.is_empty();
    let form_h = if has_child { page.form.height(out, theme, inner_w, page.style) } else { 0.0 };
    paint_gripless_alert_sheet(
        out,
        parts,
        owner,
        mount,
        phone,
        theme,
        &SheetAlertFrameSpec {
            dialog,
            author: "page-dialog",
            heading: page.title,
            body: "",
            responses: &responses,
            initial,
            prefer_wide: matches!(page.intent.frame, layer_ui::DialogFrame::Alert { prefer_wide: true }),
            body_height: form_h,
            has_body: has_child,
        },
        |out, parts, rect| {
            paint_page_form_scroll(
                out,
                parts,
                owner,
                mount,
                dialog,
                page,
                rect,
                form_h,
                loc,
                theme,
                missing_images,
            );
        },
    );
}

#[derive(Clone, Copy, Debug)]
pub struct MeasuredCanvasPanel {
    pub extent: f32,
    style: DialogStyle,
    spacing: AlertSpacing,
    stacked: bool,
    has_child: bool,
    inner_width: f32,
    form_height: f32,
    slot_heights: [f32; 2],
}

pub fn measure_canvas_panel<O: Copy + Eq + Hash, I: Copy + Eq + Hash, K>(
    out: &mut PaintCtx<'_, LocalHit, O>,
    owner: O,
    phone: &PhoneLayout,
    policy: &PhoneSheetPolicy,
    theme: &CapyTheme,
    page: &PageDialog<'_, I, K>,
) -> MeasuredCanvasPanel {
    let style = theme.dialog_style(CapyDialog::Sheet, out.tone, Interaction::default());
    let spacing = alert_spacing(theme, phone.viewport);
    let probe_mount = MountId::new(ctk::WidgetId::next(), ctk::MountGeneration::INITIAL);
    let responses: Vec<_> = page
        .start
        .iter()
        .chain(&page.end)
        .chain(&page.footer.buttons)
        .map(|button| DialogResponse {
            label: button.label,
            class: alert_response(button.class),
            node: a11y::page_dialog_node(0),
            hit: LocalHit::probe(probe_mount, 0),
            enabled: button.enabled,
        })
        .collect();
    let mut content = AlertContent {
        heading: page.title,
        body: "",
        responses: &responses,
        gap: ALERT_RESPONSE_GAP,
        stacked: false,
        spacing,
        dialog: a11y::page_dialog_node(0),
        owner,
    };
    let widths = content.widths(out, theme, &style);
    let pad = spacing.inset * 2.0;
    let natural_form_w = page.form.natural_width(out, theme, page.style);
    let metrics = AlertMetrics {
        minimum: widths.responses.iter().copied().fold(0.0, f32::max) + pad,
        natural: widths.heading.max(natural_form_w) + pad,
        heading: widths.heading + pad,
        responses: widths.responses,
    };
    let stacked = layer_ui::alert_dialog_layout(
        phone.viewport,
        &metrics,
        theme.metrics.typography.body.size / layer_ui::UI_TEXT_PX,
        false,
    )
    .stacked;
    content.stacked = stacked;
    let inner_width = sheet_inner_width(policy, spacing.inset);
    let has_child = !page.form.blocks.is_empty();
    let [msg_h, _, foot_h] = content.heights(out, &style, inner_width, has_child);
    let form_height = if has_child { page.form.height(out, theme, inner_width, page.style) } else { 0.0 };
    let content_w = metrics.natural.max(metrics.minimum);
    let content_h = msg_h + form_height + foot_h + pad;
    let extent = sheet_natural_extent(policy, content_w, content_h, 0.0, theme);
    MeasuredCanvasPanel {
        extent,
        style,
        spacing,
        stacked,
        has_child,
        inner_width,
        form_height,
        slot_heights: [msg_h, foot_h],
    }
}

pub fn measure_canvas_panel_extent<O: Copy + Eq + Hash, I: Copy + Eq + Hash, K>(
    out: &mut PaintCtx<'_, LocalHit, O>,
    owner: O,
    phone: &PhoneLayout,
    policy: &PhoneSheetPolicy,
    theme: &CapyTheme,
    page: &PageDialog<'_, I, K>,
) -> f32 {
    measure_canvas_panel(out, owner, phone, policy, theme, page).extent
}

#[allow(clippy::too_many_arguments)]
pub fn paint_canvas_panel_body<O: Copy + Eq + Hash, A, I: Copy + Eq + Hash, K: Clone + Eq + Hash>(
    out: &mut PaintCtx<'_, LocalHit, O>,
    parts: &mut ctk::PartTable<OverlayPart<A, I>>,
    owner: O,
    mount: MountId,
    loc: &Localizer,
    theme: &CapyTheme,
    dialog: NodeId,
    page: &PageDialog<'_, I, K>,
    measured: &MeasuredCanvasPanel,
    body_rect: Rect,
    header_grip: Option<LocalHit>,
    missing_images: &mut Vec<u64>,
) {
    let responses = page_alert_responses(parts, mount, page);
    let content = AlertContent {
        heading: page.title,
        body: "",
        responses: &responses,
        gap: ALERT_RESPONSE_GAP,
        stacked: measured.stacked,
        spacing: measured.spacing,
        dialog,
        owner,
    };
    let inner_w = (body_rect.width - measured.spacing.inset * 2.0).max(40.0);
    let form_h = if !measured.has_child {
        0.0
    } else if (inner_w - measured.inner_width).abs() <= 0.5 {
        measured.form_height
    } else {
        page.form.height(out, theme, inner_w, page.style)
    };
    paint_alert_slot_rects(
        out,
        parts,
        theme,
        &measured.style,
        &content,
        body_rect,
        measured.spacing.inset,
        measured.has_child,
        Some((measured.inner_width, measured.slot_heights)),
        header_grip,
        |out, parts, rect| {
            paint_page_form_scroll(
                out,
                parts,
                owner,
                mount,
                dialog,
                page,
                rect,
                form_h,
                loc,
                theme,
                missing_images,
            );
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use layer_ui::{
        CanvasBarItem, CanvasBarKind, CanvasBarPlacement, CommandId, CommandState, ToolOption,
        UiLanguage,
    };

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

    #[test]
    fn edge_sheet_filter_footer_disables_absent_actions_instead_of_substituting_undo() {
        let theme = CapyTheme::dark_default();
        let bar = CanvasBarView {
            context: CanvasBarContext { generation: 3, kind: CanvasBarKind::Settings },
            key: None,
            mode: layer_ui::BarMode::Trial,
            resettable: false,
            label: Some("Blur".to_owned()),
            items: vec![CanvasBarItem::plain(
                ToolOption::Choice {
                    id: "filter-scope",
                    label: std::sync::Arc::from("Scope"),
                    segmented: false,
                    labeled: false,
                    columns: None,
                    beside: None,
                    before: None,
                    heading: None,
                    reset: None,
                    items: vec![layer_ui::ToolSetItem {
                        label: std::sync::Arc::from("Layer"),
                        icon: "",
                        tooltip: Some(std::sync::Arc::from("Layer")),
                        selected: true,
                        enabled: true,
                        disabled_reason: None,
                        action: layer_ui::UiAction::Invoke { command: CommandId::DrawingBrush },
                        tap_action: None,
                        preview: None,
                        changed: false,
                    }],
                },
                std::sync::Arc::from("Layer"),
            )],
            entries: Vec::new(),
            completion: vec![{
                let mut item = CanvasBarItem::plain(
                    ToolOption::Action {
                        state: CommandState {
                            id: CommandId::Crop,
                            checkable: false,
                            icon: Some("window-close-symbolic"),
                            label: std::sync::Arc::from("Cancel"),
                            enabled: true,
                            disabled_reason: None,
                            selected: false,
                            shortcut: String::new(),
                            tooltip: "Cancel".to_owned(),
                            bindings: Vec::new(),
                        },
                        checkable: false,
                        menu: None,
                    },
                    std::sync::Arc::from(""),
                );
                item.icon = Some("window-close-symbolic");
                item.icon_only = true;
                item
            }],
            placement: CanvasBarPlacement::BottomEdge,
            anchor: None,
        };
        let mount = MountId::new(ctk::WidgetId::next(), ctk::MountGeneration::INITIAL);
        let mut parts: ctk::PartTable<OverlayPart<CommandId, ()>> = ctk::PartTable::new();
        let mut comps = ctk::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(Probe(Some(|ctx: &mut PaintCtx<'_, LocalHit, u8>| {
            mount_edge_sheet_filter_footer(
                ctx,
                &mut parts,
                0,
                mount,
                &theme,
                Rect::new(8.0, 700.0, 374.0, 48.0),
                &bar,
                None,
                a11y::page_dialog_node(0),
                |context, target, enabled| match target {
                    CanvasBarTarget::Menu(id) => Some(OverlayPart::CanvasBarMenu {
                        key: hash_key(("test-menu", id)),
                        context,
                        id,
                        enabled,
                    }),
                    CanvasBarTarget::Command(_) | CanvasBarTarget::Segment { .. } => None,
                },
            );
        })));
        let mut assembly = ctk::SceneAssembly::new(ctk_scene::TransformTree::new(), [390.0, 844.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        let mut target = assembly.splice_target();
        comps.build_scene(&(), [390.0, 844.0], 1.0, &mut target);

        assert!(parts.find_hit(mount, |p| matches!(p, OverlayPart::CanvasBarMenu { id: CanvasBarMenuId::Choice("filter-scope"), .. })).is_some());
        assert!(parts.find_hit(mount, |p| matches!(p, OverlayPart::CanvasBarAction { action: CommandId::Undo, .. })).is_none());
        assert!(parts.find_hit(mount, |p| matches!(p, OverlayPart::CanvasBarAction { .. })).is_none());
        let _ = Localizer::shared(UiLanguage::English);
    }

    #[test]
    fn brush_name_error_pill_paints_after_body_in_floating_and_embedded_hosts_without_changing_focus_order() {
        let vp = [1200.0, 800.0];
        let bounds = Rect::new(100.0, 80.0, 420.0, 460.0);
        let err_text = "Name already exists";
        let body_fill = ctk_scene::Color::rgba(0.25, 0.5, 0.75, 1.0);
        let mount = MountId::new(ctk::WidgetId::next(), ctk::MountGeneration::INITIAL);

        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            for floating in [true, false] {
                let run = |error: Option<&str>| {
                    let pool = StableTransformPool::<u64>::default();
                    let scroll = ScrollView::new(ctk::ScrollAreaKey(1));
                    let scrollbars = ctk::ScrollbarReveal::default();
                    let mut field = ctk::TextField::new(ctk::TextFieldKind::Text);
                    field.open("Ink", 14.0, 1.0);
                    let mut comps = ctk::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
                    comps.push(Probe(Some(|ctx: &mut PaintCtx<'_, LocalHit, u8>| {
                        let panel = FloatingPanel {
                            id: a11y::FloatingPanelId::BrushSettings,
                            bounds,
                            narrow: false,
                            modal: floating,
                            start: None,
                            eyebrow: "Brush",
                            title: "Ink",
                            title_tooltip: "",
                            title_part: None,
                            name: Some((FormPart { item: 1u8, target: crate::components::form::FormTarget::Field }, &field)),
                            name_error: error,
                            title_button: None,
                            search: None,
                            search_clear: None,
                            grip: FormPart { item: 2u8, target: crate::components::form::FormTarget::Activate },
                            tools: vec![PageButton {
                                item: FormPart { item: 3u8, target: crate::components::form::FormTarget::Activate },
                                label: "Close",
                                icon: None,
                                class: CapyButton::Header,
                                kind: PageButtonKind::Close,
                                enabled: true,
                            }],
                            tool_rule_before: None,
                            side: None,
                            form: Form { blocks: Vec::new() },
                            form_head: None, form_style: FormStyle::Panel,
                            scroll: &scroll,
                            rail_scroll: None,
                            strip: None,
                            pool: &pool,
                            scroll_key: 1u64,
                            slider_key: |k| k,
                            scrollbars: &scrollbars,
                            pad: None,
                            toggle_bar: None,
                            motion: DialogMotion {
                                transform: ctk_scene::TransformId::ROOT,
                                present: ctk::Presented::Floating,
                                pull: None,
                            },
                            page: DialogPage {
                                key: 0,
                                direction: std::cmp::Ordering::Equal,
                                transform: ctk_scene::TransformId::ROOT,
                            },
                            stack: None,
                            end_inset: 0.0,
                            footer: PanelFooter {
                                buttons: vec![PageButton {
                                    item: FormPart { item: 4u8, target: crate::components::form::FormTarget::Activate },
                                    label: "Done",
                                    icon: None,
                                    class: CapyButton::Accent,
                                    kind: PageButtonKind::Text,
                                    enabled: true,
                                }],
                                lead: 0,
                            },
                        };
                        let host = if floating {
                            PanelHost::Floating { viewport: vp }
                        } else {
                            PanelHost::Embedded { parent: a11y::ROOT_NODE_ID, grip: None, phone_sheet: false }
                        };
                        let _ = mount_panel_with_body::<u8, u8, u8, u64, _>(
                            ctx, 0, mount, &theme, &panel, host,
                            |ctx, body_mount, content, _| {
                                ctx.declare(content).fill(body_fill).finish();
                                let (hit, node) = body_mount.form_hit(
                                    FormPart { item: 5u8, target: crate::components::form::FormTarget::Activate },
                                    "Body action",
                                );
                                let btn = Rect::new(content.x + 8.0, content.y + 8.0, 80.0, 28.0);
                                let _ = ctk::paint::MountedButton { hit, node, enabled: true }.bind(
                                    ctx, body_mount.owner(), btn, ctk::paint::ButtonParent::Node(body_mount.dialog()),
                                    || ctk::a11y::action_button("Body action", btn),
                                );
                            },
                        );
                    })));
                    let mut asm = ctk::SceneAssembly::new(ctk_scene::TransformTree::new(), vp, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
                    let mut target = asm.splice_target();
                    comps.build_scene(&(), vp, 1.0, &mut target);
                    let focus_nodes: Vec<_> = comps.focus().entries().iter().map(|e| e.node).collect();
                    (asm.list.commands, focus_nodes)
                };

                let (cmds, focus_with_err) = run(Some(err_text));
                let (_, focus_without_err) = run(None);
                assert_eq!(focus_with_err, focus_without_err, "floating={floating}: error adornment must preserve focus order");
                assert!(focus_with_err.len() >= 3, "floating={floating}: header, body, and footer focus entries must register");

                let body_idx = cmds.iter().position(|cmd| matches!(cmd, ctk_scene::DrawCmd::QuadSdf { fill, .. } if *fill == body_fill.0))
                    .expect("body fill quad");
                let footer_idx = cmds.iter().position(|cmd| matches!(cmd, ctk_scene::DrawCmd::TextRun(run) if run.text.as_ref() == "Done"))
                    .expect("footer text");
                let pill_quad = cmds.iter().enumerate().find_map(|(i, cmd)| match cmd {
                    ctk_scene::DrawCmd::QuadSdf { rect, fill, border_color, border_width, .. }
                        if *fill == theme.palette.card.0 && *border_color == theme.palette.destructive.0 && *border_width == 1.0 => Some((i, *rect)),
                    _ => None,
                }).expect("error pill quad");
                let pill_text_idx = cmds.iter().position(|cmd| matches!(cmd, ctk_scene::DrawCmd::TextRun(run) if run.text.as_ref() == err_text))
                    .expect("error pill text");
                let body_rect = match cmds[body_idx] { ctk_scene::DrawCmd::QuadSdf { rect, .. } => rect, _ => unreachable!() };
                assert!(pill_quad.1.max_y() > body_rect.y, "floating={floating}: error pill protrudes over body");
                assert!(pill_quad.0 > body_idx && pill_quad.0 > footer_idx, "floating={floating}: error pill quad ({}) must paint after body ({body_idx}) and footer ({footer_idx})", pill_quad.0);
                assert!(pill_text_idx > pill_quad.0, "floating={floating}: error pill text must paint above its pill");
            }
        }
    }

    #[test]
    fn dialog_surface_border_paints_above_sidebar_fill_in_high_contrast() {
        let vp = [1200.0, 800.0];
        let loc = Localizer::shared(UiLanguage::English);
        let mount = MountId::new(ctk::WidgetId::next(), ctk::MountGeneration::INITIAL);
        for base in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            let theme = base.with_high_contrast(true);
            let pool = StableTransformPool::<u64>::default();
            let scroll = ScrollView::new(ctk::ScrollAreaKey(9));
            let scrollbars = ctk::ScrollbarReveal::default();
            let mut comps = ctk::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            comps.push(Probe(Some(|ctx: &mut PaintCtx<'_, LocalHit, u8>| {
                let page = PageDialog {
                    intent: layer_ui::DialogIntent::editor(None),
                    presentation: layer_ui::DialogPresentation::Floating(layer_ui::Bounds { x: 0.0, y: 0.0, width: vp[0], height: vp[1] }),
                    class: CapyDialog::Modal,
                    name: "Settings",
                    title: "General",
                    subtitle: None,
                    style: FormStyle::Preferences,
                    natural: [780.0, 520.0],
                    height: PageHeight::Natural,
                    start: None,
                    end: None,
                    side: Some(PageSidebar {
                        kind: PaneKind::Sidebar,
                        title: "Settings",
                        start: None,
                        bar: None,
                        form: Form { blocks: Vec::new() },
                    }),
                    form: Form { blocks: Vec::new() },
                    footer: PageFooter {
                        lead: Form { blocks: Vec::new() },
                        buttons: Vec::new(),
                    },
                    scroll: &scroll,
                    pool: &pool,
                    scroll_key: 9u64,
                    slider_key: |k| k,
                    scrollbars: &scrollbars,
                    page: DialogPage {
                        key: 1,
                        direction: std::cmp::Ordering::Equal,
                        transform: ctk_scene::TransformId::ROOT,
                    },
                    stack: None,
                };
                let transforms = |_| ctk_scene::TransformId::ROOT;
                let mut missing = Vec::new();
                let _ = mount_dialogs::<u8, u8, u8, u64>(
                    ctx,
                    0,
                    mount,
                    &loc,
                    &theme,
                    DialogView {
                        area: layer_ui::Bounds { x: 0.0, y: 0.0, width: vp[0], height: vp[1] },
                        viewport: vp,
                        presentation: layer_ui::DialogPresentation::Floating(layer_ui::Bounds { x: 0.0, y: 0.0, width: vp[0], height: vp[1] }),
                        notice: None,
                        error: None,
                        workspace: None,
                        search: None,
                        alert: None,
                        pages: vec![page],
                        progress: None,
                        transforms: &transforms,
                    },
                    &mut missing,
                );
            })));
            let mut asm = ctk::SceneAssembly::new(ctk_scene::TransformTree::new(), vp, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
            let mut target = asm.splice_target();
            comps.build_scene(&(), vp, 1.0, &mut target);

            let dialog_border = ctk::DialogCatalog::dialog_style(&theme, CapyDialog::Modal, ctk::SurfaceTone::Opaque, Interaction::NONE).surface_border;
            assert!(dialog_border.width > 0.0, "high-contrast modal dialog has a border");
            let sidebar_idx = asm.list.commands.iter().position(|cmd| matches!(
                cmd,
                ctk_scene::DrawCmd::QuadSdf { fill, .. } if *fill == theme.palette.sidebar.0
            )).expect("opaque sidebar fill");
            let border_idx = asm.list.commands.iter().rposition(|cmd| matches!(
                cmd,
                ctk_scene::DrawCmd::QuadSdf { border_width, border_color, .. }
                    if (*border_width - dialog_border.width).abs() < 1e-3 && *border_color == dialog_border.color.0
            )).expect("high-contrast dialog surface border");
            assert!(
                border_idx > sidebar_idx,
                "dark={}: dialog surface border ({border_idx}) must paint after opaque sidebar fill ({sidebar_idx})",
                theme.palette.dark,
            );
        }
    }

    #[test]
    fn phone_sheet_embedded_floating_panel_omits_close_tools_while_floating_keeps_them() {
        let vp = [411.0, 891.0];
        let bounds = Rect::new(8.0, 380.0, 395.0, 503.0);
        let mount = MountId::new(ctk::WidgetId::next(), ctk::MountGeneration::INITIAL);
        let theme = CapyTheme::dark_default().for_phone_sheet_scale(layer_ui::PhoneSheetScale::Plain);
        for (host, expect_close) in [
            (PanelHost::Embedded { parent: a11y::ROOT_NODE_ID, grip: None, phone_sheet: true }, false),
            (PanelHost::Embedded { parent: a11y::ROOT_NODE_ID, grip: None, phone_sheet: false }, true),
            (PanelHost::Floating { viewport: vp }, true),
        ] {
            let pool = StableTransformPool::<u64>::default();
            let scroll = ScrollView::new(ctk::ScrollAreaKey(12));
            let scrollbars = ctk::ScrollbarReveal::default();
            let mut comps = ctk::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            let mut parts_out = None;
            comps.push(Probe(Some(|ctx: &mut PaintCtx<'_, LocalHit, u8>| {
                let panel = FloatingPanel {
                    id: a11y::FloatingPanelId::Calibration,
                    bounds,
                    narrow: true,
                    modal: false,
                    start: None,
                    eyebrow: "",
                    title: "Pen Pressure",
                    title_tooltip: "",
                    title_part: None,
                    name: None,
                    name_error: None,
                    title_button: None,
                    search: None,
                    search_clear: None,
                    grip: FormPart { item: 1u8, target: crate::components::form::FormTarget::Activate },
                    tools: vec![
                        PageButton {
                            item: FormPart { item: 2u8, target: crate::components::form::FormTarget::Activate },
                            label: "More",
                            icon: Some("layer-more-symbolic"),
                            class: CapyButton::Standard,
                            kind: PageButtonKind::Text,
                            enabled: true,
                        },
                        PageButton {
                            item: FormPart { item: 3u8, target: crate::components::form::FormTarget::Activate },
                            label: "Close",
                            icon: Some("layer-window-close-symbolic"),
                            class: CapyButton::Standard,
                            kind: PageButtonKind::Close,
                            enabled: true,
                        },
                    ],
                    tool_rule_before: None,
                    side: None,
                    form: Form { blocks: Vec::new() },
                    form_head: None, form_style: FormStyle::Panel,
                    scroll: &scroll,
                    rail_scroll: None,
                    strip: None,
                    pool: &pool,
                    scroll_key: 12u64,
                    slider_key: |k| k,
                    scrollbars: &scrollbars,
                    pad: None,
                    toggle_bar: None,
                    motion: DialogMotion { transform: ctk_scene::TransformId::ROOT, present: ctk::Presented::Panel, pull: None },
                    page: DialogPage { key: 0, direction: std::cmp::Ordering::Equal, transform: ctk_scene::TransformId::ROOT },
                    stack: None,
                    end_inset: 0.0,
                    footer: PanelFooter { buttons: Vec::new(), lead: 0 },
                };
                parts_out = Some(mount_panel_with_body::<u8, u8, u8, u64, _>(
                    ctx, 0, mount, &theme, &panel, host, |_, _, _, _| {},
                ));
            })));
            let mut asm = ctk::SceneAssembly::new(ctk_scene::TransformTree::new(), vp, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
            let mut target = asm.splice_target();
            comps.build_scene(&(), vp, 1.0, &mut target);
            let parts = parts_out.unwrap();
            let has_close_part = parts.find_hit(mount, |p| matches!(p, OverlayPart::Form(FormPart { item: 3u8, .. }))).is_some();
            let has_more_part = parts.find_hit(mount, |p| matches!(p, OverlayPart::Form(FormPart { item: 2u8, .. }))).is_some();
            let has_close_icon = asm.list.commands.iter().any(|cmd| matches!(
                cmd,
                ctk_scene::DrawCmd::Icon { icon, .. } if icon.as_str().contains("window-close")
            ));
            assert!(has_more_part);
            assert_eq!(has_close_part, expect_close);
            assert_eq!(has_close_icon, expect_close);
        }
    }

    #[test]
    fn presented_frame_lifts_and_shrinks_floating_dialogs_above_keyboard() {
        let vp = [1210.0, 834.0];
        let full = layer_ui::Bounds { x: 0.0, y: 0.0, width: vp[0], height: vp[1] };
        let visible = layer_ui::Bounds { x: 0.0, y: 24.0, width: vp[0], height: vp[1] - 24.0 - 428.0 };

        let short = [60.0, 0.0, 60.0];
        let f_full = presented_frame(layer_ui::DialogPresentation::Floating(full), vp, 360.0, 24.0, 0.0, |_| short);
        let l_full = f_full.layout(short);
        assert_eq!(l_full.card.y, ((vp[1] - l_full.card.height) * 0.5).round());

        let f_kb = presented_frame(layer_ui::DialogPresentation::Floating(visible), vp, 360.0, 24.0, 0.0, |_| short);
        let l_kb = f_kb.layout(short);
        assert_eq!(l_kb.card.height, l_full.card.height);
        assert_eq!(l_kb.card.max_y(), 394.0);

        let tall = [60.0, 420.0, 60.0];
        let f_tall = presented_frame(layer_ui::DialogPresentation::Floating(visible), vp, 360.0, 24.0, 0.0, |_| tall);
        let l_tall = f_tall.layout(tall);
        assert_eq!(l_tall.card.y, 24.0);
        assert_eq!(l_tall.card.max_y(), 394.0);
        assert_eq!(l_tall.header.height, 60.0);
        assert_eq!(l_tall.footer.height, 60.0);
        assert!(l_tall.body_overflow > 0.0);
    }
}

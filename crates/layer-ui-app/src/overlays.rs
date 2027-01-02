use accesskit::NodeId;
use ctk::{
    Components, DialogKey, KeyPress, LocalHit, MenuKeyOutcome, MountId,
    PointerEvent, PointerPhase, ReorderStep, SearchKeyAction, Update, button_pointer_update, close_menu_popup,
    dialog_key, hash_key, open_menu_popup,
};
use ctk_scene::Rect;
use layer_ui::{Bounds, WorkspaceInput, CanvasBarContext, CanvasBarMenuId, CommandSearchAction, DialogEscape,
    DialogPresentation, DialogRole, NoticePlacement, UiAction, UiSnapshot, dialog_escape, pending_close_confirm};
use layer_ui_kit::components::form::{FormEvent, FormPart, FormPress, FormTarget};
use crate::dialogs::{Activation, DialogItem, OpenDialog};
use layer_ui_kit::components::header::{CanvasBarTarget, overlays::{AlertPrompt, CanvasOverlayView, ColorStrip, DialogView, ErrorBanner, NoticeToast, PageDialog, ProgressDialog, mount_canvas_overlay, mount_dialogs}};
use layer_ui_kit::{bounds_to_rect, components::form::FormSwatch};
use crate::{
    a11y, hit::ComponentKey,
    host::{CapyCtx, CapyEventCtx, HostState, empty_event_ctx},
    panels::{AppIntent, PanelPart, SessionCommand}, popup::{AppPopupKey, MenuSource, active_document_id_str, menu_sections},
    property_nodes::PropertyTarget,
    retained::CapyPaintCtx,
    scene::CapyComponent,
};

pub type OverlayPart = layer_ui_kit::components::header::overlays::OverlayPart<UiAction, DialogItem>;

pub(crate) fn canvas_overlay_visible(ctx: &CapyCtx<'_>) -> bool {
    ctx.frame().snapshot.is_some_and(|s| {
        s.canvas_bar.is_some() || s.host.host_error.is_some() || s.host.notice.is_some()
            || s.import_compare.is_some()
            || (s.gallery.screen == layer_ui::gallery::ScreenMode::Canvas && s.gallery.import_progress.is_some())
            || s.workspace_manager.as_ref().is_some_and(|view| view.status.is_some())
            || s.color_editor.as_ref().is_some_and(|view| view.strip.is_some())
    }) || ctx.state().file_drop.current().is_some_and(|hint| hint.label.is_some())
}

pub(crate) fn open_canvas_menu_popup(state: &HostState) -> Option<CanvasBarMenuId> {
    match state.popups.open_menu_key() {
        Some(AppPopupKey::CanvasBarMenu { id, .. }) => Some(*id),
        _ => None,
    }
}

pub(crate) fn open_canvas_menu(state: &HostState) -> Option<CanvasBarMenuId> {
    let command_drawer = state.snapshot.as_deref().is_some_and(|snap| {
        state.panels.bar_editor_target(snap)
            .is_some_and(|(_, t)| matches!(t, crate::panels::tool_settings::BarPopoverTarget::Drawer { slot: layer_ui::CanvasBarSlot::Command, .. }))
            || snap.active_phone_sheet == Some(layer_ui::PhoneSheetKind::Bar { slot: layer_ui::CanvasBarSlot::Command })
    });
    if command_drawer {
        return Some(CanvasBarMenuId::More);
    }
    open_canvas_menu_popup(state)
}

fn notice_avoid_rects(ctx: &CapyCtx<'_>) -> Vec<Bounds> {
    let f = ctx.frame();
    let Some(snap) = f.snapshot else { return Vec::new() };
    let mut avoid = Vec::new();
    if let Some(phone) = f.resolved.and_then(|r| r.phone.as_ref()) {
        if let Some(kind) = ctx.state().phone.sheet.active()
            .or_else(|| ctx.state().phone.sheet.retiring_kind())
            .or_else(|| crate::phone::active_sheet_in(snap))
        {
            let policy = ctx.state().phone.sheet.policy(phone, kind, ctx.state().phone.keyboard_focused);
            let base = layer_ui_kit::components::phone_sheet::EdgeSheetSample::base_extent(&policy);
            let sheet = layer_ui_kit::components::phone_sheet::EdgeSheetSample::from_policy(
                phone.viewport, &policy, base, 0.0, &f.theme,
            ).open_rect;
            avoid.push(layer_ui_kit::rect_to_bounds(sheet));
        }
        return avoid;
    }
    for drawer in crate::drawers::all_drawers(snap) {
        if let Some(shown) = f.drawers.iter().find(|d| d.anchor == drawer.anchor) {
            avoid.push(shown.outline().0);
        }
    }
    if let Some(bs) = snap.brush_settings.as_deref().filter(|v| !v.anchored) {
        avoid.push(bs.bounds);
    }
    if let Some(cal) = (*snap.tilt_calibration).as_ref().map(|v| v.panel.bounds)
        .or_else(|| (*snap.pressure_calibration).as_ref().map(|v| v.bounds))
    {
        avoid.push(cal);
    }
    avoid
}

fn presented_bar_bounds(ctx: &CapyCtx<'_>) -> Vec<Bounds> {
    let mut bounds = Vec::with_capacity(2);
    if let Some(snap) = ctx.frame().snapshot
        && let Some(bar) = snap.bar_view(layer_ui::CanvasBarSlot::Command)
        && let Some(layout) = snap.bar_presentation(layer_ui::CanvasBarSlot::Command).filter(|p| p.context == bar.context).and_then(|p| p.layout)
    {
        bounds.push(layout.bounds);
    }
    if !ctx.frame().settings_bar_zen_hidden && let Some((rect, _)) = ctx.frame().settings_bar {
        bounds.push(layer_ui_kit::rect_to_bounds(rect));
    }
    bounds
}

fn resolved_notice_placement(ctx: &CapyCtx<'_>) -> NoticePlacement {
    let f = ctx.frame();
    let avoid = notice_avoid_rects(ctx);
    let base = match f.resolved {
        Some(r) => NoticePlacement::for_layout(r, &avoid),
        None => NoticePlacement::resolve(
            f.viewport,
            Bounds { x: 0., y: 0., width: f.viewport[0], height: f.viewport[1] },
            Bounds::default(),
            &avoid,
        ),
    };
    base.above_bars(&presented_bar_bounds(ctx))
}

fn error_in_popups(ctx: &CapyCtx<'_>) -> bool {
    ctx.frame().canvas_chrome == ctk::Presence::Hidden && ctx.frame().snapshot.is_some_and(|s| s.host.host_error.is_some())
}

fn error_copied(ctx: &CapyCtx<'_>) -> bool {
    ctx.state().copied == Some(crate::panels::CopyTarget::HostError)
}

fn notice_in_popups(ctx: &CapyCtx<'_>) -> bool {
    ctx.frame().snapshot.is_some_and(|s| s.host.notice.is_some())
        && (ctx.frame().canvas_chrome == ctk::Presence::Hidden || resolved_notice_placement(ctx).window)
}

fn gallery_workspace_status<'a>(ctx: &'a CapyCtx<'_>) -> Option<&'a layer_ui::ManagerStatus> {
    (ctx.frame().canvas_chrome == ctk::Presence::Hidden)
        .then(|| ctx.frame().snapshot?.workspace_manager.as_ref()?.status.as_ref())
        .flatten()
        .filter(|status| status.error)
}

fn workspace_status_in_popups(ctx: &CapyCtx<'_>) -> bool {
    gallery_workspace_status(ctx).is_some()
}

pub(crate) fn build_canvas_overlay(inputs: &mut crate::scene::BuildInputs<'_, '_>, out: &mut CapyPaintCtx<'_>) {
    let Some(loc) = inputs.read_shared(|ctx| ctx.frame().snapshot.map(|s| s.settings.localization.clone())) else { return };
    let loc = loc.as_ref();
    let theme = &inputs.read(|ctx| ctx.frame().theme);
    let Some(mount) = out.mount_id(&ComponentKey::Canvas) else { return };

    let published = inputs.read(|ctx| ctx.frame().snapshot.map(|s| s.canvas_bar.clone()));
    let bar = published.as_deref().and_then(Option::as_ref);
    let bar_offset = inputs.read(|ctx| ctx.state().command_bar_settle.offset_at(ctx.frame().now_ns));
    let presentation = inputs.read(|ctx| ctx.frame().snapshot.and_then(|s| s.workspace_update.canvas_bar)).map(|mut p| {
        if let Some(layout) = &mut p.layout { layout.bounds.x += bar_offset[0]; layout.bounds.y += bar_offset[1]; }
        p
    });
    let context = bar.map(|b| b.context);
    let has_more = inputs.read(move |ctx| context.is_some_and(|context| ctx.frame().snapshot.is_some_and(|s| {
        s.bar_view(layer_ui::CanvasBarSlot::Command).is_some_and(|b| b.context == context && b.has_drawer())
            || s.canvas_bar_menu(context, CanvasBarMenuId::More).is_some()
    })));
    let open_menu = inputs.read(|ctx| open_canvas_menu(ctx.state()));
    let base_notice = inputs.read(resolved_notice_placement);
    let notice = inputs.read_ref(move |ctx| (!base_notice.window).then(|| ctx.frame().snapshot?.host.notice.as_ref()).flatten());
    let error = inputs.read_ref(|ctx| ctx.frame().snapshot?.host.host_error.as_ref());
    let copied = inputs.read(error_copied);
    let workspace = inputs.read_ref(|ctx| ctx.frame().snapshot?.workspace_manager.as_ref()?.status.as_ref());
    let file_drop = inputs.read(|ctx| ctx.state().file_drop.current().and_then(|hint| hint.label.clone()));
    let import_compare = inputs.read_ref(|ctx| ctx.frame().snapshot?.import_compare.as_deref());
    let gallery_import_progress = inputs.read_ref(|ctx| {
        let snap = ctx.frame().snapshot?;
        (snap.gallery.screen == layer_ui::gallery::ScreenMode::Canvas)
            .then(|| snap.gallery.import_progress.as_ref())
            .flatten()
    });
    let notice_transform = inputs.read(|ctx| ctx.state().allocator.id_for(PropertyTarget::Surface(a11y::CANVAS_NOTICE_NODE_ID)));
    let picked = inputs.read(|ctx| ctx.frame().snapshot.and_then(|s| s.color_editor.as_deref())
        .and_then(|editor| Some((editor.strip.clone()?, editor.form.copy.picking_strip.clone()))));
    let strip = picked.as_ref().map(|(strip, tip)| (strip, &**tip));
    let placement = strip.map(|_| inputs.read(|ctx| {
        let (state, frame) = (ctx.state(), ctx.frame());
        let area = frame.resolved.map_or(
            Rect::new(0.0, 0.0, frame.viewport[0], frame.viewport[1]),
            |r| bounds_to_rect(r.phone.as_ref().map_or(r.work_area, |p| p.clear_area)),
        );
        let scale = state.last_scale.max(0.5);
        let avoid: Vec<[f32; 2]> = frame.snapshot.map(|s| [s.brush.color_picker.sample_point, s.brush.color_picker.loupe_point]).into_iter().flatten().flatten()
            .map(|p| p.map(|v| v / scale)).chain(state.retained_hover().map(|(pointer, ..)| pointer)).collect();
        (area, avoid, state.strip_corner.get())
    }));
    let bar_rect = presentation.and_then(|p| p.layout).map(|l| l.bounds);
    let sheet_progress = if bar.is_some() {
        inputs.read(move |ctx| {
            let f = ctx.frame();
            let Some(phone) = f.resolved.and_then(|r| r.phone.as_ref()) else { return 0.0 };
            if !phone.landscape { return f.phone_sheet_progress; }
            let covered = bar_rect.zip(ctx.state().phone.sheet.current_visible_bounds(phone, ctx.state().phone.keyboard_focused, &f.theme, f.now_ns))
                .is_some_and(|(bar, sheet)| phone.filter_try_covered_by_sheet(sheet, bar));
            if covered { f.phone_sheet_progress } else { 0.0 }
        })
    } else {
        0.0
    };
    let bar = bar.filter(|_| sheet_progress < 1.0 - f32::EPSILON);
    let view = CanvasOverlayView { theme, loc, notice: notice.as_ref(), error: error.as_ref().map(|message| ErrorBanner { message, copied }), workspace: workspace.as_ref(),
        file_drop: file_drop.as_deref(), placement: base_notice,
        bar, presentation, has_more, open_menu, notice_transform,
        strip: strip.zip(placement.as_ref()).map(|((strip, tip), (area, avoid, corner))| ColorStrip {
            view: &strip.view, colors: strip.colors.map(|color| FormSwatch::rgb(color, None).color), tip, area: *area, avoid, corner: *corner,
        }),
        import_compare: import_compare.as_ref(),
        gallery_import_progress: gallery_import_progress.as_ref(), };
    let bar_fade = bar.is_some() && sheet_progress > f32::EPSILON && notice.is_none() && error.is_none() && workspace.is_none() && file_drop.is_none();
    let (parts, corner, bar_more) = out.with_surface_motion(bar_offset != [0.0, 0.0], |out| {
        if bar_fade {
            out.with_opacity((1.0 - sheet_progress).clamp(0.0, 1.0), |out| {
                mount_canvas_overlay(out, ComponentKey::Canvas, mount, view, canvas_bar_part)
            })
        } else {
            mount_canvas_overlay(out, ComponentKey::Canvas, mount, view, canvas_bar_part)
        }
    });
    if let Some(corner) = corner { inputs.publish(corner, |ctx, corner| ctx.state().strip_corner.set(corner)); }
    if let Some(bar_more) = bar_more {
        inputs.publish(bar_more, |ctx, rect| ctx.state().set_bar_more_rect(layer_ui::CanvasBarSlot::Command, Some(rect)));
    }
    inputs.publish((mount, parts), |ctx, (mount, parts)| ctx.state().parts_builder.publish(mount, crate::targets::MountedParts::Overlay(parts)));
}

pub(crate) fn canvas_bar_more_node(context: CanvasBarContext) -> Option<accesskit::NodeId> {
    canvas_bar_part(context, CanvasBarTarget::Menu(CanvasBarMenuId::More), true).node()
}

fn canvas_bar_part(context: CanvasBarContext, target: CanvasBarTarget<'_>, enabled: bool) -> OverlayPart {
    use std::mem::discriminant;
    let key = match target {
        CanvasBarTarget::Command(id) => hash_key((0u8, discriminant(&id))),
        CanvasBarTarget::Segment { group, choice: layer_ui::ToolSetItem { action: UiAction::Invoke { command }, .. }, .. } => hash_key((1u8, group, discriminant(command))),
        CanvasBarTarget::Segment { group, index, .. } => hash_key((2u8, group, index)),
        CanvasBarTarget::Menu(id) => hash_key((3u8, id)),
    };
    let key = hash_key((context.generation, key));
    match target {
        CanvasBarTarget::Menu(id) => OverlayPart::CanvasBarMenu { key, context, id, enabled },
        CanvasBarTarget::Command(command) => OverlayPart::CanvasBarAction { key, context, action: UiAction::Invoke { command }, enabled },
        CanvasBarTarget::Segment { choice, .. } => OverlayPart::CanvasBarAction { key, context, action: choice.action.clone(), enabled },
    }
}

pub(crate) fn handle_canvas_pointer(
    ctx: &mut CapyEventCtx<'_>, hit: Option<LocalHit>, ev: &PointerEvent,
) -> Update<AppIntent> {
    let down = ev.phase == PointerPhase::Down;
    hit.and_then(|hit| ctx.parts().with_overlay(hit, |part| {
        if down && matches!(part, OverlayPart::CanvasBarAction { enabled: false, .. }
            | OverlayPart::CanvasBarMenu { enabled: false, .. } | OverlayPart::NoticeAction { enabled: false, .. }) {
            return Update::consumed();
        }
        button_pointer_update(ev, || {
            canvas_part_intent(ctx, part, hit).map_or_else(Update::consumed, Update::intent)
        })
    })).unwrap_or_else(|| if down { Update::ignored() } else { Update::ignored().with_release() })
}

pub(crate) fn canvas_part_intent(ctx: &CapyEventCtx<'_>, part: &OverlayPart, hit: LocalHit) -> Option<AppIntent> {
    let snap = ctx.snapshot()?;
    match part {
        OverlayPart::CanvasBarAction { context, action, enabled: true, .. }
            if snap.canvas_bar_action(*context, action).is_some_and(|state| state.enabled) =>
        {
            let surface = if snap.bar_view(layer_ui::CanvasBarSlot::Command).is_some_and(|b| b.context == *context) {
                layer_ui::ControlSurface::CanvasBar
            } else if snap.bar_view(layer_ui::CanvasBarSlot::Settings).is_some_and(|b| b.context == *context) {
                layer_ui::ControlSurface::SettingsBar
            } else {
                return None;
            };
            let source = snap.controls.find_action(surface, action);
            debug_assert!(source.is_some(), "enabled bar overlay action on {surface:?} has no live binding: {action:?}");
            let live_ok = ctx.state().snapshot.as_deref().is_none_or(|live| live.canvas_bar_action(*context, action).is_some_and(|s| s.enabled));
            source.filter(|s| live_ok && ctx.ref_is_live(*s)).map(|s| AppIntent::from(layer_ui::ControlInput::activate(s, action.clone())))
        }
        OverlayPart::CanvasBarMenu { context, id, enabled: true, .. } => {
            if *id == CanvasBarMenuId::More
                && snap.bar_view(layer_ui::CanvasBarSlot::Command).is_some_and(|b| b.context == *context && b.has_drawer())
            {
                return Some(AppIntent::ToggleBarDrawer { slot: layer_ui::CanvasBarSlot::Command });
            }
            let rect = ctx.rect_of(hit)?;
            Some(MenuSource::Published(AppPopupKey::CanvasBarMenu { context: *context, id: *id }).open(rect, Some((hit.mount, part.node()))))
        }
        OverlayPart::NoticeAction { notice_id: 0, action_id: layer_ui::NoticeActionId::Cancel, enabled: true } => {
            ctx.state().save_notice.shown().filter(|j| j.cancellable).map(|j| AppIntent::Session(SessionCommand::CancelRequest(j.job)))
        }
        OverlayPart::NoticeAction { notice_id, action_id, enabled: true } if snap.host.notice.as_ref()
            .is_some_and(|n| n.id == *notice_id && n.actions.iter().any(|a| a.id == *action_id && a.enabled)) =>
            Some(AppIntent::from(UiAction::Notice { id: *notice_id, accept: true, action: Some(*action_id) })),
        OverlayPart::RestartCanvas if snap.host.host_error.is_some() => Some(AppIntent::Session(SessionCommand::RestartCanvas)),
        OverlayPart::CopyError => Some(AppIntent::Copy { text: snap.host.host_error.clone()?, target: crate::panels::CopyTarget::HostError }),
        OverlayPart::ColorStrip if snap.brush.color_picker.editor => Some(AppIntent::from(UiAction::ColorPicker { action: layer_ui::ColorPickerAction::Toggle })),
        OverlayPart::ImportCompareBack => snap.import_compare.as_deref().map(|bar| AppIntent::from(UiAction::ImportReport { action: layer_ui::ImportReportAction::StopCompare { id: bar.id } })),
        OverlayPart::GalleryImportCancel => snap.gallery.import_progress.as_ref().map(|progress| AppIntent::from(UiAction::Gallery { action: progress.cancel.clone() })),
        OverlayPart::WorkspaceStatusAction { action } => {
            let view = snap.workspace_manager.as_ref()?;
            let status = view.status.as_ref()?;
            let live_ok = ctx.state().snapshot.as_deref().is_none_or(|live| {
                live.workspace_manager.as_ref()
                    .and_then(|v| v.status.as_ref())
                    .is_some_and(|s| s.actions.iter().any(|b| b.enabled && &b.action == action))
            });
            if !live_ok || !status.actions.iter().any(|b| b.enabled && &b.action == action) {
                return None;
            }
            let input = match action {
                layer_ui::ManagerAction::RetryStorage => WorkspaceInput::Retry,
                layer_ui::ManagerAction::IgnoreConflict => WorkspaceInput::IgnoreConflict {
                    workspace: view.id.clone()?,
                    conflict: view.conflict_id,
                },
                action => WorkspaceInput::Form { action: action.clone() },
            };
            Some(AppIntent::from(layer_ui::workspace_input_action(input)))
        }
        _ => None,
    }
}

pub(crate) fn popups_overlay_visible(ctx: &CapyCtx<'_>) -> bool {
    ctx.state().window_question.is_some() || ctx.state().session_recovery.is_some() || ctx.frame().snapshot.is_some_and(|s| {
        s.command_search.is_some() || pending_close_confirm(&s.host.requests).is_some() || modal_open(s)
    }) || notice_in_popups(ctx) || error_in_popups(ctx) || workspace_status_in_popups(ctx)
        || ctx.state().phone.sheet.retiring_kind().is_some_and(|kind| {
            matches!(kind, layer_ui::PhoneSheetKind::CommandSearch | layer_ui::PhoneSheetKind::CanvasPanel(_))
        })
}

fn popup_notice_placement(ctx: &CapyCtx<'_>) -> NoticePlacement {
    let f = ctx.frame();
    if f.canvas_chrome == ctk::Presence::Hidden {
        let safe = f
            .snapshot
            .map_or(f.chrome.insets.safe_area, |snap| crate::gallery::gallery_safe_area(f.viewport, f.chrome, f.resolved, snap));
        NoticePlacement::within(Bounds {
            x: safe.left,
            y: safe.top,
            width: (f.viewport[0] - safe.left - safe.right).max(0.0),
            height: (f.viewport[1] - safe.top - safe.bottom).max(0.0),
        }, &[])
    } else {
        resolved_notice_placement(ctx)
    }
}

pub(crate) fn phone_scrim_visible(ctx: &CapyCtx<'_>) -> bool {
    let Some(kind) = popups_retained_phone_sheet_kind(ctx) else { return false };
    (kind == layer_ui::PhoneSheetKind::CommandSearch
        && ctx.state().phone.sheet.active() == Some(layer_ui::PhoneSheetKind::CommandSearch))
        || notice_in_popups(ctx)
        || workspace_status_in_popups(ctx)
}

pub(crate) fn build_phone_scrim(inputs: &mut crate::scene::BuildInputs<'_, '_>, out: &mut CapyPaintCtx<'_>) {
    let Some(mount) = out.mount_id(&ComponentKey::PhoneScrim) else { return };
    let Some(phone) = inputs.read(|ctx| ctx.frame().resolved.and_then(|r| r.phone.clone())) else { return };
    let active_search = inputs.read(|ctx| {
        ctx.state().phone.sheet.active() == Some(layer_ui::PhoneSheetKind::CommandSearch)
            && ctx.frame().snapshot.is_some_and(|s| s.command_search.is_some() && ctx.state().command_search.field().is_open())
    });
    let show_notice = inputs.read(notice_in_popups);
    let show_workspace = inputs.read(workspace_status_in_popups);
    if !active_search && !show_notice && !show_workspace { return; }
    let Some(loc) = inputs.read_shared(|ctx| ctx.frame().snapshot.map(|s| s.settings.localization.clone())) else { return };
    let theme = inputs.read(|ctx| ctx.frame().theme);
    let viewport = inputs.read(|ctx| ctx.frame().viewport);
    let placement = (show_notice || show_workspace).then(|| inputs.read(popup_notice_placement));
    let notice_key = if show_notice {
        let notice = inputs.read_ref(|ctx| ctx.frame().snapshot?.host.notice.as_ref());
        let transform = inputs.read(|ctx| ctx.state().allocator.id_for(PropertyTarget::Surface(a11y::CANVAS_NOTICE_NODE_ID)));
        notice.zip(placement).map(|(n, p)| (n, p, transform))
    } else {
        None
    };
    let workspace_key = if show_workspace {
        inputs.read_ref(gallery_workspace_status).zip(placement)
    } else {
        None
    };
    inputs.publish(
        (out, mount, phone, active_search, loc, theme, viewport, notice_key, workspace_key),
        |ctx, (out, mount, phone, active_search, loc, theme, viewport, notice_key, workspace_key)| {
            let state = ctx.state();
            let overlay = out.begin_overlay();
            let mut missing = Vec::new();
            let transforms = |node| state.allocator.id_for(PropertyTarget::Surface(node));
            let mut parts = if notice_key.is_some() || workspace_key.is_some() {
                let area = Bounds { x: 0.0, y: 0.0, width: viewport[0], height: viewport[1] };
                mount_dialogs(out, ComponentKey::PhoneScrim, mount, loc.as_ref(), &theme, DialogView::<DialogItem, PropertyTarget> {
                    area, viewport, presentation: DialogPresentation::Floating(area),
                    notice: notice_key.as_ref().map(|(notice, placement, transform)| NoticeToast { notice, placement: *placement, transform: *transform }),
                    error: None, workspace: workspace_key.as_ref().map(|(status, placement)| (status, *placement)),
                    search: None, alert: None, pages: Vec::new(), progress: None, transforms: &transforms,
                }, &mut missing)
            } else {
                out.set_base_rect(Rect::ZERO, false);
                ctk::PartTable::new()
            };
            if active_search {
                let full = Rect::from_size(phone.viewport);
                let (scrim, hole) = (overlay_reg(&mut parts, mount, OverlayPart::DialogScrim), bounds_to_rect(phone.grid).intersect(full));
                for strip in [
                    Rect::new(full.x, full.y, full.width, (hole.y - full.y).max(0.0)),
                    Rect::new(full.x, hole.max_y(), full.width, (full.max_y() - hole.max_y()).max(0.0)),
                    Rect::new(full.x, hole.y, (hole.x - full.x).max(0.0), hole.height),
                    Rect::new(hole.max_x(), hole.y, (full.max_x() - hole.max_x()).max(0.0), hole.height),
                ] {
                    if !strip.is_empty() { out.hit_unconditional(strip, scrim); }
                }
            }
            out.end_overlay(overlay);
            state.parts_builder.publish(mount, crate::targets::MountedParts::Overlay(parts));
        },
    );
}

pub(crate) fn popups_retained_phone_sheet_kind(ctx: &CapyCtx<'_>) -> Option<layer_ui::PhoneSheetKind> {
    let _phone = ctx.frame().resolved.and_then(|r| r.phone.as_ref())?;
    let state = ctx.state();
    if state.window_question.is_some() || state.session_recovery.is_some() {
        return None;
    }
    if let Some(snap) = ctx.frame().snapshot
        && (pending_close_confirm(&snap.host.requests).is_some() || snap.progress.is_some() || OpenDialog::beneath(snap).is_some())
    {
        return None;
    }
    let kind = state.phone.sheet.active().or_else(|| state.phone.sheet.retiring_kind())?;
    match kind {
        layer_ui::PhoneSheetKind::CommandSearch => {
            if ctx.frame().snapshot.and_then(OpenDialog::of).is_some() { return None; }
            let has_search = ctx.frame().snapshot.is_some_and(|s| s.command_search.is_some() && state.command_search.field().is_open())
                || state.phone.sheet.retiring_snapshot(|k| k == kind).is_some_and(|s| s.command_search.is_some());
            has_search.then_some(kind)
        }
        k if crate::phone::is_canvas_panel_kind(k) => {
            let valid_dialog = ctx.frame().snapshot.and_then(OpenDialog::of)
                .is_none_or(|d| matches!(d, OpenDialog::Refine(_) | OpenDialog::Separation(_)));
            if !valid_dialog { return None; }
            let has_panel = ctx.frame().snapshot.and_then(OpenDialog::of).is_some()
                || state.phone.sheet.retiring_snapshot(|rk| rk == k).and_then(OpenDialog::of).is_some();
            has_panel.then_some(k)
        }
        _ => None,
    }
}

pub(crate) fn key_capture(snap: &UiSnapshot) -> bool { snap.preferences.as_ref().as_ref().is_some_and(|view| view.capture.is_some()) }
pub(crate) fn modal_open(snap: &UiSnapshot) -> bool { OpenDialog::of(snap).is_some() || snap.progress.is_some() }
pub(crate) fn build_popups_overlay(inputs: &mut crate::scene::BuildInputs<'_, '_>, out: &mut CapyPaintCtx<'_>) {
    let Some(mount) = out.mount_id(&ComponentKey::Popups) else { return };
    if let Some(kind) = inputs.read(popups_retained_phone_sheet_kind) {
        let Some(phone) = inputs.read(|ctx| ctx.frame().resolved.and_then(|r| r.phone.clone())) else { return };
        let Some(loc) = inputs.read_shared(move |ctx| {
            let s = ctx.state().phone.sheet.retiring_snapshot(|k| k == kind).or(ctx.frame().snapshot)?;
            Some(s.settings.localization.clone())
        }) else { return };
        let theme = inputs.read(|ctx| ctx.frame().theme);
        let viewport = inputs.read(|ctx| ctx.frame().viewport);
        let scrollbars = inputs.read(|ctx| ctx.frame().scrollbars.clone());
        let _open_menu = inputs.read(|ctx| open_canvas_menu(ctx.state()));
        let dialog_menu = inputs.read(|ctx| open_dialog_menu_item(ctx.state()));
        let copied = inputs.read(|ctx| ctx.state().copied);
        let phone_key = phone.clone();
        let _layout_ext = inputs.read(move |ctx| {
            crate::phone::sheet_retained_key(ctx, &phone_key, kind, ctx.state().phone.keyboard_focused)
        });
        let _snap_key = inputs.read(move |ctx| {
            let s = ctx.state().phone.sheet.retiring_snapshot(|k| k == kind).or(ctx.frame().snapshot)?;
            let search_key = (kind == layer_ui::PhoneSheetKind::CommandSearch).then(|| {
                let f = ctx.state().command_search.field();
                (f.is_open(), f.is_composing(), f.revision(), ctx.state().command_search.results().revision())
            });
            let form_key = crate::phone::is_canvas_panel_kind(kind).then(|| (
                ctx.state().dialogs.has_contact(),
                ctx.state().dialogs.scroll().offset_y().to_bits(),
            ));
            Some((
                s.revision,
                crate::phone::filter_try_bar(s).map(|b| (b.context, b.key.clone(), b.items.len(), b.completion.len())),
                search_key,
                form_key,
            ))
        });
        inputs.publish((out, mount, kind, phone, loc, theme, viewport, scrollbars, copied, dialog_menu), |ctx, (out, mount, kind, phone, loc, theme, viewport, scrollbars, copied, dialog_menu)| {
            use layer_ui_kit::components::header::overlays::{
                measure_canvas_panel, paint_canvas_panel_body, paint_command_search_body,
            };
            let (state, now_ns) = (ctx.state(), ctx.frame().now_ns);
            let Some(snap) = state.phone.sheet.retiring_snapshot(|k| k == kind).or(ctx.frame().snapshot) else { return };
            let theme = crate::phone::sheet_theme(&theme, kind, snap);
            let mut parts = ctk::PartTable::new();
            let mut missing = Vec::new();
            let mut natural_open = None;
            let overlay = out.begin_overlay();
            match kind {
                layer_ui::PhoneSheetKind::CommandSearch => {
                    if let Some(search) = snap.command_search.as_ref().as_ref() {
                        let (presented, built) = crate::phone::paint_overlay_phone_sheet(
                            out, state, &theme, &phone, kind, snap, now_ns,
                            ComponentKey::Popups, mount, a11y::COMMAND_BAR_NODE_ID,
                            DialogItem::SheetGrip, None, true,
                            |out, presented, _, content, _| {
                                let mut p = ctk::PartTable::new();
                                paint_command_search_body(out, &mut p, ComponentKey::Popups, mount, phone.viewport, content, &command_search_paint(state, search, &scrollbars), loc.as_ref(), &theme, phone.landscape, presented.retiring);
                                Some((p, ()))
                            },
                        );
                        if let Some((p, ())) = built { parts = p; }
                        if !presented.retiring {
                            let title = loc.text(layer_ui::MessageId::NATIVE_SEARCH_TITLE);
                            out.a11y_owned(Some(a11y::DRAWING_WORKSPACE_ROOT_NODE_ID), a11y::COMMAND_BAR_NODE_ID, ComponentKey::Popups, || {
                                ctk::a11y::container_node(accesskit::Role::Dialog, "command-bar", title.as_ref(), ctk::a11y::ak_rect(presented.sample.open_rect), Vec::new())
                            });
                        }
                    }
                }
                _ => {
                    if let Some(dialog_model) = OpenDialog::of(snap) {
                        let (back, cancel, apply, done) = (
                            loc.text(layer_ui::MessageId::COMMON_BACK), loc.text(layer_ui::MessageId::COMMON_CANCEL),
                            loc.text(layer_ui::MessageId::COMMON_APPLY), loc.text(layer_ui::MessageId::COMMON_DONE),
                        );
                        let pres = snap.dialog_presentation(DialogRole::Editor, viewport, Some(&phone), ctx.frame().dialog_visible);
                        if let Some(page) = dialog_model.pages((snap, &state.dialogs), (&back, &cancel, &apply, &done), pres, (&state.allocator, &scrollbars), (copied, dialog_menu)).last() {
                            let dialog = layer_ui_kit::components::header::ids::page_dialog_node(0);
                            let policy = state.phone.sheet.policy(&phone, kind, state.phone.keyboard_focused);
                            let measured = measure_canvas_panel(out, ComponentKey::Popups, &phone, &policy, &theme, page);
                            let (presented, built) = crate::phone::paint_overlay_phone_sheet(
                                out, state, &theme, &phone, kind, snap, now_ns,
                                ComponentKey::Popups, mount, dialog,
                                DialogItem::SheetGrip, None, true,
                                |out, presented, local, _, grip_hit| {
                                    let mut p = ctk::PartTable::new();
                                    paint_canvas_panel_body(
                                        out, &mut p, ComponentKey::Popups, mount, loc.as_ref(), &theme, dialog, page, &measured, local.fixed_content_rect(),
                                        (!presented.retiring).then_some(grip_hit), &mut missing,
                                    );
                                    Some((p, ()))
                                },
                            );
                            if let Some((p, ())) = built { parts = p; }
                            if !presented.retiring {
                                out.a11y_owned(Some(layer_ui_kit::components::header::ids::ROOT_NODE_ID), dialog, ComponentKey::Popups, || {
                                    ctk::a11y::container_node(accesskit::Role::Dialog, "page-dialog", page.name, ctk::a11y::ak_rect(presented.sample.open_rect), Vec::new())
                                });
                            }
                            natural_open = Some((kind, measured.extent));
                        }
                    }
                }
            }
            out.end_overlay(overlay);
            if let Some((k, h)) = natural_open { state.phone.sheet.set_natural_open(k, h); }
            state.parts_builder.publish(mount, crate::targets::MountedParts::Overlay(parts));
        });
        return;
    }
    let Some(loc) = inputs.read_shared(|ctx| ctx.frame().snapshot.map(|s| s.settings.localization.clone())) else { return };
    let loc = loc.as_ref();
    let theme = &inputs.read(|ctx| ctx.frame().theme);
    let viewport = inputs.read(|ctx| ctx.frame().viewport);
    let wa = inputs.read(|ctx| {
        let f = ctx.frame();
        f.resolved.map_or(
            Bounds { x: 0., y: 0., width: f.viewport[0], height: f.viewport[1] },
            |r| r.phone.as_ref().map_or(r.work_area, |p| p.clear_area),
        )
    });
    let search = inputs.read_shared(|ctx| ctx.frame().snapshot.map(|s| s.command_search.clone()));
    let pending = inputs.read(|ctx| {
        let snap = ctx.frame().snapshot?;
        pending_close_confirm(&snap.host.requests).map(|(id, heading)| (id, heading.to_owned(), snap.discards_kept))
    });
    let window_question = inputs.read(|ctx| ctx.state().window_question.clone());
    let session_recovery = inputs.read(|ctx| ctx.state().session_recovery.clone());
    let alert = inputs.read(|ctx| presentation(ctx.frame().snapshot, ctx.frame().resolved, ctx.frame().viewport, ctx.frame().dialog_visible, DialogRole::Alert));
    let editor = inputs.read(|ctx| presentation(ctx.frame().snapshot, ctx.frame().resolved, ctx.frame().viewport, ctx.frame().dialog_visible, DialogRole::Editor));
    let scrollbars = inputs.read(|ctx| ctx.frame().scrollbars.clone());
    let notice_placement = inputs.read(popup_notice_placement);
    let screen_notice = inputs.read_ref(move |ctx| {
        (ctx.frame().canvas_chrome == ctk::Presence::Hidden || notice_placement.window)
            .then(|| ctx.frame().snapshot?.host.notice.as_ref())
            .flatten()
    });
    let screen_workspace = inputs.read_ref(gallery_workspace_status);
    let notice_transform = inputs.read(|ctx| ctx.state().allocator.id_for(PropertyTarget::Surface(a11y::CANVAS_NOTICE_NODE_ID)));
    let screen_error = inputs.read_ref(|ctx| error_in_popups(ctx).then(|| ctx.frame().snapshot?.host.host_error.as_ref()).flatten());
    let copied = inputs.read(error_copied);
    let dialog_menu = inputs.read(|ctx| open_dialog_menu_item(ctx.state()));
    let active_editor = search.as_deref().and_then(Option::as_ref)
        .filter(|_| inputs.current_frame().state().command_search.field().is_open())
        .map(|search| command_search_paint(inputs.current_frame().state(), search, &scrollbars));
    let ctx = inputs.current_frame();
    let (frame, state) = (ctx.frame(), ctx.state());
    let phone = frame.resolved.and_then(|r| r.phone.as_ref());
    let (back, cancel, apply, done) = (loc.text(layer_ui::MessageId::COMMON_BACK), loc.text(layer_ui::MessageId::COMMON_CANCEL),
        loc.text(layer_ui::MessageId::COMMON_APPLY), loc.text(layer_ui::MessageId::COMMON_DONE));
    let pages: Vec<_> = match frame.snapshot {
        Some(snap) => OpenDialog::beneath(snap).into_iter().chain(OpenDialog::of(snap))
            .flat_map(|dialog| dialog.pages((snap, &state.dialogs), (&back, &cancel, &apply, &done), editor, (&state.allocator, &scrollbars), (state.copied, dialog_menu)))
            .map(|page| PageDialog { presentation: if page.intent.role == DialogRole::Alert { alert } else { page.presentation }, ..page })
            .collect(),
        None => Vec::new(),
    };
    let progress = frame.snapshot.and_then(|snap| snap.progress.as_deref()).map(|job| ProgressDialog::for_job(job, &cancel, frame.now_ns));
    let prompt = AlertPrompt::top(pending, window_question, session_recovery);
    let transforms = |node| state.allocator.id_for(PropertyTarget::Surface(node));
    let notice = screen_notice.as_ref().map(|notice| NoticeToast { notice, placement: notice_placement, transform: notice_transform });
    let error = screen_error.as_ref().map(|message| (ErrorBanner { message, copied }, notice_placement));
    let workspace = screen_workspace.as_ref().map(|status| (status, notice_placement));
    let mut missing = Vec::new();
    let parts = if let Some(phone) = phone {
        let mut view = DialogView { area: wa, viewport, presentation: alert, notice, error, workspace, search: active_editor, alert: prompt, pages, progress, transforms: &transforms };
        if let Some(parts) = build_phone_popup(out, mount, phone, frame, state.phone.tool_preview.as_ref(), loc, theme, &mut view, &mut missing) {
            parts
        } else {
            let overlay = out.begin_overlay();
            let parts = mount_dialogs(out, ComponentKey::Popups, mount, loc, theme, view, &mut missing);
            out.end_overlay(overlay);
            parts
        }
    } else {
        let view = DialogView { area: wa, viewport, presentation: alert, notice, error, workspace, search: active_editor, alert: prompt, pages, progress, transforms: &transforms };
        let overlay = out.begin_overlay();
        let parts = mount_dialogs(out, ComponentKey::Popups, mount, loc, theme, view, &mut missing);
        out.end_overlay(overlay);
        parts
    };
    let tile_requests = frame.snapshot.map_or_else(Vec::new, |snap| {
        if missing.is_empty() { return Vec::new(); }
        let side = layer_core::paper::PREVIEW_SIZE as u32;
        let mut out = Vec::new();
        let mut push = |id: &str| {
            let key = crate::TileImage::Paper.key(id);
            if missing.contains(&key) && !out.iter().any(|req: &crate::TileImageRequest| req.key() == key) {
                out.push(crate::TileImageRequest { kind: crate::TileImage::Paper, id: std::sync::Arc::from(id), side });
            }
        };
        if let Some(picker) = snap.paper_picker.as_deref() {
            for tile in &picker.picker.tiles {
                if let Some(id) = tile.id.as_deref() { push(id); }
            }
        }
        if let Some(new_doc) = snap.document.new_drawing.as_ref() {
            if let Some(id) = new_doc.sheet.texture.as_deref() { push(id); }
            if let Some(layer_ui::NewDrawingDrawerView::Paper { tiles, .. }) = &new_doc.drawer {
                for tile in tiles {
                    if let Some(id) = tile.id.as_deref() { push(id); }
                }
            }
        }
        out
    });
    inputs.publish((mount, parts, tile_requests), |ctx, (mount, parts, tile_requests)| {
        ctx.state().demand.borrow_mut().requested_tile_images.extend(tile_requests);
        ctx.state().parts_builder.publish(mount, crate::targets::MountedParts::Overlay(parts));
    });
}

pub(crate) fn dialog_swipe_claim(ctx: &CapyEventCtx<'_>, leaf: &ctk::RoutedHit<LocalHit, ComponentKey>, rect: Rect, ev: &PointerEvent)
    -> Option<ctk::DirectionalClaim<crate::scene::CapyComponent>> {
    if !ctk::DirectSwipe::<()>::accepts_source(ev.source) || leaf.owner != ComponentKey::Popups { return None; }
    if ctx.parts().form_part(leaf.target).is_some_and(|p| matches!(p.target, FormTarget::Grip(_) | FormTarget::CardGrip(_))) { return None; }
    let state = ctx.state();
    let open_dialog = ctx.snapshot().filter(|snap| snap.progress.is_none()).and_then(OpenDialog::of)?;
    if ctx.layout().resolved.as_ref().is_some_and(|r| r.phone.is_some())
        && matches!(open_dialog, OpenDialog::Refine(_) | OpenDialog::Separation(_))
    {
        return None;
    }
    let (sheet, _) = open_dialog.swipe(single_pane(state))?;
    let travel = if sheet {
        ctx.parts().overlay_hit(leaf.target.mount, &OverlayPart::DialogCard).and_then(|card| ctx.rect_of(card))?.height
    } else {
        state.dialogs.scroll().viewport().width
    };
    if travel <= 0.0 { return None; }
    let (origin, down_device_ns, down_ns, pressed) = (ev.pos, ev.device_ns, ev.now_ns, leaf.clone());
    let (axis_wanted, along) = if sheet { (ctk::GestureAxis::Vertical, 1) } else { (ctk::GestureAxis::Horizontal, 0) };
    Some(ctk::DirectionalClaim { axes: [!sheet, sheet], track: Box::new(move |ctx, ev, axis| {
        if axis != axis_wanted || ev.pos[along] <= origin[along] { return ctk::ClaimProgress::Declined; }
        let state = ctx.state_mut();
        let reduced = state.motion.reduced_motion();
        state.dialogs.press_swipe_owned(ev.press_or_alloc(), origin, travel, sheet, down_device_ns, down_ns);
        state.dialogs.drag_swipe(ev.pos, ev.device_ns, ev.now_ns, reduced);
        ctk::ClaimProgress::Accepted((pressed.clone(), rect))
    }) })
}

fn swipe_pointer(ctx: &mut CapyEventCtx<'_>, ev: &PointerEvent) -> Update<AppIntent> {
    let reduced = ctx.state().motion.reduced_motion();
    match ctx.state_mut().dialogs.swipe_pointer(ev, reduced) {
        ctk::SwipeStep::Released { index, .. } => {
            let far = index > 0;
            let action = far.then(|| ctx.snapshot().and_then(OpenDialog::of).and_then(|dialog| dialog.swipe(single_pane_in(ctx)))).flatten();
            action.map_or_else(Update::consumed, |(_, action)| Update::intent(AppIntent::from(action))).with_release().with_rebuild()
        }
        step => step.update(),
    }
}

pub(crate) struct ToolPreviewDrag {
    reorder: ctk::ReorderDrag<usize>,
    picker: u32,
    cells: Vec<Rect>,
    insert_index: usize,
}

fn tool_preview_pointer(ctx: &mut CapyEventCtx<'_>, pressed: Option<LocalHit>, ev: &PointerEvent) -> Option<Update<AppIntent>> {
    let snap = ctx.snapshot_arc()?;
    let shown = snap.tool_picker.as_deref().and_then(|picker| Some((picker, picker.phone_preview.as_ref()?)));
    let held = ctx.state_mut().phone.tool_preview.take_if(|drag| ev.belongs_to(drag.reorder.press_id()));
    if held.as_ref().is_some_and(|drag| shown.is_none_or(|(picker, _)| picker.id != drag.picker)) {
        return Some(Update::consumed().with_release().with_rebuild());
    }
    let (picker, preview) = shown?;
    let insert = |before| Update::intent(AppIntent::from(UiAction::Customize { action: layer_ui::CustomizationAction::PickerInsertBefore { id: picker.id, before } }));
    let cell_at = |cells: &[Rect], pos: [f32; 2]| cells.iter().position(|cell| cell.contains(pos));
    if let Some(mut drag) = held {
        let step = drag.reorder.track(ev, || 0);
        let grabbed = *drag.reorder.source();
        let (mut done, mut drop) = (false, None);
        let update = step.flat_map(|step| match step {
            ReorderStep::Moved(pos) => {
                if let Some(cell) = cell_at(&drag.cells, pos) { drag.insert_index = preview.dragged_insert_index(grabbed, cell); }
                Update::consumed().with_rebuild()
            }
            ReorderStep::Dropped(pos) => {
                let grid = drag.cells.iter().fold(drag.cells[0], |grid, cell| grid.union(*cell));
                drop = cell_at(&drag.cells, pos).map(|cell| preview.dragged_insert_index(grabbed, cell))
                    .or_else(|| grid.contains(pos).then_some(drag.insert_index));
                done = true;
                Update::consumed()
            }
            ReorderStep::Cancelled => { done = true; Update::consumed() }
        });
        if !done {
            ctx.state_mut().phone.tool_preview = Some(drag);
            return Some(update);
        }
        return Some(match drop.filter(|&index| index != preview.insert_index) {
            Some(index) => insert(preview.insert_before(index)).with_release().with_rebuild(),
            None => update,
        });
    }
    let hit = pressed?;
    let part = ctx.parts().form_part(hit).filter(|part| part.item == DialogItem::ToolPreview)?;
    let inserted = preview.insert_index..preview.insert_index + preview.inserted_count;
    let cells: Vec<_> = (0..preview.tiles.len()).filter_map(|index| {
        let target = if inserted.contains(&index) { FormTarget::Grip(index) } else { FormTarget::Option(index) };
        let tile = ctx.parts().overlay_hit(hit.mount, &OverlayPart::Form(FormPart { item: DialogItem::ToolPreview, target }))?;
        Some((index, ctx.rect_of(tile)?))
    }).collect();
    match part.target {
        FormTarget::Grip(grabbed) if !ev.yields_to(ctx.state().phone.tool_preview.as_ref().map(|drag| drag.reorder.press_id())) && ctk::Pickup::Immediate.lifts(ev) => {
            let cells: Vec<_> = cells.into_iter().map(|(_, rect)| rect).collect();
            let reorder = ctk::ReorderDrag::pickup(grabbed, ev, *cells.get(grabbed)?);
            ctx.state_mut().phone.tool_preview = Some(ToolPreviewDrag { reorder, picker: picker.id, cells, insert_index: preview.insert_index });
            Some(Update::consumed().with_capture().with_rebuild())
        }
        FormTarget::Option(_) => {
            let landscape = ctx.layout().resolved.as_ref().and_then(|r| r.phone.as_ref()).is_some_and(|phone| phone.landscape);
            Some(button_pointer_update(ev, || ctk::drop_slot(cells, ev.pos, !landscape)
                .map_or_else(Update::consumed, |slot| insert(preview.insert_before(preview.gap_insert_index(slot.gap))))))
        }
        _ => None,
    }
}

pub(crate) fn handle_popups_secondary(ctx: &CapyEventCtx<'_>, ev: &ctk::SecondaryClickEvent) -> Update<AppIntent> {
    if !ev.source.is_secondary() {
        return Update::ignored();
    }
    let Some(capture) = ctx.snapshot().and_then(|s| s.preferences.as_ref().as_ref()).and_then(|p| p.capture.as_ref()) else {
        return Update::ignored();
    };
    if !capture.accepts_secondary_click() {
        return Update::ignored();
    }
    let chord = layer_ui::KeyChord::new(layer_ui::RIGHT_MOUSE_BUTTON, crate::command_modifiers(ev.modifiers));
    Update::intent(AppIntent::from(UiAction::Preferences {
        action: layer_ui::PreferenceAction::RecordShortcut { chord },
    }))
}

pub(crate) fn handle_popups_pointer(
    ctx: &mut CapyEventCtx<'_>, hit: Option<LocalHit>, pressed_part: Option<LocalHit>, ev: &PointerEvent,
) -> Update<AppIntent> {
    if ev.source.is_secondary() {
        return ctk::press_hold_update(
            ev,
            || {
                let accepts = ctx.snapshot()
                    .and_then(|s| s.preferences.as_ref().as_ref())
                    .and_then(|p| p.capture.as_ref())
                    .is_some_and(layer_ui::ShortcutCapture::accepts_secondary_click);
                if !accepts {
                    return Update::ignored();
                }
                let chord = layer_ui::KeyChord::new(layer_ui::RIGHT_MOUSE_BUTTON, crate::command_modifiers(ev.modifiers));
                Update::intent(AppIntent::from(UiAction::Preferences {
                    action: layer_ui::PreferenceAction::CaptureButton { chord, pressed: true },
                })).with_capture()
            },
            || {
                let chord = layer_ui::KeyChord::new(layer_ui::RIGHT_MOUSE_BUTTON, layer_ui::Modifiers::default());
                Update::intent(AppIntent::from(UiAction::Preferences {
                    action: layer_ui::PreferenceAction::CaptureButton { chord, pressed: false },
                }))
            },
        );
    }
    if ctx.state().dialogs.swiping_by(ev) { return swipe_pointer(ctx, ev); }
    if let Some(update) = tool_preview_pointer(ctx, pressed_part.or(hit), ev) { return update; }
    let on_sheet_grip = hit.and_then(|h| ctx.parts().form_part(h)).is_some_and(|p| p.item == DialogItem::SheetGrip);
    let layout = ctx.layout_arc();
    if let Some(upd) = crate::phone::handle_sheet_grip_pointer(ctx.state_mut(), &layout, ev, on_sheet_grip, false) {
        return upd;
    }
    if let Some(h) = hit && let Some(upd) = crate::phone::overlay_footer_pointer_update(ctx, h, ev) {
        return upd;
    }
    let over_input = ev.phase == PointerPhase::Down
        && hit.and_then(|h| ctx.parts().with_overlay(h, |p| matches!(p, OverlayPart::CommandSearchInput))).unwrap_or(false);
    let selection = ctx.state_mut().command_search.field_mut().pointer(ev, over_input).flat_map(|event| match event {
        ctk::TextFieldEvent::Edited(text) => Update::intent(AppIntent::from(UiAction::CommandSearch { action: CommandSearchAction::Query { text } })),
        _ => Update::ignored(),
    });
    if selection.consumed { return selection; }
    let press = hit.and_then(|h| {
        let part = ctx.parts().with_overlay(h, |p| match p { OverlayPart::Form(part) => Some(*part), _ => None }).flatten()?;
        let dialog = ctx.snapshot().and_then(OpenDialog::of);
        let slider = dialog.and_then(|dialog| dialog.slider(part.item)).map(|(numeric, value)| (numeric.clone(), value));
        Some((part, ctx.rect_of(h)?, slider, reorder_rows(ctx, part)))
    });
    let focused = ctx.focused();
    let state = ctx.state_mut();
    let (dialogs, shell) = (&mut state.dialogs, &mut state.shell);
    let form = dialogs.input(press.as_ref().map(|(part, rect, slider, reorder)| FormPress { part: *part, rect: *rect,
        slider: slider.as_ref().map(|(numeric, value)| (numeric, *value)), reorder: reorder.clone() }), ev, focused, || shell.next_action_seq());
    let update = form_update(ctx, form);
    let Some(part) = pressed_part.filter(|_| !update.consumed) else { return update };
    let activation = || ctx.parts().with_overlay(part, |p| popup_part_update(ctx, p, part)).unwrap_or_else(Update::ignored);
    if ev.phase == PointerPhase::Down && !activation().consumed { return update; }
    ctk::button_pointer_update(ev, activation)
}

fn reorder_rows(ctx: &CapyEventCtx<'_>, part: FormPart<DialogItem>) -> Option<(Vec<(usize, Rect)>, usize)> {
    let count = ctx.snapshot().and_then(OpenDialog::of)?.reorderable(part.item)?;
    let mut rows: Vec<_> = ctx.hits().iter().filter_map(|(rect, hit)| ctx.parts().with_overlay(*hit, |p| match p {
        OverlayPart::Form(FormPart { item, target: FormTarget::Option(row) }) if *item == part.item => Some((*row, *rect)),
        _ => None,
    }).flatten()).collect();
    rows.sort_by_key(|(row, _)| *row);
    rows.dedup_by_key(|(row, _)| *row);
    Some((rows, count))
}

pub(crate) fn form_update(ctx: &CapyEventCtx<'_>, update: Update<FormEvent<DialogItem>>) -> Update<AppIntent> {
    let state = ctx.state();
    let dialog = ctx.snapshot().filter(|s| s.progress.is_none()).and_then(OpenDialog::of);
    let action = |action: Option<UiAction>| action.map_or_else(Update::consumed, |action| Update::intent(AppIntent::from(action)));
    update.flat_map(|event| match (event, &dialog) {
        (FormEvent::Press(node), _) => overlay_click(ctx, node).unwrap_or_else(Update::consumed),
        (FormEvent::Reset(_), _) => Update::consumed(),
        (FormEvent::Escape(_), None) => overlay_click(ctx, layer_ui_kit::components::header::ids::PROGRESS_CANCEL_NODE_ID).unwrap_or_else(Update::consumed),
        (_, None) => Update::consumed(),
        (FormEvent::Text(item, event), Some(dialog)) => action(dialog.commit(item, &event, &state.dialogs)),
        (FormEvent::Number(item, value), Some(dialog)) => action(dialog.number(item, value)),
        (FormEvent::Reorder { from, to, .. }, Some(dialog)) => action(dialog.reorder(from, to)),
        (FormEvent::ReorderCards { item, order }, _) => {
            let live = state.snapshot.as_deref().or_else(|| ctx.snapshot()).filter(|s| s.progress.is_none()).and_then(OpenDialog::of);
            action(live.and_then(|d| d.reorder_cards(item, &order)))
        }
        (FormEvent::Escape(focused), Some(dialog)) => action(dialog.escape(single_pane_in(ctx), focused.or_else(|| dialog.focused_item(ctx.focused())))),
        (FormEvent::Contact { item, phase, point, start, rect, .. }, Some(dialog)) => action(dialog.contact(item, phase, point, start, rect)),
        (FormEvent::Slide(item, _, value, _), Some(dialog)) => action(dialog.number(item, f64::from(value))),
        (FormEvent::Scrub { item, phase, pixels, modifiers }, Some(dialog)) => action(dialog.scrub(item, phase, pixels, modifiers)),
        (FormEvent::Step { item, steps, modifiers }, Some(dialog)) => action(dialog.step(item, steps, modifiers)),
        (FormEvent::Clipboard(command), Some(dialog)) => dialog.clipboard(command).map_or_else(Update::consumed, |effect| Update::consumed().with_effect(effect)),
        (FormEvent::Key { item, key }, Some(dialog)) => action(dialog.key(item, &key)),
    })
}

pub(crate) fn presentation(snap: Option<&UiSnapshot>, resolved: Option<&layer_ui::ResolvedLayout>, viewport: [f32; 2], visible: Bounds, role: DialogRole) -> DialogPresentation {
    let phone = resolved.and_then(|r| r.phone.as_ref());
    snap.map_or_else(
        || layer_ui::dialog_presentation_for_phone(role, viewport, phone, visible),
        |snap| snap.dialog_presentation(role, viewport, phone, visible),
    )
}

pub(crate) fn shows_page(state: &HostState) -> bool {
    single_pane(state) && state.snapshot.as_deref().and_then(OpenDialog::of).is_some_and(|dialog| !matches!(dialog, OpenDialog::Refine(_) | OpenDialog::Separation(_)))
}

fn single_pane(state: &HostState) -> bool {
    let vp = state.last_viewport;
    presentation(state.snapshot.as_deref(), state.layout.resolved.as_deref(), vp, Bounds { x: 0.0, y: 0.0, width: vp[0], height: vp[1] }, DialogRole::Editor).single_pane()
}

fn single_pane_in(ctx: &CapyEventCtx<'_>) -> bool {
    let vp = ctx.state().last_viewport;
    presentation(ctx.snapshot(), ctx.hit_layout().resolved.as_deref(), vp, Bounds { x: 0.0, y: 0.0, width: vp[0], height: vp[1] }, DialogRole::Editor).single_pane()
}

fn alert_prompt(state: &HostState) -> Option<AlertPrompt> {
    let kept = state.snapshot.as_deref().is_some_and(|s| s.discards_kept);
    AlertPrompt::top(state.pending_close_confirm().map(|(id, heading)| (id, heading.to_owned(), kept)), state.window_question.clone(), state.session_recovery.clone())
}

fn alert_update(state: &HostState, part: Option<OverlayPart>) -> Update<AppIntent> {
    let command = match part {
        Some(OverlayPart::CloseConfirmAction { id, decision }) if state.pending_close_confirm().is_some_and(|(pending, _)| pending == id) =>
            SessionCommand::CloseConfirm(id, decision),
        Some(OverlayPart::WindowAnswer { serial, proceed }) if state.window_question.is_some() => SessionCommand::WindowAnswer(serial, proceed),
        Some(OverlayPart::SessionRecoveryAction { serial, choice }) if state.session_recovery.is_some() => SessionCommand::SessionRecovery(serial, choice),
        _ => return Update::consumed(),
    };
    Update::intent(AppIntent::Session(command))
}

fn dialog_part_update(ctx: &CapyEventCtx<'_>, part: FormPart<DialogItem>, hit: LocalHit) -> Update<AppIntent> {
    let state = ctx.state();
    let Some(snapshot) = ctx.snapshot() else { return Update::consumed() };
    let Some(dialog) = OpenDialog::of(snapshot) else { return Update::consumed() };
    let node = OverlayPart::Form(part).node();
    if let Some(step) = state.dialogs.step(part) { return form_update(ctx, Update::intent(step)); }
    let update = match dialog.activate(part, single_pane_in(ctx), &state.dialogs, snapshot) {
        Some(Activation::Action(action)) => Update::intent(AppIntent::from(action)),
        Some(Activation::Effect(effect)) => Update::consumed().with_effect(effect),
        Some(Activation::Copy { text, target }) => Update::intent(AppIntent::Copy { text, target }),
        Some(Activation::Sequence(actions)) => actions.into_iter().fold(Update::consumed(), |mut update, action| {
            update.push_intent(AppIntent::from(action));
            update
        }),
        Some(Activation::Menu(model)) => open_dialog_menu(ctx, part, hit, node, model),
        Some(Activation::MenuAfter(contact, model)) => {
            let mut update = open_dialog_menu(ctx, part, hit, node, model);
            update.push_intent(AppIntent::from(contact));
            update
        }
        None => Update::consumed(),
    };
    match node { Some(node) => update.with_focus(node), None => update }
}

fn open_dialog_menu_item(state: &HostState) -> Option<DialogItem> {
    match state.popups.open_menu_key() {
        Some(AppPopupKey::Dialog(item) | AppPopupKey::DialogValue(item)) => Some(*item),
        _ => None,
    }
}

fn open_dialog_menu(ctx: &CapyEventCtx<'_>, part: FormPart<DialogItem>, hit: LocalHit, node: Option<NodeId>, model: layer_ui::ContextMenu) -> Update<AppIntent> {
    let target = match part.target {
        FormTarget::Toggle(index) => FormTarget::MenuAnchor(index),
        _ => FormTarget::Value,
    };
    let value = ctx.rect_of(LocalHit::probe(hit.mount, OverlayPart::Form(FormPart { target, ..part }).part_key()));
    let (anchor, key) = match value {
        Some(value) => (value, AppPopupKey::DialogValue(part.item)),
        None => (ctx.rect_of(hit).unwrap_or_default(), AppPopupKey::Dialog(part.item)),
    };
    Update::intent(MenuSource::Frozen(key, std::sync::Arc::new(model)).open(anchor, Some((hit.mount, node))))
}

fn popup_part_update(ctx: &CapyEventCtx<'_>, part: &OverlayPart, hit: LocalHit) -> Update<AppIntent> {
    use OverlayPart as P;
    let state = ctx.state();
    if let Some(prompt) = alert_prompt(state) {
        let part = if *part == P::DialogScrim { prompt.escape(DialogEscape::Cancel) } else { Some(part.clone()) };
        return alert_update(state, part);
    }
    if let Some(job) = state.snapshot.as_deref().and_then(|s| s.progress.as_deref()) {
        return match part {
            P::ProgressCancel { job: cancel } if *cancel == job.job && job.cancellable => Update::intent(AppIntent::Session(SessionCommand::CancelRequest(job.job))),
            _ => Update::consumed(),
        };
    }
    if let P::CanvasBarAction { enabled: true, .. } = part {
        return canvas_part_intent(ctx, part, hit).map_or_else(Update::consumed, Update::intent);
    }
    if let P::Form(form) = part { return dialog_part_update(ctx, *form, hit); }
    if *part == P::DialogScrim && let Some(action) = ctx.snapshot().and_then(OpenDialog::of).and_then(|dialog| dialog.dismiss_sheet().or_else(|| dialog.dismiss())) {
        return Update::intent(AppIntent::from(action));
    }
    if ctx.snapshot().is_some_and(modal_open) { return Update::consumed(); }
    if matches!(part, P::NoticeAction { .. } | P::WorkspaceStatusAction { .. }) {
        return canvas_part_intent(ctx, part, hit).map_or_else(Update::consumed, Update::intent);
    }
    let Some(search) = state.snapshot.as_deref().and_then(|s| s.command_search.as_ref().as_ref()) else { return Update::ignored() };
    match part {
        P::DialogScrim | P::CommandSearchClose => Update::intent(AppIntent::from(UiAction::CommandSearch { action: CommandSearchAction::Close })),
        P::CommandSearchInput => Update::consumed().with_focus(a11y::COMMAND_SEARCH_NODE_ID),
        P::CommandSearchResult(id) if let Some(result) = search.results.iter().find(|r| &r.id == id) => {
            let action = if result.enabled {
                let value = search.parameter.as_ref().map(|_| state.command_search.committed_text());
                CommandSearchAction::Execute { id: id.clone(), value }
            } else {
                CommandSearchAction::Select { id: id.clone() }
            };
            Update::intent(AppIntent::from(UiAction::CommandSearch { action }))
        }
        _ => Update::consumed(),
    }
}

fn overlay_hit(ctx: &CapyEventCtx<'_>, node: NodeId) -> Option<LocalHit> {
    ctx.hits().iter().map(|(_, hit)| *hit).find(|hit| ctx.parts().with_overlay(*hit, |part| part.node() == Some(node)) == Some(true))
}

fn scrolled_away_result_hit(ctx: &CapyEventCtx<'_>, node: NodeId) -> Option<LocalHit> {
    let mount = overlay_hit(ctx, a11y::COMMAND_SEARCH_NODE_ID)?.mount;
    ctx.parts().overlay_find_node(mount, node).filter(|(_, part)| matches!(part, OverlayPart::CommandSearchResult(_))).map(|(hit, _)| hit)
}

pub(crate) fn overlay_click(ctx: &CapyEventCtx<'_>, node: NodeId) -> Option<Update<AppIntent>> {
    let hit = overlay_hit(ctx, node)
        .or_else(|| ctx.focus_hit(node))
        .or_else(|| scrolled_away_result_hit(ctx, node))?;
    ctx.parts().with_overlay(hit, |part| match part {
        OverlayPart::CanvasBarAction { .. } | OverlayPart::CanvasBarMenu { .. } | OverlayPart::NoticeAction { .. } | OverlayPart::RestartCanvas
            | OverlayPart::CopyError | OverlayPart::WorkspaceStatusAction { .. } | OverlayPart::ImportCompareBack =>
            canvas_part_intent(ctx, part, hit).map_or_else(Update::consumed, Update::intent),
        _ => popup_part_update(ctx, part, hit),
    })
}

fn modal_key(ctx: &mut CapyEventCtx<'_>, key: &KeyPress) -> Option<Update<AppIntent>> {
    if ctx.snapshot().is_some_and(key_capture) { return Some(Update::ignored()); }
    let focused = ctx.focused();
    ctx.snapshot().is_some_and(modal_open).then(|| {
        if ctk::text_edit::context_menu_key(key) && let Some((node, hit)) = focused.and_then(|node| Some((node, overlay_hit(ctx, node)?))) && let Some(update) = ctx.show_context_hit(hit, node) { return update; }
        let surface = focused.and_then(|node| ctx.hits().iter().find_map(|(_, hit)| ctx.parts().with_overlay(*hit, |part| match part {
            OverlayPart::Form(form) if form.target == FormTarget::Surface && part.node() == Some(node) => Some(form.item),
            _ => None,
        }).flatten()));
        let dialog = ctx.snapshot().and_then(OpenDialog::of);
        let editing = ctx.state().dialogs.focused(focused);
        if editing.is_none() && dialog.as_ref().is_some_and(|dialog| dialog.types_to_search(key)) { return Update::ignored(); }
        if let Some(node) = dialog.and_then(|dialog| dialog.search_arrow(focused, key)).filter(|_| !editing.is_some_and(ctk::TextField::is_composing)) {
            return Update::consumed().with_focus(node);
        }
        let now = ctx.now_ns();
        let form = ctx.state_mut().dialogs.key(focused, surface, key, now);
        form_update(ctx, form)
    })
}

pub(crate) fn handle_popups_ime(ctx: &mut CapyEventCtx<'_>, ime: &ctk::ImeEvent) -> Update<AppIntent> {
    let focused = ctx.focused();
    if let Some(form) = ctx.state_mut().dialogs.ime(focused, ime) { return form_update(ctx, form); }
    let state = ctx.state_mut();
    let action = state.command_search.handle_ime(ime);
    search_update(state, action)
}

pub(crate) fn handle_popups_focus_lost(ctx: &mut CapyEventCtx<'_>, node: NodeId) -> Update<AppIntent> {
    let _ = ctx.state_mut().command_search.field_mut().blur(node);
    let form = ctx.state_mut().dialogs.blur(node);
    form_update(ctx, form)
}

fn menu_style_for_state(state: &HostState, key: Option<&AppPopupKey>) -> ctk::MenuStyle {
    menu_style(&state.frame_theme(None), key)
}

fn menu_style(theme: &layer_ui_kit::CapyTheme, key: Option<&AppPopupKey>) -> ctk::MenuStyle {
    let presentation = key.and_then(AppPopupKey::menu_target).map(layer_ui::MenuTarget::presentation);
    theme.popup_menu_style(key.map(AppPopupKey::menu_class).unwrap_or_default(), presentation)
}

pub(crate) fn handle_popups_key(
    ctx: &mut CapyEventCtx<'_>, key: &KeyPress, phase: ctk::KeyPhase, now_ns: u64,
) -> Update<AppIntent> {
    let focused = ctx.focused();
    let search_focused = focused == Some(a11y::COMMAND_SEARCH_NODE_ID);
    let s = ctx.state_mut();
    if let Some(prompt) = alert_prompt(s) {
        let part = match dialog_key(key) {
            DialogKey::Traverse => return Update::ignored(),
            DialogKey::Swallow => None,
            DialogKey::Escape => prompt.escape(dialog_escape(false, false, false)),
            DialogKey::Activate => Some(prompt.activate(focused)),
        };
        return alert_update(s, part);
    }
    if s.popups.top_menu().is_none() && let Some(update) = modal_key(ctx, key) { return update; }
    let s = ctx.state_mut();
    if s.popups.top_menu().is_some() && !(search_focused && s.command_search.field().is_composing()) {
        let style = menu_style_for_state(s, s.popups.open_menu_key());
        let vp = s.popups.viewport();
        return match s.popups.handle_menu_key(key, &style, vp, now_ns) {
            MenuKeyOutcome::Moved(_)
            | MenuKeyOutcome::OpenedSubmenu | MenuKeyOutcome::ClosedSubmenu | MenuKeyOutcome::ClosedAll => {
                Update::consumed().with_rebuild()
            }
            MenuKeyOutcome::Activated { action, .. } => {
                let mut upd = Update::consumed().with_rebuild();
                if let Some(a) = action { upd.push_intent(AppIntent::from(a)); }
                upd
            }
            MenuKeyOutcome::Ignored => Update::consumed(),
        };
    }
    let has_search = s.snapshot.as_deref().is_some_and(|snap| snap.command_search.is_some());
    if !has_search && let Some(node) = focused && crate::panels::activation_key(key)
        && let Some(update) = overlay_click(ctx, node)
    {
        return update;
    }
    let s = ctx.state_mut();
    if has_search && !s.command_search.field().is_composing() && (key.modifiers.primary() || key.utf8.is_empty())
        && s.snapshot.as_deref().is_some_and(|snap| crate::command_shortcut(snap, key, layer_ui::CommandId::SearchCommands))
    {
        return match phase {
            ctk::KeyPhase::Down(_) => Update::intent(AppIntent::from(UiAction::Invoke { command: layer_ui::CommandId::SearchCommands })),
            ctk::KeyPhase::Repeat => Update::consumed(),
        };
    }
    let allow_move = s.snapshot.as_deref().and_then(|snap| snap.command_search.as_ref().as_ref()).is_some_and(|search| search.parameter.is_none());
    let action = s.command_search.handle_key(key, allow_move);
    search_update(s, action)
}

fn command_search_paint<'a>(
    state: &'a HostState, view: &'a layer_ui::CommandSearchView, scrollbars: &'a ctk::ScrollbarReveal,
) -> layer_ui_kit::components::header::overlays::CommandSearchPaint<'a, PropertyTarget> {
    let state_search = &state.command_search;
    layer_ui_kit::components::header::overlays::CommandSearchPaint {
        view, state: state_search, pool: &state.allocator, scroll_key: PropertyTarget::Scroll(state_search.results().key()), scrollbars,
    }
}

pub(crate) fn search_update(state: &HostState, update: Option<Update<SearchKeyAction>>) -> Update<AppIntent> {
    let Some(update) = update else { return Update::ignored() };
    let phone = state.layout.resolved.as_deref().is_some_and(|r| r.phone.is_some());
    let query = || state.command_search.query_text();
    let mut out = update.flat_map(|action| {
        let action = match action {
            SearchKeyAction::Back => CommandSearchAction::Back,
            SearchKeyAction::Commit if phone => CommandSearchAction::Search { text: query() },
            SearchKeyAction::Commit => CommandSearchAction::Commit { text: query() },
            SearchKeyAction::Move(delta) => CommandSearchAction::Move { delta },
            SearchKeyAction::QueryEdited => CommandSearchAction::Query { text: query() },
            SearchKeyAction::Editing => return Update::consumed(),
        };
        Update::intent(AppIntent::from(UiAction::CommandSearch { action }))
    }).with_ime_changed();
    if !phone {
        out.ops.retain(|op| !matches!(op, ctk::UpdateOp::Blur(_)));
    }
    out
}

pub(crate) fn is_active_menu_valid(
    state: &HostState, mounts: &ctk::MountRegistry<ComponentKey>, snap: &layer_ui::UiSnapshot,
    check_hits: bool,
) -> bool {
    let checked = check_hits.then_some((&*state.layout.hits, &state.layout.parts));
    state.popups.open_menu_key().is_none_or(|key| menu_is_live(state, mounts, snap, key, state.popups.opener(), checked))
}
pub(crate) fn is_active_menu_valid_in(
    state: &HostState, mounts: &ctk::MountRegistry<ComponentKey>, snap: &layer_ui::UiSnapshot,
    hits: &ctk::OwnedHits<LocalHit, ComponentKey>, parts: &crate::targets::ScenePartTables,
) -> bool {
    state.popups.open_menu_key().is_none_or(|key| menu_is_live(state, mounts, snap, key, state.popups.opener(), Some((hits, parts))))
}
fn menu_is_live(
    state: &HostState, mounts: &ctk::MountRegistry<ComponentKey>, snap: &layer_ui::UiSnapshot,
    key: &AppPopupKey, opener: Option<(MountId, Option<NodeId>)>,
    checked: Option<(&ctk::OwnedHits<LocalHit, ComponentKey>, &crate::targets::ScenePartTables)>,
) -> bool {
    use crate::header::HeaderPart as H;
    if opener.is_some_and(|(mount, _)| !mounts.is_live(mount)) { return false; }
    let opener_live = |part: &dyn Fn(&H) -> bool| match checked {
        None => true,
        Some(_) if opener.is_none() => true,
        Some((hits, parts)) => hits.iter().any(|(_, h)| parts.with_header(*h, part) == Some(true)),
    };
    let same_document = || state.snapshot.as_deref().and_then(active_document_id_str) == active_document_id_str(snap);
    match key {
        AppPopupKey::Application(menu) => !snap.layout.workspace.zen_mode &&
            opener_live(&|p: &H| matches!(p, H::MenuButton(m) if m == menu)),
        AppPopupKey::Context { workspace, target } => snap.layout.workspace_id == *workspace && snap.context_menu(*target).is_some(),
        AppPopupKey::WorkspaceSwitcher => snap.workspace_switcher_menu.is_some() &&
            opener_live(&|p: &H| matches!(p, H::WorkspaceCompact)),
        AppPopupKey::WorkspaceOptions => snap.workspace_switcher_options.is_some() &&
            opener_live(&|p: &H| matches!(p, H::WorkspaceOptions)),
        AppPopupKey::WorkspaceOptionsAt => snap.workspace_switcher_options.is_some(),
        AppPopupKey::DrawingSelector => snap.drawing_selector_menu.is_some() &&
            opener_live(&|p: &H| matches!(p, H::DrawingTabCompact { .. })),
        AppPopupKey::HeaderOverflow { zone } => opener_live(&|p: &H| matches!(p, H::Overflow { zone: z } if z == zone)),
        AppPopupKey::ColorContext { context, .. } => snap.color_menu_context.is_some_and(|live| live.edit == *context)
            && same_document(),
        AppPopupKey::PanelContext(scope) => scope.is_live(snap),
        AppPopupKey::LayerContext { request, target, .. } => {
            same_document()
                && snap.document.document_file.epoch == target.document_epoch
                && snap.document.layer_tools.editing_layer.as_ref().is_some_and(|l| l.id == target.layer && l.mask_selected == target.mask)
                && crate::popup::layer_context_menu(snap, *request, *target).is_some()
        }
        AppPopupKey::LayerBlend { document_id, layer_id, opener_mount } => key.published_model(snap).is_some()
            && opener.is_some_and(|(mount, _)| mount == *opener_mount)
            && match checked {
                None => true,
                Some((hits, parts)) => hits.iter().any(|(_, h)| matches!(
                    parts.panel_for_mount(*opener_mount, *h), Some(PanelPart::LayerBlendButton { document_id: doc, layer_id: id, .. })
                        if id == *layer_id && doc == *document_id)),
            },
        AppPopupKey::CanvasBarMenu { context, id } => {
            same_document()
                && snap.canvas_bar_menu(*context, *id).is_some()
                && match checked {
                    None => true,
                    Some((hits, parts)) => hits.iter().any(|(_, h)|
                        parts.with_overlay(*h, |p| matches!(p,
                            OverlayPart::CanvasBarMenu { context: c, id: key, enabled: true, .. } if c == context && key == id)) == Some(true)
                        || parts.with_panel(*h, |_, p| matches!(p,
                            PanelPart::Menu { key, .. } if key.canvas_bar == Some((*context, *id)))) == Some(true)),
                }
        }
        AppPopupKey::BrushSettings { preset, .. } => snap.brush_settings.as_ref().is_some_and(|view| {
            view.page == layer_ui::LibraryPage::Library || (view.available && view.preset == *preset)
        }),
        AppPopupKey::BrushLibrary { .. } => snap.brush_settings.as_ref().is_some_and(|view| view.page == layer_ui::LibraryPage::Library),
        AppPopupKey::Dialog(crate::dialogs::DialogItem::Brush(_)) => snap.brush_settings.is_some(),
        AppPopupKey::Dialog(_) | AppPopupKey::DialogValue(_) => OpenDialog::of(snap).is_some(),
        AppPopupKey::GalleryItem | AppPopupKey::GallerySidebar | AppPopupKey::GalleryPath => {
            snap.gallery.screen == layer_ui::gallery::ScreenMode::Gallery
                && opener.and_then(|(_, node)| node).is_some_and(|node| {
                    crate::gallery::gallery_menu_live(state, snap, key, opener, node)
                })
        }
        AppPopupKey::GalleryMore | AppPopupKey::GalleryFiles | AppPopupKey::GalleryImport | AppPopupKey::GalleryBulkMore => {
            snap.gallery.screen == layer_ui::gallery::ScreenMode::Gallery
                && checked.zip(opener.and_then(|(_, node)| node)).is_none_or(|((hits, parts), node)| {
                    hits.iter().any(|(_, h)| parts.gallery(*h).is_some_and(|part| part.node() == node))
                })
        }
        AppPopupKey::GalleryNew | AppPopupKey::GalleryEmpty | AppPopupKey::GalleryCapy => {
            snap.gallery.screen == layer_ui::gallery::ScreenMode::Gallery
        }
        AppPopupKey::TextEdit => true,
    }
}

fn placed_anchor(snap: &layer_ui::UiSnapshot, key: &AppPopupKey, anchor: Rect, viewport: [f32; 2]) -> ctk::overlay::PopupAnchor {
    let clear = key.context_target().and_then(|target| snap.layout_input
        .toolbar_menu_anchor(target, layer_ui_kit::rect_to_bounds(anchor), &snap.layout_input.resolve(viewport)));
    clear.map_or(anchor.into(), |(bounds, edge)| ctk::overlay::PopupAnchor {
        rect: layer_ui_kit::bounds_to_rect(bounds),
        side: match edge {
            layer_ui::Edge::Top => ctk::PlacementSide::Top,
            layer_ui::Edge::Bottom => ctk::PlacementSide::Bottom,
            layer_ui::Edge::Left => ctk::PlacementSide::Left,
            layer_ui::Edge::Right => ctk::PlacementSide::Right,
        },
    })
}

fn selection_popover_anchor(
    state: &HostState, mounts: &ctk::MountRegistry<ComponentKey>, opener: Option<(MountId, Option<NodeId>)>,
    key: &AppPopupKey, anchor: Rect,
) -> Option<ctk::overlay::PopupAnchor> {
    let from_popover = opener.and_then(|(m, _)| mounts.key_of(m))
        .is_some_and(|k| *k == ComponentKey::Panel(crate::hit::PanelSlot::SettingsBarPopover, layer_ui::Panel::ToolSettings));
    let pop = (from_popover && matches!(key, AppPopupKey::CanvasBarMenu { context, .. } if context.kind == layer_ui::CanvasBarKind::Selection))
        .then_some(state.layout.settings_bar_popover)??;
    Some(ctk::overlay::PopupAnchor { rect: Rect::new(pop.x, anchor.y, pop.width, anchor.height), side: ctk::PlacementSide::Right })
}

fn menu_style_for_submenu(mut style: ctk::MenuStyle) -> ctk::MenuStyle {
    style.anchor_align = ctk::PlacementAlign::Start;
    style.anchor_gap = style.submenu_gap;
    style.has_pointer = false;
    style
}

pub(crate) fn refresh_active_menu(
    state: &mut HostState, mounts: &ctk::MountRegistry<ComponentKey>,
    previous: Option<&layer_ui::UiSnapshot>, theme: Option<&layer_ui_kit::CapyTheme>,
) -> bool {
    let (Some(snap), Some(key)) = (state.snapshot.as_deref(), state.popups.open_menu_key()) else { return false };
    let side_anchor = state.popups.root_menu()
        .and_then(|root| selection_popover_anchor(state, mounts, state.popups.opener(), key, root.anchor_rect));
    let mut style = theme.map_or_else(|| menu_style_for_state(state, Some(key)), |t| menu_style(t, Some(key)));
    if side_anchor.is_some() { style = menu_style_for_submenu(style); }
    let sections = key.model(snap, previous)
        .map(|model| menu_sections(&model, snap.settings.platform, &snap.settings.localization));
    let anchor = side_anchor.or_else(|| state.popups.root_menu().map(|root| placed_anchor(snap, key, root.anchor_rect, state.layout.viewport)));
    let refreshed = state.popups.refresh_menu(sections, anchor, &style);
    if refreshed {
        let HostState { shell, brush_settings, .. } = state;
        shell.popups.fill_pictures(|key| brush_settings.form.image(key));
    }
    refreshed
}

pub(crate) fn open_menu(
    components: &mut Components<CapyComponent>, state: &mut HostState, source: MenuSource,
    anchor: Rect, input_ns: u64, opener: Option<(MountId, Option<NodeId>)>, out: &mut ctk::WindowOutcome<AppIntent>,
) -> bool {
    let Some(snap) = state.snapshot.as_deref() else { return false };
    let (key, model) = match &source {
        MenuSource::Frozen(key, model) => (key, std::borrow::Cow::Borrowed(model.as_ref())),
        MenuSource::Published(key) => { let Some(model) = key.model(snap, None) else { return false }; (key, model) }
    };
    if !menu_is_live(state, components.mounts(), snap, key, opener, matches!(key, AppPopupKey::LayerBlend { .. }).then_some((&*state.layout.hits, &state.layout.parts))) { return false; }
    let side_anchor = selection_popover_anchor(state, components.mounts(), opener, key, anchor);
    if side_anchor.is_some() && state.popups.open_menu_key() == Some(key) {
        let _ = close_menu_in(components, state, input_ns, out);
        return false;
    }
    let sections = menu_sections(&model, snap.settings.platform, &snap.settings.localization);
    let mut style = menu_style_for_state(state, Some(key));
    let anchor = if let Some(side) = side_anchor {
        style = menu_style_for_submenu(style);
        side
    } else {
        placed_anchor(snap, key, anchor, state.layout.viewport)
    };
    let pages = matches!(key, AppPopupKey::WorkspaceSwitcher | AppPopupKey::WorkspaceOptions | AppPopupKey::WorkspaceOptionsAt);
    let opened = open_menu_popup(
        components, state, key.clone(), model.title.clone(), sections,
        anchor, &style, input_ns, opener, out, empty_event_ctx,
    );
    if opened {
        let HostState { shell, brush_settings, .. } = &mut *state;
        shell.popups.fill_pictures(|key| brush_settings.form.image(key));
        let reduced = state.motion.reduced_motion();
        if state.phone.dismiss_slider_preview_at(input_ns, reduced) || state.panels.dismiss_all_toolbar_previews() {
            out.needs_rebuild = true;
        }
        state.popups.prefer_submenu_pages(pages);
    }
    opened
}
pub(crate) fn close_menu_in(
    components: &mut Components<CapyComponent>, state: &mut HostState, now_ns: u64,
    out: &mut ctk::WindowOutcome<AppIntent>,
) -> bool {
    close_menu_popup(components, state, now_ns, out, empty_event_ctx)
}

fn overlay_reg(parts: &mut ctk::PartTable<OverlayPart>, mount: MountId, part: OverlayPart) -> LocalHit {
    parts.register_hit(mount, part.part_key(), part)
}

fn phone_alert_motion(
    out: &mut CapyPaintCtx<'_>,
    phone: &layer_ui::PhoneLayout,
    theme: &layer_ui_kit::CapyTheme,
    dialog: NodeId,
    transform: ctk_scene::TransformId,
    paint: impl FnOnce(&mut CapyPaintCtx<'_>),
) {
    let travel = (phone.viewport[1] - phone.sheet_layout(false).open.y).max(layer_ui::PhoneLayout::SHEET_MIN_EXPANDED);
    let motion = theme.metrics.motion.bottom_sheet(travel, out.reduced_motion());
    let pivot = [phone.viewport[0] * 0.5, phone.viewport[1] * 0.5];
    out.surface(dialog, motion, transform, pivot, paint);
}

#[allow(clippy::too_many_arguments)]
fn build_phone_popup(
    out: &mut CapyPaintCtx<'_>, mount: MountId, phone: &layer_ui::PhoneLayout,
    frame: &crate::host::BuildFrameCtx<'_>, preview_drag: Option<&ToolPreviewDrag>, loc: &layer_ui::Localizer, theme: &layer_ui_kit::CapyTheme,
    view: &mut DialogView<'_, DialogItem, PropertyTarget>, missing: &mut Vec<u64>,
) -> Option<ctk::PartTable<OverlayPart>> {
    use layer_ui_kit::components::header::overlays::{
        paint_alert_prompt_sheet, paint_page_alert_sheet, paint_page_form_scroll, paint_page_surface,
        paint_progress_sheet,
    };
    let base = |out: &mut CapyPaintCtx<'_>, notice: Option<NoticeToast<'_>>, workspace: Option<(&layer_ui::ManagerStatus, NoticePlacement)>, pages: Vec<PageDialog<'_, DialogItem, PropertyTarget>>, missing: &mut Vec<u64>| {
        if notice.is_none() && view.error.is_none() && workspace.is_none() && pages.is_empty() { return ctk::PartTable::new(); }
        mount_dialogs(out, ComponentKey::Popups, mount, loc, theme, DialogView {
            area: view.area, viewport: view.viewport, presentation: view.presentation, notice, error: view.error, workspace, search: None, alert: None, pages, progress: None, transforms: view.transforms,
        }, missing)
    };

    let alert_as_sheet = !view.presentation.is_floating();

    if alert_as_sheet && let Some(progress) = view.progress.take() {
        let overlay = out.begin_overlay();
        let mut parts = base(out, view.notice.take(), view.workspace.take(), std::mem::take(&mut view.pages), missing);
        let dialog = layer_ui_kit::components::header::ids::PROGRESS_DIALOG_NODE_ID;
        phone_alert_motion(out, phone, theme, dialog, (view.transforms)(dialog), |out| {
            paint_progress_sheet(out, &mut parts, ComponentKey::Popups, mount, phone, theme, &progress);
        });
        out.end_overlay(overlay);
        return Some(parts);
    }

    if alert_as_sheet && let Some(prompt) = view.alert.take() {
        let overlay = out.begin_overlay();
        let mut parts = base(out, view.notice.take(), view.workspace.take(), std::mem::take(&mut view.pages), missing);
        let dialog = match &prompt {
            AlertPrompt::CloseConfirm { .. } => layer_ui_kit::components::header::ids::CLOSE_CONFIRM_DIALOG_NODE_ID,
            AlertPrompt::Window(_) => layer_ui_kit::components::header::ids::WINDOW_QUESTION_DIALOG_NODE_ID,
            AlertPrompt::SessionRecovery(_) => layer_ui_kit::components::header::ids::SESSION_RECOVERY_DIALOG_NODE_ID,
        };
        phone_alert_motion(out, phone, theme, dialog, (view.transforms)(dialog), |out| {
            paint_alert_prompt_sheet(out, &mut parts, ComponentKey::Popups, mount, phone, loc, theme, &prompt);
        });
        out.end_overlay(overlay);
        return Some(parts);
    }

    if let Some(top) = view.pages.last() {
        if alert_as_sheet && matches!(top.intent.frame, layer_ui::DialogFrame::Alert { .. }) {
            let (layer, top) = (view.pages.len() - 1, view.pages.pop().unwrap());
            let overlay = out.begin_overlay();
            let mut parts = base(out, view.notice.take(), view.workspace.take(), std::mem::take(&mut view.pages), missing);
            let dialog = layer_ui_kit::components::header::ids::page_dialog_node(layer);
            phone_alert_motion(out, phone, theme, dialog, (view.transforms)(dialog), |out| {
                paint_page_alert_sheet(out, &mut parts, ComponentKey::Popups, mount, phone, loc, theme, layer, &top, missing);
            });
            out.end_overlay(overlay);
            return Some(parts);
        }
        if view.pages.len() == 1 && let Some(picker) = frame.snapshot.and_then(|s| s.tool_picker.as_deref()) && let Some(preview) = picker.phone_preview.as_ref() {
            let (top, overlay) = (view.pages.pop().unwrap(), out.begin_overlay());
            let mut parts = base(out, view.notice.take(), view.workspace.take(), Vec::new(), missing);
            let (full, dialog) = (Rect::from_size(phone.viewport), layer_ui_kit::components::header::ids::page_dialog_node(0));
            let mut lifted = None;
            paint_page_surface(out, &mut parts, ComponentKey::Popups, mount, &top, dialog, view, theme, |out, parts, page| {
                let pad = theme.metrics.form.sheet_margin;
                let hdr_r = Rect::new(page.x, page.y, page.width, theme.metrics.form.header_height);
                layer_ui_kit::components::header::overlays::paint_page_header_bar(out, parts, ComponentKey::Popups, mount, dialog, &top, hdr_r, theme);
                let max_cols = phone.max_cols.max(1);
                let content_top = hdr_r.max_y() + theme.metrics.spacing.sm;
                let content_r = Rect::new(page.x + pad, content_top, (page.width - pad * 2.0).max(layer_ui::PhoneLayout::TILE_SIZE), (page.max_y() - pad - content_top).max(0.0));
                let (prev_rect, body_r) = layer_ui_kit::components::phone_sheet::PhoneGridPreviewLayout::insert_tools_split(
                    content_r, preview, max_cols, phone.landscape, phone.swapped, theme,
                );
                if let Some(prev_r) = prev_rect {
                    let color_pair = frame.snapshot.map(|s| crate::panels::color::color_pair(s, None));
                    let drag = preview_drag.filter(|drag| drag.picker == picker.id).map(|drag| layer_ui_kit::components::phone_sheet::PhoneGridPreviewDrag {
                        insert_index: drag.insert_index, offset: drag.reorder.drag.delta(),
                    });
                    let spec = layer_ui_kit::components::phone_sheet::PhoneGridPreviewSpec {
                        bounds: prev_r, preview, color_pair, max_cols, landscape: phone.landscape, swapped: phone.swapped, drag,
                    };
                    let layout = layer_ui_kit::components::phone_sheet::paint_phone_grid_preview(out, theme, &spec);
                    let inserted = preview.insert_index..preview.insert_index + preview.inserted_count;
                    for (index, &rect) in layout.tile_rects.iter().enumerate().filter(|(_, rect)| !rect.is_empty()) {
                        let target = if inserted.contains(&index) { FormTarget::Grip(index) } else { FormTarget::Option(index) };
                        let hit = overlay_reg(parts, mount, OverlayPart::Form(FormPart { item: DialogItem::ToolPreview, target }));
                        out.hit(rect, hit);
                    }
                    lifted = Some((spec, layout));
                }
                if !body_r.is_empty() {
                    let form_h = top.form.height(out, theme, body_r.width.max(layer_ui::PhoneLayout::TILE_SIZE), top.style) + pad;
                    let body_r = Rect::new(body_r.x, body_r.y, body_r.width, (page.max_y() - body_r.y).max(0.0));
                    paint_page_form_scroll(out, parts, ComponentKey::Popups, mount, dialog, &top, body_r, form_h, loc, theme, missing);
                }
            });
            out.set_base_rect(full, false);
            out.end_overlay(overlay);
            if let Some((spec, layout)) = lifted {
                layer_ui_kit::components::phone_sheet::paint_phone_grid_preview_lifted(out, theme, &spec, &layout);
            }
            return Some(parts);
        }
        return None;
    }

    None
}

#[cfg(test)]
mod tests {
    use crate::tests::OutcomeActions;
    use layer_ui::{ApplicationMenu, NoticeActionId};
    use super::*;
    use std::sync::Arc;
    use crate::host::{AppOutputOp, WorkspaceHost};
    use ctk::MouseButton;
    use ctk_scene::DrawCmd;
    use layer_ui::{
        CommandId, NOTICE_TIMEOUT_NS, Notice, NoticeAction, Platform, Theme, UiSession,
    };

    use crate::tests::{DummyRenderer, snapshot_of, test_session_for_viewport};

    fn make_session() -> UiSession<DummyRenderer> { test_session_for_viewport(Platform::Gtk, [1400, 900]) }

    #[test]
    fn canvas_notice_actions_and_host_error_stack_independently_and_activate_on_release() {
        let mut session = make_session();
        let _ = session.dispatch(UiAction::Invoke { command: CommandId::TransformSelectionOutline });
        let mut snap = snapshot_of(&mut session);
        {
            let host_snap = Arc::make_mut(&mut snap.host);
            host_snap.host_error = Some("Graphics context lost".into());
            host_snap.notice = Some(Notice {
                id: 42,
                name: "Locked layer".into(),
                text: "Cannot paint on a locked layer.".into(),
                actions: vec![NoticeAction {
                    id: NoticeActionId::NewPaintLayer,
                    label: "New Paint Layer".into(),
                    enabled: true,
                    accent: true,
                    reason: None,
                }],
            });
        }
        let snap = Arc::new(snap);
        let mut host = WorkspaceHost::new();
        host.update_snapshot(Arc::clone(&snap), 0);
        let built = host.build_scene([1400.0, 900.0], 1.0, Some(true), 1_000);
        assert!(built.scene.display_list.commands.iter().any(|c| matches!(
            c,
            DrawCmd::TextRun(run) if run.text.as_ref() == "Cannot paint on a locked layer."
        )));
        assert!(built.scene.display_list.commands.iter().any(|c| matches!(
            c,
            DrawCmd::TextRun(run) if run.text.as_ref() == "Graphics context lost"
        )));
        assert!(built.scene.display_list.commands.iter().any(|c| matches!(
            c,
            DrawCmd::TextRun(run) if run.text.as_ref() == "New Paint Layer"
        )));

        let tree = host.build_accessibility_tree();
        let find = |author: &str| tree.nodes.iter().find(|(_, n)| n.author_id() == Some(author)).map(|(_, n)| n.bounds().unwrap());
        let notice_b = find("canvas-notice").unwrap();
        let status_b = find("canvas-status").unwrap();
        let restart_b = find("restart-canvas").unwrap();
        let action_b = find("canvas-notice-action-0").unwrap();
        assert!(status_b.y1 <= notice_b.y0 + 1.0);
        assert!(restart_b.width() > 0.0);

        let pt = [(action_b.x0 + action_b.x1) as f32 * 0.5, (action_b.y0 + action_b.y1) as f32 * 0.5];
        let down = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pt, [1400.0, 900.0], 2_000));
        assert!(down.ops_besides_chrome().is_empty());
        let up_outside = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [5.0, 5.0], [1400.0, 900.0], 3_000));
        assert!(up_outside.ops.is_empty());

        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pt, [1400.0, 900.0], 4_000));
        let up_inside = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, pt, [1400.0, 900.0], 5_000));
        assert!(up_inside.ops.iter().any(|op| matches!(
            op,
            AppOutputOp::Action(SessionCommand::Ui { action: UiAction::Notice { id: 42, accept: true, action: Some(NoticeActionId::NewPaintLayer) }, .. })
        )));
    }

    #[test]
    fn command_search_shows_shortcuts_locations_reasons_and_an_empty_state() {
        let mut session = make_session();
        let texts = |session: &mut UiSession<DummyRenderer>, host: &mut WorkspaceHost, t: u64| {
            host.update_snapshot(Arc::new(snapshot_of(session)), t);
            host.build_scene([1400.0, 900.0], 1.0, Some(true), t).scene.display_list.commands.iter().filter_map(|c| match c {
                DrawCmd::TextRun(run) => Some(run.text.to_string()), _ => None,
            }).collect::<Vec<_>>()
        };
        let mut host = WorkspaceHost::new();
        session.dispatch(UiAction::Invoke { command: CommandId::SearchCommands }).unwrap();
        session.dispatch(UiAction::CommandSearch { action: CommandSearchAction::Query { text: "zoom in".into() } }).unwrap();
        let search = session.state().command_search.clone().unwrap();
        let shown = texts(&mut session, &mut host, 1_000);
        let zoom = search.results.iter().find(|r| !r.shortcut.is_empty()).expect("a result with a shortcut");
        assert!(shown.contains(&zoom.label) && shown.contains(&zoom.shortcut), "{shown:?}");
        assert!(search.detail.is_empty() && shown.contains(&zoom.location), "a usable command shows where it lives and no footer: {shown:?}");
        session.dispatch(UiAction::CommandSearch { action: CommandSearchAction::Query { text: "undo".into() } }).unwrap();
        assert!(texts(&mut session, &mut host, 1_500).contains(&"Nothing to undo".to_owned()), "an unavailable command says why");
        session.dispatch(UiAction::CommandSearch { action: CommandSearchAction::Query { text: "qqqzzzxx".into() } }).unwrap();
        let no_matches = session.localization().text(layer_ui::MessageId::NATIVE_SEARCH_NO_MATCHES).to_string();
        assert!(texts(&mut session, &mut host, 2_000).contains(&no_matches));
    }

    #[test]
    fn workspace_storage_status_offers_typed_actions_with_primary_accent_without_opening_the_manager() {
        use layer_ui::{ManagerAction, ManagerButton, ManagerStatus, WorkspaceCommand, WorkspaceView};
        let mut session = make_session();
        let mut snap = snapshot_of(&mut session);
        let loc = snap.settings.localization.clone();
        let theme = layer_ui_kit::CapyTheme::light_default();
        let accent_fg = theme.palette.accent_fg.0;
        let standard_fg = theme.palette.text.0;
        let save_new = ManagerButton::new(&loc, ManagerAction::SaveAsNew, true, false);
        let ignore = ManagerButton::new(&loc, ManagerAction::IgnoreConflict, true, true);
        let save_new_label = save_new.label.clone();
        let ignore_label = ignore.label.clone();
        snap.workspace_manager = Some(Arc::new(WorkspaceView {
            id: Some("ws-1".into()),
            conflict_id: 7,
            status: Some(ManagerStatus {
                text: "This workspace changed in another window or tab.".into(),
                error: true,
                actions: vec![save_new, ignore],
            }),
            ..Default::default()
        }));
        let mut host = WorkspaceHost::new();
        host.set_accessibility_active(true);
        host.update_snapshot(Arc::new(snap.clone()), 0);
        let built = host.build_scene([1400.0, 900.0], 1.0, Some(false), 1_000);
        assert!(built.scene.display_list.commands.iter().any(|c| matches!(c, DrawCmd::TextRun(run) if run.text.as_ref() == "This workspace changed in another window or tab.")));
        assert!(host.active_menu_popup().is_none() && !modal_open(host.snapshot().unwrap()), "a status alone opens no dialog");
        let tree = host.build_accessibility_tree();
        let buttons: Vec<_> = tree.nodes.iter().filter(|(_, n)| n.author_id() == Some("workspace-status-action")).collect();
        assert_eq!(buttons.len(), 2);
        let label_color = |commands: &[DrawCmd], label: &str| {
            commands.iter().find_map(|c| match c {
                DrawCmd::TextRun(run) if run.text.as_ref() == label => Some(run.color),
                _ => None,
            })
        };
        assert_eq!(label_color(&built.scene.display_list.commands, &save_new_label), Some(standard_fg), "Save as New Workspace must not be accent");
        assert_eq!(label_color(&built.scene.display_list.commands, &ignore_label), Some(accent_fg), "Ignore must be accent");

        let mut inputs = Vec::new();
        for (index, (_, node)) in buttons.iter().enumerate() {
            let r = node.bounds().unwrap();
            let pt = [(r.x0 + r.x1) as f32 * 0.5, (r.y0 + r.y1) as f32 * 0.5];
            let t = 2_000 + index as u64 * 10;
            host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pt, [1400.0, 900.0], t));
            inputs.extend(host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, pt, [1400.0, 900.0], t + 1))
                .into_ui_actions().filter_map(|action| match action {
                    UiAction::WorkspaceManager { command: WorkspaceCommand::Input { input } } => Some(input), _ => None,
                }));
        }
        assert_eq!(
            inputs,
            [
                WorkspaceInput::Form { action: ManagerAction::SaveAsNew },
                WorkspaceInput::IgnoreConflict { workspace: "ws-1".into(), conflict: 7 },
            ]
        );

        let retry = ManagerButton::new(&loc, ManagerAction::RetryStorage, true, true);
        let retry_label = retry.label.clone();
        let mut retry_snap = snap;
        retry_snap.workspace_manager = Some(Arc::new(WorkspaceView {
            id: Some("ws-1".into()),
            status: Some(ManagerStatus {
                text: "Workspace changes couldn't be saved. Try again.".into(),
                error: true,
                actions: vec![retry],
            }),
            ..Default::default()
        }));
        host.update_snapshot(Arc::new(retry_snap), 3_000);
        let built = host.build_scene([1400.0, 900.0], 1.0, Some(false), 3_000);
        let tree = host.build_accessibility_tree();
        let retry_btn = tree.nodes.iter().find(|(_, n)| n.author_id() == Some("workspace-status-action")).unwrap().1.bounds().unwrap();
        assert_eq!(label_color(&built.scene.display_list.commands, &retry_label), Some(accent_fg), "Retry Storage must be accent for transient storage errors");
        let pt = [(retry_btn.x0 + retry_btn.x1) as f32 * 0.5, (retry_btn.y0 + retry_btn.y1) as f32 * 0.5];
        host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pt, [1400.0, 900.0], 4_000));
        let retry_inputs: Vec<_> = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, pt, [1400.0, 900.0], 4_001))
            .into_ui_actions().filter_map(|action| match action {
                UiAction::WorkspaceManager { command: WorkspaceCommand::Input { input } } => Some(input), _ => None,
            }).collect();
        assert_eq!(retry_inputs, [WorkspaceInput::Retry]);
    }

    #[test]
    fn notice_timeout_declines_only_the_same_published_notice_once() {
        let mut session = make_session();
        let mut snap = snapshot_of(&mut session);
        Arc::make_mut(&mut snap.host).notice = Some(Notice {
            id: 17, name: "Notice".into(), text: "Notice text".into(), actions: Vec::new(),
        });
        let mut host = WorkspaceHost::new();
        host.update_snapshot(Arc::new(snap.clone()), 0);
        let _ = host.build_scene([1400.0, 900.0], 1.0, Some(false), 1);
        Arc::make_mut(&mut snap.host).notice.as_mut().unwrap().text = "Updated text".into();
        host.update_snapshot(Arc::new(snap), NOTICE_TIMEOUT_NS / 2);
        let is_decline = |action: &UiAction| matches!(action, UiAction::Notice { id: 17, accept: false, action: None });
        assert!(!host.tick_timers(NOTICE_TIMEOUT_NS - 1).ui_actions().any(is_decline));
        assert!(host.tick_timers(NOTICE_TIMEOUT_NS).ui_actions().any(is_decline));
        assert!(!host.tick_timers(NOTICE_TIMEOUT_NS + 1).ui_actions().any(is_decline));
    }

    #[test]
    fn a_notice_with_a_button_stays_longer_and_the_pointer_over_it_holds_it() {
        use ctk::{MouseButton, PointerEvent, PointerPhase};
        use layer_ui::{NoticeAction, NoticeActionId};
        const S: u64 = 1_000_000_000;
        let viewport = [1400.0, 900.0];
        for in_gallery in [false, true] {
            let mut session = make_session();
            let mut snap = snapshot_of(&mut session);
            if in_gallery { snap.gallery = Arc::new(layer_ui::gallery::GalleryView { screen: layer_ui::gallery::ScreenMode::Gallery, ..Default::default() }); }
            let undo = NoticeAction { id: NoticeActionId::Undo, label: "Undo".into(), accent: false, enabled: true, reason: None };
            Arc::make_mut(&mut snap.host).notice = Some(Notice { id: 17, name: "Notice".into(), text: "Deleted Rocks".into(), actions: vec![undo] });
            let mut host = WorkspaceHost::new();
            host.set_accessibility_active(true);
            host.update_snapshot(Arc::new(snap), 0);
            let _ = host.build_scene(viewport, 1.0, Some(false), 1);
            let _ = host.build_scene(viewport, 1.0, Some(false), S);
            let text = host.build_accessibility_tree().nodes.iter().find(|(id, _)| *id == a11y::CANVAS_NOTICE_TEXT_NODE_ID).and_then(|(_, node)| node.bounds()).unwrap();
            let over = |host: &mut WorkspaceHost, on: bool, now| {
                let at = if on { [text.x0 as f32 + 6.0, ((text.y0 + text.y1) * 0.5) as f32] } else { [700.0, 300.0] };
                host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, at, viewport, now));
            };
            let goes = |host: &mut WorkspaceHost, now| host.tick_timers(now).ui_actions().any(|action| matches!(action, UiAction::Notice { id: 17, accept: false, action: None }));
            assert!(!goes(&mut host, 9 * S));
            over(&mut host, true, 9 * S);
            for second in 10..40 { assert!(!goes(&mut host, second * S), "{second}"); }
            over(&mut host, false, 40 * S);
            assert!((40..=44).any(|second| goes(&mut host, second * S)));
        }
    }

    #[test]
    fn edit_menu_uses_native_section_geometry_and_centered_widget_anchor() {
        let mut session = make_session();
        let mut host = WorkspaceHost::new();
        host.update_snapshot(Arc::new(snapshot_of(&mut session)), 0);
        let _ = host.build_scene([1440.0, 900.0], 1.0, Some(true), 1_000);
        let anchor = Rect::new(96.0, 11.0, 40.0, 26.0);
        assert!(host.open_menu_popup(ApplicationMenu::Edit, anchor, 1_000).needs_rebuild);
        let popup = host.active_menu_popup().unwrap();
        assert_eq!(popup.items.len(), 23);
        assert_eq!(popup.separator_ys.len(), 4);
        assert_eq!(popup.items.iter().find(|row| row.label == "Copy").unwrap().shortcut.as_deref(), Some("Ctrl+C"));
        assert_eq!(popup.items.iter().find(|row| row.label == "Clear Selected Pixels").unwrap().shortcut.as_deref(), Some("Delete"));
        assert_eq!(popup.logical_size[1], 802);
        let placed = popup.placed_rect(Rect::new(0.0, 0.0, 1440.0, 900.0));
        assert_eq!(placed.y, anchor.max_y() + popup.placement_gap);
        assert_eq!(placed.x, (anchor.x + (anchor.width - placed.width) * 0.5).max(0.0));
        for height in [768.0, 600.0] {
            let _ = host.build_scene([1440.0, height], 1.0, Some(true), 2_000);
            assert!(host.open_menu_popup(ApplicationMenu::Edit, anchor, 2_000).needs_rebuild);
            let placed = host.active_menu_popup().unwrap().placed_rect(Rect::new(0.0, 0.0, 1440.0, height));
            assert!(placed.y >= 0.0 && placed.max_y() <= height, "{placed:?} in {height}");
        }
    }

    #[test]
    fn menu_style_for_state_tracks_light_and_dark_theme_instead_of_dark_default() {
        let mut session = make_session();
        let mut dark_snap = snapshot_of(&mut session);
        {
            let s = Arc::make_mut(&mut dark_snap.settings);
            s.theme = Theme::Dark;
            s.palette = s.settings.palette(Theme::Dark, s.platform, None);
        }
        let mut light_snap = dark_snap.clone();
        {
            let s = Arc::make_mut(&mut light_snap.settings);
            s.theme = Theme::Light;
            s.palette = s.settings.palette(Theme::Light, s.platform, None);
        }
        let mut host = WorkspaceHost::new();
        host.update_snapshot(Arc::new(dark_snap), 0);
        let _ = host.build_scene([1200.0, 800.0], 1.0, Some(true), 1_000);
        assert!(host.open_menu_popup(ApplicationMenu::File, Rect::new(20.0, 40.0, 50.0, 26.0), 1_000).needs_rebuild);
        let dark_scene = host.menu_scene(Some(true), 1.0).unwrap();

        host.update_snapshot(Arc::new(light_snap), 2_000);
        let _ = host.build_scene([1200.0, 800.0], 1.0, Some(false), 2_000);
        let light_scene = host.menu_scene(Some(false), 1.0).unwrap();

        let surface_fill = |scene: &ctk_scene::SceneTransaction| {
            scene.display_list.commands.iter().find_map(|c| match c {
                DrawCmd::Popover { fill, .. } => Some(*fill),
                _ => None,
            })
        };
        assert_eq!(surface_fill(&dark_scene), Some(layer_ui_kit::CapyTheme::dark_default().popup_menu_style(layer_ui_kit::CapyMenu::Context, None).surface.tint.0));
        assert_eq!(surface_fill(&light_scene), Some(layer_ui_kit::CapyTheme::light_default().popup_menu_style(layer_ui_kit::CapyMenu::Context, None).surface.tint.0));
        assert_ne!(surface_fill(&dark_scene), surface_fill(&light_scene));
        assert!(light_scene.display_list.commands.iter().any(|c| matches!(c, DrawCmd::ShadowSdf { .. })));
    }

    const BAR_READY_NS: u64 = layer_ui::CANVAS_BAR_REAPPEAR_MS as u64 * 1_000_000 + 2;

    fn mount_canvas_bar(session: &mut UiSession<DummyRenderer>, dark: bool) -> (WorkspaceHost, crate::BuiltScene) {
        let viewport = [1400.0, 900.0];
        session.set_viewport(viewport, [1400, 900]).unwrap();
        let mut host = WorkspaceHost::new();
        host.set_accessibility_active(true);
        host.update_snapshot(Arc::new(snapshot_of(session)), 0);
        let first = host.build_scene(viewport, 1.0, Some(dark), 0);
        assert!(host.build_accessibility_tree().nodes.iter().all(|(_, node)| node.author_id() != Some("canvas-action-bar")));
        let measure = first.actions.into_iter().find(|a| matches!(a, UiAction::MeasureCanvasBar { .. })).expect("bar measurement");
        session.dispatch(measure).unwrap();
        host.update_snapshot(Arc::new(snapshot_of(session)), 1);
        if session.canvas_bar_presentation().is_some_and(|p| p.layout.is_none()) {
            let due = host.next_timer_ns().expect("canvas-bar reveal deadline");
            for action in host.tick_timers(due).into_ui_actions() { session.dispatch(action).unwrap(); }
            host.update_snapshot(Arc::new(snapshot_of(session)), due);
        }
        let built = host.build_scene(viewport, 1.0, Some(dark), BAR_READY_NS);
        (host, built)
    }

    #[test]
    fn selection_bar_adjust_and_more_open_real_shared_menus() {
        let mut session = make_session();
        session.dispatch(UiAction::Invoke { command: CommandId::SelectAll }).unwrap();
        session.dispatch(UiAction::Invoke { command: CommandId::Move }).unwrap();
        let (mut host, _) = mount_canvas_bar(&mut session, false);
        let tree = host.build_accessibility_tree();
        let node = |author: &str| tree.nodes.iter().find(|(_, n)| n.author_id() == Some(author)).unwrap();
        let toolbar = node("canvas-action-bar").1.bounds().unwrap();
        assert_eq!(toolbar.x1 - toolbar.x0, 436.0);
        let (id, adjust) = node("canvas-bar-menu-adjust");
        let r = adjust.bounds().unwrap();
        assert_eq!([r.x0 - toolbar.x0, r.x1 - r.x0, r.y1 - r.y0], [190.0, 36.0, 36.0]);
        let pt = [(r.x0 + r.x1) as f32 * 0.5, (r.y0 + r.y1) as f32 * 0.5];
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pt, [1400.0, 900.0], BAR_READY_NS + 2_000));
        let out = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, pt, [1400.0, 900.0], BAR_READY_NS + 3_000));
        assert!(out.popup_changed);
        assert!(matches!(host.active_menu_popup().map(|m| &m.kind), Some(ctk::PopupKind::Menu {menu: AppPopupKey::CanvasBarMenu { id, .. }, ..}) if *id == CanvasBarMenuId::Named(layer_ui::CanvasBarMenu::Adjust)));
        assert!(host.active_menu_popup().is_some_and(|m| !m.items.is_empty()));
        host.build_scene([1400.0, 900.0], 1.0, Some(false), BAR_READY_NS + 3_001);
        assert_eq!(host.build_accessibility_tree().nodes.iter().find(|(n, _)| n == id).unwrap().1.is_expanded(), Some(true));
        assert!(host.close_menu_popup().needs_rebuild);
        let (more, _) = node("canvas-bar-more");
        let out = host.apply_accessibility_action(accesskit::ActionRequest {
            action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: *more, data: None,
        }, BAR_READY_NS + 4_000);
        assert!(out.consumed && host.active_menu_popup().is_none());
        host.build_scene([1400.0, 900.0], 1.0, Some(false), BAR_READY_NS + 4_001);
        let drawer_tree = host.build_accessibility_tree();
        assert!(drawer_tree.nodes.iter().any(|(_, n)| n.author_id() == Some("settings-bar-add-divider")));
        assert!(drawer_tree.nodes.iter().any(|(_, n)| n.author_id() == Some("settings-bar-reset")));
        assert_ne!(id, more);

        session.dispatch(UiAction::Invoke { command: CommandId::QuickMask }).unwrap();
        let (mut qm_host, _) = mount_canvas_bar(&mut session, true);
        let qm_tree = qm_host.build_accessibility_tree();
        let (qm_more, _) = qm_tree.nodes.iter().find(|(_, n)| n.author_id() == Some("canvas-bar-more")).unwrap();
        let out = qm_host.apply_accessibility_action(accesskit::ActionRequest {
            action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: *qm_more, data: None,
        }, BAR_READY_NS + 5_000);
        assert!(out.popup_changed);
        assert!(matches!(qm_host.active_menu_popup().map(|m| &m.kind), Some(ctk::PopupKind::Menu { menu: AppPopupKey::CanvasBarMenu { id, .. }, .. }) if *id == CanvasBarMenuId::More));
    }

    #[test]
    fn refine_edge_is_on_the_bar_as_an_icon_and_its_outcome_always_fits() {
        use layer_ui::{CanvasBarMenu, ToolOption, UiLanguage};
        let theme = layer_ui_kit::CapyTheme::light_default();
        let mut crowded = Vec::new();
        for language in UiLanguage::ALL {
            for width in [2000_u32, 500, 360] {
                let mut session = make_session();
                let localizer = layer_ui::Localizer::shared(language);
                session.set_localization(localizer.clone());
                session.set_viewport([width as f32, 800.0], [width, 800]).unwrap();
                let fit = |session: &mut UiSession<DummyRenderer>| {
                    for _ in 0..3 {
                        let shown = *session.canvas_bar_presentation().unwrap();
                        session.dispatch(UiAction::RevealCanvasBar { context: shown.context, hold: shown.hold }).unwrap();
                        let measure = layer_ui_kit::components::header::canvas_bar_measure(session.state().canvas_bar.as_ref().unwrap(), &theme, &localizer);
                        session.dispatch(UiAction::MeasureCanvasBar { measure }).unwrap();
                    }
                    let layout = session.canvas_bar_presentation().unwrap().layout.expect("a fitted bar");
                    assert!(layout.bounds.x >= 0.0 && layout.bounds.x + layout.bounds.width <= width as f32, "{language:?} {width} {layout:?}");
                    layout.items
                };
                for command in [CommandId::QuickMask, CommandId::SaveSelectionLayer] {
                    session.dispatch(UiAction::Invoke { command: CommandId::SelectAll }).unwrap();
                    session.dispatch(UiAction::Invoke { command }).unwrap();
                    let shown = fit(&mut session);
                    let bar = session.state().canvas_bar.as_ref().unwrap();
                    assert!(matches!(&bar.items[0].option, ToolOption::Action { state, .. } if state.id == CommandId::RefineEdge) && bar.items[0].icon_only);
                    if shown == 0 { crowded.push(format!("{language:?} {width} {command:?}")); }
                    session.dispatch(UiAction::Invoke { command: CommandId::ReturnToArtwork }).unwrap();
                }
                session.dispatch(UiAction::Invoke { command: CommandId::SelectAll }).unwrap();
                session.dispatch(UiAction::Invoke { command: CommandId::Move }).unwrap();
                let shown = fit(&mut session);
                let bar = session.state().canvas_bar.as_ref().unwrap();
                let at = bar.items.iter().position(|item| matches!(&item.option, ToolOption::Action { state, .. } if state.id == CommandId::RefineEdge)).unwrap();
                assert!(at == 2 && bar.items[at].icon_only);
                if shown <= at { crowded.push(format!("{language:?} {width} selection shows {shown}")); }
                session.dispatch(UiAction::Invoke { command: CommandId::RefineEdge }).unwrap();
                for fringe in [false, true] {
                    if fringe { session.dispatch(UiAction::Invoke { command: CommandId::EdgeRemoveFringe }).unwrap(); }
                    let shown = fit(&mut session);
                    let bar = session.state().canvas_bar.as_ref().unwrap();
                    assert!(bar.items[0].icon_only == (width < 600) && bar.items[1].menu == Some(CanvasBarMenu::EdgeView));
                    if shown < if width < 600 { 2 } else { bar.items.len() } { crowded.push(format!("{language:?} {width} fringe {fringe} shows {shown}")); }
                }
            }
        }
        assert!(crowded.is_empty(), "{crowded:#?}");
    }

    #[test]
    fn canvas_bar_mask_stays_enabled_on_locked_layer_and_empty_menu_closes() {
        let mut session = make_session();
        session.dispatch(UiAction::Invoke { command: CommandId::SelectAll }).unwrap();
        session.dispatch(UiAction::Invoke { command: CommandId::Move }).unwrap();
        let viewport = [1400.0, 900.0];
        let (mut host, _) = mount_canvas_bar(&mut session, true);
        let tree = host.build_accessibility_tree();
        let (mask, button) = tree.nodes.iter().find(|(_, node)| node.author_id() == Some("canvas-bar-menu-mask")).unwrap();
        let click = || accesskit::ActionRequest {
            action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: *mask, data: None,
        };
        assert!(button.supports_action(accesskit::Action::Click));
        assert!(host.apply_accessibility_action(click(), BAR_READY_NS + 2).popup_changed);
        let id = session.state().layers.iter().find(|layer| layer.editing).unwrap().id;
        session.dispatch(UiAction::Layer { action: layer_ui::LayerAction::Lock { id, value: true } }).unwrap();
        host.update_snapshot(Arc::new(snapshot_of(&mut session)), BAR_READY_NS + 3);
        host.build_scene(viewport, 1.0, Some(true), BAR_READY_NS + 4);
        assert!(host.active_menu_popup().is_some(), "Mask stays open on locked layer for Quick Mask");
        let items = &host.active_menu_popup().unwrap().items;
        assert!(items.iter().any(|i| i.label.contains("Quick Mask") && i.enabled));
        assert!(items.iter().any(|i| i.label.contains("Mask: reveal") && !i.enabled));
        let tree = host.build_accessibility_tree();
        assert!(!tree.nodes.iter().find(|(n, _)| n == mask).unwrap().1.is_disabled());
        assert!(host.close_menu_popup().needs_rebuild);

        session.dispatch(UiAction::Layer { action: layer_ui::LayerAction::Lock { id, value: false } }).unwrap();
        session.dispatch(UiAction::Invoke { command: CommandId::SaveSelectionLayer }).unwrap();
        session.dispatch(UiAction::Invoke { command: CommandId::ReturnToArtwork }).unwrap();
        let saved_id = session.state().layers.iter().find(|l| l.selection_layer).unwrap().id;
        session.dispatch(UiAction::Customize {
            action: layer_ui::CustomizationAction::SetBarSettings {
                key: layer_ui::SELECTION_BAR_KEY.into(),
                entries: vec![layer_ui::BarEntry { id: "load_selection".into(), visible: true }],
            },
        }).unwrap();
        session.dispatch(UiAction::Invoke { command: CommandId::SelectAll }).unwrap();
        session.dispatch(UiAction::Invoke { command: CommandId::Move }).unwrap();
        let (mut host, _) = mount_canvas_bar(&mut session, true);
        let load = host.build_accessibility_tree().nodes.into_iter().find(|(_, n)| n.author_id() == Some("canvas-bar-menu-load_selection")).unwrap().0;
        let click_load = || accesskit::ActionRequest {
            action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: load, data: None,
        };
        assert!(host.apply_accessibility_action(click_load(), BAR_READY_NS + 12).popup_changed);
        session.dispatch(UiAction::Layer { action: layer_ui::LayerAction::Delete { id: saved_id } }).unwrap();
        host.update_snapshot(Arc::new(snapshot_of(&mut session)), BAR_READY_NS + 13);
        host.build_scene(viewport, 1.0, Some(true), BAR_READY_NS + 14);
        assert!(host.active_menu_popup().is_none(), "emptied Load Selection menu closes");
        let disabled = host.build_accessibility_tree().nodes.into_iter().find(|(n, _)| *n == load).unwrap().1;
        assert!(disabled.is_disabled() && !disabled.supports_action(accesskit::Action::Click));
        host.apply_accessibility_action(click_load(), BAR_READY_NS + 15);
        assert!(host.active_menu_popup().is_none());
    }

    #[test]
    fn captured_canvas_action_moved_into_more_is_retired_before_the_next_paint() {
        let mut session = make_session();
        session.dispatch(UiAction::Invoke { command: CommandId::SelectAll }).unwrap();
        session.dispatch(UiAction::Invoke { command: CommandId::Move }).unwrap();
        let (mut host, _) = mount_canvas_bar(&mut session, false);
        let tree = host.build_accessibility_tree();
        let (id, button) = tree.nodes.iter().find(|(_, n)| n.author_id() == Some("canvas-bar-invert_selection")).unwrap();
        let r = button.bounds().unwrap();
        let point = [(r.x0 + r.x1) as f32 * 0.5, (r.y0 + r.y1) as f32 * 0.5];
        let narrow = [900.0, 900.0];
        assert!(point[0] < narrow[0]);
        let pointer = |phase, viewport, t| PointerEvent::mouse(MouseButton::Primary, phase, point, viewport, BAR_READY_NS + t);
        assert!(host.dispatch_pointer(pointer(PointerPhase::Down, [1400.0, 900.0], 1)).consumed);
        let previous = *session.canvas_bar_presentation().unwrap();
        session.set_viewport(narrow, [900, 900]).unwrap();
        host.update_snapshot(Arc::new(snapshot_of(&mut session)), BAR_READY_NS + 2);
        let mut now = BAR_READY_NS + 2;
        if session.canvas_bar_presentation().unwrap().layout.is_none() {
            now = host.next_timer_ns().expect("bar reveal after the resize");
            for action in host.tick_timers(now).into_ui_actions() { session.dispatch(action).unwrap(); }
            host.update_snapshot(Arc::new(snapshot_of(&mut session)), now);
        }
        let current = session.canvas_bar_presentation().unwrap();
        assert_eq!(current.context, previous.context);
        let shown = current.layout.unwrap().items;
        let bar = session.state().canvas_bar.as_ref().unwrap();
        assert!(bar.items.iter().skip(shown).any(|item| matches!(&item.option,
            layer_ui::ToolOption::Action { state, .. } if state.id == CommandId::InvertSelection)));
        assert!(host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, point, narrow, now + 1)).ui_actions().next().is_none());
        let click = accesskit::ActionRequest {
            action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: *id, data: None,
        };
        assert!(host.apply_accessibility_action(click, now + 2).ui_actions().next().is_none());
    }

    #[test]
    fn canvas_action_bar_renders_icon_tiles_avoids_status_and_activates_on_release_inside() {
        let mut session = make_session();
        let _ = session.dispatch(UiAction::Invoke { command: CommandId::SelectAll });
        let _ = session.dispatch(UiAction::Invoke { command: CommandId::TransformSelectionOutline });
        let (mut host, built) = mount_canvas_bar(&mut session, true);
        assert!(built.scene.display_list.commands.iter().any(|c| matches!(c, DrawCmd::GlassPanel { .. })));
        let tree = host.build_accessibility_tree();
        let apply = tree
            .nodes
            .iter()
            .find(|(_, n)| n.author_id() == Some("canvas-bar-apply_transform"))
            .and_then(|(_, n)| n.bounds())
            .expect("canvas-bar-apply_transform bounds");
        let pt = [(apply.x0 + apply.x1) as f32 * 0.5, (apply.y0 + apply.y1) as f32 * 0.5];
        let down = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pt, [1400.0, 900.0], BAR_READY_NS + 2_000));
        assert!(down.ops_besides_chrome().is_empty());
        let up_outside = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [5.0, 5.0], [1400.0, 900.0], BAR_READY_NS + 3_000));
        assert!(up_outside.ops.is_empty());
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pt, [1400.0, 900.0], BAR_READY_NS + 4_000));
        let up_inside = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, pt, [1400.0, 900.0], BAR_READY_NS + 5_000));
        assert!(up_inside.ops.iter().any(|op| matches!(op, AppOutputOp::Action(SessionCommand::Ui { action: UiAction::Control { .. }, .. }))));
    }

    #[test]
    fn import_report_sheet_compare_overlay_properties_note_and_folded_footer_paint_and_dispatch() {
        use layer_core::authored::{
            ImportDocumentExtras, ImportNoteRecord, ImportReportItem, ImportReportKind,
            ImportReportRecord, ImportStyleKind,
        };
        use layer_ui::{ImportCompareBarView, ImportReportAction};

        let base = make_session();
        let occ_handle = base.engine().document().scene().order()[0];
        let occ_id = base.engine().document().artwork.occurrences.id(occ_handle).unwrap();
        let layer_token = base.state().layers[0].id;
        let mut doc = base.engine().document().clone();
        let report = ImportReportRecord {
            composition: doc.artwork.root,
            source_name: "Poster.psd".into(),
            items: vec![ImportReportItem {
                kind: ImportReportKind::LayerStyle { style: ImportStyleKind::DropShadow },
                occurrence_id: Some(occ_id),
                layer_name: Some("Ink".into()),
                hidden: false,
                fonts: Vec::new(),
            }],
            extras: ImportDocumentExtras {
                layer_comps: 2,
                ..ImportDocumentExtras::default()
            },
            has_saved_composite: true,
        };
        let note = ImportNoteRecord {
            occurrence: occ_handle,
            items: vec![ImportReportKind::LayerStyle { style: ImportStyleKind::DropShadow }],
        };
        doc.artwork.import_reports.insert(layer_core::PortableId::random(), report).unwrap();
        doc.artwork.import_notes.insert(layer_core::PortableId::random(), note).unwrap();
        let mut session = UiSession::from_project_localized(
            DummyRenderer::default(),
            doc,
            layer_ui::BeginSource::Clean,
            [1400, 900],
            Platform::Gtk,
            base.localization().clone(),
        )
        .unwrap();
        let inherited = session.inherit_window_state(&base).unwrap();
        assert_ne!(inherited.regions, 0);
        let change = session.finish_psd_open("Poster.psd".into(), None);
        assert_ne!(change.regions, 0);

        for dark in [false, true] {
            let mut snap = snapshot_of(&mut session);
            if let Some(report_view) = snap.import_report.as_mut() {
                let rv = Arc::make_mut(report_view);
                rv.has_saved_image_actions = true;
            }
            let report_id = snap.import_report.as_ref().unwrap().id;
            let doc_epoch = snap.document.document_file.epoch;
            let mut host = WorkspaceHost::new();
            host.update_snapshot(Arc::new(snap), 1_000);
            let built = host.build_scene([1400.0, 900.0], 1.0, Some(dark), 2_000);
            assert!(built.scene.display_list.commands.iter().any(|c| matches!(
                c,
                DrawCmd::TextRun(run) if run.text.as_ref() == "Partly converted"
            )));
            assert!(built.scene.display_list.commands.iter().any(|c| matches!(
                c,
                DrawCmd::TextRun(run) if run.text.as_ref() == "Compare"
            )));
            assert!(built.scene.display_list.commands.iter().any(|c| matches!(
                c,
                DrawCmd::TextRun(run) if run.text.as_ref() == "Use Flattened Image"
            )));
            assert!(built.scene.display_list.commands.iter().any(|c| matches!(
                c,
                DrawCmd::TextRun(run) if run.text.as_ref() == "Clear Notes"
            )));

            let tree = host.build_accessibility_tree();
            let find_node = |label: &str| {
                tree.nodes
                    .iter()
                    .find(|(_, n)| n.label() == Some(label))
                    .map(|(id, n)| (*id, n.bounds().unwrap()))
            };
            let (compare_id, _) = find_node("Compare").expect("Compare button");
            let compare_out = host.apply_accessibility_action(
                accesskit::ActionRequest {
                    action: accesskit::Action::Click,
                    target_tree: accesskit::TreeId::ROOT,
                    target_node: compare_id,
                    data: None,
                },
                3_000,
            );
            assert!(compare_out.ui_actions().any(|a| *a == UiAction::ImportReport {
                action: ImportReportAction::StartCompare { id: report_id }
            }));

            let (clear_id, _) = find_node("Clear Notes").expect("Clear Notes button");
            let clear_out = host.apply_accessibility_action(
                accesskit::ActionRequest {
                    action: accesskit::Action::Click,
                    target_tree: accesskit::TreeId::ROOT,
                    target_node: clear_id,
                    data: None,
                },
                4_000,
            );
            assert!(clear_out.ui_actions().any(|a| *a == UiAction::ImportReport {
                action: ImportReportAction::ClearNotes { id: report_id }
            }));

            let mut compare_snap = snapshot_of(&mut session);
            compare_snap.import_report = None;
            compare_snap.import_compare = Some(Arc::new(ImportCompareBarView {
                id: 99,
                label: "Showing the saved PSD image".into(),
                back_label: "Back to Report".into(),
            }));
            host.update_snapshot(Arc::new(compare_snap), 5_000);
            let cmp_built = host.build_scene([1400.0, 900.0], 1.0, Some(dark), 6_000);
            assert!(cmp_built.scene.display_list.commands.iter().any(|c| matches!(
                c,
                DrawCmd::TextRun(run) if run.text.as_ref() == "Showing the saved PSD image"
            )));
            let cmp_tree = host.build_accessibility_tree();
            let back_node = cmp_tree
                .nodes
                .iter()
                .find(|(_, n)| n.author_id() == Some("import-compare-back"))
                .map(|(id, _)| *id)
                .expect("Back to Report button");
            let back_out = host.apply_accessibility_action(
                accesskit::ActionRequest {
                    action: accesskit::Action::Click,
                    target_tree: accesskit::TreeId::ROOT,
                    target_node: back_node,
                    data: None,
                },
                7_000,
            );
            assert!(back_out.ui_actions().any(|a| *a == UiAction::ImportReport {
                action: ImportReportAction::StopCompare { id: 99 }
            }));

            let prop_report = cmp_tree
                .nodes
                .iter()
                .find(|(_, n)| n.author_id() == Some("property-import-report"));
            let prop_dismiss = cmp_tree
                .nodes
                .iter()
                .find(|(_, n)| n.author_id() == Some("property-import-note-dismiss"));
            if let (Some((rep_id, _)), Some((dis_id, _))) = (prop_report, prop_dismiss) {
                let rep_out = host.apply_accessibility_action(
                    accesskit::ActionRequest {
                        action: accesskit::Action::Click,
                        target_tree: accesskit::TreeId::ROOT,
                        target_node: *rep_id,
                        data: None,
                    },
                    8_000,
                );
                assert!(rep_out.ui_actions().any(|a| *a == UiAction::ImportReport {
                    action: ImportReportAction::Open
                }));
                let dis_out = host.apply_accessibility_action(
                    accesskit::ActionRequest {
                        action: accesskit::Action::Click,
                        target_tree: accesskit::TreeId::ROOT,
                        target_node: *dis_id,
                        data: None,
                    },
                    9_000,
                );
                assert!(dis_out.ui_actions().any(|a| *a == UiAction::ImportReport {
                    action: ImportReportAction::DismissLayerNote { layer: layer_token, document_epoch: doc_epoch }
                }));
            }
        }
    }

    #[test]
    fn gallery_screen_renders_and_exposes_host_notice_without_blocking_tiles() {
        use layer_ui::gallery::{CloudState, FolderId, GalleryAction, GalleryDrawing, GalleryEntryId, GalleryItem, GalleryRef, GalleryRoute, GalleryView, ScreenMode};
        use layer_ui::{NoticeAction, NoticeActionId};

        let mut session = make_session();
        let mut snap = snapshot_of(&mut session);
        let drawing_id = GalleryRef {
            folder: FolderId::primary(),
            entry: GalleryEntryId::new("Harbour.capy").unwrap(),
        };
        let notice_text = "Kept both copies of \u{201c}Harbour\u{201d}. Your copy was saved as \u{201c}Harbour (iPad)\u{201d}.";
        snap.gallery = Arc::new(GalleryView {
            screen: ScreenMode::Gallery,
            route: GalleryRoute::Root,
            items: vec![GalleryItem::Drawing(GalleryDrawing {
                id: drawing_id.clone(),
                name: "Harbour".into(),
                stack: None,
                canvas_size: Some([1200, 900]),
                modified_ms: 1_700_000_000_000,
                bytes: 4096,
                cloud: CloudState::Local,
                on_this_device: false,
                open_tab: None,
                deleted_ms: None,
                original_stack: None,
                has_import_report: false,
                has_import_notes: false,
                importing: false,
            })],
            ref_keys: Arc::new([(drawing_id.clone(), layer_ui::gallery::DrawingKey::new(1).unwrap())].into()),
            ..GalleryView::default()
        });
        let error_text = "Decoded source exceeds the memory budget";
        Arc::make_mut(&mut snap.host).host_error = Some(error_text.into());
        Arc::make_mut(&mut snap.host).notice = Some(Notice {
            id: 42,
            name: "Notice".into(),
            text: notice_text.into(),
            actions: vec![NoticeAction {
                id: NoticeActionId::Undo,
                label: "Undo".into(),
                accent: false,
                enabled: true,
                reason: None,
            }],
        });

        let viewport = [390.0, 844.0];
        let mut host = WorkspaceHost::new();
        host.set_accessibility_active(true);
        host.set_window_chrome(ctk::WindowChromeState {
            insets: ctk::WindowInsets {
                safe_area: ctk::EdgeInsets { left: 0.0, top: 47.0, right: 0.0, bottom: 34.0 },
                ..Default::default()
            },
            ..Default::default()
        });
        host.update_snapshot(Arc::new(snap), 0);

        for (step, dark) in [false, true].into_iter().enumerate() {
            let now = 1_000 + step as u64 * 1_000;
            let built = host.build_scene(viewport, 1.0, Some(dark), now);
            assert!(
                built.scene.display_list.commands.iter().any(|c| matches!(c, DrawCmd::TextRun(run) if run.text.as_ref().contains("Kept both copies"))),
                "gallery display list must paint host notice (dark={dark})"
            );
            let tree = host.build_accessibility_tree();
            let (_, status) = tree.nodes.iter().find(|(id, _)| *id == a11y::CANVAS_NOTICE_NODE_ID)
                .expect("canvas-notice node must survive gallery hide_beneath");
            assert_eq!(status.author_id(), Some("canvas-notice"));
            assert_eq!(status.description(), Some(notice_text));
            let bounds = status.bounds().expect("notice bounds");
            assert!(bounds.width() > 0.0 && bounds.height() > 0.0);
            assert!(bounds.y1 <= f64::from(viewport[1] - 34.0));
            let (_, text_node) = tree.nodes.iter().find(|(id, _)| *id == a11y::CANVAS_NOTICE_TEXT_NODE_ID)
                .expect("canvas-notice-text node");
            assert_eq!(text_node.label(), Some(notice_text));
            assert!(
                built.scene.display_list.commands.iter().any(|c| matches!(c, DrawCmd::TextRun(run) if run.text.as_ref() == error_text)),
                "the gallery paints the error (dark={dark})"
            );
            let (_, error) = tree.nodes.iter().find(|(id, _)| *id == a11y::CANVAS_STATUS_NODE_ID).expect("canvas-status node");
            assert_eq!(error.label(), Some(error_text));
            assert!(error.bounds().unwrap().y1 <= bounds.y0, "the error sits above the notice");
        }

        let tree = host.build_accessibility_tree();
        let tile_bounds = tree.nodes.iter()
            .find(|(_, n)| n.author_id() == Some("gallery-item-0"))
            .and_then(|(_, n)| n.bounds())
            .expect("gallery tile bounds");
        let tile_pt = [(tile_bounds.x0 + tile_bounds.x1) as f32 * 0.5, (tile_bounds.y0 + tile_bounds.y1) as f32 * 0.5];
        host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, tile_pt, viewport, 5_000));
        let tile_up = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, tile_pt, viewport, 5_100));
        assert!(tile_up.ui_actions().any(|a| matches!(a, UiAction::Gallery { action: GalleryAction::OpenDrawing { target } } if *target == drawing_id)));

        let action_bounds = tree.nodes.iter()
            .find(|(_, n)| n.author_id() == Some("canvas-notice-action-0"))
            .and_then(|(_, n)| n.bounds())
            .expect("notice action bounds");
        let act_pt = [(action_bounds.x0 + action_bounds.x1) as f32 * 0.5, (action_bounds.y0 + action_bounds.y1) as f32 * 0.5];
        host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, act_pt, viewport, 6_000));
        let act_up = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, act_pt, viewport, 6_100));
        assert!(act_up.ui_actions().any(|a| matches!(a, UiAction::Notice { id: 42, accept: true, action: Some(NoticeActionId::Undo) })));
        assert!(host.tick_timers(NOTICE_TIMEOUT_NS).ui_actions().next().is_none());

        let mut error_only = (**host.snapshot().unwrap()).clone();
        Arc::make_mut(&mut error_only.host).notice = None;
        host.update_snapshot(Arc::new(error_only), 0);
        let _ = host.build_scene(viewport, 1.0, Some(true), 8_000);
        let copy = host.build_accessibility_tree().nodes.iter()
            .find(|(_, n)| n.author_id() == Some("copy-error"))
            .and_then(|(_, n)| n.bounds())
            .expect("the error keeps its buttons without a notice");
        let copy_pt = [(copy.x0 + copy.x1) as f32 * 0.5, (copy.y0 + copy.y1) as f32 * 0.5];
        host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, copy_pt, viewport, 9_000));
        let copied = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, copy_pt, viewport, 9_100));
        assert!(copied.ops.iter().any(|op| matches!(op, AppOutputOp::Effect(ctk::Effect::WriteClipboardText(text)) if text == error_text)), "{:?}", copied.ops);
    }

    #[test]
    fn photo_omission_report_sheet_omits_saved_image_and_psd_copy_in_light_and_dark() {
        use layer_core::authored::{
            ImportDocumentExtras, ImportReportItem, ImportReportKind, ImportReportRecord,
        };
        use layer_ui::ImportReportAction;

        let base = make_session();
        let mut doc = base.engine().document().clone();
        doc.artwork
            .import_reports
            .insert(
                layer_core::PortableId::random(),
                ImportReportRecord {
                    composition: doc.artwork.root,
                    source_name: "dance.gif".into(),
                    items: vec![ImportReportItem {
                        kind: ImportReportKind::AnimationTimingNotKept,
                        occurrence_id: None,
                        layer_name: None,
                        hidden: false,
                        fonts: Vec::new(),
                    }],
                    extras: ImportDocumentExtras::default(),
                    has_saved_composite: false,
                },
            )
            .unwrap();
        let mut session = UiSession::from_project_localized(
            DummyRenderer::default(),
            doc,
            layer_ui::BeginSource::Clean,
            [1400, 900],
            Platform::Gtk,
            base.localization().clone(),
        )
        .unwrap();
        let _ = session.inherit_window_state(&base).unwrap();
        session
            .dispatch(UiAction::ImportReport { action: ImportReportAction::Open })
            .unwrap();

        for dark in [false, true] {
            let snap = snapshot_of(&mut session);
            let mut host = WorkspaceHost::new();
            host.update_snapshot(Arc::new(snap), 1_000);
            let built = host.build_scene([1400.0, 900.0], 1.0, Some(dark), 2_000);
            let texts: Vec<&str> = built
                .scene
                .display_list
                .commands
                .iter()
                .filter_map(|c| match c {
                    DrawCmd::TextRun(run) => Some(run.text.as_ref()),
                    _ => None,
                })
                .collect();
            assert!(texts.contains(&"Import Report"), "dark={dark}: {texts:?}");
            assert!(texts.contains(&"dance.gif"), "dark={dark}: {texts:?}");
            assert!(texts.contains(&"Not imported"), "dark={dark}: {texts:?}");
            assert!(texts.contains(&"Animation timing"), "dark={dark}: {texts:?}");
            for forbidden in [
                "This file has no saved image",
                "Partly converted",
                "so the picture looks different",
                "Clear Notes",
            ] {
                assert!(!texts.contains(&forbidden), "dark={dark} leaked {forbidden}: {texts:?}");
            }
        }
    }

    #[test]
    fn sketch_brush_drawer_notice_avoids_drawer_and_undo_click_activates() {
        use layer_ui::{BrushSettingsAction, CommandId, HeaderItem, NoticeActionId, Platform, ToolbarControl, WorkspacePreset};
        use crate::tests::apply_host_measurements;

        let viewport = [1366.0_f32, 1024.0];
        let mut session = make_session();
        session.dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(layer_ui::WorkspaceState {
                layout: WorkspacePreset::Painter.layout(Platform::Gtk),
                ..session.state().workspace.clone()
            }),
        }).unwrap();
        let brush_header = session.state().workspace.layout.header.entries()
            .find(|e| e.item == HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::DrawingBrush } })
            .expect("Sketch header DrawingBrush item").id;
        let _ = apply_host_measurements(&mut session, viewport, 1.0, 1);
        session.dispatch(UiAction::ActivateHeaderItem { id: brush_header }).unwrap();
        if session.state().customization.drawer.is_none() {
            session.dispatch(UiAction::ActivateHeaderItem { id: brush_header }).unwrap();
        }
        assert!(session.state().customization.drawer.as_ref().is_some_and(|d| d.is_brush()));

        session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate }).unwrap();
        session.dispatch(UiAction::BrushLibrary { action: layer_ui::BrushLibraryAction::BackToLibrary }).unwrap();
        let own_brush = session.state().brush.preset;
        session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Delete }).unwrap();
        let notice_id = session.state().notice.as_ref().expect("delete undo notice").id;

        let snap = apply_host_measurements(&mut session, viewport, 1.0, 2);
        let mut host = WorkspaceHost::new();
        host.set_accessibility_active(true);
        host.update_snapshot(snap, 0);
        let _ = host.build_scene(viewport, 1.0, Some(false), 1_000);
        let _ = host.build_scene(viewport, 1.0, Some(false), 500_000_000);

        let drawer_bounds = host.latest_layout().drawers.iter()
            .find(|d| matches!(d.anchor, layer_ui::DrawerAnchor::Header { id } if id == brush_header))
            .expect("presented Brushes drawer")
            .outline().0;
        assert!(drawer_bounds.x >= 700.0, "drawer on right: {drawer_bounds:?}");

        let tree = host.build_accessibility_tree();
        let notice_b = tree.nodes.iter()
            .find(|(id, _)| *id == a11y::CANVAS_NOTICE_NODE_ID)
            .and_then(|(_, n)| n.bounds())
            .expect("notice bounds");
        let undo_b = tree.nodes.iter()
            .find(|(_, n)| n.author_id() == Some("canvas-notice-action-0"))
            .and_then(|(_, n)| n.bounds())
            .expect("undo bounds");
        assert!(notice_b.x1 as f32 <= drawer_bounds.x, "notice {notice_b:?} overlaps drawer {drawer_bounds:?}");
        assert!(undo_b.x1 as f32 <= drawer_bounds.x, "undo {undo_b:?} overlaps drawer {drawer_bounds:?}");

        let undo_pt = [(undo_b.x0 + undo_b.x1) as f32 * 0.5, (undo_b.y0 + undo_b.y1) as f32 * 0.5];
        let probe = host.hit_probe(&[undo_pt]);
        let hit_desc = probe[0].as_deref().unwrap_or_default();
        assert!(
            hit_desc.contains("Canvas") && hit_desc.contains("NoticeAction") && hit_desc.contains("Undo"),
            "expected Canvas NoticeAction Undo hit at {undo_pt:?}, got {probe:?}"
        );

        let down = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, undo_pt, viewport, 501_000_000));
        assert!(
            down.ops.iter().all(|op| !matches!(op, crate::host::AppOutputOp::Action(SessionCommand::Chrome { .. }))),
            "clicking Undo must not dismiss the open drawer on Down: {:?}",
            down.ops
        );
        let up = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, undo_pt, viewport, 502_000_000));
        let actions: Vec<_> = up.into_ui_actions().collect();
        assert!(actions.iter().any(|a| matches!(a, UiAction::Notice { id, accept: true, action: Some(NoticeActionId::Undo) } if *id == notice_id)), "{actions:?}");
        for action in actions { session.dispatch(action).unwrap(); }
        assert!(session.state().customization.drawer.as_ref().is_some_and(|d| d.is_brush()));
        assert_eq!(session.state().brush.preset, own_brush);
    }

    #[test]
    fn narrow_window_and_phone_drawers_lift_notice_above_drawer_with_pressable_undo() {
        use layer_ui::{BrushSettingsAction, CommandId, HeaderItem, NoticeActionId, PhoneAction, Platform, ToolbarControl, WorkspacePreset};
        use crate::tests::apply_host_measurements;

        let narrow_vp = [720.0_f32, 760.0];
        let mut narrow = make_session();
        narrow.dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(layer_ui::WorkspaceState {
                layout: WorkspacePreset::Painter.layout(Platform::Gtk),
                ..narrow.state().workspace.clone()
            }),
        }).unwrap();
        let brush_header = narrow.state().workspace.layout.header.entries()
            .find(|e| e.item == HeaderItem::Tool { control: ToolbarControl::Command { command: CommandId::DrawingBrush } })
            .expect("Sketch header DrawingBrush item").id;
        let _ = apply_host_measurements(&mut narrow, narrow_vp, 1.0, 1);
        narrow.dispatch(UiAction::ActivateHeaderItem { id: brush_header }).unwrap();
        if narrow.state().customization.drawer.is_none() {
            narrow.dispatch(UiAction::ActivateHeaderItem { id: brush_header }).unwrap();
        }
        narrow.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate }).unwrap();
        narrow.dispatch(UiAction::BrushLibrary { action: layer_ui::BrushLibraryAction::BackToLibrary }).unwrap();
        narrow.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Delete }).unwrap();
        let narrow_notice_id = narrow.state().notice.as_ref().expect("narrow delete notice").id;

        let snap = apply_host_measurements(&mut narrow, narrow_vp, 1.0, 2);
        let mut host = WorkspaceHost::new();
        host.set_accessibility_active(true);
        host.update_snapshot(snap, 0);
        let _ = host.build_scene(narrow_vp, 1.0, Some(true), 1_000);
        let _ = host.build_scene(narrow_vp, 1.0, Some(true), 500_000_000);

        let tree = host.build_accessibility_tree();
        let notice_b = tree.nodes.iter()
            .find(|(id, _)| *id == a11y::CANVAS_NOTICE_NODE_ID)
            .and_then(|(_, n)| n.bounds())
            .expect("narrow notice bounds");
        let undo_b = tree.nodes.iter()
            .find(|(_, n)| n.author_id() == Some("canvas-notice-action-0"))
            .and_then(|(_, n)| n.bounds())
            .expect("narrow undo bounds");
        let bar_b = tree.nodes.iter()
            .find(|(id, _)| *id == a11y::SETTINGS_BAR_NODE_ID)
            .and_then(|(_, n)| n.bounds())
            .expect("brush settings bar bounds");
        assert!(
            notice_b.y1 <= bar_b.y0 && notice_b.y1 as f32 >= bar_b.y0 as f32 - 32.0,
            "lifted above brush settings bar: {notice_b:?} vs {bar_b:?}"
        );

        let undo_pt = [(undo_b.x0 + undo_b.x1) as f32 * 0.5, (undo_b.y0 + undo_b.y1) as f32 * 0.5];
        let probe = host.hit_probe(&[undo_pt]);
        let hit_desc = probe[0].as_deref().unwrap_or_default();
        assert!(
            hit_desc.contains("Popups") && hit_desc.contains("NoticeAction") && hit_desc.contains("Undo"),
            "narrow notice must sit above drawer in Popups at {undo_pt:?}, got {probe:?}"
        );
        let down = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, undo_pt, narrow_vp, 501_000_000));
        assert!(down.ops.iter().all(|op| !matches!(op, crate::host::AppOutputOp::Action(SessionCommand::Chrome { .. }))));
        let up = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, undo_pt, narrow_vp, 502_000_000));
        assert!(up.ui_actions().any(|a| matches!(a, UiAction::Notice { id, accept: true, action: Some(NoticeActionId::Undo) } if *id == narrow_notice_id)));

        let phone_vp = [390.0_f32, 844.0];
        let mut phone = make_session();
        phone.dispatch(UiAction::RestoreWorkspace {
            workspace: Box::new(layer_ui::WorkspaceState {
                layout: WorkspacePreset::Illustrator.layout(Platform::Gtk),
                ..phone.state().workspace.clone()
            }),
        }).unwrap();
        let init_snap = apply_host_measurements(&mut phone, phone_vp, 1.0, 1);
        let phone_brush_tile = init_snap
            .phone_bar
            .as_deref()
            .unwrap()
            .tiles
            .iter()
            .find(|t| t.kind == layer_ui::PhoneTileKind::Control(ToolbarControl::Command { command: CommandId::DrawingBrush }))
            .expect("phone DrawingBrush tile")
            .id;
        phone.dispatch(UiAction::Phone { action: PhoneAction::Tool { tile: phone_brush_tile } }).unwrap();
        if phone.state().customization.drawer.is_none() {
            phone.dispatch(UiAction::Phone { action: PhoneAction::Tool { tile: phone_brush_tile } }).unwrap();
        }
        phone.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate }).unwrap();
        phone.dispatch(UiAction::BrushLibrary { action: layer_ui::BrushLibraryAction::BackToLibrary }).unwrap();
        phone.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Delete }).unwrap();
        let phone_notice_id = phone.state().notice.as_ref().expect("phone delete notice").id;

        let phone_snap = apply_host_measurements(&mut phone, phone_vp, 1.0, 2);
        let phone_work_bottom = phone.layout(phone_vp).work_area.y + phone.layout(phone_vp).work_area.height;
        let mut phone_host = WorkspaceHost::new();
        phone_host.set_accessibility_active(true);
        phone_host.update_snapshot(phone_snap, 0);
        let _ = phone_host.build_scene(phone_vp, 1.0, Some(false), 1_000);
        let _ = phone_host.build_scene(phone_vp, 1.0, Some(false), 500_000_000);

        let phone_tree = phone_host.build_accessibility_tree();
        let phone_notice_b = phone_tree.nodes.iter()
            .find(|(id, _)| *id == a11y::CANVAS_NOTICE_NODE_ID)
            .and_then(|(_, n)| n.bounds())
            .expect("phone notice bounds");
        let phone_undo_b = phone_tree.nodes.iter()
            .find(|(_, n)| n.author_id() == Some("canvas-notice-action-0"))
            .and_then(|(_, n)| n.bounds())
            .expect("phone undo bounds");
        assert!(phone_notice_b.y1 as f32 <= phone_work_bottom + 1.0, "phone notice stays above phone bar: {phone_notice_b:?} vs {phone_work_bottom}");
        let phone_pt = [(phone_undo_b.x0 + phone_undo_b.x1) as f32 * 0.5, (phone_undo_b.y0 + phone_undo_b.y1) as f32 * 0.5];
        let phone_probe = phone_host.hit_probe(&[phone_pt]);
        let phone_desc = phone_probe[0].as_deref().unwrap_or_default();
        assert!(
            phone_desc.contains("NoticeAction") && phone_desc.contains("Undo"),
            "phone notice Undo must be pressable at {phone_pt:?}, got {phone_probe:?}"
        );
        let phone_down = phone_host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, phone_pt, phone_vp, 501_000_000));
        assert!(phone_down.ops.iter().all(|op| !matches!(op, crate::host::AppOutputOp::Action(SessionCommand::Chrome { .. }))));
        let phone_up = phone_host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, phone_pt, phone_vp, 502_000_000));
        assert!(phone_up.ui_actions().any(|a| matches!(a, UiAction::Notice { id, accept: true, action: Some(NoticeActionId::Undo) } if *id == phone_notice_id)));

        phone.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close }).unwrap();
        phone.dispatch(UiAction::BrushLibrary { action: layer_ui::BrushLibraryAction::OpenLibrary }).unwrap();
        phone.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Duplicate }).unwrap();
        phone.dispatch(UiAction::BrushLibrary { action: layer_ui::BrushLibraryAction::BackToLibrary }).unwrap();
        phone.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Delete }).unwrap();
        let sheet_notice_id = phone.state().notice.as_ref().expect("phone bottom-sheet delete notice").id;
        let sheet_snap = apply_host_measurements(&mut phone, phone_vp, 1.0, 3);
        let mut sheet_host = WorkspaceHost::new();
        sheet_host.set_accessibility_active(true);
        sheet_host.update_snapshot(sheet_snap, 0);
        let _ = sheet_host.build_scene(phone_vp, 1.0, Some(true), 1_000);
        let _ = sheet_host.build_scene(phone_vp, 1.0, Some(true), 500_000_000);
        let sheet_tree = sheet_host.build_accessibility_tree();
        let sheet_undo_b = sheet_tree.nodes.iter()
            .find(|(_, n)| n.author_id() == Some("canvas-notice-action-0"))
            .and_then(|(_, n)| n.bounds())
            .expect("phone bottom-sheet undo bounds");
        let sheet_pt = [(sheet_undo_b.x0 + sheet_undo_b.x1) as f32 * 0.5, (sheet_undo_b.y0 + sheet_undo_b.y1) as f32 * 0.5];
        let sheet_probe = sheet_host.hit_probe(&[sheet_pt]);
        let sheet_desc = sheet_probe[0].as_deref().unwrap_or_default();
        assert!(
            sheet_desc.contains("Popups") && sheet_desc.contains("NoticeAction") && sheet_desc.contains("Undo"),
            "phone bottom-sheet notice must lift into Popups at {sheet_pt:?}, got {sheet_probe:?}"
        );
        let _ = sheet_host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, sheet_pt, phone_vp, 501_000_000));
        let sheet_up = sheet_host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, sheet_pt, phone_vp, 502_000_000));
        assert!(sheet_up.ui_actions().any(|a| matches!(a, UiAction::Notice { id, accept: true, action: Some(NoticeActionId::Undo) } if *id == sheet_notice_id)));
    }

    #[test]
    fn vector_group_canvas_bar_more_menu_and_back_gesture_cover_wide_and_phone() {
        use layer_core::authored::{text::GroupItem, vector::*};

        let make_path = |id: u64, x: f64| {
            let geo = PathGeometry::new(vec![Subpath::new(&[[x, 120.], [x + 80., 120.], [x + 80., 200.], [x, 200.]].map(Anchor::corner), true)]).unwrap();
            let style = Arc::new(Style::new(vec![PaintEntry::Fill(Fill { paint: Paint::color(layer_core::color::RgbColor::BLACK), unknown: None })]));
            Record::Path(PathItem::new(ItemId(id), Arc::new(geo), style))
        };
        let make_doc_session = |viewport: [u32; 2], records: Vec<Record>| {
            let mut base = test_session_for_viewport(Platform::Gtk, viewport);
            base.dispatch(UiAction::Invoke { command: CommandId::NewVectorLayer }).unwrap();
            let layer = base.engine().document().working.occurrence.unwrap();
            let mut doc = base.engine().document().clone();
            let edit = doc.vector_object_edit(layer, VectorObject::from_records(records)).unwrap();
            doc.apply(edit).unwrap();
            let mut session = UiSession::from_project_localized(
                DummyRenderer::default(), doc, layer_ui::BeginSource::Clean, viewport, Platform::Gtk, base.localization().clone(),
            ).unwrap();
            let _ = session.inherit_window_state(&base);
            session.set_viewport([viewport[0] as f32, viewport[1] as f32], viewport).unwrap();
            session.dispatch(UiAction::Invoke { command: CommandId::Move }).unwrap();
            session.dispatch(UiAction::Invoke { command: CommandId::SelectAll }).unwrap();
            session
        };
        let settle_bar = |session: &mut UiSession<DummyRenderer>, host: &mut WorkspaceHost, viewport: [f32; 2], dark: bool, mut now: u64| {
            for _ in 0..4 {
                host.update_snapshot(Arc::new(snapshot_of(session)), now);
                let built = host.build_scene(viewport, 1.0, Some(dark), now);
                let measures: Vec<_> = built.actions.iter().filter(|a| matches!(a, UiAction::MeasureCanvasBar { .. })).cloned().collect();
                if !measures.is_empty() {
                    for m in measures { session.dispatch(m).unwrap(); }
                    now += 1_000;
                    continue;
                }
                if session.canvas_bar_presentation().is_some_and(|p| p.layout.is_none())
                    && let Some(due) = host.next_timer_ns()
                {
                    now = due.max(now + 1_000);
                    for a in host.tick_timers(now).into_ui_actions() { session.dispatch(a).unwrap(); }
                    continue;
                }
                return (built, now);
            }
            host.update_snapshot(Arc::new(snapshot_of(session)), now);
            (host.build_scene(viewport, 1.0, Some(dark), now), now)
        };

        for (viewport, dark) in [([1280.0_f32, 800.0], false), ([1280.0, 800.0], true), ([390.0, 844.0], false), ([390.0, 844.0], true)] {
            let mut session = make_doc_session([viewport[0] as u32, viewport[1] as u32], vec![make_path(1, 100.), make_path(2, 240.)]);
            let mut host = WorkspaceHost::new();
            host.set_accessibility_active(true);
            let (_, now) = settle_bar(&mut session, &mut host, viewport, dark, BAR_READY_NS);
            let tree = host.build_accessibility_tree();
            let more_b = tree.nodes.iter()
                .find(|(_, n)| n.author_id() == Some("canvas-bar-more"))
                .and_then(|(_, n)| n.bounds())
                .expect("canvas-bar-more bounds");
            let more_pt = [(more_b.x0 + more_b.x1) as f32 * 0.5, (more_b.y0 + more_b.y1) as f32 * 0.5];
            let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, more_pt, viewport, now + 1_000));
            let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, more_pt, viewport, now + 2_000));
            let built = host.build_scene(viewport, 1.0, Some(dark), now + 3_000);
            let texts: Vec<&str> = built.scene.display_list.commands.iter().filter_map(|c| match c {
                DrawCmd::TextRun(run) => Some(run.text.as_ref()),
                _ => None,
            }).collect();
            assert!(texts.contains(&"Group") && texts.contains(&"Ungroup"), "vp={viewport:?} dark={dark}: {texts:?}");

            let nested = vec![
                Record::Group(GroupItem::new(ItemId(10))),
                Record::Group(GroupItem::new(ItemId(11))),
                make_path(1, 120.),
                Record::End,
                Record::End,
            ];
            let mut nested_session = make_doc_session([viewport[0] as u32, viewport[1] as u32], nested);
            for _ in 0..3 {
                nested_session.dispatch(UiAction::Invoke { command: CommandId::EditPoints }).unwrap();
            }
            let mut host = WorkspaceHost::new();
            let (built, mut now) = settle_bar(&mut nested_session, &mut host, viewport, dark, BAR_READY_NS);
            assert!(built.scene.display_list.commands.iter().any(|c| matches!(c, DrawCmd::TextRun(run) if run.text.as_ref() == "Done")));
            assert!(!host.handle_back_gesture(crate::BackGesture::Started, now + 1_000).consumed, "EditPoints blocks gallery back scrub");
            for (step, expect_move) in [(1u64, true), (2, false), (3, false)] {
                now += 100_000;
                let out = host.handle_back_gesture(crate::BackGesture::Committed, now);
                assert!(out.consumed, "step {step} back gesture consumed");
                let actions: Vec<_> = out.into_ui_actions().collect();
                if expect_move {
                    assert!(actions.iter().any(|a| matches!(a, UiAction::Invoke { command: CommandId::Move })), "{actions:?}");
                } else {
                    assert!(actions.iter().any(|a| matches!(a, UiAction::Layer { action: layer_ui::LayerAction::LeaveVectorGroup })), "{actions:?}");
                }
                for a in actions { nested_session.dispatch(a).unwrap(); }
                let (_, next_now) = settle_bar(&mut nested_session, &mut host, viewport, dark, now + 1_000);
                now = next_now;
                if step < 3 {
                    assert!(!host.handle_back_gesture(crate::BackGesture::Started, now + 1_000).consumed, "group scope step {step} blocks gallery scrub");
                }
            }
            assert!(nested_session.state().canvas_bar.as_ref().is_some_and(|b| b.completion.is_empty()), "back at root clears Done button");
            assert!(host.handle_back_gesture(crate::BackGesture::Started, now + 100_000).consumed, "gallery scrub resumes at root");
        }
    }
}

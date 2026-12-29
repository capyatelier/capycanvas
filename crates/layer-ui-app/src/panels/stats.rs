use ctk::{Span, place};
use ctk_scene::{CursorIcon, Rect};
use layer_ui_kit::components::charts::{paint_stats_panel, stats_content_height};
use layer_ui_kit::metrics::stats::*;

use crate::panel_ctx::PanelContentContext;
use layer_ui::{MessageId, snapshot::{CrashReportButton, UiSnapshot}};
use super::{CopyTarget, PanelButtonOptions, PanelPart, PanelPartKey, bind_panel_button};

pub(super) fn recording_key() -> u64 { ctk::hash_key("stroke-recording") }
pub(super) fn copy_key() -> u64 { ctk::hash_key("copy-details") }
pub(super) fn crash_report_key() -> u64 { ctk::hash_key("save-crash-report") }

pub(super) fn offers_crash_report(snap: &UiSnapshot) -> bool { snap.crash_report != CrashReportButton::Unavailable }

pub(super) fn paint(ctx: &mut PanelContentContext<'_>, body: Rect) {
    if body.width < MIN_BODY_WIDTH || body.height < MIN_BODY_HEIGHT { return; }
    let m = ctx.theme.metrics;
    let inset = Span::inset(m.spacing.panel_inset, MIN_VIEWPORT_SIZE);
    let viewport = place(body, inset, inset);
    let loc = &ctx.snapshot.settings.localization;
    let stats_opt = ctx.snapshot.stats.as_ref().as_ref();
    let offers_report = offers_crash_report(ctx.snapshot);
    let content_h = stats_content_height(stats_opt, offers_report, &m).max(viewport.height);

    ctx.with_scroll(viewport, content_h, |ctx, _| {
        let parent = ctx.a11y_parent;
        let painted = ctx.with_inventory(|paint, theme, record| paint_stats_panel(paint, theme, viewport, stats_opt, offers_report, loc, parent, record));
        for (index, (rect, tip)) in painted.tips.into_iter().enumerate() {
            let key = ctk::hash_key(("stats-tip", index));
            ctx.push_part_cursor(rect, CursorIcon::Default, PanelPart::Local { key });
            ctx.parts.declare_tip(&PanelPartKey::Local(key), layer_ui_kit::components::tooltip::content(tip));
        }
        let (rect, copy) = (painted.recording, painted.copy);
        let button = ctx.snapshot.recording_button;
        let label = layer_ui::stroke_recording_label(button.phase, loc);
        let key = recording_key();
        let state = ctx.interaction_for_part(&PanelPartKey::Local(key), None).with(ctk::Interaction::DISABLED, button.saving);
        let rect = ctx.with_inventory(|paint, theme, record| layer_ui_kit::components::controls::paint_leading_panel_button(
            paint, theme, rect, &label, state, record));
        bind_panel_button(ctx, rect, key, None, &label, PanelButtonOptions {
            author_id: Some("stroke-recording"), enabled: !button.saving, ..Default::default()
        });
        let copied = ctx.copied == Some(CopyTarget::Diagnostics);
        let label = loc.text(if copied { MessageId::NATIVE_COLOR_COPIED } else { MessageId::DIAGNOSTICS_COPY_DETAILS });
        let key = copy_key();
        let state = ctx.interaction_for_part(&PanelPartKey::Local(key), None);
        let rect = ctx.with_inventory(|paint, theme, record| layer_ui_kit::components::controls::paint_leading_panel_button(
            paint, theme, copy, &label, state, record));
        bind_panel_button(ctx, rect, key, None, &label, PanelButtonOptions { author_id: Some("copy-details"), enabled: stats_opt.is_some(), ..Default::default() });
        if let Some(rect) = painted.crash_report {
            let saving = ctx.snapshot.crash_report == CrashReportButton::Saving;
            let label = loc.text(MessageId::DIAGNOSTICS_SAVE_CRASH_REPORT);
            let key = crash_report_key();
            let state = ctx.interaction_for_part(&PanelPartKey::Local(key), None).with(ctk::Interaction::DISABLED, saving);
            let rect = ctx.with_inventory(|paint, theme, record| layer_ui_kit::components::controls::paint_leading_panel_button(
                paint, theme, rect, &label, state, record));
            bind_panel_button(ctx, rect, key, None, &label, PanelButtonOptions { author_id: Some("save-crash-report"), enabled: !saving, ..Default::default() });
        }
    });
}

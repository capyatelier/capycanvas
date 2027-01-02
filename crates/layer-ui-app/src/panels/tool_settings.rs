use ctk::{
    ImeCursorState, Interaction,
    PointerPhase, ScrollAreaKey, ScrollView,
    Update, hash_key,
};
use ctk_scene::{CursorIcon, Rect, TextAlign};
use layer_ui::{
    BarEntry, CanvasBarFace, CanvasBarItem, CanvasBarSlot, CanvasBarView, ContactPhase,
    CustomizationAction, EffectAction, LevelsBarModel, LevelsMarkerRole, NumericControl,
    NumericKind, Panel, PropertyKind, ToolOption, UiAction,
};
use layer_ui_kit::components::controls::{
    GradientBarGeometry, TextRole, ToolChoiceItem, ToolChoices, ToolControlStyle, ToolField,
    ToolNumberStyle, ToolSettingsList, labeled_control_rows, paint_canvas_bar_split_button,
    paint_panel_menu, paint_split_toggle_row, reset_dot_reserve,
};
use layer_ui_kit::components::form::{OrderedListDrag, OrderedListGeometry, OrderedListStep};
use layer_ui_kit::components::header::{
    CanvasBarButtonDraw, canvas_bar_button_rect, canvas_bar_color_track_rects,
    canvas_bar_control_rect, canvas_bar_count_rects, canvas_bar_tile_rect, canvas_bar_tone_rects,
    levels_t_for_x, paint_canvas_bar_button, paint_canvas_bar_caption,
    paint_canvas_bar_color_dot, paint_canvas_bar_color_swatch, paint_canvas_bar_levels_plot,
    paint_canvas_bar_separator, paint_canvas_bar_tone_swatch, paint_canvas_bar_track_pill,
};
use layer_ui_kit::components::number_row::{
    NumberRow, NumberRowLayout, NumberRowMode, paint_numeric_readout_aligned,
};
use layer_ui_kit::components::settings_bar_popover::{
    SettingsBarCommandRow, SettingsBarEditAction, SettingsBarHeader, SettingsBarPopover,
    SettingsBarPopoverOptions, SettingsBarRowDecoration,
};

use crate::SliderId;
use crate::a11y::slider_input_node_id;
use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, NumericPanelControls, PanelEvent, PanelSliderGroup,
    PanelModule, PanelPart, PanelPartKey,
    dispatch_standard_panel_event, paint_labeled_context_menu_button, paint_tool_choice_menu, paint_tool_controls,
};

fn tool_list<'a>(snapshot: &'a layer_ui::UiSnapshot, width: f32, metrics: &'a layer_ui_kit::CapyMetrics) -> ToolSettingsList<'a> {
    ToolSettingsList::new(&snapshot.tool_panel.rows, width, metrics)
}

pub(crate) fn choice_action(choice: ToolChoiceItem<'_>) -> UiAction {
    match choice {
        ToolChoiceItem::Choice(i) => i.action.clone(),
        ToolChoiceItem::Command(i) => UiAction::Invoke { command: i.id },
        ToolChoiceItem::Panel(i) => i.action.clone(),
    }
}

pub(crate) fn tool_choice_menu<'a>(label: &str, items: impl Iterator<Item = ToolChoiceItem<'a>> + Clone) -> Option<layer_ui::ContextMenu> {
    if !items.clone().any(ToolChoiceItem::enabled) { return None; }
    Some(layer_ui::ContextMenu { title: label.to_owned(), sections: vec![items.map(|item| {
        let mut choice = layer_ui::ContextMenuItem::command(item.label(), choice_action(item)).radio(item.selected());
        choice.enabled = item.enabled();
        choice.icon = item.icon().map(Into::into);
        choice
    }).collect()] })
}

pub(crate) const DYNAMICS_SURFACE: u64 = 0x7072_6573_7375_7265;
pub(crate) const SETTINGS_BAR_SURFACE_KEY: u64 = 0x7365_7474_696e_6773;
pub(crate) const BAR_EDITOR_SURFACE_KEY: u64 = 0x7365_7474_696e_6564;
pub(crate) const BAR_EDITOR_SHEET_GRIP_KEY: u64 = 0x7365_7474_696e_6772;
pub(crate) const SETTINGS_BAR_MORE_KEY: u64 = 0x7365_7474_696e_6d6f;
const SETTINGS_BAR_ADD_DIVIDER_KEY: u64 = 0x7365_7474_696e_6164;
const PHONE_BAR_MENU_BACK_KEY: u64 = 0x7365_7474_696e_626b;
pub(crate) const BAR_A11Y_MOVE_UP: i32 = 1;
pub(crate) const BAR_A11Y_MOVE_DOWN: i32 = 2;

fn applicable_bar_entries(bar: &CanvasBarView) -> Vec<(usize, &layer_ui::SettingsBarEntry)> {
    bar.entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| entry.in_list())
        .collect()
}

fn settings_bar_edit_brush<'a>(snap: &'a layer_ui::UiSnapshot, tool_key: &str) -> Option<&'a layer_ui::ToolPanelCommand> {
    tool_key.starts_with("brush/").then(|| {
        snap.tool_panel.rows.iter().find_map(|row| match row {
            layer_ui::ToolPanelRow::Button(cmd) if cmd.command == layer_ui::CommandId::EditBrush => Some(cmd),
            layer_ui::ToolPanelRow::Buttons { items, .. } => items.iter().find(|c| c.command == layer_ui::CommandId::EditBrush),
            _ => None,
        })
    }).flatten()
}

pub(crate) fn settings_bar_phone_bottom_extra(metrics: &layer_ui_kit::CapyMetrics, corner_r: f32, margin: f32) -> f32 {
    (corner_r - metrics.radius.control - margin - metrics.drawer.padding).max(0.0)
}

pub(crate) fn bar_overflow_line(
    snap: &layer_ui::UiSnapshot,
    slot: CanvasBarSlot,
    live_fit: Option<&layer_ui::SettingsBarFit>,
) -> Option<usize> {
    let bar = snap.bar_view(slot)?;
    match slot {
        CanvasBarSlot::Settings => {
            let fit = live_fit.or_else(|| {
                snap.bar_presentation(slot)
                    .filter(|p| p.context == bar.context && p.layout.is_some())
                    .and_then(|_| snap.settings_bar_fit.as_ref().as_ref())
            })?;
            bar.overflow_line_index(|id| fit.items.iter().any(|r| r.id == id))
        }
        CanvasBarSlot::Command => {
            let shown = snap.bar_presentation(slot)
                .filter(|p| p.context == bar.context)
                .and_then(|p| p.layout)?
                .items;
            bar.overflow_line_index(|id| bar.items.iter().take(shown).any(|item| item.setting_id() == Some(id)))
        }
    }
}

pub(crate) fn settings_bar_popover_spec(
    snap: &layer_ui::UiSnapshot,
    slot: CanvasBarSlot,
    bottom_extra: f32,
) -> Option<(&str, usize, SettingsBarPopoverOptions<'_>)> {
    let bar = snap.bar_view(slot)?;
    let options = SettingsBarPopoverOptions {
        touch_targets: snap.settings.platform.touch_primary(),
        bottom_extra,
        overflow_at: bar_overflow_line(snap, slot, None),
        ..Default::default()
    };
    Some((bar.key.as_deref()?, applicable_bar_entries(bar).len(), options))
}

fn set_bar_entries(bar: &CanvasBarView, edit: impl FnOnce(&mut Vec<BarEntry>)) -> Option<UiAction> {
    let key = bar.key.as_deref()?;
    let mut entries: Vec<_> = bar.entries.iter().map(|e| BarEntry { id: e.id.clone(), visible: e.visible }).collect();
    edit(&mut entries);
    Some(UiAction::Customize { action: CustomizationAction::SetBarSettings { key: key.to_owned(), entries } })
}

pub(crate) fn step_bar_entry(bar: &CanvasBarView, id: u64, delta: isize) -> Option<UiAction> {
    let vis_index = applicable_bar_entries(bar).iter().position(|(_, e)| hash_key(e.id.as_str()) == id)?;
    let next = usize::try_from(vis_index as isize + delta).ok()?;
    bar.move_entry(vis_index, next)
}

fn single_bar_action(face: Option<CanvasBarFace>, option: &ToolOption) -> Option<(ToolChoiceItem<'_>, Option<&str>, bool)> {
    match (face, option) {
        (Some(CanvasBarFace::Action), ToolOption::Choice { items, .. }) if items.len() == 1 => {
            Some((ToolChoiceItem::Choice(&items[0]), items[0].disabled_reason.as_deref(), false))
        }
        (Some(CanvasBarFace::Toggle), ToolOption::Checklist { items, .. }) if items.len() == 1 => {
            Some((ToolChoiceItem::Choice(&items[0]), items[0].disabled_reason.as_deref(), true))
        }
        (_, ToolOption::Button { item, .. }) => {
            Some((ToolChoiceItem::Choice(item), item.disabled_reason.as_deref(), false))
        }
        (_, ToolOption::Action { state, checkable, .. }) => {
            Some((ToolChoiceItem::Command(state), state.disabled_reason.as_deref(), *checkable))
        }
        _ => None,
    }
}

fn bar_item_name(item: &CanvasBarItem) -> &str {
    if item.menu.is_some() {
        return &item.label;
    }
    match &item.option {
        ToolOption::Numeric(s) => &s.label,
        ToolOption::Range { label, .. } | ToolOption::Choice { label, .. } => label,
        ToolOption::Checklist { label, items, .. } => if label.is_empty() { items.first().map_or(label.as_ref(), |i| i.label.as_ref()) } else { label.as_ref() },
        ToolOption::Button { item, .. } => item.tooltip.as_deref().unwrap_or(&item.label),
        ToolOption::Gradient(c) => &c.label,
        ToolOption::Property { control, .. } => &control.label,
        ToolOption::Levels(_) => &item.label,
        ToolOption::Action { state, .. } => &state.label,
    }
}

fn bind_radio_tile(
    ctx: &mut PanelContentContext<'_>,
    rect: Rect,
    key: u64,
    choice: &layer_ui::ToolSetItem,
    action: UiAction,
    author: &str,
    icon_only: bool,
) {
    let tip = choice.disabled_reason.as_deref().or(choice.tooltip.as_deref()).unwrap_or(&choice.label);
    super::bind_panel_button(ctx, rect, key, action, tip, super::PanelButtonOptions {
        enabled: choice.enabled,
        role: accesskit::Role::RadioButton,
        selected: Some(choice.selected),
        toggled: Some(choice.selected),
        icon_only,
        author_id: Some(author),
        ..Default::default()
    });
}

#[derive(Clone, Copy)]
struct BarEntrySlot {
    bar: Rect,
    rect: Rect,
    compact: bool,
    row_idx: usize,
}

struct LevelsDrag {
    press: ctk::PressId,
    model: LevelsBarModel,
    role: LevelsMarkerRole,
    rect: Rect,
    reset: Option<layer_ui::SettingResetBinding>,
}

impl LevelsDrag {
    fn value_at(&self, x: f32) -> f32 {
        self.model.value_for_position(self.role, levels_t_for_x(self.rect, x))
    }
    fn initial(&self) -> f32 {
        self.model.marker(self.role).value
    }
    fn intent(&self, edits: &crate::host::RunningEdits, phase: ContactPhase, value: f32) -> Option<AppIntent> {
        let cid = edits.get(self.press)?;
        let action = self.model.gesture_action(self.role, phase, value);
        Some(AppIntent::from(match phase {
            ContactPhase::Cancel => layer_ui::ControlInput::cancel(cid),
            ContactPhase::Up => layer_ui::ControlInput::up(cid, action),
            _ => layer_ui::ControlInput::moved(cid, action),
        }))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum BarPopoverTarget {
    Drawer { slot: CanvasBarSlot, key: u64, mode: layer_ui::BarMode },
    CommandGroup {
        context: layer_ui::CanvasBarContext,
        group: layer_ui::CanvasBarEditorGroup,
    },
}

impl BarPopoverTarget {
    pub(crate) fn slot(self) -> CanvasBarSlot { match self { Self::Drawer { slot, .. } => slot, Self::CommandGroup { .. } => CanvasBarSlot::Command } }
}

impl Default for BarPopoverTarget {
    fn default() -> Self { Self::Drawer { slot: CanvasBarSlot::Settings, key: 0, mode: layer_ui::BarMode::Standard } }
}

fn bar_editor_target_live(target: BarPopoverTarget, snap: &layer_ui::UiSnapshot) -> bool {
    match target {
        BarPopoverTarget::Drawer { slot, key, mode } => snap.bar_view(slot)
            .filter(|_| mode.is_keep_clear() || !snap.bar_presentation(slot).is_some_and(|p| p.suppressed))
            .is_some_and(|b| b.has_drawer() && b.mode == mode && b.key.as_deref().map(hash_key) == Some(key)),
        BarPopoverTarget::CommandGroup { context, group } => snap.bar_view(CanvasBarSlot::Command)
            .filter(|_| !snap.bar_presentation(CanvasBarSlot::Command).is_some_and(|p| p.suppressed))
            .is_some_and(|b| b.context == context && group.offered_in_panel(&snap.tool_panel)),
    }
}

struct PhoneBarMenuPage {
    context: layer_ui::CanvasBarContext,
    menu: layer_ui::CanvasBarMenuId,
    path: Vec<(String, f32)>,
    root_scroll: f32,
}

fn resolve_phone_bar_menu<'a>(
    root: &'a layer_ui::ContextMenu,
    path: &[(String, f32)],
) -> Option<(&'a str, &'a [Vec<layer_ui::ContextMenuItem>])> {
    let mut title = root.title.as_str();
    let mut sections = root.sections.as_slice();
    for (label, _) in path {
        let child = sections.iter().flatten().find(|item| !item.sections.is_empty() && item.label == *label)?;
        title = child.label.as_str();
        sections = child.sections.as_slice();
    }
    Some((title, sections))
}

pub(crate) type BarEditorPin = std::cell::Cell<Option<(f32, [f32; 4])>>;

pub struct ToolSettingsPanel {
    slot: crate::hit::PanelSlot,
    bar_context: Option<layer_ui::CanvasBarContext>,
    bar_editor: ctk::Popover<BarPopoverTarget>,
    bar_editor_x: BarEditorPin,
    bar_drag: Option<(u64, OrderedListDrag)>,
    phone_menu: Option<PhoneBarMenuPage>,
    fresh_divider: Option<(String, std::cell::Cell<Option<u64>>)>,
    dynamics: ctk::Popover<&'static str>,
    pub(super) dynamics_scroll: Option<ScrollView>,
    pub(crate) sliders: PanelSliderGroup,
    pub(crate) scroll: ScrollView,
    pub(super) controls: NumericPanelControls,
    gradient: super::gradient::GradientEditor,
    curve_drag: Option<super::properties::CurveDrag>,
    curve_points: usize,
    levels_drag: Option<ctk::DirectDrag<LevelsDrag>>,
}

fn tool_dynamics_steer(mount: ctk::MountId, setting: &str) -> ctk_scene::SteerKey {
    ctk_scene::SteerKey::hashed(0x46, &ctk::hash_key((mount, setting)).to_le_bytes())
}

fn bar_editor_entry(generation: u64, slot: CanvasBarSlot, mode: layer_ui::BarMode) -> ctk_scene::SurfaceEntry {
    let preset = match mode {
        layer_ui::BarMode::KeepClear => ctk_scene::SurfacePreset::Explicit,
        layer_ui::BarMode::Standard if slot.is_settings() => ctk_scene::SurfacePreset::POPUP_MODAL.allow_pen_with_adjustment(),
        layer_ui::BarMode::Standard | layer_ui::BarMode::Trial => ctk_scene::SurfacePreset::POPUP_MODAL,
    };
    ctk_scene::SurfaceEntry::new(ctk_scene::SurfaceId::popover(generation), preset)
        .with_steered_by(ctk_scene::SteerKeys::one(layer_ui::steer_bar_strip(slot)))
}

impl ToolSettingsPanel {
    pub fn new(scroll_key: ScrollAreaKey, secondary: Option<ctk::MountId>, slot: crate::hit::PanelSlot) -> Self {
        let surface = if slot.is_settings_bar() {
            layer_ui::ControlSurface::SettingsBar
        } else {
            layer_ui::ControlSurface::ToolPanel
        };
        Self {
            slot,
            bar_context: None,
            bar_editor: ctk::Popover::default(),
            bar_editor_x: std::cell::Cell::new(None),
            bar_drag: None,
            phone_menu: None,
            fresh_divider: None,
            dynamics: ctk::Popover::default(),
            dynamics_scroll: None,
            sliders: ctk::SliderGroup::with_filter(|id| {
                matches!(
                    id,
                    SliderId::ToolSetting(_)
                        | SliderId::LayerProperty { .. }
                        | SliderId::GradientPosition { .. }
                )
            })
            .with_hold_precision(),
            scroll: ScrollView::new(scroll_key),
            controls: NumericPanelControls::new(Panel::ToolSettings, secondary).with_surface(surface),
            gradient: Default::default(),
            curve_drag: None,
            curve_points: 0,
            levels_drag: None,
        }
    }

    pub(super) fn bar_editor_target(&self, snap: &layer_ui::UiSnapshot) -> Option<(u64, BarPopoverTarget)> {
        let target = self.bar_editor.open_key()?;
        let generation = self.bar_editor.generation()?;
        bar_editor_target_live(target, snap).then_some((generation, target))
    }

    pub(super) fn bar_editor_x(&self) -> &BarEditorPin {
        &self.bar_editor_x
    }

    fn close_bar_editor(&mut self) -> bool {
        self.bar_editor_x.set(None);
        self.bar_editor.close()
    }

    pub(crate) fn bar_editor_surface_entry(
        &self,
        snap: &layer_ui::UiSnapshot,
    ) -> Option<ctk_scene::SurfaceEntry> {
        let (generation, target) = self.bar_editor_target(snap)?;
        match target {
            BarPopoverTarget::CommandGroup { group, .. } => snap
                .tool_panel
                .rows
                .iter()
                .any(|row| group.matches_row(row))
                .then(|| bar_editor_entry(generation, CanvasBarSlot::Command, layer_ui::BarMode::Standard)),
            BarPopoverTarget::Drawer { slot, .. } => {
                if snap.active_phone_sheet.is_some() {
                    return None;
                }
                let bar = snap.bar_view(slot)?;
                bar.key.as_deref()?;
                Some(bar_editor_entry(generation, slot, bar.mode))
            }
        }
    }

    pub(crate) fn dynamics_surface_entry(
        &self,
        mount: ctk::MountId,
        snap: &layer_ui::UiSnapshot,
        parent: Option<ctk_scene::SurfaceId>,
    ) -> Option<ctk_scene::SurfaceEntry> {
        let id = self.dynamics.open_key()?;
        let generation = self.dynamics.generation()?;
        self.dynamics_scroll.as_ref()?;
        snap.brush.tool_panel_settings().any(|s| s.id == id).then(|| {
            let mut entry = ctk_scene::SurfaceEntry::new(
                ctk_scene::SurfaceId::popover(generation),
                ctk_scene::SurfacePreset::POPUP_PASS_THROUGH,
            )
            .with_steered_by(ctk_scene::SteerKeys::one(tool_dynamics_steer(mount, id)));
            entry.parent = parent;
            entry
        })
    }
    pub(super) fn toggle_bar_drawer(&mut self, slot: CanvasBarSlot, snap: &layer_ui::UiSnapshot) -> bool {
        let Some(bar) = snap.bar_view(slot).filter(|b| b.has_drawer()) else { return false };
        let Some(tool_key) = bar.key.as_deref() else { return false };
        let target = BarPopoverTarget::Drawer { slot, key: hash_key(tool_key), mode: bar.mode };
        let same = self.bar_editor.open_key() == Some(target);
        let _ = self.close_bar_editor();
        if !same { self.bar_editor.open(target); }
        true
    }
    pub(super) fn step_back_phone_menu(&mut self) -> bool {
        let Some(page) = self.phone_menu.as_mut() else { return false };
        let restore = match page.path.pop() {
            Some((_, scroll_y)) => scroll_y,
            None => {
                let root_scroll = page.root_scroll;
                self.phone_menu = None;
                root_scroll
            }
        };
        let _ = self.scroll.sync_offset(restore, None);
        self.controls.revision = self.controls.revision.wrapping_add(1);
        true
    }

    pub(super) fn open_command_bar_editor(&mut self, context: layer_ui::CanvasBarContext, group: layer_ui::CanvasBarEditorGroup) -> bool {
        let target = BarPopoverTarget::CommandGroup { context, group };
        let _ = self.close_bar_editor();
        self.bar_editor.open(target);
        true
    }

    fn bind_published_bar_menu(
        ctx: &mut PanelContentContext<'_>,
        rect: Rect,
        key: u64,
        context: layer_ui::CanvasBarContext,
        dropdown: &layer_ui::CanvasBarDropdown<'_>,
        author: &str,
        icon_only: bool,
    ) -> (Interaction, bool) {
        let enabled = dropdown.enabled && ctx.snapshot.canvas_bar_menu(context, dropdown.menu).is_some();
        let node = ctx.button_node(&PanelPartKey::Menu(key)).unwrap();
        let state = ctx.interaction_for_part(&PanelPartKey::Menu(key), Some(node));
        let part = PanelPart::Menu {
            key: crate::popup::PanelMenuKey::canvas_bar(key, context, dropdown.menu, ctx.snapshot),
            source: crate::popup::MenuSource::Published(crate::popup::AppPopupKey::CanvasBarMenu { context, id: dropdown.menu }),
            node,
        };
        super::bind_button_target(
            ctx, rect, part, node, dropdown.label,
            super::PanelButtonOptions { enabled, has_popup: true, icon_only, author_id: Some(author), ..Default::default() },
        );
        (state, enabled)
    }

    fn paint_settings_bar(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        let (Some(bar), Some(fit)) = (ctx.snapshot.bar_view(CanvasBarSlot::Settings), ctx.settings_bar_fit) else { return };
        let cursor = if !ctx.settings_bar_floating {
            CursorIcon::Default
        } else if ctx.interaction_for_part(&PanelPartKey::Local(SETTINGS_BAR_SURFACE_KEY), None).is_pressed() {
            CursorIcon::Grabbing
        } else {
            CursorIcon::Grab
        };
        ctx.push_part_cursor(body, cursor, PanelPart::Local { key: SETTINGS_BAR_SURFACE_KEY });
        let paint_entry = |ctx: &mut PanelContentContext<'_>, slot: BarEntrySlot, item: &CanvasBarItem| {
            let excluded = slot.compact
                || matches!(item.setting.as_ref().map(|s| s.face), None | Some(CanvasBarFace::Count | CanvasBarFace::ChoiceIcon | CanvasBarFace::ChoiceWord | CanvasBarFace::Checklist | CanvasBarFace::ColorSwatch | CanvasBarFace::GradientStrip | CanvasBarFace::CurvePlot | CanvasBarFace::Action))
                || matches!(&item.option, ToolOption::Action { checkable: false, .. } | ToolOption::Gradient(_))
                || matches!(&item.option, ToolOption::Property { control, .. } if matches!(control.kind, PropertyKind::Color { .. } | PropertyKind::Choice { .. } | PropertyKind::Curve | PropertyKind::Gradient));
            let reset = (!excluded).then(|| item.setting_id().and_then(|id| ctx.snapshot.controls.resolve_bar_reset(CanvasBarSlot::Settings, id))).flatten();
            ctx.with_bar_reset(reset, |ctx| self.paint_bar_entry(ctx, bar.context, slot, item));
        };
        for (idx, entry) in fit.items.iter().enumerate() {
            let slot_rect = layer_ui_kit::bounds_to_rect(entry.bounds).translate(body.x, body.y);
            if let Some(item) = bar.items.iter().find(|i| i.setting_id() == Some(entry.id.as_str())) {
                paint_entry(ctx, BarEntrySlot { bar: body, rect: slot_rect, compact: entry.compact, row_idx: idx }, item);
            }
        }
        let more_r = layer_ui_kit::bounds_to_rect(fit.more).translate(body.x, body.y);
        if !more_r.is_empty() {
            let state = ctx.interaction_for_part(&PanelPartKey::Local(SETTINGS_BAR_MORE_KEY), None);
            let mut draw = CanvasBarButtonDraw::bar("", Some("layer-more-symbolic"), true, hash_key((ctx.panel_mount, SETTINGS_BAR_MORE_KEY)));
            draw.enabled = bar.has_drawer();
            draw.selected = if !ctx.settings_bar_floating {
                ctx.snapshot.active_phone_sheet == Some(layer_ui::PhoneSheetKind::Bar { slot: CanvasBarSlot::Settings })
            } else {
                bar.key.as_deref().is_some_and(|k| matches!(
                    self.bar_editor.open_key(),
                    Some(BarPopoverTarget::Drawer { slot: CanvasBarSlot::Settings, key, .. }) if key == hash_key(k)
                ))
            };
            paint_canvas_bar_button(&mut ctx.paint, ctx.theme, more_r, draw, state);
            let label = ctx.snapshot.settings.localization.text(layer_ui::MessageId::TOOLBAR_MORE);
            let steer = ctx.settings_bar_floating.then(|| ctk_scene::SteerTarget::keep(layer_ui::steer_bar_strip(CanvasBarSlot::Settings)));
            let prev = steer.map(|s| ctx.paint.begin_steer(Some(s)));
            super::bind_panel_button(ctx, more_r, SETTINGS_BAR_MORE_KEY, None, &label, super::PanelButtonOptions {
                enabled: draw.enabled, author_id: Some("settings-bar-more"), has_popup: true, icon_only: true, ..Default::default()
            });
            if let Some(prev) = prev { ctx.paint.end_steer(prev); }
        }
        for (idx, entry) in fit.completion.iter().enumerate() {
            let slot_rect = layer_ui_kit::bounds_to_rect(entry.bounds).translate(body.x, body.y);
            if let Some(item) = bar.completion.iter().find(|i| i.setting_id() == Some(entry.id.as_str())) {
                if item.separated {
                    paint_canvas_bar_separator(&mut ctx.paint, ctx.theme, slot_rect.x, slot_rect.y, slot_rect.height, 1.0);
                }
                paint_entry(ctx, BarEntrySlot { bar: body, rect: slot_rect, compact: entry.compact, row_idx: fit.items.len() + idx }, item);
            }
        }
    }

    fn paint_command_bar_group_popover(&self, ctx: &mut PanelContentContext<'_>, opener: Rect, group: layer_ui::CanvasBarEditorGroup) {
        let rows: Vec<_> = ctx.snapshot.tool_panel.rows.iter().filter(|row| group.matches_row(row)).cloned().collect();
        if rows.is_empty() { return; }
        let vp = ctx.usable_viewport;
        ctx.panel_clip = vp;
        let m = ctx.theme.metrics;
        let (width, content_width) = layer_ui_kit::components::number_row::PanelPopover::titled_width(vp);
        let title = group.title(
            rows.iter().filter_map(|row| match row {
                layer_ui::ToolPanelRow::Number(n) => Some(n.setting.label.as_ref()),
                _ => None,
            }),
            &ctx.snapshot.settings.localization,
        );
        let list = ToolSettingsList::with_title(&rows, content_width, &m, &title);
        let popup_prev = ctx.bar_editor_generation.map(|g| {
            ctx.paint.begin_popup(bar_editor_entry(g, CanvasBarSlot::Command, layer_ui::BarMode::Standard))
        });
        let (surface, body) = layer_ui_kit::components::number_row::PanelPopover::titled(
            &mut ctx.paint, ctx.theme, opener, vp, &title, width, list.height(),
        );
        ctx.panel_clip = surface.outline.bounds();
        if ctx.bar_editor_generation.is_some() { ctx.bind_popover_surface(surface.outline, BAR_EDITOR_SURFACE_KEY); }
        ctx.with_scroll(body, list.height(), |ctx, _| {
            list.fields(Rect { height: list.height(), ..body }, 0.0, |idx, r, field| {
                self.controls.paint_field(ctx, None, idx, r, field, None);
            });
        });
        if let Some(prev) = popup_prev { ctx.paint.end_popup(prev); }
    }

    fn bind_bar_reorder_grip(&self, ctx: &mut PanelContentContext<'_>, popup: &SettingsBarPopover, grip_rect: Rect, (vis_idx, total): (usize, usize), (entry_id, label): (&str, &str)) {
        let row_id = hash_key(entry_id);
        let grip_node = ctx.scoped_node(accesskit::NodeId(hash_key(("settings-bar-grip", entry_id))));
        let part = PanelPart::BarReorderGrip {
            id: row_id, index: vis_idx, list_top: popup.list.y, pitch: popup.pitch, count: total, gap: popup.overflow_gap(), node: grip_node,
        };
        let grip_cursor = ctk::CursorRole::Handle { lifted: self.bar_drag.is_some() }.icon();
        let author = format!("settings-bar-grip-{entry_id}");
        let loc = &ctx.snapshot.settings.localization;
        if ctx.bind_control(
            grip_rect, part, crate::panel_ctx::MountedFocus::Button.control(grip_node, grip_cursor), None,
            |hit, bounds| {
                let mut node = ctk::a11y::focusable_node(accesskit::Role::Button, author, label, bounds);
                if vis_idx > 0 {
                    node.push_custom_action(accesskit::CustomAction {
                        id: BAR_A11Y_MOVE_UP, description: loc.text(layer_ui::MessageId::NATIVE_HEADER_MOVE_UP).to_string(),
                    });
                }
                if vis_idx + 1 < total {
                    node.push_custom_action(accesskit::CustomAction {
                        id: BAR_A11Y_MOVE_DOWN, description: loc.text(layer_ui::MessageId::NATIVE_HEADER_MOVE_DOWN).to_string(),
                    });
                }
                if !node.custom_actions().is_empty() { node.add_action(accesskit::Action::CustomAction); }
                (crate::targets::A11yBinding::PanelButton(hit), node)
            },
        ).is_some() {
            ctx.parts.declare_tip(&PanelPartKey::BarReorderGrip(row_id), label);
        }
    }

    fn bind_phone_bar_sheet_chrome(ctx: &mut PanelContentContext<'_>, sheet: crate::panel_ctx::PhoneSheetPanelContext<'_>, opener: Rect) -> (f32, f32) {
        let _ = ctx.parts.register_keyed(ctx.panel_mount, PanelPartKey::Local(BAR_EDITOR_SURFACE_KEY), PanelPart::Local { key: BAR_EDITOR_SURFACE_KEY });
        if let Some(band) = sheet.grip_band_hit {
            let content = sheet.sample.content_rect;
            let header = Rect { height: ctx.theme.metrics.drawer.header_height.min(content.height), ..content };
            let hit = ctx.parts.register_keyed(ctx.panel_mount, PanelPartKey::Local(BAR_EDITOR_SHEET_GRIP_KEY), PanelPart::Local { key: BAR_EDITOR_SHEET_GRIP_KEY });
            for shape in [header, band] { ctx.paint.hit_unconditional_cursor(shape, CursorIcon::Grab, hit); }
        }
        let pad = ctx.theme.metrics.drawer.padding;
        let corner_r = sheet.sample.outer_radii.0[2].max(sheet.sample.outer_radii.0[3]);
        let margin = (sheet.sample.open_rect.max_y() - opener.max_y()).max(0.0);
        (pad, pad + settings_bar_phone_bottom_extra(&ctx.theme.metrics, corner_r, margin).max(sheet.sample.end_inset()))
    }

    fn paint_phone_bar_menu(&self, ctx: &mut PanelContentContext<'_>, opener: Rect, sheet: crate::panel_ctx::PhoneSheetPanelContext<'_>, title: &str, sections: &[Vec<layer_ui::ContextMenuItem>], depth: usize) {
        let loc = &ctx.snapshot.settings.localization;
        let (pad, bottom_extra) = Self::bind_phone_bar_sheet_chrome(ctx, sheet, opener);
        let back_state = ctx.action_state(PHONE_BAR_MENU_BACK_KEY, true);
        let (back_r, list_r) = SettingsBarPopover::paint_back_header(&mut ctx.paint, ctx.theme, opener, SettingsBarHeader::drawer(&ctx.theme.metrics), pad, title, back_state);
        ctx.panel_clip = opener;
        super::bind_panel_button(ctx, back_r, PHONE_BAR_MENU_BACK_KEY, None, &loc.text(layer_ui::MessageId::COMMON_BACK), super::PanelButtonOptions {
            author_id: Some("settings-bar-phone-menu-back"), ..Default::default()
        });
        let mut specs = layer_ui_kit::components::menu::menu_sections(sections, ctx.snapshot.settings.platform, loc, |item| item.action.clone());
        for item in specs.iter_mut().flatten() { item.shortcut = None; }
        let style = ctx.theme.popup_menu_style(layer_ui_kit::CapyMenu::Phone, None);
        let inline = ctk::InlineMenu::place(specs, [list_r.x, list_r.y], Some(list_r.width), &style);
        ctx.with_scroll(list_r, inline.size.height + bottom_extra, |ctx, _| {
            let row_key = |row: &ctk::PopupItemLayout<UiAction>| {
                if row.has_submenu {
                    PanelPartKey::Local(hash_key(("settings-bar-phone-submenu", depth, row.index)))
                } else {
                    PanelPartKey::Action(hash_key(("settings-bar-phone-leaf", depth, row.index)))
                }
            };
            let states: Vec<_> = inline.rows.iter().map(|row| {
                if !row.is_interactive() { return Interaction::DISABLED; }
                let key = row_key(row);
                let node = ctx.button_node(&key);
                ctx.interaction_for_part(&key, node)
            }).collect();
            inline.paint(&mut ctx.paint, ctx.theme, layer_ui_kit::CapyMenu::Phone, &style, [0.0, 0.0], |idx| states[idx]);
            for row in inline.rows.iter().filter(|row| !row.heading) {
                let (key, action, has_popup, author) = if row.has_submenu {
                    (hash_key(("settings-bar-phone-submenu", depth, row.index)), None, true, format!("settings-bar-phone-submenu-{}", row.index))
                } else if let Some(action) = &row.action {
                    (hash_key(("settings-bar-phone-leaf", depth, row.index)), Some(action.clone()), false, format!("settings-bar-phone-leaf-{}", row.index))
                } else { continue };
                super::bind_panel_button(ctx, row.rect, key, action, &row.label, super::PanelButtonOptions {
                    enabled: row.enabled, has_popup, author_id: Some(&author), ..Default::default()
                });
            }
        });
    }

    fn paint_settings_bar_popover(&self, ctx: &mut PanelContentContext<'_>, opener: Rect) {
        let slot = ctx.bar_editor_slot;
        let Some(bar) = ctx.snapshot.bar_view(slot) else { return };
        let Some(tool_key) = bar.key.as_deref() else { return };
        let vp = ctx.usable_viewport;
        ctx.panel_clip = vp;
        let phone_sheet = ctx.phone_sheet;
        if let (Some(sheet), Some(page)) = (phone_sheet, self.phone_menu.as_ref().filter(|p| p.context == bar.context))
            && let Some(root) = ctx.snapshot.canvas_bar_menu(page.context, page.menu)
            && let Some((menu_title, sections)) = resolve_phone_bar_menu(root, &page.path)
        {
            self.paint_phone_bar_menu(ctx, opener, sheet, menu_title, sections, page.path.len());
            return;
        }
        let loc = &ctx.snapshot.settings.localization;
        let title = bar.drawer_title(loc);
        let reset_label = loc.text(layer_ui::MessageId::COMMON_RESET);
        let is_selection = tool_key == layer_ui::SELECTION_BAR_KEY;
        let add_div_label = loc.text(layer_ui::MessageId::TOOLBAR_ADD_DIVIDER);
        let rows = applicable_bar_entries(bar);
        let edit_brush = (slot == CanvasBarSlot::Settings).then(|| settings_bar_edit_brush(ctx.snapshot, tool_key)).flatten();
        let edit = edit_brush.map(|cmd| SettingsBarEditAction { icon: cmd.icon, label: &cmd.label, changed: cmd.changed });
        let overflow_at = bar_overflow_line(ctx.snapshot, slot, ctx.settings_bar_fit);
        let mut options = SettingsBarPopoverOptions {
            touch_targets: ctx.snapshot.settings.platform.touch_primary(),
            edit,
            secondary_action: is_selection.then_some(add_div_label.as_ref()),
            overflow_at,
            ..Default::default()
        };
        let popup_prev = phone_sheet
            .is_none()
            .then_some(ctx.bar_editor_generation)
            .flatten()
            .map(|g| ctx.paint.begin_popup(bar_editor_entry(g, slot, bar.mode)));
        let popup = if let Some(sheet) = phone_sheet {
            let (pad, bottom_extra) = Self::bind_phone_bar_sheet_chrome(ctx, sheet, opener);
            options.bottom_extra = bottom_extra;
            let popup = SettingsBarPopover::paint_in(
                &mut ctx.paint, ctx.theme, opener, SettingsBarHeader::drawer(&ctx.theme.metrics), [pad, pad, 0.0], &title, &reset_label, rows.len(), options,
            );
            ctx.panel_clip = opener;
            popup
        } else {
            let area = vp.to_array();
            options.keep_clear = bar.mode.is_keep_clear().then(|| ctx.settings_bar_area.unwrap_or(vp));
            options.pinned_x = ctx.bar_editor_x.and_then(std::cell::Cell::get)
                .filter(|&(_, saved)| saved == area)
                .map(|(x, _)| x);
            let popup = SettingsBarPopover::paint(
                &mut ctx.paint, ctx.theme, opener, vp, &title, &reset_label, rows.len(), options,
            );
            if options.pinned_x.is_none()
                && let Some(cell) = ctx.bar_editor_x
            {
                cell.set(Some((popup.outline.rect.x, area)));
            }
            ctx.panel_clip = popup.outline.bounds();
            ctx.output.settings_bar_popover = Some(popup.outline.bounds());
            if ctx.bar_editor_generation.is_some() {
                ctx.bind_popover_surface(popup.outline, BAR_EDITOR_SURFACE_KEY);
            }
            popup
        };
        if let Some(sec_r) = popup.secondary {
            let can_add = ctx.snapshot.bar_presentation(slot)
                .filter(|p| p.context == bar.context)
                .and_then(|p| p.layout?.add_divider_before)
                .is_some();
            let add_state = ctx.action_state(SETTINGS_BAR_ADD_DIVIDER_KEY, can_add);
            SettingsBarPopover::paint_reset(&mut ctx.paint, ctx.theme, sec_r, &add_div_label, add_state);
            super::bind_panel_button(
                ctx, popup.target(sec_r), SETTINGS_BAR_ADD_DIVIDER_KEY, None, &add_div_label,
                super::PanelButtonOptions { enabled: can_add, author_id: Some("settings-bar-add-divider"), ..Default::default() },
            );
        }
        let reset_key = hash_key(("settings-bar-reset", tool_key));
        let can_reset = bar.resettable;
        let reset_state = ctx.action_state(reset_key, can_reset);
        SettingsBarPopover::paint_reset(&mut ctx.paint, ctx.theme, popup.reset, &reset_label, reset_state);
        super::bind_panel_button(
            ctx, popup.target(popup.reset), reset_key,
            UiAction::Customize { action: CustomizationAction::ResetBarSettings { key: tool_key.to_owned() } },
            &reset_label,
            super::PanelButtonOptions { enabled: can_reset, author_id: Some("settings-bar-reset"), ..Default::default() },
        );
        if let (Some(edit_r), Some(edit), Some(cmd)) = (popup.edit, edit, edit_brush) {
            let edit_key = hash_key(("settings-bar-edit-brush", tool_key));
            let edit_state = ctx.action_state(edit_key, cmd.enabled);
            popup.paint_edit(&mut ctx.paint, ctx.theme, edit_r, edit, edit_state);
            super::bind_panel_button(
                ctx, popup.target(edit_r), edit_key,
                UiAction::Invoke { command: layer_ui::CommandId::EditBrush },
                &cmd.label,
                super::PanelButtonOptions { enabled: cmd.enabled, author_id: Some("settings-bar-edit-brush"), ..Default::default() },
            );
        }
        let drag_id = self.bar_drag.as_ref().map(|(id, _)| *id);
        let total = rows.len();
        let full_label = loc.text(layer_ui::MessageId::TOOLBAR_BAR_FULL);
        let divider_label = loc.text(layer_ui::MessageId::WORKSPACE_TOOL_DIVIDER);
        let remove_div_label = loc.text(layer_ui::MessageId::TOOLBAR_REMOVE_DIVIDER);
        let show_shortcuts = is_selection && phone_sheet.is_none() && !ctx.snapshot.settings.platform.touch_primary();
        ctx.with_scroll(popup.list, popup.body_height, |ctx, _| {
            popup.paint_overflow_line(&mut ctx.paint, ctx.theme, &full_label);
            for (vis_idx, &(full_idx, entry)) in rows.iter().enumerate() {
                let row_id = hash_key(entry.id.as_str());
                if entry.is_divider() {
                    let row = popup.row(ctx.theme, vis_idx, false, false);
                    let remove_key = hash_key(("settings-bar-eye", entry.id.as_str()));
                    let remove_state = ctx.action_state(remove_key, true);
                    let fresh = self.fresh_divider.as_ref().filter(|(id, _)| id == &entry.id).map(|(_, started)| {
                        let t0 = started.get().unwrap_or_else(|| { let now = ctx.paint.now_ns(); started.set(Some(now)); now });
                        (hash_key(("settings-bar-fresh-divider", entry.id.as_str(), t0)), t0)
                    });
                    SettingsBarPopover::paint_divider_row(&mut ctx.paint, ctx.theme, &row, drag_id == Some(row_id), remove_state, fresh);
                    let remove_author = format!("settings-bar-remove-{}", entry.id);
                    super::bind_panel_button(
                        ctx, row.eye, remove_key, None, &remove_div_label,
                        super::PanelButtonOptions { icon_only: true, author_id: Some(&remove_author), ..Default::default() },
                    );
                    self.bind_bar_reorder_grip(ctx, &popup, row.grip, (vis_idx, total), (&entry.id, &divider_label));
                    continue;
                }
                let Some(item) = entry.item.as_ref() else { continue };
                let face = item.setting.as_ref().map(|s| s.face);
                let single = single_bar_action(face, &item.option);
                let icon = item.icon.or_else(|| single.and_then(|(c, _, _)| c.icon()));
                let label = bar_item_name(item);
                let row = popup.row(ctx.theme, vis_idx, icon.is_some(), entry.reset.is_some());
                let eye_key = hash_key(("settings-bar-eye", entry.id.as_str()));
                let eye_state = ctx.action_state(eye_key, true);
                let author = format!("settings-bar-popover-{}", entry.id);
                let command_row: Option<(u64, UiAction, &str, bool)> = if (item.menu.is_some() && item.dropdown_in(true).is_some())
                    || (matches!(&item.option, ToolOption::Button { .. }) && face == Some(CanvasBarFace::ChoiceWord))
                {
                    None
                } else if let Some((choice, reason, false)) = single {
                    Some((
                        hash_key(("settings-bar-popover-action", entry.id.as_str())),
                        choice_action(choice),
                        reason.unwrap_or(choice.label()),
                        choice.enabled(),
                    ))
                } else if let ToolOption::Property { layer, control, .. } = &item.option
                    && let PropertyKind::Action { action } = &control.kind
                {
                    Some((
                        hash_key(("settings-bar-popover-prop-action", *layer, control.key.as_str())),
                        (**action).clone(),
                        control.label.as_str(),
                        !control.disabled,
                    ))
                } else {
                    None
                };
                let eye_author = format!("settings-bar-eye-{}", entry.id);
                super::bind_panel_button(
                    ctx, row.eye, eye_key, None, label,
                    super::PanelButtonOptions { role: accesskit::Role::Switch, toggled: Some(entry.visible), icon_only: true, author_id: Some(&eye_author), ..Default::default() },
                );
                if is_selection && item.menu.is_some() && let Some(d) = item.dropdown_in(true) {
                    let (action_state, enabled) = if phone_sheet.is_some() {
                        let enabled = d.enabled && ctx.snapshot.canvas_bar_menu(bar.context, d.menu).is_some();
                        let key = hash_key(("settings-bar-phone-menu-open", entry.id.as_str()));
                        super::bind_panel_button(ctx, row.action, key, None, label, super::PanelButtonOptions {
                            enabled, has_popup: true, author_id: Some(&author), ..Default::default()
                        });
                        (ctx.action_state(key, enabled), enabled)
                    } else {
                        let key = hash_key(("settings-bar-popover-menu", entry.id.as_str()));
                        let (state, enabled) = Self::bind_published_bar_menu(ctx, row.action, key, bar.context, &d, &author, false);
                        (state.with(Interaction::SELECTED, ctx.open_canvas_menu == Some(d.menu)), enabled)
                    };
                    SettingsBarPopover::paint_command_row(&mut ctx.paint, ctx.theme, &row, SettingsBarCommandRow {
                        icon, label, shortcut: None, has_submenu: true, visible: entry.visible,
                        dragged: drag_id == Some(row_id), enabled, eye_state, action_state,
                    });
                } else if let Some((key, action, tip, enabled)) = command_row {
                    let shortcut = show_shortcuts
                        .then(|| ctx.snapshot.settings.settings.action_keys(&action, ctx.snapshot.settings.platform).into_iter().next())
                        .flatten()
                        .map(|chord| chord.localized_label(ctx.snapshot.settings.platform, loc));
                    let action_state = ctx.action_state(key, enabled);
                    SettingsBarPopover::paint_command_row(&mut ctx.paint, ctx.theme, &row, SettingsBarCommandRow {
                        icon, label, shortcut: shortcut.as_deref(), has_submenu: false, visible: entry.visible,
                        dragged: drag_id == Some(row_id), enabled, eye_state, action_state,
                    });
                    super::bind_panel_button(
                        ctx, row.action, key, action, tip,
                        super::PanelButtonOptions { enabled, author_id: Some(&author), ..Default::default() },
                    );
                } else {
                    SettingsBarPopover::paint_row_decoration(&mut ctx.paint, ctx.theme, &row, SettingsBarRowDecoration {
                        icon, label, visible: entry.visible, dragged: drag_id == Some(row_id), enabled: item.is_enabled(), eye_state,
                    });
                    let reset_dot = entry.reset.as_ref().map(|reset| {
                        let after = label_end(ctx, row.label, label);
                        paint_reset_dot(ctx, row.label_span, after, reset, hash_key(("settings-bar-setting-reset", entry.id.as_str())), true)
                    });
                    let row_reset = ctx.snapshot.controls.resolve_bar_reset(slot, &entry.id);
                    if let Some(binding) = row_reset {
                        let (left, right) = (if icon.is_some() { row.icon.x } else { row.label.x }, reset_dot.map_or(row.control.x, |d| d.x));
                        if right > left {
                            ctx.with_bar_reset(Some(binding), |ctx| ctx.push_part_cursor(Rect { x: left, width: right - left, ..row.row }, CursorIcon::Default, PanelPart::BarSettingReset { entry_id: row_id }));
                        }
                    }
                    let paint_check = |ctx: &mut PanelContentContext<'_>, key: u64, on: bool, enabled: bool, action: UiAction, tip: &str| {
                        let box_r = row.square_control();
                        let state = ctx.action_state(key, enabled);
                        SettingsBarPopover::paint_check(&mut ctx.paint, ctx.theme, box_r, on, state);
                        super::bind_panel_button(ctx, box_r, key, action, tip, super::PanelButtonOptions {
                            enabled, role: accesskit::Role::CheckBox, toggled: Some(on), author_id: Some(&author), ..Default::default()
                        });
                    };
                    let paint_dropdown = |ctx: &mut PanelContentContext<'_>, d: &layer_ui::CanvasBarDropdown<'_>| {
                        let key = hash_key(("settings-bar-popover-menu", entry.id.as_str()));
                        let (state, enabled) = Self::bind_published_bar_menu(ctx, row.control, key, bar.context, d, &author, false);
                        let both = item.both_choices(loc);
                        ctx.with_inventory(|p, t, rec| {
                            paint_panel_menu(p, t, layer_ui_kit::CapyMenuButton::ChoiceField, row.control, None, both.as_deref().unwrap_or(d.caption), state.with(Interaction::DISABLED, !enabled), rec);
                        });
                    };
                    if item.menu.is_some() && let Some(d) = item.dropdown_in(true) {
                        paint_dropdown(ctx, &d);
                    } else if let ToolOption::Button { item: choice, .. } = &item.option
                        && face == Some(CanvasBarFace::ChoiceWord)
                    {
                        let key = hash_key(("settings-bar-popover-action", entry.id.as_str()));
                        super::properties::paint_choice_button(ctx, row.control, key, (&choice.label, label), choice.action.clone(), choice.enabled, Some(&author));
                    } else if let Some((choice, reason, true)) = single {
                        let tip = reason.unwrap_or(choice.label());
                        ctx.with_bar_reset(row_reset, |ctx| paint_check(ctx, hash_key(("settings-bar-popover-check", entry.id.as_str())), choice.selected(), choice.enabled(), choice_action(choice), tip));
                    } else {
                        match &item.option {
                            ToolOption::Numeric(s) => { ctx.with_bar_reset(row_reset, |ctx| self.controls.paint_field(ctx, None, full_idx, row.control, ToolField::Number(s, ToolNumberStyle::Inline, None), None)); }
                            ToolOption::Range { label, bounds: [lo, hi], .. } => { ctx.with_bar_reset(row_reset, |ctx| self.controls.paint_field(ctx, None, full_idx, row.control, ToolField::Range(label, [lo, hi], false), None)); }
                            ToolOption::Gradient(c) => self.gradient.paint_strip(ctx, GradientBarGeometry::inset(row.control), c, !c.disabled),
                            ToolOption::Property { layer, epoch, trial_serial, control, .. } if !control.is_choice_menu() => {
                                let prop = super::properties::PropertyBinding { layer: *layer, epoch: *epoch, trial_serial: *trial_serial, control, enabled: !control.disabled };
                                match &control.kind {
                                    PropertyKind::Number { numeric } => { ctx.with_bar_reset(row_reset, |ctx| self.controls.paint_number(ctx, row.control, prop.number(numeric, &control.label, ToolNumberStyle::Inline, false))); }
                                    PropertyKind::Toggle => {
                                        let (on, action) = prop.toggle();
                                        ctx.with_bar_reset(row_reset, |ctx| paint_check(ctx, hash_key(("settings-bar-popover-prop-toggle", *layer, control.key.as_str())), on, prop.enabled, action, &control.label));
                                    }
                                    PropertyKind::Choice { .. } => {
                                        prop.paint_button(ctx, row.control, hash_key(("settings-bar-popover-paper", *layer, control.key.as_str())), None, Some(&author));
                                    }
                                    PropertyKind::Color { .. } => {
                                        prop.paint_color(ctx, row.square_control(), hash_key(("settings-bar-popover-prop-color", *layer, control.key.as_str())), Some(&author));
                                    }
                                    PropertyKind::Curve => {
                                        let key = hash_key(("settings-bar-popover-curve-reset", *layer, control.key.as_str()));
                                        let reset_tip = control.curve.as_ref().map_or(control.label.as_str(), |c| c.reset_label.as_str());
                                        super::paint_panel_icon_button(
                                            ctx, row.square_control(), key,
                                            UiAction::Effect { action: EffectAction::Reset { layer: *layer, key: control.key.clone() } },
                                            reset_tip,
                                            super::PanelButtonOptions { enabled: prop.enabled, author_id: Some(&author), ..Default::default() },
                                            super::PanelIcon::Standard("layer-reset-symbolic"),
                                        );
                                    }
                                    PropertyKind::Action { .. } | PropertyKind::Gradient => {}
                                }
                            }
                            ToolOption::Levels(model) => {
                                ctx.text(row.control, &model.summary(), TextRole::CaptionSecondary, TextAlign::End);
                            }
                            ToolOption::Choice { .. } | ToolOption::Checklist { .. } | ToolOption::Property { .. } => {
                                if let Some(d) = item.dropdown_in(true) { paint_dropdown(ctx, &d); }
                            }
                            ToolOption::Action { .. } | ToolOption::Button { .. } => unreachable!(),
                        }
                    }
                }
                self.bind_bar_reorder_grip(ctx, &popup, row.grip, (vis_idx, total), (&entry.id, label));
            }
        });
        if let Some(prev) = popup_prev {
            ctx.paint.end_popup(prev);
        }
        if let Some((source_id, drag)) = &self.bar_drag
            && let Some((vis_idx, &(_, entry))) = rows.iter().enumerate().find(|(_, (_, e))| hash_key(e.id.as_str()) == *source_id)
        {
            let state = drag.state();
            let ghost_label = entry.item.as_ref().map_or(divider_label.as_ref(), bar_item_name);
            popup.paint_drag_feedback(&mut ctx.paint, ctx.theme, vis_idx, state.to, state.offset, self.scroll.offset_y(), ghost_label);
        }
        if let Some(sheet) = phone_sheet
            && let Some((bar, footer)) = sheet.filter_footer
        {
            let panel_mount = ctx.panel_mount;
            let a11y_parent = ctx.a11y_parent;
            let owner = crate::hit::ComponentKey::Panel(ctx.slot, ctx.panel);
            let parts = &mut *ctx.parts;
            layer_ui_kit::components::phone_sheet::mount_edge_sheet_filter_footer_controls(
                &mut ctx.paint, owner, ctx.theme, footer, bar, sheet.open_menu,
                ctk::paint::ButtonParent::Node(a11y_parent), "phone-sheet-try",
                |context, target, enabled| {
                    let footer_target = target.footer_target();
                    let part = PanelPart::PhoneSheetFilterAction { context, target: footer_target, enabled };
                    let hit = parts.register_keyed(panel_mount, part.key(), part);
                    let node = ctk::a11y::keyed_node(a11y_parent.0 + 50, footer_target);
                    Some((hit, node))
                },
            );
        }
    }

    fn paint_bar_entry(
        &self,
        ctx: &mut PanelContentContext<'_>,
        context: layer_ui::CanvasBarContext,
        slot: BarEntrySlot,
        item: &CanvasBarItem,
    ) {
        let (bar_rect, slot_rect, compact, row_idx) = (slot.bar, slot.rect, slot.compact, slot.row_idx);
        let Some(entry_id) = item.setting_id() else { return };
        let face = item.setting.as_ref().map(|s| s.face);
        let tile = |icon_only| canvas_bar_button_rect(slot_rect, ctx.theme, icon_only);
        if let Some((choice, reason, checkable)) = single_bar_action(face, &item.option) {
            let key = hash_key(("settings-bar-action", entry_id));
            let author = format!("settings-bar-{entry_id}");
            let text_toggle = !item.icon_only && face == Some(CanvasBarFace::Toggle) && !item.label.is_empty();
            let icon = (!text_toggle).then(|| item.icon.or_else(|| choice.icon())).flatten();
            let tile_toggle = text_toggle && (slot_rect.width - slot_rect.height).abs() < 0.5;
            let draw = CanvasBarButtonDraw {
                selected: checkable && choice.selected(),
                enabled: choice.enabled(),
                accent: item.accent,
                ..CanvasBarButtonDraw::bar(
                    if item.label.is_empty() { choice.label() } else { item.label.as_ref() },
                    icon, (item.icon_only && icon.is_some()) || tile_toggle || item.menu.is_some(), hash_key((ctx.panel_mount, key)),
                )
            };
            let tip = reason.unwrap_or(choice.label());
            if item.menu.is_some() && let Some(dropdown) = item.dropdown_in(true) {
                let arrow_author = format!("settings-bar-{entry_id}-menu");
                paint_split_button(ctx, (slot_rect, key), (choice_action(choice), checkable), (tip, Some(&author)),
                    SplitButtonLook::Bar(draw), SplitMenuSpec::Published { context, dropdown, author: &arrow_author });
            } else if face == Some(CanvasBarFace::ChoiceWord) {
                paint_bar_button(ctx, tile(draw.icon_only), key, draw, choice_action(choice), tip, super::PanelButtonOptions {
                    has_popup: true, author_id: Some(&author), ..Default::default()
                });
            } else {
                paint_bar_slot_button(ctx, slot_rect, key, draw, checkable, choice_action(choice), tip, Some(&author));
            }
            return;
        }
        match (face, &item.option) {
            (Some(CanvasBarFace::Count), ToolOption::Numeric(setting)) => {
                self.controls.paint_bar_count(ctx, slot_rect, setting, "settings-bar");
            }
            (_, ToolOption::Numeric(setting)) => {
                let icon = (face == Some(CanvasBarFace::ScalarGlyph)).then(|| item.icon.unwrap_or_else(|| layer_ui::tool_setting_icon(setting.id)));
                self.controls.paint_field(ctx, None, row_idx, slot_rect, ToolField::Number(setting, ToolNumberStyle::Bar { icon }, None), None);
            }
            (_, ToolOption::Range { label, bounds: [lo, hi], .. }) => {
                self.controls.paint_field(ctx, None, row_idx, canvas_bar_control_rect(slot_rect, ctx.theme), ToolField::Range(label, [lo, hi], false), None);
            }
            (_, ToolOption::Gradient(control)) => {
                self.gradient.paint_strip(ctx, GradientBarGeometry::inset(canvas_bar_control_rect(slot_rect, ctx.theme)), control, !control.disabled);
            }
            (Some(CanvasBarFace::Caption), _) => {
                paint_canvas_bar_caption(&mut ctx.paint, ctx.theme, slot_rect, &item.label);
                ctx.record(ElementKind::TextRun, slot_rect, Some(&item.label));
            }
            (Some(CanvasBarFace::ColorDots), ToolOption::Choice { items: choices, .. }) if !compact && !choices.is_empty() => {
                for (i, choice) in choices.iter().enumerate() {
                    let r = canvas_bar_tile_rect(slot_rect, i);
                    let key = hash_key(("settings-bar-dot", entry_id, i));
                    let author = format!("settings-bar-{entry_id}-{i}");
                    let state = ctx.action_state(key, choice.enabled).with(Interaction::SELECTED, choice.selected);
                    paint_canvas_bar_color_dot(&mut ctx.paint, ctx.theme, r, item.color_dot_role(i), state, false);
                    bind_radio_tile(ctx, r, key, choice, choice.action.clone(), &author, true);
                }
            }
            (Some(CanvasBarFace::ColorDots), ToolOption::Choice { items: choices, .. }) if compact => {
                let Some(d) = item.dropdown_in(true) else { return };
                let active_idx = choices.iter().position(|c| c.selected).unwrap_or(0);
                let key = hash_key(("settings-bar-dot-menu", entry_id));
                let author = format!("settings-bar-{entry_id}");
                let (state, enabled) = Self::bind_published_bar_menu(ctx, slot_rect, key, context, &d, &author, true);
                paint_canvas_bar_color_dot(&mut ctx.paint, ctx.theme, slot_rect, item.color_dot_role(active_idx), state.with(Interaction::DISABLED, !enabled), true);
            }
            (Some(CanvasBarFace::ColorTrack(kind)), ToolOption::Property { layer, epoch, trial_serial, control, .. }) => {
                let PropertyKind::Number { numeric } = &control.kind else { return };
                let prop = super::properties::PropertyBinding { layer: *layer, epoch: *epoch, trial_serial: *trial_serial, control, enabled: !control.disabled };
                let bound = prop.number(numeric, &control.label, ToolNumberStyle::ColorTrack(kind), false);
                let (id, raw) = (bound.id.clone(), bound.value);
                self.controls.paint_number(ctx, slot_rect, bound);
                if prop.enabled && self.sliders.is_dragging() {
                    let (value, _, _, state) = ctx.slider_eval(&id, numeric, raw);
                    if state.is_pressed() {
                        let text = numeric.compact_text(f64::from(value));
                        let track_r = canvas_bar_color_track_rects(slot_rect, ctx.theme, numeric).0;
                        let vp = Rect::from_size(ctx.viewport);
                        ctx.with_overlay(|ctx| {
                            paint_canvas_bar_track_pill(&mut ctx.paint, ctx.theme, bar_rect, track_r, vp, &control.label, &text);
                        });
                    }
                }
            }
            (_, ToolOption::Property { layer, epoch, trial_serial, curve_white, control }) if !control.is_choice_menu() => {
                let prop = super::properties::PropertyBinding { layer: *layer, epoch: *epoch, trial_serial: *trial_serial, control, enabled: !control.disabled };
                match &control.kind {
                    PropertyKind::Number { numeric } => {
                        let icon = if face == Some(CanvasBarFace::ScalarGlyph) { item.icon.or(Some("settings")) } else { None };
                        let label = if item.label.is_empty() { control.label.as_str() } else { item.label.as_ref() };
                        self.controls.paint_number(ctx, slot_rect, prop.number(numeric, label, ToolNumberStyle::Bar { icon }, false));
                    }
                    PropertyKind::Toggle => {
                        let (on, action) = prop.toggle();
                        let key = hash_key(("settings-bar-prop-toggle", *layer, control.key.as_str()));
                        let author = format!("settings-bar-{entry_id}");
                        let icon = item.icon.or(Some("settings"));
                        let draw = CanvasBarButtonDraw { selected: on, enabled: prop.enabled, ..CanvasBarButtonDraw::bar(&control.label, icon, true, hash_key((ctx.panel_mount, key))) };
                        paint_bar_slot_button(ctx, slot_rect, key, draw, true, action, &control.label, Some(&author));
                    }
                    PropertyKind::Color { .. } => {
                        let (color, enabled, action) = prop.color(ctx);
                        let key = hash_key(("settings-bar-prop-color", *layer, control.key.as_str()));
                        let author = format!("settings-bar-{entry_id}");
                        let state = ctx.action_state(key, enabled);
                        paint_canvas_bar_color_swatch(&mut ctx.paint, ctx.theme, slot_rect, color, state);
                        super::bind_panel_button(ctx, slot_rect, key, action, &control.label,
                            super::PanelButtonOptions { enabled, icon_only: true, author_id: Some(&author), ..Default::default() });
                    }
                    PropertyKind::Choice { .. } | PropertyKind::Action { .. } => {
                        if let Some((caption, action, has_menu)) = prop.button() {
                            let tag = if has_menu { "settings-bar-paper" } else { "settings-bar-prop-action" };
                            let key = hash_key((tag, *layer, control.key.as_str()));
                            let author = format!("settings-bar-{entry_id}");
                            let draw = CanvasBarButtonDraw { enabled: prop.enabled, has_menu, ..CanvasBarButtonDraw::bar(caption, None, false, hash_key((ctx.panel_mount, key))) };
                            paint_bar_button(ctx, tile(false), key, draw, action, &control.label,
                                super::PanelButtonOptions { has_popup: has_menu, author_id: Some(&author), ..Default::default() });
                        }
                    }
                    PropertyKind::Curve => {
                        let node = ctx.scoped_node(accesskit::NodeId(hash_key(("settings-bar-curve", *layer, control.key.as_str()))));
                        prop.paint_curve(ctx, slot_rect, *curve_white, node, format!("settings-bar-{entry_id}"));
                    }
                    PropertyKind::Gradient => {}
                }
            }
            (_, ToolOption::Levels(model)) => {
                let active_marker = self.levels_drag.as_ref().filter(|d| d.payload.model.layer == model.layer).map(|d| d.payload.role);
                let series = ctx.snapshot.histograms.tonal_histogram.histogram_plot();
                paint_canvas_bar_levels_plot(&mut ctx.paint, ctx.theme, slot_rect, series, model, active_marker);
                ctx.record(ElementKind::CustomDrawing, slot_rect, Some(&item.label));
                if model.enabled() {
                    let part = PanelPart::LevelsPlot { model: model.clone() };
                    let node = ctx.scoped_node(accesskit::NodeId(hash_key(("settings-bar-levels", model.layer))));
                    if let Some((_, wr)) = ctx.mount_control(slot_rect, part, crate::panel_ctx::MountedFocus::Numeric.control(node, CursorIcon::EwResize), None) {
                        ctx.declare(None, node, || ctk::a11y::focusable_node(accesskit::Role::Slider, format!("settings-bar-{entry_id}"), item.label.as_ref(), wr));
                    }
                }
            }
            (Some(CanvasBarFace::ToneStrip), ToolOption::Choice { items: choices, .. }) if !compact && choices.len() > 1 => {
                paint_bar_tone_strip(ctx, slot_rect, choices, |i| hash_key(("settings-bar-tone", entry_id, i)), |i| format!("settings-bar-{entry_id}-{i}"));
            }
            (Some(CanvasBarFace::ChoiceMode), ToolOption::Choice { items: choices, .. }) if !compact && choices.len() > 1 => {
                paint_bar_choice_mode(ctx, slot_rect, choices, |i| hash_key(("settings-bar-mode", entry_id, i)), |i| format!("settings-bar-{entry_id}-{i}"));
            }
            (Some(CanvasBarFace::Toggle), ToolOption::Choice { label, items: choices, .. }) if choices.len() == 2 => {
                paint_bar_toggle_choice(ctx, slot_rect, hash_key(("settings-bar-toggle", entry_id)), &format!("settings-bar-{entry_id}"), label, item.icon, choices);
            }
            (_, ToolOption::Choice { .. } | ToolOption::Checklist { .. } | ToolOption::Property { .. }) => {
                let Some(d) = item.dropdown_in(true) else { return };
                let icon_only = item.icon_only && d.icon.is_some();
                let key = hash_key(("settings-bar-menu", entry_id));
                let author = format!("settings-bar-{entry_id}");
                let rect = tile(icon_only);
                let (state, enabled) = Self::bind_published_bar_menu(ctx, rect, key, context, &d, &author, icon_only);
                let draw = CanvasBarButtonDraw {
                    selected: state.is_selected(),
                    enabled,
                    has_menu: true,
                    menu_marker: icon_only,
                    ..CanvasBarButtonDraw::bar(d.caption, d.icon, icon_only, hash_key((ctx.panel_mount, key)))
                };
                paint_canvas_bar_button(&mut ctx.paint, ctx.theme, rect, draw, state);
            }
            (_, ToolOption::Action { .. } | ToolOption::Button { .. }) => unreachable!(),
        }
    }

    pub(super) fn popover_opener(&self, mount: ctk::MountId, primary: bool, snap: Option<&layer_ui::UiSnapshot>) -> Option<accesskit::NodeId> {
        let key = match self.dynamics.open_key() {
            Some(id) => PanelPartKey::Local(hash_key(("tool-setting-inputs", SliderId::ToolSetting(id)))),
            None => match self.bar_editor.open_key()? {
                BarPopoverTarget::Drawer { slot: CanvasBarSlot::Settings, .. } => PanelPartKey::Local(SETTINGS_BAR_MORE_KEY),
                BarPopoverTarget::Drawer { slot: CanvasBarSlot::Command, .. } => return crate::overlays::canvas_bar_more_node(snap?.bar_view(CanvasBarSlot::Command)?.context),
                BarPopoverTarget::CommandGroup { context, .. } => return crate::overlays::canvas_bar_more_node(context),
            },
        };
        let node = crate::panel_ctx::panel_button_base_node(Panel::ToolSettings, &key)?;
        Some(crate::panel_ctx::scoped_panel_node((!primary).then_some(mount), node))
    }

    pub(super) fn dismiss_popovers(&mut self, generation: Option<u64>) -> (bool, bool) {
        let dyn_closed = self.dynamics.dismiss(generation) && self.cancel_dynamics_edit();
        let bar_closed = self.bar_editor.dismiss(generation);
        if bar_closed { self.bar_editor_x.set(None); }
        (dyn_closed || bar_closed, bar_closed)
    }

    pub(super) fn cancel_bar_interaction(&mut self) -> Update<AppIntent> {
        let _ = self.controls.cancel();
        let _ = crate::panels::cancel_slider_group(&mut self.sliders, None);
        self.gradient.clear_drag();
        self.curve_drag = None;
        self.levels_drag = None;
        let mut out = self.gradient.event(&mut PanelEvent::KeyEnd(ctk::KeyEnd::Cancel)).unwrap_or_default();
        if self.bar_drag.take().is_some() {
            out.consumed = true;
            out.rebuild = true;
        }
        if out.rebuild || out.consumed || !out.ops.is_empty() {
            self.controls.revision = self.controls.revision.wrapping_add(1);
        }
        out
    }

    fn close_dynamics(&mut self) -> bool { self.dynamics.close() && self.cancel_dynamics_edit() }

    fn cancel_dynamics_edit(&mut self) -> bool {
        let _ = self.controls.cancel();
        true
    }
}

pub(super) fn content_height(snapshot: &layer_ui::UiSnapshot, width: f32, metrics: &layer_ui_kit::CapyMetrics) -> f32 {
    metrics.spacing.panel_inset * 2. + tool_list(snapshot, width, metrics).height()
}

impl PanelModule for ToolSettingsPanel {
    fn extra_revision(&self) -> u64 { self.controls.revision.wrapping_add(self.dynamics.revision()).wrapping_add(self.bar_editor.revision())
        .wrapping_add(self.dynamics_scroll.as_ref().map_or(0, ScrollView::revision)) }
    fn has_extra_interaction(&self) -> bool {
        self.controls.state.has_active_drag() || self.gradient.dragging() || self.bar_drag.is_some()
            || self.curve_drag.is_some() || self.levels_drag.is_some()
    }
    fn held_key(&self, node: accesskit::NodeId) -> Option<&ctk::HeldKey> { self.gradient.held_key(node) }
    fn active_editor(&self, node: accesskit::NodeId) -> Option<&ctk::TextField> { self.controls.active_editor(node) }
    fn is_editing_part(&self, part: &PanelPart, node: accesskit::NodeId) -> bool {
        matches!(part, PanelPart::NumericReadout { id, .. } if self.controls.is_editing_part(id, node))
    }
    fn ime_state(&mut self) -> Option<ImeCursorState> { self.controls.state.ime_state() }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        match ctx.slot {
            crate::hit::PanelSlot::SettingsBar => { self.paint_settings_bar(ctx, body); return; }
            crate::hit::PanelSlot::SettingsBarPopover => {
                if let Some((_, group)) = ctx.bar_editor_group {
                    self.paint_command_bar_group_popover(ctx, body, group);
                } else {
                    self.paint_settings_bar_popover(ctx, body);
                }
                return;
            }
            _ => {}
        }
        let m = ctx.theme.metrics;
        let Some(viewport) = ToolSettingsList::viewport(body, &m) else { return };
        let list = tool_list(ctx.snapshot, viewport.width, &m);
        let (rows, scroll_viewport, footer) = match list.split_pinned_footer(ctx.fixed_body(viewport)) {
            split @ (_, _, Some(_)) => split,
            _ => list.split_pinned_footer(viewport),
        };

        let opener = ctx.with_scroll(scroll_viewport, rows.height(), |ctx, scope| {
            let mut opener = None;
            rows.fields(scroll_viewport, scope.offset_y, |idx, r, field| {
                if let Some((id, anchor)) = self.controls.paint_field(ctx, None, idx, r, field, Some(&self.gradient))
                    && Some(id) == self.dynamics.open_key() {
                    let anchor = anchor.translate(0., -scope.offset_y);
                    if !anchor.intersect(scroll_viewport).is_empty() { opener = Some((id, anchor)); }
                }
            });
            opener
        });
        if let Some((footer_idx, footer_row, footer_rect)) = footer {
            layer_ui_kit::components::controls::place_tool_row(footer_row, footer_rect, &m, |bounds, field| {
                self.controls.paint_field(ctx, None, footer_idx, bounds, field, Some(&self.gradient));
            });
        }
        if let Some((id, anchor)) = opener
            && let Some(setting) = ctx.snapshot.brush.tool_panel_settings().find(|s| s.id == id)
            && let Some(scroll) = &self.dynamics_scroll
            && let Some(entry) = self.dynamics_surface_entry(ctx.panel_mount, ctx.snapshot, None)
        {
            let loc = &ctx.snapshot.settings.localization;
            let vp = Rect::from_size(ctx.viewport);
            ctx.with_overlay(|ctx| ctx.with_popup(entry, |ctx| {
                let title = loc.text(layer_ui::MessageId::BRUSH_SETTINGS_PEN_DYNAMICS);
                let popup = layer_ui_kit::components::number_row::PenDynamicsPopover::paint(&mut ctx.paint, ctx.theme, anchor, vp, (&title, &setting.label), setting, None);
                ctx.bind_popover_surface(popup.outline, DYNAMICS_SURFACE);
                ctx.panel_clip = popup.outline.bounds();
                ctx.with_scroll_view(scroll, popup.rows, popup.rows_height, None, |ctx, _| {
                    popup.paint_labels(&mut ctx.paint, ctx.theme, setting);
                    for (i, dynamic) in setting.details.dynamics.iter().enumerate() {
                        let amount = &dynamic.setting;
                        self.controls.paint_number(ctx, popup.row(&m, i), BoundNumber { id: SliderId::ToolSetting(amount.id), label: &amount.label, tooltip: &amount.details.description,
                            numeric: &amount.numeric, value: amount.value, style: ToolNumberStyle::Inline, dynamics: None, reset: None, enabled: true });
                    }
                });
            }));
        }
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        if let PanelEvent::Reconcile { snapshot, .. } = &event {
            if self.slot.is_settings_bar() {
                let live_bar = |slot: CanvasBarSlot| snapshot.bar_view(slot)
                    .filter(|b| b.mode.is_keep_clear() || !snapshot.bar_presentation(slot).is_some_and(|p| p.suppressed));
                let settings_bar = live_bar(CanvasBarSlot::Settings);
                let command_bar = live_bar(CanvasBarSlot::Command);
                let next = match self.bar_editor.open_key() {
                    Some(target) if target.slot() == CanvasBarSlot::Command => command_bar.map(|b| b.context),
                    None if self.slot == crate::hit::PanelSlot::SettingsBarPopover
                        && snapshot.active_phone_sheet == Some(layer_ui::PhoneSheetKind::Bar { slot: CanvasBarSlot::Command }) => command_bar.map(|b| b.context),
                    _ => settings_bar.map(|b| b.context).or_else(|| command_bar.map(|b| b.context)),
                };
                if self.bar_context != next {
                    if self.bar_context.is_some() {
                        let _ = self.cancel_bar_interaction();
                    }
                    self.bar_context = next;
                }
                if self.slot == crate::hit::PanelSlot::SettingsBar
                    && let Some(target) = self.bar_editor.open_key()
                    && (crate::overlays::modal_open(snapshot) || !bar_editor_target_live(target, snapshot))
                {
                    let _ = self.close_bar_editor();
                }
                if self.phone_menu.as_ref().is_some_and(|page| {
                    snapshot.active_phone_sheet != Some(layer_ui::PhoneSheetKind::Bar { slot: CanvasBarSlot::Command })
                        || snapshot.bar_view(CanvasBarSlot::Command).is_none_or(|b| b.context != page.context)
                        || snapshot.canvas_bar_menu(page.context, page.menu).and_then(|root| resolve_phone_bar_menu(root, &page.path)).is_none()
                }) {
                    self.phone_menu = None;
                    self.controls.revision = self.controls.revision.wrapping_add(1);
                }
                if self.fresh_divider.as_ref().is_some_and(|(id, started)| {
                    snapshot.bar_view(CanvasBarSlot::Command).is_none_or(|b| {
                        b.context.kind != layer_ui::CanvasBarKind::Selection
                            || (started.get().is_some() && !b.entries.iter().any(|e| e.id == *id))
                    })
                }) {
                    self.fresh_divider = None;
                }
            }
            if self.dynamics.open_key().is_some_and(|id|
                !snapshot.brush.tool_panel_settings().any(|s| s.id == id && !s.details.dynamics.is_empty())) {
                self.close_dynamics();
            }
        }
        if let PanelEvent::Pointer { event: ev, part, hit_rect, ctx } = &event {
            if let Some((source_id, drag)) = self.bar_drag.as_mut().filter(|(_, drag)| drag.is_owned_by(ev)) {
                let source_id = *source_id;
                let (mut update, step) = drag.track(ev, &mut self.scroll);
                match step {
                    Some(OrderedListStep::Moved) => {
                        self.controls.revision = self.controls.revision.wrapping_add(1);
                    }
                    Some(OrderedListStep::Dropped { from, to }) => {
                        self.bar_drag = None;
                        self.controls.revision = self.controls.revision.wrapping_add(1);
                        if let Some(bar) = ctx.bar_slot.and_then(|slot| ctx.snapshot?.bar_view(slot)) {
                            let rows = applicable_bar_entries(bar);
                            if rows.get(from).is_some_and(|(_, e)| hash_key(e.id.as_str()) == source_id)
                                && let Some(action) = bar.move_entry(from, ctk::reorder_index(from, to, rows.len()))
                            {
                                update.push_intent(AppIntent::from(action));
                            }
                        }
                    }
                    Some(OrderedListStep::Cancelled) => {
                        self.bar_drag = None;
                        self.controls.revision = self.controls.revision.wrapping_add(1);
                    }
                    None => {}
                }
                return update;
            }
            if let Some(PanelPart::BarReorderGrip { id, index, list_top, pitch, count, gap, node }) = part {
                if !ev.yields_to(self.bar_drag.as_ref().map(|(_, drag)| drag.press_id())) && ctk::Pickup::Immediate.lifts(ev) {
                    let geometry = OrderedListGeometry {
                        origin_y: *list_top,
                        first: 0,
                        pitch: *pitch,
                        count: *count,
                        midpoint_after: true,
                        gap: *gap,
                    };
                    let drag = OrderedListDrag::pickup(*index, ev, *hit_rect, geometry);
                    self.bar_drag = Some((*id, drag));
                    self.controls.revision = self.controls.revision.wrapping_add(1);
                    return Update::consumed().with_capture().with_focus(*node).with_rebuild();
                }
                if matches!(ev.gesture, Some(ctk::GestureIntent::Tap(_))) {
                    return Update::consumed().with_focus(*node);
                }
            }
        }
        if let PanelEvent::Activate {
            part: PanelPart::Action {
                action: UiAction::Invoke { command: layer_ui::CommandId::EditBrush },
                ..
            },
            ..
        } = &event {
            let _ = self.close_bar_editor();
        }
        if let PanelEvent::Activate { part: PanelPart::LocalButton { key }, ctx, .. } = &event {
            if *key == SETTINGS_BAR_MORE_KEY {
                return Update::intent(AppIntent::ToggleBarDrawer { slot: CanvasBarSlot::Settings });
            }
            if *key == PHONE_BAR_MENU_BACK_KEY {
                return if self.step_back_phone_menu() { Update::consumed().with_rebuild() } else { Update::consumed() };
            }
            if *key == SETTINGS_BAR_ADD_DIVIDER_KEY
                && let Some(slot) = ctx.bar_slot
                && let Some(snap) = ctx.snapshot
                && let Some(bar) = snap.bar_view(slot)
                && let Some(before) = snap.bar_presentation(slot).filter(|p| p.context == bar.context).and_then(|p| p.layout?.add_divider_before)
                && let Some((id, action)) = bar.add_divider(before)
            {
                self.fresh_divider = Some((id, std::cell::Cell::new(None)));
                self.controls.revision = self.controls.revision.wrapping_add(1);
                let mut upd = Update::intent(AppIntent::from(action));
                if let Some(target_id) = bar.items.get(before).and_then(CanvasBarItem::setting_id)
                    && let Some(vis_idx) = applicable_bar_entries(bar).iter().position(|(_, e)| e.id == target_id)
                    && let Some(binding) = ctx.scroll_bindings.get(&self.scroll.key()).copied()
                    && let Some(pitch) = ctx.parts.panel_hit(ctx.panel_mount, &PanelPartKey::BarReorderGrip(hash_key(target_id)))
                        .and_then(|hit| ctx.parts.panel_for_mount(ctx.panel_mount, hit))
                        .and_then(|p| match p { PanelPart::BarReorderGrip { pitch, .. } => Some(pitch), _ => None })
                {
                    upd.merge(self.scroll.reveal(vis_idx as f32 * pitch, pitch, binding));
                }
                return upd;
            }
            if let Some(page) = self.phone_menu.as_mut()
                && let Some(snap) = ctx.snapshot
                && let Some(root) = snap.canvas_bar_menu(page.context, page.menu)
                && let Some((_, sections)) = resolve_phone_bar_menu(root, &page.path)
            {
                let depth = page.path.len();
                if let Some(item) = sections.iter().flatten().enumerate()
                    .find_map(|(idx, item)| (item.enabled && !item.sections.is_empty() && hash_key(("settings-bar-phone-submenu", depth, idx)) == *key).then_some(item))
                {
                    page.path.push((item.label.clone(), self.scroll.presented_offset_y()));
                    let _ = self.scroll.sync_offset(0.0, None);
                    self.controls.revision = self.controls.revision.wrapping_add(1);
                    return Update::consumed().with_rebuild();
                }
            }
            if let Some(slot) = ctx.bar_slot
                && let Some(snap) = ctx.snapshot
                && let Some(bar) = snap.bar_view(slot)
            {
                let rows = applicable_bar_entries(bar);
                if let Some((vis_idx, &(full_idx, entry))) = rows.iter().enumerate()
                    .find(|(_, (_, e))| hash_key(("settings-bar-eye", e.id.as_str())) == *key)
                {
                    if entry.is_divider() {
                        let Some(action) = bar.remove_divider(&entry.id) else { return Update::consumed() };
                        let mut upd = Update::intent(AppIntent::from(action));
                        let next = rows.get(vis_idx + 1).or_else(|| vis_idx.checked_sub(1).and_then(|i| rows.get(i)));
                        if let Some((_, next_entry)) = next
                            && let Some(node) = crate::panel_ctx::panel_button_base_node(Panel::ToolSettings, &PanelPartKey::Local(hash_key(("settings-bar-eye", next_entry.id.as_str()))))
                        {
                            upd = upd.with_focus(crate::panel_ctx::scoped_panel_node(self.controls.secondary, node));
                        }
                        return upd;
                    }
                    return set_bar_entries(bar, |entries| entries[full_idx].visible = !entries[full_idx].visible)
                        .map_or_else(Update::consumed, |a| Update::intent(AppIntent::from(a)));
                }
                if let Some((_, entry)) = rows.iter()
                    .find(|(_, e)| hash_key(("settings-bar-phone-menu-open", e.id.as_str())) == *key)
                    && let Some(d) = entry.item.as_ref().and_then(|item| item.dropdown_in(true))
                    && d.enabled
                    && snap.canvas_bar_menu(bar.context, d.menu).is_some()
                {
                    self.phone_menu = Some(PhoneBarMenuPage {
                        context: bar.context,
                        menu: d.menu,
                        path: Vec::new(),
                        root_scroll: self.scroll.presented_offset_y(),
                    });
                    let _ = self.scroll.sync_offset(0.0, None);
                    self.controls.revision = self.controls.revision.wrapping_add(1);
                    return Update::consumed().with_rebuild();
                }
            }
            if let Some(setting) = ctx.snapshot.and_then(|s| s.brush.tool_panel_settings().find(|setting|
                !setting.details.dynamics.is_empty() && hash_key(("tool-setting-inputs", SliderId::ToolSetting(setting.id))) == *key)) {
                let same = self.dynamics.open_key() == Some(setting.id);
                self.close_dynamics();
                if !same {
                    self.dynamics.open(setting.id);
                    self.dynamics_scroll = Some(ScrollView::new(ScrollAreaKey(hash_key(("pen-dynamics", self.scroll.key())))));
                }
                return Update::consumed().with_rebuild();
            }
        }
        if let PanelEvent::Key { key, phase: ctk::KeyPhase::Down(_), focused: Some(node), hit: Some(hit), ctx, .. } = &event
            && !key.modifiers.primary()
            && matches!(key.keysym, ctk::text_edit::KEYSYM_UP | ctk::text_edit::KEYSYM_DOWN)
            && let Some(PanelPart::BarReorderGrip { id, .. }) = ctx.parts.panel_for_mount(ctx.panel_mount, *hit)
            && let Some(bar) = ctx.bar_slot.and_then(|slot| ctx.snapshot?.bar_view(slot))
        {
            let delta = if key.keysym == ctk::text_edit::KEYSYM_UP { -1 } else { 1 };
            return match step_bar_entry(bar, id, delta) {
                Some(action) => Update::intent(AppIntent::from(action)).with_focus(*node),
                None => Update::consumed(),
            };
        }
        let scroll = self.dynamics_scroll.as_mut().filter(|_| self.dynamics.open_key().is_some()).unwrap_or(&mut self.scroll);
        self.controls.dispatch(&mut self.sliders, Some(scroll), event, |_, e| match e {
            PanelEvent::Pointer { event: ev, part, hit_rect, ctx } if self.levels_drag.is_some() || matches!(part, Some(PanelPart::LevelsPlot { .. })) => {
                let step = ctk::DirectDrag::track_slot(
                    &mut self.levels_drag,
                    || {
                        let Some(PanelPart::LevelsPlot { model }) = part else { return None };
                        let role = model.pick_marker(levels_t_for_x(*hit_rect, ev.pos[0]))?;
                        let reset = ctx.parts.bar_reset_for_key(ctx.panel_mount, &PanelPartKey::LevelsPlot(model.layer));
                        Some((LevelsDrag { press: ev.press_or_alloc(), model: (**model).clone(), role, rect: *hit_rect, reset }, ev.pos))
                    },
                    ev,
                    || 0,
                )?;
                match step {
                    ctk::DirectStep::Down => self.levels_drag.as_ref().map(|d| {
                        let value = d.payload.value_at(ev.pos[0]);
                        let action = d.payload.model.gesture_action(d.payload.role, ContactPhase::Down, value);
                        let surface = ctx.control_surface.unwrap_or(layer_ui::ControlSurface::LayerProperties);
                        let cid = ctx.edits.begin(crate::panels::STREAM_LEVELS, d.payload.press);
                        let intent = AppIntent::from(crate::panels::wrap_contact_action_in_group(
                            surface, ctx.snapshot.map(|s| &s.controls), d.payload.reset.map(|r| r.entry_id), None,
                            ctx.snapshot.map_or(0, |s| s.phone_turn_generation), ContactPhase::Down, cid, action,
                        ));
                        Update::intent(intent).with_capture()
                    }),
                    ctk::DirectStep::Move => self.levels_drag.as_ref().map(|d| {
                        d.payload.intent(ctx.edits, ContactPhase::Move, d.payload.value_at(ev.pos[0])).map_or_else(Update::consumed, Update::intent)
                    }),
                    ctk::DirectStep::Up(_) => self.levels_drag.take().map(|d| {
                        let Some(cid) = ctx.edits.get(d.payload.press) else { return Update::consumed().with_release(); };
                        let value = d.payload.value_at(ev.pos[0]);
                        if ev.is_double_click()
                            && let Some(reset) = d.payload.reset
                            && ctx.ref_is_live(reset.control)
                        {
                            let fallback = Some(layer_ui::ControlInput::Up {
                                id: cid,
                                action: Box::new(d.payload.model.gesture_action(d.payload.role, ContactPhase::Up, value)),
                            });
                            return Update::intent(AppIntent::from(
                                layer_ui::ControlInput::double_tap_reset(reset.control, fallback),
                            )).with_release().with_rebuild();
                        }
                        d.payload.intent(ctx.edits, ContactPhase::Up, value).map_or_else(Update::consumed, Update::intent).with_release()
                    }),
                    ctk::DirectStep::Cancel => self.levels_drag.take().map(|d| {
                        d.payload.intent(ctx.edits, ContactPhase::Cancel, d.payload.initial()).map_or_else(Update::consumed, Update::intent).with_release()
                    }),
                }
            }
            PanelEvent::Pointer { event: ev, part: Some(PanelPart::Local { key: SETTINGS_BAR_SURFACE_KEY }), .. }
                if ev.gesture == Some(ctk::GestureIntent::Drag(ctk::GestureAxis::Vertical)) =>
                    Some(Update::consumed().with_capture().with_rebuild()),
            PanelEvent::Pointer { part: Some(PanelPart::Local { key: DYNAMICS_SURFACE | SETTINGS_BAR_SURFACE_KEY | BAR_EDITOR_SURFACE_KEY }), .. } => Some(Update::consumed()),
            _ => self.gradient.event(e)
                .or_else(|| super::properties::PropertiesPanel::curve_event(&mut self.curve_drag, &mut self.curve_points, e)),
        })
    }
}

enum SplitButtonLook<'a> {
    Bar(CanvasBarButtonDraw<'a>),
    PanelRow { icon: &'static str, label: &'a str, selected: bool, enabled: bool },
}

enum SplitMenuSpec<'a> {
    Published { context: layer_ui::CanvasBarContext, dropdown: layer_ui::CanvasBarDropdown<'a>, author: &'a str },
    Frozen(&'a layer_ui::ContextMenu),
}

fn paint_split_button(
    ctx: &mut PanelContentContext<'_>, (rect, key): (Rect, u64), (action, checkable): (UiAction, bool),
    (tip, author): (&str, Option<&str>), look: SplitButtonLook<'_>, menu: SplitMenuSpec<'_>,
) {
    let arrow_key = hash_key((key, "split-menu"));
    let arrow_node = ctx.button_node(&PanelPartKey::Menu(arrow_key)).unwrap();
    let (menu_key, source, menu_label, menu_enabled, arrow_author) = match menu {
        SplitMenuSpec::Published { context, dropdown, author } => (
            crate::popup::PanelMenuKey::canvas_bar(arrow_key, context, dropdown.menu, ctx.snapshot),
            crate::popup::MenuSource::Published(crate::popup::AppPopupKey::CanvasBarMenu { context, id: dropdown.menu }),
            dropdown.label,
            dropdown.enabled && ctx.snapshot.canvas_bar_menu(context, dropdown.menu).is_some(),
            Some(author),
        ),
        SplitMenuSpec::Frozen(model) => {
            let mut key = crate::popup::PanelMenuKey::new(arrow_key, ctx.panel, ctx.snapshot);
            key.popup = layer_ui_kit::CapyMenu::Button;
            let source = crate::popup::MenuSource::Frozen(crate::popup::AppPopupKey::PanelContext(key), std::sync::Arc::new(ctx.scope_menu(model.clone())));
            (key, source, model.title.as_str(), true, None)
        }
    };
    let (selected, enabled, icon_only) = match &look {
        SplitButtonLook::Bar(draw) => (draw.selected, draw.enabled, true),
        SplitButtonLook::PanelRow { selected, enabled, .. } => (*selected, *enabled, false),
    };
    let main_state = ctx.action_state(key, enabled).with(Interaction::SELECTED, checkable && selected);
    let arrow_state = ctx.interaction_for_part(&PanelPartKey::Menu(arrow_key), Some(arrow_node));
    let (main_rect, arrow_rect) = match look {
        SplitButtonLook::Bar(draw) => paint_canvas_bar_split_button(
            &mut ctx.paint, ctx.theme, rect, draw, hash_key((ctx.panel_mount, arrow_key)), menu_enabled, [main_state, arrow_state],
        ),
        SplitButtonLook::PanelRow { icon, label, .. } => ctx.with_inventory(|paint, theme, record| {
            paint_split_toggle_row(paint, theme, rect, icon, label, [main_state, arrow_state], record)
        }),
    };
    super::bind_button_target(ctx, arrow_rect, PanelPart::Menu { key: menu_key, source: source.clone(), node: arrow_node }, arrow_node, menu_label,
        super::PanelButtonOptions { enabled: menu_enabled, has_popup: true, icon_only, author_id: arrow_author, ..Default::default() });
    let part = PanelPart::SplitAction { key, action: ctx.scope_action(action, enabled), menu_key, source };
    let node = ctx.button_node(&part.key()).unwrap();
    super::bind_button_target(ctx, main_rect, part, node, tip, super::PanelButtonOptions {
        role: if checkable { accesskit::Role::CheckBox } else { accesskit::Role::Button },
        selected: (icon_only && checkable).then_some(selected),
        toggled: checkable.then_some(selected),
        enabled, icon_only, context_menu: true, author_id: author, ..Default::default()
    });
}

pub(super) struct PendingNumericEvent {
    blur: Update<AppIntent>,
    focus: Option<accesskit::NodeId>,
}

impl PendingNumericEvent {
    pub fn finish(mut self, handled: Update<AppIntent>) -> Update<AppIntent> {
        self.blur.merge(handled);
        if self.blur.consumed && let Some(node) = self.focus { self.blur.push_focus(node); }
        self.blur
    }
}

impl NumericPanelControls {
    pub(super) fn begin_event(&mut self, sliders: &mut PanelSliderGroup, event: &mut PanelEvent<'_, '_>)
        -> std::ops::ControlFlow<Update<AppIntent>, PendingNumericEvent> {
        let mut pending = PendingNumericEvent { blur: Update::ignored(), focus: None };
        if matches!(event, PanelEvent::Pointer { .. }) {
            let (is_down, down_slider) = match event {
                PanelEvent::Pointer { event, part, .. } if event.phase == PointerPhase::Down => (
                    true,
                    match part {
                        Some(PanelPart::Slider { id, .. }) => Some(self.slider_node(id)),
                        _ => None,
                    },
                ),
                _ => (false, None),
            };
            if let Some(mut result) = self.input(sliders, event) {
                if let Some(node) = down_slider
                    && result.consumed
                    && !result.ops.iter().any(|op| matches!(op, ctk::UpdateOp::Focus(_)))
                {
                    result.push_focus(node);
                }
                return std::ops::ControlFlow::Break(result);
            }
            if is_down && let PanelEvent::Pointer { ctx, .. } = event {
                if let Some(blur) = self.state.handle_focus_lost() {
                    let next_action_seq = &mut *ctx.next_action_seq;
                    pending.blur = self.apply(sliders, ctx.snapshot, ctx.live_snapshot, Some(&mut *ctx.edits), blur, || {
                        let seq = *next_action_seq; *next_action_seq += 1; seq
                    });
                }
                pending.focus = down_slider;
            }
        }
        std::ops::ControlFlow::Continue(pending)
    }

    pub(crate) fn dispatch(
        &mut self, sliders: &mut PanelSliderGroup, scroll: Option<&mut ScrollView>, mut event: PanelEvent<'_, '_>,
        specific: impl FnOnce(&mut PanelSliderGroup, &mut PanelEvent<'_, '_>) -> Option<Update<AppIntent>>,
    ) -> Update<AppIntent> {
        let pending = match self.begin_event(sliders, &mut event) {
            std::ops::ControlFlow::Break(handled) => return handled,
            std::ops::ControlFlow::Continue(pending) => pending,
        };
        let handled = specific(sliders, &mut event).or_else(|| match event {
            PanelEvent::Pointer { .. } => None,
            _ => self.input(sliders, &mut event),
        }).unwrap_or_else(|| dispatch_standard_panel_event(scroll, Some(sliders), event));
        pending.finish(handled)
    }
}

pub(crate) struct BoundNumber<'a> {
    pub id: SliderId,
    pub label: &'a str,
    pub tooltip: &'a str,
    pub numeric: &'a NumericControl,
    pub value: f32,
    pub style: ToolNumberStyle,
    pub dynamics: Option<&'a layer_ui::ToolSettingDetails>,
    pub reset: Option<&'a layer_ui::ToolPanelReset>,
    pub enabled: bool,
}

fn label_end(ctx: &PanelContentContext<'_>, label: Rect, text: &str) -> f32 {
    label.x + ctx.paint.measure_text(text, ctx.theme.metrics.typography.body, None).width.ceil().min(label.width) + ctx.theme.metrics.spacing.xs
}

fn paint_reset_dot(ctx: &mut PanelContentContext<'_>, label: Rect, after: f32, reset: &layer_ui::ToolPanelReset, key: u64, enabled: bool) -> Rect {
    let target = layer_ui_kit::components::controls::reset_dot_target(ctx.theme, label, after);
    let state = ctx.interaction_for_action(key, None);
    layer_ui_kit::components::controls::paint_reset_dot(&mut ctx.paint, ctx.theme, target, state);
    super::bind_panel_button(ctx, target, key, reset.action.clone(), &reset.tooltip, super::PanelButtonOptions { enabled, ..Default::default() });
    target
}

#[allow(clippy::too_many_arguments)]
fn paint_bar_button(
    ctx: &mut PanelContentContext<'_>, rect: Rect, key: u64,
    draw: CanvasBarButtonDraw<'_>, action: UiAction, tip: &str, mut opts: super::PanelButtonOptions<'_>,
) {
    let state = ctx.action_state(key, draw.enabled);
    paint_canvas_bar_button(&mut ctx.paint, ctx.theme, rect, draw, state);
    opts.enabled = draw.enabled;
    opts.icon_only = draw.icon_only;
    super::bind_panel_button(ctx, rect, key, action, tip, opts);
}

#[allow(clippy::too_many_arguments)]
fn paint_bar_slot_button(
    ctx: &mut PanelContentContext<'_>, slot: Rect, key: u64,
    draw: CanvasBarButtonDraw<'_>, checkable: bool, action: UiAction, tip: &str, author: Option<&str>,
) {
    let rect = canvas_bar_button_rect(slot, ctx.theme, draw.icon_only);
    paint_bar_button(ctx, rect, key, draw, action, tip, super::PanelButtonOptions {
        role: if checkable { accesskit::Role::CheckBox } else { accesskit::Role::Button },
        selected: checkable.then_some(draw.selected),
        toggled: checkable.then_some(draw.selected),
        author_id: author,
        ..Default::default()
    });
}

fn paint_bar_toggle_choice(
    ctx: &mut PanelContentContext<'_>, slot: Rect, key: u64, author: &str,
    label: &str, icon: Option<&'static str>, choices: &[layer_ui::ToolSetItem],
) {
    let on = !choices[1].selected;
    let next = if on { &choices[1] } else { &choices[0] };
    let icon = icon.or_else(|| (!choices[0].icon.is_empty()).then_some(choices[0].icon));
    let draw = CanvasBarButtonDraw {
        selected: on, enabled: next.enabled,
        ..CanvasBarButtonDraw::bar(label, icon, icon.is_some(), hash_key((ctx.panel_mount, key)))
    };
    paint_bar_slot_button(ctx, slot, key, draw, true, next.action.clone(), label, Some(author));
}

fn paint_bar_tone_strip(
    ctx: &mut PanelContentContext<'_>, slot: Rect, choices: &[layer_ui::ToolSetItem],
    key_of: impl Fn(usize) -> u64, author_of: impl Fn(usize) -> String,
) {
    for (i, (choice, r)) in choices.iter().zip(canvas_bar_tone_rects(slot, choices.len(), ctx.theme)).enumerate() {
        let key = key_of(i);
        let author = author_of(i);
        let state = ctx.action_state(key, choice.enabled).with(Interaction::SELECTED, choice.selected);
        paint_canvas_bar_tone_swatch(&mut ctx.paint, ctx.theme, r, choice.icon, state);
        bind_radio_tile(ctx, r, key, choice, choice.action.clone(), &author, false);
    }
}

fn paint_bar_choice_mode(
    ctx: &mut PanelContentContext<'_>, slot: Rect, choices: &[layer_ui::ToolSetItem],
    key_of: impl Fn(usize) -> u64, author_of: impl Fn(usize) -> String,
) {
    for (i, choice) in choices.iter().enumerate() {
        let r = canvas_bar_tile_rect(slot, i);
        let key = key_of(i);
        let icon = (!choice.icon.is_empty()).then_some(choice.icon);
        let draw = CanvasBarButtonDraw {
            selected: choice.selected, enabled: choice.enabled,
            ..CanvasBarButtonDraw::bar(&choice.label, icon, icon.is_some(), hash_key((ctx.panel_mount, key)))
        };
        let author = author_of(i);
        let state = ctx.action_state(key, draw.enabled);
        paint_canvas_bar_button(&mut ctx.paint, ctx.theme, r, draw, state);
        bind_radio_tile(ctx, r, key, choice, choice.action.clone(), &author, draw.icon_only);
    }
}

impl NumericPanelControls {
    pub(super) fn paint_bar_count(&self, ctx: &mut PanelContentContext<'_>, slot_rect: Rect, setting: &layer_ui::ToolSetting, prefix: &str) {
        let (dec_r, readout_r, inc_r) = canvas_bar_count_rects(slot_rect, ctx.theme);
        let id = SliderId::ToolSetting(setting.id);
        let value = ctx.slider_value(&id, setting.value);
        let text = layer_ui::format_bar_count(setting.id, value, &ctx.snapshot.settings.localization)
            .unwrap_or_else(|| setting.numeric.compact_text(f64::from(value)));
        let step = |ctx: &mut PanelContentContext<'_>, rect: Rect, icon, steps: f32, tag, enabled| {
            let key = hash_key((prefix, "step", setting.id, tag));
            let author = format!("{prefix}-{}-{tag}", setting.id);
            let label = format!("{} {}", setting.label, if steps < 0.0 { "−" } else { "+" });
            let draw = CanvasBarButtonDraw {
                enabled,
                ..CanvasBarButtonDraw::bar("", Some(icon), true, hash_key((ctx.panel_mount, key)))
            };
            paint_bar_button(
                ctx, rect, key, draw,
                UiAction::StepToolSetting { id: setting.id.into(), steps },
                &label,
                super::PanelButtonOptions { author_id: Some(&author), ..Default::default() },
            );
        };
        step(ctx, dec_r, "layer-minus-symbolic", -1.0, "dec", f64::from(value) > setting.numeric.min);
        let editing = self.state.editing_field(&id);
        let node = ctx.scoped_node(slider_input_node_id(ctx.panel, &id));
        let state = ctx.interaction_for_part(&PanelPartKey::NumericReadout(id.clone()), Some(node));
        paint_numeric_readout_aligned(
            &mut ctx.paint, ctx.theme, readout_r, &text, state,
            editing.map(|(f, _)| f), editing.is_some_and(|(_, bad)| bad), TextAlign::Center,
        );
        ctx.record(ElementKind::TextRun, readout_r, Some(&text));
        ctx.mount_numeric_row(
            id.clone(), None, &setting.numeric, value,
            NumberRowLayout { readout_rect: readout_r, hit_rect: readout_r, ..Default::default() },
            editing, None,
        );
        ctx.parts.declare_tip(&PanelPartKey::NumericReadout(id), &*setting.tooltip_localized(&ctx.snapshot.settings.localization));
        step(ctx, inc_r, "layer-plus-symbolic", 1.0, "inc", f64::from(value) < setting.numeric.max);
    }

    pub(super) fn paint_field(&self, ctx: &mut PanelContentContext<'_>, tile: Option<u32>, row: usize, rect: Rect,
        field: ToolField<'_>, gradient: Option<&super::gradient::GradientEditor>) -> Option<(&'static str, Rect)> {
        let key = |kind, item| match (tile, item) {
            (Some(tile), Some(i)) => hash_key((kind, tile, row, i)),
            (Some(tile), None) => hash_key((kind, tile, row)),
            (None, Some(i)) => hash_key((kind, row, i)),
            (None, None) => hash_key((kind, row)),
        };
        match field {
            ToolField::Text(label, role) => ctx.text(rect, label, role, TextAlign::Start),
            ToolField::Caption(label, reset) => {
                ctx.text(rect, label, TextRole::CaptionSecondary, TextAlign::Start);
                let (style, _) = TextRole::CaptionSecondary.resolve(ctx.theme);
                let after = rect.x + ctx.paint.measure_text(label, style, Some(rect.width)).width.ceil();
                paint_reset_dot(ctx, rect, after, reset, key(11, None), true);
            }
            ToolField::Number(setting, style, reset) => {
                let tooltip = match style {
                    ToolNumberStyle::Panel if !setting.details.description.is_empty() => setting.details.description.clone(),
                    _ => setting.tooltip_localized(&ctx.snapshot.settings.localization),
                };
                let anchor = self.paint_number(ctx, rect, BoundNumber { id: SliderId::ToolSetting(setting.id), label: &setting.label, tooltip: &tooltip,
                    numeric: &setting.numeric, value: setting.value, style, dynamics: matches!(style, ToolNumberStyle::Panel).then_some(&setting.details), reset, enabled: !setting.details.disabled });
                return anchor.map(|rect| (setting.id, rect));
            }
            ToolField::Count(setting) => self.paint_bar_count(ctx, rect, setting, "tool-options"),
            ToolField::Range(label, bounds, vertical) => self.paint_range(ctx, label, bounds, rect, vertical),
            ToolField::Gradient(control) => {
                if let Some(editor) = gradient {
                    if tile.is_some() {
                        editor.paint_strip(ctx, GradientBarGeometry::inset(rect), control, !control.disabled);
                    } else {
                        editor.paint(ctx, rect, control, self, !control.disabled);
                    }
                }
            }
            ToolField::Buttons(ToolChoices::One(ToolChoiceItem::Panel(cmd)), style, kind)
                if let Some(menu) = cmd.menu.as_deref() =>
            {
                let icon = cmd.icon.or_else(|| cmd.command.icon()).unwrap_or("");
                paint_split_button(ctx, (rect, key(kind, None)), (cmd.action.clone(), matches!(style, ToolControlStyle::Check { .. })),
                    (&cmd.label, None), SplitButtonLook::PanelRow { icon, label: &cmd.label, selected: cmd.selected, enabled: cmd.enabled }, SplitMenuSpec::Frozen(menu));
            }
            ToolField::Buttons(items, style, kind) => paint_tool_controls(ctx, rect, style, items.iter(),
                |i| key(kind, (!matches!(items, ToolChoices::One(_))).then_some(i))),
            ToolField::Menu(label, items, kind, class) => {
                let none = ctx.snapshot.settings.localization.text(layer_ui::MessageId::SETTINGS_NONE);
                let titled = class == layer_ui_kit::CapyMenuButton::ChoiceField && tile.is_none();
                paint_tool_choice_menu(ctx, rect, class, [label, if titled { &none } else { label }], key(kind, None), items.iter());
            }
            ToolField::BarChoice { id, label, face, items, icon } => match face {
                CanvasBarFace::ToneStrip if items.len() > 1 => {
                    paint_bar_tone_strip(ctx, rect, items, |i| key(13, Some(i)), |i| format!("tool-options-{id}-{i}"));
                }
                CanvasBarFace::ChoiceMode if items.len() > 1 => {
                    paint_bar_choice_mode(ctx, rect, items, |i| key(14, Some(i)), |i| format!("tool-options-{id}-{i}"));
                }
                CanvasBarFace::Toggle if items.len() == 2 => {
                    paint_bar_toggle_choice(ctx, rect, key(15, None), &format!("tool-options-{id}"), label, icon, items);
                }
                _ => {
                    let selected = items.iter().find(|c| c.selected).or_else(|| items.first());
                    let icon_only = face == CanvasBarFace::ChoiceIcon && icon.is_some();
                    let caption = selected.map_or(label, |c| c.label.as_ref());
                    let enabled = items.iter().any(|c| c.enabled);
                    let mkey = key(16, None);
                    let btn_r = canvas_bar_button_rect(rect, ctx.theme, icon_only);
                    let menu = tool_choice_menu(label, ToolChoices::Items(items).iter());
                    let node = ctx.button_node(&PanelPartKey::Menu(mkey));
                    let state = ctx.interaction_for_part(&PanelPartKey::Menu(mkey), node);
                    let draw = CanvasBarButtonDraw {
                        selected: state.is_selected(),
                        enabled,
                        has_menu: true,
                        menu_marker: icon_only,
                        ..CanvasBarButtonDraw::bar(caption, if icon_only { icon } else { None }, icon_only, hash_key((ctx.panel_mount, mkey)))
                    };
                    paint_canvas_bar_button(&mut ctx.paint, ctx.theme, btn_r, draw, state);
                    if let Some(menu) = menu {
                        super::bind_context_menu(ctx, btn_r, mkey, label, layer_ui_kit::CapyMenu::Button, menu);
                    }
                }
            },
            ToolField::BarAction { state: cmd, checkable, menu } => {
                let akey = key(17, None);
                let icon = cmd.icon.or_else(|| cmd.id.icon());
                let draw = CanvasBarButtonDraw {
                    selected: checkable && cmd.selected,
                    enabled: cmd.enabled,
                    ..CanvasBarButtonDraw::bar(&cmd.label, icon, icon.is_some() || menu.is_some(), hash_key((ctx.panel_mount, akey)))
                };
                if let Some(menu) = menu {
                    paint_split_button(ctx, (rect, akey), (UiAction::Invoke { command: cmd.id }, checkable), (&cmd.tooltip, None),
                        SplitButtonLook::Bar(draw), SplitMenuSpec::Frozen(menu));
                } else {
                    paint_bar_slot_button(ctx, rect, akey, draw, checkable, UiAction::Invoke { command: cmd.id }, &cmd.tooltip, None);
                }
            }
            ToolField::Choices(choices) => {
                let rows = labeled_control_rows(&ctx.paint, ctx.theme, rect, choices.iter().map(|choice| choice.label.as_ref()));
                for (choice, (caption, button)) in choices.iter().zip(rows) {
                    ctx.text(caption, &choice.label, TextRole::Body, TextAlign::Start);
                    let Some(selected) = choice.items.iter().find(|item| item.selected).or_else(|| choice.items.first()) else { continue };
                    let menu = tool_choice_menu(&choice.label, ToolChoices::Items(&choice.items).iter());
                    paint_labeled_context_menu_button(ctx, button, layer_ui_kit::CapyMenuButton::ChoiceField, None, [&selected.label, &choice.label], hash_key(("color-picker", choice.id)), menu);
                }
            }
            ToolField::SelectMenu(label) => {
                let menu = ctx.snapshot.application_menu(layer_ui::ApplicationMenu::Select).cloned();
                paint_labeled_context_menu_button(ctx, rect, layer_ui_kit::CapyMenuButton::ChoiceField, None, [label, label], key(10, None), menu);
            }
        }
        None
    }

    pub(crate) fn paint_number(&self, ctx: &mut PanelContentContext<'_>, rect: Rect, control: BoundNumber<'_>) -> Option<Rect> {
        self.paint_number_bound(ctx, rect, control, true)
    }

    pub(super) fn paint_number_bound(&self, ctx: &mut PanelContentContext<'_>, rect: Rect, control: BoundNumber<'_>, bind: bool) -> Option<Rect> {
        let BoundNumber { id, label, tooltip, numeric, value, style, dynamics, reset, enabled } = control;
        let (value, fill, mut text, mut state) = ctx.slider_eval(&id, numeric, value);
        let compact = matches!(style, ToolNumberStyle::Compact { .. });
        if compact || style.is_bar() || style.is_color_track() { text = numeric.compact_text(f64::from(value)); }
        let readout = ctx.scoped_node(slider_input_node_id(ctx.panel, &id));
        let part = PanelPart::NumericReadout { id: id.clone(), numeric: numeric.clone(), value, bar_track: None };
        let editor = bind.then(|| self.state.editing_field(&id)).flatten();
        let mut field_state = ctx.interaction_for(&part, Some(readout));
        if matches!(style, ToolNumberStyle::Panel) && numeric.kind == NumericKind::Dial {
            state = ctx.interaction_for_part(&PanelPartKey::NumericDial(id.clone()), Some(readout));
            if editor.is_none() && self.state.focused_control() == Some(&id) { field_state = field_state.with(Interaction::FOCUS_VISIBLE, false); }
        }
        let mut layout = NumberRowLayout::for_control(&ctx.paint, ctx.theme, style, rect, numeric, (label, editor.is_none().then_some(text.as_str())), state);
        let dot_reserve = reset.map_or(0.0, |_| reset_dot_reserve(ctx.theme));
        let mut caption = Rect { width: (layout.label_rect.width - dot_reserve).max(0.0), ..layout.label_rect };
        let suffix = dynamics.and_then(|details| {
            let button = layer_ui_kit::components::number_row::PenDynamicsButton::place(
                &ctx.paint, ctx.theme, &mut caption, label, details)?;
            Some((button, details))
        });
        layout.label_rect = caption;
        let track = layout.track_rect.unwrap_or(rect);
        let vertical = matches!(style, ToolNumberStyle::Compact { vertical: true, .. });
        let offset = ctk::slider_thumb_offset(track, vertical, fill);
        let thumb = if bind { ctx.slider_thumb(&id, offset) } else {
            state = Interaction::NONE;
            field_state = Interaction::NONE;
            ctx.paint.alloc_transform(ctx.allocator, crate::property_nodes::PropertyTarget::SliderMirror(ctx.panel_mount, id.clone()), offset, [1., 1.])
        };
        let row = NumberRow { layout, label, readout: &text, slider: layer_ui_kit::CapySlider::Labeled, mode: NumberRowMode::for_control(style, numeric, fill, value, thumb),
            row_state: state.with(Interaction::DISABLED, !enabled), readout_state: field_state.with(Interaction::DISABLED, !enabled), editor: editor.map(|(field, _)| field), invalid: editor.is_some_and(|(_, bad)| bad) };
        row.paint(&mut ctx.paint, ctx.theme);
        row.inventory(rect, |kind, bounds, text| ctx.record(kind, bounds, text));
        let anchor = suffix.as_ref().map(|(button, _)| button.rect);
        let reset_dot = reset.filter(|_| bind).map(|reset| {
            let after = anchor.map_or_else(|| label_end(ctx, layout.label_rect, label), |pen| pen.max_x());
            let row_label = Rect { width: layout.readout_rect.x - layout.label_rect.x, ..layout.label_rect };
            paint_reset_dot(ctx, row_label, after, reset, hash_key(("tool-setting-reset", &id)), enabled)
        });
        if let Some((button, details)) = suffix {
            let key = hash_key(("tool-setting-inputs", &id));
            let state = ctx.interaction_for_part(&PanelPartKey::Local(key), None);
            ctx.with_inventory(|paint, theme, record| button.paint(paint, theme, state, record));
            if let SliderId::ToolSetting(setting) = &id {
                let author = format!("tool-setting-inputs-{setting}");
                ctx.with_steer(Some(ctk_scene::SteerTarget::keep(tool_dynamics_steer(ctx.panel_mount, setting))), |ctx| {
                    super::bind_panel_button(ctx, button.rect, key, None, &details.pen_tooltip, super::PanelButtonOptions {
                        author_id: Some(&author), has_popup: true, enabled, ..Default::default()
                    });
                });
            }
        }
        if !enabled || !bind { return None; }
        let accessible = if matches!(style, ToolNumberStyle::Inline) || style.is_bar() || style.is_color_track() { layout.hit_rect } else { track };
        let is_bar = style.is_bar();
        let slider_part = layout.track_rect.map(|_| {
            let surface = if is_bar {
                super::SliderSurface::Bar
            } else if matches!(row.mode, NumberRowMode::Slider { .. } | NumberRowMode::ColorTrack { .. }) {
                super::SliderSurface::Track
            } else {
                super::SliderSurface::Scrub
            };
            (PanelPart::Slider {
                id: id.clone(), tx: thumb, track_offset: track.translate(-layout.hit_rect.x, -layout.hit_rect.y).scale(ctx.paint.surface_scale()), vertical, surface, numeric: numeric.clone(), value,
            }, accessible)
        });
        let bar_track = is_bar.then(|| track.translate(-layout.readout_rect.x, -layout.readout_rect.y).scale(ctx.paint.surface_scale()));
        ctx.mount_numeric_row(id.clone(), slider_part, numeric, value, layout, editor, bar_track);
        let on_screen = numeric.on_screen.then(|| ctx.snapshot.settings.localization.text(layer_ui::MessageId::BRUSH_SETTINGS_SCREEN_SIZE));
        if layout.track_rect.is_some() {
            ctx.parts.declare_tip(&PanelPartKey::Slider(id.clone()), on_screen.as_deref().filter(|_| compact).unwrap_or(tooltip));
        }
        if let Some(on_screen) = on_screen.filter(|_| !compact) {
            ctx.parts.declare_tip(&PanelPartKey::NumericReadout(id.clone()), on_screen);
        } else if style.is_bar() || style.is_color_track() {
            ctx.parts.declare_tip(&PanelPartKey::NumericReadout(id.clone()), tooltip);
        }
        let label_rect = reset_dot.map_or(layout.label_rect, |dot| {
            Rect { width: (dot.x - layout.label_rect.x).clamp(0.0, layout.label_rect.width), ..layout.label_rect }
        });
        if !label_rect.is_empty() {
            ctx.push_part_cursor(label_rect, CursorIcon::Default, PanelPart::NumericLabel { id: id.clone(), numeric: numeric.clone() });
            ctx.parts.declare_tip(&PanelPartKey::NumericLabel(id.clone()), tooltip);
        }
        if let Some(dial) = layout.dial_rect {
            ctx.push_part_cursor(dial, CursorIcon::Default, PanelPart::NumericDial { id, numeric: numeric.clone(), value });
        }
        anchor
    }
}

#[cfg(test)]
mod tests {
    use crate::tests::OutcomeActions;
    use std::sync::Arc;

    use ctk::text_edit::{KEYSYM_ESCAPE, KEYSYM_RETURN};
    use ctk::{ImeEvent, KeyModifiers, KeyPress, MouseButton, PointerEvent, PointerPhase};
    use layer_ui::{
        ColorPickerAction, CommandId, Localizer, Platform, ToolOption, UiAction, UiChange,
        UiLanguage, UiSession, UiSnapshot, regions,
    };

    use super::*;
    use layer_core::EffectValue;
    use crate::a11y::DRAWING_CANVAS_NODE_ID;
    use crate::host::WorkspaceHost;

    #[derive(Default)]
    struct TestRenderer;
    impl layer_render::CanvasRenderer for TestRenderer {
        type Error = std::io::Error;
        fn wet_status(&mut self) -> layer_render::WetStatus { Default::default() }
        fn end_wash(&mut self, _: layer_core::SourceTarget, _: layer_core::raster::RasterIdentity) {}
        fn set_display_rate(&mut self, _: u32) {}
        fn resize_surface(&mut self, _: u32, _: u32) -> Result<(), Self::Error> { Ok(()) }
        fn prepare_asset(&mut self, _: &layer_core::AssetId, _: layer_render::HostImage<'_>) -> Result<(), Self::Error> { Ok(()) }
        fn release_asset(&mut self, _: &layer_core::AssetId) {}
        fn submit(&mut self, _: layer_render::FramePacket<'_>) -> Result<(), Self::Error> { Ok(()) }
        fn snap_selection_available(&self, _: [u32; 2]) -> bool { true }
    }

    fn session() -> UiSession<TestRenderer> {
        let mut session = UiSession::blank_localized(TestRenderer, [1440, 900], Platform::Gtk, Localizer::shared(UiLanguage::English)).unwrap();
        let layout = layer_ui::WorkspacePreset::initial(Platform::Gtk, false).layout(Platform::Gtk);
        let capture = layer_ui::WorkspaceCapture::from_template(&layout).unwrap();
        session.adopt_workspace(layer_ui::PreparedWorkspace::new(capture).unwrap()).unwrap();
        let _ = session.finish_workspace_startup();
        session.set_host_attention(true);
        session
    }

    fn snapshot_of(s: &mut UiSession<TestRenderer>) -> UiSnapshot {
        let all = UiChange { revision: s.state().revision, regions: regions::ALL, ..Default::default() };
        UiSnapshot::from_state(s.state(), all, 0).publish_session(s, all, 0)
    }

    fn build_host() -> (UiSession<TestRenderer>, WorkspaceHost) {
        let mut s = session();
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_accessibility_active(true);
        host.update_snapshot(Arc::new(snapshot_of(&mut s)), 1);
        host.build_scene([1440.0, 900.0], 1.0, Some(true), 1);
        (s, host)
    }

    fn find_readout_rect(host: &WorkspaceHost, id: &'static str) -> Rect {
        host.latest_layout().hits
            .iter()
            .find_map(|(r, h)| {
                host.latest_layout().parts
                    .with_panel(*h, |p, part| {
                        (p == Panel::ToolSettings
                            && matches!(part, PanelPart::NumericReadout { id: SliderId::ToolSetting(name), .. } if *name == id))
                            .then_some(*r)
                    })
                    .flatten()
            })
            .expect("tool setting numeric readout hit")
    }

    fn click_center(host: &mut WorkspaceHost, rect: Rect, t: u64) -> crate::host::UiEventOutcome {
        let pos = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pos, [1440.0, 900.0], t));
        host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, pos, [1440.0, 900.0], t + 1))
    }

    fn key_press(keysym: u32, utf8: &str) -> KeyPress {
        KeyPress { keysym, utf8: utf8.to_owned(), modifiers: KeyModifiers::default() }
    }

    #[test]
    fn the_sizes_panel_sets_the_snap_distance_and_dims_what_it_cannot_take() {
        use layer_ui::{CustomizationAction, PanelControl};
        let (mut s, mut host) = build_host();
        s.dispatch(UiAction::Customize { action: CustomizationAction::SetPanelVisible { panel: Panel::Sizes, visible: true } }).unwrap();
        let mut ws = s.state().workspace.clone();
        if let layer_ui::PanelContent::Controls { visible } = &mut ws.layout.panels.iter_mut().find(|p| p.id == Panel::Sizes).unwrap().content {
            visible.insert(0, PanelControl::BrushSize);
        }
        s.dispatch(UiAction::RestoreWorkspace { workspace: Box::new(ws) }).unwrap();
        let group = s.state().workspace.layout.panel_group(Panel::Sizes).unwrap();
        s.dispatch(UiAction::SelectPanelTab { group, panel: Panel::Sizes }).unwrap();
        let show = |s: &mut UiSession<TestRenderer>, host: &mut WorkspaceHost, step: u64| {
            host.update_snapshot(Arc::new(snapshot_of(s)), step);
            host.build_scene([1440.0, 900.0], 1.0, Some(true), step);
            let tree = host.build_accessibility_tree();
            let presets = ["size-preset-2", "size-preset-20"].map(|author| !tree.nodes.iter().find(|(_, node)| node.author_id() == Some(author)).unwrap().1.is_disabled());
            let slider = host.latest_layout().hits.iter().find_map(|(r, hit)| match host.latest_layout().parts.panel(*hit)? {
                (Panel::Sizes, PanelPart::Slider { id: SliderId::ToolSetting(name), .. }) => Some((name, *r)),
                _ => None,
            });
            (presets, slider)
        };
        s.dispatch(UiAction::Invoke { command: CommandId::SelectionBrush }).unwrap();
        let (presets, slider) = show(&mut s, &mut host, 10);
        assert_eq!((presets, slider.map(|(name, _)| name)), ([true, true], Some("selection_brush_size")));
        s.dispatch(UiAction::Invoke { command: CommandId::Lasso }).unwrap();
        assert!(show(&mut s, &mut host, 20).1.is_none(), "nothing to size without Snap");
        s.dispatch(UiAction::Invoke { command: CommandId::SelectionSnap }).unwrap();
        let (presets, slider) = show(&mut s, &mut host, 30);
        assert_eq!(presets, [false, true]);
        let (name, track) = slider.unwrap();
        assert_eq!(name, "selection_snap_distance");
        let distance = |s: &UiSession<TestRenderer>| s.state().tool_settings.iter().find(|setting| setting.id == name).unwrap().value;
        let at = [track.x + track.width * 0.8, track.y + track.height * 0.5];
        for (step, phase) in [PointerPhase::Down, PointerPhase::Up].into_iter().enumerate() {
            let out = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, phase, at, [1440.0, 900.0], 40 + step as u64));
            for action in out.into_ui_actions() { s.dispatch(action).unwrap(); }
        }
        assert!(distance(&s) > 40.0, "{}", distance(&s));
    }

    #[test]
    fn every_declared_tool_panel_row_is_painted_and_dispatches_its_action() {
        let (mut s, mut host) = build_host();
        let mut snapshot = Arc::new(snapshot_of(&mut s));
        let size = [1440.0, 2400.0];
        for (step, command) in [CommandId::Pen, CommandId::Clone, CommandId::Heal, CommandId::Eyedropper, CommandId::PolygonSelect,
            CommandId::TonalSelect, CommandId::Fill, CommandId::Crop, CommandId::Move, CommandId::Gradient].into_iter().enumerate() {
            let revision = 10 + step as u64 * 4;
            let change = s.dispatch(UiAction::Invoke { command }).unwrap();
            snapshot = Arc::new(snapshot.publish_session(&mut s, change, revision));
            host.update_snapshot(snapshot.clone(), revision);
            host.build_scene(size, 1.0, Some(true), revision);
            let view = &snapshot.tool_panel;
            assert!(!view.rows.is_empty(), "{command:?}");
            let parts: Vec<(Rect, PanelPart)> = host.latest_layout().hits.iter().filter_map(|(r, hit)| host.latest_layout().parts
                .with_panel(*hit, |p, part| (p == Panel::ToolSettings).then(|| (*r, part.clone()))).flatten()).collect();
            let scoped = |action: &UiAction| snapshot.controls.wrap_action(layer_ui::ControlSurface::ToolPanel, action.clone());
            let bound = |action: &UiAction| {
                let want = scoped(action);
                parts.iter().find(|(_, part)| part.button_action() == want.as_ref() || part.button_action() == Some(action)).map(|(r, _)| *r)
            };
            let menu = |action: &UiAction| {
                let want = scoped(action);
                parts.iter().any(|(_, part)| matches!(part, PanelPart::Menu { source: crate::popup::MenuSource::Frozen(_, model), .. }
                    if model.sections.iter().flatten().any(|item| item.action == want || item.action.as_ref() == Some(action))))
            };
            let number = |id: &str| parts.iter().any(|(_, part)| matches!(part, PanelPart::NumericReadout { id: SliderId::ToolSetting(n), .. } if *n == id));
            let mut clicks = Vec::new();
            for row in &view.rows {
                use layer_ui::ToolPanelRow as R;
                let mut commands = |items: &[layer_ui::ToolPanelCommand]| for item in items.iter().filter(|i| i.visible && i.enabled) {
                    clicks.push(bound(&item.action).unwrap_or_else(|| panic!("{command:?}: {:?} is not painted", item.command)));
                };
                match row {
                    R::Modes { items, .. } | R::Segmented { items, .. } | R::Buttons { items, .. } => commands(items),
                    R::Check(item) | R::Button(item) => commands(std::slice::from_ref(item)),
                    R::Dropdown { items, .. } => assert!(items.iter().all(|i| menu(&i.action)), "{command:?}: {row:?}"),
                    R::Sampler { source, size } => assert!(source.iter().chain([size]).flat_map(|c| &c.items).all(|i| menu(&i.action)), "{command:?}"),
                    R::SelectMenu { .. } => {
                        let raw = snapshot.application_menu(layer_ui::ApplicationMenu::Select).unwrap();
                        assert!(parts.iter().any(|(_, part)| matches!(part, PanelPart::Menu { source: crate::popup::MenuSource::Frozen(_, model), .. }
                            if model.title == raw.title && raw.sections.iter().flatten().all(|item| {
                                let want = item.enabled.then(|| item.action.as_ref().and_then(scoped)).flatten();
                                model.sections.iter().flatten().any(|m| m.label == item.label && m.action == want)
                            }))), "{command:?}: Select menu");
                    }
                    R::Number(n) => assert_eq!(number(n.setting.id), !n.setting.details.disabled, "{command:?}: {}", n.setting.id),
                    R::Range { bounds, .. } => assert!(bounds.iter().all(|n| number(n.setting.id)), "{command:?}: range"),
                    R::Grid { numbers, .. } => assert!(numbers.iter().all(|n| number(n.setting.id)), "{command:?}: grid"),
                    R::Option(ToolOption::Choice { items, segmented, .. }, _) => assert!(items.iter().filter(|i| i.enabled).all(|i|
                        if *segmented { bound(&i.action).is_some() } else { menu(&i.action) }), "{command:?}: {row:?}"),
                    R::Option(..) | R::Heading { .. } => {}
                }
            }
            if let Some(rect) = clicks.first() {
                let action = parts.iter().find(|(r, _)| r == rect).and_then(|(_, part)| part.button_action().cloned()).unwrap();
                assert!(matches!(&action, UiAction::Control { input: layer_ui::ControlInput::Activate { source, .. } } if source.surface == layer_ui::ControlSurface::ToolPanel as u32), "{command:?}: {action:?}");
                assert!(click_center(&mut host, *rect, revision * 10).ui_actions().eq([&action]), "{command:?}: {action:?}");
            }
        }
    }

    #[test]
    fn a_changed_setting_paints_a_reset_dot_that_size_and_strength_never_get() {
        let (mut s, mut host) = build_host();
        let mut snapshot = Arc::new(snapshot_of(&mut s));
        for (revision, action) in [UiAction::Invoke { command: CommandId::Pen },
            UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.5 },
            UiAction::SetToolSetting { id: "size".into(), value: 40. },
            UiAction::SetToolSetting { id: "flow".into(), value: 0.3 }].into_iter().enumerate() {
            let change = s.dispatch(action).unwrap();
            snapshot = Arc::new(snapshot.publish_session(&mut s, change, 10 + revision as u64));
        }
        host.update_snapshot(snapshot.clone(), 20);
        host.build_scene([1440.0, 2400.0], 1.0, Some(true), 20);
        let resets: Vec<_> = snapshot.tool_panel.numbers().filter_map(|n| n.reset.as_ref().map(|reset| (n.setting.id, reset))).collect();
        assert_eq!(resets.iter().map(|(id, _)| *id).collect::<Vec<_>>(), ["smoothing_strength"]);
        let reset = snapshot.controls.wrap_action(layer_ui::ControlSurface::ToolPanel, resets[0].1.action.clone()).unwrap();
        let dot = host.latest_layout().hits.iter().find_map(|(r, hit)| host.latest_layout().parts
            .with_panel(*hit, |p, part| (p == Panel::ToolSettings && part.button_action() == Some(&reset)).then_some(*r)).flatten())
            .expect("the changed dot is painted as a button");
        assert!(dot.width <= 24.0 && dot.height <= 24.0, "{dot:?}");
        assert!(click_center(&mut host, dot, 300).ui_actions().eq([&reset]));
    }

    #[test]
    fn a_reset_dot_on_a_row_without_pen_dynamics_takes_clicks_instead_of_its_label() {
        let (mut s, mut host) = build_host();
        let mut snapshot = Arc::new(snapshot_of(&mut s));
        for (revision, action) in [
            UiAction::Invoke { command: CommandId::Pen },
            UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.5 },
        ].into_iter().enumerate() {
            let change = s.dispatch(action).unwrap();
            snapshot = Arc::new(snapshot.publish_session(&mut s, change, 10 + revision as u64));
        }
        host.update_snapshot(snapshot.clone(), 20);
        host.build_scene([1440.0, 2400.0], 1.0, Some(true), 20);
        let row = snapshot.tool_panel.numbers()
            .find(|n| n.setting.id == "smoothing_strength")
            .expect("smoothing row");
        assert!(row.setting.details.dynamics.is_empty());
        let raw_reset = row.reset.as_ref().expect("changed smoothing has a reset dot").action.clone();
        let reset = snapshot.controls.wrap_action(layer_ui::ControlSurface::ToolPanel, raw_reset).unwrap();
        let dot = host.latest_layout().hits.iter().find_map(|(r, hit)| host.latest_layout().parts
            .with_panel(*hit, |p, part| (p == Panel::ToolSettings && part.button_action() == Some(&reset)).then_some(*r)).flatten())
            .expect("the reset dot is painted as a button");
        assert!(click_center(&mut host, dot, 300).ui_actions().eq([&reset]));
    }

    #[test]
    fn default_brush_panel_shows_its_key_settings_and_opens_the_brush_editor() {
        let (mut session, mut host) = build_host();
        let original = snapshot_of(&mut session);
        let change = session.dispatch(UiAction::SelectBrush { id: 1 }).unwrap();
        let next = original.publish_session(&mut session, change, 2);
        assert_eq!(next.brush.tool_panel_settings().map(|s| s.id).collect::<Vec<_>>(),
            session.state().tool_panel_settings().map(|s| s.id).collect::<Vec<_>>());
        assert!(next.brush.tool_panel_settings().count() < next.brush.tool_settings.len());
        let edit = next.controls.wrap_action(layer_ui::ControlSurface::ToolPanel, UiAction::Invoke { command: CommandId::EditBrush }).unwrap();
        host.update_snapshot(Arc::new(next), 2);
        host.build_scene([1440.0, 900.0], 1.0, Some(true), 2);
        let rect = host.latest_layout().hits.iter().find_map(|(r, hit)| {
            host.latest_layout().parts.with_panel(*hit, |p, part| (p == Panel::ToolSettings
                && part.button_action() == Some(&edit)).then_some(*r)).flatten()
        }).expect("Edit Brush must be reachable without scrolling past advanced settings");
        assert!(session.state().brush_settings.is_none());
        let opened = click_center(&mut host, rect, 3);
        assert!(opened.ui_actions().eq([&edit]));
        for action in opened.into_ui_actions() { session.dispatch(action).unwrap(); }
        assert!(session.state().brush_settings.is_some());
    }

    #[test]
    fn default_brush_panel_keeps_edit_brush_reachable_on_1400x900_paintbrush() {
        let (mut session, mut host) = build_host();
        let snap = snapshot_of(&mut session);
        let edit = snap.controls.wrap_action(layer_ui::ControlSurface::ToolPanel, UiAction::Invoke { command: CommandId::EditBrush }).unwrap();
        host.update_snapshot(Arc::new(snap), 1);
        host.build_scene([1400.0, 900.0], 1.0, Some(true), 1);
        let rect = host.latest_layout().hits.iter().find_map(|(r, hit)| {
            host.latest_layout().parts.with_panel(*hit, |p, part| (p == Panel::ToolSettings
                && part.button_action() == Some(&edit)).then_some(*r)).flatten()
        }).expect("Edit Brush must remain visible and reachable without scrolling at 1400x900 on default Paintbrush");
        let opened = click_center(&mut host, rect, 2);
        assert!(opened.ui_actions().eq([&edit]));
        for action in opened.into_ui_actions() { session.dispatch(action).unwrap(); }
        assert!(session.state().brush_settings.is_some());
    }

    #[test]
    fn edit_brush_stays_in_the_bottom_right_corner_of_the_tool_panel() {
        let (mut session, mut host) = build_host();
        session.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 }).unwrap();
        for (time, changed) in [(1, false), (2, true)] {
            if changed { session.dispatch(UiAction::SetToolSetting { id: "hardness".into(), value: 0.3 }).unwrap(); }
            let snap = snapshot_of(&mut session);
            let [edit, reset] = [CommandId::EditBrush, CommandId::ResetBrush]
                .map(|command| snap.controls.wrap_action(layer_ui::ControlSurface::ToolPanel, UiAction::Invoke { command }));
            host.update_snapshot(Arc::new(snap), time);
            host.build_scene([1400.0, 900.0], 1.0, Some(true), time);
            let layout = host.latest_layout();
            let parts: Vec<_> = layout.hits.iter().filter_map(|(rect, hit)| layout.parts.with_panel(*hit, |panel, part| {
                (panel == Panel::ToolSettings).then(|| (*rect, part.button_action().cloned()))
            }).flatten()).collect();
            let find = |action: &Option<UiAction>| parts.iter().find(|(_, found)| action.is_some() && found == action).map(|(rect, _)| *rect);
            let edit = find(&edit).unwrap();
            let number = layout.hits.iter().filter_map(|(rect, hit)| layout.parts.with_panel(*hit, |panel, part| {
                (panel == Panel::ToolSettings && matches!(part, PanelPart::NumericReadout { .. })).then_some(*rect)
            }).flatten()).next().unwrap();
            assert!((edit.max_x() - number.max_x()).abs() < 1.0, "{edit:?} ends with the numbers above it {number:?}");
            match find(&reset) {
                Some(reset) => assert!(changed && reset.max_x() < edit.x && reset.y == edit.y, "{reset:?} {edit:?}"),
                None => assert!(!changed, "Reset shows once the brush has changes"),
            }
        }
    }

    #[test]
    fn mounted_picker_dropdown_activates_real_sample_size_and_calibration_omits_source() {
        let (mut session, mut host) = build_host();
        session.dispatch(UiAction::ColorPicker { action: ColorPickerAction::Toggle }).unwrap();
        let snap1 = Arc::new(snapshot_of(&mut session));
        host.update_snapshot(snap1.clone(), 2);
        host.build_scene([1440.0, 900.0], 1.0, Some(true), 2);
        let menus = |host: &WorkspaceHost| host.latest_layout().hits.iter().filter_map(|(_, hit)| {
            host.latest_layout().parts.with_panel(*hit, |p, part| {
                if p == Panel::ToolSettings && let PanelPart::Menu { source: crate::popup::MenuSource::Frozen(_, model), node, .. } = part {
                    Some((*node, model.clone()))
                } else { None }
            }).flatten()
        }).collect::<Vec<_>>();
        let picker = menus(&host);
        assert_eq!(picker.len(), 2);
        let sample_ref = |snap: &UiSnapshot, width| snap.controls.find_action(layer_ui::ControlSurface::ToolPanel, &UiAction::SetColorSampleSize { width });
        let first_width = session.state().color_picker.sample_sizes[0];
        let (node, size) = picker.iter().find(|(_, m)| matches!(&m.sections[0][0].action,
            Some(UiAction::Control { input: layer_ui::ControlInput::Activate { source, .. } }) if sample_ref(&snap1, first_width) == Some(*source))).unwrap();
        assert_eq!(size.sections[0].len(), session.state().color_picker.sample_sizes.len());
        let tree = host.build_accessibility_tree();
        for (id, model) in &picker {
            let button = &tree.nodes.iter().find(|(n, _)| n == id).unwrap().1;
            assert_eq!(button.label(), Some(model.title.as_str()));
            assert_eq!(button.has_popup(), Some(accesskit::HasPopup::Menu));
        }
        let click = |node| accesskit::ActionRequest { action: accesskit::Action::Click,
            target_tree: accesskit::TreeId::ROOT, target_node: node, data: None };
        assert!(host.apply_accessibility_action(click(*node), 3).consumed);
        host.build_scene([1440.0, 900.0], 1.0, Some(true), 4);
        let other = size.sections[0].iter().find(|i| i.selected == Some(false)).unwrap();
        let item = host.build_accessibility_tree().nodes.into_iter()
            .find(|(_, n)| n.label() == Some(other.label.as_str()) && n.supports_action(accesskit::Action::Click)).unwrap().0;
        let selected = host.apply_accessibility_action(click(item), 5);
        assert!(selected.ui_actions().eq([other.action.as_ref().unwrap()]));
        for a in selected.into_ui_actions() { session.dispatch(a).unwrap(); }
        assert_eq!(other.action, snap1.controls.wrap_action(layer_ui::ControlSurface::ToolPanel, UiAction::SetColorSampleSize { width: session.state().color_picker.sample_width }));

        session.dispatch(UiAction::Effect { action: layer_ui::EffectAction::Insert { effect: "white_balance".into() } }).unwrap();
        session.frame(1, 1).unwrap();
        let calibrate = session.state().layer_properties.actions.iter().find(|a| matches!(
            a.action, layer_ui::EffectAction::Calibrate { .. })).unwrap().action.clone();
        session.dispatch(UiAction::Effect { action: calibrate }).unwrap();
        assert!(session.state().color_picker.calibrating);
        let snap2 = Arc::new(snapshot_of(&mut session));
        host.update_snapshot(snap2.clone(), 6);
        host.build_scene([1440.0, 900.0], 1.0, Some(true), 6);
        let calibration = menus(&host);
        assert_eq!(calibration.len(), 1);
        assert!(matches!(&calibration[0].1.sections[0][0].action, Some(UiAction::Control { input: layer_ui::ControlInput::Activate { source, .. } }) if sample_ref(&snap2, first_width) == Some(*source)));

        let node = calibration[0].0;
        host.record_submitted_scene(1);
        host.ack_scene_presented(1);
        let capture = layer_ui::WorkspaceCapture::from_template(&session.state().workspace.layout).unwrap();
        let previous = snap2.controls.surface_revision(layer_ui::ControlSurface::ToolPanel);
        session.adopt_workspace(layer_ui::PreparedWorkspace::new(capture).unwrap()).unwrap();
        let snap3 = Arc::new(snapshot_of(&mut session));
        assert_ne!(previous, snap3.controls.surface_revision(layer_ui::ControlSurface::ToolPanel));
        host.update_snapshot(snap3, 7);
        let focus = host.focused_a11y_node();
        let stale = host.apply_accessibility_action(click(node), 8);
        assert_eq!(host.focused_a11y_node(), focus);
        assert!(!stale.consumed && !stale.popup_changed && host.active_menu_popup().is_none(), "presented menu cannot reopen in the replacement workspace");
    }

    #[test]
    fn mounted_tool_choice_pointer_and_accessibility_use_the_same_live_action() {
        let (mut s, mut host) = build_host();
        s.dispatch(UiAction::Invoke { command: CommandId::TonalSelect }).unwrap();
        host.update_snapshot(Arc::new(snapshot_of(&mut s)), 2);
        host.build_scene([1440.0, 900.0], 1.0, Some(true), 3);
        let tree = host.build_accessibility_tree();
        let (rect, node, action) = host.latest_layout().hits.iter().find_map(|(rect, hit)| {
            host.latest_layout().parts.with_panel(*hit, |panel, part| {
                let PanelPart::Action { key, action } = part else { return None };
                if panel != Panel::ToolSettings { return None; }
                let node = crate::panel_ctx::panel_button_base_node(panel, &PanelPartKey::Action(*key))?;
                let a11y = tree.nodes.iter().find(|(n, _)| *n == node)?.1.clone();
                (a11y.toggled() == Some(ctk::a11y::toggled(true))).then_some((*rect, node, action.clone()))
            }).flatten()
        }).expect("mounted tool settings segmented choice");
        let a11y = &tree.nodes.iter().find(|(n, _)| *n == node).unwrap().1;
        assert_eq!(a11y.bounds(), Some(ctk::a11y::ak_rect(rect)));
        assert_eq!(a11y.role(), accesskit::Role::RadioButton);
        assert!(a11y.supports_action(accesskit::Action::Click) && a11y.supports_action(accesskit::Action::Focus));
        let at = host.apply_accessibility_action(accesskit::ActionRequest {
            action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: node, data: None,
        }, 10);
        assert!(at.ui_actions().eq([&action]));
        assert!(click_center(&mut host, rect, 20).ui_actions().eq([&action]));
    }

    #[test]
    fn keyboard_readout_uses_scrolled_mount_bounds_before_and_after_present() {
        use layer_ui::BrushSettingsAction;
        let (mut session, mut host) = build_host();
        let viewport = [1440.0, 900.0];
        session.dispatch(UiAction::SelectBrush { id: 1 }).unwrap();
        session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
        let hidden: Vec<_> = session.state().tool_settings.iter().filter(|field|
            !session.state().tool_panel_settings().any(|visible| field.id == visible.id)).map(|f| f.id).collect();
        for id in hidden { session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ShowInToolPanel { setting: id.into() } }).unwrap(); }
        session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close }).unwrap();
        host.update_snapshot(Arc::new(snapshot_of(&mut session)), 10);
        host.build_scene(viewport, 1.0, Some(true), 10);
        let node = slider_input_node_id(Panel::ToolSettings, &SliderId::ToolSetting("size"));
        let key = crate::panel_ctx::scroll_keys::TOOL_SETTINGS;
        let offset = host.latest_layout().scroll_bindings.get(&key).unwrap().max_scroll_y.min(8.0);
        assert!(offset > 0.0);
        let caret = |host: &mut WorkspaceHost, time| {
            host.set_focused_a11y_node_keyboard(Some(node));
            assert!(host.key_event(&key_press(KEYSYM_RETURN, ""), time).consumed);
            let ime = host.ime_state();
            assert!(ime.enabled);
            assert!(host.key_event(&key_press(KEYSYM_ESCAPE, ""), time + 1).consumed);
            ime.cursor_rect.y
        };
        let y = caret(&mut host, 20);
        host.sync_scroll_offset(key, offset);
        assert_eq!(host.scroll_offset(key), offset);
        assert!((caret(&mut host, 30) - (y - offset)).abs() < 0.1);
        host.build_scene(viewport, 1.0, Some(true), 40);
        host.record_submitted_scene(7);
        host.ack_scene_presented(7);
        assert!((caret(&mut host, 50) - (y - offset)).abs() < 0.1);
    }

    #[test]
    fn numeric_readout_click_owns_focus_expression_commit_escape_ime_and_cursor_hover() {
        let (mut s, mut host) = build_host();
        let initial = s.state().tool_settings.iter().find(|ts| ts.id == "size").unwrap().value;
        assert!((initial - 48.0).abs() > 1.0);
        host.focus_canvas(0);
        assert_eq!(host.focused_a11y_node(), Some(DRAWING_CANVAS_NODE_ID));

        let readout_r = find_readout_rect(&host, "size");
        let expected_node = slider_input_node_id(Panel::ToolSettings, &SliderId::ToolSetting("size"));

        let up = click_center(&mut host, readout_r, 100);
        assert!(up.consumed && up.ime_changed);
        assert_eq!(host.focused_a11y_node(), Some(expected_node));
        assert!(host.ime_state().enabled);
        assert!(!host.has_active_drag());
        assert!(host.control_takes_key(&key_press(0x0032, "2")));

        host.build_scene([1440.0, 900.0], 1.0, Some(true), 200);
        assert_eq!(find_readout_rect(&host, "size").width, 68.0);
        let hover = host.pointer_hover(Some([readout_r.x + 10.0, readout_r.y + 10.0]), 250);
        let _ = hover;
        assert_eq!(host.desired_cursor(), CursorIcon::Text);

        for (sym, ch) in [(0x0032, "2"), (0x0034, "4"), (0x0020, " "), (0x002a, "*"), (0x0020, " "), (0x0032, "2")] {
            let typed = host.key_event(&key_press(sym, ch), 300);
            assert!(typed.consumed && typed.ime_changed);
        }
        let commit = host.key_event(&key_press(KEYSYM_RETURN, ""), 400);
        assert!(commit.consumed && commit.ime_changed);
        assert_eq!(host.focused_a11y_node(), Some(DRAWING_CANVAS_NODE_ID));
        assert!(!host.ime_state().enabled);
        assert!(commit.ui_actions().any(|a| matches!(
            a,
            UiAction::Control { input: layer_ui::ControlInput::Activate { action, .. } }
                if matches!(action.as_ref(), UiAction::SetToolSetting { value: v, .. } if (*v - 48.0).abs() < 1e-3)
        )));

        for action in commit.into_ui_actions() { s.dispatch(action).unwrap(); }
        assert_eq!(s.state().tool_settings.iter().find(|ts| ts.id == "size").unwrap().value, 48.0);
        let up2 = click_center(&mut host, readout_r, 500);
        assert!(up2.consumed && host.ime_state().enabled);
        assert!(host.key_event(&key_press(0x0039, "9"), 510).consumed);
        assert!(host.key_event(&key_press(0x0039, "9"), 520).consumed);
        let esc = host.key_event(&key_press(KEYSYM_ESCAPE, ""), 530);
        assert!(esc.consumed && esc.ime_changed);
        assert_eq!(host.focused_a11y_node(), Some(DRAWING_CANVAS_NODE_ID));
        assert!(!host.ime_state().enabled);
        assert!(esc.ui_actions().next().is_none(), "unfinished text Escape does not write the old value");
        assert_eq!(s.state().tool_settings.iter().find(|ts| ts.id == "size").unwrap().value, 48.0);

        let up3 = click_center(&mut host, readout_r, 600);
        assert!(up3.consumed && host.ime_state().enabled);
        let pre = host.ime_event(
            &ImeEvent { preedit: Some("77".to_owned()), preedit_cursor: Some((0, 2)), ..ImeEvent::default() },
            610,
        );
        assert!(pre.consumed && pre.ime_changed && host.ime_state().composing);
        let esc_pre = host.key_event(&key_press(KEYSYM_ESCAPE, ""), 620);
        assert!(esc_pre.consumed && host.ime_state().enabled && !host.ime_state().composing);
        let ime_commit = host.ime_event(&ImeEvent { commit: Some("36".to_owned()), ..ImeEvent::default() }, 630);
        assert!(ime_commit.consumed && ime_commit.ime_changed);
        let done = host.key_event(&key_press(KEYSYM_RETURN, ""), 640);
        assert!(done.consumed && !host.ime_state().enabled);
        assert!(done.ui_actions().any(|a| matches!(
            a,
            UiAction::Control { input: layer_ui::ControlInput::Activate { action, .. } }
                if matches!(action.as_ref(), UiAction::SetToolSetting { value: v, .. } if (*v - 36.0).abs() < 1e-3)
        )));
        for action in done.into_ui_actions() { s.dispatch(action).unwrap(); }
        assert_eq!(s.state().tool_settings.iter().find(|ts| ts.id == "size").unwrap().value, 36.0);
    }

    #[test]
    fn numeric_scrub_keeps_contact_and_resolves_cursor_at_the_pointer_on_the_presented_frame() {
        let (mut session, mut host) = build_host();
        let viewport = [1440.0, 900.0];
        let readout = find_readout_rect(&host, "size");
        let inside = [readout.x + readout.width / 2.0, readout.y + readout.height / 2.0];
        let outside = [inside[0], readout.y - 3.0];
        host.record_submitted_scene(7);
        host.ack_scene_presented(7);
        let mouse = |phase, pos, t| PointerEvent::mouse(MouseButton::Primary, phase, pos, viewport, t);
        let origin = session.state().brush.diameter;
        host.dispatch_pointer_for_scene(mouse(PointerPhase::Down, inside, 10), 7, None);
        assert!(host.has_pointer_capture());
        assert_eq!(host.desired_cursor(), CursorIcon::NsResize);
        let moved = host.dispatch_pointer_for_scene(mouse(PointerPhase::Move, outside, 11), 7, None);
        assert!(host.has_pointer_capture() && moved.cursor_changed);
        for a in moved.into_ui_actions() { session.dispatch(a).unwrap(); }
        assert!(session.state().brush.diameter > origin);
        assert_eq!(host.desired_cursor(), CursorIcon::Default);
        let src = ctk::PointerSource::Mouse { button: MouseButton::Primary };
        host.presented_hover(Some((inside, src, Default::default())), 12);
        assert_eq!(host.desired_cursor(), CursorIcon::NsResize);
        host.presented_hover(Some((outside, src, Default::default())), 13);
        assert_eq!(host.desired_cursor(), CursorIcon::Default);
        let up = host.dispatch_pointer_for_scene(mouse(PointerPhase::Up, outside, 14), 7, None);
        assert!(up.consumed && !host.has_pointer_capture());
    }

    #[test]
    fn held_size_slider_matches_native_precision_without_changing_immediate_drag() {
        let (mut s, mut host) = build_host();
        s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 18.0 }).unwrap();
        host.update_snapshot(Arc::new(snapshot_of(&mut s)), 2);
        host.build_scene([1440.0, 900.0], 1.0, Some(true), 2);
        let readout = find_readout_rect(&host, "size");
        let font = layer_ui_kit::CapyTheme::dark_default().metrics.typography.body;
        let style = ctk_scene::TextStyle::new(font.size).with_weight(font.weight).with_tabular_nums(true);
        let text_width = ctk::with_shared_measurer(|m| m.measure(ctk_scene::TextMeasureRequest::new("18 px", style)).width);
        assert_eq!(readout.width, (text_width + 2.0 * ctk::widget::number_field::READOUT_PAD_X).ceil());
        let track = host.latest_layout().hits.iter().find_map(|(rect, hit)| {
            host.latest_layout().parts.with_panel(*hit, |p, part| match part {
                PanelPart::Slider { id: SliderId::ToolSetting("size"), track_offset, .. }
                    if p == Panel::ToolSettings => Some(track_offset.translate(rect.x, rect.y)),
                _ => None,
            }).flatten()
        }).expect("painted size track");
        let pos = [track.x + track.width * 0.5, track.y + track.height * 0.5];
        let next = [pos[0] + track.width * 0.2, pos[1]];
        let numeric = s.state().tool_settings.iter().find(|ts| ts.id == "size").unwrap().numeric.clone();
        let direct_fill = 0.5 + ((next[0] - track.x).floor() - (pos[0] - track.x).floor()) / track.width;
        let direct_value = numeric.resolve_position(84.0, direct_fill) as f32;
        host.pointer_hover(Some(pos), 3);
        assert_eq!(host.desired_cursor(), CursorIcon::Default);
        let mut send = |phase, point, now| {
            let out = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, phase, point, [1440.0, 900.0], now));
            for action in out.into_ui_actions() { s.dispatch(action).unwrap(); }
            s.state().tool_settings.iter().find(|ts| ts.id == "size").unwrap().value
        };
        assert_eq!(send(PointerPhase::Down, pos, 1_000_000), 84.0);
        assert_eq!(send(PointerPhase::Move, next, 600_000_000), 116.0);
        assert_eq!(send(PointerPhase::Up, next, 610_000_000), 116.0);
        assert_eq!(send(PointerPhase::Down, pos, 700_000_000), 84.0);
        assert_eq!(send(PointerPhase::Move, next, 710_000_000), direct_value);
        assert!(direct_value > 116.0);
        let escaped = host.key_event(&key_press(ctk::text_edit::KEYSYM_ESCAPE, ""), 720_000_000);
        assert!(escaped.consumed);
        for action in escaped.into_ui_actions() { s.dispatch(action).unwrap(); }
        assert_eq!(s.state().brush.diameter, 116.0, "Escape restores the value before the new gesture");
    }

    #[test]
    fn wheel_over_numeric_readout_steps_value_and_a11y_readout_bounds_match_rendered_box() {
        let (s, mut host) = build_host();
        let initial = s.state().tool_settings.iter().find(|ts| ts.id == "size").unwrap().value;
        let readout_r = find_readout_rect(&host, "size");

        let tree = host.build_accessibility_tree();
        let by_aid = |aid: &str| {
            tree.nodes.iter().find(|(_, n)| n.author_id() == Some(aid)).map(|(_, n)| n.bounds().unwrap()).unwrap()
        };
        let input_b = by_aid("tool-setting-size");
        let slider_b = by_aid("tool-setting-size-slider");
        assert!((input_b.x0 as f32 - readout_r.x).abs() < 0.5);
        assert!((input_b.y0 as f32 - readout_r.y).abs() < 0.5);
        assert!(((input_b.x1 - input_b.x0) as f32 - readout_r.width).abs() < 0.5);
        assert!(((input_b.y1 - input_b.y0) as f32 - readout_r.height).abs() < 0.5);
        assert!(slider_b.x1 <= input_b.x0, "track a11y {:?} must not overlap readout {:?}", slider_b, input_b);

        let w1 = host.scroll_event([readout_r.x + readout_r.width * 0.5, readout_r.y + readout_r.height * 0.5], [0.0, -1.0], 700);
        assert!(w1.consumed);
        let stepped1 = w1.into_ui_actions().find_map(|a| match a {
            UiAction::Control { input: layer_ui::ControlInput::Activate { action, .. } } => match action.as_ref() {
                UiAction::SetToolSetting { value: v, .. } => Some(*v),
                _ => None,
            },
            UiAction::SetToolSetting { id, value: v } if id == "size" => Some(v),
            _ => None,
        }).expect("wheel on readout emits value");
        assert!(stepped1 > initial);

    }

    #[test]
    fn typed_brush_size_above_slider_max_in_tool_panel_and_slider_keeps_2048_end() {
        let (mut s, mut host) = build_host();
        for (text, expected, t) in [("6400", 6400.0, 100u64), ("15000", 10_000.0, 200u64)] {
            let readout = find_readout_rect(&host, "size");
            let up = click_center(&mut host, readout, t);
            assert!(up.consumed && host.ime_state().enabled);
            for (i, ch) in text.chars().enumerate() {
                let mut buf = [0u8; 4];
                let s_ch = ch.encode_utf8(&mut buf);
                assert!(host.key_event(&key_press(ch as u32, s_ch), t + 10 + i as u64).consumed);
            }
            let done = host.key_event(&key_press(KEYSYM_RETURN, ""), t + 50);
            assert!(done.consumed && !host.ime_state().enabled);
            for action in done.into_ui_actions() { s.dispatch(action).unwrap(); }
            host.update_snapshot(Arc::new(snapshot_of(&mut s)), t + 60);
            host.build_scene([1440.0, 900.0], 1.0, Some(true), t + 60);
            assert_eq!(s.state().brush.diameter, expected);
        }

        let track = host.latest_layout().hits.iter().find_map(|(rect, hit)| {
            host.latest_layout().parts.with_panel(*hit, |p, part| match part {
                PanelPart::Slider { id: SliderId::ToolSetting("size"), track_offset, .. }
                    if p == Panel::ToolSettings => Some(track_offset.translate(rect.x, rect.y)),
                _ => None,
            }).flatten()
        }).unwrap();
        let y = track.y + track.height * 0.5;
        let viewport = [1440.0, 900.0];
        let drag = [
            host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [track.x + track.width * 0.5, y], viewport, 300)),
            host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [track.max_x() + 40.0, y], viewport, 310)),
            host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [track.max_x() + 40.0, y], viewport, 320)),
        ];
        for out in drag {
            for action in out.into_ui_actions() { s.dispatch(action).unwrap(); }
        }
        assert_eq!(s.state().brush.diameter, 2048.0);
    }

    #[test]
    fn a_level_a_brush_cannot_use_says_why_and_takes_no_press_in_the_brush_editor() {
        use crate::{brush_settings::BrushItem, dialogs::DialogItem, overlays::OverlayPart};
        use layer_ui_kit::components::form::{FormPart, FormTarget};
        let (mut s, mut host) = build_host();
        s.dispatch(UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::LeanOilWash as u32 }).unwrap();
        s.dispatch(UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::Open }).unwrap();
        let snap = Arc::new(snapshot_of(&mut s));
        host.update_snapshot(snap.clone(), 1);
        host.build_scene([1440.0, 1200.0], 1.0, Some(true), 1);
        for (index, tip, presses) in [(0, "None", true), (1, "Weak", true), (2, "This brush can only use None and Weak", false), (3, "This brush can only use None and Weak", false)] {
            let option = FormPart { item: DialogItem::Brush(BrushItem::Choice("anti_aliasing")), target: FormTarget::Option(index) };
            let (rect, hit) = host.latest_layout().hits.iter().find_map(|(rect, hit)| host.latest_layout().parts
                .with_overlay(*hit, |part| matches!(part, OverlayPart::Form(part) if *part == option)).filter(|found| *found).map(|_| (*rect, *hit))).unwrap();
            let shown = crate::targets::tooltip_for(&host.latest_layout().parts, Some(&snap), hit, &snap.settings.localization, false);
            assert_eq!(shown.map(|shown| shown.text).as_deref(), Some(tip));
            let center = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
            let chosen = [PointerPhase::Down, PointerPhase::Up].map(|phase| host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, phase, center, [1440.0, 1200.0], 100))
                .into_ui_actions().any(|action| matches!(action, UiAction::Control { .. })));
            assert_eq!(chosen.contains(&true), presses, "{tip}");
        }
    }

    #[test]
    fn color_mixing_bar_selects_tips_and_resets_in_side_panel_and_brush_editor() {
        use crate::brush_settings::BrushItem;
        use crate::dialogs::DialogItem;
        use crate::overlays::OverlayPart;
        use layer_core::DefaultBrushPreset;
        use layer_ui::{BrushSettingsAction, BrushSettingsSection};
        use layer_ui_kit::components::form::{FormPart, FormTarget};

        let (mut s, mut host) = build_host();
        let mut rev = 10u64;
        let mut snap = Arc::new(snapshot_of(&mut s));
        let dispatch_sync = |s: &mut layer_ui::UiSession<_>, host: &mut WorkspaceHost, snap: &mut Arc<UiSnapshot>, rev: &mut u64, actions: Vec<UiAction>| {
            for action in actions {
                *rev += 1;
                let change = s.dispatch(action).unwrap();
                *snap = Arc::new(snap.publish_session(s, change, *rev));
            }
            host.update_snapshot(snap.clone(), *rev);
            host.build_scene([1440.0, 1200.0], 1.0, Some(true), *rev);
        };

        dispatch_sync(&mut s, &mut host, &mut snap, &mut rev, vec![UiAction::SelectBrush { id: DefaultBrushPreset::WetRound as u32 }]);

        let expected = [
            (CommandId::ColorMixPaint, "Pigment (Kubelka–Munk)"),
            (CommandId::ColorMixOklab, "Oklab"),
            (CommandId::ColorMixLinear, "Linear light"),
            (CommandId::ColorMixClassic, "Gamma-encoded RGB"),
        ];
        let mut rects = Vec::new();
        for (command, label) in expected {
            let action = snap.controls.wrap_action(layer_ui::ControlSurface::ToolPanel, UiAction::Invoke { command }).unwrap();
            let (rect, hit) = host.latest_layout().hits.iter().find_map(|(r, hit)| {
                host.latest_layout().parts.with_panel(*hit, |p, part| {
                    (p == Panel::ToolSettings && part.button_action() == Some(&action)).then_some((*r, *hit))
                }).flatten()
            }).unwrap_or_else(|| panic!("side panel button missing for {command:?}"));
            let tip = crate::targets::tooltip_for(&host.latest_layout().parts, Some(&snap), hit, &snap.settings.localization, false)
                .map(|t| t.text);
            assert_eq!(tip.as_deref(), Some(label), "{command:?} side panel tooltip");
            rects.push(rect);
        }
        let tree = host.build_accessibility_tree();
        for (index, (_, label)) in expected.iter().enumerate() {
            let node = tree.nodes.iter().find(|(_, n)| n.role() == accesskit::Role::RadioButton && n.label() == Some(*label))
                .map(|(_, n)| n).unwrap_or_else(|| panic!("radio node missing for {label}"));
            let want = if index == 0 { accesskit::Toggled::True } else { accesskit::Toggled::False };
            assert_eq!(node.toggled(), Some(want), "{label} initial toggled state");
        }

        let actions: Vec<_> = click_center(&mut host, rects[3], 100).into_ui_actions().collect();
        dispatch_sync(&mut s, &mut host, &mut snap, &mut rev, actions);
        let reset = snap.tool_panel.rows.iter().find_map(|row| match row {
            layer_ui::ToolPanelRow::Segmented { id: "color-mixing", reset, .. } => reset.clone(),
            _ => None,
        }).expect("changed mixing bar shows reset dot");
        assert_eq!(reset.tooltip.as_ref(), "Default: Pigment (Kubelka–Munk). Click to reset.");
        let expected_reset = snap.controls.wrap_action(layer_ui::ControlSurface::ToolPanel, reset.action.clone()).unwrap();
        let dot = host.latest_layout().hits.iter().find_map(|(r, hit)| {
            host.latest_layout().parts.with_panel(*hit, |p, part| {
                (p == Panel::ToolSettings && part.button_action() == Some(&expected_reset)).then_some(*r)
            }).flatten()
        }).expect("side panel reset dot painted");
        assert!(!dot.is_empty());

        dispatch_sync(&mut s, &mut host, &mut snap, &mut rev, vec![
            UiAction::BrushSettings { action: BrushSettingsAction::Open },
            UiAction::BrushSettings { action: BrushSettingsAction::Section { section: BrushSettingsSection::Mixing } },
        ]);
        let view = snap.brush_settings.as_deref().expect("brush settings open");
        let choice = view.choice_or_order("color_mixing").expect("color_mixing in Mixing");
        assert!(choice.note.contains("transfer curve"), "{}", choice.note);
        for (index, (_, label)) in expected.iter().enumerate() {
            let form_part = FormPart { item: DialogItem::Brush(BrushItem::Choice("color_mixing")), target: FormTarget::Option(index) };
            let hit = host.latest_layout().hits.iter().find_map(|(_, h)| {
                host.latest_layout().parts.with_overlay(*h, |part| matches!(part, OverlayPart::Form(p) if *p == form_part)).filter(|&ok| ok).map(|_| *h)
            }).unwrap_or_else(|| panic!("editor option {index} painted"));
            let tip = crate::targets::tooltip_for(&host.latest_layout().parts, Some(&snap), hit, &snap.settings.localization, false)
                .map(|t| t.text);
            assert_eq!(tip.as_deref(), Some(*label));
        }

        let reset_part = FormPart { item: DialogItem::Brush(BrushItem::Choice("color_mixing")), target: FormTarget::Reset };
        let editor_reset = host.latest_layout().hits.iter().find_map(|(r, h)| {
            host.latest_layout().parts.with_overlay(*h, |part| matches!(part, OverlayPart::Form(p) if *p == reset_part)).filter(|&ok| ok).map(|_| *r)
        }).expect("editor reset dot painted");
        let pos = [editor_reset.x + editor_reset.width * 0.5, editor_reset.y + editor_reset.height * 0.5];
        let mut actions: Vec<_> = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pos, [1440.0, 1200.0], 200))
            .into_ui_actions().collect();
        actions.extend(host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, pos, [1440.0, 1200.0], 201))
            .into_ui_actions());
        let reset_ref = snap.controls.find_action(layer_ui::ControlSurface::BrushSettings, &UiAction::ResetToolSetting { id: "color_mixing".into() });
        assert!(actions.iter().any(|a| matches!(a, UiAction::Control { input: layer_ui::ControlInput::Activate { source, .. } } if Some(*source) == reset_ref)), "{actions:?}");
        dispatch_sync(&mut s, &mut host, &mut snap, &mut rev, actions);
        let view = snap.brush_settings.as_deref().unwrap();
        let choice = view.choice_or_order("color_mixing").unwrap();
        assert!(!choice.changed);
        assert!(choice.note.contains("real pigment"), "{}", choice.note);
        assert!(snap.tool_panel.rows.iter().any(|row| matches!(row,
            layer_ui::ToolPanelRow::Segmented { id: "color-mixing", reset: None, items, .. } if items[0].selected)));
    }

    fn sketch_host(viewport: [f32; 2]) -> (Box<UiSession<TestRenderer>>, Box<WorkspaceHost>, Arc<UiSnapshot>, u64) {
        sketch_host_on(Platform::Gtk, viewport)
    }

    fn sketch_host_on(platform: Platform, viewport: [f32; 2]) -> (Box<UiSession<TestRenderer>>, Box<WorkspaceHost>, Arc<UiSnapshot>, u64) {
        let mut s = Box::new(UiSession::blank_localized(
            TestRenderer,
            viewport.map(|v| v as u32),
            platform,
            Localizer::shared(UiLanguage::English),
        ).unwrap());
        let layout = layer_ui::WorkspacePreset::Painter.layout(platform);
        let capture = layer_ui::WorkspaceCapture::from_template(&layout).unwrap();
        s.adopt_workspace(layer_ui::PreparedWorkspace::new(capture).unwrap()).unwrap();
        let _ = s.finish_workspace_startup();
        s.set_host_attention(true);
        let mut host = Box::new(WorkspaceHost::with_platform(platform));
        host.set_accessibility_active(true);
        let snap = Arc::new(snapshot_of(&mut s));
        host.update_snapshot(snap.clone(), 1);
        let _ = host.build_scene(viewport, 1.0, Some(true), 1);
        (s, host, snap, 10)
    }

    fn sync_sketch(
        s: &mut UiSession<TestRenderer>,
        host: &mut WorkspaceHost,
        snap: &mut Arc<UiSnapshot>,
        rev: &mut u64,
        viewport: [f32; 2],
        actions: impl IntoIterator<Item = UiAction>,
    ) {
        for action in actions {
            *rev += 1;
            let change = s.dispatch(action).unwrap();
            *snap = Arc::new(snap.publish_session(s, change, *rev));
        }
        host.update_snapshot(snap.clone(), *rev);
        for _ in 0..3 {
            *rev += 1;
            let built = host.build_scene(viewport, 1.0, Some(true), *rev);
            if built.actions.is_empty() {
                break;
            }
            for action in built.actions {
                *rev += 1;
                let change = s.dispatch(action).unwrap();
                *snap = Arc::new(snap.publish_session(s, change, *rev));
            }
            host.update_snapshot(snap.clone(), *rev);
        }
    }

    fn sync_sketch_at(
        s: &mut UiSession<TestRenderer>,
        host: &mut WorkspaceHost,
        snap: &mut Arc<UiSnapshot>,
        t_ns: &mut u64,
        viewport: [f32; 2],
        actions: Vec<UiAction>,
    ) {
        for action in actions {
            let seq = host.next_action_seq();
            let change = s.dispatch(action).unwrap();
            *snap = Arc::new(snap.publish_session(s, change, seq));
        }
        host.update_snapshot(snap.clone(), *t_ns);
        for _ in 0..3 {
            *t_ns += 1_000_000;
            let built = host.build_scene(viewport, 1.0, Some(true), *t_ns);
            if built.actions.is_empty() {
                break;
            }
            for action in built.actions {
                let seq = host.next_action_seq();
                let change = s.dispatch(action).unwrap();
                *snap = Arc::new(snap.publish_session(s, change, seq));
            }
            host.update_snapshot(snap.clone(), *t_ns);
        }
    }

    fn settings_bar_gap(snap: &UiSnapshot, bar: Rect) -> [f32; 2] {
        let fit = snap.settings_bar_fit.as_ref().as_ref().expect("settings_bar_fit");
        [bar.x + fit.items[0].bounds.x + fit.items[0].bounds.width + 1.0, bar.y + bar.height * 0.5]
    }

    fn shown_settings_bar(host: &mut WorkspaceHost, snap: &UiSnapshot, viewport: [f32; 2], t_ns: u64, vacated: [f32; 2]) -> Rect {
        let laid = snap.bar_presentation(layer_ui::CanvasBarSlot::Settings).and_then(|p| p.layout)
            .map(|layout| layer_ui_kit::bounds_to_rect(layout.bounds)).expect("settings bar layout");
        let scene = host.build_scene(viewport, 1.0, Some(true), t_ns).scene;
        let glass = scene.display_list.commands.iter().find_map(|cmd| match cmd {
            ctk_scene::DrawCmd::GlassPanel { rect, .. } | ctk_scene::DrawCmd::GlassPath { rect, .. } if *rect == laid => {
                Some(cmd.world_bounds(&scene.transforms))
            }
            _ => None,
        }).expect("settings bar glass");
        let (_, read) = a11y_bounds(host, "settings-bar").expect("settings bar");
        let near = |rect: [f32; 4]| rect.iter().zip(glass.to_array()).all(|(a, b)| (a - b).abs() < 1e-3);
        assert!(near(read.to_array()), "AccessKit reads the drawn bar: {read:?} vs {glass:?}");
        let [under, old] = host.hit_probe(&[settings_bar_gap(snap, glass), vacated]).try_into().unwrap();
        let pressed = under.as_deref().filter(|hit| hit.starts_with("Panel(SettingsBar")).and_then(|hit| hit.rsplit_once('['))
            .and_then(|(_, rect)| rect.trim_end_matches(']').split(", ").map(|v| v.parse().ok()).collect::<Option<Vec<f32>>>());
        assert!(pressed.and_then(|rect| rect.try_into().ok()).is_some_and(near), "pressing the drawn bar presses the bar: {under:?} vs {glass:?}");
        assert!(old.as_deref().is_none_or(|hit| !hit.starts_with("Panel(SettingsBar")), "pressing where the bar was misses it: {old:?}");
        glass
    }

    fn a11y_bounds(host: &mut WorkspaceHost, author_id: &str) -> Option<(accesskit::NodeId, Rect)> {
        let tree = host.build_accessibility_tree();
        tree.nodes.iter().find_map(|(id, node)| {
            (node.author_id() == Some(author_id)).then(|| {
                let b = node.bounds()?;
                Some((*id, Rect::new(b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32)))
            }).flatten()
        })
    }

    #[test]
    fn settings_bar_no_blink_controls_wrapping_zen_and_rebuild_parity() {
        let _font_lock = crate::tests::lock_font_epoch();
        let viewport = [1280.0, 800.0];
        let (mut s, mut host, mut snap, mut rev) = sketch_host(viewport);

        let switches = [
            UiAction::Invoke { command: CommandId::Fill },
            UiAction::Layer { action: layer_ui::LayerAction::Tool { tool: layer_ui::LayerCanvasTool::Gradient { shape: layer_core::GradientShape::Linear } } },
            UiAction::Layer { action: layer_ui::LayerAction::Tool { tool: layer_ui::LayerCanvasTool::Figure { shape: layer_ui::FigureShape::Rectangle, paint: layer_ui::FigurePaint::Both } } },
            UiAction::Layer { action: layer_ui::LayerAction::Tool { tool: layer_ui::LayerCanvasTool::Figure { shape: layer_ui::FigureShape::Polygon, paint: layer_ui::FigurePaint::Both } } },
            UiAction::Layer { action: layer_ui::LayerAction::Tool { tool: layer_ui::LayerCanvasTool::Ruler { kind: layer_ui::RulerKind::Straight } } },
            UiAction::Invoke { command: CommandId::NewVectorLayer },
            UiAction::Invoke { command: CommandId::Eraser },
            UiAction::Invoke { command: CommandId::Fill },
        ];
        for action in switches {
            rev += 1;
            let change = s.dispatch(action).unwrap();
            snap = Arc::new(snap.publish_session(&mut s, change, rev));
            host.update_snapshot(snap.clone(), rev);
            rev += 1;
            let pending = host.build_scene(viewport, 1.0, Some(true), rev);
            if s.state().settings_bar.is_some() {
                let pending_tree = host.build_accessibility_tree();
                assert!(pending_tree.nodes.iter().any(|(id, _)| *id == crate::a11y::SETTINGS_BAR_NODE_ID), "no blink on pending frame");
            }
            for measure in pending.actions {
                rev += 1;
                let c = s.dispatch(measure).unwrap();
                snap = Arc::new(snap.publish_session(&mut s, c, rev));
            }
            host.update_snapshot(snap.clone(), rev);
            rev += 1;
            let _ = host.build_scene(viewport, 1.0, Some(true), rev);
            if s.state().settings_bar.is_some() {
                let settled = host.build_accessibility_tree();
                assert!(settled.nodes.iter().any(|(id, _)| *id == crate::a11y::SETTINGS_BAR_NODE_ID));
            }
        }

        let (_, bar_rect) = a11y_bounds(&mut host, "settings-bar").expect("settings bar mounted");
        assert!((bar_rect.height - 36.0).abs() < 0.5);
        let (_, more_rect) = a11y_bounds(&mut host, "settings-bar-more").expect("more button");
        assert!((more_rect.height - 36.0).abs() < 0.5);
        let tol_rect = host.latest_layout().hits.iter().find_map(|(r, hit)| {
            host.latest_layout().parts.with_panel(*hit, |_, part| match part {
                PanelPart::Slider { id: SliderId::ToolSetting("tolerance"), .. } => Some(*r),
                _ => None,
            }).flatten()
        }).expect("tolerance bar slider");
        assert!((tol_rect.height - 26.0).abs() < 0.5);
        assert!((tol_rect.y - bar_rect.y - 5.0).abs() < 0.5);

        let tol_ref = snap.controls.find_action(layer_ui::ControlSurface::SettingsBar, &UiAction::SetToolSetting { id: "tolerance".into(), value: 0.0 });
        let y = tol_rect.y + tol_rect.height * 0.5;
        let down = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [tol_rect.x + 12.0, y], viewport, 100));
        assert!(down.ui_actions().any(|a| matches!(a, UiAction::Control { input: layer_ui::ControlInput::Down { source, .. } } if Some(*source) == tol_ref)));
        let mut bar_builds = 0usize;
        for step in 1..=5 {
            let x = tol_rect.x + 12.0 + step as f32 * 10.0;
            let mv = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [x, y], viewport, 100 + step * 16));
            let acts: Vec<_> = mv.into_ui_actions().collect();
            assert!(!acts.is_empty());
            for a in acts {
                rev += 1;
                let c = s.dispatch(a).unwrap();
                snap = Arc::new(snap.publish_session(&mut s, c, rev));
            }
            host.update_snapshot(snap.clone(), rev);
            let (built, mounted) = crate::tests::capture_mounted_builds(|| host.build_scene(viewport, 1.0, Some(true), rev + 1));
            assert!(!built.actions.iter().any(|a| matches!(a, UiAction::MeasureCanvasBar { .. })), "no remeasure during drag");
            bar_builds += mounted.len();
        }
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [tol_rect.x + 62.0, y], viewport, 200));

        let (mut ps, mut phost) = build_host();
        let mut psnap = Arc::new(snapshot_of(&mut ps));
        let mut prev = 20u64;
        let c = ps.dispatch(UiAction::Invoke { command: CommandId::Fill }).unwrap();
        psnap = Arc::new(psnap.publish_session(&mut ps, c, prev));
        phost.update_snapshot(psnap.clone(), prev);
        let _ = phost.build_scene([1440.0, 1200.0], 1.0, Some(true), prev);
        let ptol = phost.latest_layout().hits.iter().find_map(|(r, hit)| {
            phost.latest_layout().parts.with_panel(*hit, |p, part| match part {
                PanelPart::Slider { id: SliderId::ToolSetting("tolerance"), .. } if p == Panel::ToolSettings => Some(*r),
                _ => None,
            }).flatten()
        }).expect("panel tolerance slider");
        let py = ptol.y + ptol.height * 0.5;
        let _ = phost.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [ptol.x + 12.0, py], [1440.0, 1200.0], 100));
        let mut panel_builds = 0usize;
        for step in 1..=5 {
            let x = ptol.x + 12.0 + step as f32 * 10.0;
            let mv = phost.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [x, py], [1440.0, 1200.0], 100 + step * 16));
            for a in mv.into_ui_actions() {
                prev += 1;
                let c = ps.dispatch(a).unwrap();
                psnap = Arc::new(psnap.publish_session(&mut ps, c, prev));
            }
            phost.update_snapshot(psnap.clone(), prev);
            let (_, mounted) = crate::tests::capture_mounted_builds(|| phost.build_scene([1440.0, 1200.0], 1.0, Some(true), prev + 1));
            panel_builds += mounted.len();
        }
        assert!(bar_builds <= panel_builds, "bar drag builds ({bar_builds}) must not exceed panel drag builds ({panel_builds})");

        let (_, gaps_rect) = a11y_bounds(&mut host, "settings-bar-close-gaps").expect("close-gaps toggle tile");
        assert!((gaps_rect.width - 36.0).abs() < 0.5 && (gaps_rect.height - 36.0).abs() < 0.5);
        let gaps_off_ref = snap.controls.find_action(layer_ui::ControlSurface::SettingsBar, &UiAction::Invoke { command: CommandId::CloseGapsOff });
        let toggle_off = click_center(&mut host, gaps_rect, 290);
        assert!(host.active_menu_popup().is_none(), "close-gaps on bar toggles instead of opening a menu");
        assert!(toggle_off.ui_actions().any(|a| matches!(a, UiAction::Control { input: layer_ui::ControlInput::Activate { source, .. } } if Some(*source) == gaps_off_ref)));
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, toggle_off.into_ui_actions());
        let gaps_on_ref = snap.controls.find_action(layer_ui::ControlSurface::SettingsBar, &UiAction::Invoke { command: CommandId::CloseGapsAuto });
        let toggle_on = click_center(&mut host, gaps_rect, 1_000_000_295);
        assert!(toggle_on.ui_actions().any(|a| matches!(a, UiAction::Control { input: layer_ui::ControlInput::Activate { source, .. } } if Some(*source) == gaps_on_ref)));
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, toggle_on.into_ui_actions());

        let (source_node, source_rect) = a11y_bounds(&mut host, "settings-bar-selection-source").expect("selection-source menu");
        let open_menu = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [source_rect.x + 10.0, source_rect.y + 10.0], viewport, 1_000_000_300));
        assert!(open_menu.popup_changed && host.active_menu_popup().is_some());
        let a11y_menu = host.apply_accessibility_action(accesskit::ActionRequest {
            action: accesskit::Action::Click,
            target_tree: accesskit::TreeId::ROOT,
            target_node: source_node,
            data: None,
        }, 1_000_000_310);
        assert!(a11y_menu.popup_changed || host.active_menu_popup().is_some());

        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, [
            UiAction::Layer { action: layer_ui::LayerAction::Tool { tool: layer_ui::LayerCanvasTool::Figure { shape: layer_ui::FigureShape::Star, paint: layer_ui::FigurePaint::Both } } },
        ]);
        assert!(host.active_menu_popup().is_none(), "switching tools closes bar menu via menu_is_live");
        for i in 0..3 {
            let (_, mode_r) = a11y_bounds(&mut host, &format!("settings-bar-figure-mode-{i}")).expect("icon-only mode tile");
            assert!((mode_r.width - 36.0).abs() < 0.5 && (mode_r.height - 36.0).abs() < 0.5);
        }
        let star_scene = host.build_scene(viewport, 1.0, Some(true), rev + 1);
        let texts: Vec<_> = star_scene.scene.display_list.commands.iter().filter_map(|c| match c {
            ctk_scene::DrawCmd::TextRun(run) => Some(run.text.to_string()),
            _ => None,
        }).collect();
        assert!(texts.iter().any(|t| t == "5 points"), "Star bar shows localized point count: {texts:?}");
        assert!(!texts.iter().any(|t| matches!(t.as_str(), "Outline" | "Fill" | "Both")), "Mode tiles stay icon-only: {texts:?}");

        let (inc_node, _) = a11y_bounds(&mut host, "settings-bar-figure_points-inc").expect("star points inc");
        let step_out = host.apply_accessibility_action(accesskit::ActionRequest {
            action: accesskit::Action::Click,
            target_tree: accesskit::TreeId::ROOT,
            target_node: inc_node,
            data: None,
        }, 320);
        let step_ref = snap.controls.find_action(layer_ui::ControlSurface::SettingsBar, &UiAction::StepToolSetting { id: "figure_points".into(), steps: 1.0 });
        assert!(step_out.ui_actions().any(|a| matches!(
            a,
            UiAction::Control { input: layer_ui::ControlInput::Activate { source, action } }
            if Some(*source) == step_ref && matches!(action.as_ref(), UiAction::StepToolSetting { .. })
        )));
        let count_rect = host.latest_layout().hits.iter().find_map(|(r, hit)| {
            host.latest_layout().parts.with_panel(*hit, |_, part| match part {
                PanelPart::NumericReadout { id: SliderId::ToolSetting("figure_points"), .. } => Some(*r),
                _ => None,
            }).flatten()
        }).expect("figure_points numeric readout");
        let _ = click_center(&mut host, count_rect, 325);
        let _ = host.key_event(&key_press(ctk::text_edit::KEYSYM_BACKSPACE, ""), 326);
        let _ = host.key_event(&key_press(0x38, "8"), 327);
        let commit_count = host.key_event(&key_press(ctk::text_edit::KEYSYM_RETURN, ""), 328);
        let points_ref = snap.controls.find_action(layer_ui::ControlSurface::SettingsBar, &UiAction::SetToolSetting { id: "figure_points".into(), value: 0.0 });
        assert!(commit_count.ui_actions().any(|a| matches!(
            a,
            UiAction::Control { input: layer_ui::ControlInput::Activate { source, action } }
            if Some(*source) == points_ref && matches!(action.as_ref(), UiAction::SetToolSetting { value, .. } if (*value - 8.0).abs() < 0.1)
        )));

        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, [
            UiAction::Layer { action: layer_ui::LayerAction::Tool { tool: layer_ui::LayerCanvasTool::Gradient { shape: layer_core::GradientShape::Linear } } },
        ]);
        let grad_rect = host.latest_layout().hits.iter().find_map(|(r, hit)| {
            host.latest_layout().parts.with_panel(*hit, |_, part| match part {
                PanelPart::GradientBar { .. } => Some(*r),
                _ => None,
            }).flatten()
        }).expect("gradient strip mounted on settings bar");
        assert!((grad_rect.height - 26.0).abs() < 0.5);

        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, [UiAction::Invoke { command: CommandId::ZenMode }]);
        let _ = host.build_scene(viewport, 1.0, Some(false), rev + 2_000_000_000);
        let zen_tree = host.build_accessibility_tree();
        assert!(!zen_tree.nodes.iter().any(|(id, _)| *id == crate::a11y::SETTINGS_BAR_NODE_ID), "Zen hides settings bar");
    }

    #[test]
    fn a_try_with_nothing_to_save_keeps_its_bar_in_zen() {
        let viewport = [1280.0, 800.0];
        for keeps_settings in [false, true] {
            let (mut s, mut host, mut snap, mut rev) = sketch_host(viewport);
            sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, [
                UiAction::Effect { action: EffectAction::TryFilter { effect: "gaussian_blur".into() } },
            ]);
            let mut bar = s.state().settings_bar.clone().unwrap();
            if !keeps_settings { bar.key = None; }
            let zen = Arc::make_mut(&mut snap);
            zen.settings_bar = Arc::new(Some(bar));
            Arc::make_mut(&mut zen.layout).workspace.zen_mode = true;
            host.update_snapshot(snap, rev + 1);
            for elapsed in [2, 2_000_000_000] { let _ = host.build_scene(viewport, 1.0, Some(false), rev + elapsed); }
            assert_eq!(a11y_bounds(&mut host, "settings-bar").is_none(), keeps_settings);
        }
    }

    #[test]
    fn a_still_finger_or_pen_on_a_settings_bar_grip_opens_no_menu_and_then_reorders() {
        let viewport = [1280.0, 800.0];
        for source in [ctk::PointerSource::Touch { id: 1 }, ctk::PointerSource::Pen { tool_id: 2 }] {
            let (mut s, mut host, mut snap, mut rev) = sketch_host(viewport);
            sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, [UiAction::Invoke { command: CommandId::Fill }]);
            let (_, more_rect) = a11y_bounds(&mut host, "settings-bar-more").expect("more button");
            assert!(click_center(&mut host, more_rect, 100).needs_rebuild);
            rev += 1;
            let _ = host.build_scene(viewport, 1.0, Some(true), rev);
            let (_, grip) = a11y_bounds(&mut host, "settings-bar-grip-selection-source").expect("first grip");
            let (_, last) = a11y_bounds(&mut host, "settings-bar-grip-tolerance").expect("third grip");
            let start = [grip.x + grip.width * 0.5, grip.y + grip.height * 0.5];
            let end = [start[0], last.max_y() + 12.0];
            let mut t = 1_000_000_000;
            let _ = host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Down, start, viewport, t));
            t += 600_000_000;
            let held: Vec<_> = host.tick_timers(t).into_ui_actions().collect();
            assert!(held.is_empty() && host.active_menu_popup().is_none(), "{source:?}: a still grip opens no menu: {held:?} {:?}", host.active_menu_popup().map(|m| &m.kind));
            let mut actions = Vec::new();
            for step in 1..=4 {
                t += 16_000_000;
                let y = start[1] + (end[1] - start[1]) * step as f32 / 4.0;
                actions.extend(host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Move, [start[0], y], viewport, t)).into_ui_actions());
            }
            actions.extend(host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Up, end, viewport, t + 16_000_000)).into_ui_actions());
            assert!(actions.iter().any(|a| matches!(a, UiAction::Customize { action: CustomizationAction::SetBarSettings { key, .. } } if key == "fill")),
                "{source:?}: the held grip drags and reorders: {actions:?}");
        }
    }

    #[test]
    fn the_menu_of_every_settings_bar_opens_with_live_controls() {
        use layer_ui::{FigurePaint, FigureShape, LayerAction, LayerCanvasTool, SelectionTool, TextAction};
        let viewport = [1440.0, 900.0];
        let invoke = |command| UiAction::Invoke { command };
        let tool = |tool| UiAction::Layer { action: LayerAction::Tool { tool } };
        let figure = |shape| vec![tool(LayerCanvasTool::Figure { shape, paint: FigurePaint::Outline })];
        let select = |kind: SelectionTool| vec![invoke(kind.command())];
        let filter = |effect: &str| vec![UiAction::Effect { action: EffectAction::TryFilter { effect: effect.into() } }];
        for (key, actions) in [
            ("fill", vec![invoke(CommandId::Fill)]),
            ("lasso_fill", vec![tool(LayerCanvasTool::LassoFill)]),
            ("enclose_fill", vec![tool(LayerCanvasTool::EncloseFill { source: Default::default() })]),
            ("paint_unfilled", vec![tool(LayerCanvasTool::PaintUnfilled { source: Default::default() })]),
            ("gradient", vec![invoke(CommandId::Gradient)]),
            ("figure/line", figure(FigureShape::Line)),
            ("figure/rectangle", figure(FigureShape::Rectangle)),
            ("figure/ellipse", figure(FigureShape::Ellipse)),
            ("figure/polygon", figure(FigureShape::Polygon)),
            ("figure/star", figure(FigureShape::Star)),
            ("figure/path", figure(FigureShape::Path)),
            ("ruler", vec![tool(LayerCanvasTool::Ruler { kind: Default::default() })]),
            ("move", vec![invoke(CommandId::Move)]),
            ("zoom", vec![invoke(CommandId::Zoom)]),
            ("select/lasso", select(SelectionTool::Lasso)),
            ("select/rectangle", select(SelectionTool::Rectangle)),
            ("select/ellipse", select(SelectionTool::Ellipse)),
            ("select/polygon", select(SelectionTool::Polygon)),
            ("select/auto", select(SelectionTool::Wand)),
            ("select/color", select(SelectionTool::Color)),
            ("select/tonal", select(SelectionTool::Tonal)),
            ("select/brush", select(SelectionTool::Brush)),
            ("vector_eraser", vec![invoke(CommandId::NewVectorLayer), invoke(CommandId::Eraser)]),
            ("brush/", vec![invoke(CommandId::DrawingBrush)]),
            ("filter/levels", filter("levels")),
            ("filter/gaussian_blur", filter("gaussian_blur")),
            ("text", vec![invoke(CommandId::Text)]),
            ("text", vec![UiAction::Text { action: TextAction::New }]),
        ] {
            let (mut s, mut host, mut snap, mut rev) = sketch_host(viewport);
            sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, actions);
            let bar = snap.bar_view(CanvasBarSlot::Settings).unwrap_or_else(|| panic!("{key}: no bar"));
            assert!(bar.key.as_deref().is_some_and(|shown| shown == key || key.ends_with('/') && shown.starts_with(key)), "{key}: {:?}", bar.key);
            let (_, more) = a11y_bounds(&mut host, "settings-bar-more").unwrap_or_else(|| panic!("{key}: no menu"));
            assert!(click_center(&mut host, more, 100).needs_rebuild, "{key}");
            let _ = host.build_scene(viewport, 1.0, Some(true), rev + 1);
            assert!(a11y_bounds(&mut host, "settings-bar-reset").is_some(), "{key}: the menu is open");
            let layout = host.latest_layout();
            assert!(
                !layout.hits.iter().any(|(_, hit)| matches!(layout.parts.panel(*hit), Some((_, PanelPart::Action {
                    action: UiAction::Invoke { command: CommandId::ShowToolSettingsBar }
                        | UiAction::Customize { action: CustomizationAction::SetSettingsBarPosition { .. } },
                    ..
                })))),
                "{key}: the menu holds settings only, not where or whether the bar shows"
            );
        }
    }

    #[test]
    fn tool_settings_bar_popover_keeps_x_across_eye_toggles_and_places_anew_on_resize_or_reopen() {
        let vp = [1280.0, 800.0];
        let (mut s, mut host, mut snap, mut rev) = sketch_host(vp);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, [UiAction::Invoke { command: CommandId::Fill }]);

        let popover_outline = |scene: &ctk_scene::SceneTransaction| {
            scene.display_list.commands.iter().rev().find_map(|cmd| match cmd {
                ctk_scene::DrawCmd::Popover { outline, glass: Some(ctk_scene::GlassMode::ElevatedBlur), .. } => Some(*outline),
                _ => None,
            })
        };
        let click_at = |host: &mut WorkspaceHost, pt: [f32; 2], viewport: [f32; 2], t: u64| {
            let mut acts: Vec<UiAction> = host
                .dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pt, viewport, t))
                .into_ui_actions()
                .collect();
            acts.extend(
                host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, pt, viewport, t + 1))
                    .into_ui_actions(),
            );
            acts
        };

        let (_, more0) = a11y_bounds(&mut host, "settings-bar-more").expect("more button");
        let _ = click_center(&mut host, more0, rev + 1);
        let _ = host.build_scene(vp, 1.0, Some(true), rev + 2);
        rev += 500_000_000;
        let scene0 = host.build_scene(vp, 1.0, Some(true), rev);
        let out0 = popover_outline(&scene0.scene).expect("popover outline");
        let (_, eye0) = a11y_bounds(&mut host, "settings-bar-eye-opacity").expect("opacity eye");
        let pt = [eye0.x + eye0.width * 0.5, eye0.y + eye0.height * 0.5];

        let acts1 = click_at(&mut host, pt, vp, rev + 10);
        assert_eq!(acts1.len(), 1, "first click emits only the eye toggle: {acts1:?}");
        assert!(matches!(&acts1[0], UiAction::Customize { action: CustomizationAction::SetBarSettings { key, entries } }
            if key == "fill" && entries.iter().any(|e| e.id == "opacity" && e.visible)));
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, acts1);
        let scene1 = host.build_scene(vp, 1.0, Some(true), rev + 1);
        let out1 = popover_outline(&scene1.scene).expect("popover outline after toggle");
        let (_, more1) = a11y_bounds(&mut host, "settings-bar-more").expect("moved more button");
        let (_, eye1) = a11y_bounds(&mut host, "settings-bar-eye-opacity").expect("opacity eye after toggle");
        assert!((more1.x - more0.x).abs() > 20.0, "bar resized and moved ⋮: {} -> {}", more0.x, more1.x);
        assert!((out1.rect.x - out0.rect.x).abs() < 0.01, "popover kept x: {} -> {}", out0.rect.x, out1.rect.x);
        assert!((eye1.x - eye0.x).abs() < 0.01, "eye kept x: {} -> {}", eye0.x, eye1.x);
        let tip0 = out0.pointer.expect("pointer before").tip[0];
        let tip1 = out1.pointer.expect("pointer after").tip[0];
        assert!(tip1 > tip0, "pointer followed ⋮ right: {tip0} -> {tip1}");

        let acts2 = click_at(&mut host, pt, vp, rev + 20);
        assert_eq!(acts2.len(), 1, "second click at same point hits only the eye: {acts2:?}");
        assert!(matches!(&acts2[0], UiAction::Customize { action: CustomizationAction::SetBarSettings { key, entries } }
            if key == "fill" && entries.iter().any(|e| e.id == "opacity" && !e.visible)));
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, acts2);
        let (_, eye2) = a11y_bounds(&mut host, "settings-bar-eye-opacity").expect("opacity eye after second toggle");
        assert!((eye2.x - eye0.x).abs() < 0.01, "eye kept x after second toggle");

        let acts3 = click_at(&mut host, pt, vp, rev + 30);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, acts3);
        let wider_vp = [1500.0, 800.0];
        s.set_viewport(wider_vp, [1500, 800]).unwrap();
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, wider_vp, []);
        let scene_resized = host.build_scene(wider_vp, 1.0, Some(true), rev + 1);
        let out_resized = popover_outline(&scene_resized.scene).expect("popover after resize");
        assert!((out_resized.rect.x - out0.rect.x).abs() > 20.0, "window resize places popover anew: {} -> {}", out0.rect.x, out_resized.rect.x);

        let _ = host.key_event(&key_press(KEYSYM_ESCAPE, ""), rev + 40);
        rev += 500_000_000;
        let _ = host.build_scene(wider_vp, 1.0, Some(true), rev);
        s.set_viewport(vp, [1280, 800]).unwrap();
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, []);
        let (_, more_reopen) = a11y_bounds(&mut host, "settings-bar-more").expect("more before reopen");
        let _ = click_center(&mut host, more_reopen, rev + 1);
        let _ = host.build_scene(vp, 1.0, Some(true), rev + 2);
        rev += 500_000_000;
        let scene_reopen = host.build_scene(vp, 1.0, Some(true), rev);
        let out_reopen = popover_outline(&scene_reopen.scene).expect("reopened popover");
        assert!((out_reopen.rect.x - out0.rect.x).abs() > 20.0, "reopen places anew at wider bar: {} -> {}", out0.rect.x, out_reopen.rect.x);
    }

    #[test]
    fn settings_bar_popover_eyes_reorder_hidden_edit_reset_and_narrow_paging() {
        let viewport = [1280.0, 800.0];
        let (mut s, mut host, mut snap, mut rev) = sketch_host(viewport);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, [UiAction::Invoke { command: CommandId::Fill }]);

        let (_, more_rect) = a11y_bounds(&mut host, "settings-bar-more").expect("more button");
        let open = click_center(&mut host, more_rect, 100);
        assert!(open.needs_rebuild);
        rev += 1;
        let pop_scene = host.build_scene(viewport, 1.0, Some(true), rev);
        assert!(pop_scene.scene.hit_regions.popover().expect("settings-bar-more popover").preset.blocks_canvas(ctk_scene::HitPointerKind::Mouse));
        let pop_texts: Vec<_> = pop_scene.scene.display_list.commands.iter().filter_map(|c| match c {
            ctk_scene::DrawCmd::TextRun(run) => Some(run.text.to_string()),
            _ => None,
        }).collect();
        assert!(pop_texts.iter().any(|t| t == "Fill"), "⋮ heading is the tool name: {pop_texts:?}");
        assert!(!pop_texts.iter().any(|t| t == "Tool"), "⋮ heading never falls back to Tool");
        assert_eq!(pop_texts.iter().filter(|t| t.as_str() == "Smooth edges").count(), 1, "Smooth edges label is never repeated next to its checkbox");
        assert!(a11y_bounds(&mut host, "settings-bar-eye-edge_offset").is_none(), "inapplicable edge_offset gets no row in ⋮");
        assert!(a11y_bounds(&mut host, "settings-bar-eye-reference-layers").is_none(), "inapplicable reference-layers gets no row in ⋮");
        assert!(a11y_bounds(&mut host, "settings-bar-eye-stop_at_colors").is_none(), "inapplicable stop_at_colors gets no row in ⋮");
        let (_, gaps_pop) = a11y_bounds(&mut host, "settings-bar-popover-close-gaps").expect("⋮ keeps close-gaps menu");
        let gaps_menu = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [gaps_pop.x + 8.0, gaps_pop.y + 8.0], viewport, 120));
        assert!(gaps_menu.popup_changed && host.active_menu_popup().is_some());
        let _ = host.key_event(&key_press(KEYSYM_ESCAPE, ""), 130);
        assert!(host.active_menu_popup().is_none());

        let tree = host.build_accessibility_tree();
        let smooth = tree.nodes.iter().find(|(_, n)| n.author_id() == Some("settings-bar-popover-smooth_region_edges")).expect("smooth edges checkbox");
        assert_eq!(smooth.1.role(), accesskit::Role::CheckBox);
        let mut seen = std::collections::HashSet::new();
        for (id, _) in &tree.nodes {
            assert!(seen.insert(*id), "duplicate NodeId {id:?} between settings bar and ⋮ popover");
        }
        let (_, eye_rect) = a11y_bounds(&mut host, "settings-bar-eye-opacity").expect("opacity eye toggle");
        let toggle = click_center(&mut host, eye_rect, 200);
        let toggle_actions: Vec<_> = toggle.into_ui_actions().collect();
        assert!(toggle_actions.iter().any(|a| matches!(a, UiAction::Customize { action: CustomizationAction::SetBarSettings { key, entries } } if key == "fill" && entries.iter().any(|e| e.id == "opacity" && e.visible))));
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, toggle_actions);
        assert!(a11y_bounds(&mut host, "settings-bar-eye-opacity").is_some(), "⋮ stays open after eye toggle");

        let (grip0_node, grip0) = a11y_bounds(&mut host, "settings-bar-grip-selection-source").expect("first grip");
        let (grip1_node, _) = a11y_bounds(&mut host, "settings-bar-grip-close-gaps").expect("second grip");
        let a11y_tree = host.build_accessibility_tree();
        let g0_actions = a11y_tree.nodes.iter().find(|(id, _)| *id == grip0_node).unwrap().1.custom_actions();
        assert_eq!(g0_actions.iter().map(|a| a.id).collect::<Vec<_>>(), vec![BAR_A11Y_MOVE_DOWN]);
        let g1_actions = a11y_tree.nodes.iter().find(|(id, _)| *id == grip1_node).unwrap().1.custom_actions();
        assert_eq!(g1_actions.iter().map(|a| a.id).collect::<Vec<_>>(), vec![BAR_A11Y_MOVE_UP, BAR_A11Y_MOVE_DOWN]);

        let a11y_move = host.apply_accessibility_action(accesskit::ActionRequest {
            action: accesskit::Action::CustomAction,
            target_tree: accesskit::TreeId::ROOT,
            target_node: grip0_node,
            data: Some(accesskit::ActionData::CustomAction(BAR_A11Y_MOVE_DOWN)),
        }, 250);
        let a11y_actions: Vec<_> = a11y_move.into_ui_actions().collect();
        assert!(a11y_actions.iter().any(|a| matches!(a, UiAction::Customize { action: CustomizationAction::SetBarSettings { key, entries } } if key == "fill" && entries[0].id == "close-gaps" && entries[1].id == "selection-source")));
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, a11y_actions);
        let key_move = host.key_event(&key_press(ctk::text_edit::KEYSYM_UP, ""), 275);
        let key_actions: Vec<_> = key_move.into_ui_actions().collect();
        assert!(key_actions.iter().any(|a| matches!(a, UiAction::Customize { action: CustomizationAction::SetBarSettings { key, entries } } if key == "fill" && entries[0].id == "selection-source")));
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, key_actions);

        let (_, grip2) = a11y_bounds(&mut host, "settings-bar-grip-tolerance").expect("third grip");
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [grip0.x + 6.0, grip0.y + 6.0], viewport, 300));
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [grip0.x + 6.0, grip2.max_y() + 12.0], viewport, 320));
        let drop = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [grip0.x + 6.0, grip2.max_y() + 12.0], viewport, 340));
        let drop_actions: Vec<_> = drop.into_ui_actions().collect();
        assert!(drop_actions.iter().any(|a| matches!(a, UiAction::Customize { action: CustomizationAction::SetBarSettings { key, .. } } if key == "fill")));
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, drop_actions);
        assert!(a11y_bounds(&mut host, "settings-bar-reset").is_some(), "⋮ stays open after reorder");

        let (_, reset_rect) = a11y_bounds(&mut host, "settings-bar-reset").expect("reset button");
        let reset_actions: Vec<_> = click_center(&mut host, reset_rect, 400).into_ui_actions().collect();
        assert!(reset_actions.iter().any(|a| matches!(a, UiAction::Customize { action: CustomizationAction::ResetBarSettings { key } } if key == "fill")));

        let esc = host.key_event(&key_press(KEYSYM_ESCAPE, ""), 500);
        assert!(esc.consumed && esc.needs_rebuild);
        rev += 1;
        let _ = host.build_scene(viewport, 1.0, Some(true), rev);
        assert!(a11y_bounds(&mut host, "settings-bar-eye-opacity").is_none(), "Escape closes ⋮ popover");

        let narrow_vp = [390.0, 844.0];
        s.set_viewport(narrow_vp, [390, 844]).unwrap();
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, narrow_vp, []);
        let find_bar_slider = |host: &WorkspaceHost| {
            host.latest_layout().hits.iter().find_map(|(r, hit)| {
                host.latest_layout().parts.with_panel(*hit, |_, part| match part {
                    PanelPart::Slider { id: SliderId::ToolSetting(name), .. } => Some((*name, *r)),
                    _ => None,
                }).flatten()
            })
        };
        let (first_id, first_rect) = find_bar_slider(&host).expect("slider on narrow bar");
        let cx = first_rect.x + first_rect.width * 0.5;
        let cy = first_rect.y + first_rect.height * 0.5;
        let mut swipe_actions = Vec::new();
        swipe_actions.extend(host.dispatch_pointer(PointerEvent::touch(1, PointerPhase::Down, [cx, cy], narrow_vp, 600)).into_ui_actions());
        swipe_actions.extend(host.dispatch_pointer(PointerEvent::touch(1, PointerPhase::Move, [cx, cy - 30.0], narrow_vp, 616)).into_ui_actions());
        swipe_actions.extend(host.dispatch_pointer(PointerEvent::touch(1, PointerPhase::Up, [cx, cy - 34.0], narrow_vp, 632)).into_ui_actions());
        let first_ref = snap.controls.find_action(layer_ui::ControlSurface::SettingsBar, &UiAction::SetToolSetting { id: first_id.into(), value: 0.0 });
        assert!(
            swipe_actions.iter().any(|a| matches!(a, UiAction::Control { input: layer_ui::ControlInput::Down { source, .. } } if Some(*source) == first_ref)),
            "vertical swipe edits the slider instead of paging: {swipe_actions:?}",
        );
        rev += 1;
        let _ = host.build_scene(narrow_vp, 1.0, Some(true), rev);
        let (after_v_id, after_v_rect) = find_bar_slider(&host).expect("slider after vertical swipe");
        assert_eq!(after_v_id, first_id, "vertical swipe keeps the same slider mounted");

        let mut hdrag_actions = Vec::new();
        let hcy = after_v_rect.y + after_v_rect.height * 0.5;
        hdrag_actions.extend(host.dispatch_pointer(PointerEvent::touch(2, PointerPhase::Down, [after_v_rect.x + 10.0, hcy], narrow_vp, 700)).into_ui_actions());
        hdrag_actions.extend(host.dispatch_pointer(PointerEvent::touch(2, PointerPhase::Move, [after_v_rect.x + 48.0, hcy], narrow_vp, 716)).into_ui_actions());
        hdrag_actions.extend(host.dispatch_pointer(PointerEvent::touch(2, PointerPhase::Up, [after_v_rect.x + 48.0, hcy], narrow_vp, 732)).into_ui_actions());
        assert!(hdrag_actions.iter().any(|a| matches!(a, UiAction::Control { input: layer_ui::ControlInput::Down { source, .. } } if Some(*source) == first_ref)), "horizontal drag edits slider: {hdrag_actions:?}");
        let (after_drag_id, _) = find_bar_slider(&host).expect("slider stays mounted after horizontal drag");
        assert_eq!(after_drag_id, first_id);

        let resized_vp = [410.0, 844.0];
        s.set_viewport(resized_vp, [410, 844]).unwrap();
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, resized_vp, []);
        let (after_resize_id, _) = find_bar_slider(&host).expect("slider survives viewport resize");
        assert_eq!(after_resize_id, first_id);
    }

    #[test]
    fn settings_bar_gradient_tap_opens_color_editor_drag_moves_and_more_has_extra_actions() {
        let viewport = [1280.0, 800.0];
        let (mut s, mut host, mut snap, mut rev) = sketch_host(viewport);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, [
            UiAction::Layer { action: layer_ui::LayerAction::Tool { tool: layer_ui::LayerCanvasTool::Gradient { shape: layer_core::GradientShape::Linear } } },
        ]);

        let find_grad_rect = |host: &WorkspaceHost| {
            host.latest_layout().hits.iter().find_map(|(r, hit)| {
                host.latest_layout().parts.with_panel(*hit, |_, part| match part {
                    PanelPart::GradientBar { .. } => Some(*r),
                    _ => None,
                }).flatten()
            })
        };
        let tool_grad = |s: &UiSession<TestRenderer>| {
            s.state().tool_extra.iter().find_map(|o| match o {
                ToolOption::Gradient(c) => match &c.value {
                    EffectValue::Gradient(g) => Some(g.clone()),
                    _ => None,
                },
                _ => None,
            }).expect("tool gradient")
        };

        let bar_rect = find_grad_rect(&host).expect("gradient bar mounted");
        let track = layer_ui::GradientTrack::new(bar_rect.width);
        let mid_x = bar_rect.x + track.x(0.5);
        let mid_y = bar_rect.y + bar_rect.height * 0.5;
        let mut add_actions = Vec::new();
        add_actions.extend(host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [mid_x, mid_y], viewport, 100)).into_ui_actions());
        add_actions.extend(host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [mid_x, mid_y], viewport, 120)).into_ui_actions());
        assert!(!add_actions.iter().any(|a| matches!(a, UiAction::GradientColorMenu { .. })), "adding a new stop does not immediately open color editor");
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, add_actions);
        assert_eq!(tool_grad(&s).stops.len(), 3);

        let before_pos = tool_grad(&s).stops[1].position;
        let stop_x = bar_rect.x + track.x(before_pos);
        let mut tap_actions = Vec::new();
        tap_actions.extend(host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [stop_x, mid_y], viewport, 200)).into_ui_actions());
        tap_actions.extend(host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [stop_x + 1.0, mid_y], viewport, 210)).into_ui_actions());
        tap_actions.extend(host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [stop_x + 1.0, mid_y], viewport, 220)).into_ui_actions());
        let is_stop_menu = |a: &UiAction, idx: usize| matches!(
            a,
            UiAction::Control { input: layer_ui::ControlInput::Up { action, .. } }
                if matches!(action.as_ref(), UiAction::Effect { action: layer_ui::EffectAction::Gesture { phase: ContactPhase::Up, action } }
                    if matches!(action.as_ref(), layer_ui::EffectAction::Gradient { edit: layer_ui::GradientEdit::OpenColorMenu { target }, .. } if target.index == idx))
        );
        assert!(tap_actions.iter().any(|a| is_stop_menu(a, 1)), "tapping middle stop opens color editor for stop 1: {tap_actions:?}");
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, tap_actions);
        assert!((tool_grad(&s).stops[1].position - before_pos).abs() < 1e-4, "tap within slop does not move stop");

        let req_id = s.state().requests.iter().rev().find_map(|r| match &r.kind {
            layer_ui::HostRequestKind::GradientColor { target, .. } if target.index == 1 => Some(r.id),
            _ => None,
        }).expect("gradient color request for stop 1");
        let picked = layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [0.15, 0.75, 0.35, 1.0]).unwrap();
        s.dispatch(UiAction::ColorEditor { action: layer_ui::ColorEditorDialogAction::Open { request: req_id } }).unwrap();
        let ce_id = s.color_editor_view().unwrap().id;
        s.dispatch(UiAction::ColorEditor { action: layer_ui::ColorEditorDialogAction::Edit { id: ce_id, action: layer_ui::ColorEditorAction::Color { color: picked } } }).unwrap();
        let expected_color = s.color_editor_view().unwrap().form.editor.value;
        s.dispatch(UiAction::ColorEditor { action: layer_ui::ColorEditorDialogAction::Apply { id: ce_id } }).unwrap();
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, []);
        assert_eq!(tool_grad(&s).stops[1].color, expected_color);

        let mut drag_actions = Vec::new();
        drag_actions.extend(host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [stop_x, mid_y], viewport, 300)).into_ui_actions());
        drag_actions.extend(host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [stop_x + 24.0, mid_y], viewport, 320)).into_ui_actions());
        drag_actions.extend(host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [stop_x + 24.0, mid_y], viewport, 340)).into_ui_actions());
        assert!(!drag_actions.iter().any(|a| matches!(a, UiAction::GradientColorMenu { .. })), "dragging a stop never opens color editor");
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, drag_actions);
        assert!(tool_grad(&s).stops[1].position > before_pos + 0.05);

        let key_open = host.key_event(&key_press(ctk::text_edit::KEYSYM_RETURN, ""), 360);
        assert!(key_open.ui_actions().any(|a| matches!(a, UiAction::GradientColorMenu { target } if target.index == 1)));
        let tree = host.build_accessibility_tree();
        let (stop0_node, _) = tree.nodes.iter().find(|(_, n)| n.author_id().is_some_and(|id| id.starts_with("gradient-stop-") && id.ends_with("-0"))).expect("stop 0 a11y node");
        let a11y_open = host.apply_accessibility_action(accesskit::ActionRequest {
            action: accesskit::Action::Click,
            target_tree: accesskit::TreeId::ROOT,
            target_node: *stop0_node,
            data: None,
        }, 380);
        assert!(a11y_open.ui_actions().any(|a| matches!(a, UiAction::GradientColorMenu { target } if target.index == 0)));
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, a11y_open.into_ui_actions());
        let key_endpoint = host.key_event(&key_press(ctk::text_edit::KEYSYM_SPACE, " "), 390);
        assert!(key_endpoint.ui_actions().any(|a| matches!(a, UiAction::GradientColorMenu { target } if target.index == 0)));

        let new_stop_x = bar_rect.x + track.x(tool_grad(&s).stops[1].position);
        let mut reselect = Vec::new();
        reselect.extend(host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [new_stop_x, mid_y], viewport, 400)).into_ui_actions());
        reselect.extend(host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [new_stop_x, mid_y], viewport, 410)).into_ui_actions());
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, reselect);

        let (_, more_rect) = a11y_bounds(&mut host, "settings-bar-more").expect("gradient more");
        let _ = click_center(&mut host, more_rect, 450);
        rev += 1;
        let pop_scene = host.build_scene(viewport, 1.0, Some(true), rev);
        assert!(pop_scene.scene.hit_regions.popover().expect("settings-bar-more popover").preset.blocks_canvas(ctk_scene::HitPointerKind::Mouse));
        let pop_texts: Vec<_> = pop_scene.scene.display_list.commands.iter().filter_map(|c| match c {
            ctk_scene::DrawCmd::TextRun(run) => Some(run.text.to_string()),
            _ => None,
        }).collect();
        assert!(pop_texts.iter().any(|t| t == "Linear"));
        assert_eq!(pop_texts.iter().filter(|t| t.as_str() == "Reverse").count(), 1, "Reverse button uses icon without repeating text");
        let pop_grad = host.latest_layout().hits.iter().filter_map(|(r, hit)| {
            host.latest_layout().parts.with_panel(*hit, |_, part| match part {
                PanelPart::GradientBar { tap_color: Some(_), .. } if (r.y - bar_rect.y).abs() > 10.0 => Some(*r),
                _ => None,
            }).flatten()
        }).last().expect("gradient strip in ⋮");
        let pop_track = layer_ui::GradientTrack::new(pop_grad.width);
        let pop_stop_x = pop_grad.x + pop_track.x(tool_grad(&s).stops[1].position);
        let pop_stop_y = pop_grad.y + pop_grad.height * 0.5;
        let mut pop_tap = Vec::new();
        pop_tap.extend(host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [pop_stop_x, pop_stop_y], viewport, 460)).into_ui_actions());
        pop_tap.extend(host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [pop_stop_x, pop_stop_y], viewport, 470)).into_ui_actions());
        assert!(pop_tap.iter().any(|a| is_stop_menu(a, 1)), "tapping stop in ⋮ opens color editor: {pop_tap:?}");

        let (_, interp_rect) = a11y_bounds(&mut host, "settings-bar-popover-gradient-interpolation").expect("Blend colors in");
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [interp_rect.x + 8.0, interp_rect.y + 8.0], viewport, 500));
        let menu = host.active_menu_popup().expect("interpolation menu");
        let classic = menu.items.iter().find(|item| matches!(
            &item.action,
            Some(UiAction::Control { input: layer_ui::ControlInput::Activate { action, .. } })
            if matches!(action.as_ref(), UiAction::Effect { action: layer_ui::EffectAction::Gradient { edit: layer_ui::GradientEdit::Interpolation { value: layer_core::ColorMixSpace::Classic }, .. } })
        )).expect("Classic blend option").rect;
        let pick_classic = host.popup_pointer_click(host.menu_row_center(classic));
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, pick_classic.into_ui_actions());
        assert_eq!(tool_grad(&s).interpolation, layer_core::ColorMixSpace::Classic);

        let (_, remove_rect) = a11y_bounds(&mut host, "settings-bar-popover-gradient-remove-stop").expect("Remove color");
        let remove_out = click_center(&mut host, remove_rect, 550);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, remove_out.into_ui_actions());
        assert_eq!(tool_grad(&s).stops.len(), 2);
        assert!(a11y_bounds(&mut host, "settings-bar-popover-gradient-remove-stop").is_none(), "Remove color hides once only endpoints remain");

        let (_, reset_rect) = a11y_bounds(&mut host, "settings-bar-popover-gradient-reset").expect("Reset gradient");
        let reset_out = click_center(&mut host, reset_rect, 600);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, reset_out.into_ui_actions());
        assert_eq!(tool_grad(&s).interpolation, layer_core::ColorMixSpace::Oklab);

        s.dispatch(UiAction::Effect { action: layer_ui::EffectAction::Insert { effect: "gradient_map".into() } }).unwrap();
        let layer_id = s.state().layer_properties.layer.expect("gradient map layer");
        let prop_epoch = s.state().layer_properties.epoch;
        let effect_target = layer_ui::GradientDestination::Effect { layer: layer_id, key: "gradient".into(), epoch: prop_epoch };
        s.dispatch(effect_target.edit_action(layer_ui::GradientEdit::Stop { index: None, position: 0.5, color: None, remove: false }, None)).unwrap();
        let effect_target = layer_ui::GradientDestination::Effect { layer: layer_id, key: "gradient".into(), epoch: s.state().layer_properties.epoch };
        let effect_grad = |s: &UiSession<TestRenderer>| {
            s.state().layer_properties.controls.iter().find(|c| c.key == "gradient").and_then(|c| match &c.value {
                EffectValue::Gradient(g) => Some(g.clone()),
                _ => None,
            }).unwrap()
        };
        let before_undo = effect_grad(&s);
        let original_stop1_color = before_undo.stops[1].color;
        let tap_target = layer_ui::GradientColorTarget {
            document_epoch: s.state().document_file.epoch,
            destination: effect_target.clone(),
            index: 1,
            original: before_undo.clone(),
            trial_serial: None,
        };
        s.dispatch(effect_target.edit_action(layer_ui::GradientEdit::Stop { index: Some(1), position: before_undo.stops[1].position, color: None, remove: false }, Some(layer_ui::ContactPhase::Down))).unwrap();
        s.dispatch(effect_target.edit_action(layer_ui::GradientEdit::Stop { index: Some(1), position: before_undo.stops[1].position, color: None, remove: false }, Some(layer_ui::ContactPhase::Up))).unwrap();
        s.dispatch(UiAction::GradientColorMenu { target: tap_target }).unwrap();
        let eff_req = s.state().requests.iter().rev().find_map(|r| match &r.kind {
            layer_ui::HostRequestKind::GradientColor { target, .. } if target.index == 1 => Some(r.id),
            _ => None,
        }).expect("effect gradient color request");
        s.dispatch(UiAction::ColorEditor { action: layer_ui::ColorEditorDialogAction::Open { request: eff_req } }).unwrap();
        let ce_id = s.color_editor_view().unwrap().id;
        s.dispatch(UiAction::ColorEditor { action: layer_ui::ColorEditorDialogAction::Edit { id: ce_id, action: layer_ui::ColorEditorAction::Color { color: picked } } }).unwrap();
        let eff_expected = s.color_editor_view().unwrap().form.editor.value;
        s.dispatch(UiAction::ColorEditor { action: layer_ui::ColorEditorDialogAction::Apply { id: ce_id } }).unwrap();
        assert_eq!(effect_grad(&s).stops[1].color, eff_expected);
        s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
        assert_eq!(effect_grad(&s).stops[1].color, original_stop1_color, "one undo restores stop color after tap + color edit");
    }

    #[test]
    fn settings_bar_more_gradient_color_edit_allows_canvas_drag_and_undo() {
        let viewport = [1366.0, 1024.0];
        let tool_grad = |s: &UiSession<TestRenderer>| {
            s.state().tool_extra.iter().find_map(|o| match o {
                ToolOption::Gradient(c) => match &c.value {
                    EffectValue::Gradient(g) => Some(g.clone()),
                    _ => None,
                },
                _ => None,
            }).expect("tool gradient")
        };
        let pointer = |touch: bool, phase: PointerPhase, pos: [f32; 2], t: u64| {
            if touch {
                PointerEvent::touch(1, phase, pos, viewport, t)
            } else {
                PointerEvent::mouse(MouseButton::Primary, phase, pos, viewport, t)
            }
        };
        let canvas_contact_admitted = |s: &mut UiSession<TestRenderer>, facts: layer_ui::ChromeFacts| -> bool {
            let reply = s.input(layer_ui::UiInput::Chrome {
                event: layer_ui::ChromeEvent::Contact,
                facts,
                viewport,
            }).unwrap();
            !reply.handled
        };
        let sync_chrome = |s: &mut UiSession<TestRenderer>, host: &mut WorkspaceHost, snap: &mut Arc<UiSnapshot>,
            rev: &mut u64, facts: &mut layer_ui::ChromeFacts, outcomes: Vec<crate::host::UiEventOutcome>,
            extra: Vec<UiAction>| -> Option<(ctk_scene::SurfaceEntry, Rect)>
        {
            let mut actions = Vec::new();
            for out in outcomes {
                for op in out.ops {
                    match op {
                        crate::host::AppOutputOp::Action(crate::SessionCommand::Chrome { event, facts: next, viewport: vp }) => {
                            *facts = next.clone();
                            let _ = s.input(layer_ui::UiInput::Chrome { event, facts: next, viewport: vp }).unwrap();
                        }
                        crate::host::AppOutputOp::Action(crate::SessionCommand::Ui { action: a, .. }) => actions.push(a),
                        _ => {}
                    }
                }
            }
            actions.extend(extra);
            for action in actions {
                *rev += 1;
                let change = s.dispatch(action).unwrap();
                *snap = Arc::new(snap.publish_session(s, change, *rev));
            }
            host.update_snapshot(snap.clone(), *rev);
            let mut transient = None;
            for _ in 0..3 {
                *rev += 1;
                let built = host.build_scene(viewport, 1.0, Some(true), *rev);
                transient = built.scene.hit_regions.popover().map(|p| {
                    (p, built.scene.hit_regions.surface_bounds(p.id).unwrap_or(Rect::ZERO))
                });
                if let Some((event, next, vp)) = built.chrome {
                    *facts = next.clone();
                    let _ = s.input(layer_ui::UiInput::Chrome { event, facts: next, viewport: vp }).unwrap();
                }
                if built.actions.is_empty() {
                    break;
                }
                for action in built.actions {
                    *rev += 1;
                    let change = s.dispatch(action).unwrap();
                    *snap = Arc::new(snap.publish_session(s, change, *rev));
                }
                host.update_snapshot(snap.clone(), *rev);
            }
            transient
        };

        for touch in [false, true] {
            let (mut s, mut host, mut snap, mut rev) = sketch_host(viewport);
            let mut facts = layer_ui::ChromeFacts::default();
            sync_chrome(&mut s, &mut host, &mut snap, &mut rev, &mut facts, vec![], vec![
                UiAction::Layer { action: layer_ui::LayerAction::Tool { tool: layer_ui::LayerCanvasTool::Gradient { shape: layer_core::GradientShape::Linear } } },
            ]);
            let bar_rect = host.latest_layout().hits.iter().find_map(|(r, hit)| {
                host.latest_layout().parts.with_panel(*hit, |_, part| match part {
                    PanelPart::GradientBar { .. } => Some(*r),
                    _ => None,
                }).flatten()
            }).expect("gradient bar mounted");
            let track = layer_ui::GradientTrack::new(bar_rect.width);
            let mid = [bar_rect.x + track.x(0.5), bar_rect.y + bar_rect.height * 0.5];
            let add_down = host.dispatch_pointer(pointer(touch, PointerPhase::Down, mid, 100));
            let add_up = host.dispatch_pointer(pointer(touch, PointerPhase::Up, mid, 120));
            sync_chrome(&mut s, &mut host, &mut snap, &mut rev, &mut facts, vec![add_down, add_up], vec![]);
            assert_eq!(tool_grad(&s).stops.len(), 3);

            let (_, more_rect) = a11y_bounds(&mut host, "settings-bar-more").expect("more button");
            let more_pos = [more_rect.x + more_rect.width * 0.5, more_rect.y + more_rect.height * 0.5];
            let open_down = host.dispatch_pointer(pointer(touch, PointerPhase::Down, more_pos, 200));
            let open_up = host.dispatch_pointer(pointer(touch, PointerPhase::Up, more_pos, 220));
            let transient = sync_chrome(&mut s, &mut host, &mut snap, &mut rev, &mut facts, vec![open_down, open_up], vec![])
                .expect("open ⋮ registers nonmodal transient");
            assert!(facts.popup_open, "opening ⋮ reports popup_open = true");

            let pop_grad = host.latest_layout().hits.iter().filter_map(|(r, hit)| {
                host.latest_layout().parts.with_panel(*hit, |_, part| match part {
                    PanelPart::GradientBar { tap_color: Some(_), .. } if (r.y - bar_rect.y).abs() > 10.0 => Some(*r),
                    _ => None,
                }).flatten()
            }).last().expect("gradient strip in ⋮");
            let pop_track = layer_ui::GradientTrack::new(pop_grad.width);
            let stop_pos = [pop_grad.x + pop_track.x(tool_grad(&s).stops[1].position), pop_grad.y + pop_grad.height * 0.5];
            let tap_down = host.dispatch_pointer(pointer(touch, PointerPhase::Down, stop_pos, 300));
            let tap_up = host.dispatch_pointer(pointer(touch, PointerPhase::Up, stop_pos, 320));
            sync_chrome(&mut s, &mut host, &mut snap, &mut rev, &mut facts, vec![tap_down, tap_up], vec![]);

            let req_id = s.state().requests.iter().rev().find_map(|r| match &r.kind {
                layer_ui::HostRequestKind::GradientColor { target, .. } if target.index == 1 => Some(r.id),
                _ => None,
            }).expect("gradient color request for stop 1");
            let open_transient = sync_chrome(&mut s, &mut host, &mut snap, &mut rev, &mut facts, vec![], vec![
                UiAction::ColorEditor { action: layer_ui::ColorEditorDialogAction::Open { request: req_id } },
            ]);

            let ce_id = s.color_editor_view().unwrap().id;
            let green = layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [43.0 / 255.0, 188.0 / 255.0, 94.0 / 255.0, 1.0]).unwrap();
            let outside_dismiss = open_transient.or(Some(transient))
                .filter(|(_, bounds)| !bounds.contains([450.0, 480.0]))
                .map(|(t, _)| host.dismiss_transient(Some(t.id.value)));
            sync_chrome(&mut s, &mut host, &mut snap, &mut rev, &mut facts, outside_dismiss.into_iter().collect(), vec![
                UiAction::ColorEditor { action: layer_ui::ColorEditorDialogAction::Edit { id: ce_id, action: layer_ui::ColorEditorAction::Color { color: green } } },
            ]);
            let expected_color = s.color_editor_view().unwrap().form.editor.value;
            let after_apply = sync_chrome(&mut s, &mut host, &mut snap, &mut rev, &mut facts, vec![], vec![
                UiAction::ColorEditor { action: layer_ui::ColorEditorDialogAction::Apply { id: ce_id } },
            ]);
            assert_eq!(tool_grad(&s).stops[1].color, expected_color);
            assert!(after_apply.is_none(), "⋮ is closed after Use Color");
            assert!(!facts.popup_open, "touch={touch}: popup_open must return to false once Color Editor closes");

            assert!(canvas_contact_admitted(&mut s, facts), "touch={touch}: first canvas contact after Use Color must not be swallowed");
        }

        let (mut paint_s, mut paint_host) = build_host();
        let mut paint_snap = Arc::new(snapshot_of(&mut paint_s));
        let mut paint_rev = 10;
        let mut paint_facts = layer_ui::ChromeFacts::default();
        sync_chrome(&mut paint_s, &mut paint_host, &mut paint_snap, &mut paint_rev, &mut paint_facts, vec![], vec![
            UiAction::Layer { action: layer_ui::LayerAction::Tool { tool: layer_ui::LayerCanvasTool::Gradient { shape: layer_core::GradientShape::Linear } } },
        ]);
        let panel_grad = paint_host.latest_layout().hits.iter().find_map(|(r, hit)| {
            paint_host.latest_layout().parts.with_panel(*hit, |_, part| match part {
                PanelPart::GradientBar { .. } => Some(*r),
                _ => None,
            }).flatten()
        }).expect("Paint tool panel gradient bar");
        let panel_track = layer_ui::GradientTrack::new(panel_grad.width);
        let pmid = [panel_grad.x + panel_track.x(0.5), panel_grad.y + panel_grad.height * 0.5];
        let d1 = paint_host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pmid, viewport, 100));
        let u1 = paint_host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, pmid, viewport, 120));
        sync_chrome(&mut paint_s, &mut paint_host, &mut paint_snap, &mut paint_rev, &mut paint_facts, vec![d1, u1], vec![]);
        let (_, swatch_rect) = a11y_bounds(&mut paint_host, "gradient-stop-color").expect("Paint tool panel stop color swatch");
        let click_swatch = click_center(&mut paint_host, swatch_rect, 200);
        sync_chrome(&mut paint_s, &mut paint_host, &mut paint_snap, &mut paint_rev, &mut paint_facts, vec![click_swatch], vec![]);
        let paint_req = paint_s.state().requests.iter().rev().find_map(|r| match &r.kind {
            layer_ui::HostRequestKind::GradientColor { target, .. } if target.index == 1 => Some(r.id),
            _ => None,
        }).expect("Paint gradient color request");
        let green = layer_core::color::RgbColor::new(layer_core::color::RgbSpace::Srgb, [43.0 / 255.0, 188.0 / 255.0, 94.0 / 255.0, 1.0]).unwrap();
        sync_chrome(&mut paint_s, &mut paint_host, &mut paint_snap, &mut paint_rev, &mut paint_facts, vec![], vec![
            UiAction::ColorEditor { action: layer_ui::ColorEditorDialogAction::Open { request: paint_req } },
        ]);
        let paint_ce_id = paint_s.color_editor_view().unwrap().id;
        sync_chrome(&mut paint_s, &mut paint_host, &mut paint_snap, &mut paint_rev, &mut paint_facts, vec![], vec![
            UiAction::ColorEditor { action: layer_ui::ColorEditorDialogAction::Edit { id: paint_ce_id, action: layer_ui::ColorEditorAction::Color { color: green } } },
            UiAction::ColorEditor { action: layer_ui::ColorEditorDialogAction::Apply { id: paint_ce_id } },
        ]);
        assert!(!paint_facts.popup_open);
        assert!(canvas_contact_admitted(&mut paint_s, paint_facts), "Paint Tool panel gradient contact is admitted immediately");
    }

    #[test]
    fn settings_bar_more_closing_mid_contact_ends_active_contact_once() {
        let viewport = [1280.0, 800.0];
        let is_grad_cancel = |a: &UiAction| matches!(
            a,
            UiAction::Control { input: layer_ui::ControlInput::Cancel { .. } }
        );
        let is_slider_cancel = |a: &UiAction| matches!(
            a,
            UiAction::Control { input: layer_ui::ControlInput::Cancel { .. } }
        );
        let open_linear_more = || {
            let (mut s, mut host, mut snap, mut rev) = sketch_host(viewport);
            sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, [
                UiAction::Layer { action: layer_ui::LayerAction::Tool { tool: layer_ui::LayerCanvasTool::Gradient { shape: layer_core::GradientShape::Linear } } },
            ]);
            let (_, more_rect) = a11y_bounds(&mut host, "settings-bar-more").expect("more button");
            let _ = click_center(&mut host, more_rect, 100);
            rev += 1;
            let built = host.build_scene(viewport, 1.0, Some(true), rev);
            let generation = built.scene.hit_regions.popover().expect("⋮ transient").id.value;
            let bar_rect = host.latest_layout().hits.iter().find_map(|(r, hit)| {
                host.latest_layout().parts.with_panel(*hit, |_, part| match part {
                    PanelPart::GradientBar { .. } => Some(*r),
                    _ => None,
                }).flatten()
            }).expect("bar gradient");
            let pop_grad = host.latest_layout().hits.iter().filter_map(|(r, hit)| {
                host.latest_layout().parts.with_panel(*hit, |_, part| match part {
                    PanelPart::GradientBar { tap_color: Some(_), .. } if (r.y - bar_rect.y).abs() > 10.0 => Some(*r),
                    _ => None,
                }).flatten()
            }).last().expect("⋮ gradient");
            (s, host, snap, rev, generation, pop_grad)
        };

        let (mut s, mut host, _snap, mut rev, generation, pop_grad) = open_linear_more();
        let mid = [pop_grad.x + pop_grad.width * 0.5, pop_grad.y + pop_grad.height * 0.5];
        let down = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, mid, viewport, 200));
        for a in down.into_ui_actions() { s.dispatch(a).unwrap(); }
        let dismiss = host.dismiss_transient(Some(generation));
        let dismiss_actions: Vec<_> = dismiss.into_ui_actions().collect();
        assert_eq!(dismiss_actions.iter().filter(|a| is_grad_cancel(a)).count(), 1, "tap outside emits Cancel once: {dismiss_actions:?}");
        for a in dismiss_actions { s.dispatch(a).unwrap(); }
        rev += 1;
        let built = host.build_scene(viewport, 1.0, Some(true), rev);
        assert_eq!(built.actions.iter().filter(|a| is_grad_cancel(a)).count(), 0, "unmount does not duplicate Cancel");
        assert!(!host.has_active_drag(), "capture released on tap outside");
        assert!(s.dispatch(UiAction::Invoke { command: CommandId::SelectAll }).is_ok(), "session is idle after tap-outside Cancel");

        let (mut s, mut host, mut snap, mut rev, _, pop_grad) = open_linear_more();
        let mid = [pop_grad.x + pop_grad.width * 0.5, pop_grad.y + pop_grad.height * 0.5];
        let down = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, mid, viewport, 200));
        for a in down.into_ui_actions() { s.dispatch(a).unwrap(); }
        let change = s.dispatch(UiAction::Invoke { command: CommandId::Pen }).unwrap();
        rev += 1;
        snap = Arc::new(snap.publish_session(&mut s, change, rev));
        host.update_snapshot(snap.clone(), rev);
        rev += 1;
        let built = host.build_scene(viewport, 1.0, Some(true), rev);
        assert_eq!(built.actions.iter().filter(|a| is_grad_cancel(a)).count(), 0);
        assert!(!host.has_active_drag() && !host.has_pointer_capture(), "tool switch releases popover capture");
        assert!(s.dispatch(UiAction::Invoke { command: CommandId::SelectAll }).is_ok(), "session ended gradient contact on tool switch");

        let (mut s, mut host, mut snap, mut rev, _, pop_grad) = open_linear_more();
        let mid = [pop_grad.x + pop_grad.width * 0.5, pop_grad.y + pop_grad.height * 0.5];
        let down = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, mid, viewport, 200));
        let up = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, mid, viewport, 210));
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, down.into_ui_actions().chain(up.into_ui_actions()));
        let key_down = host.key_press(&key_press(ctk::text_edit::KEYSYM_RIGHT, ""), ctk::KeyPhase::Down(None), 250);
        for a in key_down.into_ui_actions() { s.dispatch(a).unwrap(); }
        let esc = host.key_event(&key_press(KEYSYM_ESCAPE, ""), 280);
        let esc_actions: Vec<_> = esc.into_ui_actions().collect();
        assert_eq!(esc_actions.iter().filter(|a| is_grad_cancel(a)).count(), 1, "Escape ends held gradient key once: {esc_actions:?}");
        for a in esc_actions { s.dispatch(a).unwrap(); }
        rev += 1;
        let built = host.build_scene(viewport, 1.0, Some(true), rev);
        assert_eq!(built.actions.iter().filter(|a| is_grad_cancel(a)).count(), 0, "unmount after Escape does not duplicate Cancel");
        assert!(s.dispatch(UiAction::Invoke { command: CommandId::SelectAll }).is_ok(), "session is idle after Escape Cancel");

        let (mut s, mut host, mut snap, mut rev, _, pop_grad) = open_linear_more();
        s.dispatch(UiAction::ColorSlotMenu { slot: layer_ui::ColorSlot::Foreground, library: false }).unwrap();
        let slot_req = s.state().requests.iter().rev().find_map(|r| match r.kind {
            layer_ui::HostRequestKind::ColorSlot { .. } => Some(r.id),
            _ => None,
        }).expect("color slot request");
        let mid = [pop_grad.x + pop_grad.width * 0.5, pop_grad.y + pop_grad.height * 0.5];
        let down = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, mid, viewport, 200));
        for a in down.into_ui_actions() { s.dispatch(a).unwrap(); }
        let change = s.dispatch(UiAction::ColorEditor { action: layer_ui::ColorEditorDialogAction::Open { request: slot_req } }).unwrap();
        rev += 1;
        snap = Arc::new(snap.publish_session(&mut s, change, rev));
        host.update_snapshot(snap.clone(), rev);
        rev += 1;
        let built = host.build_scene(viewport, 1.0, Some(true), rev);
        assert_eq!(built.actions.iter().filter(|a| is_grad_cancel(a)).count(), 1, "opening Color Editor closes ⋮ and emits Cancel once: {:?}", built.actions);
        for a in built.actions { s.dispatch(a).unwrap(); }
        assert!(!host.has_active_drag());
        assert!(s.dispatch(UiAction::Invoke { command: CommandId::SelectAll }).is_ok());

        let (mut s, mut host, _snap, mut rev, generation, _) = open_linear_more();
        let opacity_slider = host.latest_layout().hits.iter().filter_map(|(r, hit)| {
            host.latest_layout().parts.with_panel(*hit, |_, part| match part {
                PanelPart::Slider { id: SliderId::ToolSetting("opacity"), .. } => Some(*r),
                _ => None,
            }).flatten()
        }).last().expect("⋮ opacity slider");
        let sdown = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [opacity_slider.x + 12.0, opacity_slider.y + opacity_slider.height * 0.5], viewport, 300));
        for a in sdown.into_ui_actions() { s.dispatch(a).unwrap(); }
        let sdismiss = host.dismiss_transient(Some(generation));
        let sdismiss_actions: Vec<_> = sdismiss.into_ui_actions().collect();
        assert_eq!(sdismiss_actions.iter().filter(|a| is_slider_cancel(a)).count(), 1, "tap outside ends slider contact once: {sdismiss_actions:?}");
        for a in sdismiss_actions { s.dispatch(a).unwrap(); }
        rev += 1;
        let built = host.build_scene(viewport, 1.0, Some(true), rev);
        assert_eq!(built.actions.iter().filter(|a| is_slider_cancel(a)).count(), 0);
        assert!(!host.has_active_drag());

        let (mut s, mut host, mut snap, mut rev) = sketch_host(viewport);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, [
            UiAction::Invoke { command: CommandId::NewVectorLayer },
            UiAction::Layer { action: layer_ui::LayerAction::Tool {
                tool: layer_ui::LayerCanvasTool::Figure {
                    shape: layer_ui::FigureShape::Rectangle,
                    paint: layer_ui::FigurePaint::Outline,
                },
            } },
        ]);
        let (_, more_rect) = a11y_bounds(&mut host, "settings-bar-more").expect("figure more");
        let _ = click_center(&mut host, more_rect, 100);
        rev += 1;
        let _ = host.build_scene(viewport, 1.0, Some(true), rev);
        let opacity_slider = host.latest_layout().hits.iter().filter_map(|(r, hit)| {
            host.latest_layout().parts.with_panel(*hit, |_, part| match part {
                PanelPart::Slider { id: SliderId::ToolSetting("opacity"), .. } => Some(*r),
                _ => None,
            }).flatten()
        }).last().expect("⋮ figure opacity slider");
        let udown = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [opacity_slider.x + 12.0, opacity_slider.y + opacity_slider.height * 0.5], viewport, 200));
        for a in udown.into_ui_actions() { s.dispatch(a).unwrap(); }
        let undo_change = s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
        rev += 1;
        snap = Arc::new(snap.publish_session(&mut s, undo_change, rev));
        host.update_snapshot(snap.clone(), rev);
        rev += 1;
        let built = host.build_scene(viewport, 1.0, Some(true), rev);
        assert_eq!(built.actions.iter().filter(|a| is_slider_cancel(a)).count(), 0);
        assert!(!host.has_active_drag() && !host.has_pointer_capture());

        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, [
            UiAction::Invoke { command: CommandId::NewVectorLayer },
            UiAction::Invoke { command: CommandId::Eraser },
        ]);
        let (_, ve_more) = a11y_bounds(&mut host, "settings-bar-more").expect("vector eraser more");
        let _ = click_center(&mut host, ve_more, 300);
        rev += 1;
        let _ = host.build_scene(viewport, 1.0, Some(true), rev);
        let (_, ve_grip) = a11y_bounds(&mut host, "settings-bar-grip-vector-eraser-mode").expect("vector eraser grip");
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [ve_grip.x + 4.0, ve_grip.y + 4.0], viewport, 310));
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [ve_grip.x + 4.0, ve_grip.y + 20.0], viewport, 320));
        assert!(host.has_active_drag());
        let undo_ve = s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
        rev += 1;
        snap = Arc::new(snap.publish_session(&mut s, undo_ve, rev));
        host.update_snapshot(snap.clone(), rev);
        rev += 1;
        let _ = host.build_scene(viewport, 1.0, Some(true), rev);
        assert!(!host.has_active_drag() && !host.popup_open());
    }

    #[test]
    fn settings_bar_more_grip_focuses_on_click_and_a11y_and_moves_with_arrows() {
        let viewport = [1280.0, 800.0];
        let (mut s, mut host, mut snap, mut rev) = sketch_host(viewport);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, [UiAction::Invoke { command: CommandId::Fill }]);
        let (_, more_rect) = a11y_bounds(&mut host, "settings-bar-more").expect("more button");
        let _ = click_center(&mut host, more_rect, 100);
        rev += 1;
        let _ = host.build_scene(viewport, 1.0, Some(true), rev);

        let tree = host.build_accessibility_tree();
        let grips: Vec<_> = tree.nodes.iter()
            .filter(|(_, n)| n.author_id().is_some_and(|id| id.starts_with("settings-bar-grip-")))
            .collect();
        assert!(!grips.is_empty());
        for (_, node) in &grips {
            assert!(node.supports_action(accesskit::Action::Focus), "grip {:?} must support Action::Focus", node.author_id());
        }

        let (tol_node, tol_rect) = a11y_bounds(&mut host, "settings-bar-grip-tolerance").expect("tolerance grip");
        let click_grip = click_center(&mut host, tol_rect, 200);
        assert!(click_grip.consumed);
        assert_eq!(host.focused_a11y_node(), Some(tol_node), "clicking grip focuses it");

        let move_up = host.key_event(&key_press(ctk::text_edit::KEYSYM_UP, ""), 220);
        let up_actions: Vec<_> = move_up.into_ui_actions().collect();
        assert!(up_actions.iter().any(|a| matches!(
            a,
            UiAction::Customize { action: CustomizationAction::SetBarSettings { key, entries } }
                if key == "fill" && entries[1].id == "tolerance" && entries[2].id == "close-gaps"
        )), "Up moves Tolerance above Close gaps: {up_actions:?}");
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, up_actions);
        assert_eq!(host.focused_a11y_node(), Some(tol_node), "focus stays on Tolerance grip after Up");

        let move_down = host.key_event(&key_press(ctk::text_edit::KEYSYM_DOWN, ""), 260);
        let down_actions: Vec<_> = move_down.into_ui_actions().collect();
        assert!(down_actions.iter().any(|a| matches!(
            a,
            UiAction::Customize { action: CustomizationAction::SetBarSettings { key, entries } }
                if key == "fill" && entries[1].id == "close-gaps" && entries[2].id == "tolerance"
        )), "Down moves Tolerance back below Close gaps: {down_actions:?}");
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, down_actions);
        assert_eq!(host.focused_a11y_node(), Some(tol_node), "focus stays on Tolerance grip after Down");

        let (gaps_node, _) = a11y_bounds(&mut host, "settings-bar-grip-close-gaps").expect("close-gaps grip");
        let _ = host.apply_accessibility_action(accesskit::ActionRequest {
            action: accesskit::Action::Focus,
            target_tree: accesskit::TreeId::ROOT,
            target_node: gaps_node,
            data: None,
        }, 300);
        assert_eq!(host.focused_a11y_node(), Some(gaps_node));
        let gaps_up = host.key_event(&key_press(ctk::text_edit::KEYSYM_UP, ""), 320);
        let gaps_actions: Vec<_> = gaps_up.into_ui_actions().collect();
        assert!(gaps_actions.iter().any(|a| matches!(
            a,
            UiAction::Customize { action: CustomizationAction::SetBarSettings { key, entries } }
                if key == "fill" && entries[0].id == "close-gaps" && entries[1].id == "selection-source"
        )), "Up moves a11y-focused Close gaps above Selection source: {gaps_actions:?}");
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, gaps_actions);
        assert_eq!(host.focused_a11y_node(), Some(gaps_node), "focus stays on Close gaps grip after Up");
    }

    #[test]
    fn settings_bar_move_entry_agrees_across_drag_keys_and_screen_reader() {
        let viewport = [1280.0, 800.0];
        let extract_entries = |actions: Vec<UiAction>| -> Vec<BarEntry> {
            actions.into_iter().find_map(|a| match a {
                UiAction::Customize { action: CustomizationAction::SetBarSettings { key, entries } } if key == "fill" => Some(entries),
                _ => None,
            }).expect("SetBarSettings for fill")
        };

        let run_move = |mode: &str, down: bool| -> Vec<BarEntry> {
            let (mut s, mut host, mut snap, mut rev) = sketch_host(viewport);
            sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, [UiAction::Invoke { command: CommandId::Fill }]);
            let bar = snap.bar_view(CanvasBarSlot::Settings).expect("fill bar");
            assert!(bar.entries.iter().find(|e| e.id == "edge_offset").unwrap().item.is_none(), "edge_offset starts unavailable");
            let (_, more_rect) = a11y_bounds(&mut host, "settings-bar-more").expect("more button");
            let _ = click_center(&mut host, more_rect, 100);
            rev += 1;
            let _ = host.build_scene(viewport, 1.0, Some(true), rev);

            let (src_id, dst_id) = if down {
                ("settings-bar-grip-region-edges", "settings-bar-grip-smooth_region_edges")
            } else {
                ("settings-bar-grip-smooth_region_edges", "settings-bar-grip-region-edges")
            };
            let (src_node, src_rect) = a11y_bounds(&mut host, src_id).expect("source grip");
            let (_, dst_rect) = a11y_bounds(&mut host, dst_id).expect("dest grip");
            let actions: Vec<_> = match mode {
                "drag" => {
                    let target_y = if down { dst_rect.max_y() + 8.0 } else { dst_rect.y - 8.0 };
                    let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [src_rect.x + 4.0, src_rect.y + 4.0], viewport, 200));
                    let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [src_rect.x + 4.0, target_y], viewport, 220));
                    host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [src_rect.x + 4.0, target_y], viewport, 240)).into_ui_actions().collect()
                }
                "key" => {
                    let _ = click_center(&mut host, src_rect, 200);
                    assert_eq!(host.focused_a11y_node(), Some(src_node));
                    let sym = if down { ctk::text_edit::KEYSYM_DOWN } else { ctk::text_edit::KEYSYM_UP };
                    host.key_event(&key_press(sym, ""), 220).into_ui_actions().collect()
                }
                "a11y" => {
                    let act = if down { BAR_A11Y_MOVE_DOWN } else { BAR_A11Y_MOVE_UP };
                    host.apply_accessibility_action(accesskit::ActionRequest {
                        action: accesskit::Action::CustomAction,
                        target_tree: accesskit::TreeId::ROOT,
                        target_node: src_node,
                        data: Some(accesskit::ActionData::CustomAction(act)),
                    }, 220).into_ui_actions().collect()
                }
                _ => unreachable!(),
            };
            let saved = extract_entries(actions.clone());
            sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, actions);
            if mode != "drag" {
                assert_eq!(host.focused_a11y_node(), Some(src_node), "{mode} keeps focus on moved grip");
            }
            if down {
                sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, [UiAction::Invoke { command: CommandId::EdgesGrowShrink }]);
                let ids: Vec<_> = snap.bar_view(CanvasBarSlot::Settings).unwrap().entries.iter().map(|e| e.id.as_str()).collect();
                let pos = |id: &str| ids.iter().position(|&x| x == id).unwrap();
                assert!(pos("edge_offset") < pos("smooth_region_edges") && pos("smooth_region_edges") < pos("region-edges"), "{mode}: {ids:?}");
            }
            saved
        };

        let (drag_down, key_down, a11y_down) = (run_move("drag", true), run_move("key", true), run_move("a11y", true));
        assert_eq!(drag_down, key_down, "drag and keyboard down must save the same order");
        assert_eq!(key_down, a11y_down, "keyboard and screen reader down must save the same order");

        let (drag_up, key_up, a11y_up) = (run_move("drag", false), run_move("key", false), run_move("a11y", false));
        assert_eq!(drag_up, key_up, "drag and keyboard up must save the same order");
        assert_eq!(key_up, a11y_up, "keyboard and screen reader up must save the same order");
        let pos_up = |id: &str| drag_up.iter().position(|e| e.id == id).unwrap();
        assert!(pos_up("smooth_region_edges") < pos_up("region-edges") && pos_up("region-edges") < pos_up("edge_offset"));
    }

    #[test]
    fn shared_property_controls_agree_across_panel_drawer_and_tile_and_show_action_names_once() {
        let viewport = [1440.0, 2200.0];
        let (mut s, mut host, mut snap, mut rev) = sketch_host(viewport);
        const MENU_FONT: &[u8] = include_bytes!("../../../layer-ui-kit/fonts/noto-sans-cjk/NotoSansCJK-VF-Subset.otf");
        let fonts = Arc::new(layer_ui::font_files::LibraryFonts::new(MENU_FONT));
        let layout: Arc<dyn layer_ui::TextLayout> = Arc::new(layer_ui::Typesetter::new(fonts.clone()));
        s.install_text_layout(&layout);
        s.dispatch(UiAction::Customize { action: CustomizationAction::SetPanelVisible { panel: Panel::Properties, visible: true } }).unwrap();
        if let Some(group) = s.state().workspace.layout.panel_group(Panel::Properties) {
            s.dispatch(UiAction::SelectPanelTab { group, panel: Panel::Properties }).unwrap();
        }
        let drain_sync = |s: &mut UiSession<TestRenderer>, host: &mut WorkspaceHost, snap: &mut Arc<UiSnapshot>, rev: &mut u64, actions: Vec<UiAction>| {
            for action in actions {
                s.dispatch(action).unwrap();
            }
            while let Some(job) = s.take_text_layout() {
                let _ = s.finish_text_layout(job.run());
                let mut loaded = false;
                while let Some(file) = fonts.next_file() {
                    if let layer_ui::font_files::FontPlace::Packaged(name) = file.place.clone() {
                        let path = format!("{}/../../assets/{}", env!("CARGO_MANIFEST_DIR"), name.replace("fonts/", "fonts/library/"));
                        fonts.arrived(file, std::fs::read(path).ok().and_then(|b| layer_ui::font_files::unpack_font(b).ok()).map(Into::into));
                        loaded = true;
                    }
                }
                if loaded {
                    s.fonts_arrived();
                }
            }
            *rev += 1;
            *snap = Arc::new(snapshot_of(s));
            sync_sketch(s, host, snap, rev, viewport, []);
        };
        let click_at = |host: &mut WorkspaceHost, rect: Rect, t: u64| {
            let pos = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
            let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pos, viewport, t));
            host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, pos, viewport, t + 1))
        };
        let a11y_info = |host: &mut WorkspaceHost, author: &str| -> (Option<Rect>, String, bool, Option<accesskit::HasPopup>) {
            let tree = host.build_accessibility_tree();
            let (_, node) = tree.nodes.iter().find(|(_, n)| n.author_id() == Some(author))
                .unwrap_or_else(|| panic!("missing a11y node '{author}'"));
            let r = node.bounds().map(|b| Rect::new(b.x0 as f32, b.y0 as f32, (b.x1 - b.x0) as f32, (b.y1 - b.y0) as f32));
            (r, node.label().unwrap_or("").to_owned(), !node.is_disabled(), node.has_popup())
        };
        let open_more = |host: &mut WorkspaceHost, rev: &mut u64, t: u64| {
            let (_, more_r) = a11y_bounds(host, "settings-bar-more").expect("more button");
            let _ = click_at(host, more_r, t);
            *rev += 1;
            host.build_scene(viewport, 1.0, Some(true), *rev)
        };

        drain_sync(&mut s, &mut host, &mut snap, &mut rev, vec![
            UiAction::Text { action: layer_ui::TextAction::New },
            UiAction::Text { action: layer_ui::TextAction::Paste { text: "東京".into() } },
        ]);
        let mut entries: Vec<_> = snap.bar_view(CanvasBarSlot::Settings).unwrap().entries.iter()
            .map(|e| BarEntry { id: e.id.clone(), visible: e.visible }).collect();
        let top_ids = ["text-font", "text_reading", "text_letter_send_back", "text_letter_bring_forward", "text_letter_reset"];
        for (dest, id) in top_ids.iter().enumerate() {
            let idx = entries.iter().position(|e| e.id == *id).unwrap_or_else(|| panic!("missing '{id}'"));
            let mut moved = entries.remove(idx);
            moved.visible = true;
            entries.insert(dest, moved);
        }
        drain_sync(&mut s, &mut host, &mut snap, &mut rev, vec![
            UiAction::Customize { action: CustomizationAction::SetBarSettings { key: "text".into(), entries } },
        ]);
        let _ = open_more(&mut host, &mut rev, 100);

        fn unwrap_action(a: &UiAction) -> &UiAction {
            match a {
                UiAction::Control { input: layer_ui::ControlInput::Activate { action, .. } } => action.as_ref(),
                other => other,
            }
        }
        let close_more = |host: &mut WorkspaceHost, rev: &mut u64, t: u64| {
            let _ = host.key_event(&key_press(KEYSYM_ESCAPE, ""), t);
            *rev += 1;
            host.build_scene(viewport, 1.0, Some(true), *rev);
        };

        for (panel_id, drawer_id, tile_id) in [
            ("property-text_font", "settings-bar-popover-text-font", "settings-bar-text-font"),
        ] {
            let (pr, _, pe, pp) = a11y_info(&mut host, panel_id);
            let (dr, _, de, dp) = a11y_info(&mut host, drawer_id);
            let (tr, _, te, tp) = a11y_info(&mut host, tile_id);
            assert!(pe && de && te);
            assert_eq!((pp, dp, tp), (Some(accesskit::HasPopup::Menu), Some(accesskit::HasPopup::Menu), Some(accesskit::HasPopup::Menu)));
            for (where_name, rect, tick) in [("panel", pr.unwrap(), 110), ("drawer", dr.unwrap(), 120), ("tile", tr.unwrap(), 130)] {
                let acts: Vec<_> = click_at(&mut host, rect, tick).into_ui_actions().collect();
                assert!(acts.iter().map(unwrap_action).any(|a| matches!(a, UiAction::Text { action: layer_ui::TextAction::Fonts { .. } })), "{where_name} font opens picker: {acts:?}");
            }
        }
        for key in ["text_letter_send_back", "text_letter_bring_forward", "text_letter_reset"] {
            let (_, _, pe, _) = a11y_info(&mut host, &format!("property-{key}"));
            let (_, _, de, _) = a11y_info(&mut host, &format!("settings-bar-popover-{key}"));
            let (_, _, te, _) = a11y_info(&mut host, &format!("settings-bar-{key}"));
            assert!(!pe && !de && !te, "{key} disabled before letter shift across panel/drawer/tile");
        }

        let layer = s.state().layer_properties.layer.expect("text layer");
        drain_sync(&mut s, &mut host, &mut snap, &mut rev, vec![
            UiAction::Text { action: layer_ui::TextAction::SelectAll },
            UiAction::Effect { action: EffectAction::Set { layer, key: "text_letter_rotation".into(), value: layer_core::EffectValue::Number(15.0) } },
        ]);
        rev += 1;
        let built = host.build_scene(viewport, 1.0, Some(true), rev);
        let popover_bounds = host.latest_layout().settings_bar_popover.expect("open text drawer bounds");
        let drawer_texts: Vec<String> = built.scene.display_list.commands.iter().filter_map(|cmd| {
            let ctk_scene::DrawCmd::TextRun(run) = cmd else { return None };
            let wb = cmd.world_bounds(&built.scene.transforms);
            let center = [wb.x + wb.width * 0.5, wb.y + wb.height * 0.5];
            popover_bounds.contains(center).then(|| run.text.to_string())
        }).collect();
        for (key, expected_action) in [
            ("text_reading", UiAction::Text { action: layer_ui::TextAction::OpenReading }),
            ("text_letter_send_back", UiAction::Text { action: layer_ui::TextAction::SendLetterBack }),
            ("text_letter_bring_forward", UiAction::Text { action: layer_ui::TextAction::BringLetterForward }),
            ("text_letter_reset", UiAction::Text { action: layer_ui::TextAction::ResetLetter }),
        ] {
            let (pr, pl, pe, _) = a11y_info(&mut host, &format!("property-{key}"));
            let (dr, dl, de, _) = a11y_info(&mut host, &format!("settings-bar-popover-{key}"));
            let (tr, tl, te, _) = a11y_info(&mut host, &format!("settings-bar-{key}"));
            assert!(pe && de && te, "{key} enabled across panel/drawer/tile");
            assert_eq!((&pl, &dl, &tl), (&pl, &pl, &pl));
            assert_eq!(
                drawer_texts.iter().filter(|t| t.as_str() == pl.as_str()).count(),
                1,
                "action row '{pl}' must show its name once in the drawer, got {drawer_texts:?}"
            );
            for (where_name, rect, tick) in [("panel", pr.unwrap(), 200), ("drawer", dr.unwrap(), 210), ("tile", tr.unwrap(), 220)] {
                let acts: Vec<_> = click_at(&mut host, rect, tick).into_ui_actions().collect();
                assert!(acts.iter().map(unwrap_action).any(|a| *a == expected_action), "{where_name}/{key} action {acts:?}");
            }
        }
        drain_sync(&mut s, &mut host, &mut snap, &mut rev, vec![UiAction::Text { action: layer_ui::TextAction::Done }]);

        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, [
            UiAction::Effect { action: EffectAction::TryFilter { effect: "paper".into() } },
        ]);
        let _ = open_more(&mut host, &mut rev, 300);
        let (dr, dl, de, dp) = a11y_info(&mut host, "settings-bar-popover-texture");
        let (tr, tl, te, tp) = a11y_info(&mut host, "settings-bar-texture");
        assert!(de && te && dl == tl && dp == Some(accesskit::HasPopup::Menu) && tp == Some(accesskit::HasPopup::Menu));
        let drawer_paper: Vec<_> = click_at(&mut host, dr.unwrap(), 310).into_ui_actions().collect();
        assert!(drawer_paper.iter().map(unwrap_action).any(|a| matches!(a, UiAction::PaperPicker { action: layer_ui::PaperPickerAction::Open { .. } })), "drawer paper: {drawer_paper:?}");
        close_more(&mut host, &mut rev, 315);
        let tile_paper: Vec<_> = click_at(&mut host, tr.unwrap(), 320).into_ui_actions().collect();
        assert!(tile_paper.iter().map(unwrap_action).any(|a| matches!(a, UiAction::PaperPicker { action: layer_ui::PaperPickerAction::Open { .. } })), "tile paper: {tile_paper:?}");
        let (_, cancel_r) = a11y_bounds(&mut host, "settings-bar-filter-cancel").expect("cancel paper");
        let cancel_acts: Vec<_> = click_at(&mut host, cancel_r, 330).into_ui_actions().collect();
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, cancel_acts.into_iter().chain([
            UiAction::Effect { action: EffectAction::Insert { effect: "paper".into() } },
        ]));
        let (pr, pl, pe, pp) = a11y_info(&mut host, "property-texture");
        assert!(pe && pl == dl && pp == Some(accesskit::HasPopup::Menu));
        let panel_paper: Vec<_> = click_at(&mut host, pr.unwrap(), 340).into_ui_actions().collect();
        assert!(panel_paper.iter().map(unwrap_action).any(|a| matches!(a, UiAction::PaperPicker { action: layer_ui::PaperPickerAction::Open { .. } })));

        for (effect, bar_key, panel_key) in [("gaussian_blur", "sigma", "sigma"), ("curves", "rgb", "rgb")] {
            sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, [
                UiAction::Effect { action: EffectAction::TryFilter { effect: effect.into() } },
            ]);
            let bar_item = snap.bar_view(CanvasBarSlot::Settings).unwrap().entries.iter()
                .find(|e| e.id == bar_key).and_then(|e| e.item.as_ref()).expect("filter bar item").clone();
            assert!(bar_item.is_enabled());
            assert!(snap.controls.resolve_bar_reset(CanvasBarSlot::Settings, bar_key).is_some(), "{effect}/{bar_key} exposes bar reset");
            let _ = open_more(&mut host, &mut rev, 400);
            if effect == "curves" {
                let (dr, _, de, _) = a11y_info(&mut host, "settings-bar-popover-rgb");
                assert!(de);
                let reset_acts: Vec<_> = click_at(&mut host, dr.unwrap(), 410).into_ui_actions().collect();
                assert!(reset_acts.iter().map(unwrap_action).any(|a| matches!(a, UiAction::Effect { action: EffectAction::Reset { key, .. } } if key == "rgb")), "curve drawer reset: {reset_acts:?}");
            }
            close_more(&mut host, &mut rev, 415);
            let (_, cancel_r) = a11y_bounds(&mut host, "settings-bar-filter-cancel").expect("cancel filter");
            let cancel_acts: Vec<_> = click_at(&mut host, cancel_r, 420).into_ui_actions().collect();
            sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, cancel_acts.into_iter().chain([
                UiAction::Effect { action: EffectAction::Insert { effect: effect.into() } },
            ]));
            let panel_ctrl = s.state().layer_properties.controls.iter().find(|c| c.key == panel_key).expect("panel control");
            assert_eq!(!panel_ctrl.disabled, bar_item.is_enabled());
            assert_eq!(panel_ctrl.label.as_str(), bar_item_name(&bar_item));
        }
    }

    #[test]
    fn settings_bar_tool_switch_by_shortcut_finishes_held_slider_and_gradient_stop() {
        let viewport = [1280.0, 800.0];
        let switch_brush = |s: &mut UiSession<TestRenderer>, host: &mut WorkspaceHost, snap: &mut Arc<UiSnapshot>, rev: &mut u64| {
            let key_out = host.key_event(&key_press(b'b' as u32, "b"), *rev + 1);
            assert!(!key_out.consumed);
            let reply = s.input(layer_ui::UiInput::Key {
                key: "b".into(),
                latin: Some("b".into()),
                pressed: true,
                repeat: false,
                modifiers: layer_ui::Modifiers::default(),
                editing: false,
                divider: None,
            }).unwrap();
            assert!(reply.handled);
            *rev += 1;
            *snap = Arc::new(snap.publish_session(s, reply.change, *rev));
            host.update_snapshot(snap.clone(), *rev);
            *rev += 1;
            let built = host.build_scene(viewport, 1.0, Some(true), *rev);
            let actions = built.actions;
            for action in &actions {
                *rev += 1;
                let c = s.dispatch(action.clone()).unwrap();
                *snap = Arc::new(snap.publish_session(s, c, *rev));
            }
            host.update_snapshot(snap.clone(), *rev);
            actions
        };
        let can_undo = |s: &UiSession<TestRenderer>| s.command(CommandId::Undo).enabled;
        let fill_enabled = |s: &UiSession<TestRenderer>| s.command(CommandId::Fill).enabled;

        let (mut s, mut host, mut snap, mut rev) = sketch_host(viewport);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, [UiAction::Invoke { command: CommandId::Fill }]);
        assert!(!can_undo(&s));
        let tol_rect = host.latest_layout().hits.iter().find_map(|(r, hit)| {
            host.latest_layout().parts.with_panel(*hit, |_, part| match part {
                PanelPart::Slider { id: SliderId::ToolSetting("tolerance"), .. } => Some(*r),
                _ => None,
            }).flatten()
        }).expect("settings bar tolerance slider");
        let sy = tol_rect.y + tol_rect.height * 0.5;
        let sdown = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [tol_rect.x + 12.0, sy], viewport, 100));
        for a in sdown.into_ui_actions() { s.dispatch(a).unwrap(); }
        let smove = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [tol_rect.x + tol_rect.width - 8.0, sy], viewport, 120));
        for a in smove.into_ui_actions() { s.dispatch(a).unwrap(); }
        assert!(host.has_pointer_capture());

        let slider_actions = switch_brush(&mut s, &mut host, &mut snap, &mut rev);
        assert!(slider_actions.iter().all(|a| matches!(a, UiAction::MeasureCanvasBar { .. })), "session ended bar slider contact without UI queue: {slider_actions:?}");
        assert!(!host.has_pointer_capture());
        assert!(host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [tol_rect.x + tol_rect.width - 8.0, sy], viewport, 140)).into_ui_actions().next().is_none());
        assert!(s.state().notice.is_none());
        assert!(fill_enabled(&s));
        assert!(!can_undo(&s), "no extra undo step from finished bar slider");

        let (mut s, mut host, mut snap, mut rev) = sketch_host(viewport);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, [UiAction::Layer {
            action: layer_ui::LayerAction::Tool { tool: layer_ui::LayerCanvasTool::Gradient { shape: layer_core::GradientShape::Linear } },
        }]);
        let grad_stops = |s: &UiSession<TestRenderer>| {
            s.state().tool_extra.iter().find_map(|o| match o {
                ToolOption::Gradient(c) => match &c.value {
                    layer_core::EffectValue::Gradient(g) => Some(g.stops.clone()),
                    _ => None,
                },
                _ => None,
            })
        };
        let before_stops = grad_stops(&s).expect("gradient stops");
        assert!(!can_undo(&s));
        let bar_grad = host.latest_layout().hits.iter().find_map(|(r, hit)| {
            host.latest_layout().parts.with_panel(*hit, |_, part| {
                matches!(part, PanelPart::GradientBar { .. }).then_some(*r)
            }).flatten()
        }).expect("settings bar gradient track");
        let gy = bar_grad.y + bar_grad.height * 0.5;
        let gdown = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [bar_grad.x + bar_grad.width * 0.5, gy], viewport, 200));
        for a in gdown.into_ui_actions() { s.dispatch(a).unwrap(); }
        let gmove = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [bar_grad.x + bar_grad.width * 0.75, gy], viewport, 220));
        for a in gmove.into_ui_actions() { s.dispatch(a).unwrap(); }
        let moved_stops = grad_stops(&s).unwrap();
        assert_ne!(moved_stops, before_stops);
        assert!(!fill_enabled(&s), "open gradient stop gesture marks session non-idle");

        let grad_actions = switch_brush(&mut s, &mut host, &mut snap, &mut rev);
        assert!(grad_actions.iter().all(|a| matches!(a, UiAction::MeasureCanvasBar { .. })), "session ended gradient contact without UI queue: {grad_actions:?}");
        assert!(!host.has_pointer_capture());
        assert!(host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [bar_grad.x + bar_grad.width * 0.75, gy], viewport, 240)).into_ui_actions().next().is_none());
        assert!(s.state().notice.is_none());
        assert!(fill_enabled(&s), "gradient stop gesture is closed");
        assert!(!can_undo(&s), "no extra undo step from finished gradient stop");
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, [UiAction::Layer {
            action: layer_ui::LayerAction::Tool { tool: layer_ui::LayerCanvasTool::Gradient { shape: layer_core::GradientShape::Linear } },
        }]);
        assert_eq!(grad_stops(&s).unwrap(), moved_stops, "finished gradient stop keeps moved stops");
    }

    #[test]
    fn tonal_settings_bar_mounts_tone_strip_and_pages_away_from_range_on_phone() {
        let viewport = [1280.0, 800.0];
        let (mut s, mut host, mut snap, mut rev) = sketch_host(viewport);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, [UiAction::Invoke { command: CommandId::TonalSelect }]);

        let tone2 = a11y_bounds(&mut host, "settings-bar-tonal-tones-2").expect("midtones swatch mounted");
        let click_tone = |host: &mut WorkspaceHost, r: Rect, vp: [f32; 2], t: u64| -> Vec<UiAction> {
            let p = [r.x + r.width * 0.5, r.y + r.height * 0.5];
            let mut out: Vec<_> = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, p, vp, t)).into_ui_actions().collect();
            out.extend(host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, p, vp, t + 10)).into_ui_actions());
            out
        };
        let pick_mid = click_tone(&mut host, tone2.1, viewport, 100);
        let preset2_ref = snap.controls.find_action(layer_ui::ControlSurface::SettingsBar, &UiAction::Tonal { action: layer_ui::TonalAction::Preset { index: 2 } });
        assert!(pick_mid.iter().any(|a| matches!(
            a,
            UiAction::Control { input: layer_ui::ControlInput::Activate { source, .. } } if Some(*source) == preset2_ref
        )));
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, pick_mid);

        let custom = a11y_bounds(&mut host, "settings-bar-tonal-tones-5").expect("custom swatch mounted");
        let pick_custom = click_tone(&mut host, custom.1, viewport, 140);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, pick_custom);

        let phone_vp = [390.0, 844.0];
        s.set_viewport(phone_vp, [390, 844]).unwrap();
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, phone_vp, [
            UiAction::Invoke { command: CommandId::ShowToolSettingsBar },
            UiAction::Customize {
                action: CustomizationAction::SetBarSettings {
                    key: "select/tonal".into(),
                    entries: vec![
                        BarEntry { id: "selection-mode".into(), visible: true },
                        BarEntry { id: "tonal-tones".into(), visible: true },
                        BarEntry { id: "tonal".into(), visible: true },
                        BarEntry { id: "tonal_softness".into(), visible: true },
                        BarEntry { id: "selection_feather".into(), visible: false },
                    ],
                },
            },
        ]);
        let fit = snap.settings_bar_fit.as_ref().as_ref().expect("phone tonal fit");
        assert!(fit.more.width > 0.0, "phone tonal bar keeps More");
        assert!(fit.items.iter().any(|i| i.id == "tonal-tones" && i.compact), "narrow phone collapses tone strip to compact dropdown");
        let range_rect = host.latest_layout().hits.iter().find_map(|(r, hit)| {
            host.latest_layout().parts.with_panel(*hit, |_, part| {
                matches!(part, PanelPart::NumericRange { .. }).then_some(*r)
            }).flatten()
        }).expect("tonal range mounted on bar");
        let target_x = range_rect.x + range_rect.width * 0.25;
        let cy = range_rect.y + range_rect.height * 0.5;
        let down = host.dispatch_pointer(PointerEvent::touch(1, PointerPhase::Down, [target_x, cy], phone_vp, 200));
        let mv = host.dispatch_pointer(PointerEvent::touch(1, PointerPhase::Move, [target_x, cy - 30.0], phone_vp, 216));
        let up = host.dispatch_pointer(PointerEvent::touch(1, PointerPhase::Up, [target_x, cy - 36.0], phone_vp, 232));
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, phone_vp, down.into_ui_actions().chain(mv.into_ui_actions()).chain(up.into_ui_actions()));
        assert!(host.latest_layout().hits.iter().any(|(_, hit)| {
            host.latest_layout().parts.with_panel(*hit, |_, part| {
                matches!(part, PanelPart::NumericRange { .. })
            }).unwrap_or(false)
        }), "vertical swipe keeps tonal range mounted instead of paging");
    }

    #[test]
    fn m34_command_bar_more_editors_and_held_drag_interruption() {
        #[derive(Default)]
        struct BoundsRenderer {
            snapshot: Option<layer_render::SnapshotResult>,
            region: Option<layer_render::RegionOutput>,
            baked: Vec<layer_core::ImageTransform>,
        }
        impl layer_render::CanvasRenderer for BoundsRenderer {
            type Error = std::io::Error;
            fn wet_status(&mut self) -> layer_render::WetStatus { Default::default() }
            fn end_wash(&mut self, _: layer_core::SourceTarget, _: layer_core::raster::RasterIdentity) {}
            fn set_display_rate(&mut self, _: u32) {}
            fn resize_surface(&mut self, _: u32, _: u32) -> Result<(), Self::Error> { Ok(()) }
            fn prepare_asset(&mut self, _: &layer_core::AssetId, _: layer_render::HostImage<'_>) -> Result<(), Self::Error> { Ok(()) }
            fn release_asset(&mut self, _: &layer_core::AssetId) {}
            fn submit(&mut self, _: layer_render::FramePacket<'_>) -> Result<(), Self::Error> { Ok(()) }
            fn request_snapshot(&mut self, request: layer_render::SnapshotRequest) -> Result<bool, Self::Error> {
                match request {
                    layer_render::SnapshotRequest::Bounds(_) => {
                        self.snapshot = Some(layer_render::SnapshotResult::Bounds(layer_core::Rect {
                            min: layer_core::Point { x: 100.0, y: 100.0 },
                            max: layer_core::Point { x: 400.0, y: 400.0 },
                        }));
                        Ok(true)
                    }
                    layer_render::SnapshotRequest::TransformPixels(plan) => {
                        self.baked.extend(plan.targets.iter().map(|t| t.geometry.clone()));
                        use layer_core::raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TileBlob, TileKey, TILE_SIZE};
                        let color = plan.scene.view().composition().color;
                        let desc = RasterPlane::Color.descriptor(color);
                        let tile = RasterTile::backed(TileBlob::encode(desc, &vec![150u8; desc.byte_len([TILE_SIZE; 2]).unwrap()]).unwrap());
                        let mut tiles = std::collections::BTreeMap::new();
                        tiles.insert(TileKey { plane: RasterPlane::Color, coordinate: [0, 0] }, tile);
                        let rev = RasterRevision::backed(RasterData { tiles: tiles.into(), watercolor: None });
                        fn fill(edit: &mut layer_core::Edit, rev: &RasterRevision) {
                            match edit {
                                layer_core::Edit::Paint(c) => { if let Some(p) = c.value.as_mut() { p.raster = rev.clone(); } }
                                layer_core::Edit::Batch(edits) => for e in edits { fill(e, rev); },
                                _ => {}
                            }
                        }
                        let mut output = plan.output;
                        fill(&mut output, &rev);
                        self.snapshot = Some(layer_render::SnapshotResult::TransformPixels(output));
                        Ok(true)
                    }
                    _ => Ok(false),
                }
            }
            fn take_snapshot(&mut self) -> Option<Result<layer_render::SnapshotResult, Self::Error>> {
                self.snapshot.take().map(Ok)
            }
            fn request_region(&mut self, request: layer_render::RegionTask) -> Result<bool, Self::Error> {
                let request_id = match request {
                    layer_render::RegionTask::Mask(r)
                    | layer_render::RegionTask::Fill { request: r, .. }
                    | layer_render::RegionTask::FlatAreas(r) => r.request_id,
                    layer_render::RegionTask::EdgeStrip(r) => r.request_id,
                    layer_render::RegionTask::RefineEdge(r) => r.request_id,
                };
                let pixels = std::sync::Arc::new(
                    layer_core::SelectionPixels::bytes([4, 1], [0, 0, 4, 1], vec![0xff804020]).unwrap(),
                );
                self.region = Some(layer_render::RegionOutput::Mask(layer_render::RegionResult { next: None,
                    translucent_seed: false,
                    colour_on_solid: false,
                    gaps: None,
                    request_id,
                    tonal_sample: None,
                    pixels,
                    underfill: None,
                    placement: layer_core::Affine::IDENTITY,
                }));
                Ok(true)
            }
            fn take_region(&mut self) -> Option<Result<layer_render::RegionOutput, Self::Error>> {
                self.region.take().map(Ok)
            }
            fn cancel_region(&mut self) {
                self.region = None;
            }
        }
        let viewport = [1440.0, 1200.0];
        let sync_bounds = |s: &mut UiSession<BoundsRenderer>, host: &mut WorkspaceHost, snap: &mut Arc<UiSnapshot>, rev: &mut u64, actions: Vec<UiAction>| {
            for action in actions {
                *rev += 1;
                host.bind_command_dispatch_seq(&crate::SessionCommand::ui(action.clone()), *rev);
                let mut change = s.dispatch(action).unwrap();
                for tick in 1..=3 {
                    let frame = s.frame(tick, tick).unwrap();
                    change.regions |= frame.regions;
                }
                *snap = Arc::new(snap.publish_session(s, change, *rev));
            }
            host.update_snapshot(snap.clone(), *rev);
            for _ in 0..3 {
                *rev += 1;
                let built = host.build_scene(viewport, 1.0, Some(true), *rev);
                let mut follow = built.actions;
                if let Some(p) = s.canvas_bar_presentation().copied().filter(|p| p.layout.is_none() && p.suppressed) {
                    follow.push(UiAction::RevealCanvasBar { context: p.context, hold: p.hold });
                }
                if follow.is_empty() {
                    break;
                }
                for action in follow {
                    *rev += 1;
                    let change = s.dispatch(action).unwrap();
                    *snap = Arc::new(snap.publish_session(s, change, *rev));
                }
                host.update_snapshot(snap.clone(), *rev);
            }
        };
        let open_more_editor = |s: &mut UiSession<BoundsRenderer>, host: &mut WorkspaceHost, rev: &mut u64, group: layer_ui::CanvasBarEditorGroup| {
            let (more_id, _) = a11y_bounds(host, "canvas-bar-more").expect("canvas bar More button");
            let open = host.apply_accessibility_action(
                accesskit::ActionRequest { action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: more_id, data: None },
                *rev + 1,
            );
            assert!(open.popup_changed, "More button opens menu");
            *rev += 2;
            let built = host.build_scene(viewport, 1.0, Some(true), *rev);
            assert!(built.scene.hit_regions.4.is_some(), "canvas-bar-more menu");
            let label = group.label(s.localization());
            let tree = host.build_accessibility_tree();
            let (item_id, _) = tree.nodes.iter().find(|(_, n)| {
                n.role() == accesskit::Role::MenuItem && n.label() == Some(label.as_ref())
            }).unwrap_or_else(|| panic!("More menu missing {label}"));
            let click = host.apply_accessibility_action(
                accesskit::ActionRequest { action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: *item_id, data: None },
                *rev + 1,
            );
            assert!(click.needs_rebuild, "clicking {label} opens editor popover");
            *rev += 2;
            let built = host.build_scene(viewport, 1.0, Some(true), *rev);
            assert!(built.scene.hit_regions.popover().expect("canvas-bar-more editor popover").preset.blocks_canvas(ctk_scene::HitPointerKind::Mouse));
        };
        let bounds_host = |preset: layer_ui::WorkspacePreset| {
            let mut s = UiSession::blank_localized(
                BoundsRenderer::default(),
                viewport.map(|v| v as u32),
                Platform::Gtk,
                Localizer::shared(UiLanguage::English),
            ).unwrap();
            let layout = preset.layout(Platform::Gtk);
            let capture = layer_ui::WorkspaceCapture::from_template(&layout).unwrap();
            s.adopt_workspace(layer_ui::PreparedWorkspace::new(capture).unwrap()).unwrap();
            let _ = s.finish_workspace_startup();
            s.set_viewport(viewport, viewport.map(|v| v as u32)).unwrap();
            s.set_host_attention(true);
            let mut host = WorkspaceHost::with_platform(Platform::Gtk);
            host.set_accessibility_active(true);
            let all = UiChange { revision: s.state().revision, regions: regions::ALL, ..Default::default() };
            let snap = Arc::new(UiSnapshot::from_state(s.state(), all, 0).publish_session(&mut s, all, 0));
            host.update_snapshot(snap.clone(), 1);
            let _ = host.build_scene(viewport, 1.0, Some(true), 1);
            (s, host, snap, 10_u64)
        };
        let fill_layer = vec![
            UiAction::Invoke { command: CommandId::SelectAll },
            UiAction::Invoke { command: CommandId::FillSelection },
            UiAction::Invoke { command: CommandId::Deselect },
        ];

        let (mut s, mut host, mut snap, mut rev) = bounds_host(layer_ui::WorkspacePreset::Painter);
        sync_bounds(&mut s, &mut host, &mut snap, &mut rev, fill_layer.clone());
        sync_bounds(&mut s, &mut host, &mut snap, &mut rev, vec![UiAction::Invoke { command: CommandId::ScaleRotate }]);
        assert!(snap.bar_view(CanvasBarSlot::Command).is_some());
        assert!(snap.bar_view(CanvasBarSlot::Settings).is_none());

        open_more_editor(&mut s, &mut host, &mut rev, layer_ui::CanvasBarEditorGroup::TransformPosition);
        assert!(a11y_bounds(&mut host, "tool-setting-transform_x").is_some(), "Position editor mounts X field");
        assert!(a11y_bounds(&mut host, "tool-setting-transform_y").is_some(), "Position editor mounts Y field");
        let esc = host.key_event(&key_press(KEYSYM_ESCAPE, ""), 100);
        assert!(esc.consumed, "Escape closes Position popover first");
        assert!(esc.ui_actions().next().is_none(), "Escape does not cancel Transform while closing popover");
        rev += 1;
        let _ = host.build_scene(viewport, 1.0, Some(true), rev);
        assert!(a11y_bounds(&mut host, "tool-setting-transform_x").is_none(), "Position popover closed");
        assert!(snap.bar_view(CanvasBarSlot::Command).is_some(), "Transform stays active");

        let drain_undos = |s: &mut UiSession<BoundsRenderer>| {
            let mut count = 0usize;
            while s.command(CommandId::Undo).enabled {
                let _ = s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
                count += 1;
            }
            count
        };
        let baseline_undos = {
            let (mut s, mut host, mut snap, mut rev) = bounds_host(layer_ui::WorkspacePreset::Painter);
            sync_bounds(&mut s, &mut host, &mut snap, &mut rev, fill_layer.clone());
            drain_undos(&mut s)
        };
        let mut lifted_baked = None;
        for finish in ["lift-then-transform-button", "transform-button", "escape", "undo"] {
            let (mut s, mut host, mut snap, mut rev) = bounds_host(layer_ui::WorkspacePreset::Painter);
            sync_bounds(&mut s, &mut host, &mut snap, &mut rev, fill_layer.clone());
            let paint_before = s.state().layers[0].paint_revision;
            sync_bounds(&mut s, &mut host, &mut snap, &mut rev, vec![UiAction::Invoke { command: CommandId::ScaleRotate }]);
            open_more_editor(&mut s, &mut host, &mut rev, layer_ui::CanvasBarEditorGroup::TransformRotation);
            let angle_slider = host.latest_layout().hits.iter().find_map(|(r, hit)| {
                host.latest_layout().parts.with_panel(*hit, |_, part| match part {
                    PanelPart::Slider { id: SliderId::ToolSetting("transform_angle"), .. } => Some(*r),
                    _ => None,
                }).flatten()
            }).expect("Rotation editor mounts transform_angle slider");
            let sy = angle_slider.y + angle_slider.height * 0.5;
            let down = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [angle_slider.x + angle_slider.width * 0.5, sy], viewport, 100));
            let mv = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [angle_slider.x + angle_slider.width * 0.8, sy], viewport, 116));
            sync_bounds(&mut s, &mut host, &mut snap, &mut rev, down.into_ui_actions().chain(mv.into_ui_actions()).collect());
            assert!(host.has_active_drag(), "{finish}: drag active");
            assert!(s.state().tool_settings.iter().find(|f| f.id == "transform_angle").unwrap().value.abs() > 0.05);

            match finish {
                "lift-then-transform-button" | "transform-button" => {
                    if finish == "lift-then-transform-button" {
                        let up = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [angle_slider.x + angle_slider.width * 0.8, sy], viewport, 124));
                        sync_bounds(&mut s, &mut host, &mut snap, &mut rev, up.into_ui_actions().collect());
                    }
                    let id = s.state().workspace.layout.header.entries().find_map(|e| {
                        (e.item == layer_ui::HeaderItem::Tool { control: layer_ui::ToolbarControl::Command { command: CommandId::ScaleRotate } }).then_some(e.id)
                    }).unwrap();
                    sync_bounds(&mut s, &mut host, &mut snap, &mut rev, vec![UiAction::ActivateHeaderItem { id }]);
                }
                "escape" => {
                    let esc = host.key_event(&key_press(KEYSYM_ESCAPE, ""), 130);
                    sync_bounds(&mut s, &mut host, &mut snap, &mut rev, esc.into_ui_actions().collect());
                    assert!(s.state().tool_settings.iter().find(|f| f.id == "transform_angle").unwrap().value.abs() < 1e-3, "Escape puts angle back first");
                    assert!(!host.has_active_drag());
                    sync_bounds(&mut s, &mut host, &mut snap, &mut rev, vec![UiAction::Invoke { command: CommandId::CancelTransform }]);
                }
                "undo" => {
                    sync_bounds(&mut s, &mut host, &mut snap, &mut rev, vec![UiAction::Invoke { command: CommandId::Undo }]);
                }
                _ => unreachable!(),
            }
            assert!(!host.has_active_drag() && !host.has_pointer_capture(), "{finish}: nothing left held");
            if finish == "undo" {
                assert!(snap.bar_view(CanvasBarSlot::Command).is_some(), "undo: Transform stays open");
                assert!(s.state().tool_settings.iter().find(|f| f.id == "transform_angle").unwrap().value.abs() < 1e-3, "undo: angle restored to cursor");
                let late_mv = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [angle_slider.x + angle_slider.width * 0.9, sy], viewport, 140));
                let late_up = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [angle_slider.x + angle_slider.width * 0.9, sy], viewport, 150));
                sync_bounds(&mut s, &mut host, &mut snap, &mut rev, late_mv.into_ui_actions().chain(late_up.into_ui_actions()).collect());
                assert!(s.state().tool_settings.iter().find(|f| f.id == "transform_angle").unwrap().value.abs() < 1e-3, "undo: late slider pointer ignored");
                assert!(s.renderer_mut().baked.is_empty(), "undo: no transform baked");
                assert_eq!(s.state().layers[0].paint_revision, paint_before, "undo: layer unchanged");
                assert!(!s.command(CommandId::Undo).enabled, "undo: local transform history empty");
                sync_bounds(&mut s, &mut host, &mut snap, &mut rev, vec![UiAction::Invoke { command: CommandId::CancelTransform }]);
                assert_eq!(drain_undos(&mut s), baseline_undos, "undo: no transform step committed");
            } else if finish == "escape" {
                assert!(snap.bar_view(CanvasBarSlot::Command).is_none(), "escape: Transform closed");
                assert!(s.renderer_mut().baked.is_empty(), "escape: no transform baked");
                assert_eq!(s.state().layers[0].paint_revision, paint_before, "escape: layer unchanged");
                assert_eq!(drain_undos(&mut s), baseline_undos, "escape: no transform step committed");
            } else {
                assert!(snap.bar_view(CanvasBarSlot::Command).is_none(), "{finish}: Transform closed");
                let baked = s.renderer_mut().baked.clone();
                assert_eq!(baked.len(), 1, "{finish}: one rotated transform baked");
                assert_ne!(s.state().layers[0].paint_revision, paint_before, "{finish}: transform updated layer");
                if finish == "lift-then-transform-button" {
                    lifted_baked = Some(baked);
                } else {
                    assert_eq!(Some(baked), lifted_baked, "transform-button while holding Rotation matches lifting first");
                }
                sync_bounds(&mut s, &mut host, &mut snap, &mut rev, vec![UiAction::Invoke { command: CommandId::Undo }]);
                assert_eq!(s.state().layers[0].paint_revision, paint_before, "{finish}: single Undo restores layer");
                assert_eq!(drain_undos(&mut s), baseline_undos, "{finish}: exactly one transform step committed");
            }
        }

        let (mut s, mut host, mut snap, mut rev) = bounds_host(layer_ui::WorkspacePreset::Painter);
        sync_bounds(&mut s, &mut host, &mut snap, &mut rev, vec![UiAction::Invoke { command: CommandId::Crop }]);
        open_more_editor(&mut s, &mut host, &mut rev, layer_ui::CanvasBarEditorGroup::CropSize);
        assert!(a11y_bounds(&mut host, "tool-setting-crop_width").is_some(), "Crop Size editor mounts width");
        assert!(a11y_bounds(&mut host, "tool-setting-crop_height").is_some(), "Crop Size editor mounts height");
        let esc = host.key_event(&key_press(KEYSYM_ESCAPE, ""), 200);
        assert!(esc.consumed && esc.ui_actions().next().is_none());
        rev += 1;
        let _ = host.build_scene(viewport, 1.0, Some(true), rev);
        assert!(a11y_bounds(&mut host, "tool-setting-crop_width").is_none());
        assert!(snap.bar_view(CanvasBarSlot::Command).is_some(), "Crop stays active after closing popover");

        for (sketch, cmd, id) in [
            (true, CommandId::AutoSelect, "tolerance"),
            (false, CommandId::AutoSelect, "tolerance"),
            (true, CommandId::TonalSelect, "tonal_softness"),
            (false, CommandId::TonalSelect, "tonal_softness"),
        ] {
            let preset = if sketch { layer_ui::WorkspacePreset::Painter } else { layer_ui::WorkspacePreset::Illustrator };
            let (mut s, mut host, mut snap, mut rev) = bounds_host(preset);
            sync_bounds(&mut s, &mut host, &mut snap, &mut rev, vec![UiAction::Invoke { command: cmd }]);
            let slider = host.latest_layout().hits.iter().find_map(|(r, hit)| {
                host.latest_layout().parts.with_panel(*hit, |_, part| match part {
                    PanelPart::Slider { id: SliderId::ToolSetting(sid), .. } if *sid == id => Some(*r),
                    _ => None,
                }).flatten()
            }).unwrap_or_else(|| panic!("sketch={sketch} {id}: missing slider"));
            let sy = slider.y + slider.height * 0.5;
            let down = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [slider.x + slider.width * 0.25, sy], viewport, 100));
            let mv1 = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [slider.x + slider.width * 0.55, sy], viewport, 116));
            let start_actions: Vec<_> = down.into_ui_actions().chain(mv1.into_ui_actions()).collect();
            let surface = if sketch { layer_ui::ControlSurface::SettingsBar } else { layer_ui::ControlSurface::ToolPanel };
            let expected_ref = snap.controls.find_action(surface, &UiAction::SetToolSetting { id: id.into(), value: 0.0 });
            assert!(start_actions.iter().any(|a| matches!(
                a,
                UiAction::Control { input: layer_ui::ControlInput::Down { source, .. } } if Some(*source) == expected_ref
            )), "sketch={sketch} {id}: pointer down+move started slider contact: {start_actions:?}");
            sync_bounds(&mut s, &mut host, &mut snap, &mut rev, start_actions);
            assert!(host.has_active_drag(), "sketch={sketch} {id}: drag started");

            sync_bounds(&mut s, &mut host, &mut snap, &mut rev, vec![UiAction::Invoke { command: CommandId::SelectAll }]);
            assert!(host.has_active_drag(), "sketch={sketch} {id}: selection appear keeps drag live");
            sync_bounds(&mut s, &mut host, &mut snap, &mut rev, vec![UiAction::Invoke { command: CommandId::ShowCanvasActionBar }]);
            assert!(host.has_active_drag(), "sketch={sketch} {id}: selection bar hide keeps drag live");
            sync_bounds(&mut s, &mut host, &mut snap, &mut rev, vec![UiAction::Invoke { command: CommandId::ShowCanvasActionBar }]);
            sync_bounds(&mut s, &mut host, &mut snap, &mut rev, vec![UiAction::Invoke { command: CommandId::Deselect }]);
            assert!(host.has_active_drag(), "sketch={sketch} {id}: selection go keeps drag live");

            let mv2 = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [slider.x + slider.width * 0.85, sy], viewport, 132));
            let up = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [slider.x + slider.width * 0.85, sy], viewport, 148));
            let actions: Vec<_> = mv2.into_ui_actions().chain(up.into_ui_actions()).collect();
            let last = actions.iter().filter_map(|a| match a {
                UiAction::Control { input: layer_ui::ControlInput::Move { action, .. } | layer_ui::ControlInput::Up { action, .. } } => {
                    match action.as_ref() {
                        UiAction::ToolSettingContact { value: Some(value), .. } | UiAction::SetToolSetting { value, .. } => Some(*value),
                        _ => None,
                    }
                }
                _ => None,
            }).next_back().expect("final drag value");
            sync_bounds(&mut s, &mut host, &mut snap, &mut rev, actions);
            assert!(!host.has_active_drag(), "sketch={sketch} {id}: drag ended cleanly");
            assert!((s.state().tool_settings.iter().find(|f| f.id == id).unwrap().value - last).abs() < 1e-2, "sketch={sketch} {id}: landed on last value");
        }
    }

    #[test]
    fn filter_settings_bar_mounts_tracks_dots_levels_curves_popover_and_narrow_upper_paging() {
        let viewport = [1280.0, 800.0];
        let (mut s, mut host, mut snap, mut rev) = sketch_host(viewport);

        let adj_id = s.state().workspace.layout.header.entries()
            .find(|e| e.item == layer_ui::HeaderItem::Tool { control: layer_ui::ToolbarControl::Panel { panel: Panel::Adjustments } })
            .expect("Filters header item").id;
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, [
            UiAction::MeasureHeader {
                height: 60.0,
                items: vec![layer_ui::HeaderItemBounds { id: adj_id, bounds: layer_ui::Bounds { x: 80.0, y: 0.0, width: 40.0, height: 60.0 } }], menu: None,
            },
            UiAction::ActivateHeaderItem { id: adj_id },
        ]);
        assert_eq!(s.state().customization.drawer.as_ref().and_then(|d| d.picker), Some(layer_ui::DrawerPicker::Filters));

        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, [
            UiAction::Effect { action: EffectAction::TryFilter { effect: "hue_saturation".into() } },
        ]);
        let hue_slider = host.latest_layout().hits.iter().find_map(|(r, hit)| {
            host.latest_layout().parts.with_panel(*hit, |_, part| match part {
                PanelPart::Slider { id: SliderId::LayerProperty { key, .. }, .. } if key == "hue" => Some(*r),
                _ => None,
            }).flatten()
        }).expect("Hue/Saturation upper Hue color track");
        let sy = hue_slider.y + hue_slider.height * 0.5;
        let down = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [hue_slider.x + 12.0, sy], viewport, 100));
        let mv = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [hue_slider.x + hue_slider.width * 0.75, sy], viewport, 120));
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, down.into_ui_actions().chain(mv.into_ui_actions()));
        assert!(host.has_active_drag(), "Hue color track drag active");
        let up = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [hue_slider.x + hue_slider.width * 0.75, sy], viewport, 140));
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, up.into_ui_actions());
        assert!(!host.has_active_drag());

        let hue_val = |snapshot: &layer_ui::UiSnapshot| -> f32 {
            snapshot.settings_bar.as_ref().as_ref().unwrap().items.iter().find_map(|i| match &i.option {
                ToolOption::Property { control, .. } if control.key == "hue" => match control.value {
                    EffectValue::Number(v) => Some(v),
                    _ => None,
                },
                _ => None,
            }).unwrap()
        };
        let min_down = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [hue_slider.x + 1.0, sy], viewport, 150));
        let min_up = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [hue_slider.x + 1.0, sy], viewport, 155));
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, min_down.into_ui_actions().chain(min_up.into_ui_actions()));
        assert!((hue_val(&snap) - (-180.0)).abs() < 1e-3, "left endpoint grab reaches min");
        let max_down = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [hue_slider.max_x() - 1.0, sy], viewport, 160));
        let max_up = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [hue_slider.max_x() - 1.0, sy], viewport, 165));
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, max_down.into_ui_actions().chain(max_up.into_ui_actions()));
        assert!((hue_val(&snap) - 180.0).abs() < 1e-3, "right endpoint grab reaches max");
        let cancel_down = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [hue_slider.x + hue_slider.width * 0.5, sy], viewport, 170));
        let cancel_ev = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Cancel, [hue_slider.x + hue_slider.width * 0.5, sy], viewport, 175));
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, cancel_down.into_ui_actions().chain(cancel_ev.into_ui_actions()));
        assert!((hue_val(&snap) - 180.0).abs() < 1e-3, "Cancel restores color track value");
        let hue_readout = host.latest_layout().hits.iter().find_map(|(r, hit)| {
            host.latest_layout().parts.with_panel(*hit, |_, part| match part {
                PanelPart::NumericReadout { id: SliderId::LayerProperty { key, .. }, .. } if key == "hue" => Some(*r),
                _ => None,
            }).flatten()
        }).expect("Hue color track readout");
        let _ = click_center(&mut host, hue_readout, 180);
        let _ = host.ime_event(&ImeEvent { commit: Some("45".to_owned()), ..ImeEvent::default() }, 185);
        let enter = host.key_event(&key_press(KEYSYM_RETURN, ""), 190);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, enter.into_ui_actions());
        assert!((hue_val(&snap) - 45.0).abs() < 1e-3, "typed value commits on color track");
        let mut disabled_snap = (*snap).clone();
        if let Some(bar) = Arc::make_mut(&mut disabled_snap.settings_bar).as_mut() {
            for item in &mut bar.items {
                if let ToolOption::Property { control, .. } = &mut item.option && control.key == "hue" {
                    control.disabled = true;
                }
            }
        }
        rev += 1;
        host.update_snapshot(Arc::new(disabled_snap), rev);
        let _ = host.build_scene(viewport, 1.0, Some(true), rev);
        assert!(!host.latest_layout().hits.iter().any(|(_, hit)| {
            host.latest_layout().parts.with_panel(*hit, |_, part| {
                matches!(part, PanelPart::Slider { id: SliderId::LayerProperty { key, .. }, .. } if key == "hue")
            }).unwrap_or(false)
        }), "disabled color track mounts no slider hit");
        rev += 1;
        host.update_snapshot(snap.clone(), rev);
        let _ = host.build_scene(viewport, 1.0, Some(true), rev);

        let (_, reds_dot) = a11y_bounds(&mut host, "settings-bar-filter-page-1").expect("Reds dot");
        let click_reds = click_center(&mut host, reds_dot, 200);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, click_reds.into_ui_actions());
        assert!(host.latest_layout().hits.iter().any(|(_, hit)| {
            host.latest_layout().parts.with_panel(*hit, |_, part| {
                matches!(part, PanelPart::Slider { id: SliderId::LayerProperty { key, .. }, .. } if key == "reds_hue")
            }).unwrap_or(false)
        }), "clicking Reds dot switches upper tracks to reds_*");

        let (_, more_r) = a11y_bounds(&mut host, "settings-bar-more").expect("more button");
        let _ = click_center(&mut host, more_r, 240);
        rev += 1;
        let _ = host.build_scene(viewport, 1.0, Some(true), rev);
        assert!(a11y_bounds(&mut host, "settings-bar-popover-colorize").is_some(), "⋮ mounts hidden colorize toggle");

        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, [
            UiAction::Effect { action: EffectAction::TryFilter { effect: "levels".into() } },
        ]);
        let (levels_r, levels_model) = host.latest_layout().hits.iter().find_map(|(r, hit)| {
            host.latest_layout().parts.with_panel(*hit, |_, part| match part {
                PanelPart::LevelsPlot { model } => Some((*r, (**model).clone())),
                _ => None,
            }).flatten()
        }).expect("Levels upper plot");
        let xs = layer_ui_kit::components::header::levels_marker_xs(levels_r, &levels_model);
        let mut target_model = levels_model.clone();
        target_model.gamma.value = 2.0;
        let target_x = layer_ui_kit::components::header::levels_marker_xs(levels_r, &target_model)[1];
        let ldown = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [xs[1], levels_r.max_y() - 6.0], viewport, 300));
        let lmv = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [target_x, levels_r.max_y() - 6.0], viewport, 320));
        let lup = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [target_x, levels_r.max_y() - 6.0], viewport, 340));
        let lactions: Vec<_> = ldown.into_ui_actions().chain(lmv.into_ui_actions()).chain(lup.into_ui_actions()).collect();
        assert!(lactions.iter().any(|a| matches!(a, UiAction::Control { input: layer_ui::ControlInput::Down { .. } })));
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, lactions);

        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, [
            UiAction::Effect { action: EffectAction::TryFilter { effect: "curves".into() } },
        ]);
        let curve_r = host.latest_layout().hits.iter().find_map(|(r, hit)| {
            host.latest_layout().parts.with_panel(*hit, |_, part| matches!(part, PanelPart::CurvePlot { .. }).then_some(*r)).flatten()
        }).expect("Curves upper plot");
        let cdown = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [curve_r.x + curve_r.width * 0.5, curve_r.y + curve_r.height * 0.3], viewport, 400));
        let cup = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [curve_r.x + curve_r.width * 0.5, curve_r.y + curve_r.height * 0.3], viewport, 420));
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, cdown.into_ui_actions().chain(cup.into_ui_actions()));
        assert!(host.latest_layout().hits.iter().any(|(_, hit)| {
            host.latest_layout().parts.with_panel(*hit, |_, part| {
                matches!(part, PanelPart::CurvePlot { points, .. } if *points == 3)
            }).unwrap_or(false)
        }), "fresh Curves trial gains a knot before ✓");
        let (_, apply_r) = a11y_bounds(&mut host, "settings-bar-filter-apply").expect("Apply ✓ button");
        let apply_click = click_center(&mut host, apply_r, 450);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, apply_click.into_ui_actions());
        assert!(!s.has_filter_trial(), "✓ commits trial");
        assert!(s.state().layers.iter().any(|l| l.adjustment_effect && l.label == "Curves"));

        let phone_vp = [390.0, 844.0];
        let (mut ps, mut phost, mut psnap, mut prev) = sketch_host(phone_vp);
        ps.set_viewport(phone_vp, [390, 844]).unwrap();
        sync_sketch(&mut ps, &mut phost, &mut psnap, &mut prev, phone_vp, [
            UiAction::Effect { action: EffectAction::TryFilter { effect: "selective_color".into() } },
        ]);
        let pfit = psnap.settings_bar_fit.as_ref().as_ref().expect("phone selective color fit");
        let shown_tracks: Vec<&str> = pfit.items.iter()
            .filter(|i| i.id.starts_with("reds_"))
            .map(|i| i.id.as_str())
            .collect();
        assert!(shown_tracks.contains(&"reds_cyan") && shown_tracks.len() < 4, "phone leaves selective color tracks that do not fit out of bar: {shown_tracks:?}");
        assert!(pfit.more.width > 0.0, "phone selective color bar keeps More");
        assert!(pfit.items.iter().any(|i| i.id == "filter-page" && i.compact), "phone collapses 9 color dots");
        let first_track = phost.latest_layout().hits.iter().find_map(|(r, hit)| {
            phost.latest_layout().parts.with_panel(*hit, |_, part| match part {
                PanelPart::Slider { id: SliderId::LayerProperty { key, .. }, .. } if key == "reds_cyan" => Some(*r),
                _ => None,
            }).flatten()
        }).expect("first upper track");
        let target_x = first_track.x + first_track.width * 0.85;
        let cy = first_track.y + first_track.height * 0.5;
        let down = phost.dispatch_pointer(PointerEvent::touch(1, PointerPhase::Down, [target_x, cy], phone_vp, 500));
        let mv = phost.dispatch_pointer(PointerEvent::touch(1, PointerPhase::Move, [target_x, cy - 28.0], phone_vp, 516));
        let up = phost.dispatch_pointer(PointerEvent::touch(1, PointerPhase::Up, [target_x, cy - 28.0], phone_vp, 532));
        sync_sketch(&mut ps, &mut phost, &mut psnap, &mut prev, phone_vp, down.into_ui_actions().chain(mv.into_ui_actions()).chain(up.into_ui_actions()));
        let cyan_val = psnap.bar_view(layer_ui::CanvasBarSlot::Settings).unwrap().items.iter().find_map(|i| match &i.option {
            ToolOption::Property { control, .. } if control.key == "reds_cyan" => match control.value {
                layer_core::EffectValue::Number(v) => Some(v),
                _ => None,
            },
            _ => None,
        }).expect("reds_cyan value");
        assert!(cyan_val > 0.3, "vertical swipe on selective color track moves reds_cyan from x position, got {cyan_val}");
    }

    #[test]
    fn filter_settings_bar_and_more_expose_parameter_names_for_every_program() {
        let viewport = [1366.0, 1024.0];
        let (mut s, mut host, mut snap, mut rev) = sketch_host(viewport);
        let entries = layer_core::bundled_effect_catalog().filters();
        assert_eq!(entries.len(), 58, "built-in filters");

        let check_nodes = |program: &layer_core::EffectProgram, where_at: &str, host: &mut crate::WorkspaceHost, bar: &layer_ui::CanvasBarView| {
            let program_id = program.id.as_ref();
            let raw_keys: std::collections::HashSet<&str> = program.parameters.iter().map(|p| p.key.as_ref()).collect();
            let mut expected = std::collections::HashMap::<String, String>::new();
            for item in bar.items.iter().chain(bar.entries.iter().filter_map(|e| e.item.as_ref())) {
                if let layer_ui::ToolOption::Property { control, .. } = &item.option
                    && matches!(control.kind, layer_ui::PropertyKind::Number { .. })
                {
                    expected.insert(control.key.clone(), control.label.clone());
                }
            }
            let tree = host.build_accessibility_tree();
            let mut checked = 0usize;
            for (_, node) in &tree.nodes {
                let Some(author) = node.author_id() else { continue };
                if let Some(key) = author.strip_prefix("layer-property-").and_then(|s| s.strip_suffix("-slider")) {
                    let param = expected.get(key).unwrap_or_else(|| panic!("{program_id} ({where_at}): unexpected slider key {key}"));
                    assert_eq!(
                        node.label(),
                        Some(param.as_str()),
                        "{program_id} ({where_at}): slider for {key} uses parameter label"
                    );
                    assert_ne!(
                        node.label(),
                        Some(key),
                        "{program_id} ({where_at}): slider label must not be raw key {key}"
                    );
                    checked += 1;
                } else if let Some(key) = author.strip_prefix("layer-property-") {
                    let param = expected.get(key).unwrap_or_else(|| panic!("{program_id} ({where_at}): unexpected readout key {key}"));
                    let edit = format!("Edit {param}");
                    let raw_edit = format!("Edit {key}");
                    assert_eq!(
                        node.label(),
                        Some(edit.as_str()),
                        "{program_id} ({where_at}): readout for {key} uses parameter label"
                    );
                    assert_ne!(
                        node.label(),
                        Some(raw_edit.as_str()),
                        "{program_id} ({where_at}): readout label must not be raw key {key}"
                    );
                    checked += 1;
                } else if author.starts_with("settings-bar-")
                    && let Some(label) = node.label()
                {
                    assert!(
                        !raw_keys.contains(label),
                        "{program_id} ({where_at}): node {author} exposes raw parameter key {label:?}"
                    );
                }
            }
            checked
        };

        let mut total_checked = 0usize;
        for entry in entries {
            let pid = entry.program.id.as_ref();
            sync_sketch(&mut s, &mut host, &mut snap, &mut rev, viewport, [
                UiAction::Effect { action: EffectAction::TryFilter { effect: entry.program.id.clone() } },
            ]);
            let bar = snap.bar_view(layer_ui::CanvasBarSlot::Settings).expect("filter settings bar").clone();
            total_checked += check_nodes(&entry.program, "bar", &mut host, &bar);
            if pid == "gaussian_blur" {
                let tree = host.build_accessibility_tree();
                let slider = tree.nodes.iter().find_map(|(_, n)| (n.author_id() == Some("layer-property-sigma-slider")).then_some(n)).expect("sigma slider");
                let readout = tree.nodes.iter().find_map(|(_, n)| (n.author_id() == Some("layer-property-sigma")).then_some(n)).expect("sigma readout");
                assert_eq!(slider.label(), Some("Radius"));
                assert_eq!(readout.label(), Some("Edit Radius"));
            }
            if let Some((_, more_r)) = a11y_bounds(&mut host, "settings-bar-more") {
                let _ = click_center(&mut host, more_r, rev * 10);
                rev += 1;
                let _ = host.build_scene(viewport, 1.0, Some(true), rev);
                total_checked += check_nodes(&entry.program, "more", &mut host, &bar);
                let _ = click_center(&mut host, more_r, rev * 10 + 5);
                rev += 1;
                let _ = host.build_scene(viewport, 1.0, Some(true), rev);
            }
        }
        assert!(total_checked > 100, "checked numeric accessible names across all programs: {total_checked}");
    }

    #[test]
    fn filter_bar_cancel_button_divider_a11y_and_fit() {
        let desktop_vp = [1366.0, 1024.0];
        let (mut s, mut host, mut snap, mut rev) = sketch_host(desktop_vp);
        s.set_viewport(desktop_vp, [1366, 1024]).unwrap();
        let adj_id = s.state().workspace.layout.header.entries()
            .find(|t| t.item == layer_ui::HeaderItem::Tool { control: layer_ui::ToolbarControl::Panel { panel: layer_ui::Panel::Adjustments } })
            .expect("Filters header button").id;
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, desktop_vp, [
            UiAction::MeasureHeader {
                height: 60.0,
                items: vec![layer_ui::HeaderItemBounds { id: adj_id, bounds: layer_ui::Bounds { x: 80.0, y: 0.0, width: 40.0, height: 60.0 } }], menu: None,
            },
            UiAction::ActivateHeaderItem { id: adj_id },
            UiAction::Effect { action: EffectAction::TryFilter { effect: "gaussian_blur".into() } },
        ]);
        let tree = host.build_accessibility_tree();
        let cancel_node = tree.nodes.iter()
            .find_map(|(_, n)| (n.author_id() == Some("settings-bar-filter-cancel")).then_some(n))
            .expect("filter cancel button in a11y tree");
        assert_eq!(cancel_node.role(), accesskit::Role::Button);
        assert_eq!(cancel_node.label(), Some("Cancel"));

        let (_, more_r) = a11y_bounds(&mut host, "settings-bar-more").expect("More button");
        let (_, cancel_r) = a11y_bounds(&mut host, "settings-bar-filter-cancel").expect("Cancel ✕ button");
        let (_, apply_r) = a11y_bounds(&mut host, "settings-bar-filter-apply").expect("Apply ✓ button");
        assert!(cancel_r.x > more_r.x + more_r.width, "✕ sits right of ⋮");
        assert!(apply_r.x > cancel_r.x + cancel_r.width, "✓ sits right of ✕");
        let gap_before_cancel = cancel_r.x - (more_r.x + more_r.width);
        let gap_before_apply = apply_r.x - (cancel_r.x + cancel_r.width);
        assert!(
            (gap_before_cancel - (layer_ui::TILE_GAP * 2.0 + layer_ui::TOOLBAR_DIVIDER_SIZE)).abs() < 1.0,
            "divider gap left of ✕: {gap_before_cancel}"
        );
        assert!(
            (gap_before_apply - layer_ui::TILE_GAP).abs() < 1.0,
            "no divider gap between ✕ and ✓: {gap_before_apply}"
        );
        let click = click_center(&mut host, cancel_r, 200);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, desktop_vp, click.into_ui_actions());
        assert!(!s.has_filter_trial(), "clicking ✕ ends trial");
        assert!(s.state().customization.drawer.is_none(), "clicking ✕ closes Filters list");

        let phone_vp = [390.0, 844.0];
        let (mut ps, mut phost, mut psnap, mut prev) = sketch_host(phone_vp);
        ps.set_viewport(phone_vp, [390, 844]).unwrap();
        let all_filters: Vec<_> = layer_core::bundled_effect_catalog().filters()
            .iter().map(|e| e.program.id.clone()).collect();
        for (label, s, host, snap, rev, vp) in [
            ("desktop", &mut s, &mut host, &mut snap, &mut rev, desktop_vp),
            ("phone", &mut ps, &mut phost, &mut psnap, &mut prev, phone_vp),
        ] {
            for pid in &all_filters {
                sync_sketch(s, host, snap, rev, vp, [
                    UiAction::Effect { action: EffectAction::TryFilter { effect: pid.clone() } },
                ]);
                let fit = snap.settings_bar_fit.as_ref().as_ref()
                    .unwrap_or_else(|| panic!("{label}/{pid}: missing settings_bar_fit"));
                let bar_bounds = snap.bar_presentation(layer_ui::CanvasBarSlot::Settings)
                    .and_then(|p| p.layout)
                    .map(|l| l.bounds)
                    .unwrap_or_else(|| panic!("{label}/{pid}: missing settings bar layout"));
                assert_eq!(fit.completion.len(), 2, "{label}/{pid}: completion buttons");
                let max_x = fit.completion[1].bounds.x + fit.completion[1].bounds.width;
                assert!(
                    max_x <= bar_bounds.width + 0.5 && bar_bounds.x >= -0.5 && bar_bounds.x + bar_bounds.width <= vp[0] + 0.5,
                    "{label}/{pid}: bar overflows viewport={vp:?} bounds={bar_bounds:?} max_x={max_x}"
                );
                let (_, cr) = a11y_bounds(host, "settings-bar-filter-cancel")
                    .unwrap_or_else(|| panic!("{label}/{pid}: missing ✕"));
                let (_, ar) = a11y_bounds(host, "settings-bar-filter-apply")
                    .unwrap_or_else(|| panic!("{label}/{pid}: missing ✓"));
                assert!(cr.x + cr.width <= ar.x + 0.5 && ar.x + ar.width <= vp[0] + 0.5, "{label}/{pid}: completion overlap or clip");
            }
        }
    }

    #[test]
    fn bar_slider_clicks_double_clicks_and_drags_work_for_tools_and_filters_without_changing_panels() {
        let vp = [1366.0, 1024.0];
        let (mut s, mut host, mut snap, mut rev) = sketch_host(vp);
        s.set_viewport(vp, [1366, 1024]).unwrap();
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, [
            UiAction::Invoke { command: CommandId::Fill },
        ]);
        let find_bar = |host: &WorkspaceHost, id: &SliderId| {
            let slider = host.latest_layout().hits.iter().find_map(|(r, hit)| {
                host.latest_layout().parts.with_panel(*hit, |_, p| match p {
                    PanelPart::Slider { id: sid, surface: crate::panels::SliderSurface::Bar, .. } if sid == id => Some(*r),
                    _ => None,
                }).flatten()
            }).expect("bar slider");
            let readout = host.latest_layout().hits.iter().find_map(|(r, hit)| {
                host.latest_layout().parts.with_panel(*hit, |_, p| match p {
                    PanelPart::NumericReadout { id: sid, bar_track: Some(_), .. } if sid == id => Some(*r),
                    _ => None,
                }).flatten()
            }).expect("bar readout");
            (slider, readout)
        };

        let click_all = |host: &mut WorkspaceHost, rect: Rect, t: u64| {
            let pos = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
            let down = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pos, vp, t));
            let up = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, pos, vp, t + 1));
            down.into_ui_actions().chain(up.into_ui_actions()).collect::<Vec<_>>()
        };

        let tol_id = SliderId::ToolSetting("tolerance");
        let default_tol = s.state().tool_settings.iter().find(|f| f.id == "tolerance").unwrap().value;
        let (_tol_track, tol_num) = find_bar(&host, &tol_id);

        let click_num = click_all(&mut host, tol_num, 1_000_000);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, click_num);
        let after_num_click = s.state().tool_settings.iter().find(|f| f.id == "tolerance").unwrap().value;
        assert!(after_num_click > 0.7, "single click over number moves value to right side: {after_num_click}");

        let (_, tol_num2) = find_bar(&host, &tol_id);
        let d1 = click_all(&mut host, tol_num2, 1_000_000_000);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, d1);
        let d2 = click_all(&mut host, tol_num2, 1_100_000_000);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, d2);
        let _ = host.ime_event(&ImeEvent { commit: Some("33".to_owned()), ..ImeEvent::default() }, 1_150_000_000);
        let enter = host.key_event(&key_press(KEYSYM_RETURN, ""), 1_160_000_000);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, enter.into_ui_actions());
        let after_type = s.state().tool_settings.iter().find(|f| f.id == "tolerance").unwrap().value;
        assert!((after_type - 0.33).abs() < 0.02, "double click over number edits tolerance: {after_type}");

        let (_, tol_num3) = find_bar(&host, &tol_id);
        let nx = tol_num3.x + tol_num3.width * 0.5;
        let ny = tol_num3.y + tol_num3.height * 0.5;
        let vd = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [nx, ny], vp, 1_500_000_000));
        let vm = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [nx, ny - 24.0], vp, 1_520_000_000));
        let vu = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [nx, ny - 24.0], vp, 1_540_000_000));
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, vd.into_ui_actions().chain(vm.into_ui_actions()).chain(vu.into_ui_actions()));
        let after_vdrag = s.state().tool_settings.iter().find(|f| f.id == "tolerance").unwrap().value;
        assert!(after_vdrag > 0.7, "vertical drag over number sets track x value instead of fine-adjusting from {after_type}, got {after_vdrag}");

        let (tol_track, _) = find_bar(&host, &tol_id);
        let elsewhere = Rect::new(tol_track.x + 12.0, tol_track.y, 16.0, tol_track.height);
        let e1 = click_all(&mut host, elsewhere, 2_000_000_000);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, e1);
        let after_elsewhere = s.state().tool_settings.iter().find(|f| f.id == "tolerance").unwrap().value;
        assert!(after_elsewhere < 0.25, "first click elsewhere moves value: {after_elsewhere}");
        let e2 = click_all(&mut host, elsewhere, 2_100_000_000);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, e2);
        let after_reset = s.state().tool_settings.iter().find(|f| f.id == "tolerance").unwrap().value;
        assert!((after_reset - default_tol).abs() < 1e-3, "double click elsewhere resets to default {default_tol}, got {after_reset}");

        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, [
            UiAction::Effect { action: EffectAction::TryFilter { effect: "gaussian_blur".into() } },
        ]);
        let trial_layer = snap.bar_view(layer_ui::CanvasBarSlot::Settings).unwrap().items.iter().find_map(|i| match &i.option {
            ToolOption::Property { layer, control, .. } if control.key == "sigma" => Some(*layer),
            _ => None,
        }).expect("gaussian blur trial layer");
        let sigma_id = SliderId::LayerProperty { layer: trial_layer, key: "sigma".into() };
        let sigma_val = |snap: &UiSnapshot| {
            snap.bar_view(layer_ui::CanvasBarSlot::Settings).unwrap().items.iter().find_map(|i| match &i.option {
                ToolOption::Property { control, .. } if control.key == "sigma" => match control.value {
                    layer_core::EffectValue::Number(v) => Some(v),
                    _ => None,
                },
                _ => None,
            }).unwrap()
        };
        let default_sigma = sigma_val(&snap);
        let (sig_track, _) = find_bar(&host, &sigma_id);
        let sig_elsewhere = Rect::new(sig_track.x + sig_track.width * 0.4, sig_track.y, 16.0, sig_track.height);
        let f1 = click_all(&mut host, sig_elsewhere, 3_000_000_000);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, f1);
        assert!((sigma_val(&snap) - default_sigma).abs() > 1.0, "first click moves filter sigma");
        let f2 = click_all(&mut host, sig_elsewhere, 3_100_000_000);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, f2);
        assert!((sigma_val(&snap) - default_sigma).abs() < 1e-3, "double click resets filter sigma via EffectAction::Reset");
    }

    #[test]
    fn a_brush_setting_that_does_nothing_is_inert_in_the_bar() {
        let vp = [1366.0, 1024.0];
        let (mut s, mut host, mut snap, mut rev) = sketch_host(vp);
        s.set_viewport(vp, [1366, 1024]).unwrap();
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, [UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::TeaGouacheWash as u32 }]);
        for (dilution, live) in [(1.0, false), (0.99, true)] {
            sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, [UiAction::SetToolSetting { id: "dilution".into(), value: dilution }]);
            let layout = host.latest_layout();
            let slides = |setting: &str| layout.hits.iter().any(|(_, hit)| layout.parts.with_panel(*hit, |_, part| {
                matches!(part, PanelPart::Slider { id: SliderId::ToolSetting(id), surface: super::super::SliderSurface::Bar, .. } if *id == setting)
            }).unwrap_or(false));
            assert_eq!([slides("dilution"), slides("wet_edge")], [true, live], "Dilution {dilution}");
        }
    }

    #[test]
    fn brush_settings_bar_popover_edit_brush_header_and_family_fit() {
        let desktop_vp = [1366.0, 1024.0];
        let (mut s, mut host, mut snap, mut rev) = sketch_host(desktop_vp);
        s.set_viewport(desktop_vp, [1366, 1024]).unwrap();
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, desktop_vp, [
            UiAction::Invoke { command: CommandId::DrawingBrush },
        ]);
        let bar = snap.bar_view(layer_ui::CanvasBarSlot::Settings).expect("Sketch shows brush settings bar");
        assert!(bar.key.as_deref().is_some_and(|k| k.starts_with("brush/")));
        let (_, more_r) = a11y_bounds(&mut host, "settings-bar-more").expect("More button on brush bar");
        let open_more = click_center(&mut host, more_r, 100);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, desktop_vp, open_more.into_ui_actions());

        let (edit_node_id, edit_r) = a11y_bounds(&mut host, "settings-bar-edit-brush").expect("Edit Brush header button in popover");
        let tree = host.build_accessibility_tree();
        let edit_node = tree.nodes.iter().find_map(|(id, n)| (*id == edit_node_id).then_some(n)).unwrap();
        assert_eq!(edit_node.label(), Some("Edit Brush…"));
        assert!(a11y_bounds(&mut host, "settings-bar-eye-size").is_some(), "Tool panel rows appear in popover");
        let click_edit = click_center(&mut host, edit_r, 200);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, desktop_vp, click_edit.into_ui_actions());
        assert!(snap.brush_settings.is_some(), "clicking Edit Brush opens Brush Settings editor");
        assert!(snap.bar_view(layer_ui::CanvasBarSlot::Settings).is_none(), "Brush Settings editor hides brush bar");
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, desktop_vp, [
            UiAction::Invoke { command: CommandId::EditBrush },
        ]);
        assert!(snap.bar_view(layer_ui::CanvasBarSlot::Settings).is_some(), "closing Brush Settings restores brush bar");

        let phone_vp = [390.0, 844.0];
        let (mut ps, mut phost, mut psnap, mut prev) = sketch_host(phone_vp);
        ps.set_viewport(phone_vp, [390, 844]).unwrap();
        sync_sketch(&mut ps, &mut phost, &mut psnap, &mut prev, phone_vp, [
            UiAction::Invoke { command: CommandId::ShowToolSettingsBar },
        ]);
        let families = [
            ("paint", layer_core::DefaultBrushPreset::Paintbrush as u32),
            ("pen", layer_core::DefaultBrushPreset::GPen as u32),
            ("watercolor", layer_core::DefaultBrushPreset::WatercolorWash as u32),
            ("liquify", layer_core::DefaultBrushPreset::LiquifyPush as u32),
            ("smudge", layer_core::DefaultBrushPreset::Smudge as u32),
            ("eraser", layer_core::DefaultBrushPreset::Eraser as u32),
        ];
        for (vp_name, sess, h, sn, rv, vp) in [
            ("desktop", &mut s, &mut host, &mut snap, &mut rev, desktop_vp),
            ("phone", &mut ps, &mut phost, &mut psnap, &mut prev, phone_vp),
        ] {
            for (family, id) in families {
                sync_sketch(sess, h, sn, rv, vp, [UiAction::SelectBrush { id }]);
                let fit = sn.settings_bar_fit.as_ref().as_ref()
                    .unwrap_or_else(|| panic!("{vp_name}/{family}: missing settings_bar_fit"));
                let bar_bounds = sn.bar_presentation(layer_ui::CanvasBarSlot::Settings)
                    .and_then(|p| p.layout)
                    .map(|l| l.bounds)
                    .unwrap_or_else(|| panic!("{vp_name}/{family}: missing settings bar layout"));
                assert!(
                    bar_bounds.x >= -0.5 && bar_bounds.x + bar_bounds.width <= vp[0] + 0.5 && fit.more.x + fit.more.width <= bar_bounds.width + 0.5,
                    "{vp_name}/{family}: brush bar overflows vp={vp:?} bounds={bar_bounds:?} fit={fit:?}"
                );
            }
        }
    }

    #[test]
    fn brush_more_menu_header_holds_reset_and_edit_brush_at_the_right_and_reset_restores_the_bar() {
        let vp = [1366.0, 1024.0];
        let (mut s, mut host, mut snap, mut rev) = sketch_host(vp);
        s.set_viewport(vp, [1366, 1024]).unwrap();
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, [UiAction::Invoke { command: CommandId::DrawingBrush }]);
        let shown = |snap: &UiSnapshot| snap.bar_view(layer_ui::CanvasBarSlot::Settings).unwrap()
            .entries.iter().filter(|e| e.visible && e.item.is_some()).map(|e| e.id.clone()).collect::<Vec<_>>();
        let bar = snap.bar_view(layer_ui::CanvasBarSlot::Settings).unwrap();
        let (key, title) = (bar.key.as_deref().unwrap().to_owned(), bar.label.as_deref().unwrap().to_owned());
        let before = shown(&snap);
        let (_, more_r) = a11y_bounds(&mut host, "settings-bar-more").expect("More button");
        let open = click_center(&mut host, more_r, 100);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, open.into_ui_actions());
        rev += 2_000_000_000;
        let built = host.build_scene(vp, 1.0, Some(true), rev);
        let pop_entry = built.scene.hit_regions.popover().expect("More menu popover");
        let popover = built.scene.hit_regions.surface_bounds(pop_entry.id).expect("More menu popover bounds");
        assert_eq!(popover.width - 16.0, 364.0 * 1.25, "1.25 × the old 364 px content inside the 8 px surface inset: {popover:?}");
        let title_r = built.scene.display_list.commands.iter().find_map(|c| match c {
            ctk_scene::DrawCmd::TextRun(run) if run.text.as_ref() == title => Some(run.rect),
            _ => None,
        }).expect("title");
        let (_, reset_r) = a11y_bounds(&mut host, "settings-bar-reset").expect("Reset");
        let (_, edit_r) = a11y_bounds(&mut host, "settings-bar-edit-brush").expect("Edit Brush");
        let last_eye = snap.bar_view(layer_ui::CanvasBarSlot::Settings).unwrap().entries.iter().rfind(|e| e.item.is_some()).unwrap().id.clone();
        let (_, last_r) = a11y_bounds(&mut host, &format!("settings-bar-eye-{last_eye}")).unwrap();
        let first_eye = snap.bar_view(layer_ui::CanvasBarSlot::Settings).unwrap().entries.iter().find(|e| e.item.is_some()).unwrap().id.clone();
        let (_, eye_r) = a11y_bounds(&mut host, &format!("settings-bar-eye-{first_eye}")).unwrap();
        assert!(title_r.x - popover.x < 20.0 && title_r.max_x() <= reset_r.x, "title {title_r:?} left of Reset {reset_r:?}");
        assert!(reset_r.max_x() <= edit_r.x && (popover.max_x() - edit_r.max_x() - 18.0).abs() < 0.5, "Reset {reset_r:?} then Edit Brush {edit_r:?} at the right of {popover:?}");
        assert!((reset_r.y + reset_r.height * 0.5 - edit_r.y - edit_r.height * 0.5).abs() < 0.5 && edit_r.max_y() <= eye_r.y, "both in the header above {eye_r:?}");
        assert!(popover.max_y() - last_r.max_y() < 18.0 + last_r.height, "no footer under {last_r:?} in {popover:?}");

        let hidden = snap.bar_view(layer_ui::CanvasBarSlot::Settings).unwrap().entries.iter()
            .find(|e| !e.visible && e.item.is_some()).map(|e| e.id.clone()).expect("a hidden brush setting");
        let (_, hidden_eye) = a11y_bounds(&mut host, &format!("settings-bar-eye-{hidden}")).expect("eye toggle");
        let eye = click_center(&mut host, hidden_eye, 200);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, eye.into_ui_actions());
        assert!(s.state().workspace.layout.bar_settings.contains_key(&key));
        assert_ne!(shown(&snap), before);
        let (_, reset_r) = a11y_bounds(&mut host, "settings-bar-reset").expect("Reset stays in the open menu");
        let reset = click_center(&mut host, reset_r, 300);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, reset.into_ui_actions());
        assert!(!s.state().workspace.layout.bar_settings.contains_key(&key));
        assert_eq!(shown(&snap), before);
        let (_, edit_r) = a11y_bounds(&mut host, "settings-bar-edit-brush").expect("Edit Brush");
        let edit = click_center(&mut host, edit_r, 400);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, edit.into_ui_actions());
        assert!(snap.brush_settings.is_some(), "Edit Brush opens the brush editor from the header");

        let narrow = [470.0, 900.0];
        let (mut ns, mut nhost, mut nsnap, mut nrev) = sketch_host_on(Platform::Windows, narrow);
        ns.set_viewport(narrow, [470, 900]).unwrap();
        sync_sketch(&mut ns, &mut nhost, &mut nsnap, &mut nrev, narrow, [UiAction::Invoke { command: CommandId::DrawingBrush }]);
        let (_, more_r) = a11y_bounds(&mut nhost, "settings-bar-more").expect("narrow More button");
        let open = click_center(&mut nhost, more_r, 100);
        sync_sketch(&mut ns, &mut nhost, &mut nsnap, &mut nrev, narrow, open.into_ui_actions());
        nrev += 2_000_000_000;
        let built = nhost.build_scene(narrow, 1.0, Some(true), nrev);
        let pop_entry = built.scene.hit_regions.popover().expect("narrow More menu popover");
        let popover = built.scene.hit_regions.surface_bounds(pop_entry.id).expect("narrow More menu popover bounds");
        assert!(popover.x == 8.0 && popover.max_x() == narrow[0] - 8.0, "clamped to the viewport less its 8 px margins: {popover:?}");
    }

    #[test]
    fn brush_more_menu_dots_a_changed_setting_but_never_size_or_strength_and_the_dot_resets_it() {
        let vp = [1366.0, 1024.0];
        let (mut s, mut host, mut snap, mut rev) = sketch_host(vp);
        s.set_viewport(vp, [1366, 1024]).unwrap();
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, [UiAction::Invoke { command: CommandId::Pen }]);
        let value = |s: &UiSession<TestRenderer>, id: &str| s.state().tool_settings.iter().find(|t| t.id == id).unwrap().value;
        let smoothing = value(&s, "smoothing_strength");
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, [
            UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.5 },
            UiAction::SetToolSetting { id: "size".into(), value: 40. },
            UiAction::SetToolSetting { id: "flow".into(), value: 0.3 },
        ]);
        let (_, more_r) = a11y_bounds(&mut host, "settings-bar-more").expect("More button");
        let open = click_center(&mut host, more_r, 100);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, open.into_ui_actions());
        let bar = snap.bar_view(layer_ui::CanvasBarSlot::Settings).unwrap();
        let reset_of = |id: &str| UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::ResetSetting { id: id.into() } };
        let dot_of = |host: &WorkspaceHost, snap: &UiSnapshot, id: &str| snap.controls.wrap_action(layer_ui::ControlSurface::SettingsBar, reset_of(id))
            .and_then(|reset| host.latest_layout().hits.iter().find_map(|(r, hit)| host.latest_layout().parts
                .with_panel(*hit, |_, part| (part.button_action() == Some(&reset)).then_some((*r, reset.clone()))).flatten()));
        for id in ["size", "flow"] {
            assert!(bar.entries.iter().any(|e| e.id == id && e.item.is_some()), "{id} has a row in the More menu");
            assert!(dot_of(&host, &snap, id).is_none(), "{id} never gets a dot");
        }
        let (dot, reset) = dot_of(&host, &snap, "smoothing_strength").expect("the changed Smoothing row paints a reset dot button");
        let (_, eye_r) = a11y_bounds(&mut host, "settings-bar-eye-smoothing_strength").unwrap();
        assert!(dot.width <= 24.0 && dot.height <= 24.0 && dot.x > eye_r.max_x() && (dot.y + dot.height * 0.5 - eye_r.y - eye_r.height * 0.5).abs() < 1.0, "{dot:?} on the Smoothing row {eye_r:?}");
        let tapped = click_center(&mut host, dot, 300);
        let actions: Vec<_> = tapped.into_ui_actions().collect();
        assert_eq!(actions, [reset]);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, actions);
        assert_eq!(value(&s, "smoothing_strength"), smoothing);
        assert_eq!((value(&s, "size"), value(&s, "flow")), (40., 0.3), "only the dotted setting is reset");
        assert!(dot_of(&host, &snap, "smoothing_strength").is_none(), "the dot goes once the setting is back at its default");
        assert!(a11y_bounds(&mut host, "settings-bar-reset").is_some(), "the menu stays open");
    }

    fn open_more(s: &mut UiSession<TestRenderer>, host: &mut WorkspaceHost, snap: &mut Arc<UiSnapshot>, rev: &mut u64, vp: [f32; 2]) {
        if a11y_bounds(host, "settings-bar-reset").is_none() {
            let (_, more_r) = a11y_bounds(host, "settings-bar-more").expect("More button");
            let open = click_center(host, more_r, *rev * 10);
            sync_sketch(s, host, snap, rev, vp, open.into_ui_actions());
        }
    }

    fn press(s: &mut UiSession<TestRenderer>, host: &mut WorkspaceHost, snap: &mut Arc<UiSnapshot>, rev: &mut u64, vp: [f32; 2], author: &str) -> Vec<UiAction> {
        let (_, r) = a11y_bounds(host, author).unwrap_or_else(|| panic!("{author} in the open More menu"));
        let actions: Vec<_> = click_center(host, r, *rev * 10).into_ui_actions().collect();
        sync_sketch(s, host, snap, rev, vp, actions.clone());
        actions
    }

    fn shown_bar(snap: &UiSnapshot) -> Vec<String> {
        snap.bar_view(layer_ui::CanvasBarSlot::Settings).unwrap().items.iter().filter_map(|i| i.setting_id()).map(str::to_owned).collect()
    }

    fn first_hidden_entry(snap: &UiSnapshot) -> String {
        snap.bar_view(layer_ui::CanvasBarSlot::Settings).unwrap().entries.iter()
            .find(|e| !e.visible && e.item.is_some()).map(|e| e.id.clone()).expect("a hidden brush setting")
    }

    #[test]
    fn brush_more_menu_reset_puts_the_brush_and_its_bar_back_in_one_press() {
        let vp = [1366.0, 1024.0];
        let (mut s, mut host, mut snap, mut rev) = sketch_host(vp);
        s.set_viewport(vp, [1366, 1024]).unwrap();
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, [UiAction::Invoke { command: CommandId::Pen }]);
        let values = |s: &UiSession<TestRenderer>| s.state().tool_settings.iter().map(|t| (t.id, t.value)).collect::<Vec<_>>();
        let (fresh, bar) = (values(&s), shown_bar(&snap));
        open_more(&mut s, &mut host, &mut snap, &mut rev, vp);
        assert!(press(&mut s, &mut host, &mut snap, &mut rev, vp, "settings-bar-reset").is_empty(), "nothing to reset yet");

        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, [UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.5 }]);
        open_more(&mut s, &mut host, &mut snap, &mut rev, vp);
        assert!(!press(&mut s, &mut host, &mut snap, &mut rev, vp, "settings-bar-reset").is_empty(), "a changed brush alone enables Reset");
        assert_eq!(values(&s), fresh, "Reset puts the changed brush back");

        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, [
            UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.5 },
            UiAction::SetToolSetting { id: "size".into(), value: 40. },
        ]);
        open_more(&mut s, &mut host, &mut snap, &mut rev, vp);
        let hidden = first_hidden_entry(&snap);
        press(&mut s, &mut host, &mut snap, &mut rev, vp, &format!("settings-bar-eye-{hidden}"));
        assert_ne!(shown_bar(&snap), bar);
        let reset = press(&mut s, &mut host, &mut snap, &mut rev, vp, "settings-bar-reset");
        assert_eq!(reset.len(), 1, "one press, one action: {reset:?}");
        assert_eq!(values(&s), fresh.iter().map(|&(id, v)| (id, if id == "size" { 40. } else { v })).collect::<Vec<_>>(), "the brush is back to how it was");
        assert!(s.dispatch(UiAction::Invoke { command: CommandId::ResetBrush }).is_err(), "as Reset Brush leaves it");
        assert_eq!(shown_bar(&snap), bar, "and so is its bar");
        assert!(press(&mut s, &mut host, &mut snap, &mut rev, vp, "settings-bar-reset").is_empty(), "nothing left to reset");
    }

    #[test]
    fn brush_more_menu_eye_off_and_on_leaves_nothing_to_reset() {
        let vp = [1366.0, 1024.0];
        let (mut s, mut host, mut snap, mut rev) = sketch_host(vp);
        s.set_viewport(vp, [1366, 1024]).unwrap();
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, [UiAction::Invoke { command: CommandId::DrawingBrush }]);
        let bar = shown_bar(&snap);
        let key = snap.bar_view(layer_ui::CanvasBarSlot::Settings).unwrap().key.as_deref().unwrap().to_owned();
        open_more(&mut s, &mut host, &mut snap, &mut rev, vp);
        let hidden = first_hidden_entry(&snap);
        for _ in 0..2 {
            press(&mut s, &mut host, &mut snap, &mut rev, vp, &format!("settings-bar-eye-{hidden}"));
        }
        assert_eq!(shown_bar(&snap), bar);
        assert!(!s.state().workspace.layout.bar_settings.contains_key(&key), "a list equal to the default is not saved");
        assert!(press(&mut s, &mut host, &mut snap, &mut rev, vp, "settings-bar-reset").is_empty(), "Reset stays off with nothing to reset");
    }

    #[test]
    fn brush_more_menu_reset_on_a_copy_never_changes_its_base_brush() {
        let vp = [1366.0, 1024.0];
        let (mut s, mut host, mut snap, mut rev) = sketch_host(vp);
        s.set_viewport(vp, [1366, 1024]).unwrap();
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, [UiAction::Invoke { command: CommandId::DrawingBrush }]);
        let base = snap.bar_view(layer_ui::CanvasBarSlot::Settings).unwrap().key.as_deref().unwrap().to_owned();
        open_more(&mut s, &mut host, &mut snap, &mut rev, vp);
        let hidden = first_hidden_entry(&snap);
        press(&mut s, &mut host, &mut snap, &mut rev, vp, &format!("settings-bar-eye-{hidden}"));
        let (base_list, inherited) = (s.state().workspace.layout.bar_settings.get(&base).cloned().unwrap(), shown_bar(&snap));
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, [
            UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::Open },
            UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::Duplicate },
            UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::Close },
        ]);
        let copy = snap.bar_view(layer_ui::CanvasBarSlot::Settings).unwrap().key.as_deref().unwrap().to_owned();
        assert_ne!(copy, base);
        assert_eq!(shown_bar(&snap), inherited, "the copy shows the bar it inherits");
        open_more(&mut s, &mut host, &mut snap, &mut rev, vp);
        assert!(press(&mut s, &mut host, &mut snap, &mut rev, vp, "settings-bar-reset").is_empty(), "an inherited list is the copy's default");
        assert_eq!(s.state().workspace.layout.bar_settings.get(&base), Some(&base_list));

        let shown = first_hidden_entry(&snap);
        press(&mut s, &mut host, &mut snap, &mut rev, vp, &format!("settings-bar-eye-{shown}"));
        assert!(s.state().workspace.layout.bar_settings.contains_key(&copy));
        assert!(!press(&mut s, &mut host, &mut snap, &mut rev, vp, "settings-bar-reset").is_empty(), "the copy's own list can be reset");
        assert!(!s.state().workspace.layout.bar_settings.contains_key(&copy));
        assert_eq!(s.state().workspace.layout.bar_settings.get(&base), Some(&base_list), "the base brush keeps its list");
        assert_eq!(shown_bar(&snap), inherited);
    }

    #[test]
    fn brush_more_menu_dots_a_changed_setting_the_panel_does_not_show() {
        brush_more_menu_dots(layer_core::DefaultBrushPreset::WatercolorWash, "hardness", false);
        brush_more_menu_dots(layer_core::DefaultBrushPreset::Paintbrush, "spacing", true);
    }

    fn brush_more_menu_dots(preset: layer_core::DefaultBrushPreset, id: &str, listed: bool) {
        let vp = [1366.0, 1024.0];
        let (mut s, mut host, mut snap, mut rev) = sketch_host(vp);
        s.set_viewport(vp, [1366, 1024]).unwrap();
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, [UiAction::SelectBrush { id: preset as u32 }]);
        let bar = snap.bar_view(layer_ui::CanvasBarSlot::Settings).unwrap();
        assert_eq!(s.state().tool_settings.iter().any(|t| t.id == id), listed);
        assert!(!s.state().tool_panel_settings().any(|t| t.id == id));
        let mut entries: Vec<_> = bar.entries.iter().map(|e| layer_ui::BarEntry { id: e.id.clone(), visible: e.visible }).collect();
        entries.push(layer_ui::BarEntry { id: id.into(), visible: true });
        let key = bar.key.as_deref().unwrap().to_owned();
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, [UiAction::Customize { action: CustomizationAction::SetBarSettings { key, entries } }]);
        let numeric = |snap: &UiSnapshot| snap.bar_view(layer_ui::CanvasBarSlot::Settings).unwrap().entries.iter()
            .find(|e| e.id == id).and_then(|e| e.item.as_ref()).and_then(|item| match &item.option {
                layer_ui::ToolOption::Numeric(f) => Some(f.value),
                _ => None,
            }).expect("bound setting row");
        let value = numeric(&snap);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, [UiAction::SetToolSetting { id: id.into(), value: value * 0.5 }]);
        assert_ne!(numeric(&snap), value);
        open_more(&mut s, &mut host, &mut snap, &mut rev, vp);
        let reset = snap.controls.wrap_action(layer_ui::ControlSurface::SettingsBar, UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::ResetSetting { id: id.into() } });
        let dot = reset.as_ref().and_then(|reset| host.latest_layout().hits.iter().find_map(|(r, hit)| host.latest_layout().parts
            .with_panel(*hit, |_, part| (part.button_action() == Some(reset)).then_some(*r)).flatten()));
        let dot = dot.expect("the changed bound setting paints a reset dot");
        let actions: Vec<_> = click_center(&mut host, dot, rev * 10).into_ui_actions().collect();
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, actions);
        assert_eq!(numeric(&snap), value, "the dot resets it");
    }

    #[test]
    fn paint_and_photo_filters_panel_mounts_bar_and_applies_or_cancels() {
        use layer_ui::WorkspacePreset;
        for preset in [WorkspacePreset::Illustrator, WorkspacePreset::Photographer] {
            for vp in [[1366.0, 1024.0], [390.0, 844.0]] {
                let (mut s, mut host, mut snap, mut rev) = sketch_host(vp);
                s.set_viewport(vp, [vp[0] as u32, vp[1] as u32]).unwrap();
                let workspace = Box::new(layer_ui::WorkspaceState { layout: preset.layout(Platform::Gtk), ..s.state().workspace.clone() });
                sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, [
                    UiAction::RestoreWorkspace { workspace },
                ]);
                let before_layers = s.state().layers.len();
                let before_undo = s.engine().undo_len();
                let choice_actions = if vp[0] < 500.0 {
                    sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, [
                        UiAction::Phone { action: layer_ui::PhoneAction::Picker { picker: layer_ui::DrawerPicker::Filters } },
                    ]);
                    vec![
                        UiAction::Effect { action: EffectAction::TryFilter { effect: "gaussian_blur".into() } },
                        UiAction::Customize { action: CustomizationAction::CloseExpanded },
                    ]
                } else {
                    vec![s.state().adjustments.iter().find(|c| c.id.as_ref() == "gaussian_blur").unwrap().action.clone()]
                };
                sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, choice_actions);
                assert!(s.has_filter_trial());
                assert_eq!(s.state().layers.len(), before_layers);

                let (_, cancel_r) = a11y_bounds(&mut host, "settings-bar-filter-cancel").expect("Cancel ✕ button");
                let (_, apply_r) = a11y_bounds(&mut host, "settings-bar-filter-apply").expect("Apply ✓ button");
                assert!(cancel_r.x + cancel_r.width <= apply_r.x + 0.5);
                if let Some((_, more_r)) = a11y_bounds(&mut host, "settings-bar-more") {
                    let open = click_center(&mut host, more_r, 50);
                    sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, open.into_ui_actions());
                    assert!(a11y_bounds(&mut host, "settings-bar-reset").is_some(), "filter popover opened");
                    let close = click_center(&mut host, more_r, 60);
                    sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, close.into_ui_actions());
                }

                let cancelled = click_center(&mut host, cancel_r, 100);
                sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, cancelled.into_ui_actions());
                assert!(!s.has_filter_trial());
                assert_eq!(s.state().layers.len(), before_layers);
                assert_eq!(s.engine().undo_len(), before_undo);

                sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, [
                    UiAction::Effect { action: EffectAction::TryFilter { effect: "gaussian_blur".into() } },
                ]);
                let (_, apply_r) = a11y_bounds(&mut host, "settings-bar-filter-apply").expect("Apply ✓ button");
                let applied = click_center(&mut host, apply_r, 200);
                sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, applied.into_ui_actions());
                assert!(!s.has_filter_trial());
                assert_eq!(s.state().layers.len(), before_layers + 1);
                assert_eq!(s.engine().undo_len(), before_undo + 1);
            }
        }
    }

    #[test]
    fn the_canvas_shows_the_arrow_while_a_popup_takes_its_presses_and_the_tool_cursor_after() {
        use ctk::{CursorDevice, PointerSource};
        use ctk_scene::CursorIcon::{Default as Arrow, Hidden};
        let viewport = [1440.0, 900.0];
        let (mut s, mut host, mut snap, mut rev) = sketch_host(viewport);
        host.set_canvas_cursor_hint(Hidden);
        let canvas = [520.0, 300.0];
        let settle = |s: &mut UiSession<TestRenderer>, host: &mut WorkspaceHost, snap: &mut Arc<UiSnapshot>, rev: &mut u64, actions: Vec<UiAction>| {
            sync_sketch(s, host, snap, rev, viewport, actions);
            host.record_submitted_scene(*rev);
            host.ack_scene_presented(*rev);
        };
        let cursor = |host: &WorkspaceHost, source: PointerSource| host.cursor_decision().for_device(CursorDevice::of(source).unwrap());
        let hover = |host: &mut WorkspaceHost, source: PointerSource, at: [f32; 2], t: u64| {
            let _ = host.pointer_hover_with(Some(at), Some(source), KeyModifiers::default(), t);
            cursor(host, source)
        };
        let settings_more = a11y_bounds(&mut host, "settings-bar-more").expect("tool settings bar … button").1;
        let undo_tile = a11y_bounds(&mut host, "tile-toolbar:19-20").expect("toolbar Undo tile").1;
        let mut t = 1_000;
        for (name, opener, context) in [("tool settings bar …", settings_more, false), ("toolbar context menu", undo_tile, true)] {
            for source in [PointerSource::Mouse { button: MouseButton::Primary }, PointerSource::Pen { tool_id: 7 }] {
                t += 1_000;
                assert_eq!(hover(&mut host, source, canvas, t), Hidden, "{name}, {source:?}: the brush draws its own outline");
                let center = [opener.x + opener.width * 0.5, opener.y + opener.height * 0.5];
                let _ = hover(&mut host, source, center, t + 10);
                let opened = if context { host.secondary_click(center, t + 20) } else { click_center(&mut host, opener, t + 20) };
                settle(&mut s, &mut host, &mut snap, &mut rev, opened.into_ui_actions().collect());
                assert!(host.popup_open(), "{name} is open");
                assert_eq!(hover(&mut host, source, canvas, t + 30), Arrow, "{name}, {source:?}: a canvas press only closes it");
                let _ = host.dismiss_transient(None);
                host.close_menu_popup();
                settle(&mut s, &mut host, &mut snap, &mut rev, Vec::new());
                assert!(!host.popup_open(), "{name} closed");
                let _ = host.presented_hover(Some((canvas, source, KeyModifiers::default())), t + 40);
                assert_eq!(cursor(&host, source), Hidden, "{name}, {source:?}: the tool cursor is back without moving");
            }
        }
    }

    #[test]
    fn settings_bar_position_drag_escape_and_phone_exclusion() {
        use layer_ui::SettingsBarPosition as P;
        let desktop_vp = [1400.0, 900.0];
        let (mut s, mut host, mut snap, _) = sketch_host(desktop_vp);
        let mut t_ns = 10_000_000u64;
        s.set_viewport(desktop_vp, [1400, 900]).unwrap();
        sync_sketch_at(&mut s, &mut host, &mut snap, &mut t_ns, desktop_vp, vec![
            UiAction::Invoke { command: CommandId::Fill },
        ]);
        assert_eq!(s.state().workspace.layout.settings_bar_position, P::BottomCenter);

        let settle_start_ns = t_ns;
        sync_sketch_at(&mut s, &mut host, &mut snap, &mut t_ns, desktop_vp, vec![
            UiAction::Customize { action: CustomizationAction::SetSettingsBarPosition { position: P::TopRight } },
        ]);
        assert_eq!(s.state().workspace.layout.settings_bar_position, P::TopRight);
        assert!(host.has_active_transitions(), "a new position animates the bar there");

        let mid_vp = [1100.0, 900.0];
        t_ns = settle_start_ns + 100_000_000;
        s.set_viewport(mid_vp, [1100, 900]).unwrap();
        sync_sketch_at(&mut s, &mut host, &mut snap, &mut t_ns, mid_vp, Vec::new());
        assert!(host.has_active_transitions(), "settle stays active during mid-flight resize");
        t_ns = settle_start_ns + 245_000_000;
        let _ = host.build_scene(mid_vp, 1.0, Some(true), t_ns);
        let (_, before_expiry) = a11y_bounds(&mut host, "settings-bar").expect("bar just before expiry");
        t_ns = settle_start_ns + 280_000_000;
        let _ = host.build_scene(mid_vp, 1.0, Some(true), t_ns);
        assert!(!host.has_active_transitions(), "ease-out settle completes after mid-flight resize");
        let (_, resized_bar) = a11y_bounds(&mut host, "settings-bar").expect("resized bar");
        assert!(
            (before_expiry.x - resized_bar.x).abs() < 15.0 && (before_expiry.y - resized_bar.y).abs() < 15.0,
            "mid-flight resize eases to new right edge without final jump: before={before_expiry:?} after={resized_bar:?}"
        );
        assert!(resized_bar.max_x() <= mid_vp[0] + 1.0 && resized_bar.max_x() >= mid_vp[0] - 40.0, "resized TopRight settles at new right edge: {resized_bar:?}");
        s.set_viewport(desktop_vp, [1400, 900]).unwrap();
        t_ns += 50_000_000;
        sync_sketch_at(&mut s, &mut host, &mut snap, &mut t_ns, desktop_vp, Vec::new());

        let before_same_gen = s.workspace_layout_generation();
        sync_sketch_at(&mut s, &mut host, &mut snap, &mut t_ns, desktop_vp, vec![
            UiAction::Customize { action: CustomizationAction::SetSettingsBarPosition { position: P::TopRight } },
        ]);
        assert_eq!(s.workspace_layout_generation(), before_same_gen, "same-slot selection skips history");
        sync_sketch_at(&mut s, &mut host, &mut snap, &mut t_ns, desktop_vp, vec![
            UiAction::Invoke { command: CommandId::UndoWorkspace },
        ]);
        assert_eq!(s.state().workspace.layout.settings_bar_position, P::BottomCenter, "Undo restores previous bar position");
        assert!(host.has_active_transitions(), "Undo animates bar back to previous slot");
        t_ns += 300_000_000;
        let _ = host.build_scene(desktop_vp, 1.0, Some(true), t_ns);
        assert!(!host.has_active_transitions());
        sync_sketch_at(&mut s, &mut host, &mut snap, &mut t_ns, desktop_vp, vec![
            UiAction::Customize { action: CustomizationAction::SetSettingsBarPosition { position: P::TopRight } },
        ]);
        t_ns += 300_000_000;
        let _ = host.build_scene(desktop_vp, 1.0, Some(true), t_ns);

        let (_, bar_r) = a11y_bounds(&mut host, "settings-bar").expect("settings bar bounds");
        let grab = settings_bar_gap(&snap, bar_r);
        t_ns += 20_000_000;
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, grab, desktop_vp, t_ns));
        assert!(host.has_active_drag(), "pressing gap between controls captures bar drag");
        t_ns += 10_000_000;
        let tap_up = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, grab, desktop_vp, t_ns));
        assert!(tap_up.into_ui_actions().next().is_none(), "tap without movement does nothing");
        assert_eq!(s.state().workspace.layout.settings_bar_position, P::TopRight);

        t_ns += 20_000_000;
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, grab, desktop_vp, t_ns));
        t_ns += 20_000_000;
        let m1 = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [grab[0] - 120.0, grab[1]], desktop_vp, t_ns));
        assert!(m1.needs_rebuild, "first move past slop rebuilds");
        t_ns += 5_000_000;
        let _ = host.build_scene(desktop_vp, 1.0, Some(true), t_ns);
        let x1 = a11y_bounds(&mut host, "settings-bar").expect("bar after move 1").1.x;
        t_ns += 15_000_000;
        let m2 = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [grab[0] - 320.0, grab[1]], desktop_vp, t_ns));
        assert!(m2.needs_rebuild, "subsequent move rebuilds instead of freezing");
        t_ns += 5_000_000;
        let _ = host.build_scene(desktop_vp, 1.0, Some(true), t_ns);
        let x2 = a11y_bounds(&mut host, "settings-bar").expect("bar after move 2").1.x;
        assert!(x2 < x1 - 150.0, "bar continues tracking successive moves: x1={x1} x2={x2}");
        t_ns += 15_000_000;
        let up = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [140.0, 90.0], desktop_vp, t_ns));
        t_ns += 5_000_000;
        let _ = host.build_scene(desktop_vp, 1.0, Some(true), t_ns);
        let (_, pre_ack_bar) = a11y_bounds(&mut host, "settings-bar").expect("presented bar before ack");
        assert!(pre_ack_bar.x < 300.0, "before ack presented bar stays held at release instead of reversing to TopRight: {pre_ack_bar:?}");
        sync_sketch_at(&mut s, &mut host, &mut snap, &mut t_ns, desktop_vp, up.into_ui_actions().collect());
        assert_eq!(s.state().workspace.layout.settings_bar_position, P::TopLeft, "drag released near top-left settles there");
        let saved: layer_ui::DockLayout = serde_json::from_value(serde_json::to_value(&s.state().workspace.layout).unwrap()).unwrap();
        assert_eq!(saved.settings_bar_position, P::TopLeft);

        t_ns += 300_000_000;
        let _ = host.build_scene(desktop_vp, 1.0, Some(true), t_ns);
        let (_, tl_bar) = a11y_bounds(&mut host, "settings-bar").expect("top-left bar");
        let tl_grab = settings_bar_gap(&snap, tl_bar);
        t_ns += 10_000_000;
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, tl_grab, desktop_vp, t_ns));
        t_ns += 20_000_000;
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [1100.0, 820.0], desktop_vp, t_ns));
        t_ns += 10_000_000;
        let drop_undo_up = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [1100.0, 820.0], desktop_vp, t_ns));
        t_ns += 5_000_000;
        let _ = host.build_scene(desktop_vp, 1.0, Some(true), t_ns);
        let (_, held_before_batch) = a11y_bounds(&mut host, "settings-bar").expect("held before batched undo");
        assert!(held_before_batch.x > 600.0, "held at release before batched ack: {held_before_batch:?}");
        let mut batch_change = layer_ui::UiChange::default();
        for action in drop_undo_up.into_ui_actions() {
            batch_change = batch_change.merged(s.dispatch(action).unwrap());
        }
        batch_change = batch_change.merged(s.dispatch(UiAction::Invoke { command: CommandId::UndoWorkspace }).unwrap());
        assert_eq!(s.state().workspace.layout.settings_bar_position, P::TopLeft, "drop + immediate undo returns to TopLeft");
        let batch_seq = host.next_action_seq();
        snap = Arc::new(snap.publish_session(&mut s, batch_change, batch_seq));
        t_ns += 5_000_000;
        host.update_snapshot(snap.clone(), t_ns);
        let _ = host.build_scene(desktop_vp, 1.0, Some(true), t_ns);
        assert!(host.has_active_transitions(), "batched drop+undo clears pending hold and settles back");
        t_ns += 300_000_000;
        let _ = host.build_scene(desktop_vp, 1.0, Some(true), t_ns);
        assert!(!host.has_active_transitions());
        let (_, back_at_tl) = a11y_bounds(&mut host, "settings-bar").expect("bar settled back after batched undo");
        assert!((back_at_tl.x - tl_bar.x).abs() < 2.0 && (back_at_tl.y - tl_bar.y).abs() < 2.0, "batched drop+undo settles back to TopLeft instead of pinning: {back_at_tl:?} vs {tl_bar:?}");

        for target_slot in [P::TopCenter, P::TopRight, P::BottomCenter, P::BottomRight] {
            t_ns += 300_000_000;
            let _ = host.build_scene(desktop_vp, 1.0, Some(true), t_ns);
            let (_, cur_bar) = a11y_bounds(&mut host, "settings-bar").expect("current bar");
            let g = settings_bar_gap(&snap, cur_bar);
            let resolved = s.layout(desktop_vp);
            let dst = layer_ui::place_settings_bar_at(
                snap.bar_view(layer_ui::CanvasBarSlot::Settings).unwrap(),
                &layer_ui_kit::components::header::canvas_bar_measure(
                    snap.bar_view(layer_ui::CanvasBarSlot::Settings).unwrap(),
                    &layer_ui_kit::CapyTheme::dark_default(),
                    &snap.settings.localization,
                ),
                &resolved,
                target_slot,
            ).0.bounds;
            let up_pos = [g[0] + (dst.x - cur_bar.x), g[1] + (dst.y - cur_bar.y)];
            let mid_pos = [(g[0] + up_pos[0]) * 0.5, (g[1] + up_pos[1]) * 0.5];
            t_ns += 10_000_000;
            let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, g, desktop_vp, t_ns));
            t_ns += 10_000_000;
            let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, mid_pos, desktop_vp, t_ns));
            t_ns += 10_000_000;
            let up = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, up_pos, desktop_vp, t_ns));
            sync_sketch_at(&mut s, &mut host, &mut snap, &mut t_ns, desktop_vp, up.into_ui_actions().collect());
            assert_eq!(s.state().workspace.layout.settings_bar_position, target_slot, "dropping on {target_slot:?} with Up beyond last Move saves {target_slot:?}");
        }

        t_ns += 300_000_000;
        let _ = host.build_scene(desktop_vp, 1.0, Some(true), t_ns);
        sync_sketch_at(&mut s, &mut host, &mut snap, &mut t_ns, desktop_vp, vec![
            UiAction::Customize { action: CustomizationAction::SetSettingsBarPosition { position: P::TopLeft } },
        ]);
        t_ns += 300_000_000;
        let _ = host.build_scene(desktop_vp, 1.0, Some(true), t_ns);
        let (_, tr_dst_check) = layer_ui::nearest_settings_bar_position(
            snap.bar_view(layer_ui::CanvasBarSlot::Settings).unwrap(),
            &layer_ui_kit::components::header::canvas_bar_measure(
                snap.bar_view(layer_ui::CanvasBarSlot::Settings).unwrap(),
                &layer_ui_kit::CapyTheme::dark_default(),
                &snap.settings.localization,
            ),
            &s.layout(desktop_vp),
            [1350.0, 20.0],
        );
        sync_sketch_at(&mut s, &mut host, &mut snap, &mut t_ns, desktop_vp, vec![
            UiAction::Customize { action: CustomizationAction::SetSettingsBarPosition { position: P::TopRight } },
        ]);
        t_ns += 50_000_000;
        let _ = host.build_scene(desktop_vp, 1.0, Some(true), t_ns);
        let (_, mid_bar) = a11y_bounds(&mut host, "settings-bar").expect("mid-flight bar");
        assert!(mid_bar.x < tr_dst_check.x - 100.0, "bar is still in flight toward TopRight: mid={mid_bar:?} dst={tr_dst_check:?}");
        let mid_grab = settings_bar_gap(&snap, mid_bar);
        t_ns += 5_000_000;
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, mid_grab, desktop_vp, t_ns));
        t_ns += 10_000_000;
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [mid_grab[0] + 50.0, mid_grab[1]], desktop_vp, t_ns));
        t_ns += 5_000_000;
        let esc = host.key_press(&key_press(ctk::text_edit::KEYSYM_ESCAPE, ""), ctk::KeyPhase::Down(None), t_ns);
        assert!(esc.consumed);
        let _ = host.build_scene(desktop_vp, 1.0, Some(true), t_ns);
        let (_, after_esc) = a11y_bounds(&mut host, "settings-bar").expect("bar right after Escape");
        assert!(
            (after_esc.x - (mid_bar.x + 50.0)).abs() < 20.0 && after_esc.x < tr_dst_check.x,
            "Escape from mid-flight regrab settles from current dragged origin without jumping past destination: after_esc={after_esc:?} mid={mid_bar:?} dst={tr_dst_check:?}"
        );
        assert_eq!(s.state().workspace.layout.settings_bar_position, P::TopRight, "Escape cancels drag without changing position");
        t_ns += 300_000_000;
        let _ = host.build_scene(desktop_vp, 1.0, Some(true), t_ns);
        assert!(!host.has_active_transitions());
        let (_, settled_esc) = a11y_bounds(&mut host, "settings-bar").expect("settled after Escape");
        assert!((settled_esc.x - tr_dst_check.x).abs() < 2.0, "bar finishes settling to resolved origin after Escape: {settled_esc:?} vs {tr_dst_check:?}");

        host.set_reduced_motion(true);
        t_ns += 50_000_000;
        let _ = host.build_scene(desktop_vp, 1.0, Some(true), t_ns);
        sync_sketch_at(&mut s, &mut host, &mut snap, &mut t_ns, desktop_vp, vec![
            UiAction::Customize { action: CustomizationAction::SetSettingsBarPosition { position: P::TopLeft } },
        ]);
        assert!(!host.has_active_transitions(), "reduced motion jumps immediately");

        let phone_vp = [390.0, 844.0];
        let (mut ps, mut phost, mut psnap, mut prev) = sketch_host(phone_vp);
        ps.set_viewport(phone_vp, [390, 844]).unwrap();
        sync_sketch(&mut ps, &mut phost, &mut psnap, &mut prev, phone_vp, [
            UiAction::Invoke { command: CommandId::ShowToolSettingsBar },
            UiAction::Invoke { command: CommandId::Fill },
        ]);
        let (_, pmore) = a11y_bounds(&mut phost, "settings-bar-more").expect("phone more button");
        let popen = click_center(&mut phost, pmore, 100);
        sync_sketch(&mut ps, &mut phost, &mut psnap, &mut prev, phone_vp, popen.into_ui_actions());
        sync_sketch(&mut ps, &mut phost, &mut psnap, &mut prev, phone_vp, [
            UiAction::Customize { action: CustomizationAction::CloseExpanded },
        ]);
        let (_, pbar) = a11y_bounds(&mut phost, "settings-bar").expect("phone settings bar bounds");
        let pgrab = settings_bar_gap(&psnap, pbar);
        let _ = phost.dispatch_pointer(PointerEvent::touch(1, PointerPhase::Down, pgrab, phone_vp, 200_000_000));
        assert!(!phost.has_active_drag(), "phone never starts bar drag");
        let _ = phost.dispatch_pointer(PointerEvent::touch(1, PointerPhase::Move, [pgrab[0], 100.0], phone_vp, 220_000_000));
        let pup = phost.dispatch_pointer(PointerEvent::touch(1, PointerPhase::Up, [pgrab[0], 100.0], phone_vp, 240_000_000));
        sync_sketch(&mut ps, &mut phost, &mut psnap, &mut prev, phone_vp, pup.into_ui_actions());
        assert_eq!(ps.state().workspace.layout.settings_bar_position, P::BottomCenter, "phone never drags bar");
    }

    #[test]
    fn dragged_settings_bar_is_drawn_hit_and_read_where_the_pointer_holds_it() {
        let vp = [1400.0, 900.0];
        let (mut s, mut host, mut snap, _) = sketch_host(vp);
        s.set_viewport(vp, [1400, 900]).unwrap();
        let mut t_ns = 10_000_000u64;
        let mouse = |phase, at, t_ns| PointerEvent::mouse(MouseButton::Primary, phase, at, vp, t_ns);
        for (context, start) in [
            ("tool", UiAction::Invoke { command: CommandId::Fill }),
            ("filter try", UiAction::Effect { action: EffectAction::TryFilter { effect: "hue_saturation".into() } }),
        ] {
            sync_sketch_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![start]);
            t_ns += 500_000_000;
            let rest = shown_settings_bar(&mut host, &snap, vp, t_ns, [0.0, 0.0]);
            let grab = settings_bar_gap(&snap, rest);
            t_ns += 10_000_000;
            let _ = host.dispatch_pointer(mouse(PointerPhase::Down, grab, t_ns));
            let mut at = grab;
            for shift in [[-50.0, -120.0], [-180.0, -250.0], [120.0, -330.0]] {
                at = [grab[0] + shift[0], grab[1] + shift[1]];
                t_ns += 8_000_000;
                let _ = host.dispatch_pointer(mouse(PointerPhase::Move, at, t_ns));
                let shown = shown_settings_bar(&mut host, &snap, vp, t_ns, grab);
                assert_eq!(shown, rest.translate(shift[0], shift[1]), "{context} {shift:?}: the drawn bar follows the pointer");
            }
            t_ns += 8_000_000;
            let _ = host.dispatch_pointer(mouse(PointerPhase::Cancel, at, t_ns));
            t_ns += 1_000_000_000;
            let _ = host.build_scene(vp, 1.0, Some(true), t_ns);
        }
    }

    fn settings_bar_slot(s: &UiSession<TestRenderer>, snap: &UiSnapshot, viewport: [f32; 2], slot: layer_ui::SettingsBarPosition) -> Rect {
        let bar = snap.bar_view(layer_ui::CanvasBarSlot::Settings).expect("settings bar view");
        let measure = layer_ui_kit::components::header::canvas_bar_measure(bar, &layer_ui_kit::CapyTheme::dark_default(), &snap.settings.localization);
        layer_ui_kit::bounds_to_rect(layer_ui::place_settings_bar_at(bar, &measure, &s.layout(viewport), slot).0.bounds)
    }

    fn move_settings_bar(s: &mut UiSession<TestRenderer>, host: &mut WorkspaceHost, snap: &mut Arc<UiSnapshot>, t_ns: &mut u64, viewport: [f32; 2],
        slot: layer_ui::SettingsBarPosition,
    ) -> Rect {
        sync_sketch_at(s, host, snap, t_ns, viewport, set_slot(slot));
        *t_ns += 600_000_000;
        shown_settings_bar(host, snap, viewport, *t_ns, [0.0, 0.0])
    }

    fn drop_settings_bar(host: &mut WorkspaceHost, viewport: [f32; 2], grab: [f32; 2], path: &[[f32; 2]], t_ns: &mut u64) -> Vec<UiAction> {
        let mouse = |phase, at: [f32; 2], t_ns| PointerEvent::mouse(MouseButton::Primary, phase, [grab[0] + at[0], grab[1] + at[1]], viewport, t_ns);
        let mut actions: Vec<UiAction> = host.dispatch_pointer(mouse(PointerPhase::Down, [0.0, 0.0], *t_ns)).into_ui_actions().collect();
        let (last, moves) = path.split_last().expect("a drop point");
        for at in moves {
            *t_ns += 8_000_000;
            actions.extend(host.dispatch_pointer(mouse(PointerPhase::Move, *at, *t_ns)).into_ui_actions());
        }
        *t_ns += 8_000_000;
        actions.extend(host.dispatch_pointer(mouse(PointerPhase::Up, *last, *t_ns)).into_ui_actions());
        actions
    }

    fn set_slot(slot: layer_ui::SettingsBarPosition) -> Vec<UiAction> {
        vec![UiAction::Customize { action: CustomizationAction::SetSettingsBarPosition { position: slot } }]
    }

    #[test]
    fn settings_bar_follows_mouse_pen_and_touch_and_springs_into_the_nearest_slot_with_release_velocity() {
        use layer_ui::SettingsBarPosition as P;
        let vp = [1400.0, 900.0];
        let (mut s, mut host, mut snap, _) = sketch_host(vp);
        s.set_viewport(vp, [1400, 900]).unwrap();
        let spring = ctk::settle::CAROUSEL_SPRING.curve();
        let (step, dt_ns) = ([-50.0f32, -40.0f32], 8_000_000u64);
        let velocity = step.map(|d| d * 1e9 / dt_ns as f32);
        let mut t = 100_000_000u64;
        for (context, start) in [
            ("tool", UiAction::Invoke { command: CommandId::Fill }),
            ("filter try", UiAction::Effect { action: EffectAction::TryFilter { effect: "hue_saturation".into() } }),
        ] {
            sync_sketch_at(&mut s, &mut host, &mut snap, &mut t, vp, vec![start]);
            let bar_context = snap.bar_view(layer_ui::CanvasBarSlot::Settings).expect("settings bar view").context;
            for device in ["mouse", "pen", "touch"] {
                let contact = |phase, pos: [f32; 2], t_ns: u64| match device {
                    "mouse" => PointerEvent::mouse(MouseButton::Primary, phase, pos, vp, t_ns),
                    "pen" => PointerEvent::pen(1, phase, pos, vp, t_ns),
                    _ => PointerEvent::touch(9, phase, pos, vp, t_ns),
                };
                t += 50_000_000;
                let rest = move_settings_bar(&mut s, &mut host, &mut snap, &mut t, vp, P::BottomCenter);
                let slot = settings_bar_slot(&s, &snap, vp, P::BottomLeft);
                let grab = settings_bar_gap(&snap, rest);
                let mut actions: Vec<UiAction> = host.dispatch_pointer(contact(PointerPhase::Down, grab, t)).into_ui_actions().collect();
                for i in 1..=5u64 {
                    let shift = step.map(|d| d * i as f32);
                    actions.extend(host.dispatch_pointer(contact(PointerPhase::Move, [grab[0] + shift[0], grab[1] + shift[1]], t + i * dt_ns)).into_ui_actions());
                    let shown = shown_settings_bar(&mut host, &snap, vp, t + i * dt_ns, [0.0, 0.0]);
                    assert_eq!(shown, rest.translate(shift[0], shift[1]), "{context} {device}: the bar follows move {i}");
                }
                let t_up = t + 6 * dt_ns;
                let from = [rest.x + step[0] * 6.0, rest.y + step[1] * 6.0];
                actions.extend(host.dispatch_pointer(contact(PointerPhase::Up, [grab[0] + step[0] * 6.0, grab[1] + step[1] * 6.0], t_up)).into_ui_actions());
                assert_eq!(actions, set_slot(P::BottomLeft), "{context} {device}: a drag only moves the bar");
                let early = shown_settings_bar(&mut host, &snap, vp, t_up + 16_000_000, grab);
                t = t_up + 24_000_000;
                sync_sketch_at(&mut s, &mut host, &mut snap, &mut t, vp, actions);
                let after_ack = shown_settings_bar(&mut host, &snap, vp, t_up + 32_000_000, grab);
                t = t_up + 700_000_000;
                assert_eq!(shown_settings_bar(&mut host, &snap, vp, t, [0.0, 0.0]), slot, "{context} {device}: the bar rests in its slot");
                assert!(!host.has_active_transitions(), "{context} {device}: the bar comes to rest");
                assert_eq!(s.state().workspace.layout.settings_bar_position, P::BottomLeft, "{context} {device}: the slot is saved");
                assert_eq!(snap.bar_view(layer_ui::CanvasBarSlot::Settings).map(|b| b.context), Some(bar_context), "{context} {device}: the bar keeps its context");
                let area = layer_ui_kit::bounds_to_rect(layer_ui::settings_bar_slot_area(&s.layout(vp)));
                let inside = [(area.x, area.max_x() - slot.width), (area.y, area.max_y() - slot.height)];
                for (at, ms) in [(early, 16.0), (after_ack, 32.0)] {
                    for (axis, (at, slot)) in [(at.x, slot.x), (at.y, slot.y)].into_iter().enumerate() {
                        let sprung = (slot + spring.spring_state(from[axis] - slot, velocity[axis], ms * 1e-3).unwrap().0).clamp(inside[axis].0, inside[axis].1);
                        let still = slot + spring.spring_state(from[axis] - slot, 0.0, ms * 1e-3).unwrap().0;
                        assert!((at - sprung).abs() < 0.5, "{context} {device}: axis {axis} at {ms} ms follows the carousel spring from the release velocity: {at} vs {sprung}");
                        assert!((sprung - still).abs() > 5.0, "{context} {device}: the release velocity changes the path on axis {axis}");
                    }
                }
            }
        }

        host.set_reduced_motion(true);
        t += 50_000_000;
        let rest = move_settings_bar(&mut s, &mut host, &mut snap, &mut t, vp, P::BottomCenter);
        let grab = settings_bar_gap(&snap, rest);
        t += 10_000_000;
        let up = drop_settings_bar(&mut host, vp, grab, &[[-150.0, -120.0], [-300.0, -240.0]], &mut t);
        let lifted = shown_settings_bar(&mut host, &snap, vp, t + 1_000_000, [0.0, 0.0]);
        assert!(!host.has_active_transitions(), "reduced motion: no settle after lift");
        t += 2_000_000;
        sync_sketch_at(&mut s, &mut host, &mut snap, &mut t, vp, up);
        assert_eq!(s.state().workspace.layout.settings_bar_position, P::BottomLeft);
        assert!(!host.has_active_transitions(), "reduced motion: no settle after the slot is saved");
        assert_eq!(lifted, settings_bar_slot(&s, &snap, vp, P::BottomLeft), "reduced motion: the bar snaps into its slot on lift");
        assert_eq!(shown_settings_bar(&mut host, &snap, vp, t + 1_000_000, [0.0, 0.0]), lifted, "reduced motion: the saved slot keeps the bar in place");
    }

    #[test]
    fn a_flung_settings_bar_springs_into_its_slot_without_leaving_the_canvas_area() {
        use layer_ui::SettingsBarPosition as P;
        let vp = [1400.0, 900.0];
        let (mut s, mut host, mut snap, _) = sketch_host(vp);
        s.set_viewport(vp, [1400, 900]).unwrap();
        let mut t = 10_000_000u64;
        sync_sketch_at(&mut s, &mut host, &mut snap, &mut t, vp, vec![UiAction::Invoke { command: CommandId::Fill }]);
        let area = layer_ui_kit::bounds_to_rect(layer_ui::settings_bar_area(&s.layout(vp)));
        let mut rest = move_settings_bar(&mut s, &mut host, &mut snap, &mut t, vp, P::BottomCenter);
        for (slot, outward) in [(P::TopCenter, -1.0f32), (P::BottomCenter, 1.0)] {
            let dst = settings_bar_slot(&s, &snap, vp, slot);
            let grab = settings_bar_gap(&snap, rest);
            let to = |dy: f32| [dst.x - rest.x, dst.y - rest.y + dy];
            let mouse = |phase, at: [f32; 2], t_ns| PointerEvent::mouse(MouseButton::Primary, phase, [grab[0] + at[0], grab[1] + at[1]], vp, t_ns);
            t += 10_000_000;
            let mut actions: Vec<UiAction> = host.dispatch_pointer(mouse(PointerPhase::Down, [0.0, 0.0], t)).into_ui_actions().collect();
            t += 8_000_000;
            actions.extend(host.dispatch_pointer(mouse(PointerPhase::Move, to(outward * 30.0), t)).into_ui_actions());
            let free = shown_settings_bar(&mut host, &snap, vp, t, grab);
            assert_eq!(free, dst.translate(0.0, outward * 30.0), "{slot:?}: the held bar goes wherever it is dragged");
            assert!(free.y < area.y || free.max_y() > area.max_y(), "{slot:?}: the held bar may leave the canvas area: {free:?} {area:?}");
            for (k, wait) in [(160.0, 8_000_000), (160.0, 80_000_000), (120.0, 8_000_000), (80.0, 8_000_000), (40.0, 8_000_000)] {
                t += wait;
                actions.extend(host.dispatch_pointer(mouse(PointerPhase::Move, to(-outward * k), t)).into_ui_actions());
            }
            t += 8_000_000;
            actions.extend(host.dispatch_pointer(mouse(PointerPhase::Up, to(0.0), t)).into_ui_actions());
            assert_eq!(actions, set_slot(slot), "{slot:?}: the fling lands in the slot it was released on");
            let peak = shown_settings_bar(&mut host, &snap, vp, t + 32_000_000, grab);
            let edge = if outward < 0.0 { peak.y - area.y } else { area.max_y() - peak.max_y() };
            assert!(edge.abs() < 1e-3, "{slot:?}: the overshoot stops at the edge of the canvas area: {peak:?} {area:?}");
            sync_sketch_at(&mut s, &mut host, &mut snap, &mut t, vp, actions);
            t += 700_000_000;
            rest = shown_settings_bar(&mut host, &snap, vp, t, [0.0, 0.0]);
            assert_eq!((rest, host.has_active_transitions()), (dst, false), "{slot:?}: the bar springs back into its slot");
        }
    }

    #[test]
    fn a_dropped_settings_bar_heads_for_its_own_slot_until_that_slot_is_saved() {
        use layer_ui::SettingsBarPosition as P;
        let (vp, narrow) = ([1400.0, 900.0], [1100.0, 900.0]);
        let (mut s, mut host, mut snap, _) = sketch_host(vp);
        s.set_viewport(vp, [1400, 900]).unwrap();
        let mut t = 10_000_000u64;
        sync_sketch_at(&mut s, &mut host, &mut snap, &mut t, vp, vec![UiAction::Invoke { command: CommandId::Fill }]);
        let rest = move_settings_bar(&mut s, &mut host, &mut snap, &mut t, vp, P::BottomCenter);
        let grab = settings_bar_gap(&snap, rest);
        let right = settings_bar_slot(&s, &snap, vp, P::TopRight);
        let to_right = [right.x - rest.x, right.y - rest.y];
        let up = drop_settings_bar(&mut host, vp, grab, &[[to_right[0] * 0.5, to_right[1] * 0.5], to_right, to_right], &mut t);
        assert_eq!(up, set_slot(P::TopRight));
        s.set_viewport(narrow, [1100, 900]).unwrap();
        let narrow_right = settings_bar_slot(&s, &snap, narrow, P::TopRight);
        assert!(narrow_right.x < right.x - 200.0);
        t += 8_000_000;
        let _ = host.build_scene(narrow, 1.0, Some(true), t);
        t += 600_000_000;
        assert_eq!(shown_settings_bar(&mut host, &snap, narrow, t, grab), narrow_right, "before its reply the bar heads for top right in the resized window");
        sync_sketch_at(&mut s, &mut host, &mut snap, &mut t, narrow, up);
        t += 50_000_000;
        assert_eq!(shown_settings_bar(&mut host, &snap, narrow, t, grab), narrow_right, "the reply keeps the bar in place");
        assert!(!host.has_active_transitions());

        s.set_viewport(vp, [1400, 900]).unwrap();
        let rest = move_settings_bar(&mut s, &mut host, &mut snap, &mut t, vp, P::BottomCenter);
        let grab = settings_bar_gap(&snap, rest);
        let up = drop_settings_bar(&mut host, vp, grab, &[[to_right[0] * 0.5, to_right[1] * 0.5], to_right, to_right], &mut t);
        assert_eq!(up, set_slot(P::TopRight));
        let seq = host.next_action_seq();
        let change = s.dispatch(up[0].clone()).unwrap();
        let saved_right = Arc::new(snap.publish_session(&mut s, change, seq));
        t += 100_000_000;
        let flying = shown_settings_bar(&mut host, &snap, vp, t, grab);
        let left = settings_bar_slot(&s, &snap, vp, P::TopLeft);
        let regrab = settings_bar_gap(&snap, flying);
        t += 10_000_000;
        let to_left = [left.x - flying.x, left.y - flying.y];
        let up = drop_settings_bar(&mut host, vp, regrab, &[[to_left[0] * 0.5, to_left[1] * 0.5], to_left, to_left], &mut t);
        assert_eq!(up, set_slot(P::TopLeft), "a regrab before the reply drops toward another slot");
        snap = saved_right;
        t += 8_000_000;
        sync_sketch_at(&mut s, &mut host, &mut snap, &mut t, vp, Vec::new());
        t += 600_000_000;
        assert_eq!(shown_settings_bar(&mut host, &snap, vp, t, grab), left, "the earlier save does not pull the bar back to top right");
        sync_sketch_at(&mut s, &mut host, &mut snap, &mut t, vp, up);
        t += 50_000_000;
        assert_eq!(shown_settings_bar(&mut host, &snap, vp, t, grab), left);
        assert_eq!((s.state().workspace.layout.settings_bar_position, host.has_active_transitions()), (P::TopLeft, false));
    }

    #[test]
    fn a_regrabbed_settings_bar_saves_its_drop_when_an_undo_lands_while_it_is_held() {
        use layer_ui::SettingsBarPosition as P;
        let vp = [1400.0, 900.0];
        let (mut s, mut host, mut snap, _) = sketch_host(vp);
        s.set_viewport(vp, [1400, 900]).unwrap();
        let mut t = 10_000_000u64;
        sync_sketch_at(&mut s, &mut host, &mut snap, &mut t, vp, vec![UiAction::Invoke { command: CommandId::Fill }]);
        let rest = move_settings_bar(&mut s, &mut host, &mut snap, &mut t, vp, P::BottomCenter);
        let right = settings_bar_slot(&s, &snap, vp, P::TopRight);
        let to_right = [right.x - rest.x, right.y - rest.y];
        let up = drop_settings_bar(&mut host, vp, settings_bar_gap(&snap, rest), &[[to_right[0] * 0.5, to_right[1] * 0.5], to_right, to_right], &mut t);
        assert_eq!(up, set_slot(P::TopRight));
        t += 100_000_000;
        let flying = shown_settings_bar(&mut host, &snap, vp, t, [0.0, 0.0]);
        let regrab = settings_bar_gap(&snap, flying);
        let mouse = |phase, at: [f32; 2], t_ns| PointerEvent::mouse(MouseButton::Primary, phase, [regrab[0] + at[0], regrab[1] + at[1]], vp, t_ns);
        let mut actions: Vec<UiAction> = host.dispatch_pointer(mouse(PointerPhase::Down, [0.0, 0.0], t)).into_ui_actions().collect();
        t += 8_000_000;
        actions.extend(host.dispatch_pointer(mouse(PointerPhase::Move, [-40.0, 30.0], t)).into_ui_actions());
        let undone = s.dispatch(up[0].clone()).unwrap().merged(s.dispatch(UiAction::Invoke { command: CommandId::UndoWorkspace }).unwrap());
        assert_eq!(s.state().workspace.layout.settings_bar_position, P::BottomCenter, "Undo takes back the drop");
        let seq = host.next_action_seq();
        snap = Arc::new(snap.publish_session(&mut s, undone, seq));
        t += 8_000_000;
        host.update_snapshot(snap.clone(), t);
        let _ = host.build_scene(vp, 1.0, Some(true), t);
        assert!(host.has_active_drag(), "the bar is still held when the Undo reaches the screen");
        let to_right = [right.x - flying.x, right.y - flying.y];
        t += 8_000_000;
        actions.extend(host.dispatch_pointer(mouse(PointerPhase::Move, to_right, t)).into_ui_actions());
        t += 8_000_000;
        actions.extend(host.dispatch_pointer(mouse(PointerPhase::Up, to_right, t)).into_ui_actions());
        assert_eq!(actions, set_slot(P::TopRight), "dropping over top right after the Undo saves top right again");
        sync_sketch_at(&mut s, &mut host, &mut snap, &mut t, vp, actions);
        t += 700_000_000;
        assert_eq!(shown_settings_bar(&mut host, &snap, vp, t, [0.0, 0.0]), right);
        assert_eq!((s.state().workspace.layout.settings_bar_position, host.has_active_transitions()), (P::TopRight, false));
    }

    #[test]
    fn undo_during_a_same_slot_spring_slides_the_settings_bar_to_the_restored_slot() {
        use layer_ui::SettingsBarPosition as P;
        let vp = [1400.0, 900.0];
        let (mut s, mut host, mut snap, _) = sketch_host(vp);
        s.set_viewport(vp, [1400, 900]).unwrap();
        let mut t = 10_000_000u64;
        sync_sketch_at(&mut s, &mut host, &mut snap, &mut t, vp, vec![UiAction::Invoke { command: CommandId::Fill }]);
        let rest = move_settings_bar(&mut s, &mut host, &mut snap, &mut t, vp, P::TopLeft);
        let grab = settings_bar_gap(&snap, rest);
        let up = drop_settings_bar(&mut host, vp, grab, &[[60.0, 0.0], [120.0, 0.0], [120.0, 0.0]], &mut t);
        assert!(up.is_empty(), "a drop near its own slot saves nothing: {up:?}");
        t += 16_000_000;
        assert!(host.has_active_transitions(), "the bar springs back to top left");
        sync_sketch_at(&mut s, &mut host, &mut snap, &mut t, vp, vec![UiAction::Invoke { command: CommandId::UndoWorkspace }]);
        let undone = t;
        assert_eq!(s.state().workspace.layout.settings_bar_position, P::BottomCenter);
        let bottom = settings_bar_slot(&s, &snap, vp, P::BottomCenter);
        assert_ne!(shown_settings_bar(&mut host, &snap, vp, undone + 245_000_000, grab), bottom, "Undo slides the bar");
        assert!(host.has_active_transitions());
        assert_eq!(shown_settings_bar(&mut host, &snap, vp, undone + 251_000_000, grab), bottom, "Undo slides the bar in 250 ms");
        assert!(!host.has_active_transitions());
    }

    #[test]
    fn reduced_motion_stops_a_springing_settings_bar_before_and_after_its_slot_is_saved() {
        use layer_ui::SettingsBarPosition as P;
        let vp = [1400.0, 900.0];
        let (mut s, mut host, mut snap, _) = sketch_host(vp);
        s.set_viewport(vp, [1400, 900]).unwrap();
        let mut t = 10_000_000u64;
        sync_sketch_at(&mut s, &mut host, &mut snap, &mut t, vp, vec![UiAction::Invoke { command: CommandId::Fill }]);
        for saved in [false, true] {
            host.set_reduced_motion(false);
            let rest = move_settings_bar(&mut s, &mut host, &mut snap, &mut t, vp, P::BottomCenter);
            let grab = settings_bar_gap(&snap, rest);
            let path: Vec<_> = (1..=6).map(|i| [-50.0 * i as f32, -40.0 * i as f32]).collect();
            let up = drop_settings_bar(&mut host, vp, grab, &path, &mut t);
            assert_eq!(up, set_slot(P::BottomLeft));
            if saved { sync_sketch_at(&mut s, &mut host, &mut snap, &mut t, vp, up.clone()); }
            t += 8_000_000;
            assert!(host.has_active_transitions(), "saved {saved}: the bar springs");
            host.set_reduced_motion(true);
            let slot = settings_bar_slot(&s, &snap, vp, P::BottomLeft);
            assert_eq!(shown_settings_bar(&mut host, &snap, vp, t, grab), slot, "saved {saved}: reduced motion puts the bar in its slot");
            assert!(!host.has_active_transitions(), "saved {saved}: reduced motion stops the spring");
            if !saved { sync_sketch_at(&mut s, &mut host, &mut snap, &mut t, vp, up); }
            assert_eq!(shown_settings_bar(&mut host, &snap, vp, t + 1_000_000, grab), slot, "saved {saved}: the bar stays in its slot");
            t += 2_000_000;
        }
    }

    #[test]
    fn narrow_floating_bar_vertical_swipes_move_slider_without_moving_bar() {
        use layer_ui::SettingsBarPosition as P;
        let narrow_vp = [320.0, 900.0];
        let mut s = UiSession::blank_localized(
            TestRenderer,
            [320, 900],
            Platform::Windows,
            Localizer::shared(UiLanguage::English),
        ).unwrap();
        let wlayout = layer_ui::WorkspacePreset::Painter.layout(Platform::Windows);
        let wcap = layer_ui::WorkspaceCapture::from_template(&wlayout).unwrap();
        s.adopt_workspace(layer_ui::PreparedWorkspace::new(wcap).unwrap()).unwrap();
        let _ = s.finish_workspace_startup();
        s.set_host_attention(true);
        s.set_viewport(narrow_vp, [320, 900]).unwrap();
        let mut host = WorkspaceHost::with_platform(Platform::Windows);
        host.set_accessibility_active(true);
        let mut snap = Arc::new(snapshot_of(&mut s));
        host.update_snapshot(snap.clone(), 1);
        let _ = host.build_scene(narrow_vp, 1.0, Some(true), 1);
        let mut rev = 10u64;
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, narrow_vp, [
            UiAction::Effect { action: EffectAction::TryFilter { effect: "hue_saturation".into() } },
        ]);
        assert!(host.latest_layout().resolved.as_ref().is_some_and(|r| r.phone.is_none()), "narrow floating test must stay non-phone");
        let fit = snap.settings_bar_fit.as_ref().as_ref().expect("narrow floating fit").clone();
        assert!(fit.items.iter().any(|i| i.id == "hue"), "hue stays on narrow bar: {:?}", fit.items);
        assert!(!fit.items.iter().any(|i| i.id == "lightness"), "lightness that does not fit is left out: {:?}", fit.items);
        assert!(fit.more.width > 0.0, "More button stays present when sliders are left out");
        let (_, more_r) = a11y_bounds(&mut host, "settings-bar-more").expect("narrow floating more");
        let (_, bar_r) = a11y_bounds(&mut host, "settings-bar").expect("narrow floating bar");
        let mounted_sliders = |host: &WorkspaceHost| -> Vec<String> {
            host.latest_layout().hits.iter().filter_map(|(_, hit)| {
                host.latest_layout().parts.with_panel(*hit, |_, part| match part {
                    PanelPart::Slider { id: SliderId::LayerProperty { key, .. }, .. } => Some(key.clone()),
                    _ => None,
                }).flatten()
            }).collect()
        };
        let hue_value = |snap: &UiSnapshot| {
            snap.bar_view(layer_ui::CanvasBarSlot::Settings).unwrap().items.iter().find_map(|i| match &i.option {
                ToolOption::Property { control, .. } if control.key == "hue" => match control.value {
                    layer_core::EffectValue::Number(v) => Some(v),
                    _ => None,
                },
                _ => None,
            }).expect("hue value")
        };
        let before_sliders = mounted_sliders(&host);
        let mut t = 100_000_000u64;
        for (label, source, frac, expect_sign) in [
            ("finger", ctk::PointerSource::Touch { id: 7 }, 0.25_f32, -1.0_f32),
            ("pen", ctk::PointerSource::Pen { tool_id: 9 }, 0.75_f32, 1.0_f32),
        ] {
            let hue_r = host.latest_layout().hits.iter().find_map(|(r, hit)| {
                host.latest_layout().parts.with_panel(*hit, |_, part| match part {
                    PanelPart::Slider { id: SliderId::LayerProperty { key, .. }, .. } if key == "hue" => Some(*r),
                    _ => None,
                }).flatten()
            }).expect("hue slider rect");
            let start = [hue_r.x + hue_r.width * frac, hue_r.y + hue_r.height * 0.5];
            let end = [start[0], start[1] - 48.0];
            let down = host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Down, start, narrow_vp, t));
            let mv = host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Move, end, narrow_vp, t + 30_000_000));
            let _ = host.build_scene(narrow_vp, 1.0, Some(true), t + 40_000_000);
            let (_, during_swipe) = a11y_bounds(&mut host, "settings-bar").expect("bar bounds during swipe");
            assert_eq!(during_swipe, bar_r, "{label}: vertical slider swipe must not drag the bar mid-swipe");
            let up = host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Up, end, narrow_vp, t + 60_000_000));
            sync_sketch(&mut s, &mut host, &mut snap, &mut rev, narrow_vp, down.into_ui_actions().chain(mv.into_ui_actions()).chain(up.into_ui_actions()));
            assert_eq!(s.state().workspace.layout.settings_bar_position, P::BottomCenter, "{label}: vertical slider swipe must not move bar");
            assert_eq!(mounted_sliders(&host), before_sliders, "{label}: vertical swipe must never step a page");
            let val = hue_value(&snap);
            assert!(val * expect_sign > 50.0, "{label}: vertical swipe at {frac} must move hue from x position, got {val}");
            t += 200_000_000;
        }
        let open_more = click_center(&mut host, more_r, t);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, narrow_vp, open_more.into_ui_actions());
        assert!(a11y_bounds(&mut host, "settings-bar-eye-lightness").is_some(), "left-out lightness slider stays reachable in More");

        let _ = s.discard_trial();
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, narrow_vp, [
            UiAction::Invoke { command: CommandId::Fill },
            UiAction::SetToolSetting { id: "tolerance".into(), value: 0.25 },
        ]);
        let (_, fill_bar_r) = a11y_bounds(&mut host, "settings-bar").expect("narrow Fill bar");
        for (label, source, dx) in [
            ("finger", ctk::PointerSource::Touch { id: 8 }, 0.0_f32),
            ("pen", ctk::PointerSource::Pen { tool_id: 10 }, -14.0_f32),
        ] {
            t += 1_200_000_000;
            sync_sketch(&mut s, &mut host, &mut snap, &mut rev, narrow_vp, [
                UiAction::SetToolSetting { id: "tolerance".into(), value: 0.25 },
            ]);
            let track_r = host.latest_layout().hits.iter().find_map(|(r, hit)| {
                host.latest_layout().parts.with_panel(*hit, |_, part| match part {
                    PanelPart::Slider { id: SliderId::ToolSetting("tolerance"), surface: crate::panels::SliderSurface::Bar, .. } => Some(*r),
                    _ => None,
                }).flatten()
            }).expect("tolerance bar track");
            let num_r = host.latest_layout().hits.iter().find_map(|(r, hit)| {
                host.latest_layout().parts.with_panel(*hit, |_, part| match part {
                    PanelPart::NumericReadout { id: SliderId::ToolSetting("tolerance"), bar_track: Some(_), .. } => Some(*r),
                    _ => None,
                }).flatten()
            }).expect("tolerance bar number");
            let start = [num_r.x + num_r.width * 0.5, num_r.y + num_r.height * 0.5];
            let end = [start[0] + dx, start[1] - 48.0];
            let want = ((end[0] - track_r.x) / track_r.width).clamp(0.0, 1.0);
            let down = host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Down, start, narrow_vp, t));
            let mv = host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Move, end, narrow_vp, t + 30_000_000));
            let _ = host.build_scene(narrow_vp, 1.0, Some(true), t + 40_000_000);
            let (_, during) = a11y_bounds(&mut host, "settings-bar").expect("Fill bar during swipe");
            assert_eq!(during, fill_bar_r, "{label}: vertical swipe on bar number must not drag bar");
            let up = host.dispatch_pointer(PointerEvent::from_source(source, PointerPhase::Up, end, narrow_vp, t + 60_000_000));
            sync_sketch(&mut s, &mut host, &mut snap, &mut rev, narrow_vp, down.into_ui_actions().chain(mv.into_ui_actions()).chain(up.into_ui_actions()));
            let tol = s.state().tool_settings.iter().find(|f| f.id == "tolerance").unwrap().value;
            assert!((tol - want).abs() < 0.03, "{label}: vertical/diagonal swipe on bar number moves value to track x {want}, got {tol}");
        }
    }

    #[test]
    fn settings_bar_leave_springs_to_nearest_slot_with_velocity_while_true_cancels_return_to_start() {
        use layer_ui::SettingsBarPosition as P;
        let vp = [1400.0, 900.0];
        let (mut s, mut host, mut snap, _) = sketch_host(vp);
        s.set_viewport(vp, [1400, 900]).unwrap();
        let spring = ctk::settle::CAROUSEL_SPRING.curve();
        let (step, dt_ns) = ([-50.0f32, -40.0f32], 8_000_000u64);
        let velocity = step.map(|d| d * 1e9 / dt_ns as f32);
        let device_offset = 500_000_000u64;
        let mut t = 1_000_000_000u64;

        for (context, start) in [
            ("tool", UiAction::Invoke { command: CommandId::Fill }),
            ("filter try", UiAction::Effect { action: EffectAction::TryFilter { effect: "hue_saturation".into() } }),
        ] {
            sync_sketch_at(&mut s, &mut host, &mut snap, &mut t, vp, vec![start]);
            for mode in ["router_leave", "zero_pos_leave", "host_leave"] {
                t += 50_000_000;
                let rest = move_settings_bar(&mut s, &mut host, &mut snap, &mut t, vp, P::BottomCenter);
                let slot = settings_bar_slot(&s, &snap, vp, P::BottomLeft);
                let grab = settings_bar_gap(&snap, rest);
                let event = |phase, pos: [f32; 2], now: u64, dev: u64| {
                    PointerEvent::mouse(MouseButton::Primary, phase, pos, vp, now).with_device_ns(dev)
                };
                let dev_for = |now: u64| if mode == "host_leave" { now } else { now - device_offset };
                let mut actions: Vec<UiAction> = host
                    .dispatch_pointer(event(PointerPhase::Down, grab, t, dev_for(t)))
                    .into_ui_actions()
                    .collect();
                let mut last_pos = grab;
                for i in 1..=6u64 {
                    let shift = step.map(|d| d * i as f32);
                    last_pos = [grab[0] + shift[0], grab[1] + shift[1]];
                    let ti = t + i * dt_ns;
                    actions.extend(host.dispatch_pointer(event(PointerPhase::Move, last_pos, ti, dev_for(ti))).into_ui_actions());
                    let shown = shown_settings_bar(&mut host, &snap, vp, ti, [0.0, 0.0]);
                    assert_eq!(shown, rest.translate(shift[0], shift[1]), "{context} {mode}: follows move {i}");
                }
                let t_leave = t + 7 * dt_ns;
                let from = [rest.x + step[0] * 6.0, rest.y + step[1] * 6.0];
                let leave_out = match mode {
                    "router_leave" => host.dispatch_pointer(event(PointerPhase::Cancel, last_pos, t_leave, dev_for(t_leave)).with_window_leave(true)),
                    "zero_pos_leave" => host.dispatch_pointer(PointerEvent::leave(vp, t_leave).with_device_ns(dev_for(t_leave))),
                    _ => host.pointer_leave(vp, t_leave),
                };
                actions.extend(leave_out.into_ui_actions());
                assert!(!host.has_pointer_capture(), "{context} {mode}: leave ends capture");
                assert_eq!(actions, set_slot(P::BottomLeft), "{context} {mode}: leave saves nearest slot");
                let lead_s = dt_ns as f32 * 1e-9;
                let early = shown_settings_bar(&mut host, &snap, vp, t_leave + 16_000_000, grab);
                t = t_leave + 24_000_000;
                sync_sketch_at(&mut s, &mut host, &mut snap, &mut t, vp, actions);
                let after_ack = shown_settings_bar(&mut host, &snap, vp, t_leave + 32_000_000, grab);
                t = t_leave + 700_000_000;
                assert_eq!(shown_settings_bar(&mut host, &snap, vp, t, [0.0, 0.0]), slot, "{context} {mode}: settles in nearest slot");
                assert!(!host.has_active_transitions(), "{context} {mode}: comes to rest");
                assert_eq!(s.state().workspace.layout.settings_bar_position, P::BottomLeft, "{context} {mode}: slot saved");
                let area = layer_ui_kit::bounds_to_rect(layer_ui::settings_bar_slot_area(&s.layout(vp)));
                let inside = [(area.x, area.max_x() - slot.width), (area.y, area.max_y() - slot.height)];
                for (at, ms) in [(early, 16.0f32), (after_ack, 32.0)] {
                    for (axis, (at, slot)) in [(at.x, slot.x), (at.y, slot.y)].into_iter().enumerate() {
                        let sprung = (slot + spring.spring_state(from[axis] - slot, velocity[axis], ms * 1e-3 + lead_s).unwrap().0)
                            .clamp(inside[axis].0, inside[axis].1);
                        let still = slot + spring.spring_state(from[axis] - slot, 0.0, ms * 1e-3).unwrap().0;
                        assert!((at - sprung).abs() < 0.5, "{context} {mode}: axis {axis} at {ms} ms springs from drawn pos with last velocity: {at} vs {sprung}");
                        assert!((sprung - still).abs() > 5.0, "{context} {mode}: last velocity affects path on axis {axis}");
                    }
                }
            }

            t += 50_000_000;
            let rest = move_settings_bar(&mut s, &mut host, &mut snap, &mut t, vp, P::BottomCenter);
            let grab = settings_bar_gap(&snap, rest);
            let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, grab, vp, t));
            let leave_before_slop = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Cancel, grab, vp, t + dt_ns).with_window_leave(true));
            assert!(leave_before_slop.into_ui_actions().next().is_none(), "{context}: leave before slop saves nothing");
            assert_eq!(s.state().workspace.layout.settings_bar_position, P::BottomCenter);

            let slider_rect = host.latest_layout().hits.iter().find_map(|(rect, hit)| {
                (host.latest_layout().parts.with_panel(*hit, |_, part| matches!(part, PanelPart::Slider { .. })) == Some(true)).then_some(*rect)
            });
            if let Some(slider_rect) = slider_rect {
                let s_start = [slider_rect.x + slider_rect.width * 0.5, slider_rect.y + slider_rect.height * 0.5];
                t += 50_000_000;
                let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, s_start, vp, t));
                let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [s_start[0] + 40.0, s_start[1]], vp, t + dt_ns));
                assert!(host.has_pointer_capture(), "{context}: slider owns capture");
                let slider_cancel = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Cancel, [s_start[0] + 40.0, s_start[1]], vp, t + 2 * dt_ns).with_window_leave(true));
                assert!(!host.has_pointer_capture(), "{context}: window-leave cancel still releases slider capture immediately");
                t += 3 * dt_ns;
                sync_sketch_at(&mut s, &mut host, &mut snap, &mut t, vp, slider_cancel.into_ui_actions().collect());
                assert!(!host.has_active_drag(), "{context}: window-leave cancel leaves no stuck slider drag");
            }

            for cancel_kind in ["escape", "pointer_cancel", "second_contact_pen_over_touch"] {
                t += 50_000_000;
                let rest = move_settings_bar(&mut s, &mut host, &mut snap, &mut t, vp, P::BottomCenter);
                let grab = settings_bar_gap(&snap, rest);
                let touch_drag = cancel_kind == "second_contact_pen_over_touch";
                let contact = |phase, pos, now| if touch_drag {
                    PointerEvent::touch(7, phase, pos, vp, now)
                } else {
                    PointerEvent::mouse(MouseButton::Primary, phase, pos, vp, now)
                };
                let _ = host.dispatch_pointer(contact(PointerPhase::Down, grab, t));
                let mut at = grab;
                for i in 1..=6u64 {
                    let shift = step.map(|d| d * i as f32);
                    at = [grab[0] + shift[0], grab[1] + shift[1]];
                    let _ = host.dispatch_pointer(contact(PointerPhase::Move, at, t + i * dt_ns));
                }
                let t_cancel = t + 7 * dt_ns;
                let out = match cancel_kind {
                    "escape" => host.key_press(&key_press(ctk::text_edit::KEYSYM_ESCAPE, ""), ctk::KeyPhase::Down(None), t_cancel),
                    "pointer_cancel" => host.dispatch_pointer(contact(PointerPhase::Cancel, at, t_cancel)),
                    _ => {
                        let out = host.dispatch_pointer(PointerEvent::pen(2, PointerPhase::Down, [500.0, 500.0], vp, t_cancel));
                        let _ = host.dispatch_pointer(PointerEvent::pen(2, PointerPhase::Up, [500.0, 500.0], vp, t_cancel + 1));
                        out
                    }
                };
                let actions: Vec<_> = out.into_ui_actions().collect();
                assert!(actions.is_empty(), "{context} {cancel_kind}: true cancel saves no slot, got {actions:?}");
                t = t_cancel + 700_000_000;
                assert_eq!(shown_settings_bar(&mut host, &snap, vp, t, [0.0, 0.0]), rest, "{context} {cancel_kind}: returns to start slot");
                assert_eq!(s.state().workspace.layout.settings_bar_position, P::BottomCenter, "{context} {cancel_kind}: position unchanged");
            }
        }
    }

    #[test]
    fn settings_bar_controls_render_after_session_inherit_on_desktop_and_phone() {
        use layer_core::DefaultBrushPreset;
        let loc = Localizer::shared(UiLanguage::English);
        let sketch = || {
            let layout = layer_ui::WorkspacePreset::Painter.layout(Platform::Web);
            layer_ui::PreparedWorkspace::new(layer_ui::WorkspaceCapture::from_template(&layout).unwrap()).unwrap()
        };
        let slider_ids = |host: &WorkspaceHost| -> Vec<&'static str> {
            let layout = host.latest_layout();
            layout.hits.iter().filter_map(|(_, h)| match layout.parts.panel(*h) {
                Some((_, PanelPart::Slider { id: SliderId::ToolSetting(name), .. })) => Some(name),
                _ => None,
            }).collect()
        };
        let pump = |s: &mut UiSession<TestRenderer>, host: &mut WorkspaceHost, snap: &mut Arc<UiSnapshot>, rev: &mut u64, vp: [f32; 2]| {
            host.update_snapshot(snap.clone(), *rev);
            for _ in 0..4 {
                *rev += 1;
                let built = host.build_scene(vp, 1.0, Some(true), *rev);
                if built.actions.is_empty() { break; }
                for action in built.actions {
                    *rev += 1;
                    let change = s.dispatch(action).unwrap();
                    *snap = Arc::new(snap.publish_session(s, change, *rev));
                }
                host.update_snapshot(snap.clone(), *rev);
            }
        };

        for (label, vp, preset, expected_before) in [
            ("phone pen", [390.0f32, 844.0], DefaultBrushPreset::GPen, "smoothing_strength"),
            ("phone blender", [390.0, 844.0], DefaultBrushPreset::Smudge, "spread"),
            ("desktop pen", [1400.0, 900.0], DefaultBrushPreset::GPen, "smoothing_strength"),
            ("desktop blender", [1400.0, 900.0], DefaultBrushPreset::Smudge, "spread"),
        ] {
            let phys = vp.map(|v| v as u32);
            let mut seed = UiSession::blank_localized(TestRenderer, phys, Platform::Web, loc.clone()).unwrap();
            seed.dispatch(UiAction::SelectBrush { id: preset as u32 }).unwrap();
            let saved_editing = serde_json::to_string(&seed.editing_state()).unwrap();

            let mut session_a = UiSession::blank_localized(TestRenderer, phys, Platform::Web, loc.clone()).unwrap();
            session_a.set_viewport(vp, phys).unwrap();
            session_a.restore_editing(layer_ui::EditingState::restore(&saved_editing, &loc)).unwrap();
            session_a.adopt_workspace(sketch()).unwrap();
            let _ = session_a.finish_workspace_startup();
            if vp[0].min(vp[1]) < 480.0 {
                let _ = session_a.dispatch(UiAction::Invoke { command: CommandId::ShowToolSettingsBar });
            }
            session_a.set_host_attention(true);

            let mut host = WorkspaceHost::with_platform(Platform::Web);
            host.set_accessibility_active(true);
            let mut rev = 1u64;
            let mut snap = Arc::new(snapshot_of(&mut session_a));
            pump(&mut session_a, &mut host, &mut snap, &mut rev, vp);
            let gen_a = session_a.state().settings_bar.as_ref().expect("session_a bar").context.generation;
            assert!(slider_ids(&host).contains(&expected_before), "{label}: initial session paints {expected_before}");

            let mut session_c = UiSession::blank_localized(TestRenderer, phys, Platform::Web, loc.clone()).unwrap();
            let restored = session_c.inherit_restored_window_state(&session_a).unwrap();
            rev += 1;
            snap = Arc::new(snap.publish_session(&mut session_c, restored, rev));
            pump(&mut session_c, &mut host, &mut snap, &mut rev, vp);
            let gen_c = session_c.state().settings_bar.as_ref().expect("session_c bar").context.generation;
            assert_eq!(session_c.state().brush.preset, preset as u32, "{label}: restored window state keeps brush");
            assert!(gen_c > gen_a, "{label}: restored session must advance settings bar generation ({gen_c} > {gen_a})");
            assert!(snap.settings_bar_fit.is_some(), "{label}: restored session receives settings_bar_fit");
            assert!(slider_ids(&host).contains(&expected_before), "{label}: restored session paints {expected_before}");

            let mut session_b = UiSession::blank_localized(TestRenderer, phys, Platform::Web, loc.clone()).unwrap();
            let change = session_b.inherit_window_state(&session_c).unwrap();
            rev += 1;
            snap = Arc::new(snap.publish_session(&mut session_b, change, rev));
            pump(&mut session_b, &mut host, &mut snap, &mut rev, vp);

            let bar_b = session_b.state().settings_bar.as_ref().expect("session_b bar");
            assert!(
                bar_b.context.generation > gen_c,
                "{label}: inherited session must bump settings bar generation ({} > {gen_c})",
                bar_b.context.generation,
            );
            let fit_b = snap.settings_bar_fit.as_ref().as_ref().unwrap_or_else(|| panic!("{label}: inherited session must receive settings_bar_fit"));
            assert!(!fit_b.items.is_empty(), "{label}: inherited fit must contain controls");
            for entry in &fit_b.items {
                assert!(
                    bar_b.items.iter().any(|i| i.setting_id() == Some(entry.id.as_str())),
                    "{label}: fit entry {} must exist in bar items",
                    entry.id,
                );
            }
            assert!(
                slider_ids(&host).contains(&"material_hardness"),
                "{label}: inherited Pencil session must paint material_hardness inside settings bar, got {:?}",
                slider_ids(&host),
            );
            let (_, bar_rect) = a11y_bounds(&mut host, "settings-bar").expect("settings-bar bounds");
            let slider_rect = host.latest_layout().hits.iter().find_map(|(r, h)| match host.latest_layout().parts.panel(*h) {
                Some((_, PanelPart::Slider { id: SliderId::ToolSetting("material_hardness"), .. })) => Some(*r),
                _ => None,
            }).expect("material_hardness hit rect");
            assert!(!bar_rect.intersect(slider_rect).is_empty(), "{label}: slider must lie inside bar glass rect");
        }

        let vp = [1400.0f32, 900.0];
        let phys = [1400, 900];
        let mut cmd_a = UiSession::blank_localized(TestRenderer, phys, Platform::Web, loc.clone()).unwrap();
        cmd_a.set_viewport(vp, phys).unwrap();
        cmd_a.adopt_workspace(sketch()).unwrap();
        let _ = cmd_a.finish_workspace_startup();
        cmd_a.dispatch(UiAction::Invoke { command: CommandId::Crop }).unwrap();
        let cmd_gen_a = cmd_a.state().canvas_bar.as_ref().expect("cmd_a bar").context.generation;
        let mut cmd_b = UiSession::blank_localized(TestRenderer, phys, Platform::Web, loc.clone()).unwrap();
        cmd_b.dispatch(UiAction::Invoke { command: CommandId::Crop }).unwrap();
        cmd_b.inherit_window_state(&cmd_a).unwrap();
        let cmd_gen_b = cmd_b.state().canvas_bar.as_ref().expect("cmd_b bar").context.generation;
        assert!(cmd_gen_b > cmd_gen_a, "inherited session must bump command bar generation ({cmd_gen_b} > {cmd_gen_a})");
    }

    #[test]
    fn settings_bar_slider_numbers_show_the_slider_arrow() {
        use ctk_scene::CursorIcon;
        let vp = [1400.0, 900.0];
        let (mut s, mut host, mut snap, _) = sketch_host(vp);
        s.set_viewport(vp, [1400, 900]).unwrap();
        let mut t = 100_000_000u64;
        sync_sketch_at(&mut s, &mut host, &mut snap, &mut t, vp, vec![]);
        let readouts: Vec<(Rect, bool)> = host.latest_layout().hits.iter().filter_map(|(rect, hit)| {
            host.latest_layout().parts.with_panel(*hit, |p, part| match part {
                PanelPart::NumericReadout { bar_track, .. } if p == Panel::ToolSettings => Some((*rect, bar_track.is_some())),
                _ => None,
            }).flatten()
        }).collect();
        assert!(readouts.iter().any(|(_, bar)| *bar), "the settings bar shows a slider number");
        for (rect, bar) in readouts {
            let center = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
            let expected = if bar { CursorIcon::Default } else { CursorIcon::NsResize };
            for source in [ctk::PointerSource::Mouse { button: MouseButton::Primary }, ctk::PointerSource::Pen { tool_id: 7 }] {
                t += 1_000_000;
                let _ = host.pointer_hover_with(Some(center), Some(source), Default::default(), t);
                assert_eq!(host.desired_cursor(), expected, "{source:?} over a {} number at {rect:?}", if bar { "settings bar" } else { "Tool panel" });
            }
        }
    }

    #[test]
    fn settings_bar_drags_from_more_button_keeping_default_hover_cursor_and_tap_menu() {
        use ctk_scene::CursorIcon;
        use layer_ui::SettingsBarPosition as P;
        let vp = [1400.0, 900.0];
        let (mut s, mut host, mut snap, _) = sketch_host(vp);
        s.set_viewport(vp, [1400, 900]).unwrap();
        let spring = ctk::settle::CAROUSEL_SPRING.curve();
        let (step, dt_ns) = ([-50.0f32, -40.0f32], 8_000_000u64);
        let velocity = step.map(|d| d * 1e9 / dt_ns as f32);
        let mut t = 100_000_000u64;
        let mouse_src = Some(ctk::PointerSource::Mouse { button: MouseButton::Primary });

        for (context, start) in [
            ("tool", UiAction::Invoke { command: CommandId::Fill }),
            ("filter try", UiAction::Effect { action: EffectAction::TryFilter { effect: "hue_saturation".into() } }),
        ] {
            sync_sketch_at(&mut s, &mut host, &mut snap, &mut t, vp, vec![start]);
            t += 50_000_000;
            let rest = move_settings_bar(&mut s, &mut host, &mut snap, &mut t, vp, P::BottomCenter);
            let (_, more_r) = a11y_bounds(&mut host, "settings-bar-more").expect("more button");
            let more_center = [more_r.x + more_r.width * 0.5, more_r.y + more_r.height * 0.5];
            let gap = settings_bar_gap(&snap, rest);

            let _ = host.pointer_hover_with(Some(more_center), mouse_src, Default::default(), t);
            assert_eq!(host.desired_cursor(), CursorIcon::Default, "{context}: hovering ... keeps the normal arrow");
            let _ = host.pointer_hover_with(Some(gap), mouse_src, Default::default(), t + 1_000_000);
            assert_eq!(host.desired_cursor(), CursorIcon::Grab, "{context}: hovering the gap keeps Grab");

            for device in ["mouse", "pen", "touch"] {
                let contact = |phase, pos: [f32; 2], t_ns: u64| match device {
                    "mouse" => PointerEvent::mouse(MouseButton::Primary, phase, pos, vp, t_ns),
                    "pen" => PointerEvent::pen(1, phase, pos, vp, t_ns),
                    _ => PointerEvent::touch(9, phase, pos, vp, t_ns),
                };

                t += 50_000_000;
                let rest = move_settings_bar(&mut s, &mut host, &mut snap, &mut t, vp, P::BottomCenter);
                let (_, more_r) = a11y_bounds(&mut host, "settings-bar-more").expect("more button");
                let grab = [more_r.x + more_r.width * 0.5, more_r.y + more_r.height * 0.5];
                let _ = host.dispatch_pointer(contact(PointerPhase::Down, grab, t));
                let tap_up = host.dispatch_pointer(contact(PointerPhase::Up, grab, t + dt_ns));
                t += 2 * dt_ns;
                sync_sketch_at(&mut s, &mut host, &mut snap, &mut t, vp, tap_up.into_ui_actions().collect());
                assert!(a11y_bounds(&mut host, "settings-bar-reset").is_some(), "{context} {device}: tap on ... opens menu");
                assert_eq!(s.state().workspace.layout.settings_bar_position, P::BottomCenter, "{context} {device}: tap does not move bar");

                let slot = settings_bar_slot(&s, &snap, vp, P::BottomLeft);
                t += 50_000_000;
                if device == "mouse" {
                    let _ = host.pointer_hover_with(Some(grab), mouse_src, Default::default(), t);
                    assert_eq!(host.desired_cursor(), CursorIcon::Default, "{context}: hovering ... with menu open keeps normal arrow");
                }
                let mut actions: Vec<UiAction> = host.dispatch_pointer(contact(PointerPhase::Down, grab, t)).into_ui_actions().collect();
                if device == "mouse" {
                    assert_eq!(host.desired_cursor(), CursorIcon::Default, "{context}: pressing ... before slop keeps normal arrow");
                }
                for i in 1..=5u64 {
                    let shift = step.map(|d| d * i as f32);
                    actions.extend(host.dispatch_pointer(contact(PointerPhase::Move, [grab[0] + shift[0], grab[1] + shift[1]], t + i * dt_ns)).into_ui_actions());
                    let shown = shown_settings_bar(&mut host, &snap, vp, t + i * dt_ns, [0.0, 0.0]);
                    assert_eq!(shown, rest.translate(shift[0], shift[1]), "{context} {device}: ... drag follows move {i}");
                    if i == 1 {
                        assert!(a11y_bounds(&mut host, "settings-bar-reset").is_none(), "{context} {device}: drag from ... dismisses open menu");
                        match device {
                            "mouse" | "pen" => assert_eq!(host.desired_cursor(), CursorIcon::Grabbing, "{context} {device}: drag from ... shows Grabbing"),
                            _ => assert_eq!(host.desired_cursor(), CursorIcon::Default, "{context}: touch drag from ... does not change hover cursor"),
                        }
                    }
                }
                let t_up = t + 6 * dt_ns;
                let from = [rest.x + step[0] * 6.0, rest.y + step[1] * 6.0];
                actions.extend(host.dispatch_pointer(contact(PointerPhase::Up, [grab[0] + step[0] * 6.0, grab[1] + step[1] * 6.0], t_up)).into_ui_actions());
                assert_eq!(actions, set_slot(P::BottomLeft), "{context} {device}: releasing ... drag saves nearest slot");
                let early = shown_settings_bar(&mut host, &snap, vp, t_up + 16_000_000, grab);
                t = t_up + 24_000_000;
                sync_sketch_at(&mut s, &mut host, &mut snap, &mut t, vp, actions);
                let after_ack = shown_settings_bar(&mut host, &snap, vp, t_up + 32_000_000, grab);
                t = t_up + 700_000_000;
                assert_eq!(shown_settings_bar(&mut host, &snap, vp, t, [0.0, 0.0]), slot, "{context} {device}: settles in nearest slot");
                assert!(a11y_bounds(&mut host, "settings-bar-reset").is_none(), "{context} {device}: release after ... drag does not open menu");
                assert_eq!(s.state().workspace.layout.settings_bar_position, P::BottomLeft);
                let area = layer_ui_kit::bounds_to_rect(layer_ui::settings_bar_slot_area(&s.layout(vp)));
                let inside = [(area.x, area.max_x() - slot.width), (area.y, area.max_y() - slot.height)];
                for (at, ms) in [(early, 16.0f32), (after_ack, 32.0)] {
                    for (axis, (at, slot)) in [(at.x, slot.x), (at.y, slot.y)].into_iter().enumerate() {
                        let sprung = (slot + spring.spring_state(from[axis] - slot, velocity[axis], ms * 1e-3).unwrap().0)
                            .clamp(inside[axis].0, inside[axis].1);
                        let still = slot + spring.spring_state(from[axis] - slot, 0.0, ms * 1e-3).unwrap().0;
                        assert!((at - sprung).abs() < 0.5, "{context} {device}: axis {axis} at {ms} ms follows carousel spring: {at} vs {sprung}");
                        assert!((sprung - still).abs() > 5.0, "{context} {device}: release velocity affects path on axis {axis}");
                    }
                }
                if device == "mouse" {
                    let (_, new_more) = a11y_bounds(&mut host, "settings-bar-more").expect("more after drag");
                    let _ = host.pointer_hover_with(Some([new_more.x + new_more.width * 0.5, new_more.y + new_more.height * 0.5]), mouse_src, Default::default(), t + 1_000_000);
                    assert_eq!(host.desired_cursor(), CursorIcon::Default, "{context}: hover cursor returns to normal arrow after ... drag");
                }
            }

            t += 50_000_000;
            let rest = move_settings_bar(&mut s, &mut host, &mut snap, &mut t, vp, P::BottomCenter);
            let (_, more_r) = a11y_bounds(&mut host, "settings-bar-more").expect("more button");
            let grab = [more_r.x + more_r.width * 0.5, more_r.y + more_r.height * 0.5];
            let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, grab, vp, t));
            let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [grab[0] - 80.0, grab[1]], vp, t + dt_ns));
            let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, grab, vp, t + 2 * dt_ns));
            let same_up = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, grab, vp, t + 3 * dt_ns));
            assert!(same_up.into_ui_actions().next().is_none(), "{context}: dragging ... out and back to same slot saves nothing");
            t += 700_000_000;
            let _ = host.build_scene(vp, 1.0, Some(true), t);
            assert!(a11y_bounds(&mut host, "settings-bar-reset").is_none(), "{context}: releasing back on ... after drag does not open menu");

            let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, grab, vp, t));
            let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [grab[0] - 300.0, grab[1] - 240.0], vp, t + dt_ns));
            let esc = host.key_press(&key_press(ctk::text_edit::KEYSYM_ESCAPE, ""), ctk::KeyPhase::Down(None), t + 2 * dt_ns);
            assert!(esc.consumed && esc.into_ui_actions().next().is_none(), "{context}: Escape cancels ... drag");
            assert_ne!(host.desired_cursor(), CursorIcon::Grabbing, "{context}: Escape clears Grabbing cursor");
            t += 700_000_000;
            assert_eq!(shown_settings_bar(&mut host, &snap, vp, t, [0.0, 0.0]), rest, "{context}: Escape returns bar to start");
            assert!(a11y_bounds(&mut host, "settings-bar-reset").is_none(), "{context}: Escape does not open menu");

            let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, grab, vp, t));
            let mut last = grab;
            for i in 1..=6u64 {
                last = [grab[0] + step[0] * i as f32, grab[1] + step[1] * i as f32];
                let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, last, vp, t + i * dt_ns));
            }
            let leave_out = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Cancel, last, vp, t + 7 * dt_ns).with_window_leave(true));
            let leave_actions: Vec<_> = leave_out.into_ui_actions().collect();
            assert_eq!(leave_actions, set_slot(P::BottomLeft), "{context}: window leave during ... drag saves nearest slot");
            t += 20_000_000;
            sync_sketch_at(&mut s, &mut host, &mut snap, &mut t, vp, leave_actions);
            assert!(a11y_bounds(&mut host, "settings-bar-reset").is_none(), "{context}: window leave during ... drag does not open menu");
        }

        sync_sketch_at(&mut s, &mut host, &mut snap, &mut t, vp, vec![UiAction::Effect { action: EffectAction::TryFilter { effect: "invert".into() } }]);
        t += 50_000_000;
        move_settings_bar(&mut s, &mut host, &mut snap, &mut t, vp, P::BottomCenter);
        let (more_id, more_r) = a11y_bounds(&mut host, "settings-bar-more").expect("a filter without settings keeps ...");
        assert!(host.build_accessibility_tree().nodes.iter().any(|(id, n)| *id == more_id && n.is_disabled()), "... with nothing behind it is dimmed");
        assert!(click_center(&mut host, more_r, t).into_ui_actions().next().is_none());
        t += 50_000_000;
        let _ = host.build_scene(vp, 1.0, Some(true), t);
        assert!(a11y_bounds(&mut host, "settings-bar-reset").is_none(), "... with nothing behind it opens no menu");
        let grab = [more_r.x + more_r.width * 0.5, more_r.y + more_r.height * 0.5];
        let path: Vec<_> = (1..=6).map(|i| step.map(|d| d * i as f32)).collect();
        assert_eq!(drop_settings_bar(&mut host, vp, grab, &path, &mut t), set_slot(P::BottomLeft), "a bar without settings still moves by ...");

        let phone_vp = [390.0, 844.0];
        let (mut ps, mut phost, mut psnap, mut prev) = sketch_host(phone_vp);
        ps.set_viewport(phone_vp, [390, 844]).unwrap();
        sync_sketch(&mut ps, &mut phost, &mut psnap, &mut prev, phone_vp, [
            UiAction::Invoke { command: CommandId::ShowToolSettingsBar },
            UiAction::Invoke { command: CommandId::Fill },
        ]);
        let (_, pmore) = a11y_bounds(&mut phost, "settings-bar-more").expect("phone more button");
        let pgrab = [pmore.x + pmore.width * 0.5, pmore.y + pmore.height * 0.5];
        let _ = phost.dispatch_pointer(PointerEvent::touch(1, PointerPhase::Down, pgrab, phone_vp, 100_000_000));
        let _ = phost.dispatch_pointer(PointerEvent::touch(1, PointerPhase::Move, [pgrab[0] - 120.0, 200.0], phone_vp, 120_000_000));
        let pup = phost.dispatch_pointer(PointerEvent::touch(1, PointerPhase::Up, [pgrab[0] - 120.0, 200.0], phone_vp, 140_000_000));
        sync_sketch(&mut ps, &mut phost, &mut psnap, &mut prev, phone_vp, pup.into_ui_actions());
        assert_eq!(ps.state().workspace.layout.settings_bar_position, P::BottomCenter, "phone never drags bar from ...");
        let popover_open = |h: &crate::WorkspaceHost| h.latest_layout().hits.iter().any(|(_, hit)| {
            matches!(h.latest_layout().parts.panel(*hit), Some((_, PanelPart::Local { key: BAR_EDITOR_SURFACE_KEY })))
        });
        assert!(!popover_open(&phost), "phone drag off ... does not open menu");
        let ptap = click_center(&mut phost, pmore, 200_000_000);
        sync_sketch(&mut ps, &mut phost, &mut psnap, &mut prev, phone_vp, ptap.into_ui_actions());
        assert_eq!(ps.state().active_phone_sheet(), Some(layer_ui::PhoneSheetKind::Bar { slot: CanvasBarSlot::Settings }), "phone tap on ... opens SettingsBar sheet");
        assert!(ps.state().customization.drawer.is_none(), "phone tap on ... does not open ToolSettings drawer");
        assert!(a11y_bounds(&mut phost, "settings-bar-reset").is_some(), "phone SettingsBar sheet mounts shared panel");
    }

    #[derive(Default)]
    struct LoadingRenderer {
        unready: bool,
        progress: Option<(u16, u16)>,
    }
    impl layer_render::CanvasRenderer for LoadingRenderer {
        type Error = std::io::Error;
        fn wet_status(&mut self) -> layer_render::WetStatus { Default::default() }
        fn end_wash(&mut self, _: layer_core::SourceTarget, _: layer_core::raster::RasterIdentity) {}
        fn set_display_rate(&mut self, _: u32) {}
        fn resize_surface(&mut self, _: u32, _: u32) -> Result<(), Self::Error> { Ok(()) }
        fn prepare_asset(&mut self, _: &layer_core::AssetId, _: layer_render::HostImage<'_>) -> Result<(), Self::Error> { Ok(()) }
        fn release_asset(&mut self, _: &layer_core::AssetId) {}
        fn submit(&mut self, _: layer_render::FramePacket<'_>) -> Result<(), Self::Error> { Ok(()) }
        fn paint_ready(&self, _: &layer_core::Document, _: &layer_core::BrushSnapshot, _: bool) -> bool { !self.unready }
        fn brush_loading_progress(&self, _: &layer_core::Document, _: &layer_core::BrushSnapshot, _: bool) -> Option<(u16, u16)> {
            self.unready.then_some(self.progress).flatten()
        }
    }

    const BAR_FRAME_NS: u64 = 10_000_000;

    struct BarRig {
        s: UiSession<LoadingRenderer>,
        host: WorkspaceHost,
        snap: Arc<UiSnapshot>,
        vp: [f32; 2],
        dark: bool,
        loading_text: String,
    }

    type BarText = (String, Rect, f32, [[f32; 2]; 2], bool);

    #[derive(Debug)]
    struct BarFrame {
        faces: Vec<(Rect, f32, f32, [f32; 2])>,
        texts: Vec<BarText>,
        loading: Option<f32>,
        surfaces_first: bool,
    }

    impl BarFrame {
        fn shown_texts(&self) -> impl Iterator<Item = (&str, Rect, f32)> {
            self.texts.iter().filter(|(_, _, opacity, _, _)| *opacity > 0.0).map(|(text, rect, opacity, _, _)| (text.as_str(), *rect, *opacity))
        }
    }

    fn clip_chain_matches(clips: &ctk_scene::ClipTree, mut clip: Option<ctk_scene::ClipId>, rect: Rect, radius: f32) -> bool {
        while let Some(id) = clip {
            let Some(node) = clips.get(id) else { break };
            if same_rect(node.rect, rect) && (node.radii.0[0] - radius).abs() < 0.25 {
                return true;
            }
            clip = node.parent;
        }
        false
    }

    impl BarRig {
        fn new(vp: [f32; 2], bar_on: bool, pos: layer_ui::SettingsBarPosition, dark: bool, reduced: bool) -> Self {
            Self::new_for(Platform::Gtk, vp, bar_on, pos, dark, reduced)
        }

        fn new_for(platform: Platform, vp: [f32; 2], bar_on: bool, pos: layer_ui::SettingsBarPosition, dark: bool, reduced: bool) -> Self {
            let loc = Localizer::shared(UiLanguage::English);
            let phys = vp.map(|v| v as u32);
            let mut s = UiSession::blank_localized(LoadingRenderer::default(), phys, platform, loc.clone()).unwrap();
            s.set_viewport(vp, phys).unwrap();
            let layout = layer_ui::WorkspacePreset::Painter.layout(platform);
            s.adopt_workspace(layer_ui::PreparedWorkspace::new(layer_ui::WorkspaceCapture::from_template(&layout).unwrap()).unwrap()).unwrap();
            let _ = s.finish_workspace_startup();
            s.set_host_attention(true);
            if s.state().settings_bar.is_some() != bar_on {
                s.dispatch(UiAction::Invoke { command: CommandId::ShowToolSettingsBar }).unwrap();
            }
            if pos != layer_ui::SettingsBarPosition::BottomCenter {
                s.dispatch(UiAction::Customize { action: layer_ui::CustomizationAction::SetSettingsBarPosition { position: pos } }).unwrap();
            }
            let mut host = WorkspaceHost::with_platform(platform);
            host.set_accessibility_active(true);
            host.set_reduced_motion(reduced);
            let all = UiChange { revision: s.state().revision, regions: regions::ALL, ..Default::default() };
            let snap = Arc::new(UiSnapshot::from_state(s.state(), all, 0).publish_session(&mut s, all, 0));
            Self { s, host, snap, vp, dark, loading_text: loc.text(layer_ui::MessageId::COMMON_LOADING_BRUSH).to_string() }
        }

        fn publish(&mut self, t: u64) -> crate::BuiltScene {
            let change = UiChange { revision: self.s.state().revision + 1, regions: regions::SETTINGS_BAR, ..Default::default() };
            self.snap = Arc::new(self.snap.publish_session(&mut self.s, change, t));
            self.host.update_snapshot(self.snap.clone(), t);
            let mut built = self.build(t);
            for step in 1..=3u64 {
                if built.actions.is_empty() { break; }
                for action in built.actions {
                    let c = self.s.dispatch(action).unwrap();
                    self.snap = Arc::new(self.snap.publish_session(&mut self.s, c, t + step));
                }
                self.host.update_snapshot(self.snap.clone(), t + step);
                built = self.build(t + step);
            }
            built
        }

        fn dispatch(&mut self, action: UiAction, t: u64) -> crate::BuiltScene {
            let change = self.s.dispatch(action).unwrap();
            self.snap = Arc::new(self.snap.publish_session(&mut self.s, change, t));
            self.publish(t)
        }

        fn select(&mut self, id: u32, unready: bool, t: u64) -> crate::BuiltScene {
            self.s.renderer_mut().unready = unready;
            self.dispatch(UiAction::SelectBrush { id }, t)
        }

        fn build(&mut self, t: u64) -> crate::BuiltScene { self.host.build_scene(self.vp, 1.0, Some(self.dark), t) }

        fn brushes(&self) -> Vec<u32> {
            let current = self.s.state().brush.preset;
            layer_ui::brush_catalog_localized(&Localizer::shared(UiLanguage::English)).map(|b| b.id).filter(|id| *id != current).collect()
        }

        fn loading_texts(&self, built: &crate::BuiltScene) -> usize {
            built.scene.display_list.commands.iter().filter(|cmd| matches!(cmd, ctk_scene::DrawCmd::TextRun(run) if run.text.as_ref() == self.loading_text)).count()
        }

        fn frame(&mut self, t: u64, band: Rect) -> BarFrame {
            let _ = self.host.tick_timers(t);
            let built = self.build(t);
            let scene = &built.scene;
            let opacity = |cmd: &ctk_scene::DrawCmd| scene.effects.effective_opacity(cmd.effect());
            let motion = |cmd: &ctk_scene::DrawCmd| [scene.transforms.world_offset(cmd.transform()), scene.transforms.world_scale(cmd.transform())];
            let mut frame = BarFrame { faces: Vec::new(), texts: Vec::new(), loading: None, surfaces_first: true };
            for cmd in &scene.display_list.commands {
                match cmd {
                    ctk_scene::DrawCmd::GlassPanel { rect, radii, .. } if band.intersect(*rect) == *rect => {
                        frame.surfaces_first &= frame.texts.is_empty();
                        frame.faces.push((cmd.world_bounds(&scene.transforms), radii.0[0], opacity(cmd), motion(cmd)[1]));
                    }
                    ctk_scene::DrawCmd::TextRun(run) if band.contains(center(cmd.world_bounds(&scene.transforms))) => {
                        let op = opacity(cmd);
                        if run.text.as_ref() == self.loading_text && op > 0.0 { frame.loading = Some(op); }
                        let clipped = frame.faces.first().is_some_and(|&(r, rad, _, _)| clip_chain_matches(&scene.clips, cmd.clip(), r, rad));
                        frame.texts.push((run.text.to_string(), cmd.world_bounds(&scene.transforms), op, motion(cmd), clipped));
                    }
                    _ => {}
                }
            }
            frame
        }

        fn settled_bar(&mut self, t: u64) -> Rect {
            let _ = self.host.tick_timers(t);
            let _ = self.build(t);
            a11y_bounds(&mut self.host, "settings-bar").expect("settled settings bar").1
        }
    }

    fn bar_band(bar: Rect, vp: [f32; 2]) -> Rect {
        Rect::new(0.0, bar.y - 1.0, vp[0], bar.height + 2.0)
    }

    #[test]
    fn brush_loading_bar_waits_400ms_stays_500ms_with_bar_on_off_and_phone_and_restores_normal_bar_on_ready() {
        let progress_fills = |built: &crate::BuiltScene, bar: Rect| -> Vec<Rect> {
            built.scene.display_list.commands.iter().filter_map(|cmd| match cmd {
                ctk_scene::DrawCmd::QuadSdf { rect, .. }
                    if rect.height <= 3.0 && rect.height >= 1.5 && rect.x >= bar.x && rect.max_x() <= bar.max_x() && rect.y >= bar.y && rect.max_y() <= bar.max_y() => Some(*rect),
                _ => None,
            }).collect()
        };

        for (label, vp, bar_on, pos, dark) in [
            ("desktop bar on dark", [1400.0f32, 900.0], true, layer_ui::SettingsBarPosition::BottomCenter, true),
            ("desktop bar off light", [1400.0, 900.0], false, layer_ui::SettingsBarPosition::TopLeft, false),
            ("phone bar on light", [390.0, 844.0], true, layer_ui::SettingsBarPosition::BottomCenter, false),
            ("phone bar off dark", [390.0, 844.0], false, layer_ui::SettingsBarPosition::BottomCenter, true),
        ] {
            let mut rig = BarRig::new(vp, bar_on, pos, dark, false);
            let base = rig.publish(10_000_000);
            assert_eq!(rig.loading_texts(&base), 0, "{label}: ready brush shows no loading bar");
            assert_eq!(a11y_bounds(&mut rig.host, "settings-bar").is_some(), bar_on, "{label}: initial bar visibility");

            let (show, min_shown, settled) = (layer_ui::BRUSH_LOADING_SHOW_DELAY_NS, layer_ui::LOADING_MIN_SHOWN_NS, 300_000_000);
            let t0 = 100_000_000u64;
            rig.s.renderer_mut().unready = true;
            let quick = rig.publish(t0);
            assert_eq!(rig.loading_texts(&quick), 0, "{label}: no flash immediately at t0");
            assert_eq!(rig.host.next_timer_ns(), Some(t0 + show), "{label}: schedules the 400ms delay timer");

            let early_tick = rig.host.tick_timers(t0 + show - 20_000_000);
            assert!(!early_tick.needs_rebuild, "{label}: timer does not fire before 400ms");
            rig.s.renderer_mut().unready = false;
            let cleared = rig.publish(t0 + show - 10_000_000);
            assert_eq!(rig.loading_texts(&cleared), 0, "{label}: a load under 400ms never shows the loading bar");
            let late_tick = rig.host.tick_timers(t0 + show + 10_000_000);
            assert!(!late_tick.needs_rebuild, "{label}: cancelled timer does not fire after brush is ready");

            let t1 = 1_000_000_000u64;
            rig.s.renderer_mut().unready = true;
            rig.s.renderer_mut().progress = None;
            let _ = rig.publish(t1);
            let fired = rig.host.tick_timers(t1 + show);
            assert!(fired.needs_rebuild && fired.a11y_changed, "{label}: 400ms timer reveals loading bar");
            let shown_at = t1 + show;
            let revealed = rig.build(shown_at);
            assert_eq!(rig.loading_texts(&revealed), 1, "{label}: Loading brush... is built from the reveal");
            let text_only = rig.build(shown_at + settled);
            assert_eq!(rig.loading_texts(&text_only), 1, "{label}: Loading brush... renders after delay");
            let (_, bar_rect) = a11y_bounds(&mut rig.host, "brush-loading-bar").unwrap_or_else(|| panic!("{label}: brush-loading-bar a11y node"));
            let has_glass = text_only.scene.display_list.commands.iter().any(|cmd| matches!(
                cmd,
                ctk_scene::DrawCmd::GlassPanel { rect, .. } if (rect.x - bar_rect.x).abs() < 1.0 && (rect.y - bar_rect.y).abs() < 1.0
            ));
            assert!(has_glass, "{label}: loading bar uses the same glass surface");
            assert!(progress_fills(&text_only, bar_rect).is_empty(), "{label}: text-only mode draws no progress line");
            assert!(a11y_bounds(&mut rig.host, "settings-bar").is_none(), "{label}: normal bar replaced while loading");

            rig.s.renderer_mut().progress = Some((1, 4));
            let p1 = rig.publish(shown_at + settled + 20_000_000);
            let (_, bar_p1) = a11y_bounds(&mut rig.host, "brush-loading-bar").expect("progress bar rect 1");
            let fills_p1 = progress_fills(&p1, bar_p1);
            assert_eq!(fills_p1.len(), 2, "{label}: progress mode draws track + fill");

            rig.s.renderer_mut().progress = Some((3, 4));
            let p2 = rig.publish(shown_at + settled + 40_000_000);
            let (_, bar_p2) = a11y_bounds(&mut rig.host, "brush-loading-bar").expect("progress bar rect 2");
            let fills_p2 = progress_fills(&p2, bar_p2);
            assert_eq!(fills_p2.len(), 2, "{label}: updated progress draws track + fill");
            assert!(fills_p2[1].width > fills_p1[1].width * 2.0, "{label}: progress fill grows from 25% to 75%");

            rig.s.renderer_mut().unready = false;
            rig.s.renderer_mut().progress = None;
            let ready = rig.publish(shown_at + settled + 60_000_000);
            let (_, held_bar) = a11y_bounds(&mut rig.host, "brush-loading-bar").expect("loading bar held after ready");
            let held_fills = progress_fills(&ready, held_bar);
            assert_eq!(held_fills.len(), 2, "{label}: the held bar keeps its progress line");
            assert!((held_fills[1].width - held_fills[0].width).abs() < 0.5, "{label}: the held bar shows the load as complete");
            assert_eq!(rig.host.next_timer_ns(), Some(shown_at + min_shown), "{label}: a ready brush keeps the loading bar 500ms from its reveal");
            let hidden = rig.host.tick_timers(shown_at + min_shown);
            assert!(hidden.needs_rebuild && hidden.a11y_changed, "{label}: the 500ms timer hides the loading bar");
            let _ = rig.build(shown_at + min_shown);
            let done = rig.build(shown_at + min_shown + settled);
            assert_eq!(rig.loading_texts(&done), 0, "{label}: ready brush clears loading bar");
            assert!(a11y_bounds(&mut rig.host, "brush-loading-bar").is_none(), "{label}: brush-loading-bar a11y clears");
            assert_eq!(a11y_bounds(&mut rig.host, "settings-bar").is_some(), bar_on, "{label}: normal bar returns iff enabled");
        }
    }

    #[test]
    fn a_loading_snap_shows_its_own_name_in_the_loading_bar() {
        for (vp, dark) in [([1400.0, 900.0], false), ([1400.0, 900.0], true), ([390.0, 844.0], true)] {
            let mut rig = BarRig::new(vp, true, layer_ui::SettingsBarPosition::BottomCenter, dark, true);
            let label = layer_ui::MessageId::COMMON_LOADING_SNAP;
            rig.loading_text = rig.snap.settings.localization.text(label).to_string();
            let mut snap = (*rig.snap).clone();
            snap.brush_loading = Some(layer_ui::BrushLoadingView { label, progress: Some(0.5) });
            let start = 1_000_000_000;
            rig.host.update_snapshot(Arc::new(snap), start);
            let waiting = rig.build(start);
            assert_eq!(rig.loading_texts(&waiting), 0);
            let due = rig.host.next_timer_ns().unwrap();
            assert!(rig.host.tick_timers(due).needs_rebuild);
            let shown = rig.build(due);
            assert_eq!(rig.loading_texts(&shown), 1);
        }
        for language in UiLanguage::ALL {
            let text = Localizer::shared(language).text(layer_ui::MessageId::COMMON_LOADING_SNAP);
            let [width, _] = layer_ui_kit::components::header::brush_loading_bar_size(&text, &layer_ui_kit::CapyTheme::dark_default(), true);
            assert!(width <= 344.0, "{language:?} is {width} px wide on a 360 px phone");
        }
    }

    #[test]
    fn canvas_notice_clears_brush_loading_bar_and_transitions_on_phone_and_tablet() {
        let notice = || layer_ui::Notice {
            id: 77,
            name: "Moved to Recently deleted".into(),
            text: "Moved “Untitled 3” to Recently deleted.".into(),
            actions: vec![layer_ui::NoticeAction {
                id: layer_ui::NoticeActionId::Undo,
                label: "Undo".into(),
                enabled: true,
                accent: true,
                reason: None,
            }],
        };
        let publish_with_notice = |rig: &mut BarRig, t: u64| {
            let change = UiChange { revision: rig.s.state().revision + 1, regions: regions::SETTINGS_BAR, ..Default::default() };
            let mut snap = rig.snap.publish_session(&mut rig.s, change, t);
            Arc::make_mut(&mut snap.host).notice = Some(notice());
            rig.snap = Arc::new(snap);
            rig.host.update_snapshot(rig.snap.clone(), t);
            let mut built = rig.build(t);
            for step in 1..=3u64 {
                if built.actions.is_empty() { break; }
                for action in built.actions {
                    let c = rig.s.dispatch(action).unwrap();
                    let mut snap = rig.snap.publish_session(&mut rig.s, c, t + step);
                    Arc::make_mut(&mut snap.host).notice = Some(notice());
                    rig.snap = Arc::new(snap);
                }
                rig.host.update_snapshot(rig.snap.clone(), t + step);
                built = rig.build(t + step);
            }
            built
        };
        let check_frame = |rig: &mut BarRig, label: &str, stage: &str, t: u64| {
            let _ = rig.host.tick_timers(t);
            let built = rig.build(t);
            let (_, notice_rect) = a11y_bounds(&mut rig.host, "canvas-notice")
                .unwrap_or_else(|| panic!("{label} {stage} t={t}: missing canvas-notice"));
            let bar_rect = a11y_bounds(&mut rig.host, "brush-loading-bar")
                .or_else(|| a11y_bounds(&mut rig.host, "settings-bar"))
                .map(|(_, r)| r);
            if let Some(bar_rect) = bar_rect {
                assert!(
                    notice_rect.intersect(bar_rect).is_empty(),
                    "{label} {stage} t={t}: notice {notice_rect:?} overlaps bar {bar_rect:?}"
                );
            }
            let scene = &built.scene;
            for cmd in &scene.display_list.commands {
                match cmd {
                    ctk_scene::DrawCmd::GlassPanel { .. } => {
                        let panel = cmd.world_bounds(&scene.transforms);
                        if !same_rect(panel, notice_rect) && panel.y >= rig.vp[1] * 0.5 {
                            assert!(
                                notice_rect.intersect(panel).is_empty(),
                                "{label} {stage} t={t}: notice {notice_rect:?} overlaps glass panel {panel:?}"
                            );
                        }
                    }
                    ctk_scene::DrawCmd::TextRun(run)
                        if run.text.as_ref() == rig.loading_text
                            && scene.effects.effective_opacity(cmd.effect()) > 0.0 =>
                    {
                        let text_rect = cmd.world_bounds(&scene.transforms);
                        assert!(
                            notice_rect.intersect(text_rect).is_empty(),
                            "{label} {stage} t={t}: notice {notice_rect:?} overlaps loading text {text_rect:?}"
                        );
                    }
                    _ => {}
                }
            }
        };

        let (show, min_shown) = (layer_ui::BRUSH_LOADING_SHOW_DELAY_NS, layer_ui::LOADING_MIN_SHOWN_NS);
        for (label, vp, bar_on, dark) in [
            ("phone upright bar on", [390.0f32, 844.0], true, false),
            ("phone upright bar off", [390.0, 844.0], false, true),
            ("phone sideways bar on", [844.0, 390.0], true, true),
            ("phone sideways bar off", [844.0, 390.0], false, false),
            ("tablet upright bar on", [800.0, 1280.0], true, false),
            ("tablet upright bar off", [800.0, 1280.0], false, true),
            ("tablet sideways bar on", [1280.0, 800.0], true, true),
            ("tablet sideways bar off", [1280.0, 800.0], false, false),
        ] {
            let mut rig = BarRig::new_for(Platform::Android, vp, bar_on, layer_ui::SettingsBarPosition::BottomCenter, dark, false);
            let _ = publish_with_notice(&mut rig, 10_000_000);
            check_frame(&mut rig, label, "baseline", 400_000_000);

            let t0 = 1_000_000_000u64;
            rig.s.renderer_mut().unready = true;
            let _ = publish_with_notice(&mut rig, t0);
            let shown_at = t0 + show;
            let mut t = shown_at;
            while t <= shown_at + 350_000_000 {
                check_frame(&mut rig, label, "enter-and-loading", t);
                t += 16_000_000;
            }
            assert!(
                a11y_bounds(&mut rig.host, "brush-loading-bar").is_some(),
                "{label}: brush-loading-bar must be shown while loading"
            );

            let ready_at = shown_at + 360_000_000;
            rig.s.renderer_mut().unready = false;
            let _ = publish_with_notice(&mut rig, ready_at);
            let mut t = ready_at;
            while t <= shown_at + min_shown + 350_000_000 {
                check_frame(&mut rig, label, "hold-and-exit", t);
                t += 16_000_000;
            }
            assert!(a11y_bounds(&mut rig.host, "brush-loading-bar").is_none(), "{label}: loading bar must clear after ready");
            assert_eq!(a11y_bounds(&mut rig.host, "settings-bar").is_some(), bar_on, "{label}: settings bar returns iff enabled");
        }
    }

    #[test]
    fn brush_loading_bar_waits_for_launch_fade_and_open_flight_and_resets_on_switches() {
        let (show, min_shown) = (layer_ui::BRUSH_LOADING_SHOW_DELAY_NS, layer_ui::LOADING_MIN_SHOWN_NS);
        let launch_fade = layer_ui::LAUNCH_REVEAL_MS * 1_000_000;

        for reduced in [false, true] {
            let mut rig = BarRig::new([1400.0, 900.0], true, layer_ui::SettingsBarPosition::BottomCenter, true, false);
            rig.host.set_reduced_motion(reduced);
            rig.s.renderer_mut().unready = true;
            let _ = rig.publish(5_000_000);
            let mut snap = (*rig.snap).clone();
            Arc::make_mut(&mut snap.settings).reduced_motion = false;
            snap.launch = layer_ui::LaunchView { visible: true, finished: false, revealing: false, frame: None, progress: 0.5 };
            rig.host.update_snapshot(Arc::new(snap.clone()), 10_000_000);
            let _ = rig.build(10_000_000);
            assert_eq!(rig.host.next_timer_ns(), None, "reduced={reduced}: no timer under opaque cover");

            snap.launch = layer_ui::LaunchView { visible: false, finished: true, revealing: true, frame: None, progress: 1.0 };
            let reveal_t = 100_000_000;
            rig.host.update_snapshot(Arc::new(snap.clone()), reveal_t);
            if reduced {
                assert_eq!(rig.host.next_timer_ns(), Some(reveal_t + show));
            }
            let _ = rig.build(reveal_t);
            if reduced {
                assert_eq!(rig.host.next_timer_ns(), Some(reveal_t + show));
            } else {
                assert_eq!(rig.host.next_timer_ns(), None, "delay waits for launch fade");
                let _ = rig.build(reveal_t + launch_fade / 2);
                assert_eq!(rig.host.next_timer_ns(), None);
                let end = reveal_t + launch_fade;
                let _ = rig.build(end);
                assert_eq!(rig.host.next_timer_ns(), Some(end + show), "delay starts when launch fade ends");
                assert!(rig.host.tick_timers(end + show).needs_rebuild);
                let shown = rig.build(end + show);
                assert_eq!(rig.loading_texts(&shown), 1);
            }
        }

        let mut rig = BarRig::new([1400.0, 900.0], true, layer_ui::SettingsBarPosition::BottomCenter, true, false);
        let base = rig.snap.clone();
        let gallery_snap = |screen, flight| {
            let mut s = (*base).clone();
            s.launch = layer_ui::LaunchView::SETTLED;
            s.glass_prepared = true;
            s.brush_loading = Some(layer_ui::BrushLoadingView { label: layer_ui::MessageId::COMMON_LOADING_BRUSH, progress: Some(0.5) });
            s.gallery = Arc::new(layer_ui::gallery::GalleryView { screen, flight, ..(*s.gallery).clone() });
            Arc::new(s)
        };
        let t0 = 50_000_000;
        rig.host.update_snapshot(gallery_snap(layer_ui::gallery::ScreenMode::Gallery, None), t0);
        let _ = rig.build(t0);
        let open_flight = layer_ui::gallery::GalleryFlight {
            serial: 1,
            dispatch_seq: Some(1),
            direction: layer_ui::gallery::GalleryFlightDirection::Open,
            phase: layer_ui::gallery::GalleryFlightPhase::Adopted,
            target: layer_ui::gallery::GalleryFlightTarget::LiveCanvas,
            instance: None,
            whole: None,
            capture_pending: false,
            ready: false,
            interrupted: false,
            canvas_size: Some([800, 600]),
            paper_color: None,
        };
        rig.host.update_snapshot(gallery_snap(layer_ui::gallery::ScreenMode::Canvas, Some(open_flight.clone())), t0 + 10_000_000);
        let _ = rig.build(t0 + 10_000_000);
        assert_eq!(rig.host.next_timer_ns(), None, "delay waits while opening flight is active");

        let mut landed = open_flight;
        landed.ready = true;
        rig.host.update_snapshot(gallery_snap(layer_ui::gallery::ScreenMode::Canvas, Some(landed)), t0 + 50_000_000);
        let mut t = t0 + 50_000_000;
        for _ in 0..80 {
            t += 16_000_000;
            let _ = rig.build(t);
            if rig.host.next_timer_ns().is_some() { break; }
        }
        let landed_due = rig.host.next_timer_ns().expect("timer starts once opening flight lands");
        assert_eq!(landed_due, t + show);

        let switch_at = t + 200_000_000;
        let mut doc_switched = (*gallery_snap(layer_ui::gallery::ScreenMode::Canvas, None)).clone();
        Arc::make_mut(&mut doc_switched.document).document_file.epoch += 1;
        rig.host.update_snapshot(Arc::new(doc_switched.clone()), switch_at);
        assert_eq!(rig.host.next_timer_ns(), Some(switch_at + show), "document change resets 400ms timer");

        let ws_at = switch_at + 150_000_000;
        let mut ws_switched = doc_switched.clone();
        Arc::make_mut(&mut ws_switched.layout).workspace_id = Some("other-ws".into());
        rig.host.update_snapshot(Arc::new(ws_switched.clone()), ws_at);
        assert_eq!(rig.host.next_timer_ns(), Some(ws_at + show), "workspace change resets 400ms timer");

        let brush_at = ws_at + 150_000_000;
        let mut brush_switched = ws_switched.clone();
        Arc::make_mut(&mut brush_switched.brush).brush.preset += 1;
        rig.host.update_snapshot(Arc::new(brush_switched.clone()), brush_at);
        assert_eq!(rig.host.next_timer_ns(), Some(brush_at + show), "brush change resets 400ms timer");

        let shown_at = brush_at + show;
        assert!(rig.host.tick_timers(shown_at).needs_rebuild);
        let built = rig.build(shown_at);
        assert_eq!(rig.loading_texts(&built), 1);
        assert_eq!(rig.host.next_timer_ns(), Some(shown_at + min_shown));

        let warm_at = shown_at + 100_000_000;
        let mut warm_same_slot = brush_switched.clone();
        Arc::make_mut(&mut warm_same_slot.document).document_file.epoch += 1;
        warm_same_slot.brush_loading = None;
        rig.host.update_snapshot(Arc::new(warm_same_slot), warm_at);
        let _ = rig.build(warm_at);
        assert!(a11y_bounds(&mut rig.host, "brush-loading-bar").is_none(), "warm switch clears old 500ms hold immediately");
        assert_eq!(rig.host.next_timer_ns(), None);
        let settled_warm = rig.build(warm_at + 300_000_000);
        assert_eq!(rig.loading_texts(&settled_warm), 0, "warm switch shows no loading bar");

        let cold2_at = warm_at + 350_000_000;
        rig.host.update_snapshot(Arc::new(brush_switched.clone()), cold2_at);
        assert!(rig.host.tick_timers(cold2_at + show).needs_rebuild);
        let built = rig.build(cold2_at + show);
        assert_eq!(rig.loading_texts(&built), 1);
        let leave_at = cold2_at + show + 100_000_000;
        rig.host.update_snapshot(gallery_snap(layer_ui::gallery::ScreenMode::Gallery, None), leave_at);
        let built = rig.build(leave_at);
        assert_eq!(rig.loading_texts(&built), 0, "leaving Canvas clears loading bar immediately");
        assert_eq!(rig.host.next_timer_ns(), None);
    }

    #[test]
    fn brush_loading_bar_shows_after_card_open_lands_while_drawing_is_not_yet_ready() {
        let show = layer_ui::BRUSH_LOADING_SHOW_DELAY_NS;
        let min_shown = layer_ui::LOADING_MIN_SHOWN_NS;
        let key = layer_ui::gallery::DrawingKey::new(7).unwrap();
        let make_flight = |serial: u64, ready: bool| layer_ui::gallery::GalleryFlight {
            serial,
            dispatch_seq: Some(serial),
            direction: layer_ui::gallery::GalleryFlightDirection::Open,
            phase: layer_ui::gallery::GalleryFlightPhase::Adopted,
            target: layer_ui::gallery::GalleryFlightTarget::Card(key),
            instance: Some(serial),
            whole: None,
            capture_pending: false,
            ready,
            interrupted: false,
            canvas_size: Some([800, 600]),
            paper_color: None,
        };
        for (label, platform, vp) in [
            ("desktop", Platform::Gtk, [1400.0, 900.0]),
            ("phone", Platform::Android, [412.0, 915.0]),
        ] {
            let mut rig = BarRig::new_for(platform, vp, true, layer_ui::SettingsBarPosition::BottomCenter, true, false);
            let base = rig.snap.clone();
            let snap_with = |screen, flight, loading, zoom: f32| {
                let mut s = (*base).clone();
                s.launch = layer_ui::LaunchView::SETTLED;
                s.glass_prepared = true;
                s.brush_loading = loading;
                Arc::make_mut(&mut s.camera).zoom = zoom;
                s.gallery = Arc::new(layer_ui::gallery::GalleryView { screen, flight, ..(*s.gallery).clone() });
                Arc::new(s)
            };
            let t0 = 50_000_000u64;
            rig.host.update_snapshot(snap_with(layer_ui::gallery::ScreenMode::Gallery, None, None, 1.0), t0);
            let _ = rig.build(t0);

            let t_open = t0 + 16_000_000;
            rig.host.update_snapshot(
                snap_with(
                    layer_ui::gallery::ScreenMode::Canvas,
                    Some(make_flight(1, false)),
                    Some(layer_ui::BrushLoadingView { label: layer_ui::MessageId::COMMON_LOADING_BRUSH, progress: Some(0.25) }),
                    1.0,
                ),
                t_open,
            );
            let flying = rig.build(t_open);
            assert_eq!(rig.loading_texts(&flying), 0, "{label}: no loading bar while card flies");
            assert_eq!(rig.host.next_timer_ns(), None, "{label}: delay waits while card flies");

            let mut t = t_open;
            let mut landed_due = None;
            for _ in 0..80 {
                t += 16_000_000;
                let _ = rig.build(t);
                if let Some(due) = rig.host.next_timer_ns() {
                    landed_due = Some(due);
                    break;
                }
            }
            let landed_due = landed_due.unwrap_or_else(|| panic!("{label}: delay must start once card lands even while flight.ready is false"));
            assert_eq!(landed_due, t + show, "{label}: delay starts on the landing frame");
            assert!(rig.host.screen_switch().is_animating(), "{label}: open switch is still waiting for drawing ready");

            let retarget_t = t + 100_000_000;
            rig.host.update_snapshot(
                snap_with(
                    layer_ui::gallery::ScreenMode::Canvas,
                    Some(make_flight(1, false)),
                    Some(layer_ui::BrushLoadingView { label: layer_ui::MessageId::COMMON_LOADING_BRUSH, progress: Some(0.5) }),
                    1.05,
                ),
                retarget_t,
            );
            let _ = rig.build(retarget_t);
            assert_eq!(rig.host.next_timer_ns(), Some(landed_due), "{label}: canvas retarget must not reset pending loading timer");

            assert!(rig.host.tick_timers(landed_due).needs_rebuild, "{label}: timer shows loading bar at +400ms");
            let shown = rig.build(landed_due);
            assert_eq!(rig.loading_texts(&shown), 1, "{label}: loading bar renders while drawing is not ready");
            assert!(a11y_bounds(&mut rig.host, "brush-loading-bar").is_some(), "{label}: loading bar a11y visible while drawing is not ready");

            let retarget_shown = landed_due + 100_000_000;
            rig.host.update_snapshot(
                snap_with(
                    layer_ui::gallery::ScreenMode::Canvas,
                    Some(make_flight(1, false)),
                    Some(layer_ui::BrushLoadingView { label: layer_ui::MessageId::COMMON_LOADING_BRUSH, progress: None }),
                    1.1,
                ),
                retarget_shown,
            );
            let still_shown = rig.build(retarget_shown);
            assert_eq!(rig.loading_texts(&still_shown), 1, "{label}: loading bar stays visible across retarget and indeterminate stage");

            let ready_t = landed_due + min_shown + 50_000_000;
            let _ = rig.host.tick_timers(landed_due + min_shown);
            rig.host.update_snapshot(
                snap_with(layer_ui::gallery::ScreenMode::Canvas, Some(make_flight(1, true)), None, 1.1),
                ready_t,
            );
            let _ = rig.build(ready_t);
            assert!(a11y_bounds(&mut rig.host, "brush-loading-bar").is_none(), "{label}: loading bar a11y clears once ready");
            let cleared = rig.build(ready_t + 300_000_000);
            assert_eq!(rig.loading_texts(&cleared), 0, "{label}: loading bar clears once ready after morph");

            let t_back = ready_t + 400_000_000;
            rig.host.update_snapshot(snap_with(layer_ui::gallery::ScreenMode::Gallery, None, None, 1.0), t_back);
            let _ = rig.build(t_back);
            let t_fast = t_back + 16_000_000;
            rig.host.update_snapshot(
                snap_with(
                    layer_ui::gallery::ScreenMode::Canvas,
                    Some(make_flight(2, false)),
                    Some(layer_ui::BrushLoadingView { label: layer_ui::MessageId::COMMON_LOADING_BRUSH, progress: None }),
                    1.0,
                ),
                t_fast,
            );
            let mut tf = t_fast;
            for _ in 0..80 {
                tf += 16_000_000;
                let _ = rig.build(tf);
                if rig.host.next_timer_ns().is_some() { break; }
            }
            let fast_ready = tf + show / 2;
            rig.host.update_snapshot(
                snap_with(layer_ui::gallery::ScreenMode::Canvas, Some(make_flight(2, true)), None, 1.0),
                fast_ready,
            );
            let no_flash = rig.build(fast_ready);
            assert_eq!(rig.loading_texts(&no_flash), 0, "{label}: fast open never flashes loading bar");
            assert_eq!(rig.host.next_timer_ns(), None, "{label}: fast open cancels pending timer");
        }
    }

    fn same_rect(a: Rect, b: Rect) -> bool {
        [a.x - b.x, a.y - b.y, a.width - b.width, a.height - b.height].iter().all(|d| d.abs() < 0.5)
    }

    fn center(r: Rect) -> [f32; 2] { [r.x + r.width * 0.5, r.y + r.height * 0.5] }

    fn near(a: f32, b: f32) -> bool { (a - b).abs() < 1e-3 }

    fn morph_open_ns() -> u64 {
        layer_ui_kit::CAPY_METRICS.motion.popup().open.as_nanos() as u64
    }

    fn incoming_opacity(elapsed: u64) -> f32 {
        let menu = layer_ui_kit::CAPY_METRICS.motion.popup();
        let open = menu.open.as_nanos() as u64;
        if elapsed >= open { 1.0 } else { menu.curve.sample(elapsed as f32 / open as f32) }
    }

    fn expected_morph_rect(from: Rect, to: Rect, elapsed_ns: u64) -> Rect {
        let spring = layer_ui_kit::CAPY_METRICS.motion.menu_switch.curve();
        let eps = ctk::AnimProp::Translation.settle_tolerance().0;
        let sample = |a: f32, b: f32| {
            let d0 = a - b;
            if d0.abs() <= eps {
                return b;
            }
            let settle_ns = (spring.spring_settle_from(d0, 0.0, eps).unwrap_or(0.0).max(0.0) as f64 * 1e9).ceil() as u64;
            if elapsed_ns >= settle_ns {
                return b;
            }
            let (d, _) = spring.spring_state(d0, 0.0, elapsed_ns as f32 * 1e-9).unwrap();
            (b + d).clamp(a.min(b), a.max(b))
        };
        let l = sample(from.x, to.x);
        let t = sample(from.y, to.y);
        let r = sample(from.max_x(), to.max_x());
        let b = sample(from.max_y(), to.max_y());
        Rect::new(l, t, (r - l).max(0.0), (b - t).max(0.0))
    }

    fn assert_morphing(frame: &BarFrame, from: Rect, to: Rect, elapsed: u64, label: &str) {
        let expected_r = expected_morph_rect(from, to, elapsed);
        assert_eq!(frame.faces.len(), 1, "{label}: strictly one glass surface: {:?}", frame.faces);
        let (rect, _, opacity, scale) = frame.faces[0];
        assert_eq!(opacity, 1.0, "{label}: glass stays fully opaque");
        assert_eq!(scale, [1.0, 1.0], "{label}: glass never scales in");
        assert!(frame.surfaces_first, "{label}: glass surface paints beneath all content");
        assert!(same_rect(rect, expected_r), "{label}: rect {rect:?} follows menu_switch expected {expected_r:?}");
        let into = incoming_opacity(elapsed);
        let crossfading = elapsed < morph_open_ns();
        let expected_ops = if crossfading { vec![1.0, into, 1.0 - into] } else { vec![1.0] };
        for (text, _, op) in frame.shown_texts() {
            assert!(expected_ops.iter().any(|e| near(*e, op)), "{label}: {text:?} at {op}, expected one of {expected_ops:?}");
        }
        if !same_rect(from, to) && !same_rect(rect, to) {
            assert!(
                frame.texts.iter().filter(|(_, _, op, _, _)| *op > 0.0).all(|(_, _, _, _, clipped)| *clipped),
                "{label}: morphing bar clips contents to the moving surface: {:?}", frame.texts
            );
        }
    }

    fn settled_bars(rig: &mut BarRig, t: &mut u64) -> Vec<(u32, Rect)> {
        rig.brushes().into_iter().take(16).map(|id| {
            let _ = rig.select(id, false, *t);
            *t += 500_000_000;
            (id, rig.settled_bar(*t))
        }).collect()
    }

    #[test]
    fn brush_switch_morphs_one_glass_surface_on_menu_switch_and_crossfades_contents() {
        let mut rig = BarRig::new([1400.0, 900.0], true, layer_ui::SettingsBarPosition::BottomCenter, true, false);
        let mut t = 10_000_000;
        let bars = settled_bars(&mut rig, &mut t);
        let (diff_a, diff_b) = bars.windows(2)
            .find_map(|w| ((w[0].1.width - w[1].1.width).abs() > 40.0).then_some((w[0].0, w[1].0)))
            .expect("two brushes with different bar widths");

        let _ = rig.select(diff_a, false, t);
        let old = rig.settled_bar(t + 500_000_000);
        let band = bar_band(old, rig.vp);
        let t0 = t + 1_000_000_000;
        let _ = rig.select(diff_b, true, t0);
        let new = a11y_bounds(&mut rig.host, "settings-bar").expect("new settings bar").1;
        let mut prev_w = old.width;
        let growing = new.width > old.width;
        for i in 0..=40u64 {
            let elapsed = i * BAR_FRAME_NS;
            if elapsed == 300_000_000 {
                rig.s.renderer_mut().unready = false;
                let _ = rig.publish(t0 + elapsed);
            }
            let frame = rig.frame(t0 + elapsed, band);
            assert_eq!(frame.loading, None, "+{elapsed}: a brush ready within 400ms never builds loading");
            assert_morphing(&frame, old, new, elapsed, &format!("diff +{elapsed}"));
            let w = frame.faces[0].0.width;
            if growing {
                assert!(w >= prev_w - 0.1 && w <= new.width + 0.1, "+{elapsed}: width grows monotonically");
            } else {
                assert!(w <= prev_w + 0.1 && w >= new.width - 0.1, "+{elapsed}: width shrinks monotonically");
            }
            prev_w = w;
        }

        let bar = rig.snap.bar_view(layer_ui::CanvasBarSlot::Settings).cloned().expect("settings bar");
        let hidden = bar.entries.iter().position(|e| e.visible).expect("a visible setting");
        let entries = bar.entries.iter().enumerate()
            .map(|(i, e)| layer_ui::BarEntry { id: e.id.to_string(), visible: e.visible && i != hidden })
            .collect();
        for (edit_t, action) in [
            (t0 + 2_000_000_000, UiAction::SetToolSetting { id: "size".into(), value: 40.0 }),
            (t0 + 3_000_000_000, UiAction::Customize { action: layer_ui::CustomizationAction::SetBarSettings { key: bar.key.as_deref().unwrap().to_owned(), entries } }),
        ] {
            let _ = rig.dispatch(action, edit_t);
            for i in 0..=20u64 {
                let frame = rig.frame(edit_t + i * BAR_FRAME_NS, band);
                assert!(matches!(frame.faces[..], [(_, _, 1.0, [1.0, 1.0])]), "+{}: same-brush edit keeps one opaque face", i * BAR_FRAME_NS);
                assert!(frame.shown_texts().all(|(_, _, op)| near(op, 1.0)), "+{}: same-brush edit does not crossfade", i * BAR_FRAME_NS);
            }
        }
        assert!(rig.settled_bar(t0 + 4_000_000_000).width < new.width, "hiding a setting narrows the same face");

        let mut same_rig = BarRig::new([1400.0, 900.0], true, layer_ui::SettingsBarPosition::BottomCenter, false, false);
        let mut st = 10_000_000;
        let same_bars = settled_bars(&mut same_rig, &mut st);
        let settled_texts = |rig: &mut BarRig, id: u32, at: u64| {
            let _ = rig.select(id, false, at);
            let bar = rig.settled_bar(at + 500_000_000);
            let frame = rig.frame(at + 500_000_000, bar_band(bar, rig.vp));
            (bar, frame.texts[0].3, frame.shown_texts().map(|(text, rect, _)| (text.to_owned(), rect)).collect::<Vec<_>>())
        };
        let (same_b, bar, rest, old_texts, new_texts) = same_bars.windows(2).filter(|w| same_rect(w[0].1, w[1].1)).find_map(|w| {
            st += 2_000_000_000;
            let (_, _, new_texts) = settled_texts(&mut same_rig, w[1].0, st);
            let (bar, rest, old_texts) = settled_texts(&mut same_rig, w[0].0, st + 1_000_000_000);
            let shared = old_texts.iter().filter(|text| new_texts.contains(text)).count();
            (shared > 0 && shared < new_texts.len()).then_some((w[1].0, bar, rest, old_texts, new_texts))
        }).expect("two brushes with the same settings width sharing some settings");
        let shared: Vec<_> = old_texts.iter().filter(|text| new_texts.contains(text)).collect();
        let same_band = bar_band(bar, same_rig.vp);
        let same_t0 = st + 3_000_000_000;
        let _ = same_rig.select(same_b, false, same_t0);
        for elapsed in (0..=morph_open_ns() + 2 * BAR_FRAME_NS).step_by(BAR_FRAME_NS as usize / 2) {
            let frame = same_rig.frame(same_t0 + elapsed, same_band);
            assert_morphing(&frame, bar, bar, elapsed, &format!("same +{elapsed}"));
            assert!(frame.texts.iter().all(|text| text.3 == rest), "+{elapsed}: shared-width texts neither scale nor move");
            for (text, rect) in &shared {
                let shown: Vec<_> = frame.shown_texts().filter(|(t, r, _)| t == text && same_rect(*r, *rect)).map(|(_, _, o)| o).collect();
                assert_eq!(shown, [1.0], "+{elapsed}: shared {text:?} stays drawn once at full opacity");
            }
        }
    }

    #[test]
    fn tool_switch_and_loading_bar_morph_one_surface_across_width_changes() {
        let mut tool_rig = BarRig::new([1400.0, 900.0], true, layer_ui::SettingsBarPosition::BottomCenter, true, false);
        let mut t = 10_000_000;
        let widest = settled_bars(&mut tool_rig, &mut t).into_iter()
            .max_by(|x, y| x.1.width.total_cmp(&y.1.width))
            .expect("widest brush").0;
        let _ = tool_rig.select(widest, false, t);
        let brush_r = tool_rig.settled_bar(t + 500_000_000);
        let band = bar_band(brush_r, tool_rig.vp);
        let t0 = t + 1_000_000_000;
        let _ = tool_rig.dispatch(UiAction::Invoke { command: CommandId::Fill }, t0);
        let fill_r = a11y_bounds(&mut tool_rig.host, "settings-bar").expect("fill settings bar").1;
        assert!((fill_r.width - brush_r.width).abs() > 40.0, "Fill bar {fill_r:?} differs in width from Brush {brush_r:?}");
        for i in 0..=30u64 {
            let elapsed = i * BAR_FRAME_NS;
            let frame = tool_rig.frame(t0 + elapsed, band);
            assert_morphing(&frame, brush_r, fill_r, elapsed, &format!("brush->fill +{elapsed}"));
        }
        let t1 = t0 + 500_000_000;
        let _ = tool_rig.dispatch(UiAction::Invoke { command: CommandId::Brush }, t1);
        let back_r = a11y_bounds(&mut tool_rig.host, "settings-bar").expect("brush bar back").1;
        for i in 0..=30u64 {
            let elapsed = i * BAR_FRAME_NS;
            let frame = tool_rig.frame(t1 + elapsed, band);
            assert_morphing(&frame, fill_r, back_r, elapsed, &format!("fill->brush +{elapsed}"));
        }

        let (show, min_shown) = (layer_ui::BRUSH_LOADING_SHOW_DELAY_NS, layer_ui::LOADING_MIN_SHOWN_NS);
        for ready_after in [600_000_000u64, 1_200_000_000] {
            let mut rig = BarRig::new([1400.0, 900.0], true, layer_ui::SettingsBarPosition::BottomCenter, false, false);
            let [a, b, ..] = rig.brushes()[..] else { panic!("two brushes") };
            let _ = rig.select(a, false, 10_000_000);
            let old = rig.settled_bar(500_000_000);
            let band = bar_band(old, rig.vp);
            let t0 = 1_000_000_000;
            rig.s.renderer_mut().progress = Some((1, 4));
            let _ = rig.select(b, true, t0);
            let settings = a11y_bounds(&mut rig.host, "settings-bar").expect("new settings bar").1;
            let hide = ready_after.max(show + min_shown);
            let frames: Vec<_> = (0..=(hide + 300_000_000) / BAR_FRAME_NS).map(|i| {
                let elapsed = i * BAR_FRAME_NS;
                if elapsed == show + 200_000_000 {
                    rig.s.renderer_mut().progress = Some((3, 4));
                    let _ = rig.publish(t0 + elapsed);
                }
                if elapsed == ready_after {
                    rig.s.renderer_mut().unready = false;
                    let _ = rig.publish(t0 + elapsed);
                }
                (elapsed, rig.frame(t0 + elapsed, band))
            }).collect();
            let label = format!("ready after {}ms", ready_after / 1_000_000);
            let loading = frames.iter().find(|(elapsed, _)| *elapsed == show + 300_000_000)
                .and_then(|(_, f)| f.faces.first().map(|face| face.0))
                .expect("settled loading face");
            for (elapsed, frame) in &frames {
                let at = format!("{label} +{elapsed}");
                if *elapsed < show {
                    assert_eq!(frame.loading, None, "{at}: loading stays hidden for the first 400ms");
                    assert_morphing(frame, old, settings, *elapsed, &at);
                } else if *elapsed < hide {
                    assert_morphing(frame, settings, loading, elapsed - show, &at);
                    assert!(near(frame.loading.unwrap_or(0.0), incoming_opacity(elapsed - show)),
                        "{at}: loading fades in and stays until ready and >= 500ms: {frame:?}");
                } else {
                    assert_morphing(frame, loading, settings, elapsed - hide, &at);
                    let fading = Some(1.0 - incoming_opacity(elapsed - hide)).filter(|o| *o > 0.0);
                    assert!(frame.loading.zip(fading).map_or(frame.loading == fading, |(o, e)| near(o, e)),
                        "{at}: loading fades out and disappears: {frame:?}");
                }
            }
        }
    }

    #[test]
    fn filter_controls_morph_one_surface_across_width_and_two_row_height_changes() {
        let mut rig = BarRig::new([1400.0, 900.0], true, layer_ui::SettingsBarPosition::BottomCenter, true, false);
        let _ = rig.publish(10_000_000);
        let brush_r = rig.settled_bar(500_000_000);
        let t0 = 1_000_000_000;
        let _ = rig.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "levels".into() } }, t0);
        let levels_r = a11y_bounds(&mut rig.host, "settings-bar").expect("levels two-row filter bar").1;
        assert!(levels_r.height > 100.0 && brush_r.height < 50.0, "levels {levels_r:?} is two-row vs brush {brush_r:?}");
        let band = bar_band(brush_r.union(levels_r), rig.vp);
        let mut prev_h = brush_r.height;
        let mut prev_rad = f32::INFINITY;
        for i in 0..=30u64 {
            let elapsed = i * BAR_FRAME_NS;
            let frame = rig.frame(t0 + elapsed, band);
            assert_morphing(&frame, brush_r, levels_r, elapsed, &format!("brush->levels +{elapsed}"));
            let (rect, rad, _, _) = frame.faces[0];
            assert!(rect.height >= prev_h - 0.1 && rect.height <= levels_r.height + 0.1, "+{elapsed}: height grows monotonically");
            assert!(rad <= prev_rad + 0.1, "+{elapsed}: pill radius morphs smoothly down to panel radius");
            (prev_h, prev_rad) = (rect.height, rad);
        }

        let t1 = t0 + 500_000_000;
        let _ = rig.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "gaussian_blur".into() } }, t1);
        let blur_r = a11y_bounds(&mut rig.host, "settings-bar").expect("gaussian blur filter bar").1;
        assert!(blur_r.height < 50.0, "gaussian_blur {blur_r:?} is single-row");
        for i in 0..=30u64 {
            let elapsed = i * BAR_FRAME_NS;
            let frame = rig.frame(t1 + elapsed, band);
            assert_morphing(&frame, levels_r, blur_r, elapsed, &format!("levels->blur +{elapsed}"));
        }

        let t2 = t1 + 500_000_000;
        let _ = rig.s.discard_trial();
        let _ = rig.publish(t2);
        let back_r = a11y_bounds(&mut rig.host, "settings-bar").expect("brush bar after cancel").1;
        for i in 0..=30u64 {
            let elapsed = i * BAR_FRAME_NS;
            let frame = rig.frame(t2 + elapsed, band);
            assert_morphing(&frame, blur_r, back_r, elapsed, &format!("blur->brush +{elapsed}"));
        }
    }

    #[test]
    fn mid_morph_retargeting_and_reversal_preserve_continuity_without_jump() {
        let open = morph_open_ns();
        let mut rig = BarRig::new([1400.0, 900.0], true, layer_ui::SettingsBarPosition::BottomCenter, true, false);
        let mut t = 10_000_000;
        let bars = settled_bars(&mut rig, &mut t);
        let (a, b) = bars.windows(2)
            .find_map(|w| ((w[0].1.width - w[1].1.width).abs() > 40.0).then_some((w[0].0, w[1].0)))
            .expect("two brushes with different bar widths");
        let rest_ids: Vec<u32> = bars.iter().map(|&(id, _)| id).filter(|&id| id != a && id != b).collect();
        let (c, d) = (rest_ids[0], rest_ids[1]);

        let _ = rig.select(a, false, t);
        let rect_a = rig.settled_bar(t + 500_000_000);
        let band = bar_band(rect_a, rig.vp);

        let rev_t0 = t + 1_000_000_000;
        let _ = rig.select(b, false, rev_t0);
        let mid_t = rev_t0 + 5 * BAR_FRAME_NS;
        let before_rev = rig.frame(mid_t, band);
        assert_eq!(before_rev.faces.len(), 1);
        let mid_rect = before_rev.faces[0].0;
        let _ = rig.select(a, false, mid_t);
        let after_rev = rig.frame(mid_t, band);
        assert_eq!(after_rev.faces.len(), 1);
        assert!(same_rect(after_rev.faces[0].0, mid_rect), "reversal has zero rect jump: {:?} vs {:?}", after_rev.faces[0].0, mid_rect);
        let mut prev_w = mid_rect.width;
        let back_growing = rect_a.width > mid_rect.width;
        for step in 1..=35u64 {
            let f = rig.frame(mid_t + step * BAR_FRAME_NS, band);
            assert_eq!(f.faces.len(), 1);
            assert_eq!(f.faces[0].2, 1.0);
            let w = f.faces[0].0.width;
            if back_growing {
                assert!(w >= prev_w - 0.1 && w <= rect_a.width + 0.1, "reversal grows monotonically without overshoot");
            } else {
                assert!(w <= prev_w + 0.1 && w >= rect_a.width - 0.1, "reversal shrinks monotonically without overshoot");
            }
            prev_w = w;
        }
        let rev_done = rig.frame(mid_t + 400_000_000, band);
        assert!(same_rect(rev_done.faces[0].0, rect_a), "reversal settles cleanly on a");

        let settled_labels = |rig: &mut BarRig, at: u64, band: Rect| -> Vec<String> {
            let f = rig.frame(at, band);
            f.shown_texts().map(|(text, _, _)| text.to_owned()).collect()
        };
        let _ = rig.select(a, false, mid_t + 600_000_000);
        let labels_a = settled_labels(&mut rig, mid_t + 1_100_000_000, band);
        let _ = rig.dispatch(UiAction::Invoke { command: CommandId::Fill }, mid_t + 1_200_000_000);
        let labels_b = settled_labels(&mut rig, mid_t + 1_700_000_000, band);
        let _ = rig.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "gaussian_blur".into() } }, mid_t + 1_800_000_000);
        let labels_c = settled_labels(&mut rig, mid_t + 2_300_000_000, band);
        let _ = rig.s.discard_trial();
        let _ = rig.publish(mid_t + 2_400_000_000);
        let only_a: Vec<_> = labels_a.iter().filter(|l| !labels_b.contains(l) && !labels_c.contains(l)).cloned().collect();
        let only_b: Vec<_> = labels_b.iter().filter(|l| !labels_a.contains(l) && !labels_c.contains(l)).cloned().collect();
        let only_c: Vec<_> = labels_c.iter().filter(|l| !labels_a.contains(l) && !labels_b.contains(l)).cloned().collect();
        assert!(!only_a.is_empty() && !only_b.is_empty() && !only_c.is_empty(),
            "distinct labels for third-switch opacity checks: a={only_a:?} b={only_b:?} c={only_c:?}");

        let _ = rig.dispatch(UiAction::Invoke { command: CommandId::Brush }, mid_t + 2_500_000_000);
        let _ = rig.select(a, false, mid_t + 2_600_000_000);
        let _ = rig.settled_bar(mid_t + 3_100_000_000);
        let early_t0 = mid_t + 3_200_000_000;
        let _ = rig.dispatch(UiAction::Invoke { command: CommandId::Fill }, early_t0);
        let early_t1 = early_t0 + 2 * BAR_FRAME_NS;
        let x_early = incoming_opacity(early_t1 - early_t0);
        assert!(x_early <= 0.5);
        let pre_early = rig.frame(early_t1, band);
        let _ = rig.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "gaussian_blur".into() } }, early_t1);
        let at_early = rig.frame(early_t1, band);
        assert_eq!(at_early.faces.len(), 1);
        assert!(same_rect(at_early.faces[0].0, pre_early.faces[0].0), "x<=0.5 switch has zero rect jump");
        assert!(only_a.iter().all(|l| at_early.shown_texts().any(|(t, _, o)| t == l && near(o, 1.0 - x_early))),
            "x<=0.5 keeps a fading out at 1-x: {at_early:?}");
        assert!(only_b.iter().all(|l| at_early.shown_texts().all(|(t, _, _)| t != l)),
            "x<=0.5 drops less-visible b: {at_early:?}");
        assert!(only_c.iter().all(|l| at_early.shown_texts().any(|(t, _, o)| t == l && near(o, x_early))),
            "x<=0.5 brings c in at x: {at_early:?}");

        let _ = rig.s.discard_trial();
        let _ = rig.publish(early_t1 + 400_000_000);
        let _ = rig.dispatch(UiAction::Invoke { command: CommandId::Brush }, early_t1 + 500_000_000);
        let _ = rig.select(a, false, early_t1 + 600_000_000);
        let _ = rig.settled_bar(early_t1 + 1_100_000_000);
        let late_t0 = early_t1 + 1_200_000_000;
        let _ = rig.dispatch(UiAction::Invoke { command: CommandId::Fill }, late_t0);
        let late_t1 = late_t0 + 6 * BAR_FRAME_NS;
        let x_late = incoming_opacity(late_t1 - late_t0);
        assert!(x_late > 0.5);
        let pre_late = rig.frame(late_t1, band);
        let _ = rig.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "gaussian_blur".into() } }, late_t1);
        let at_late = rig.frame(late_t1, band);
        assert_eq!(at_late.faces.len(), 1);
        assert!(same_rect(at_late.faces[0].0, pre_late.faces[0].0), "x>0.5 switch has zero rect jump");
        assert!(only_b.iter().all(|l| at_late.shown_texts().any(|(t, _, o)| t == l && near(o, x_late))),
            "x>0.5 promotes b to outgoing at x: {at_late:?}");
        assert!(only_c.iter().all(|l| at_late.shown_texts().any(|(t, _, o)| t == l && near(o, 1.0 - x_late))),
            "x>0.5 starts c at 1-x: {at_late:?}");
        assert!(only_a.iter().all(|l| at_late.shown_texts().all(|(t, _, _)| t != l)),
            "x>0.5 drops less-visible a: {at_late:?}");
        let late_dur = ((open as f64) * f64::from(x_late)).round() as u64;
        let mid_late = rig.frame(late_t1 + late_dur / 2, band);
        assert_eq!(mid_late.faces.len(), 1);
        assert_eq!(mid_late.faces[0].2, 1.0);
        let b_mid = mid_late.shown_texts().find(|(t, _, _)| *t == only_b[0].as_str()).map(|(_, _, o)| o).expect("b still fading out");
        let c_mid = mid_late.shown_texts().find(|(t, _, _)| *t == only_c[0].as_str()).map(|(_, _, o)| o).expect("c fading in");
        assert!(b_mid > 0.0 && b_mid < x_late && near(b_mid + c_mid, 1.0), "b fades out as c fades in summing to 1: b={b_mid} c={c_mid}");
        let done_late = rig.frame(late_t1 + late_dur + BAR_FRAME_NS, band);
        assert!(only_b.iter().all(|l| done_late.shown_texts().all(|(t, _, _)| t != l)), "b finishes fading out after open*x");
        assert!(only_c.iter().all(|l| done_late.shown_texts().any(|(t, _, o)| t == l && near(o, 1.0))), "c finishes opaque after open*x");

        let _ = rig.s.discard_trial();
        let _ = rig.publish(late_t1 + 500_000_000);
        let _ = rig.dispatch(UiAction::Invoke { command: CommandId::Brush }, late_t1 + 600_000_000);
        let _ = rig.select(a, false, late_t1 + 700_000_000);
        let _ = rig.settled_bar(late_t1 + 1_200_000_000);
        let t0 = late_t1 + 1_300_000_000;
        let _ = rig.select(b, false, t0);
        let t1 = t0 + 4 * BAR_FRAME_NS;
        let pre_c = rig.frame(t1, band);
        assert_eq!(pre_c.faces.len(), 1);
        let _ = rig.select(c, false, t1);
        let at_c = rig.frame(t1, band);
        assert_eq!(at_c.faces.len(), 1);
        assert!(same_rect(at_c.faces[0].0, pre_c.faces[0].0), "b->c retarget has zero rect jump");
        let into = incoming_opacity(t1 - t0);
        assert!(at_c.shown_texts().all(|(_, _, o)| near(o, 1.0) || near(o, into) || near(o, 1.0 - into)),
            "mid-crossfade retarget continues cleanly: {at_c:?}");

        let t2 = t0 + open + 3 * BAR_FRAME_NS;
        let pre_d = rig.frame(t2, band);
        let _ = rig.select(d, false, t2);
        let at_d = rig.frame(t2, band);
        assert_eq!(at_d.faces.len(), 1);
        assert!(same_rect(at_d.faces[0].0, pre_d.faces[0].0), "c->d retarget has zero rect jump");
        for cur in (t2..=t2 + 400_000_000).step_by(BAR_FRAME_NS as usize) {
            let f = rig.frame(cur, band);
            assert!(matches!(f.faces[..], [(_, _, 1.0, [1.0, 1.0])]), "+{cur}: single opaque face throughout retargets");
        }
        let settled = rig.frame(t2 + 400_000_000, band);
        let last = a11y_bounds(&mut rig.host, "settings-bar").expect("settings bar").1;
        assert!(same_rect(settled.faces[0].0, last), "only d remains");
        assert_eq!(rig.snap.bar_view(layer_ui::CanvasBarSlot::Settings).and_then(|bar| bar.key.as_deref()), Some(format!("brush/{d}").as_str()));
    }

    #[test]
    fn morphing_bar_keeps_new_controls_live_blocks_canvas_under_surface_updates_a11y_and_respects_reduced_motion() {
        let show = layer_ui::BRUSH_LOADING_SHOW_DELAY_NS;
        let min_shown = layer_ui::LOADING_MIN_SHOWN_NS;
        let t0 = 1_000_000_000;
        let tap = |rig: &mut BarRig, p: [f32; 2], t: u64| -> Vec<UiAction> {
            let down = rig.host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, p, rig.vp, t));
            let up = rig.host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, p, rig.vp, t + 1));
            down.into_ui_actions().chain(up.into_ui_actions()).collect()
        };
        let [narrow_b, wide_b] = {
            let mut probe = BarRig::new([1400.0, 900.0], true, layer_ui::SettingsBarPosition::BottomCenter, false, false);
            let bars = settled_bars(&mut probe, &mut 10_000_000);
            let widest = bars.iter().max_by(|x, y| x.1.width.total_cmp(&y.1.width)).expect("widest").0;
            let narrowest = bars.iter().min_by(|x, y| x.1.width.total_cmp(&y.1.width)).expect("narrowest").0;
            [narrowest, widest]
        };
        let mut rig = BarRig::new([1400.0, 900.0], true, layer_ui::SettingsBarPosition::BottomCenter, false, false);
        let _ = rig.select(narrow_b, false, 10_000_000);
        let narrow_r = rig.settled_bar(500_000_000);
        let band = bar_band(narrow_r, rig.vp);
        let _ = rig.select(wide_b, true, t0);
        let settings = a11y_bounds(&mut rig.host, "settings-bar").expect("wide settings bar").1;
        let fit = rig.snap.settings_bar_fit.as_ref().clone().expect("settings bar fit");
        let controls: Vec<[f32; 2]> = fit.items.iter().map(|entry| {
            let r = layer_ui_kit::bounds_to_rect(entry.bounds).translate(settings.x, settings.y);
            center(r)
        }).collect();
        let owned_by_bar = |hits: &[Option<String>]| hits.iter().map(|h| h.as_deref().is_some_and(|h| h.contains("SettingsBar"))).collect::<Vec<_>>();

        let growing = rig.frame(t0 + BAR_FRAME_NS, band);
        assert_eq!(growing.faces.len(), 1);
        let grow_sample = growing.faces[0].0;
        assert!(grow_sample.width < settings.width - 10.0, "bar is mid-growth: {grow_sample:?} -> {settings:?}");
        let grow_built = rig.build(t0 + BAR_FRAME_NS);
        let grow_wing = [settings.x + 6.0, settings.y + settings.height * 0.5];
        assert!(!grow_sample.contains(grow_wing) && settings.contains(grow_wing), "wing lies inside destination but outside current growing surface");
        assert!(grow_built.scene.hit_regions.opaque_at(grow_wing), "growing bar blocks canvas over destination rect");
        let far_outside = [settings.x - 20.0, settings.y + settings.height * 0.5];
        assert!(!grow_built.scene.hit_regions.opaque_at(far_outside), "points outside sample U destination reach canvas");
        assert!(owned_by_bar(&rig.host.hit_probe(&controls)).iter().all(|&owned| owned), "new controls are live from frame 0");
        let edited = tap(&mut rig, controls[0], t0 + BAR_FRAME_NS + 1_000_000);
        assert!(edited.iter().any(|a| matches!(a, UiAction::Control { .. })), "tapping new control mid-morph edits it: {edited:?}");

        let _ = rig.frame(t0 + show, band);
        let shrinking = rig.frame(t0 + show + 3 * BAR_FRAME_NS, band);
        assert_eq!(shrinking.faces.len(), 1);
        let shrink_sample = shrinking.faces[0].0;
        let loading = a11y_bounds(&mut rig.host, "brush-loading-bar").expect("loading a11y").1;
        assert!(a11y_bounds(&mut rig.host, "settings-bar").is_none(), "retiring settings leave the a11y tree");
        assert!(shrink_sample.width < settings.width - 12.0 && shrink_sample.width > loading.width + 12.0,
            "bar is mid-shrink: {settings:?} -> {shrink_sample:?} -> {loading:?}");
        let shrink_built = rig.build(t0 + show + 3 * BAR_FRAME_NS);
        let still_under = [shrink_sample.x + 4.0, shrink_sample.y + shrink_sample.height * 0.5];
        let uncovered = [settings.x + 4.0, settings.y + settings.height * 0.5];
        assert!(shrink_sample.contains(still_under) && !loading.contains(still_under));
        assert!(settings.contains(uncovered) && !shrink_sample.contains(uncovered));
        assert!(shrink_built.scene.hit_regions.opaque_at(still_under), "shrinking bar blocks canvas under current surface");
        assert!(!shrink_built.scene.hit_regions.opaque_at(uncovered), "shrinking bar yields exterior points to canvas immediately");
        let retiring_controls: Vec<_> = controls.iter().copied().filter(|p| !loading.expand(4.0).contains(*p)).collect();
        assert!(!retiring_controls.is_empty());
        assert!(owned_by_bar(&rig.host.hit_probe(&retiring_controls)).iter().all(|&owned| !owned), "retiring controls take no input");
        for (i, &p) in retiring_controls.iter().enumerate() {
            assert!(tap(&mut rig, p, t0 + show + 3 * BAR_FRAME_NS + 2_000_000 + i as u64 * 2).is_empty(), "retiring control tap does nothing");
        }

        rig.s.renderer_mut().unready = false;
        let _ = rig.publish(t0 + show + min_shown - 50_000_000);
        let back_t = t0 + show + min_shown;
        let _ = rig.frame(back_t, band);
        let regrow = rig.frame(back_t + BAR_FRAME_NS, band);
        assert!(regrow.faces[0].0.width < settings.width - 10.0);
        let regrow_built = rig.build(back_t + BAR_FRAME_NS);
        assert!(regrow_built.scene.hit_regions.opaque_at(grow_wing), "loading->settings growth blocks full destination rect");

        let mut reduced = BarRig::new([1400.0, 900.0], true, layer_ui::SettingsBarPosition::BottomCenter, false, true);
        let _ = reduced.select(narrow_b, false, 10_000_000);
        let rband = bar_band(reduced.settled_bar(500_000_000), reduced.vp);
        let _ = reduced.select(wide_b, true, t0);
        let swapped = reduced.frame(t0, rband);
        assert!(matches!(swapped.faces[..], [(r, _, 1.0, [1.0, 1.0])] if same_rect(r, settings)), "reduced motion swaps in one frame");
        let revealed = reduced.frame(t0 + show, rband);
        assert!(matches!(revealed.faces[..], [(_, _, 1.0, [1.0, 1.0])]) && revealed.loading == Some(1.0), "reduced motion shows loading in one frame");
    }

    #[test]
    fn settled_bars_match_fresh_render_in_light_and_dark_on_desktop_and_phone() {
        let extract_bar = |built: &crate::BuiltScene, band: Rect| -> Vec<String> {
            let scene = &built.scene;
            scene.display_list.commands.iter().filter_map(|cmd| {
                let world = cmd.world_bounds(&scene.transforms);
                if world.is_empty() || band.intersect(world).is_empty() {
                    return None;
                }
                let op = scene.effects.effective_opacity(cmd.effect());
                let scale = scene.transforms.world_scale(cmd.transform());
                let mut clips = Vec::new();
                let mut c = cmd.clip();
                while let Some(id) = c {
                    let Some(node) = scene.clips.get(id) else { break };
                    clips.push((node.rect.to_array().map(f32::to_bits), node.radii.0.map(f32::to_bits), node.shape));
                    c = node.parent;
                }
                let mut normalized = cmd.clone();
                let (tx, clip, eff) = normalized.properties_mut();
                (*tx, *clip, *eff) = (ctk_scene::TransformId::ROOT, None, ctk_scene::EffectId::ROOT);
                Some(format!("{normalized:?}@{:?}x{:?}@{:?}#{clips:?}", world.to_array().map(f32::to_bits), scale.map(f32::to_bits), op.to_bits()))
            }).collect()
        };

        for (label, platform, vp) in [
            ("desktop", Platform::Gtk, [1400.0f32, 900.0]),
            ("phone", Platform::Android, [390.0, 844.0]),
        ] {
            for dark in [false, true] {
                let mut morphed = BarRig::new_for(platform, vp, true, layer_ui::SettingsBarPosition::BottomCenter, dark, false);
                let _ = morphed.publish(10_000_000);
                let brushes = morphed.brushes();
                let target_brush = brushes[0];
                let _ = morphed.select(target_brush, false, 100_000_000);
                let brush_r = morphed.settled_bar(600_000_000);
                let brush_band = bar_band(brush_r, vp);
                let morphed_brush = extract_bar(&morphed.build(600_000_000), brush_band);

                let mut fresh = BarRig::new_for(platform, vp, true, layer_ui::SettingsBarPosition::BottomCenter, dark, true);
                let _ = fresh.select(target_brush, false, 100_000_000);
                let fresh_brush = extract_bar(&fresh.build(600_000_000), brush_band);
                assert!(!fresh_brush.is_empty(), "{label} dark={dark}: brush bar commands non-empty");
                assert_eq!(morphed_brush, fresh_brush, "{label} dark={dark}: settled brush bar matches fresh render");

                let _ = morphed.dispatch(UiAction::Invoke { command: CommandId::Fill }, 700_000_000);
                let fill_r = morphed.settled_bar(950_000_000);
                let fill_band = bar_band(fill_r, vp);
                let morphed_fill = extract_bar(&morphed.build(950_000_000), fill_band);
                let _ = fresh.dispatch(UiAction::Invoke { command: CommandId::Fill }, 700_000_000);
                let fresh_fill = extract_bar(&fresh.build(950_000_000), fill_band);
                assert!(!fresh_fill.is_empty(), "{label} dark={dark}: tool bar commands non-empty");
                assert_eq!(morphed_fill, fresh_fill, "{label} dark={dark}: settled tool bar matches fresh render");

                let _ = morphed.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "levels".into() } }, 1_000_000_000);
                let levels_r = morphed.settled_bar(1_500_000_000);
                let levels_band = bar_band(levels_r, vp);
                let morphed_levels = extract_bar(&morphed.build(1_500_000_000), levels_band);
                let _ = fresh.dispatch(UiAction::Effect { action: EffectAction::TryFilter { effect: "levels".into() } }, 1_000_000_000);
                let fresh_levels = extract_bar(&fresh.build(1_500_000_000), levels_band);
                assert!(!fresh_levels.is_empty(), "{label} dark={dark}: levels filter bar non-empty");
                assert_eq!(morphed_levels, fresh_levels, "{label} dark={dark}: settled levels filter bar matches fresh render");

                let _ = morphed.s.discard_trial();
                let _ = morphed.publish(2_000_000_000);
                let _ = morphed.settled_bar(2_500_000_000);
                let _ = fresh.s.discard_trial();
                let _ = fresh.publish(2_000_000_000);
                let _ = fresh.settled_bar(2_500_000_000);
                let _ = morphed.dispatch(UiAction::Invoke { command: CommandId::Brush }, 2_600_000_000);
                let _ = morphed.settled_bar(2_900_000_000);
                let _ = fresh.dispatch(UiAction::Invoke { command: CommandId::Brush }, 2_600_000_000);
                let _ = fresh.settled_bar(2_900_000_000);

                let show = layer_ui::BRUSH_LOADING_SHOW_DELAY_NS;
                morphed.s.renderer_mut().unready = true;
                let _ = morphed.publish(3_000_000_000);
                let _ = morphed.host.tick_timers(3_000_000_000 + show);
                let _ = morphed.build(3_000_000_000 + show);
                let morphed_load_built = morphed.build(3_000_000_000 + show + 400_000_000);
                let (_, load_r) = a11y_bounds(&mut morphed.host, "brush-loading-bar").expect("settled loading bar");
                let load_band = bar_band(load_r, vp);

                fresh.s.renderer_mut().unready = true;
                let _ = fresh.publish(3_000_000_000);
                let _ = fresh.host.tick_timers(3_000_000_000 + show);
                let fresh_load_built = fresh.build(3_000_000_000 + show + 400_000_000);
                let morphed_load = extract_bar(&morphed_load_built, load_band);
                let fresh_load = extract_bar(&fresh_load_built, load_band);
                assert!(!fresh_load.is_empty(), "{label} dark={dark}: loading bar non-empty");
                assert_eq!(morphed_load, fresh_load, "{label} dark={dark}: settled loading bar matches fresh render");
            }
        }
    }

    #[test]
    fn dragging_settings_bar_springs_into_corner_edge_beside_centered_toolbar_without_clamping_short() {
        use layer_ui::SettingsBarPosition as P;
        let vp = [1440.0, 900.0];
        let (mut s, _, mut snap, _) = sketch_host(vp);
        s.set_viewport(vp, [1440, 900]).unwrap();
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_accessibility_active(true);
        let mut t = 100_000_000u64;
        let mut ws = s.state().workspace.clone();
        ws.layout.canvas_info.visible = true;
        let bottom_tb = ws.layout.add_toolbar(None, "BottomCenterTb", &[layer_ui::ToolbarControl::Color; 3]).unwrap();
        ws.layout.move_panel(
            vp,
            bottom_tb,
            layer_ui::DockTarget::CompactEdge { edge: layer_ui::Edge::Bottom, alignment: layer_ui::EdgeAlignment::Center },
        ).unwrap();
        let top_tb = ws.layout.add_toolbar(None, "TopCenterTb", &[layer_ui::ToolbarControl::Color; 3]).unwrap();
        ws.layout.move_panel(
            vp,
            top_tb,
            layer_ui::DockTarget::CompactEdge { edge: layer_ui::Edge::Top, alignment: layer_ui::EdgeAlignment::Center },
        ).unwrap();
        sync_sketch_at(&mut s, &mut host, &mut snap, &mut t, vp, vec![UiAction::RestoreWorkspace { workspace: Box::new(ws) }]);

        let resolved = s.layout(vp);
        assert!(resolved.status.height > 0.0);
        let bl = settings_bar_slot(&s, &snap, vp, P::BottomLeft);
        let br = settings_bar_slot(&s, &snap, vp, P::BottomRight);
        let tl = settings_bar_slot(&s, &snap, vp, P::TopLeft);
        assert!(bl.max_y() > resolved.work_area.y + resolved.work_area.height,
            "BottomLeft reaches bottom compact edge beside default-tile toolbar: {bl:?} vs work_area {:?}", resolved.work_area);
        assert!(br.max_y() <= resolved.status.y - 11.5,
            "BottomRight stays lifted above trailing canvas info pill: {br:?} vs status {:?}", resolved.status);
        assert!(tl.y < resolved.work_area.y,
            "TopLeft rises into top compact edge: {tl:?} vs work_area {:?}", resolved.work_area);

        let theme = layer_ui_kit::CapyTheme::dark_default();
        for (label, native_header) in [("native", Some(resolved.clone())), ("non-native", {
            let mut r = s.state().workspace.layout.clone();
            r.header_presentation.height = 0.0;
            Some(r.workspace(vp[0], vp[1], layer_ui::HEADER_HEIGHT, layer_ui::STATUS_HEIGHT))
        })] {
            let res = native_header.unwrap();
            let status_area = layer_ui_kit::bounds_to_rect(res.work_area).union(layer_ui_kit::bounds_to_rect(res.status));
            let pill = layer_ui_kit::components::surface::canvas_view_info_rect_for(
                &theme,
                status_area,
                "1600% 45°",
                |req| ctk::with_shared_measurer(|m| m.measure(req)),
            );
            let bar = snap.bar_view(layer_ui::CanvasBarSlot::Settings).unwrap();
            let measure = layer_ui_kit::components::header::canvas_bar_measure(bar, &theme, &snap.settings.localization);
            for slot in [P::BottomLeft, P::BottomRight] {
                let rect = layer_ui_kit::bounds_to_rect(layer_ui::place_settings_bar_at(bar, &measure, &res, slot).0.bounds);
                assert!(rect.intersect(pill).is_empty(), "{label} {slot:?}: bar {rect:?} must not overlap canvas info pill {pill:?}");
            }
        }

        for (target_slot, target_rect, release_offset_y) in [
            (P::BottomLeft, bl, -60.0f32),
            (P::TopLeft, tl, 60.0f32),
        ] {
            let start = move_settings_bar(&mut s, &mut host, &mut snap, &mut t, vp, P::BottomCenter);
            let grab = settings_bar_gap(&snap, start);
            let delta = [target_rect.x - start.x, target_rect.y - start.y + release_offset_y];
            let actions = drop_settings_bar(&mut host, vp, grab, &[delta, delta], &mut t);
            let set_pos = actions.iter().find_map(|a| match a {
                UiAction::Customize { action: CustomizationAction::SetSettingsBarPosition { position } } => Some(*position),
                _ => None,
            });
            assert_eq!(set_pos, Some(target_slot), "release targets {target_slot:?}");
            sync_sketch_at(&mut s, &mut host, &mut snap, &mut t, vp, actions);

            t += 120_000_000;
            let mid = shown_settings_bar(&mut host, &snap, vp, t, [0.0, 0.0]);
            if target_slot == P::BottomLeft {
                assert!(mid.max_y() > resolved.work_area.y + resolved.work_area.height + 1.0,
                    "BottomLeft mid-spring must not clamp short at work_area bottom: mid={mid:?} work_area={:?}", resolved.work_area);
            } else {
                assert!(mid.y < resolved.work_area.y - 1.0,
                    "TopLeft mid-spring must not clamp short at work_area top: mid={mid:?} work_area={:?}", resolved.work_area);
            }

            t += 800_000_000;
            let settled = shown_settings_bar(&mut host, &snap, vp, t, [0.0, 0.0]);
            assert!((settled.x - target_rect.x).abs() < 1.0 && (settled.y - target_rect.y).abs() < 1.0,
                "{target_slot:?} settled at {settled:?}, expected {target_rect:?}");
        }
    }

    #[test]
    fn panel_drags_keep_bars_presented_and_ease_to_post_drop_place() {
        let vp = [1600.0, 1000.0];
        let mut doc = layer_core::Document::new(layer_core::PortableId::random(), 1000, 1000,
            layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() });
        doc.working.selection = Some(layer_core::Selection::polygon(vec![
            layer_core::Point { x: 200.0, y: 200.0 }, layer_core::Point { x: 450.0, y: 200.0 },
            layer_core::Point { x: 450.0, y: 400.0 }, layer_core::Point { x: 200.0, y: 400.0 },
        ]).unwrap());
        let mut s = UiSession::new_localized(
            TestRenderer, doc, vp.map(|v| v as u32), Platform::Gtk, Localizer::shared(UiLanguage::English),
        ).unwrap();
        let layout = layer_ui::WorkspacePreset::Painter.layout(Platform::Gtk);
        let capture = layer_ui::WorkspaceCapture::from_template(&layout).unwrap();
        s.adopt_workspace(layer_ui::PreparedWorkspace::new(capture).unwrap()).unwrap();
        let _ = s.finish_workspace_startup();
        s.set_host_attention(true);
        s.set_viewport(vp, [1600, 1000]).unwrap();
        s.dispatch(UiAction::Invoke { command: CommandId::FitCanvas }).unwrap();
        let _ = s.frame(1, 1).unwrap();
        s.dispatch(UiAction::Invoke { command: layer_ui::SelectionTool::Rectangle.command() }).unwrap();
        s.dispatch(UiAction::Customize { action: CustomizationAction::SetPanelVisible { panel: Panel::Layers, visible: true } }).unwrap();
        s.dispatch(UiAction::MovePanel { panel: Panel::Layers, target: layer_ui::DockTarget::Float { position: [200.0, 180.0] }, viewport: vp }).unwrap();

        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_accessibility_active(true);
        let mut snap = Arc::new(snapshot_of(&mut s));
        let mut t = 100_000_000u64;
        sync_sketch_at(&mut s, &mut host, &mut snap, &mut t, vp, Vec::new());
        if let Some(p) = s.canvas_bar_presentation().copied().filter(|p| p.suppressed) {
            sync_sketch_at(&mut s, &mut host, &mut snap, &mut t, vp, vec![UiAction::RevealCanvasBar { context: p.context, hold: p.hold }]);
        }

        let bar_rect = |host: &mut WorkspaceHost, id: &str| a11y_bounds(host, id).map(|(_, r)| r);
        let pointer_for = |kind: u8, phase: PointerPhase, pos: [f32; 2], t_ns: u64| match kind {
            0 => PointerEvent::mouse(MouseButton::Primary, phase, pos, vp, t_ns),
            1 => PointerEvent::from_source(ctk::PointerSource::Pen { tool_id: 0 }, phase, pos, vp, t_ns),
            _ => PointerEvent::from_source(ctk::PointerSource::Touch { id: 7 }, phase, pos, vp, t_ns),
        };

        for (reduced, device_kind) in [(false, 0u8), (false, 1u8), (true, 2u8)] {
            host.set_reduced_motion(reduced);
            sync_sketch_at(&mut s, &mut host, &mut snap, &mut t, vp, vec![
                UiAction::MovePanel { panel: Panel::Layers, target: layer_ui::DockTarget::Float { position: [900.0, 180.0] }, viewport: vp },
            ]);

            let cmd_before = bar_rect(&mut host, "canvas-action-bar").expect("command bar before floating drag");
            let set_before = bar_rect(&mut host, "settings-bar").expect("settings bar before floating drag");
            let grip = host.target_rect(crate::TargetQuery::Grip(Panel::Layers)).expect("floating Layers grip");
            let grab = [grip.x + grip.width * 0.5, grip.y + grip.height * 0.5];
            let over_cmd = [cmd_before.x + 24.0, cmd_before.y + 12.0];
            let mid_pt = [(grab[0] + over_cmd[0]) * 0.5, (grab[1] + over_cmd[1]) * 0.5];

            let mut actions: Vec<UiAction> = host.dispatch_pointer(pointer_for(device_kind, PointerPhase::Down, grab, t)).into_ui_actions().collect();
            sync_sketch_at(&mut s, &mut host, &mut snap, &mut t, vp, actions);
            for pt in [mid_pt, over_cmd] {
                t += 16_000_000;
                actions = host.dispatch_pointer(pointer_for(device_kind, PointerPhase::Move, pt, t)).into_ui_actions().collect();
                sync_sketch_at(&mut s, &mut host, &mut snap, &mut t, vp, actions);
                assert_eq!(bar_rect(&mut host, "canvas-action-bar"), Some(cmd_before), "command bar stays fixed mid-floating-drag");
                assert_eq!(bar_rect(&mut host, "settings-bar"), Some(set_before), "settings bar stays fixed mid-floating-drag");
            }
            t += 16_000_000;
            actions = host.dispatch_pointer(pointer_for(device_kind, PointerPhase::Up, over_cmd, t)).into_ui_actions().collect();
            sync_sketch_at(&mut s, &mut host, &mut snap, &mut t, vp, actions);
            let cmd_target = snap.bar_presentation(layer_ui::CanvasBarSlot::Command).and_then(|p| p.layout)
                .map(|l| layer_ui_kit::bounds_to_rect(l.bounds)).expect("command bar target after drop");
            assert!((cmd_target.y - cmd_before.y).abs() > 20.0, "command bar moved on drop: {cmd_before:?} -> {cmd_target:?}");

            t += 120_000_000;
            let _ = host.build_scene(vp, 1.0, Some(true), t);
            let mid_cmd = bar_rect(&mut host, "canvas-action-bar").expect("command bar mid-ease");
            if reduced {
                assert!((mid_cmd.y - cmd_target.y).abs() < 1.0, "reduced motion snaps command bar: {mid_cmd:?} vs {cmd_target:?}");
            } else {
                assert!(host.has_active_transitions(), "command bar animates post-drop ease");
                let lo = cmd_before.y.min(cmd_target.y);
                let hi = cmd_before.y.max(cmd_target.y);
                assert!(mid_cmd.y > lo + 1.0 && mid_cmd.y < hi - 1.0, "command bar eases between {cmd_before:?} and {cmd_target:?}: got {mid_cmd:?}");
            }
            t += 300_000_000;
            let _ = host.build_scene(vp, 1.0, Some(true), t);
            let settled_cmd = bar_rect(&mut host, "canvas-action-bar").expect("settled command bar");
            assert!((settled_cmd.y - cmd_target.y).abs() < 1.0, "command bar settles at target: {settled_cmd:?} vs {cmd_target:?}");
        }

        host.set_reduced_motion(false);
        sync_sketch_at(&mut s, &mut host, &mut snap, &mut t, vp, vec![
            UiAction::MovePanel { panel: Panel::Layers, target: layer_ui::DockTarget::Edge { edge: layer_ui::Edge::Left, outer: false }, viewport: vp },
        ]);
        let dock_grip = host.target_rect(crate::TargetQuery::Grip(Panel::Layers)).expect("docked Layers grip");
        let dock_grab = [dock_grip.x + dock_grip.width * 0.5, dock_grip.y + dock_grip.height * 0.5];
        let dock_mid = [vp[0] * 0.5, vp[1] * 0.4];
        let dock_right = [vp[0] - 24.0, vp[1] * 0.5];
        let cmd_before = bar_rect(&mut host, "canvas-action-bar").expect("command bar before docked drag");
        let set_before = bar_rect(&mut host, "settings-bar").expect("settings bar before docked drag");

        let mut actions: Vec<UiAction> = host.dispatch_pointer(pointer_for(0, PointerPhase::Down, dock_grab, t)).into_ui_actions().collect();
        sync_sketch_at(&mut s, &mut host, &mut snap, &mut t, vp, actions);
        for pt in [[dock_grab[0] + 12.0, dock_grab[1]], dock_mid, dock_right] {
            t += 16_000_000;
            actions = host.dispatch_pointer(pointer_for(0, PointerPhase::Move, pt, t)).into_ui_actions().collect();
            sync_sketch_at(&mut s, &mut host, &mut snap, &mut t, vp, actions);
            assert_eq!(bar_rect(&mut host, "canvas-action-bar"), Some(cmd_before), "command bar stays fixed mid-docked-drag");
            assert_eq!(bar_rect(&mut host, "settings-bar"), Some(set_before), "settings bar stays fixed mid-docked-drag");
        }
        t += 16_000_000;
        actions = host.dispatch_pointer(pointer_for(0, PointerPhase::Up, dock_right, t)).into_ui_actions().collect();
        sync_sketch_at(&mut s, &mut host, &mut snap, &mut t, vp, actions);
        let set_target = snap.bar_presentation(layer_ui::CanvasBarSlot::Settings).and_then(|p| p.layout)
            .map(|l| layer_ui_kit::bounds_to_rect(l.bounds)).expect("settings bar target after dock drop");
        assert!((set_target.x - set_before.x).abs() > 10.0, "settings bar shifted after docked toolbar moved: {set_before:?} -> {set_target:?}");
        t += 120_000_000;
        let _ = host.build_scene(vp, 1.0, Some(true), t);
        let mid_set = bar_rect(&mut host, "settings-bar").expect("settings bar mid-ease");
        assert!(host.has_active_transitions(), "settings bar animates post-drop ease");
        let lo = set_before.x.min(set_target.x);
        let hi = set_before.x.max(set_target.x);
        assert!(mid_set.x > lo + 1.0 && mid_set.x < hi - 1.0, "settings bar eases between {set_before:?} and {set_target:?}: got {mid_set:?}");
        t += 300_000_000;
        let _ = host.build_scene(vp, 1.0, Some(true), t);
        let settled_set = bar_rect(&mut host, "settings-bar").expect("settled settings bar");
        assert!((settled_set.x - set_target.x).abs() < 1.0, "settings bar settles at target: {settled_set:?} vs {set_target:?}");
    }

    #[test]
    fn menus_editors_and_zoom_stay_within_safe_area_above_keyboard_and_resized_window() {
        let mut s = UiSession::blank_localized(
            TestRenderer, [1280, 900], Platform::Gtk, Localizer::shared(UiLanguage::English),
        ).unwrap();
        let wlayout = layer_ui::WorkspacePreset::Illustrator.layout(Platform::Gtk);
        let wcap = layer_ui::WorkspaceCapture::from_template(&wlayout).unwrap();
        s.adopt_workspace(layer_ui::PreparedWorkspace::new(wcap).unwrap()).unwrap();
        let _ = s.finish_workspace_startup();
        s.set_viewport([1280., 900.], [1280, 900]).unwrap();
        s.set_host_attention(true);

        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_accessibility_active(true);
        let mut chrome = ctk::WindowChromeState::default();
        chrome.insets.safe_area = ctk::EdgeInsets { left: 16.0, top: 24.0, right: 16.0, bottom: 20.0 };
        chrome.insets.keyboard.bottom = 320.0;
        host.set_window_chrome(chrome);
        let full_snap = |s: &mut UiSession<TestRenderer>| {
            let change = UiChange { revision: s.state().revision, regions: regions::ALL, ..Default::default() };
            Arc::new(snapshot_of(s).publish_session(s, change, 1))
        };
        let snap = full_snap(&mut s);
        host.update_snapshot(snap.clone(), 1);
        let _ = host.build_scene([1280., 900.], 1.0, Some(true), 10);
        host.record_submitted_scene(1);
        let _ = host.ack_scene_presented_retaining(1, 1);

        let file_r = host.target_rect(crate::TargetQuery::Menu(layer_ui::ApplicationMenu::File)).expect("File menu");
        assert!(host.open_menu_popup(layer_ui::ApplicationMenu::File, file_r, 20).needs_rebuild);
        let resized = [900., 680.];
        let expected_usable = Rect::new(16.0, 24.0, 868.0, 336.0);
        let shift_tab = ctk::KeyPress {
            keysym: ctk::text_edit::KEYSYM_TAB,
            utf8: String::new(),
            modifiers: ctk::KeyModifiers { shift: true, ..Default::default() },
        };
        let enter = key_press(ctk::text_edit::KEYSYM_RETURN, "");
        let built = host.build_scene(resized, 1.0, Some(true), 30);
        host.record_submitted_scene(2);
        let _ = host.ack_scene_presented_retaining(2, 2);
        let menu_rect = built.scene.hit_regions.menu().expect("open File menu").panes[0].outline.rect;
        assert!(menu_rect.x >= expected_usable.x - 0.5 && menu_rect.y >= expected_usable.y - 0.5
            && menu_rect.max_x() <= expected_usable.max_x() + 0.5 && menu_rect.max_y() <= expected_usable.max_y() + 0.5,
            "first resized frame must clamp menu inside independent usable rect: {menu_rect:?} vs {expected_usable:?}");
        assert_eq!(host.popup_viewport(), expected_usable, "presentation ack must keep independent usable viewport");
        assert!(host.close_menu_popup().needs_rebuild);

        let zoom_r = host.target_rect(crate::TargetQuery::CanvasViewInfo).expect("Zoom pill");
        let zc = [zoom_r.x + zoom_r.width * 0.5, zoom_r.y + zoom_r.height * 0.5];
        host.pointer_event(layer_ui::ContactPhase::Down, layer_ui::PointerButton::Primary, zc, resized, 40);
        host.pointer_event(layer_ui::ContactPhase::Up, layer_ui::PointerButton::Primary, zc, resized, 41);
        let zoom_built = host.build_scene(resized, 1.0, Some(true), 400_000_000);
        host.record_submitted_scene(3);
        let _ = host.ack_scene_presented_retaining(3, 3);
        let zoom_pop = zoom_built.scene.hit_regions.popover().expect("zoom popover");
        let zoom_rect = zoom_built.scene.hit_regions.0.iter().enumerate()
            .find_map(|(i, r)| (r.surface == Some(zoom_pop.id)).then(|| zoom_built.scene.hit_regions.visible_part(i)))
            .expect("zoom popover bounds");
        assert!(zoom_rect.x >= expected_usable.x - 0.5 && zoom_rect.y >= expected_usable.y - 0.5
            && zoom_rect.max_x() <= expected_usable.max_x() + 0.5 && zoom_rect.max_y() <= expected_usable.max_y() + 0.5,
            "zoom popover must stay inside independent usable rect: {zoom_rect:?} vs {expected_usable:?}");
        let zoom_center = [zoom_rect.x + zoom_rect.width * 0.5, zoom_rect.y + zoom_rect.height * 0.5];
        let zoom_binding = *host.latest_layout().scroll_bindings.iter()
            .find_map(|(_, b)| (b.viewport_rect.intersect(zoom_rect) == b.viewport_rect && b.max_scroll_y > 20.0).then_some(b))
            .expect("Zoom popover must have a scrollable binding with >20 px overflow");
        let overscan_row = host.latest_layout().hits.iter()
            .filter_map(|(r, h)| matches!(host.latest_layout().parts.workspace(*h), Some(crate::workspace::WorkspacePart::ZoomItem(_)))
                .then_some(*r))
            .find(|r| r.y >= zoom_binding.viewport_rect.max_y() - 0.5 && r.y < zoom_binding.viewport_rect.max_y() + 20.0)
            .expect("out.hit must retain overscan row hit just below Zoom viewport");
        let small_scroll = host.scroll_event(zoom_center, [0.0, 20.0], 405_000_000);
        assert!(small_scroll.consumed && !small_scroll.needs_rebuild,
            "20 px scroll below 44 px threshold must scroll without rebuilding");
        let sampled_offsets: Arc<[ctk::PresentedScroll]> = host.direct_scroll_targets().into_iter()
            .map(|t| ctk::PresentedScroll { key: t.key, offset_y: t.offset_y, coasting: false }).collect::<Vec<_>>().into();
        assert!(host.ack_presented_scrolls(3, sampled_offsets));
        let exposed_y = ((overscan_row.y - 20.0) + (overscan_row.max_y() - 20.0).min(zoom_binding.viewport_rect.max_y())) * 0.5;
        let exposed_pt = [overscan_row.x + overscan_row.width * 0.5, exposed_y];
        let _ = host.pointer_event(layer_ui::ContactPhase::Down, layer_ui::PointerButton::Primary, exposed_pt, resized, 406_000_000);
        let small_tap = host.pointer_event(layer_ui::ContactPhase::Up, layer_ui::PointerButton::Primary, exposed_pt, resized, 407_000_000);
        assert!(small_tap.ui_actions().next().is_some(),
            "tapping a Zoom row exposed by a 20 px scroll before rebuild must still activate it");
        if host.mounted_popover_scope().is_none() {
            host.pointer_event(layer_ui::ContactPhase::Down, layer_ui::PointerButton::Primary, zc, resized, 408_000_000);
            host.pointer_event(layer_ui::ContactPhase::Up, layer_ui::PointerButton::Primary, zc, resized, 409_000_000);
            let _ = host.build_scene(resized, 1.0, Some(true), 409_500_000);
            host.record_submitted_scene(4);
            let _ = host.ack_scene_presented_retaining(4, 4);
        }
        let rev_out = host.key_event(&shift_tab, 410_000_000);
        assert!(rev_out.consumed, "Shift+Tab inside Zoom must focus and reveal the last control");
        let _ = host.build_scene(resized, 1.0, Some(true), 420_000_000);
        host.record_submitted_scene(5);
        let _ = host.ack_scene_presented_retaining(5, 5);
        let last_zoom_btn_idx = snap.zoom_menu.as_deref().unwrap().buttons.len() - 1;
        let last_zoom_hit = host.latest_layout().hits.iter().find_map(|(r, h)| {
            (host.latest_layout().parts.workspace(*h) == Some(crate::workspace::WorkspacePart::ZoomButton(last_zoom_btn_idx))).then_some(*r)
        }).expect("last Zoom button must be visible after focus reveal");
        assert!(last_zoom_hit.max_y() <= zoom_rect.max_y() + 0.5 && last_zoom_hit.y >= zoom_rect.y - 0.5,
            "revealed last Zoom button must fit inside zoom outline: {last_zoom_hit:?} vs {zoom_rect:?}");
        let activated_zoom = host.key_event(&enter, 430_000_000);
        let expected_zoom_btn = snap.zoom_menu.as_deref().unwrap().buttons[last_zoom_btn_idx].id;
        assert!(activated_zoom.ui_actions().any(|a| *a == UiAction::Invoke { command: expected_zoom_btn }),
            "activating revealed last Zoom button must invoke {expected_zoom_btn:?}: {:?}",
            activated_zoom.ui_actions().collect::<Vec<_>>());
        let _ = host.dismiss_transient(None);

        let mut ps = UiSession::blank_localized(
            TestRenderer, [900, 680], Platform::Gtk, Localizer::shared(UiLanguage::English),
        ).unwrap();
        let pwlayout = layer_ui::WorkspacePreset::Painter.layout(Platform::Gtk);
        let pwcap = layer_ui::WorkspaceCapture::from_template(&pwlayout).unwrap();
        ps.adopt_workspace(layer_ui::PreparedWorkspace::new(pwcap).unwrap()).unwrap();
        let _ = ps.finish_workspace_startup();
        ps.set_viewport(resized, [900, 680]).unwrap();
        ps.set_host_attention(true);
        let mut phost = WorkspaceHost::with_platform(Platform::Gtk);
        phost.set_accessibility_active(true);
        chrome.insets.keyboard.bottom = 420.0;
        let expected_usable = Rect::new(16.0, 24.0, 868.0, 236.0);
        phost.set_window_chrome(chrome);
        let mut psnap = Arc::new(snapshot_of(&mut ps));
        phost.update_snapshot(psnap.clone(), 1);
        let _ = phost.build_scene(resized, 1.0, Some(true), 60);
        let (more_id, _) = a11y_bounds(&mut phost, "settings-bar-more").expect("settings bar More");
        let _ = phost.apply_accessibility_action(
            accesskit::ActionRequest { action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: more_id, data: None },
            65,
        );
        let _ = phost.build_scene(resized, 1.0, Some(true), 66);
        let ed_built = phost.build_scene(resized, 1.0, Some(true), 400_000_000);
        let ed_pop = ed_built.scene.hit_regions.popover().expect("settings bar editor");
        let ed_rect = ed_built.scene.hit_regions.surface_bounds(ed_pop.id).expect("settings bar editor bounds");
        assert!(ed_rect.x >= expected_usable.x - 0.5 && ed_rect.y >= expected_usable.y - 0.5
            && ed_rect.max_x() <= expected_usable.max_x() + 0.5 && ed_rect.max_y() <= expected_usable.max_y() + 0.5,
            "settings bar editor must stay inside independent usable rect: {ed_rect:?} vs {expected_usable:?}");
        for (_, node) in phost.build_accessibility_tree().nodes {
            if node.author_id().is_some_and(|id| id.starts_with("settings-bar-") && id != "settings-bar" && id != "settings-bar-more")
                && let Some(b) = node.bounds()
            {
                assert!(b.y0 as f32 >= ed_rect.y - 0.5 && b.y1 as f32 <= ed_rect.max_y() + 0.5,
                    "settings editor child {:?} must stay inside editor outline above keyboard: {b:?} vs {ed_rect:?}",
                    node.author_id());
            }
        }
        assert!(phost.key_event(&shift_tab, 410_000_000).consumed);
        let _ = phost.build_scene(resized, 1.0, Some(true), 420_000_000);
        let ed_scroll_y = phost.latest_layout().scroll_bindings.iter()
            .map(|(_, b)| b.built_offset_y)
            .max_by(f32::total_cmp)
            .unwrap_or(0.0);
        assert!(ed_scroll_y > 0.5, "Settings editor must actually overflow and scroll to positive offset on Shift+Tab: {ed_scroll_y}");
        let ed_sb = phost.latest_layout().hits.iter().find_map(|(_, h)| {
            phost.latest_layout().parts.with_panel(*h, |_, p| match p {
                PanelPart::Scrollbar { track, .. } => Some(*track),
                _ => None,
            }).flatten()
        }).expect("Settings editor overflow must paint its scrollbar inside the popup");
        assert!(ed_sb.band().x >= ed_rect.x - 0.5 && ed_sb.band().max_x() <= ed_rect.max_x() + 0.5,
            "Settings editor scrollbar must sit inside placed popup, not at window edge: {:?} vs {ed_rect:?}", ed_sb.band());
        let last_id = psnap.bar_view(CanvasBarSlot::Settings).unwrap().entries.iter().rfind(|e| e.item.is_some()).unwrap().id.clone();
        let (_, last_ed_bounds) = a11y_bounds(&mut phost, &format!("settings-bar-grip-{last_id}"))
            .expect("the last Settings editor control must be revealed inside the viewport");
        assert!(last_ed_bounds.y >= ed_rect.y - 0.5 && last_ed_bounds.y + last_ed_bounds.height <= ed_rect.max_y() + 0.5,
            "revealed last Settings editor control must fit inside outline: {last_ed_bounds:?} vs {ed_rect:?}");
        let _ = phost.dismiss_transient(None);
        let _ = phost.build_scene(resized, 1.0, Some(true), 600_000_000);

        let mut tight_chrome = chrome;
        tight_chrome.insets.keyboard.bottom = 520.0;
        let tight_usable = Rect::new(16.0, 24.0, 868.0, 136.0);
        phost.set_window_chrome(tight_chrome);
        let mut rev = 700_000_000u64;
        sync_sketch(&mut ps, &mut phost, &mut psnap, &mut rev, resized, [
            UiAction::Invoke { command: layer_ui::CommandId::Crop },
        ]);
        let (cmd_more_id, _) = a11y_bounds(&mut phost, "canvas-bar-more").expect("command bar More");
        let _ = phost.apply_accessibility_action(
            accesskit::ActionRequest { action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: cmd_more_id, data: None },
            rev + 1,
        );
        let _ = phost.build_scene(resized, 1.0, Some(true), rev + 2);
        let label = layer_ui::CanvasBarEditorGroup::CropSize.label(ps.localization());
        let size_item = phost.build_accessibility_tree().nodes.into_iter()
            .find(|(_, n)| n.role() == accesskit::Role::MenuItem && n.label() == Some(label.as_ref()))
            .expect("Size menu item").0;
        let _ = phost.apply_accessibility_action(
            accesskit::ActionRequest { action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: size_item, data: None },
            rev + 3,
        );
        let _ = phost.build_scene(resized, 1.0, Some(true), rev + 4);
        let cmd_built = phost.build_scene(resized, 1.0, Some(true), rev + 400_000_000);
        let cmd_pop = cmd_built.scene.hit_regions.popover().expect("command group editor");
        let cmd_rect = cmd_built.scene.hit_regions.surface_bounds(cmd_pop.id).expect("command group editor bounds");
        assert!(cmd_rect.x >= tight_usable.x - 0.5 && cmd_rect.y >= tight_usable.y - 0.5
            && cmd_rect.max_x() <= tight_usable.max_x() + 0.5 && cmd_rect.max_y() <= tight_usable.max_y() + 0.5,
            "command group editor must stay inside independent tight usable rect: {cmd_rect:?} vs {tight_usable:?}");
        assert!(phost.key_event(&shift_tab, rev + 410_000_000).consumed);
        let _ = phost.build_scene(resized, 1.0, Some(true), rev + 420_000_000);
        let cmd_scroll_y = phost.latest_layout().scroll_bindings.iter()
            .map(|(_, b)| b.built_offset_y)
            .max_by(f32::total_cmp)
            .unwrap_or(0.0);
        assert!(cmd_scroll_y > 0.5, "Crop Size editor must actually overflow and scroll to positive offset under tight viewport: {cmd_scroll_y}");
        let cmd_sb = phost.latest_layout().hits.iter().find_map(|(_, h)| {
            phost.latest_layout().parts.with_panel(*h, |_, p| match p {
                PanelPart::Scrollbar { track, .. } => Some(*track),
                _ => None,
            }).flatten()
        }).expect("Crop Size overflow must paint its scrollbar inside the popup");
        assert!(cmd_sb.band().x >= cmd_rect.x - 0.5 && cmd_sb.band().max_x() <= cmd_rect.max_x() + 0.5,
            "Crop Size scrollbar must sit inside placed popup, not at window edge: {:?} vs {cmd_rect:?}", cmd_sb.band());
        let focused_cmd = phost.focused_a11y_node().expect("focused last control in command group editor");
        let cmd_tree = phost.build_accessibility_tree();
        let (_, last_cmd_node) = cmd_tree.nodes.iter().find(|(id, _)| *id == focused_cmd)
            .expect("last command group control node");
        assert_eq!(last_cmd_node.author_id(), Some("tool-setting-crop_height"),
            "last enabled control in Crop Size must be crop_height");
        let last_cmd_bounds = last_cmd_node.bounds().expect("last command group control bounds");
        assert!(last_cmd_bounds.y0 as f32 >= cmd_rect.y - 0.5 && last_cmd_bounds.y1 as f32 <= cmd_rect.max_y() + 0.5,
            "revealed last command group control must fit inside outline: {last_cmd_bounds:?} vs {cmd_rect:?}");
        assert!(phost.key_event(&enter, rev + 430_000_000).consumed);
        assert!(phost.ime_state().enabled, "activating revealed crop_height must open inline numeric editing");
        for (i, ch) in "320".chars().enumerate() {
            let _ = phost.key_event(&key_press(ch as u32, &ch.to_string()), rev + 440_000_000 + i as u64);
        }
        let committed_cmd = phost.key_event(&enter, rev + 450_000_000);
        assert!(committed_cmd.ui_actions().any(|a| matches!(a,
            UiAction::Control { input: layer_ui::ControlInput::Activate { action, .. } }
                if matches!(action.as_ref(), UiAction::SetToolSetting { id, value } if id == "crop_height" && (*value - 320.0).abs() < 0.5))),
            "committing revealed crop_height must set crop_height to 320: {:?}",
            committed_cmd.ui_actions().collect::<Vec<_>>());
    }

    #[test]
    fn mounted_bar_editors_and_zoom_animate_entrance_and_exit_with_blur_and_drop_hits_on_close() {
        let vp = [1280., 800.];
        let mut s = UiSession::blank_localized(
            TestRenderer, [1280, 800], Platform::Gtk, Localizer::shared(UiLanguage::English),
        ).unwrap();
        let wlayout = layer_ui::WorkspacePreset::Painter.layout(Platform::Gtk);
        let wcap = layer_ui::WorkspaceCapture::from_template(&wlayout).unwrap();
        s.adopt_workspace(layer_ui::PreparedWorkspace::new(wcap).unwrap()).unwrap();
        let _ = s.finish_workspace_startup();
        s.set_viewport(vp, [1280, 800]).unwrap();
        s.set_host_attention(true);

        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_accessibility_active(true);
        let snap = Arc::new(snapshot_of(&mut s));
        host.update_snapshot(snap, 1);
        let _ = host.build_scene(vp, 1.0, Some(true), 1_000_000_000);
        let (_, bar_laid) = a11y_bounds(&mut host, "settings-bar").expect("settings bar");

        let popover_fade = |scene: &ctk_scene::SceneTransaction| {
            scene.display_list.commands.iter().rev().find_map(|cmd| match cmd {
                ctk_scene::DrawCmd::Popover { transform, effect, glass: Some(ctk_scene::GlassMode::ElevatedBlur), .. } => {
                    Some((*transform, scene.effects.effective_opacity(*effect), scene.transforms.world_scale(*transform)[0]))
                }
                _ => None,
            })
        };
        let check_fade = |host: &mut WorkspaceHost, name: &str, open: &dyn Fn(&mut WorkspaceHost, u64)| {
            let t0 = 2_000_000_000u64;
            open(host, t0);
            let _ = host.build_scene(vp, 1.0, Some(true), t0);
            let mid_in = host.build_scene(vp, 1.0, Some(true), t0 + 50_000_000);
            assert!(mid_in.scene.hit_regions.popover().is_some(), "{name} hits active during entrance");
            let (pop_tx, in_op, in_sc) = popover_fade(&mid_in.scene).unwrap_or_else(|| panic!("{name} mid-entrance popover"));
            assert!(in_op > 0.0 && in_op < 1.0 && in_sc > 0.95 && in_sc < 1.0, "{name} entrance fade: op={in_op} sc={in_sc}");
            if name == "settings-bar-more" {
                let bar_tx = mid_in.scene.display_list.commands.iter().find_map(|cmd| match cmd {
                    ctk_scene::DrawCmd::GlassPanel { rect, transform, .. }
                    | ctk_scene::DrawCmd::GlassPath { rect, transform, .. } if *rect == bar_laid => Some(*transform),
                    _ => None,
                }).expect("settings bar glass transform");
                assert_ne!(bar_tx, pop_tx, "settings bar and More editor must not share a TransformId");
                assert_eq!(mid_in.scene.transforms.world_scale(bar_tx), [1.0, 1.0], "More entrance must not scale the settings bar");
                let pop_off = mid_in.scene.transforms.world_offset(pop_tx);
                assert!(pop_off[0] > 1.0 && pop_off[1] > 1.0, "More entrance must scale around its opener pivot, got {pop_off:?}");
            }

            let settled = host.build_scene(vp, 1.0, Some(true), t0 + 300_000_000);
            assert_eq!(popover_fade(&settled.scene).map(|(_, op, sc)| (op, sc)), Some((1.0, 1.0)), "{name} settles opaque");

            let t_close = t0 + 400_000_000;
            let _ = host.dismiss_transient(None);
            let _ = host.build_scene(vp, 1.0, Some(true), t_close);
            let mid_out = host.build_scene(vp, 1.0, Some(true), t_close + 40_000_000);
            assert!(mid_out.scene.hit_regions.popover().is_none(), "{name} must drop hits immediately on close");
            let (_, out_op, _) = popover_fade(&mid_out.scene).unwrap_or_else(|| panic!("{name} mid-exit popover"));
            assert!(out_op > 0.0 && out_op < 1.0, "{name} mid-exit opacity {out_op}");

            let done = host.build_scene(vp, 1.0, Some(true), t_close + 250_000_000);
            assert!(popover_fade(&done.scene).is_none(), "{name} clears after exit");
        };
        let (more_id, _) = a11y_bounds(&mut host, "settings-bar-more").expect("settings bar More");
        check_fade(&mut host, "settings-bar-more", &|host, t0| {
            let _ = host.apply_accessibility_action(
                accesskit::ActionRequest { action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: more_id, data: None },
                t0,
            );
        });

        let _ = s.dispatch(UiAction::Customize {
            action: CustomizationAction::SetSettingsBarPosition { position: layer_ui::SettingsBarPosition::TopRight },
        }).unwrap();
        let moved_snap = Arc::new(snapshot_of(&mut s));
        host.update_snapshot(moved_snap, 2);
        let t_slide = 3_000_000_000u64;
        let _ = host.build_scene(vp, 1.0, Some(true), t_slide);
        let (_, moved_bar_laid) = a11y_bounds(&mut host, "settings-bar").expect("moved settings bar");
        let t_open = t_slide + 30_000_000;
        let _ = host.apply_accessibility_action(
            accesskit::ActionRequest { action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: more_id, data: None },
            t_open,
        );
        let _ = host.build_scene(vp, 1.0, Some(true), t_open);
        let mid_moved = host.build_scene(vp, 1.0, Some(true), t_open + 50_000_000);
        let (bar_tx, _) = mid_moved.scene.display_list.commands.iter().find_map(|cmd| match cmd {
            ctk_scene::DrawCmd::GlassPanel { rect, transform, .. }
            | ctk_scene::DrawCmd::GlassPath { rect, transform, .. }
                if (rect.width - moved_bar_laid.width).abs() < 1.0 && (rect.height - moved_bar_laid.height).abs() < 1.0 =>
            {
                Some((*transform, cmd.world_bounds(&mid_moved.scene.transforms)))
            }
            _ => None,
        }).expect("sliding settings bar glass");
        let (pop_tx, pop_world) = mid_moved.scene.display_list.commands.iter().rev().find_map(|cmd| match cmd {
            ctk_scene::DrawCmd::Popover { transform, glass: Some(ctk_scene::GlassMode::ElevatedBlur), .. } => {
                Some((*transform, cmd.world_bounds(&mid_moved.scene.transforms)))
            }
            _ => None,
        }).expect("sliding More popover");
        let bar_off = mid_moved.scene.transforms.world_offset(bar_tx);
        assert!(bar_off[0].abs() > 20.0 || bar_off[1].abs() > 20.0, "settings bar must be mid-slide: {bar_off:?}");
        assert_ne!(bar_tx, pop_tx, "sliding bar and More popover must have distinct transforms");
        assert_eq!(mid_moved.scene.transforms.world_scale(bar_tx), [1.0, 1.0], "sliding bar keeps unit scale");
        let pop_sc = mid_moved.scene.transforms.world_scale(pop_tx)[0];
        assert!(pop_sc > 0.95 && pop_sc < 1.0, "sliding More popover animates entrance scale: {pop_sc}");
        let transient = mid_moved.scene.hit_regions.popover().expect("sliding More transient receipt");
        let transient_bounds = mid_moved.scene.hit_regions.surface_bounds(transient.id).expect("sliding More bounds");
        for (a, b) in pop_world.to_array().into_iter().zip(transient_bounds.to_array()) {
            assert!((a - b).abs() < 0.5, "sliding More draw bounds {pop_world:?} must match transient {transient_bounds:?}");
        }
        let center = [pop_world.x + pop_world.width * 0.5, pop_world.y + pop_world.height * 0.5];
        let [hit] = host.hit_probe(&[center]).try_into().unwrap();
        assert!(
            hit.as_deref().is_some_and(|h| h.starts_with("Panel(SettingsBar")),
            "pressing translated+entering More popover must hit it: {hit:?} at {center:?}",
        );
        let settled_moved = host.build_scene(vp, 1.0, Some(true), t_open + 350_000_000);
        let (_, pop_settled) = settled_moved.scene.display_list.commands.iter().rev().find_map(|cmd| match cmd {
            ctk_scene::DrawCmd::Popover { transform, glass: Some(ctk_scene::GlassMode::ElevatedBlur), .. } => {
                Some((*transform, cmd.world_bounds(&settled_moved.scene.transforms)))
            }
            _ => None,
        }).expect("settled More popover after slide");
        let mid_above = pop_world.y < moved_bar_laid.y + bar_off[1];
        let end_above = pop_settled.y < moved_bar_laid.y;
        assert_eq!(mid_above, end_above, "More popover keeps its placed side and translates with the bar across slide: mid={pop_world:?} settled={pop_settled:?}");
        let mid_delta_y = (pop_world.y - pop_settled.y - bar_off[1]).abs();
        assert!(mid_delta_y < 16.0, "More popover follows bar translation during slide: mid={pop_world:?} settled={pop_settled:?} bar_off={bar_off:?}");

        let mut zs = UiSession::blank_localized(
            TestRenderer, [1280, 800], Platform::Gtk, Localizer::shared(UiLanguage::English),
        ).unwrap();
        let zlayout = layer_ui::WorkspacePreset::Illustrator.layout(Platform::Gtk);
        let zcap = layer_ui::WorkspaceCapture::from_template(&zlayout).unwrap();
        zs.adopt_workspace(layer_ui::PreparedWorkspace::new(zcap).unwrap()).unwrap();
        let _ = zs.finish_workspace_startup();
        zs.set_viewport(vp, [1280, 800]).unwrap();
        zs.set_host_attention(true);
        let mut zhost = WorkspaceHost::with_platform(Platform::Gtk);
        zhost.set_accessibility_active(true);
        let zsnap = Arc::new(snapshot_of(&mut zs));
        zhost.update_snapshot(Arc::clone(&zsnap), 1);
        let _ = zhost.build_scene(vp, 1.0, Some(true), 1_000_000_000);
        let zr = zhost.target_rect(crate::TargetQuery::CanvasViewInfo).expect("zoom pill");
        let zc = [zr.x + zr.width * 0.5, zr.y + zr.height * 0.5];
        check_fade(&mut zhost, "zoom", &|host, t0| {
            host.pointer_event(layer_ui::ContactPhase::Down, layer_ui::PointerButton::Primary, zc, vp, t0);
            host.pointer_event(layer_ui::ContactPhase::Up, layer_ui::PointerButton::Primary, zc, vp, t0 + 1);
        });
    }

    #[test]
    fn mounted_bar_editor_and_zoom_entrance_transforms_hits_sliders_outline_and_a11y() {
        let vp = [1280., 800.];
        let mut zs = UiSession::blank_localized(
            TestRenderer, [1280, 800], Platform::Gtk, Localizer::shared(UiLanguage::English),
        ).unwrap();
        let zlayout = layer_ui::WorkspacePreset::Illustrator.layout(Platform::Gtk);
        let zcap = layer_ui::WorkspaceCapture::from_template(&zlayout).unwrap();
        zs.adopt_workspace(layer_ui::PreparedWorkspace::new(zcap).unwrap()).unwrap();
        let _ = zs.finish_workspace_startup();
        zs.set_viewport(vp, [1280, 800]).unwrap();
        zs.set_host_attention(true);
        let mut zhost = WorkspaceHost::with_platform(Platform::Gtk);
        zhost.set_accessibility_active(true);
        let zsnap = Arc::new(snapshot_of(&mut zs));
        zhost.update_snapshot(Arc::clone(&zsnap), 1);
        let _ = zhost.build_scene(vp, 1.0, Some(true), 1_000_000_000);
        let zr = zhost.target_rect(crate::TargetQuery::CanvasViewInfo).expect("zoom pill");
        let zc = [zr.x + zr.width * 0.5, zr.y + zr.height * 0.5];
        zhost.pointer_event(layer_ui::ContactPhase::Down, layer_ui::PointerButton::Primary, zc, vp, 2_000_000_000);
        zhost.pointer_event(layer_ui::ContactPhase::Up, layer_ui::PointerButton::Primary, zc, vp, 2_000_000_001);

        let enter_t = 2_000_000_010;
        let enter_scene = zhost.build_scene(vp, 1.0, Some(true), enter_t);
        let painted_popover = enter_scene.scene.display_list.commands.iter().rev().find_map(|c| match c {
            ctk_scene::DrawCmd::Popover { outline, transform, .. } => {
                Some(enter_scene.scene.transforms.transform_rect(*transform, outline.bounds()))
            }
            _ => None,
        }).expect("painted Zoom popover during entrance");
        let enter_transient = enter_scene.scene.hit_regions.popover().expect("Zoom transient during entrance");
        let enter_bounds = enter_scene.scene.hit_regions.surface_bounds(enter_transient.id).expect("Zoom bounds during entrance");
        let opener_hit = enter_scene.scene.hit_regions.hit_test(zc).expect("Zoom opener hit");
        assert!(opener_hit.steer.is_some_and(|k| enter_transient.steered_by.contains(k)), "Zoom opener steers Zoom during entrance");
        assert_eq!(opener_hit.rect, zr, "Zoom opener stays fixed during entrance");
        assert!((enter_bounds.y - painted_popover.y).abs() < 0.75
            && (enter_bounds.height - painted_popover.height).abs() < 0.75,
            "Zoom outline must follow surface transform during entrance: {:?} vs {:?}",
            enter_bounds, painted_popover);

        let first_enter_a11y = zhost.build_accessibility_tree().nodes.into_iter().find_map(|(_, n)| {
            (n.role() == accesskit::Role::MenuItem && n.author_id().is_some_and(|id| id.starts_with("zoom-menu-")))
                .then(|| n.bounds().unwrap())
        }).expect("first Zoom item a11y bounds during entrance");
        let first_enter_hit = zhost.latest_layout().hits.iter().find_map(|(r, h)| {
            matches!(zhost.latest_layout().parts.workspace(*h), Some(crate::workspace::WorkspacePart::ZoomItem(0))).then_some(*r)
        }).expect("first Zoom item hit during entrance");
        assert!((first_enter_a11y.y0 as f32 - first_enter_hit.y).abs() < 0.75
            && (first_enter_a11y.y1 as f32 - first_enter_hit.max_y()).abs() < 0.75,
            "Zoom a11y bounds must match transformed hit during entrance: {first_enter_a11y:?} vs {first_enter_hit:?}");

        let settled_scene = zhost.build_scene(vp, 1.0, Some(true), 2_400_000_000);
        let settled_transient = settled_scene.scene.hit_regions.popover().expect("settled Zoom transient");
        let settled_bounds = settled_scene.scene.hit_regions.surface_bounds(settled_transient.id).expect("settled Zoom bounds");
        let first_settled_hit = zhost.latest_layout().hits.iter().find_map(|(r, h)| {
            matches!(zhost.latest_layout().parts.workspace(*h), Some(crate::workspace::WorkspacePart::ZoomItem(0))).then_some(*r)
        }).expect("settled first Zoom item hit");
        assert!((first_enter_hit.y - first_settled_hit.y).abs() > 4.0,
            "entrance scale must noticeably shift top Zoom item relative to settled rect: {first_enter_hit:?} vs {first_settled_hit:?}");
        assert!((enter_bounds.height - settled_bounds.height).abs() > 4.0);

        zhost.dismiss_transient(Some(settled_transient.id.value));
        let _ = zhost.build_scene(vp, 1.0, Some(true), 2_800_000_000);
        zhost.pointer_event(layer_ui::ContactPhase::Down, layer_ui::PointerButton::Primary, zc, vp, 3_000_000_000);
        zhost.pointer_event(layer_ui::ContactPhase::Up, layer_ui::PointerButton::Primary, zc, vp, 3_000_000_001);
        let _ = zhost.build_scene(vp, 1.0, Some(true), 3_000_000_010);
        let boundary_pt = [first_enter_hit.x + first_enter_hit.width * 0.5, first_settled_hit.y + 1.0];
        assert!(!first_enter_hit.contains(boundary_pt) || first_enter_hit.y < first_settled_hit.y);
        let target_pt = if first_enter_hit.y > first_settled_hit.y {
            [first_enter_hit.x + first_enter_hit.width * 0.5, first_enter_hit.max_y() - 1.0]
        } else {
            [first_enter_hit.x + first_enter_hit.width * 0.5, first_enter_hit.y + 1.0]
        };
        assert!(first_enter_hit.contains(target_pt) && !first_settled_hit.contains(target_pt),
            "target point {target_pt:?} must lie strictly inside transformed row 0 ({first_enter_hit:?}) and outside settled row 0 ({first_settled_hit:?})");
        zhost.pointer_event(layer_ui::ContactPhase::Down, layer_ui::PointerButton::Primary, target_pt, vp, 3_000_000_020);
        let up = zhost.pointer_event(layer_ui::ContactPhase::Up, layer_ui::PointerButton::Primary, target_pt, vp, 3_000_000_021);
        let expected_action = zsnap.zoom_menu.as_deref()
            .and_then(|m| m.menu.sections.iter().flatten().next())
            .and_then(|item| item.action.clone())
            .expect("first Zoom item action");
        assert!(up.ui_actions().any(|a| *a == expected_action),
            "pressing inside transformed row 0 during entrance must invoke row 0's action ({expected_action:?}), not adjacent row: {:?}",
            up.ui_actions().collect::<Vec<_>>());
    }

    #[test]
    fn mounted_bar_editors_contain_tab_suppress_back_scrub_and_restore_more_opener() {
        let vp = [1280., 800.];
        let mut s = UiSession::blank_localized(
            TestRenderer, [1280, 800], Platform::Gtk, Localizer::shared(UiLanguage::English),
        ).unwrap();
        let wlayout = layer_ui::WorkspacePreset::Painter.layout(Platform::Gtk);
        let wcap = layer_ui::WorkspaceCapture::from_template(&wlayout).unwrap();
        s.adopt_workspace(layer_ui::PreparedWorkspace::new(wcap).unwrap()).unwrap();
        let _ = s.finish_workspace_startup();
        s.set_viewport(vp, [1280, 800]).unwrap();
        s.set_host_attention(true);

        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_accessibility_active(true);
        let mut snap = Arc::new(snapshot_of(&mut s));
        host.update_snapshot(snap.clone(), 1);
        let _ = host.build_scene(vp, 1.0, Some(true), 10);

        let tab = ctk::KeyPress { keysym: ctk::text_edit::KEYSYM_TAB, utf8: String::new(), modifiers: ctk::KeyModifiers::default() };
        let shift_tab = ctk::KeyPress {
            keysym: ctk::text_edit::KEYSYM_TAB,
            utf8: String::new(),
            modifiers: ctk::KeyModifiers { shift: true, ..Default::default() },
        };
        let (more_id, _) = a11y_bounds(&mut host, "settings-bar-more").expect("settings bar More");
        let _ = host.apply_accessibility_action(
            accesskit::ActionRequest { action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: more_id, data: None },
            20,
        );
        let _ = host.build_scene(vp, 1.0, Some(true), 21);
        let editor_scope = host.mounted_popover_scope().expect("settings bar editor scope");
        let scope_nodes: std::collections::HashSet<_> = host.focus_entries().iter()
            .filter(|e| e.scope == editor_scope)
            .map(|e| e.node)
            .collect();
        assert!(scope_nodes.len() >= 2, "editor registers focusable controls in its own scope");
        for step in 0..(scope_nodes.len() + 2) {
            let out = host.key_event(&tab, 30 + step as u64);
            assert!(out.consumed);
            let focused = host.focused_a11y_node().expect("focused control inside editor");
            assert!(scope_nodes.contains(&focused), "Tab must stay within mounted editor, left to {focused:?}");
        }
        for step in 0..3 {
            let out = host.key_event(&shift_tab, 50 + step as u64);
            assert!(out.consumed);
            let focused = host.focused_a11y_node().expect("reverse-focused control inside editor");
            assert!(scope_nodes.contains(&focused), "Shift+Tab must stay within mounted editor, left to {focused:?}");
        }
        assert!(!host.handle_back_gesture(crate::BackGesture::Started, 60).consumed, "predictive Back must not start gallery scrub while editor is open");
        assert!(!host.handle_back_gesture(crate::BackGesture::Progress(0.4), 61).consumed);
        let committed = host.handle_back_gesture(crate::BackGesture::Committed, 62);
        assert!(committed.consumed);
        assert_eq!(host.focused_a11y_node(), Some(more_id), "committed Back restores settings-bar-more focus");
        let _ = host.build_scene(vp, 1.0, Some(true), 63);
        assert!(host.mounted_popover_scope().is_none());

        let mut rev = 70u64;
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, [
            UiAction::Invoke { command: layer_ui::CommandId::Crop },
        ]);
        let (cmd_more_id, _) = a11y_bounds(&mut host, "canvas-bar-more").expect("command bar More");
        let _ = host.apply_accessibility_action(
            accesskit::ActionRequest { action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: cmd_more_id, data: None },
            rev + 1,
        );
        let _ = host.build_scene(vp, 1.0, Some(true), rev + 2);
        let label = layer_ui::CanvasBarEditorGroup::CropSize.label(s.localization());
        let tree = host.build_accessibility_tree();
        let (item_id, _) = tree.nodes.iter().find(|(_, n)| {
            n.role() == accesskit::Role::MenuItem && n.label() == Some(label.as_ref())
        }).expect("Size menu item in command bar More");
        let _ = host.apply_accessibility_action(
            accesskit::ActionRequest { action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: *item_id, data: None },
            rev + 3,
        );
        let _ = host.build_scene(vp, 1.0, Some(true), rev + 4);
        let cmd_scope = host.mounted_popover_scope().expect("command group editor scope");
        let cmd_nodes: std::collections::HashSet<_> = host.focus_entries().iter()
            .filter(|e| e.scope == cmd_scope)
            .map(|e| e.node)
            .collect();
        assert!(cmd_nodes.len() >= 2, "command group editor registers focusable controls in its own scope");
        for step in 0..(cmd_nodes.len() + 2) {
            let out = host.key_event(&tab, rev + 5 + step as u64);
            assert!(out.consumed);
            let focused = host.focused_a11y_node().expect("focused control inside command editor");
            assert!(cmd_nodes.contains(&focused), "Tab must stay within command editor, left to {focused:?}");
        }
        assert!(host.key_event(&shift_tab, rev + 20).consumed);
        assert!(cmd_nodes.contains(&host.focused_a11y_node().unwrap()), "Shift+Tab must stay within command editor");
        rev += 30;
        let (field_id, _) = a11y_bounds(&mut host, "tool-setting-crop_width").expect("Crop Width numeric field");
        host.set_focused_a11y_node_keyboard(Some(field_id));
        let _ = host.key_event(&key_press(ctk::text_edit::KEYSYM_RETURN, ""), rev + 5);
        let _ = host.ime_event(&ctk::ImeEvent { preedit: Some("50".into()), ..Default::default() }, rev + 6);
        assert!(host.ime_state().composing, "active preedit inside command-group editor");
        assert!(!host.handle_back_gesture(crate::BackGesture::Started, rev + 7).consumed);
        let cancel_preedit = host.handle_back_gesture(crate::BackGesture::Committed, rev + 8);
        assert!(cancel_preedit.consumed);
        assert!(!host.ime_state().composing, "first committed Back cancels IME preedit");
        assert!(host.mounted_popover_scope().is_some(), "command-group editor stays open after cancelling preedit");
        let cancel_edit = host.handle_back_gesture(crate::BackGesture::Committed, rev + 9);
        assert!(cancel_edit.consumed);
        assert!(host.mounted_popover_scope().is_some(), "second committed Back exits inline numeric edit before closing editor");
        let back = host.handle_back_gesture(crate::BackGesture::Committed, rev + 10);
        assert!(back.consumed);
        assert_eq!(host.focused_a11y_node(), Some(cmd_more_id), "third committed Back closes editor and restores canvas-bar-more focus");

        let mut zs = UiSession::blank_localized(
            TestRenderer, [1280, 800], Platform::Gtk, Localizer::shared(UiLanguage::English),
        ).unwrap();
        let zlayout = layer_ui::WorkspacePreset::Illustrator.layout(Platform::Gtk);
        let zcap = layer_ui::WorkspaceCapture::from_template(&zlayout).unwrap();
        zs.adopt_workspace(layer_ui::PreparedWorkspace::new(zcap).unwrap()).unwrap();
        let _ = zs.finish_workspace_startup();
        zs.set_viewport(vp, [1280, 800]).unwrap();
        zs.set_host_attention(true);
        let mut zhost = WorkspaceHost::with_platform(Platform::Gtk);
        zhost.set_accessibility_active(true);
        let zsnap = Arc::new(snapshot_of(&mut zs));
        zhost.update_snapshot(Arc::clone(&zsnap), 1);
        let _ = zhost.build_scene(vp, 1.0, Some(true), 10);
        let zr = zhost.target_rect(crate::TargetQuery::CanvasViewInfo).expect("Zoom pill");
        let zc = [zr.x + zr.width * 0.5, zr.y + zr.height * 0.5];
        zhost.pointer_event(layer_ui::ContactPhase::Down, layer_ui::PointerButton::Primary, zc, vp, 20);
        zhost.pointer_event(layer_ui::ContactPhase::Up, layer_ui::PointerButton::Primary, zc, vp, 21);
        let _ = zhost.build_scene(vp, 1.0, Some(true), 22);
        let zoom_scope = zhost.mounted_popover_scope().expect("Zoom popover scope");
        let zoom_nodes: std::collections::HashSet<_> = zhost.focus_entries().iter()
            .filter(|e| e.scope == zoom_scope)
            .map(|e| e.node)
            .collect();
        assert!(zoom_nodes.len() >= 3, "Zoom registers enabled controls in its own focus scope: {}", zoom_nodes.len());
        let first_tab = zhost.key_event(&tab, 30);
        assert!(first_tab.consumed, "Tab inside Zoom must be consumed and not leak to global shortcuts");
        assert!(zoom_nodes.contains(&zhost.focused_a11y_node().unwrap()));
        assert!(zhost.key_event(&shift_tab, 31).consumed);
        assert!(zoom_nodes.contains(&zhost.focused_a11y_node().unwrap()));
        let back_to_first = zhost.key_event(&tab, 32);
        assert!(back_to_first.consumed);
        let activate = zhost.key_event(&key_press(ctk::text_edit::KEYSYM_RETURN, ""), 33);
        assert!(activate.consumed && activate.ui_actions().next().is_some(),
            "Enter on focused Zoom control must activate it");

        if zhost.mounted_popover_scope().is_none() {
            zhost.pointer_event(layer_ui::ContactPhase::Down, layer_ui::PointerButton::Primary, zc, vp, 34);
            zhost.pointer_event(layer_ui::ContactPhase::Up, layer_ui::PointerButton::Primary, zc, vp, 35);
            let _ = zhost.build_scene(vp, 1.0, Some(true), 400_000_000);
        }
        let ztree = zhost.build_accessibility_tree();
        let zoom_sliders: Vec<_> = ztree.nodes.iter()
            .filter(|(_, n)| n.role() == accesskit::Role::Slider && n.author_id().is_some_and(|id| id.starts_with("zoom-menu-")))
            .map(|(id, _)| *id)
            .collect();
        assert_eq!(zoom_sliders.len(), 2, "Zoom popover exposes Zoom and Rotation sliders");
        let right = key_press(ctk::text_edit::KEYSYM_RIGHT, "");
        zhost.set_focused_a11y_node_keyboard(Some(zoom_sliders[0]));
        let zoom_step = zhost.key_event(&right, 410_000_000);
        assert!(zoom_step.consumed && zoom_step.ui_actions().any(|a| matches!(a, UiAction::SetZoom { zoom } if *zoom > zsnap.camera.zoom)),
            "Right arrow on focused Zoom slider must emit SetZoom: {:?}", zoom_step.ui_actions().collect::<Vec<_>>());
        zhost.set_focused_a11y_node_keyboard(Some(zoom_sliders[1]));
        let rot_step = zhost.key_event(&right, 411_000_000);
        assert!(rot_step.consumed && rot_step.ui_actions().any(|a| matches!(a, UiAction::SetRotationFromSlider { rotation } if (*rotation - zsnap.camera.rotation).abs() > 1e-4)),
            "Right arrow on focused Rotation slider must emit SetRotationFromSlider: {:?}", rot_step.ui_actions().collect::<Vec<_>>());

        let dismissed = zhost.dismiss_transient(None);
        assert!(dismissed.needs_rebuild, "outside dismissal closes Zoom popover");
        let stale_key = zhost.key_event(&right, 412_000_000);
        assert!(!stale_key.consumed && stale_key.ui_actions().next().is_none(),
            "Right arrow in the same batch after dismissing Zoom must not mutate camera: {:?}",
            stale_key.ui_actions().collect::<Vec<_>>());
    }

    #[test]
    fn paint_oil_paint_command_bar_fits_full_labels_at_1000x700_and_keeps_1280x800_unchanged() {
        use layer_core::DefaultBrushPreset;
        use layer_ui::{CustomizationAction, Panel, Theme};

        layer_ui_kit::CapyTheme::install_ui_font();
        ctk::with_shared_measurer(|m| {
            m.fonts().wait_until_ready();
            m.sync_fonts();
        });
        let measure_run_text = |run: &ctk_scene::TextRun| {
            let style = ctk_scene::TextStyle::new(run.font_size)
                .with_weight(run.font_weight)
                .with_tabular_nums(run.tabular_nums);
            ctk::with_shared_measurer(|m| {
                m.measure(ctk_scene::TextMeasureRequest::new(run.text.as_ref(), style).with_max_lines(Some(1))).width
            })
        };

        for theme in [Theme::Light, Theme::Dark] {
            let mut s = UiSession::blank_localized(
                TestRenderer, [1000, 700], Platform::Gtk, Localizer::shared(UiLanguage::English),
            ).unwrap();
            let layout = layer_ui::WorkspacePreset::Illustrator.layout(Platform::Gtk);
            let cap = layer_ui::WorkspaceCapture::from_template(&layout).unwrap();
            s.adopt_workspace(layer_ui::PreparedWorkspace::new(cap).unwrap()).unwrap();
            let _ = s.finish_workspace_startup();
            s.set_viewport([1000.0, 700.0], [1000, 700]).unwrap();
            s.set_host_attention(true);

            let mut host = WorkspaceHost::with_platform(Platform::Gtk);
            let mut snap = Arc::new(snapshot_of(&mut s));
            let mut t_ns = 10_000_000u64;
            sync_sketch_at(
                &mut s,
                &mut host,
                &mut snap,
                &mut t_ns,
                [1000.0, 700.0],
                vec![
                    UiAction::SetTheme { theme: Some(theme) },
                    UiAction::Customize {
                        action: CustomizationAction::SetPanelVisible {
                            panel: Panel::ToolSettings,
                            visible: false,
                        },
                    },
                    UiAction::Customize {
                        action: CustomizationAction::SetPanelVisible {
                            panel: Panel::Sizes,
                            visible: false,
                        },
                    },
                    UiAction::SelectBrush { id: DefaultBrushPreset::HogFlat as u32 },
                ],
            );

            for (case, actions) in [
                ("default", Vec::new()),
                ("both-100", vec![
                    UiAction::SetToolSetting { id: "pull".into(), value: 1.0 },
                    UiAction::SetToolSetting { id: "charge".into(), value: 1.0 },
                ]),
            ] {
                sync_sketch_at(&mut s, &mut host, &mut snap, &mut t_ns, [1000.0, 700.0], actions);
                let built = host.build_scene([1000.0, 700.0], 1.0, Some(true), t_ns + 1_000_000);
                let runs: Vec<&ctk_scene::TextRun> = built.scene.display_list.commands.iter().filter_map(|cmd| match cmd {
                    ctk_scene::DrawCmd::TextRun(run) => Some(run),
                    _ => None,
                }).collect();
                for label in ["Color pickup", "Charge"] {
                    let run = runs.iter().copied().find(|r| r.text.as_ref() == label)
                        .unwrap_or_else(|| panic!("{theme:?} {case}: missing {label:?} text run"));
                    let measured = measure_run_text(run);
                    assert!(
                        run.rect.width >= measured,
                        "{theme:?} {case}: {label:?} truncated: rect.width={} < measured={measured}",
                        run.rect.width,
                    );
                }
            }

            s.set_viewport([1280.0, 800.0], [1280, 800]).unwrap();
            snap = Arc::new(snapshot_of(&mut s));
            sync_sketch_at(&mut s, &mut host, &mut snap, &mut t_ns, [1280.0, 800.0], Vec::new());
            let fit = snap.settings_bar_fit.as_ref().as_ref().expect("1280x800 settings_bar_fit");
            let widths: Vec<_> = fit.items.iter().map(|i| (i.id.as_str(), i.bounds.width)).collect();
            assert_eq!(widths, vec![("pull", 177.0), ("charge", 139.0)], "{theme:?}: 1280x800 natural widths unchanged");
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum ResetInputDevice { Mouse, Touch, Pen }

    fn preset_host_with<R: layer_render::CanvasRenderer>(
        renderer: R,
        doc: Option<layer_core::Document>,
        platform: Platform,
        preset: layer_ui::WorkspacePreset,
        viewport: [f32; 2],
    ) -> (UiSession<R>, WorkspaceHost, Arc<UiSnapshot>, u64) {
        let mut s = match doc {
            Some(d) => UiSession::new_localized(renderer, d, viewport.map(|v| v as u32), platform, Localizer::shared(UiLanguage::English)).unwrap(),
            None => UiSession::blank_localized(renderer, viewport.map(|v| v as u32), platform, Localizer::shared(UiLanguage::English)).unwrap(),
        };
        let layout = preset.layout(platform);
        let capture = layer_ui::WorkspaceCapture::from_template(&layout).unwrap();
        s.adopt_workspace(layer_ui::PreparedWorkspace::new(capture).unwrap()).unwrap();
        let _ = s.finish_workspace_startup();
        s.set_viewport(viewport, viewport.map(|v| v as u32)).unwrap();
        s.set_host_attention(true);
        let mut host = WorkspaceHost::with_platform(platform);
        host.set_accessibility_active(true);
        let all = UiChange { revision: s.state().revision, regions: regions::ALL, ..Default::default() };
        let snap = Arc::new(UiSnapshot::from_state(s.state(), all, 0).publish_session(&mut s, all, 0));
        host.update_snapshot(snap.clone(), 1);
        let _ = host.build_scene(viewport, 1.0, Some(true), 1);
        (s, host, snap, 10_000_000)
    }

    fn preset_host(
        platform: Platform,
        preset: layer_ui::WorkspacePreset,
        viewport: [f32; 2],
    ) -> (UiSession<TestRenderer>, WorkspaceHost, Arc<UiSnapshot>, u64) {
        preset_host_with(TestRenderer, None, platform, preset, viewport)
    }

    fn sync_host_at<R: layer_render::CanvasRenderer>(
        s: &mut UiSession<R>,
        host: &mut WorkspaceHost,
        snap: &mut Arc<UiSnapshot>,
        t_ns: &mut u64,
        vp: [f32; 2],
        actions: Vec<UiAction>,
    ) {
        for action in actions {
            *t_ns += 1_000_000;
            let mut change = s.dispatch(action).unwrap();
            for tick in 1..=3 {
                let frame = s.frame(*t_ns + tick, *t_ns + tick).unwrap();
                change.regions |= frame.regions;
            }
            *snap = Arc::new(snap.publish_session(s, change, *t_ns));
        }
        host.update_snapshot(snap.clone(), *t_ns);
        for _ in 0..4 {
            *t_ns += 1_000_000;
            let built = host.build_scene(vp, 1.0, Some(true), *t_ns);
            let mut follow = built.actions;
            if let Some(p) = s.canvas_bar_presentation().copied().filter(|p| p.layout.is_none() && p.suppressed) {
                follow.push(UiAction::RevealCanvasBar { context: p.context, hold: p.hold });
            }
            if follow.is_empty() { break; }
            for action in follow {
                *t_ns += 1_000_000;
                let mut change = s.dispatch(action).unwrap();
                for tick in 1..=3 {
                    let frame = s.frame(*t_ns + tick, *t_ns + tick).unwrap();
                    change.regions |= frame.regions;
                }
                *snap = Arc::new(snap.publish_session(s, change, *t_ns));
            }
            host.update_snapshot(snap.clone(), *t_ns);
        }
    }

    fn tap_once<R: layer_render::CanvasRenderer>(
        s: &mut UiSession<R>,
        host: &mut WorkspaceHost,
        snap: &mut Arc<UiSnapshot>,
        t_ns: &mut u64,
        vp: [f32; 2],
        device: ResetInputDevice,
        pos: [f32; 2],
    ) {
        let d_ns = *t_ns;
        let u_ns = d_ns + 10_000_000;
        let (down, up) = match device {
            ResetInputDevice::Mouse => (
                host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pos, vp, d_ns)),
                host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, pos, vp, u_ns)),
            ),
            ResetInputDevice::Touch => (
                host.touch_event(1, ContactPhase::Down, pos, vp, d_ns),
                host.touch_event(1, ContactPhase::Up, pos, vp, u_ns),
            ),
            ResetInputDevice::Pen => (
                host.pen_event_with_tool(0, ContactPhase::Down, pos, vp, d_ns),
                host.pen_event_with_tool(0, ContactPhase::Up, pos, vp, u_ns),
            ),
        };
        *t_ns = u_ns + 10_000_000;
        let actions: Vec<_> = down.into_ui_actions().chain(up.into_ui_actions()).collect();
        sync_host_at(s, host, snap, t_ns, vp, actions);
    }

    fn double_tap_at<R: layer_render::CanvasRenderer>(
        s: &mut UiSession<R>,
        host: &mut WorkspaceHost,
        snap: &mut Arc<UiSnapshot>,
        t_ns: &mut u64,
        vp: [f32; 2],
        device: ResetInputDevice,
        pos: [f32; 2],
    ) {
        *t_ns += 1_000_000_000;
        tap_once(s, host, snap, t_ns, vp, device, pos);
        *t_ns += 60_000_000;
        tap_once(s, host, snap, t_ns, vp, device, pos);
    }

    fn open_settings_drawer<R: layer_render::CanvasRenderer>(
        s: &mut UiSession<R>,
        host: &mut WorkspaceHost,
        snap: &mut Arc<UiSnapshot>,
        t_ns: &mut u64,
        vp: [f32; 2],
    ) {
        if a11y_bounds(host, "settings-bar-reset").is_some() { return; }
        let (_, more_r) = a11y_bounds(host, "settings-bar-more").expect("settings-bar-more button");
        *t_ns += 1_000_000_000;
        tap_once(s, host, snap, t_ns, vp, ResetInputDevice::Mouse, [more_r.x + more_r.width * 0.5, more_r.y + more_r.height * 0.5]);
        *t_ns += 600_000_000;
        let _ = host.build_scene(vp, 1.0, Some(true), *t_ns);
    }

    fn drawer_row_label_pos(host: &mut WorkspaceHost, entry_id: &str) -> [f32; 2] {
        let (_, eye_r) = a11y_bounds(host, &format!("settings-bar-eye-{entry_id}"))
            .unwrap_or_else(|| panic!("missing settings-bar-eye-{entry_id}"));
        [eye_r.max_x() + 24.0, eye_r.y + eye_r.height * 0.5]
    }

    fn find_slider_rect(host: &WorkspaceHost, in_popover: bool, id: &SliderId) -> Option<Rect> {
        let mut matches = host.latest_layout().hits.iter().filter_map(|(r, hit)| {
            host.latest_layout().parts.with_panel(*hit, |_, p| match p {
                PanelPart::Slider { id: sid, surface, .. } if sid == id => Some((*r, *surface)),
                _ => None,
            }).flatten()
        });
        if in_popover {
            matches.filter(|(_, s)| *s == crate::panels::SliderSurface::Track).last().map(|(r, _)| r)
        } else {
            matches.next().map(|(r, _)| r)
        }
    }

    fn find_range_rect(host: &WorkspaceHost, in_popover: bool) -> Option<Rect> {
        let mut matches = host.latest_layout().hits.iter().filter_map(|(r, hit)| {
            host.latest_layout().parts.with_panel(*hit, |_, p| match p {
                PanelPart::NumericRange { .. } => Some(*r),
                _ => None,
            }).flatten()
        });
        if in_popover { matches.last() } else { matches.next() }
    }

    fn find_levels_rect(host: &WorkspaceHost) -> Option<Rect> {
        host.latest_layout().hits.iter().find_map(|(r, hit)| {
            host.latest_layout().parts.with_panel(*hit, |_, p| match p {
                PanelPart::LevelsPlot { .. } => Some(*r),
                _ => None,
            }).flatten()
        })
    }

    fn setting_value<R: layer_render::CanvasRenderer>(s: &UiSession<R>, id: &str) -> f32 {
        s.state().tool_settings.iter().find(|f| f.id == id)
            .unwrap_or_else(|| panic!("missing tool setting {id}")).value
    }

    fn filter_prop_value(snap: &UiSnapshot, key: &str) -> layer_core::EffectValue {
        snap.bar_view(CanvasBarSlot::Settings).unwrap().entries.iter()
            .filter_map(|e| e.item.as_ref())
            .find_map(|i| match &i.option {
                ToolOption::Property { control, .. } if control.key == key => Some(control.value.clone()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing filter property {key}"))
    }

    #[test]
    fn settings_bar_and_drawer_double_tap_reset_table_across_desktop_and_phone() {
        let host_configs = [
            ("desktop-sketch", Platform::Gtk, layer_ui::WorkspacePreset::Painter, [1366.0, 900.0], false),
            ("desktop-paint", Platform::Gtk, layer_ui::WorkspacePreset::Illustrator, [1366.0, 900.0], false),
            ("desktop-photo", Platform::Gtk, layer_ui::WorkspacePreset::Photographer, [1366.0, 900.0], false),
            ("phone-portrait", Platform::Android, layer_ui::WorkspacePreset::Painter, [390.0, 844.0], true),
            ("phone-landscape", Platform::Android, layer_ui::WorkspacePreset::Painter, [844.0, 390.0], true),
        ];
        for (label, platform, preset, vp, is_phone) in host_configs {
            for device in [ResetInputDevice::Mouse, ResetInputDevice::Touch, ResetInputDevice::Pen] {
                let (mut s, mut host, mut snap, mut t_ns) = preset_host(platform, preset, vp);
                let mut setup = Vec::new();
                if is_phone {
                    if !s.state().workspace.layout.phone_tool_settings_bar(preset) {
                        setup.push(UiAction::Invoke { command: CommandId::ShowToolSettingsBar });
                    }
                } else {
                    if !s.state().workspace.layout.tool_settings_bar {
                        setup.push(UiAction::Invoke { command: CommandId::ShowToolSettingsBar });
                    }
                    if preset != layer_ui::WorkspacePreset::Painter {
                        setup.push(UiAction::Customize {
                            action: CustomizationAction::SetPanelVisible { panel: Panel::ToolSettings, visible: false },
                        });
                    }
                }
                if !setup.is_empty() {
                    sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, setup);
                }

                if !is_phone && preset == layer_ui::WorkspacePreset::Photographer {
                    sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
                        UiAction::Invoke { command: CommandId::Fill },
                    ]);
                    let default_tol = setting_value(&s, "tolerance");
                    let tol_id = SliderId::ToolSetting("tolerance");
                    let bar_tol = find_slider_rect(&host, false, &tol_id)
                        .unwrap_or_else(|| panic!("{label}/{device:?}: missing docked Photo tolerance slider"));
                    let pill_body = [bar_tol.x + 12.0, bar_tol.y + bar_tol.height * 0.5];
                    tap_once(&mut s, &mut host, &mut snap, &mut t_ns, vp, device, pill_body);
                    assert!((setting_value(&s, "tolerance") - default_tol).abs() > 0.01, "{label}/{device:?}: single tap moves docked Photo tolerance");
                    double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, device, pill_body);
                    assert!((setting_value(&s, "tolerance") - default_tol).abs() < 1e-3, "{label}/{device:?}: docked Photo double tap resets tolerance");

                    let (_, cg_docked) = a11y_bounds(&mut host, "tool-options-close-gaps")
                        .unwrap_or_else(|| panic!("{label}/{device:?}: missing docked Photo close-gaps"));
                    let cg_pos = [cg_docked.x + cg_docked.width * 0.5, cg_docked.y + cg_docked.height * 0.5];
                    let default_cg = s.command(CommandId::CloseGapsAuto).selected;
                    tap_once(&mut s, &mut host, &mut snap, &mut t_ns, vp, device, cg_pos);
                    assert_ne!(s.command(CommandId::CloseGapsAuto).selected, default_cg, "{label}/{device:?}: single tap flips docked Photo close-gaps");
                    double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, device, cg_pos);
                    assert_eq!(s.command(CommandId::CloseGapsAuto).selected, default_cg, "{label}/{device:?}: docked Photo double tap resets close-gaps");

                    sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
                        UiAction::Effect { action: EffectAction::TryFilter { effect: "edge_detect".into() } },
                    ]);
                    let default_inv = filter_prop_value(&snap, "invert");
                    let (_, inv_r) = a11y_bounds(&mut host, "settings-bar-invert")
                        .unwrap_or_else(|| panic!("{label}/{device:?}: missing Photo filter invert toggle"));
                    let inv_pos = [inv_r.x + inv_r.width * 0.5, inv_r.y + inv_r.height * 0.5];
                    tap_once(&mut s, &mut host, &mut snap, &mut t_ns, vp, device, inv_pos);
                    assert_ne!(filter_prop_value(&snap, "invert"), default_inv, "{label}/{device:?}: single tap flips Photo filter toggle");
                    double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, device, inv_pos);
                    assert_eq!(filter_prop_value(&snap, "invert"), default_inv, "{label}/{device:?}: Photo filter bar double tap resets invert");
                    open_settings_drawer(&mut s, &mut host, &mut snap, &mut t_ns, vp);
                    let inv_label = drawer_row_label_pos(&mut host, "invert");
                    let filter_layer = snap.bar_view(CanvasBarSlot::Settings).unwrap().items.iter().find_map(|i| match &i.option {
                        ToolOption::Property { layer, .. } => Some(*layer),
                        _ => None,
                    }).unwrap();
                    sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
                        UiAction::Effect { action: EffectAction::Set {
                            layer: filter_layer,
                            key: "invert".into(),
                            value: EffectValue::Toggle(true),
                        } },
                    ]);
                    double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, device, inv_label);
                    assert_eq!(filter_prop_value(&snap, "invert"), default_inv, "{label}/{device:?}: Photo filter drawer label double tap resets invert");
                    continue;
                }

                if !is_phone && preset != layer_ui::WorkspacePreset::Painter {
                    sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
                        UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::HogFlat as u32 },
                    ]);
                    let first_id = snap.bar_view(CanvasBarSlot::Settings)
                        .and_then(|b| b.items.iter().find_map(|i| match &i.option {
                            ToolOption::Numeric(f) => Some(f.id),
                            _ => None,
                        }))
                        .unwrap_or_else(|| panic!("{label}/{device:?}: missing brush bar slider"));
                    let default_val = setting_value(&s, first_id);
                    let sid = SliderId::ToolSetting(first_id);
                    let bar_slider = find_slider_rect(&host, false, &sid)
                        .unwrap_or_else(|| panic!("{label}/{device:?}: missing brush bar slider {first_id}"));
                    let pill_body = [bar_slider.x + 12.0, bar_slider.y + bar_slider.height * 0.5];
                    tap_once(&mut s, &mut host, &mut snap, &mut t_ns, vp, device, pill_body);
                    assert!((setting_value(&s, first_id) - default_val).abs() > 0.01, "{label}/{device:?}: single tap moves brush {first_id}");
                    double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, device, pill_body);
                    assert!((setting_value(&s, first_id) - default_val).abs() < 1e-2, "{label}/{device:?}: brush bar double tap resets {first_id}");

                    open_settings_drawer(&mut s, &mut host, &mut snap, &mut t_ns, vp);
                    let drawer_slider = find_slider_rect(&host, true, &sid)
                        .unwrap_or_else(|| panic!("{label}/{device:?}: missing brush drawer slider {first_id}"));
                    let drawer_pos = [drawer_slider.x + drawer_slider.width * 0.85, drawer_slider.y + drawer_slider.height * 0.5];
                    tap_once(&mut s, &mut host, &mut snap, &mut t_ns, vp, device, drawer_pos);
                    assert!((setting_value(&s, first_id) - default_val).abs() > 0.01, "{label}/{device:?}: single tap moves brush drawer {first_id}");
                    double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, device, drawer_pos);
                    assert!((setting_value(&s, first_id) - default_val).abs() < 1e-2, "{label}/{device:?}: brush drawer slider double tap resets {first_id}");

                    sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
                        UiAction::Effect { action: EffectAction::TryFilter { effect: "edge_detect".into() } },
                    ]);
                    let default_inv = filter_prop_value(&snap, "invert");
                    let (_, inv_r) = a11y_bounds(&mut host, "settings-bar-invert")
                        .unwrap_or_else(|| panic!("{label}/{device:?}: missing filter invert toggle"));
                    let inv_pos = [inv_r.x + inv_r.width * 0.5, inv_r.y + inv_r.height * 0.5];
                    tap_once(&mut s, &mut host, &mut snap, &mut t_ns, vp, device, inv_pos);
                    assert_ne!(filter_prop_value(&snap, "invert"), default_inv, "{label}/{device:?}: single tap flips filter toggle");
                    double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, device, inv_pos);
                    assert_eq!(filter_prop_value(&snap, "invert"), default_inv, "{label}/{device:?}: bar double tap resets filter toggle");
                    continue;
                }

                sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
                    UiAction::Invoke { command: CommandId::Fill },
                ]);
                let default_tol = setting_value(&s, "tolerance");
                let tol_id = SliderId::ToolSetting("tolerance");
                let bar_tol = find_slider_rect(&host, false, &tol_id)
                    .unwrap_or_else(|| panic!("{label}/{device:?}: missing bar tolerance slider"));
                let pill_body = [bar_tol.x + 12.0, bar_tol.y + bar_tol.height * 0.5];
                tap_once(&mut s, &mut host, &mut snap, &mut t_ns, vp, device, pill_body);
                assert!((setting_value(&s, "tolerance") - default_tol).abs() > 0.01, "{label}/{device:?}: single tap moves tolerance");
                double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, device, pill_body);
                assert!((setting_value(&s, "tolerance") - default_tol).abs() < 1e-3, "{label}/{device:?}: bar double tap resets tolerance");

                let (_, close_gaps_bar) = a11y_bounds(&mut host, "settings-bar-close-gaps")
                    .unwrap_or_else(|| panic!("{label}/{device:?}: missing bar close-gaps"));
                let cg_pos = [close_gaps_bar.x + close_gaps_bar.width * 0.5, close_gaps_bar.y + close_gaps_bar.height * 0.5];
                let default_cg = s.command(CommandId::CloseGapsAuto).selected;
                tap_once(&mut s, &mut host, &mut snap, &mut t_ns, vp, device, cg_pos);
                assert_ne!(s.command(CommandId::CloseGapsAuto).selected, default_cg, "{label}/{device:?}: single tap flips close-gaps");
                double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, device, cg_pos);
                assert_eq!(s.command(CommandId::CloseGapsAuto).selected, default_cg, "{label}/{device:?}: bar double tap resets close-gaps");

                open_settings_drawer(&mut s, &mut host, &mut snap, &mut t_ns, vp);
                let drawer_tol = find_slider_rect(&host, true, &tol_id)
                    .unwrap_or_else(|| panic!("{label}/{device:?}: missing drawer tolerance inline slider"));
                let drawer_tol_pos = [drawer_tol.x + drawer_tol.width * 0.85, drawer_tol.y + drawer_tol.height * 0.5];
                tap_once(&mut s, &mut host, &mut snap, &mut t_ns, vp, device, drawer_tol_pos);
                assert!((setting_value(&s, "tolerance") - default_tol).abs() > 0.05, "{label}/{device:?}: single tap moves drawer inline slider");
                double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, device, drawer_tol_pos);
                assert!((setting_value(&s, "tolerance") - default_tol).abs() < 1e-3, "{label}/{device:?}: drawer inline slider double tap resets tolerance");

                sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
                    UiAction::SetToolSetting { id: "tolerance".into(), value: 0.75 },
                ]);
                let tol_label = drawer_row_label_pos(&mut host, "tolerance");
                double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, device, tol_label);
                assert!((setting_value(&s, "tolerance") - default_tol).abs() < 1e-3, "{label}/{device:?}: drawer label double tap resets tolerance");

                let default_smooth = s.command(CommandId::SmoothRegionEdges).selected;
                sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
                    UiAction::Invoke { command: CommandId::SmoothRegionEdges },
                ]);
                assert_ne!(s.command(CommandId::SmoothRegionEdges).selected, default_smooth);
                if let Some((_, smooth_box)) = a11y_bounds(&mut host, "settings-bar-popover-smooth_region_edges") {
                    double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, device, [smooth_box.x + smooth_box.width * 0.5, smooth_box.y + smooth_box.height * 0.5]);
                    assert_eq!(s.command(CommandId::SmoothRegionEdges).selected, default_smooth, "{label}/{device:?}: drawer checkbox double tap resets smooth_region_edges");
                }

                let default_scope = s.command(CommandId::FillConnected).selected;
                sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
                    UiAction::Invoke { command: CommandId::FillEverywhere },
                ]);
                assert_ne!(s.command(CommandId::FillConnected).selected, default_scope);
                let scope_label = drawer_row_label_pos(&mut host, "fill-scope");
                double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, device, scope_label);
                assert_eq!(s.command(CommandId::FillConnected).selected, default_scope, "{label}/{device:?}: drawer label double tap resets dropdown choice fill-scope");
            }
        }
    }

    #[test]
    fn settings_bar_reset_covers_brushes_tools_filters_disabled_and_exclusions() {
        let vp = [1366.0, 900.0];
        let (mut s, mut host, mut snap, mut t_ns) = preset_host(Platform::Gtk, layer_ui::WorkspacePreset::Painter, vp);

        sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
            UiAction::Invoke { command: CommandId::DrawingBrush },
        ]);
        let default_size = setting_value(&s, "size");
        let default_grain = setting_value(&s, "grain_depth");
        sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
            UiAction::SetToolSetting { id: "size".into(), value: (default_size * 2.5).min(200.0) },
            UiAction::SetToolSetting { id: "grain_depth".into(), value: 0.25 },
        ]);
        open_settings_drawer(&mut s, &mut host, &mut snap, &mut t_ns, vp);
        let size_pos = drawer_row_label_pos(&mut host, "size");
        double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, ResetInputDevice::Touch, size_pos);
        assert!((setting_value(&s, "size") - default_size).abs() < 1e-2, "brush drawer label double tap resets size");
        let grain_slider = find_slider_rect(&host, true, &SliderId::ToolSetting("grain_depth")).expect("drawer Texture strength slider");
        double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, ResetInputDevice::Mouse, [grain_slider.x + grain_slider.width * 0.7, grain_slider.y + grain_slider.height * 0.5]);
        assert!((setting_value(&s, "grain_depth") - default_grain).abs() < 1e-2, "brush drawer slider double click resets Texture strength");

        sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
            UiAction::Layer { action: layer_ui::LayerAction::Tool {
                tool: layer_ui::LayerCanvasTool::Figure { shape: layer_core::FigureShape::Polygon, paint: layer_core::FigurePaint::Outline },
            } },
        ]);
        let default_corners = setting_value(&s, "figure_corners");
        let (_, inc_btn) = a11y_bounds(&mut host, "settings-bar-figure_corners-inc").expect("figure_corners + button");
        double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, ResetInputDevice::Mouse, [inc_btn.x + inc_btn.width * 0.5, inc_btn.y + inc_btn.height * 0.5]);
        assert!((setting_value(&s, "figure_corners") - (default_corners + 2.0)).abs() < 1e-3, "double click on Count + steps by 2, never resets");
        open_settings_drawer(&mut s, &mut host, &mut snap, &mut t_ns, vp);
        let corners_label = drawer_row_label_pos(&mut host, "figure_corners");
        double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, ResetInputDevice::Touch, corners_label);
        assert!((setting_value(&s, "figure_corners") - default_corners).abs() < 1e-3, "drawer label double tap resets figure_corners");

        sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
            UiAction::Invoke { command: CommandId::TonalSelect },
            UiAction::Tonal { action: layer_ui::TonalAction::Preset { index: 0 } },
        ]);
        let (_, tone0) = a11y_bounds(&mut host, "settings-bar-tonal-tones-0").expect("tonal tone swatch 0");
        double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, ResetInputDevice::Touch, [tone0.x + tone0.width * 0.5, tone0.y + tone0.height * 0.5]);
        let after_tone = s.state().tool_extra.iter().find_map(|o| match o {
            ToolOption::Choice { id: "tonal-tones", items, .. } => items.iter().position(|i| i.selected),
            _ => None,
        });
        assert_eq!(after_tone, Some(4), "double tap on ToneStrip tile resets tonal-tones to Highlights (4)");

        sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
            UiAction::Invoke { command: CommandId::Ruler },
            UiAction::Invoke { command: CommandId::SnapRulers },
            UiAction::Invoke { command: CommandId::ShowRulers },
        ]);
        assert!(!s.command(CommandId::ShowRulers).selected && !s.command(CommandId::SnapRulers).enabled && !s.command(CommandId::SnapRulers).selected);
        open_settings_drawer(&mut s, &mut host, &mut snap, &mut t_ns, vp);
        let snap_label = drawer_row_label_pos(&mut host, "snap_rulers");
        double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, ResetInputDevice::Touch, snap_label);
        assert!(!s.command(CommandId::SnapRulers).selected, "disabled snap_rulers must never reset");

        sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
            UiAction::Invoke { command: CommandId::Zoom },
        ]);
        let (_, zout) = a11y_bounds(&mut host, "settings-bar-zoom-click-1").expect("zoom-click out tile");
        double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, ResetInputDevice::Touch, [zout.x + zout.width * 0.5, zout.y + zout.height * 0.5]);
        assert!(!s.state().settings.zoom_tool.zoom_out, "double tap on zoom-click resets zoom_out to false");

        sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
            UiAction::Effect { action: EffectAction::TryFilter { effect: "hue_saturation".into() } },
        ]);
        let hs_layer = snap.bar_view(CanvasBarSlot::Settings).unwrap().items.iter().find_map(|i| match &i.option {
            ToolOption::Property { layer, .. } => Some(*layer),
            _ => None,
        }).unwrap();
        let default_hue = filter_prop_value(&snap, "hue");
        let hue_r = find_slider_rect(&host, false, &SliderId::LayerProperty { layer: hs_layer, key: "hue".into() }).expect("ColorTrack hue slider");
        double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, ResetInputDevice::Touch, [hue_r.x + hue_r.width * 0.8, hue_r.y + hue_r.height * 0.5]);
        assert_eq!(filter_prop_value(&snap, "hue"), default_hue, "ColorTrack double tap resets hue");

        sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
            UiAction::Effect { action: EffectAction::TryFilter { effect: "levels".into() } },
        ]);
        let levels_layer = snap.bar_view(CanvasBarSlot::Settings).unwrap().items.iter().find_map(|i| match &i.option {
            ToolOption::Levels(m) => Some(m.layer),
            _ => None,
        }).unwrap();
        let default_black = filter_prop_value(&snap, "black");
        let default_white = filter_prop_value(&snap, "white");
        sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
            UiAction::Effect { action: EffectAction::Set { layer: levels_layer, key: "black".into(), value: EffectValue::Number(0.25) } },
            UiAction::Effect { action: EffectAction::Set { layer: levels_layer, key: "white".into(), value: EffectValue::Number(0.75) } },
        ]);
        let levels_r = find_levels_rect(&host).expect("LevelsPlot rect");
        double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, ResetInputDevice::Touch, [levels_r.x + levels_r.width * 0.5, levels_r.y + levels_r.height * 0.5]);
        assert_eq!(filter_prop_value(&snap, "black"), default_black, "LevelsPlot double tap resets black");
        assert_eq!(filter_prop_value(&snap, "white"), default_white, "LevelsPlot double tap resets white");

        sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
            UiAction::Effect { action: EffectAction::TryFilter { effect: "paper".into() } },
        ]);
        let paper_layer = snap.bar_view(CanvasBarSlot::Settings).unwrap().entries.iter().filter_map(|e| e.item.as_ref()).find_map(|i| match &i.option {
            ToolOption::Property { layer, .. } => Some(*layer),
            _ => None,
        }).unwrap();
        let paper_color_default = snap.bar_view(CanvasBarSlot::Settings).unwrap().entries.iter()
            .filter_map(|e| e.item.as_ref())
            .find_map(|i| match &i.option {
                ToolOption::Property { control, .. } if control.key == "color" => Some(control.default.clone()),
                _ => None,
            }).unwrap();
        let custom_color = EffectValue::Color(s.state().colors.definition());
        assert_ne!(custom_color, paper_color_default);
        sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
            UiAction::Effect { action: EffectAction::Set { layer: paper_layer, key: "color".into(), value: custom_color.clone() } },
        ]);
        let (_, swatch_bar) = a11y_bounds(&mut host, "settings-bar-color").expect("paper color swatch in bar");
        double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, ResetInputDevice::Mouse, [swatch_bar.x + swatch_bar.width * 0.5, swatch_bar.y + swatch_bar.height * 0.5]);
        assert_eq!(filter_prop_value(&snap, "color"), custom_color, "color swatch popup opener in bar must NOT reset on double click");
        open_settings_drawer(&mut s, &mut host, &mut snap, &mut t_ns, vp);
        let (_, swatch_drawer) = a11y_bounds(&mut host, "settings-bar-popover-color").expect("paper color swatch in drawer");
        double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, ResetInputDevice::Mouse, [swatch_drawer.x + swatch_drawer.width * 0.5, swatch_drawer.y + swatch_drawer.height * 0.5]);
        assert_eq!(filter_prop_value(&snap, "color"), custom_color, "color swatch popup opener in drawer must NOT reset on double click");
        let color_label = drawer_row_label_pos(&mut host, "color");
        double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, ResetInputDevice::Touch, color_label);
        assert_eq!(filter_prop_value(&snap, "color"), paper_color_default, "drawer label double tap resets paper color to control.default");

        sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
            UiAction::Invoke { command: CommandId::Gradient },
        ]);
        let grad_of = |snap: &UiSnapshot| snap.bar_view(CanvasBarSlot::Settings).unwrap().entries.iter()
            .filter_map(|e| e.item.as_ref())
            .find_map(|i| match &i.option {
                ToolOption::Gradient(c) => Some(c.value.clone()),
                _ => None,
            }).unwrap();
        let default_grad = grad_of(&snap);
        let epoch = s.state().document_file.epoch;
        sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
            UiAction::Effect { action: EffectAction::Gradient {
                target: layer_ui::GradientDestination::Tool { epoch },
                edit: layer_ui::GradientEdit::Reverse,
            } },
        ]);
        let reversed_grad = grad_of(&snap);
        assert_ne!(reversed_grad, default_grad);
        let bar_grad = host.latest_layout().hits.iter().find_map(|(r, hit)| {
            host.latest_layout().parts.with_panel(*hit, |_, p| matches!(p, PanelPart::GradientBar { .. }).then_some(*r)).flatten()
        }).expect("bar gradient strip");
        double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, ResetInputDevice::Mouse, [bar_grad.x + bar_grad.width * 0.5, bar_grad.y + bar_grad.height * 0.5]);
        assert_ne!(grad_of(&snap), default_grad, "gradient strip popup opener in bar must NOT reset on double click");
        open_settings_drawer(&mut s, &mut host, &mut snap, &mut t_ns, vp);
        let grad_label = drawer_row_label_pos(&mut host, "gradient");
        double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, ResetInputDevice::Touch, grad_label);
        assert_eq!(grad_of(&snap), default_grad, "drawer label double tap resets gradient");

        sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
            UiAction::Invoke { command: CommandId::Fill },
            UiAction::Invoke { command: CommandId::SelectionEditing },
        ]);
        let (_, src_bar) = a11y_bounds(&mut host, "settings-bar-selection-source").expect("dropdown button in bar");
        double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, ResetInputDevice::Mouse, [src_bar.x + src_bar.width * 0.5, src_bar.y + src_bar.height * 0.5]);
        assert!(s.command(CommandId::SelectionEditing).selected, "dropdown popup opener in bar must NOT reset on double click");
        open_settings_drawer(&mut s, &mut host, &mut snap, &mut t_ns, vp);
        let (_, src_drawer) = a11y_bounds(&mut host, "settings-bar-popover-selection-source").expect("dropdown button in drawer");
        double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, ResetInputDevice::Mouse, [src_drawer.x + src_drawer.width * 0.5, src_drawer.y + src_drawer.height * 0.5]);
        assert!(s.command(CommandId::SelectionEditing).selected, "dropdown popup opener in drawer must NOT reset on double click");
        let src_label = drawer_row_label_pos(&mut host, "selection-source");
        double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, ResetInputDevice::Touch, src_label);
        assert!(matches!(s.state().layer_tools.tool, layer_ui::LayerCanvasTool::Region { source: layer_ui::RegionSource::Auto, .. }),
            "drawer label double tap resets Fill source to RegionSource::Auto");

        let readout = host.latest_layout().hits.iter().find_map(|(r, hit)| {
            host.latest_layout().parts.with_panel(*hit, |_, p| match p {
                PanelPart::NumericReadout { id: SliderId::ToolSetting("tolerance"), bar_track: Some(_), .. } => Some(*r),
                _ => None,
            }).flatten()
        }).expect("bar tolerance readout");
        let rpos = [readout.x + readout.width * 0.5, readout.y + readout.height * 0.5];
        for dev in [ResetInputDevice::Mouse, ResetInputDevice::Touch] {
            double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, dev, rpos);
            assert!(host.text_input_active(), "{dev:?}: double tap on bar slider number text still enters keyboard edit");
            let _ = host.key_event(&key_press(KEYSYM_ESCAPE, ""), t_ns + 1_000_000);
            t_ns += 600_000_000;
            let _ = host.build_scene(vp, 1.0, Some(true), t_ns);
        }

        sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
            UiAction::Invoke { command: CommandId::DrawingBrush },
            UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::Duplicate },
            UiAction::SetToolSetting { id: "grain_depth".into(), value: 0.65 },
            UiAction::BrushSettings { action: layer_ui::BrushSettingsAction::UpdateDefault },
            UiAction::SetToolSetting { id: "grain_depth".into(), value: 0.2 },
        ]);
        open_settings_drawer(&mut s, &mut host, &mut snap, &mut t_ns, vp);
        let grain_label = drawer_row_label_pos(&mut host, "grain_depth");
        double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, ResetInputDevice::Touch, grain_label);
        assert!((setting_value(&s, "grain_depth") - 0.65).abs() < 1e-2,
            "brush setting double tap restores saved UpdateDefault value via BrushSettingsAction::ResetSetting");
    }

    #[test]
    fn settings_bar_reset_astra_findings_1_to_10() {
        let vp = [1366.0, 900.0];
        let (mut s, mut host, mut snap, mut t_ns) = preset_host(Platform::Gtk, layer_ui::WorkspacePreset::Painter, vp);

        sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
            UiAction::Invoke { command: CommandId::RectangleSelect },
            UiAction::Invoke { command: CommandId::SelectionIntersect },
            UiAction::Invoke { command: CommandId::SelectionBrush },
        ]);
        assert!(s.command(CommandId::SelectionAdd).selected);
        let (_, sub_r) = a11y_bounds(&mut host, "settings-bar-selection-mode-1").expect("Selection Brush Subtract tile");
        double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, ResetInputDevice::Touch, [sub_r.x + sub_r.width * 0.5, sub_r.y + sub_r.height * 0.5]);
        assert!(s.command(CommandId::SelectionAdd).selected && !s.command(CommandId::SelectionSubtract).selected,
            "Finding 1: Selection Brush double tap on Subtract resets to Add");
        sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
            UiAction::Invoke { command: CommandId::RectangleSelect },
        ]);
        assert!(s.command(CommandId::SelectionIntersect).selected,
            "Finding 1: Rectangle Select keeps Intersect unchanged");

        sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
            UiAction::Layer { action: layer_ui::LayerAction::Tool {
                tool: layer_ui::LayerCanvasTool::Figure { shape: layer_core::FigureShape::Polygon, paint: layer_core::FigurePaint::Outline },
            } },
        ]);
        let (_, both_r) = a11y_bounds(&mut host, "settings-bar-figure-mode-2").expect("Polygon Both tile");
        double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, ResetInputDevice::Touch, [both_r.x + both_r.width * 0.5, both_r.y + both_r.height * 0.5]);
        assert!(matches!(s.state().layer_tools.tool, layer_ui::LayerCanvasTool::Figure { shape: layer_core::FigureShape::Polygon, paint: layer_core::FigurePaint::Outline }),
            "Finding 2: Polygon double tap on Both starting from Outline returns to Outline");

        sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
            UiAction::Invoke { command: CommandId::Ruler },
            UiAction::Invoke { command: CommandId::SnapRulers },
        ]);
        assert!(!s.command(CommandId::SnapRulers).selected);
        open_settings_drawer(&mut s, &mut host, &mut snap, &mut t_ns, vp);
        let snap_label = drawer_row_label_pos(&mut host, "snap_rulers");
        double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, ResetInputDevice::Touch, snap_label);
        assert!(s.command(CommandId::SnapRulers).selected, "Finding 3: snap_rulers drawer double tap re-enables snapping");

        sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
            UiAction::Invoke { command: CommandId::Clone },
            UiAction::Invoke { command: CommandId::CloneFlipHorizontal },
        ]);
        assert!(s.command(CommandId::CloneFlipHorizontal).selected);
        open_settings_drawer(&mut s, &mut host, &mut snap, &mut t_ns, vp);
        let flip_label = drawer_row_label_pos(&mut host, "clone_flip_horizontal");
        double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, ResetInputDevice::Touch, flip_label);
        assert!(!s.engine().clone_source().flip[0], "Finding 4: horizontal flip returns to false");
        let aligned_label = drawer_row_label_pos(&mut host, "clone_aligned");
        double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, ResetInputDevice::Touch, aligned_label);
        assert!(s.engine().clone_source().aligned, "Finding 4: resetting already-aligned Clone stays aligned");

        sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
            UiAction::Invoke { command: CommandId::TonalSelect },
            UiAction::Tonal { action: layer_ui::TonalAction::Preset { index: 7 } },
            UiAction::SetToolSetting { id: "tonal_upper".into(), value: 4.0 },
            UiAction::SetToolSetting { id: "tonal_lower".into(), value: 2.0 },
        ]);
        assert!((setting_value(&s, "tonal_lower") - 2.0).abs() < 1e-2 && (setting_value(&s, "tonal_upper") - 4.0).abs() < 1e-2);
        open_settings_drawer(&mut s, &mut host, &mut snap, &mut t_ns, vp);
        let tonal_label = drawer_row_label_pos(&mut host, "tonal");
        double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, ResetInputDevice::Touch, tonal_label);
        assert!((setting_value(&s, "tonal_lower") - (-3.5)).abs() < 1e-2 && (setting_value(&s, "tonal_upper") - (-1.5)).abs() < 1e-2,
            "Finding 5: disjoint tonal resets to [-3.5, -1.5], got [{}, {}]", setting_value(&s, "tonal_lower"), setting_value(&s, "tonal_upper"));
        sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
            UiAction::SetToolSetting { id: "tonal_upper".into(), value: 4.0 },
            UiAction::SetToolSetting { id: "tonal_lower".into(), value: 2.0 },
        ]);
        let tonal_range = find_range_rect(&host, true).expect("drawer tonal range slider");
        double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, ResetInputDevice::Mouse, [tonal_range.x + tonal_range.width * 0.5, tonal_range.y + tonal_range.height * 0.5]);
        assert!((setting_value(&s, "tonal_lower") - (-3.5)).abs() < 1e-2 && (setting_value(&s, "tonal_upper") - (-1.5)).abs() < 1e-2,
            "Finding 5: disjoint tonal range slider double click resets to [-3.5, -1.5], got [{}, {}]", setting_value(&s, "tonal_lower"), setting_value(&s, "tonal_upper"));

        sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
            UiAction::Invoke { command: CommandId::Fill },
            UiAction::Invoke { command: CommandId::EdgesGrowShrink },
            UiAction::SetToolSetting { id: "edge_offset".into(), value: 5.0 },
        ]);
        open_settings_drawer(&mut s, &mut host, &mut snap, &mut t_ns, vp);
        let edge_label = drawer_row_label_pos(&mut host, "edge_offset");
        double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, ResetInputDevice::Touch, edge_label);
        assert!(s.command(CommandId::EdgesGrowShrink).selected, "Finding 6: Grow/Shrink stays selected");
        assert!(setting_value(&s, "edge_offset").abs() < 1e-3, "Finding 6: edge_offset resets to 0, got {}", setting_value(&s, "edge_offset"));

        for device in [ResetInputDevice::Touch, ResetInputDevice::Pen] {
            for in_drawer in [false, true] {
                sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
                    UiAction::Invoke { command: CommandId::Fill },
                    UiAction::SetToolSetting { id: "tolerance".into(), value: 0.4 },
                ]);
                if in_drawer {
                    open_settings_drawer(&mut s, &mut host, &mut snap, &mut t_ns, vp);
                } else {
                    let _ = host.dismiss_transient(None);
                    let _ = host.build_scene(vp, 1.0, Some(true), t_ns);
                }
                let slider = find_slider_rect(&host, in_drawer, &SliderId::ToolSetting("tolerance")).expect("tolerance slider");
                let start = [slider.x + 12.0, slider.y + slider.height * 0.5];
                let end = [slider.x + slider.width * 0.75, slider.y + slider.height * 0.5];
                t_ns += 1_000_000_000;
                tap_once(&mut s, &mut host, &mut snap, &mut t_ns, vp, device, start);
                t_ns += 60_000_000;
                let (d, m, u) = match device {
                    ResetInputDevice::Touch => (
                        host.touch_event(2, ContactPhase::Down, start, vp, t_ns),
                        host.touch_event(2, ContactPhase::Move, end, vp, t_ns + 16_000_000),
                        host.touch_event(2, ContactPhase::Up, end, vp, t_ns + 32_000_000),
                    ),
                    ResetInputDevice::Pen => (
                        host.pen_event_with_tool(0, ContactPhase::Down, start, vp, t_ns),
                        host.pen_event_with_tool(0, ContactPhase::Move, end, vp, t_ns + 16_000_000),
                        host.pen_event_with_tool(0, ContactPhase::Up, end, vp, t_ns + 32_000_000),
                    ),
                    ResetInputDevice::Mouse => unreachable!(),
                };
                t_ns += 50_000_000;
                sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp,
                    d.into_ui_actions().chain(m.into_ui_actions()).chain(u.into_ui_actions()).collect());
                let val = setting_value(&s, "tolerance");
                assert!(val > 0.55, "Finding 7 ({device:?}, drawer={in_drawer}): second press + drag reaches ~0.75, got {val}");
            }
        }

        sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
            UiAction::Invoke { command: CommandId::RectangleSelect },
            UiAction::Invoke { command: CommandId::SelectionFromCenter },
            UiAction::Invoke { command: CommandId::Fill },
        ]);
        assert!(s.dispatch(UiAction::ResetToolSetting { id: "selection_from_center".into() }).is_err(),
            "Finding 8: direct ResetToolSetting rejects selection_from_center while on Fill");
        sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
            UiAction::Invoke { command: CommandId::RectangleSelect },
        ]);
        assert!(s.command(CommandId::SelectionFromCenter).selected, "Finding 8: selection_from_center untouched");

        sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
            UiAction::Effect { action: EffectAction::TryFilter { effect: "edge_detect".into() } },
        ]);
        let (_, whole_r) = a11y_bounds(&mut host, "settings-bar-filter-scope-1").expect("expanded filter scope Whole image tile");
        let scope_is = |snap: &UiSnapshot, idx: usize| {
            snap.bar_view(CanvasBarSlot::Settings).unwrap().items.iter().find_map(|i| match &i.option {
                ToolOption::Choice { id: "filter-scope", items, .. } => items.get(idx).map(|c| c.selected),
                _ => None,
            })
        };
        assert_eq!(scope_is(&snap, 0), Some(true), "Finding 10: fresh Edge Detect starts on Layer");
        double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, ResetInputDevice::Touch, [whole_r.x + whole_r.width * 0.5, whole_r.y + whole_r.height * 0.5]);
        assert_eq!(scope_is(&snap, 0), Some(true), "Finding 10: double tap on Whole image resets back to initial Layer");

        tap_once(&mut s, &mut host, &mut snap, &mut t_ns, vp, ResetInputDevice::Touch, [whole_r.x + whole_r.width * 0.5, whole_r.y + whole_r.height * 0.5]);
        assert_eq!(scope_is(&snap, 1), Some(true));
        sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
            UiAction::Effect { action: EffectAction::TryFilter { effect: "gaussian_blur".into() } },
        ]);
        assert_eq!(scope_is(&snap, 1), Some(true), "Finding 10: second trial inherits WholeImage");
        let (_, layer_r) = a11y_bounds(&mut host, "settings-bar-filter-scope-0").expect("expanded filter scope Layer tile");
        double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, ResetInputDevice::Touch, [layer_r.x + layer_r.width * 0.5, layer_r.y + layer_r.height * 0.5]);
        assert_eq!(scope_is(&snap, 1), Some(true), "Finding 10: double tap on Layer resets back to inherited WholeImage");

        #[derive(Default)]
        struct PhotoBoundsRenderer { bounds: Option<layer_core::Rect> }
        impl layer_render::CanvasRenderer for PhotoBoundsRenderer {
            type Error = std::io::Error;
            fn wet_status(&mut self) -> layer_render::WetStatus { Default::default() }
            fn end_wash(&mut self, _: layer_core::SourceTarget, _: layer_core::raster::RasterIdentity) {}
            fn set_display_rate(&mut self, _: u32) {}
            fn resize_surface(&mut self, _: u32, _: u32) -> Result<(), Self::Error> { Ok(()) }
            fn prepare_asset(&mut self, _: &layer_core::AssetId, _: layer_render::HostImage<'_>) -> Result<(), Self::Error> { Ok(()) }
            fn release_asset(&mut self, _: &layer_core::AssetId) {}
            fn submit(&mut self, _: layer_render::FramePacket<'_>) -> Result<(), Self::Error> { Ok(()) }
            fn request_content_bounds(&mut self, _: layer_core::ContentBoundsRequest) -> Result<bool, Self::Error> {
                self.bounds = Some(layer_core::Rect { min: layer_core::Point { x: 0.0, y: 0.0 }, max: layer_core::Point { x: 500.0, y: 500.0 } });
                Ok(true)
            }
            fn take_content_bounds(&mut self) -> Option<Result<layer_core::Rect, Self::Error>> {
                self.bounds.take().map(Ok)
            }
        }
        let photo_vp = [1600.0, 1000.0];
        let crop_doc = layer_core::Document::new(
            layer_core::PortableId::random(), 1440, 1080,
            layer_core::DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() },
        );
        let (mut ps, mut phost, mut psnap, mut pt) = preset_host_with(
            PhotoBoundsRenderer::default(), Some(crop_doc), Platform::Gtk, layer_ui::WorkspacePreset::Photographer, photo_vp,
        );
        sync_host_at(&mut ps, &mut phost, &mut psnap, &mut pt, photo_vp, vec![
            UiAction::Invoke { command: CommandId::Crop },
            UiAction::Invoke { command: CommandId::CropRatioSixteenNine },
            UiAction::Invoke { command: CommandId::ResetTransform },
        ]);
        assert!((setting_value(&ps, "crop_height") - 810.0).abs() < 1.0, "16:9 crop starts at height 810");
        let ch_slider = find_slider_rect(&phost, false, &SliderId::ToolSetting("crop_height")).expect("Photo docked crop_height slider");
        double_tap_at(&mut ps, &mut phost, &mut psnap, &mut pt, photo_vp, ResetInputDevice::Mouse, [ch_slider.x + 12.0, ch_slider.y + ch_slider.height * 0.5]);
        assert!((setting_value(&ps, "crop_height") - 810.0).abs() < 1.0 && (setting_value(&ps, "crop_width") - 1440.0).abs() < 1.0,
            "Finding 9: Crop 16:9 height double tap stays 1440x810, got {}x{}", setting_value(&ps, "crop_width"), setting_value(&ps, "crop_height"));
        sync_host_at(&mut ps, &mut phost, &mut psnap, &mut pt, photo_vp, vec![
            UiAction::Invoke { command: CommandId::CancelTransform },
            UiAction::Invoke { command: CommandId::SelectAll },
            UiAction::Invoke { command: CommandId::FillSelection },
            UiAction::Invoke { command: CommandId::Deselect },
            UiAction::Invoke { command: CommandId::ScaleRotate },
        ]);
        assert!((setting_value(&ps, "transform_x") - 250.0).abs() < 1.0, "Scale/Rotate X starts at 250");
        let tx_slider = find_slider_rect(&phost, false, &SliderId::ToolSetting("transform_x")).expect("Photo docked transform_x slider");
        double_tap_at(&mut ps, &mut phost, &mut psnap, &mut pt, photo_vp, ResetInputDevice::Mouse, [tx_slider.x + 12.0, tx_slider.y + tx_slider.height * 0.5]);
        assert!((setting_value(&ps, "transform_x") - 250.0).abs() < 1.0,
            "Finding 9: Transform X double tap restores 250, got {}", setting_value(&ps, "transform_x"));
        let distort_r = phost.latest_layout().hits.iter().find_map(|(r, h)| {
            match phost.latest_layout().parts.panel(*h)? {
                (_, PanelPart::Action { action: UiAction::Control { input }, .. })
                    if input.inner_action() == Some(&UiAction::Invoke { command: CommandId::TransformDistort }) => Some(*r),
                _ => None,
            }
        }).expect("Photo docked Distort tile");
        double_tap_at(&mut ps, &mut phost, &mut psnap, &mut pt, photo_vp, ResetInputDevice::Mouse, [distort_r.x + distort_r.width * 0.5, distort_r.y + distort_r.height * 0.5]);
        assert!(ps.command(CommandId::TransformFree).selected, "Finding 8: Photo docked Distort double click resets to Free");
        let has_interp_reset = phost.latest_layout().hits.iter().any(|(_, h)| {
            matches!(phost.latest_layout().parts.panel(*h), Some((_, PanelPart::Menu { .. })))
                && phost.latest_layout().parts.bar_reset(*h).is_some()
        });
        assert!(!has_interp_reset, "Finding 8: Photo docked popup openers carry no reset binding");
    }

    #[test]
    fn settings_bar_reset_rework_round2_levels_watercolor_interrupt_transform_and_tonal() {
        let vp = [1366.0, 900.0];
        let (mut s, mut host, mut snap, mut t_ns) = preset_host(
            Platform::Gtk, layer_ui::WorkspacePreset::Painter, vp,
        );
        sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
            UiAction::Effect { action: EffectAction::TryFilter { effect: "levels".into() } },
        ]);
        let levels_layer = snap.bar_view(CanvasBarSlot::Settings).unwrap().items.iter().find_map(|i| match &i.option {
            ToolOption::Levels(m) => Some(m.layer),
            _ => None,
        }).unwrap();
        let set_all_levels = |s: &mut UiSession<TestRenderer>, host: &mut WorkspaceHost, snap: &mut Arc<UiSnapshot>, t_ns: &mut u64| {
            sync_host_at(s, host, snap, t_ns, vp, vec![
                UiAction::Effect { action: EffectAction::Set { layer: levels_layer, key: "black".into(), value: EffectValue::Number(0.25) } },
                UiAction::Effect { action: EffectAction::Set { layer: levels_layer, key: "gamma".into(), value: EffectValue::Number(2.0) } },
                UiAction::Effect { action: EffectAction::Set { layer: levels_layer, key: "white".into(), value: EffectValue::Number(0.75) } },
            ]);
        };
        let default_black = filter_prop_value(&snap, "black");
        let default_gamma = filter_prop_value(&snap, "gamma");
        let default_white = filter_prop_value(&snap, "white");

        open_settings_drawer(&mut s, &mut host, &mut snap, &mut t_ns, vp);
        for (key, expected, siblings) in [
            ("black", default_black.clone(), [("gamma", EffectValue::Number(2.0)), ("white", EffectValue::Number(0.75))]),
            ("gamma", default_gamma.clone(), [("black", EffectValue::Number(0.25)), ("white", EffectValue::Number(0.75))]),
            ("white", default_white.clone(), [("black", EffectValue::Number(0.25)), ("gamma", EffectValue::Number(2.0))]),
        ] {
            set_all_levels(&mut s, &mut host, &mut snap, &mut t_ns);
            open_settings_drawer(&mut s, &mut host, &mut snap, &mut t_ns, vp);
            let r = find_slider_rect(&host, true, &SliderId::LayerProperty { layer: levels_layer, key: key.into() })
                .unwrap_or_else(|| panic!("missing Levels drawer slider {key}"));
            let pos = [r.x + r.width * 0.37, r.y + r.height * 0.5];
            double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, ResetInputDevice::Touch, pos);
            assert_eq!(filter_prop_value(&snap, key), expected, "Item 1 default order: {key} track double tap resets {key}");
            for (sib, sib_val) in siblings {
                assert_eq!(filter_prop_value(&snap, sib), sib_val, "Item 1 default order: {key} reset preserves sibling {sib}");
            }
        }
        host.dismiss_transient(None);
        set_all_levels(&mut s, &mut host, &mut snap, &mut t_ns);
        let plot_r = find_levels_rect(&host).expect("Levels plot rect");
        double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, ResetInputDevice::Touch, [plot_r.x + plot_r.width * 0.5, plot_r.y + plot_r.height * 0.5]);
        assert_eq!(filter_prop_value(&snap, "black"), default_black, "Item 1 default order: plot resets black");
        assert_eq!(filter_prop_value(&snap, "gamma"), default_gamma, "Item 1 default order: plot resets gamma");
        assert_eq!(filter_prop_value(&snap, "white"), default_white, "Item 1 default order: plot resets white");

        let bar_key = snap.bar_view(CanvasBarSlot::Settings).unwrap().key.clone().unwrap();
        let mut reordered: Vec<BarEntry> = snap.bar_view(CanvasBarSlot::Settings).unwrap().entries.iter()
            .map(|e| BarEntry { id: e.id.clone(), visible: e.visible || e.id == "gamma" || e.id == "black" || e.id == "white" })
            .collect();
        if let Some(pos) = reordered.iter().position(|e| e.id == "gamma") {
            let gamma = reordered.remove(pos);
            reordered.insert(0, gamma);
        }
        sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
            UiAction::Customize { action: CustomizationAction::SetBarSettings { key: bar_key.to_string(), entries: reordered } },
        ]);
        for (key, expected, siblings) in [
            ("gamma", default_gamma.clone(), [("black", EffectValue::Number(0.25)), ("white", EffectValue::Number(0.75))]),
            ("black", default_black.clone(), [("gamma", EffectValue::Number(2.0)), ("white", EffectValue::Number(0.75))]),
            ("white", default_white.clone(), [("black", EffectValue::Number(0.25)), ("gamma", EffectValue::Number(2.0))]),
        ] {
            set_all_levels(&mut s, &mut host, &mut snap, &mut t_ns);
            open_settings_drawer(&mut s, &mut host, &mut snap, &mut t_ns, vp);
            let r = find_slider_rect(&host, true, &SliderId::LayerProperty { layer: levels_layer, key: key.into() })
                .unwrap_or_else(|| panic!("missing reordered Levels slider {key}"));
            double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, ResetInputDevice::Touch, [r.x + r.width * 0.37, r.y + r.height * 0.5]);
            assert_eq!(filter_prop_value(&snap, key), expected, "Item 1 reversed order: {key} track double tap resets {key}");
            for (sib, sib_val) in siblings {
                assert_eq!(filter_prop_value(&snap, sib), sib_val, "Item 1 reversed order: {key} reset preserves sibling {sib}");
            }
        }
        host.dismiss_transient(None);
        set_all_levels(&mut s, &mut host, &mut snap, &mut t_ns);
        let plot_r2 = find_levels_rect(&host).expect("reordered Levels plot rect");
        double_tap_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, ResetInputDevice::Touch, [plot_r2.x + plot_r2.width * 0.5, plot_r2.y + plot_r2.height * 0.5]);
        assert_eq!(filter_prop_value(&snap, "black"), default_black, "Item 1 reversed order: plot resets black");
        assert_eq!(filter_prop_value(&snap, "gamma"), default_gamma, "Item 1 reversed order: plot resets gamma");
        assert_eq!(filter_prop_value(&snap, "white"), default_white, "Item 1 reversed order: plot resets white");

        for (label, platform, host_vp, phone_bar) in [
            ("gtk", Platform::Gtk, vp, false),
            ("android-portrait", Platform::Android, [390.0, 844.0], true),
        ] {
            let (mut ws, mut whost, mut wsnap, mut wt) = preset_host(platform, layer_ui::WorkspacePreset::Painter, host_vp);
            let mut setup = vec![
                UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Filbert as u32 },
                UiAction::SetToolSetting { id: "watercolor_tip".into(), value: f32::from(layer_core::WatercolorTip::Rigger as u8) },
            ];
            if phone_bar && !ws.command(CommandId::ShowToolSettingsBar).selected {
                setup.insert(0, UiAction::Invoke { command: CommandId::ShowToolSettingsBar });
            }
            sync_host_at(&mut ws, &mut whost, &mut wsnap, &mut wt, host_vp, setup);
            assert!(wsnap.controls.resolve_bar_reset(CanvasBarSlot::Settings, "watercolor_tip").is_some(), "Item 2 ({label}): watercolor_tip must publish a reset binding");
            open_settings_drawer(&mut ws, &mut whost, &mut wsnap, &mut wt, host_vp);
            let tip_label = drawer_row_label_pos(&mut whost, "watercolor_tip");
            double_tap_at(&mut ws, &mut whost, &mut wsnap, &mut wt, host_vp, ResetInputDevice::Touch, tip_label);
            let selected_tip = wsnap.bar_view(CanvasBarSlot::Settings).unwrap().entries.iter()
                .filter_map(|e| e.item.as_ref())
                .find_map(|i| match &i.option {
                    ToolOption::Choice { id: "watercolor_tip", items, .. } => items.iter().find(|it| it.selected).map(|it| it.action.clone()),
                    _ => None,
                });
            assert_eq!(
                selected_tip,
                Some(UiAction::SetToolSetting { id: "watercolor_tip".into(), value: f32::from(layer_core::WatercolorTip::Filbert as u8) }),
                "Item 2 ({label}): double-tapping Brush shape label restores Filbert",
            );
        }

        let (mut is, mut ihost, mut isnap, mut it) = preset_host(Platform::Gtk, layer_ui::WorkspacePreset::Painter, vp);
        sync_host_at(&mut is, &mut ihost, &mut isnap, &mut it, vp, vec![
            UiAction::Invoke { command: CommandId::Fill },
            UiAction::SetToolSetting { id: "tolerance".into(), value: 0.65 },
        ]);
        open_settings_drawer(&mut is, &mut ihost, &mut isnap, &mut it, vp);
        for (target_name, tol_pos) in [
            ("track", {
                let tol_r = find_slider_rect(&ihost, true, &SliderId::ToolSetting("tolerance")).expect("drawer tolerance slider");
                [tol_r.x + tol_r.width * 0.65, tol_r.y + tol_r.height * 0.5]
            }),
            ("label", drawer_row_label_pos(&mut ihost, "tolerance")),
        ] {
            sync_host_at(&mut is, &mut ihost, &mut isnap, &mut it, vp, vec![
                UiAction::SetToolSetting { id: "tolerance".into(), value: 0.65 },
            ]);
            open_settings_drawer(&mut is, &mut ihost, &mut isnap, &mut it, vp);
            let cg_label = drawer_row_label_pos(&mut ihost, "close-gaps");
            it += 1_000_000_000;
            tap_once(&mut is, &mut ihost, &mut isnap, &mut it, vp, ResetInputDevice::Touch, tol_pos);
            let after_tap1 = setting_value(&is, "tolerance");
            it += 60_000_000;
            let d2 = ihost.touch_event(91, ContactPhase::Down, tol_pos, vp, it);
            let d2_actions: Vec<_> = d2.into_ui_actions().collect();
            assert!(!d2_actions.iter().any(|a| matches!(a, UiAction::Control { input: layer_ui::ControlInput::DoubleTapReset { .. } })), "Item 3 ({target_name}): must not reset on second Down");
            sync_host_at(&mut is, &mut ihost, &mut isnap, &mut it, vp, d2_actions);
            it += 10_000_000;
            let md = ihost.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, cg_label, vp, it));
            sync_host_at(&mut is, &mut ihost, &mut isnap, &mut it, vp, md.into_ui_actions().collect());
            it += 10_000_000;
            let u2 = ihost.touch_event(91, ContactPhase::Up, tol_pos, vp, it);
            sync_host_at(&mut is, &mut ihost, &mut isnap, &mut it, vp, u2.into_ui_actions().collect());
            it += 10_000_000;
            let mc = ihost.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Cancel, cg_label, vp, it));
            sync_host_at(&mut is, &mut ihost, &mut isnap, &mut it, vp, mc.into_ui_actions().collect());
            assert!(
                (setting_value(&is, "tolerance") - after_tap1).abs() < 0.05 && (setting_value(&is, "tolerance") - 0.1).abs() > 0.2,
                "Item 3 ({target_name}): interrupted touch pair must not reset Tolerance on lift, got {}", setting_value(&is, "tolerance"),
            );
        }

        #[derive(Default)]
        struct ReopenBoundsRenderer { bounds: Option<layer_core::Rect> }
        impl layer_render::CanvasRenderer for ReopenBoundsRenderer {
            type Error = std::io::Error;
            fn wet_status(&mut self) -> layer_render::WetStatus { Default::default() }
            fn end_wash(&mut self, _: layer_core::SourceTarget, _: layer_core::raster::RasterIdentity) {}
            fn set_display_rate(&mut self, _: u32) {}
            fn resize_surface(&mut self, _: u32, _: u32) -> Result<(), Self::Error> { Ok(()) }
            fn prepare_asset(&mut self, _: &layer_core::AssetId, _: layer_render::HostImage<'_>) -> Result<(), Self::Error> { Ok(()) }
            fn release_asset(&mut self, _: &layer_core::AssetId) {}
            fn submit(&mut self, _: layer_render::FramePacket<'_>) -> Result<(), Self::Error> { Ok(()) }
            fn request_content_bounds(&mut self, _: layer_core::ContentBoundsRequest) -> Result<bool, Self::Error> {
                self.bounds = Some(layer_core::Rect { min: layer_core::Point { x: 0.0, y: 0.0 }, max: layer_core::Point { x: 500.0, y: 500.0 } });
                Ok(true)
            }
            fn take_content_bounds(&mut self) -> Option<Result<layer_core::Rect, Self::Error>> { self.bounds.take().map(Ok) }
        }
        let photo_vp = [1600.0, 1000.0];
        let (mut ps, mut phost, mut psnap, mut pt) = preset_host_with(
            ReopenBoundsRenderer::default(), None, Platform::Gtk, layer_ui::WorkspacePreset::Photographer, photo_vp,
        );
        sync_host_at(&mut ps, &mut phost, &mut psnap, &mut pt, photo_vp, vec![
            UiAction::Invoke { command: CommandId::SelectAll },
            UiAction::Invoke { command: CommandId::FillSelection },
            UiAction::Invoke { command: CommandId::Deselect },
            UiAction::Invoke { command: CommandId::ScaleRotate },
            UiAction::Invoke { command: CommandId::TransformDistort },
            UiAction::Invoke { command: CommandId::CancelTransform },
            UiAction::Invoke { command: CommandId::ScaleRotate },
        ]);
        assert!(ps.command(CommandId::TransformDistort).selected, "Item 4: reopened transform starts in Distort");
        let tile_rect = |host: &WorkspaceHost, cmd: CommandId| {
            host.latest_layout().hits.iter().find_map(|(r, h)| match host.latest_layout().parts.panel(*h)? {
                (_, PanelPart::Action { action: UiAction::Control { input }, .. })
                    if input.inner_action() == Some(&UiAction::Invoke { command: cmd }) => Some(*r),
                _ => None,
            }).unwrap_or_else(|| panic!("missing transform tile {cmd:?}"))
        };
        let dist_r = tile_rect(&phost, CommandId::TransformDistort);
        double_tap_at(&mut ps, &mut phost, &mut psnap, &mut pt, photo_vp, ResetInputDevice::Mouse, [dist_r.x + dist_r.width * 0.5, dist_r.y + dist_r.height * 0.5]);
        assert!(ps.command(CommandId::TransformDistort).selected, "Item 4: double-tapping Distort on a Distort-started transform stays Distort");
        let free_r = tile_rect(&phost, CommandId::TransformFree);
        double_tap_at(&mut ps, &mut phost, &mut psnap, &mut pt, photo_vp, ResetInputDevice::Mouse, [free_r.x + free_r.width * 0.5, free_r.y + free_r.height * 0.5]);
        assert!(ps.command(CommandId::TransformDistort).selected, "Item 4: double-tapping Free on a Distort-started transform resets to Distort");

        sync_host_at(&mut is, &mut ihost, &mut isnap, &mut it, vp, vec![
            UiAction::Invoke { command: CommandId::TonalSelect },
            UiAction::Tonal { action: layer_ui::TonalAction::Preset { index: 4 } },
        ]);
        assert!(isnap.controls.resolve_bar_reset(CanvasBarSlot::Settings, "tonal").is_none(), "Item 6: non-Custom tonal publishes no tonal reset offer");
        if let Err(err) = is.dispatch(UiAction::Tonal { action: layer_ui::TonalAction::ResetCustom }) {
            assert!(!err.to_string().contains("Choose Custom tonal range first"), "Item 6: must not return new English error copy: {err}");
        }
    }

    fn setup_phone_levels(vp: [f32; 2]) -> (Box<UiSession<TestRenderer>>, Box<WorkspaceHost>, Arc<UiSnapshot>, u64) {
        let (s, host, mut snap, mut t) = preset_host(Platform::Android, layer_ui::WorkspacePreset::Painter, vp);
        let (mut s, mut host) = (Box::new(s), Box::new(host));
        let mut init = vec![UiAction::Effect { action: EffectAction::TryFilter { effect: "levels".into() } }];
        if !s.command(CommandId::ShowToolSettingsBar).selected {
            init.insert(0, UiAction::Invoke { command: CommandId::ShowToolSettingsBar });
        }
        sync_host_at(&mut s, &mut host, &mut snap, &mut t, vp, init);
        let layer = snap.bar_view(CanvasBarSlot::Settings).unwrap().items.iter().find_map(|i| match &i.option {
            ToolOption::Levels(m) => Some(m.layer),
            _ => None,
        }).unwrap();
        sync_host_at(&mut s, &mut host, &mut snap, &mut t, vp, vec![
            UiAction::Effect { action: EffectAction::Set { layer, key: "black".into(), value: EffectValue::Number(0.25) } },
        ]);
        open_settings_drawer(&mut s, &mut host, &mut snap, &mut t, vp);
        (s, host, snap, t)
    }

    fn setup_phone_fill(vp: [f32; 2]) -> (Box<UiSession<TestRenderer>>, Box<WorkspaceHost>, Arc<UiSnapshot>, u64) {
        let (s, host, mut snap, mut t) = preset_host(Platform::Android, layer_ui::WorkspacePreset::Painter, vp);
        let (mut s, mut host) = (Box::new(s), Box::new(host));
        let mut init = vec![
            UiAction::Invoke { command: CommandId::Fill },
            UiAction::SetToolSetting { id: "tolerance".into(), value: 0.65 },
        ];
        if !s.command(CommandId::ShowToolSettingsBar).selected {
            init.insert(0, UiAction::Invoke { command: CommandId::ShowToolSettingsBar });
        }
        sync_host_at(&mut s, &mut host, &mut snap, &mut t, vp, init);
        open_settings_drawer(&mut s, &mut host, &mut snap, &mut t, vp);
        (s, host, snap, t)
    }

    #[test]
    fn settings_bar_reset_round3_landscape_levels_label_scroll_clean_cancel_and_interrupt() {
        let is_reset = |a: &UiAction| matches!(a, UiAction::Control { input: layer_ui::ControlInput::DoubleTapReset { .. } });
        let ms = 1_000_000u64;
        let land = [844.0, 390.0];

        {
            let (mut s, mut host, mut snap, mut t) = setup_phone_levels(land);
            let label = drawer_row_label_pos(&mut host, "black");
            let scroll_key = host.latest_layout().scroll_bindings.iter()
                .find(|(_, b)| b.max_scroll_y > 0.0 && b.viewport_rect.contains(label))
                .map(|(k, _)| *k)
                .expect("landscape Levels drawer list scroll binding");
            t += 1_000 * ms;
            let mut resets = 0usize;
            for (id, phase, pos, dt) in [
                (11, ContactPhase::Down, label, 0),
                (11, ContactPhase::Up, label, 30),
                (12, ContactPhase::Down, label, 60),
                (12, ContactPhase::Move, [label[0], label[1] - 18.0], 16),
                (12, ContactPhase::Move, [label[0], label[1] - 48.0], 16),
                (12, ContactPhase::Move, [label[0], label[1] - 84.0], 16),
                (12, ContactPhase::Up, [label[0], label[1] - 84.0], 16),
            ] {
                t += dt * ms;
                let acts: Vec<_> = host.touch_event(id, phase, pos, land, t).into_ui_actions().collect();
                resets += acts.iter().filter(|a| is_reset(a)).count();
                sync_host_at(&mut s, &mut host, &mut snap, &mut t, land, acts);
            }
            assert_eq!(resets, 0, "landscape Black label tap+drag must emit 0 resets");
            assert_eq!(filter_prop_value(&snap, "black"), EffectValue::Number(0.25), "landscape Black label tap+drag must preserve value");
            assert!(host.scroll_offset(scroll_key) > 40.0, "landscape Black label tap+drag must scroll list, got {}", host.scroll_offset(scroll_key));
        }

        {
            let (mut s, mut host, mut snap, mut t) = setup_phone_levels(land);
            let label = drawer_row_label_pos(&mut host, "black");
            t += 1_000 * ms;
            let d1: Vec<_> = host.touch_event(21, ContactPhase::Down, label, land, t).into_ui_actions().collect();
            sync_host_at(&mut s, &mut host, &mut snap, &mut t, land, d1);
            t += 30 * ms;
            let u1: Vec<_> = host.touch_event(21, ContactPhase::Up, label, land, t).into_ui_actions().collect();
            sync_host_at(&mut s, &mut host, &mut snap, &mut t, land, u1);
            t += 60 * ms;
            let d2: Vec<_> = host.touch_event(22, ContactPhase::Down, label, land, t).into_ui_actions().collect();
            assert_eq!(d2.iter().filter(|a| is_reset(a)).count(), 0, "landscape Black clean pair must not reset on Down");
            sync_host_at(&mut s, &mut host, &mut snap, &mut t, land, d2);
            t += 40 * ms;
            let u2: Vec<_> = host.touch_event(22, ContactPhase::Up, label, land, t).into_ui_actions().collect();
            assert_eq!(u2.iter().filter(|a| is_reset(a)).count(), 1, "landscape Black clean pair must emit exactly 1 reset on Up");
            sync_host_at(&mut s, &mut host, &mut snap, &mut t, land, u2);
            assert_eq!(filter_prop_value(&snap, "black"), EffectValue::Number(0.0), "landscape Black clean pair restores default");
        }

        {
            let (mut s, mut host, mut snap, mut t) = setup_phone_levels(land);
            let label = drawer_row_label_pos(&mut host, "black");
            t += 1_000 * ms;
            let d1: Vec<_> = host.touch_event(31, ContactPhase::Down, label, land, t).into_ui_actions().collect();
            sync_host_at(&mut s, &mut host, &mut snap, &mut t, land, d1);
            t += 30 * ms;
            let u1: Vec<_> = host.touch_event(31, ContactPhase::Up, label, land, t).into_ui_actions().collect();
            sync_host_at(&mut s, &mut host, &mut snap, &mut t, land, u1);
            t += 60 * ms;
            let d2: Vec<_> = host.touch_event(32, ContactPhase::Down, label, land, t).into_ui_actions().collect();
            assert_eq!(d2.iter().filter(|a| is_reset(a)).count(), 0, "landscape Black cancel case must not reset on Down");
            sync_host_at(&mut s, &mut host, &mut snap, &mut t, land, d2);
            t += 40 * ms;
            let c2: Vec<_> = host.touch_event(32, ContactPhase::Cancel, label, land, t).into_ui_actions().collect();
            assert_eq!(c2.iter().filter(|a| is_reset(a)).count(), 0, "landscape Black cancelled second contact must emit 0 resets");
            sync_host_at(&mut s, &mut host, &mut snap, &mut t, land, c2);
            assert_eq!(filter_prop_value(&snap, "black"), EffectValue::Number(0.25));
        }

        {
            let (mut s, mut host, mut snap, mut t) = setup_phone_levels(land);
            let black_label = drawer_row_label_pos(&mut host, "black");
            let gamma_label = drawer_row_label_pos(&mut host, "gamma");
            t += 1_000 * ms;
            let d1: Vec<_> = host.touch_event(41, ContactPhase::Down, black_label, land, t).into_ui_actions().collect();
            sync_host_at(&mut s, &mut host, &mut snap, &mut t, land, d1);
            t += 30 * ms;
            let u1: Vec<_> = host.touch_event(41, ContactPhase::Up, black_label, land, t).into_ui_actions().collect();
            sync_host_at(&mut s, &mut host, &mut snap, &mut t, land, u1);
            t += 60 * ms;
            let d2: Vec<_> = host.touch_event(42, ContactPhase::Down, black_label, land, t).into_ui_actions().collect();
            assert_eq!(d2.iter().filter(|a| is_reset(a)).count(), 0, "landscape Black interruption must not reset on Down");
            sync_host_at(&mut s, &mut host, &mut snap, &mut t, land, d2);
            t += 10 * ms;
            let md: Vec<_> = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, gamma_label, land, t)).into_ui_actions().collect();
            sync_host_at(&mut s, &mut host, &mut snap, &mut t, land, md);
            t += 10 * ms;
            let u2: Vec<_> = host.touch_event(42, ContactPhase::Up, black_label, land, t).into_ui_actions().collect();
            assert_eq!(u2.iter().filter(|a| is_reset(a)).count(), 0, "landscape Black interrupted pair must emit 0 resets on lift");
            sync_host_at(&mut s, &mut host, &mut snap, &mut t, land, u2);
            t += 10 * ms;
            let mc: Vec<_> = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Cancel, gamma_label, land, t)).into_ui_actions().collect();
            sync_host_at(&mut s, &mut host, &mut snap, &mut t, land, mc);
            assert_eq!(filter_prop_value(&snap, "black"), EffectValue::Number(0.25));
        }
    }

    #[test]
    fn settings_bar_reset_round3_portrait_fill_label_sheet_clean_cancel_and_interrupt() {
        let is_reset = |a: &UiAction| matches!(a, UiAction::Control { input: layer_ui::ControlInput::DoubleTapReset { .. } });
        let is_dismiss = |a: &UiAction| matches!(a, UiAction::Phone { action: layer_ui::PhoneAction::DismissSheet { .. } });
        let ms = 1_000_000u64;
        let port = [390.0, 844.0];

        {
            let (mut s, mut host, mut snap, mut t) = setup_phone_fill(port);
            let label = drawer_row_label_pos(&mut host, "tolerance");
            t += 1_000 * ms;
            let mut resets = 0usize;
            let mut dismissed = false;
            for (id, phase, pos, dt) in [
                (51, ContactPhase::Down, label, 0),
                (51, ContactPhase::Up, label, 30),
                (52, ContactPhase::Down, label, 60),
                (52, ContactPhase::Move, [label[0], label[1] + 18.0], 16),
                (52, ContactPhase::Move, [label[0], label[1] + 48.0], 16),
                (52, ContactPhase::Move, [label[0], label[1] + 84.0], 16),
                (52, ContactPhase::Up, [label[0], label[1] + 84.0], 16),
            ] {
                t += dt * ms;
                let acts: Vec<_> = host.touch_event(id, phase, pos, port, t).into_ui_actions().collect();
                resets += acts.iter().filter(|a| is_reset(a)).count();
                dismissed |= acts.iter().any(is_dismiss);
                sync_host_at(&mut s, &mut host, &mut snap, &mut t, port, acts);
            }
            assert_eq!(resets, 0, "portrait Fill Tolerance label tap+drag must emit 0 resets");
            assert!(dismissed, "portrait Fill Tolerance label tap+drag down must drag and dismiss sheet");
            assert!((setting_value(&s, "tolerance") - 0.65).abs() < 1e-3, "portrait Fill Tolerance label tap+drag must preserve value");
        }

        {
            let (mut s, mut host, mut snap, mut t) = setup_phone_fill(port);
            let label = drawer_row_label_pos(&mut host, "tolerance");
            t += 1_000 * ms;
            let d1: Vec<_> = host.touch_event(61, ContactPhase::Down, label, port, t).into_ui_actions().collect();
            sync_host_at(&mut s, &mut host, &mut snap, &mut t, port, d1);
            t += 30 * ms;
            let u1: Vec<_> = host.touch_event(61, ContactPhase::Up, label, port, t).into_ui_actions().collect();
            sync_host_at(&mut s, &mut host, &mut snap, &mut t, port, u1);
            t += 60 * ms;
            let d2: Vec<_> = host.touch_event(62, ContactPhase::Down, label, port, t).into_ui_actions().collect();
            assert_eq!(d2.iter().filter(|a| is_reset(a)).count(), 0, "portrait Fill Tolerance clean pair must not reset on Down");
            sync_host_at(&mut s, &mut host, &mut snap, &mut t, port, d2);
            t += 40 * ms;
            let u2: Vec<_> = host.touch_event(62, ContactPhase::Up, label, port, t).into_ui_actions().collect();
            assert_eq!(u2.iter().filter(|a| is_reset(a)).count(), 1, "portrait Fill Tolerance clean pair must emit exactly 1 reset on Up");
            sync_host_at(&mut s, &mut host, &mut snap, &mut t, port, u2);
            assert!((setting_value(&s, "tolerance") - 0.1).abs() < 1e-3, "portrait Fill Tolerance clean pair restores default");
        }

        {
            let (mut s, mut host, mut snap, mut t) = setup_phone_fill(port);
            let label = drawer_row_label_pos(&mut host, "tolerance");
            t += 1_000 * ms;
            let d1: Vec<_> = host.touch_event(71, ContactPhase::Down, label, port, t).into_ui_actions().collect();
            sync_host_at(&mut s, &mut host, &mut snap, &mut t, port, d1);
            t += 30 * ms;
            let u1: Vec<_> = host.touch_event(71, ContactPhase::Up, label, port, t).into_ui_actions().collect();
            sync_host_at(&mut s, &mut host, &mut snap, &mut t, port, u1);
            t += 60 * ms;
            let d2: Vec<_> = host.touch_event(72, ContactPhase::Down, label, port, t).into_ui_actions().collect();
            assert_eq!(d2.iter().filter(|a| is_reset(a)).count(), 0, "portrait Fill Tolerance cancel case must not reset on Down");
            sync_host_at(&mut s, &mut host, &mut snap, &mut t, port, d2);
            t += 40 * ms;
            let c2: Vec<_> = host.touch_event(72, ContactPhase::Cancel, label, port, t).into_ui_actions().collect();
            assert_eq!(c2.iter().filter(|a| is_reset(a)).count(), 0, "portrait Fill Tolerance cancelled second contact must emit 0 resets");
            sync_host_at(&mut s, &mut host, &mut snap, &mut t, port, c2);
            assert!((setting_value(&s, "tolerance") - 0.65).abs() < 1e-3);
        }

        {
            let (mut s, mut host, mut snap, mut t) = setup_phone_fill(port);
            let tol_label = drawer_row_label_pos(&mut host, "tolerance");
            let cg_label = drawer_row_label_pos(&mut host, "close-gaps");
            t += 1_000 * ms;
            let d1: Vec<_> = host.touch_event(81, ContactPhase::Down, tol_label, port, t).into_ui_actions().collect();
            sync_host_at(&mut s, &mut host, &mut snap, &mut t, port, d1);
            t += 30 * ms;
            let u1: Vec<_> = host.touch_event(81, ContactPhase::Up, tol_label, port, t).into_ui_actions().collect();
            sync_host_at(&mut s, &mut host, &mut snap, &mut t, port, u1);
            t += 60 * ms;
            let d2: Vec<_> = host.touch_event(82, ContactPhase::Down, tol_label, port, t).into_ui_actions().collect();
            assert_eq!(d2.iter().filter(|a| is_reset(a)).count(), 0, "portrait Fill Tolerance interruption must not reset on Down");
            sync_host_at(&mut s, &mut host, &mut snap, &mut t, port, d2);
            t += 10 * ms;
            let md: Vec<_> = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, cg_label, port, t)).into_ui_actions().collect();
            sync_host_at(&mut s, &mut host, &mut snap, &mut t, port, md);
            t += 10 * ms;
            let u2: Vec<_> = host.touch_event(82, ContactPhase::Up, tol_label, port, t).into_ui_actions().collect();
            assert_eq!(u2.iter().filter(|a| is_reset(a)).count(), 0, "portrait Fill Tolerance interrupted pair must emit 0 resets on lift");
            sync_host_at(&mut s, &mut host, &mut snap, &mut t, port, u2);
            t += 10 * ms;
            let mc: Vec<_> = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Cancel, cg_label, port, t)).into_ui_actions().collect();
            sync_host_at(&mut s, &mut host, &mut snap, &mut t, port, mc);
            assert!((setting_value(&s, "tolerance") - 0.65).abs() < 1e-3);
        }
    }

    #[test]
    fn phone_rectangle_bar_with_perspective_keeps_corner_radius_and_tile_sized_one_to_one() {
        let port = [412.0, 891.0];
        let (mut s, mut host, mut snap, mut t) = preset_host(Platform::Android, layer_ui::WorkspacePreset::Painter, port);
        let mut init = vec![
            UiAction::Layer { action: layer_ui::LayerAction::Tool { tool: layer_ui::LayerCanvasTool::Ruler { kind: layer_ui::RulerKind::Perspective } } },
            UiAction::Ruler { action: layer_ui::RulerAction::PerspectivePreset { preset: layer_core::PerspectivePreset::TwoPoint } },
            UiAction::Layer { action: layer_ui::LayerAction::Tool { tool: layer_ui::LayerCanvasTool::Figure { shape: layer_ui::FigureShape::Rectangle, paint: layer_ui::FigurePaint::Outline } } },
        ];
        if !s.command(CommandId::ShowToolSettingsBar).selected {
            init.insert(0, UiAction::Invoke { command: CommandId::ShowToolSettingsBar });
        }
        sync_host_at(&mut s, &mut host, &mut snap, &mut t, port, init);
        let fit = snap.settings_bar_fit.as_ref().as_ref().expect("phone rectangle settings bar fit");
        let ids: Vec<&str> = fit.items.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, vec!["figure-mode", "figure_square", "perspective-face", "size", "figure_corner_radius"]);
        assert!(fit.more.width > 0.0);
        let sq = fit.items.iter().find(|r| r.id == "figure_square").unwrap();
        assert!((sq.bounds.width - sq.bounds.height).abs() < 0.5, "1:1 toggle uses icon tile: {:?}", sq.bounds);
    }

    #[test]
    fn brush_guides_split_button_works_in_settings_bar_phone_360_tool_panel_and_photo_toolbar_in_light_and_dark() {
        let find_snap_toggle = |host: &WorkspaceHost| -> (Rect, Panel) {
            host.latest_layout().hits.iter().find_map(|(r, h)| {
                host.latest_layout().parts.with_panel(*h, |panel, part| {
                    let action = part.button_action()?;
                    let inner = match action.unscoped() {
                        UiAction::Control { input } => input.inner_action().unwrap_or(action),
                        other => other,
                    };
                    (part.split_menu().is_some() && *inner == UiAction::Invoke { command: CommandId::SnapRulers })
                        .then_some((*r, panel))
                }).flatten()
            }).expect("brush guides SnapRulers toggle")
        };
        let find_guides_arrow = |host: &WorkspaceHost| -> Rect {
            host.latest_layout().hits.iter().find_map(|(r, h)| {
                host.latest_layout().parts.with_panel(*h, |_, part| match part {
                    PanelPart::Menu { source: crate::popup::MenuSource::Published(crate::popup::AppPopupKey::CanvasBarMenu { id: layer_ui::CanvasBarMenuId::Named(layer_ui::CanvasBarMenu::Guides), .. }), .. } => Some(*r),
                    PanelPart::Menu { source: crate::popup::MenuSource::Frozen(_, model), .. } if model.title == "Guides" => Some(*r),
                    _ => None,
                }).flatten()
            }).expect("brush guides split menu arrow")
        };
        let center = |r: Rect| [r.x + r.width * 0.5, r.y + r.height * 0.5];
        let sync_settled = |s: &mut UiSession<TestRenderer>, host: &mut WorkspaceHost, snap: &mut Arc<UiSnapshot>, t: &mut u64, vp: [f32; 2], actions: Vec<UiAction>| {
            sync_host_at(s, host, snap, t, vp, actions);
            *t += 500_000_000;
            let _ = host.build_scene(vp, 1.0, Some(true), *t);
        };

        for dark in [false, true] {
            let theme = Some(if dark { layer_ui::Theme::Dark } else { layer_ui::Theme::Light });
            let vp = [1440.0, 900.0];
            let (mut s, mut host, mut snap, mut t) = preset_host(Platform::Gtk, layer_ui::WorkspacePreset::Painter, vp);
            let chosen_brush = layer_core::DefaultBrushPreset::HogFlat as u32;
            let mut setup = vec![
                UiAction::SetTheme { theme },
                UiAction::SelectBrush { id: chosen_brush },
            ];
            if !s.command(CommandId::ShowToolSettingsBar).selected {
                setup.push(UiAction::Invoke { command: CommandId::ShowToolSettingsBar });
            }
            sync_settled(&mut s, &mut host, &mut snap, &mut t, vp, setup);
            let before_xs: Vec<f32> = snap.settings_bar_fit.as_ref().as_ref().unwrap().items.iter().map(|i| i.bounds.x).collect();
            assert!(!before_xs.is_empty());

            sync_settled(&mut s, &mut host, &mut snap, &mut t, vp, vec![
                UiAction::Layer { action: layer_ui::LayerAction::Tool { tool: layer_ui::LayerCanvasTool::Ruler { kind: layer_ui::RulerKind::Perspective } } },
                UiAction::SelectBrush { id: chosen_brush },
            ]);
            let fit = snap.settings_bar_fit.as_ref().as_ref().unwrap();
            assert_eq!(fit.items.last().unwrap().id, layer_ui::BRUSH_GUIDES_SETTING_ID);
            let after_xs: Vec<f32> = fit.items[..before_xs.len()].iter().map(|i| i.bounds.x).collect();
            assert_eq!(after_xs, before_xs);

            let (toggle_r, _) = find_snap_toggle(&host);
            let arrow_r = find_guides_arrow(&host);
            assert!((toggle_r.max_x() - arrow_r.x).abs() < 0.5);
            assert!(s.command(CommandId::SnapRulers).selected);

            t += 10_000_000;
            let tap_acts: Vec<_> = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, center(toggle_r), vp, t)).into_ui_actions()
                .chain(host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, center(toggle_r), vp, t + 1)).into_ui_actions())
                .collect();
            sync_settled(&mut s, &mut host, &mut snap, &mut t, vp, tap_acts);
            assert!(!s.command(CommandId::SnapRulers).selected);

            let (toggle_r, _) = find_snap_toggle(&host);
            let arrow_r = find_guides_arrow(&host);
            t += 10_000_000;
            host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, center(arrow_r), vp, t));
            assert!(host.active_menu_popup().is_some());
            assert!(host.close_menu_popup().needs_rebuild);

            t += 10_000_000;
            let sec = ctk::SecondaryClickEvent { source: ctk::PointerSource::Mouse { button: MouseButton::Secondary }, pos: center(toggle_r), modifiers: Default::default(), now_ns: t };
            assert!(host.secondary_click_for_scene(sec, 0, None).popup_changed);
            assert!(host.active_menu_popup().is_some());
            assert!(!s.command(CommandId::SnapRulers).selected);
            assert!(host.close_menu_popup().needs_rebuild);

            t += 10_000_000;
            let down = host.touch_event(41, ContactPhase::Down, center(toggle_r), vp, t);
            assert!(down.ui_actions().next().is_none());
            let held = host.tick_timers(t + ctk::LONG_PRESS_NS);
            assert!(held.popup_changed && host.active_menu_popup().is_some());
            let up = host.touch_event(41, ContactPhase::Up, center(toggle_r), vp, t + ctk::LONG_PRESS_NS + 1_000_000);
            assert!(up.ui_actions().next().is_none());
            assert!(!s.command(CommandId::SnapRulers).selected);
            let adjust = host.active_menu_popup().unwrap().items.last().unwrap().action.clone().unwrap();
            assert!(host.close_menu_popup().needs_rebuild);
            sync_settled(&mut s, &mut host, &mut snap, &mut t, vp, vec![adjust]);
            assert!(matches!(s.state().layer_tools.tool, layer_ui::LayerCanvasTool::Ruler { .. }));
            sync_settled(&mut s, &mut host, &mut snap, &mut t, vp, vec![UiAction::PreviousTool]);
            assert_eq!(s.state().layer_tools.tool, layer_ui::LayerCanvasTool::Paint);
            assert_eq!(s.state().brush.preset, chosen_brush);

            let phone_vp = [360.0, 740.0];
            let (mut ps, mut phost, mut psnap, mut pt) = preset_host(Platform::Android, layer_ui::WorkspacePreset::Painter, phone_vp);
            let mut pbase = vec![
                UiAction::SetTheme { theme },
                UiAction::Invoke { command: CommandId::Pen },
            ];
            if !ps.command(CommandId::ShowToolSettingsBar).selected {
                pbase.insert(1, UiAction::Invoke { command: CommandId::ShowToolSettingsBar });
            }
            sync_settled(&mut ps, &mut phost, &mut psnap, &mut pt, phone_vp, pbase);
            let pfit_before = psnap.settings_bar_fit.as_ref().as_ref().expect("phone brush bar fit before guides").clone();
            let smooth_before = pfit_before.items.iter().find(|i| i.id == "smoothing_strength").expect("Smoothing before guides").bounds.width;
            assert!(smooth_before >= 230.0, "Smoothing starts near full lone-slider width: {smooth_before}");

            sync_settled(&mut ps, &mut phost, &mut psnap, &mut pt, phone_vp, vec![
                UiAction::Layer { action: layer_ui::LayerAction::Tool { tool: layer_ui::LayerCanvasTool::Ruler { kind: layer_ui::RulerKind::Perspective } } },
                UiAction::Invoke { command: CommandId::Pen },
            ]);
            let pfit = psnap.settings_bar_fit.as_ref().as_ref().expect("phone brush bar fit");
            assert_eq!(pfit.items.last().unwrap().id, layer_ui::BRUSH_GUIDES_SETTING_ID);
            assert!(pfit.more.width > 0.0);
            let smooth_after = pfit.items.iter().find(|i| i.id == "smoothing_strength").expect("Smoothing after guides").bounds.width;
            assert!(smooth_after >= 210.0, "Smoothing keeps its room alongside magnet at 360px: {smooth_after}");
            assert!(pfit.size[0] >= pfit_before.size[0], "bar widens rather than shrinking when magnet joins: {} vs {}", pfit.size[0], pfit_before.size[0]);
            let (ptoggle, _) = find_snap_toggle(&phost);
            assert!(ptoggle.x > 225.0, "magnet sits past former Smoothing track at x=222: {ptoggle:?}");
            let _ = find_guides_arrow(&phost);

            let tall = [1440.0, 1200.0];
            let (mut is, mut ihost, mut isnap, mut it) = preset_host(Platform::Gtk, layer_ui::WorkspacePreset::Illustrator, tall);
            sync_settled(&mut is, &mut ihost, &mut isnap, &mut it, tall, vec![
                UiAction::SetTheme { theme },
                UiAction::Layer { action: layer_ui::LayerAction::Tool { tool: layer_ui::LayerCanvasTool::Ruler { kind: layer_ui::RulerKind::Perspective } } },
                UiAction::Invoke { command: CommandId::Pen },
            ]);
            let (panel_toggle, panel_id) = find_snap_toggle(&ihost);
            assert_eq!(panel_id, Panel::ToolSettings);
            let panel_arrow = find_guides_arrow(&ihost);
            assert!((panel_toggle.max_x() - panel_arrow.x).abs() < 0.5);
            it += 10_000_000;
            ihost.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, center(panel_arrow), tall, it));
            let none_act = ihost.active_menu_popup().expect("tool panel guides menu").items.iter()
                .find(|i| i.label == "None").and_then(|i| i.action.clone()).expect("None menu item");
            assert!(ihost.close_menu_popup().needs_rebuild);
            sync_settled(&mut is, &mut ihost, &mut isnap, &mut it, tall, vec![none_act]);
            let panel_menu = isnap.tool_panel.rows.iter().find_map(|row| match row {
                layer_ui::ToolPanelRow::Check(cmd) if cmd.command == CommandId::SnapRulers => cmd.menu.as_deref(),
                _ => None,
            }).expect("tool panel guides menu");
            assert!(panel_menu.sections[0].iter().any(|i| i.label == "None" && i.selected == Some(true)));

            let (mut phs, mut phhost, mut phsnap, mut pht) = preset_host(Platform::Gtk, layer_ui::WorkspacePreset::Photographer, vp);
            sync_settled(&mut phs, &mut phhost, &mut phsnap, &mut pht, vp, vec![
                UiAction::SetTheme { theme },
                UiAction::Layer { action: layer_ui::LayerAction::Tool { tool: layer_ui::LayerCanvasTool::Ruler { kind: layer_ui::RulerKind::Perspective } } },
                UiAction::Invoke { command: CommandId::Pen },
            ]);
            let (bar_toggle, _) = find_snap_toggle(&phhost);
            let bar_arrow = find_guides_arrow(&phhost);
            assert!((bar_toggle.max_x() - bar_arrow.x).abs() < 0.5);
            pht += 10_000_000;
            phhost.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, center(bar_arrow), vp, pht));
            assert!(phhost.active_menu_popup().is_some());
        }
    }

    #[test]
    fn snap_on_hides_hardness_from_phone_bar_and_keeps_it_dimmed_on_desktop() {
        let phone_vp = [360.0, 760.0];
        let (mut s, mut host, mut snap, mut t) = preset_host(Platform::Android, layer_ui::WorkspacePreset::Painter, phone_vp);
        sync_host_at(&mut s, &mut host, &mut snap, &mut t, phone_vp, vec![
            UiAction::Invoke { command: CommandId::SelectionBrush },
            UiAction::Phone { action: layer_ui::PhoneAction::SelectionToolBar },
        ]);
        let bar_off = s.state().settings_bar.as_ref().expect("phone settings bar with snap off");
        assert!(bar_off.items.iter().any(|i| i.setting_id() == Some("selection_brush_hardness")));
        assert!(bar_off.entries.iter().any(|e| e.id == "selection_brush_hardness" && e.item.is_some()));

        sync_host_at(&mut s, &mut host, &mut snap, &mut t, phone_vp, vec![
            UiAction::Invoke { command: CommandId::SelectionSnap },
        ]);
        let bar_on = s.state().settings_bar.as_ref().expect("phone settings bar with snap on");
        assert!(!bar_on.items.iter().any(|i| i.setting_id() == Some("selection_brush_hardness")));
        assert!(bar_on.entries.iter().any(|e| e.id == "selection_brush_hardness" && e.item.is_none()));

        sync_host_at(&mut s, &mut host, &mut snap, &mut t, phone_vp, vec![
            UiAction::Invoke { command: CommandId::SelectionSnap },
        ]);
        let bar_back = s.state().settings_bar.as_ref().expect("phone settings bar back to snap off");
        assert!(bar_back.items.iter().any(|i| i.setting_id() == Some("selection_brush_hardness")));

        let desktop_vp = [1280.0, 800.0];
        let (mut ds, mut dhost, mut dsnap, mut dt) = preset_host(Platform::Gtk, layer_ui::WorkspacePreset::Painter, desktop_vp);
        sync_host_at(&mut ds, &mut dhost, &mut dsnap, &mut dt, desktop_vp, vec![
            UiAction::Invoke { command: CommandId::SelectionBrush },
            UiAction::Invoke { command: CommandId::SelectionSnap },
        ]);
        let dbar = ds.state().settings_bar.as_ref().expect("desktop settings bar with snap on");
        let hardness = dbar
            .items
            .iter()
            .find(|i| i.setting_id() == Some("selection_brush_hardness"))
            .expect("Hardness stays on desktop bar with snap on");
        assert!(matches!(&hardness.option, layer_ui::ToolOption::Numeric(f) if f.details.disabled));
    }

    #[test]
    fn bar_full_line_follows_eye_drag_resize_and_rotation_and_skips_keyboard_move() {
        let find_full_line = |host: &mut WorkspaceHost, vp: [f32; 2], t: u64| {
            let built = host.build_scene(vp, 1.0, Some(true), t);
            built.scene.display_list.commands.iter().find_map(|c| match c {
                ctk_scene::DrawCmd::TextRun(run) if run.text.as_ref() == "Bar is full" => Some(run.rect),
                _ => None,
            })
        };

        let wide_vp = [1280.0, 800.0];
        let narrow_vp = [440.0, 800.0];
        let (mut s, mut host, mut snap, mut rev) = sketch_host_on(Platform::Windows, wide_vp);
        s.set_viewport(wide_vp, [1280, 800]).unwrap();
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, wide_vp, [
            UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Pencil as u32 },
        ]);
        let bar = snap.bar_view(CanvasBarSlot::Settings).unwrap();
        let key = bar.key.as_deref().unwrap().to_owned();
        let sliders: Vec<String> = bar.entries.iter()
            .filter(|e| e.item.as_ref().and_then(|i| i.setting.as_ref()).is_some_and(|st| matches!(st.face, CanvasBarFace::ScalarGlyph | CanvasBarFace::ScalarName)))
            .map(|e| e.id.clone())
            .take(5)
            .collect();
        assert_eq!(sliders.len(), 5);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, wide_vp, [
            UiAction::Customize {
                action: CustomizationAction::SetBarSettings {
                    key: key.clone(),
                    entries: sliders.iter().map(|id| BarEntry { id: id.clone(), visible: true }).collect(),
                },
            },
        ]);
        let (_, more_r) = a11y_bounds(&mut host, "settings-bar-more").unwrap();
        let open = click_center(&mut host, more_r, 100);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, wide_vp, open.into_ui_actions());
        rev += 10_000_000;
        assert!(find_full_line(&mut host, wide_vp, rev).is_none(), "all five sliders fit on wide bar");

        let resize_ch = s.set_viewport(narrow_vp, [440, 800]).unwrap();
        rev += 1;
        snap = Arc::new(snap.publish_session(&mut s, resize_ch, rev));
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, narrow_vp, []);
        rev += 10_000_000;
        let line_narrow = find_full_line(&mut host, narrow_vp, rev).expect("Bar is full shown after narrowing window");
        let fit_count = snap.settings_bar_fit.as_ref().as_ref().unwrap().items.len();
        assert!(fit_count < 5);
        let (_, last_fit_eye) = a11y_bounds(&mut host, &format!("settings-bar-eye-{}", sliders[fit_count - 1])).unwrap();
        let (_, first_drop_eye) = a11y_bounds(&mut host, &format!("settings-bar-eye-{}", sliders[fit_count])).unwrap();
        assert!(line_narrow.y > last_fit_eye.max_y() && line_narrow.max_y() < first_drop_eye.y);

        let moved = step_bar_entry(snap.bar_view(CanvasBarSlot::Settings).unwrap(), hash_key(sliders[fit_count].as_str()), -1).unwrap();
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, narrow_vp, [moved]);
        let reordered: Vec<&str> = snap.bar_view(CanvasBarSlot::Settings).unwrap().entries.iter().take(fit_count + 1).map(|e| e.id.as_str()).collect();
        assert_eq!(reordered[fit_count - 1], sliders[fit_count].as_str());

        let (_, eye0) = a11y_bounds(&mut host, &format!("settings-bar-eye-{}", sliders[0])).unwrap();
        let hide0 = click_center(&mut host, eye0, 200);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, narrow_vp, hide0.into_ui_actions());
        let (_, eye1) = a11y_bounds(&mut host, &format!("settings-bar-eye-{}", sliders[1])).unwrap();
        let hide1 = click_center(&mut host, eye1, 300);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, narrow_vp, hide1.into_ui_actions());
        let (_, eye2) = a11y_bounds(&mut host, &format!("settings-bar-eye-{}", sliders[2])).unwrap();
        let hide2 = click_center(&mut host, eye2, 400);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, narrow_vp, hide2.into_ui_actions());
        rev += 10_000_000;
        assert!(find_full_line(&mut host, narrow_vp, rev).is_none(), "hiding rows until rest fit removes line at once");

        let portrait = [360.0, 760.0];
        let landscape = [760.0, 360.0];
        let (mut ps, mut phost, mut psnap, mut pt) = preset_host(Platform::Android, layer_ui::WorkspacePreset::Painter, portrait);
        sync_host_at(&mut ps, &mut phost, &mut psnap, &mut pt, portrait, vec![
            UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Pencil as u32 },
            UiAction::Invoke { command: CommandId::ShowToolSettingsBar },
            UiAction::Customize {
                action: CustomizationAction::SetBarSettings {
                    key,
                    entries: sliders.iter().map(|id| BarEntry { id: id.clone(), visible: true }).collect(),
                },
            },
            UiAction::Phone { action: layer_ui::PhoneAction::SettingsBar { context: None, sheet: None } },
        ]);
        pt += 1_000_000_000;
        assert!(find_full_line(&mut phost, portrait, pt).is_some(), "phone portrait sheet shows Bar is full");
        let rot_ch = ps.set_viewport(landscape, [760, 360]).unwrap();
        pt += 1;
        psnap = Arc::new(psnap.publish_session(&mut ps, rot_ch, pt));
        sync_host_at(&mut ps, &mut phost, &mut psnap, &mut pt, landscape, vec![]);
        pt += 1_000_000_000;
        assert!(find_full_line(&mut phost, landscape, pt).is_none(), "rotating to landscape widens bar and clears line at once");
    }

    #[test]
    fn command_row_name_activates_by_mouse_pen_and_finger_with_one_icon() {
        let vp = [1280.0, 800.0];
        let (mut s, mut host, mut snap, mut rev) = sketch_host(vp);
        s.set_viewport(vp, [1280, 800]).unwrap();
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, [
            UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Pencil as u32 },
        ]);
        let default_smoothing = s.state().tool_settings.iter().find(|c| c.id == "smoothing_strength").unwrap().value;
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, [
            UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.5 },
        ]);
        let (_, more_r) = a11y_bounds(&mut host, "settings-bar-more").unwrap();
        let open = click_center(&mut host, more_r, 100);
        sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, open.into_ui_actions());

        for (i, kind) in ["mouse", "pen", "finger"].into_iter().enumerate() {
            sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, [
                UiAction::SetToolSetting { id: "smoothing_strength".into(), value: 0.5 + 0.1 * i as f32 },
            ]);
            rev += 10_000_000;
            let built = host.build_scene(vp, 1.0, Some(true), rev);
            let name_r = built.scene.display_list.commands.iter().find_map(|c| match c {
                ctk_scene::DrawCmd::TextRun(run) if run.text.as_ref() == "Reset Brush" => Some(c.world_bounds(&built.scene.transforms)),
                _ => None,
            }).expect("Reset Brush name in popover");
            let row_icons = built.scene.display_list.commands.iter().filter(|c| match c {
                ctk_scene::DrawCmd::Icon { icon, .. } if icon.as_str() == "reset" => {
                    let b = c.world_bounds(&built.scene.transforms);
                    (b.y + b.height * 0.5 - (name_r.y + name_r.height * 0.5)).abs() < 12.0
                }
                _ => false,
            }).count();
            assert_eq!(row_icons, 1, "{kind}: Reset Brush shows its icon once, not twice");
            let pt = [name_r.x + name_r.width * 0.5, name_r.y + name_r.height * 0.5];
            let t0 = rev + 100;
            let (down, up) = match kind {
                "mouse" => (
                    PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pt, vp, t0),
                    PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, pt, vp, t0 + 10),
                ),
                "pen" => (
                    PointerEvent::pen(1, PointerPhase::Down, pt, vp, t0),
                    PointerEvent::pen(1, PointerPhase::Up, pt, vp, t0 + 10),
                ),
                _ => (
                    PointerEvent::touch(1 + i as u64, PointerPhase::Down, pt, vp, t0),
                    PointerEvent::touch(1 + i as u64, PointerPhase::Up, pt, vp, t0 + 10),
                ),
            };
            let mut acts: Vec<_> = host.dispatch_pointer(down).into_ui_actions().collect();
            acts.extend(host.dispatch_pointer(up).into_ui_actions());
            assert!(!acts.is_empty(), "{kind}: tapping Reset Brush name dispatches action");
            sync_sketch(&mut s, &mut host, &mut snap, &mut rev, vp, acts);
            let after = s.state().tool_settings.iter().find(|c| c.id == "smoothing_strength").unwrap().value;
            assert!((after - default_smoothing).abs() < 0.01, "{kind}: Reset Brush restored smoothing");
        }
    }

    #[test]
    fn selection_bar_drawer_menus_dividers_and_phone_sheet() {
        let vp = [1280.0, 800.0];
        let (mut s, mut host, mut snap, mut rev) = sketch_host(vp);
        s.set_viewport(vp, [1280, 800]).unwrap();
        let sync_sel = |s: &mut UiSession<TestRenderer>, host: &mut WorkspaceHost, snap: &mut Arc<layer_ui::UiSnapshot>, rev: &mut u64, acts: Vec<UiAction>| {
            sync_sketch(s, host, snap, rev, vp, acts);
            if let Some(shown) = s.canvas_bar_presentation().copied() {
                sync_sketch(s, host, snap, rev, vp, [UiAction::RevealCanvasBar { context: shown.context, hold: shown.hold }]);
            }
            let built = host.build_scene(vp, 1.0, Some(true), *rev + 10);
            *rev += 20;
            built
        };
        let click_a11y = |host: &mut WorkspaceHost, author: &str, t: u64| {
            let (node, _) = a11y_bounds(host, author).unwrap_or_else(|| panic!("missing {author}"));
            host.apply_accessibility_action(accesskit::ActionRequest {
                action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: node, data: None,
            }, t)
        };
        sync_sel(&mut s, &mut host, &mut snap, &mut rev, vec![
            UiAction::Invoke { command: CommandId::RectangleSelect },
            UiAction::Invoke { command: CommandId::SelectAll },
        ]);
        let _ = click_a11y(&mut host, "canvas-bar-more", rev + 1);
        let built = host.build_scene(vp, 1.0, Some(true), rev + 2);
        assert!(built.scene.display_list.commands.iter().any(|c| matches!(c, ctk_scene::DrawCmd::TextRun(r) if r.text.as_ref() == "Selection")));
        assert!(built.scene.display_list.commands.iter().any(|c| matches!(c, ctk_scene::DrawCmd::TextRun(r) if r.text.as_ref() == "Ctrl+T")));
        let (_, add_r) = a11y_bounds(&mut host, "settings-bar-add-divider").unwrap();
        let (_, reset_r) = a11y_bounds(&mut host, "settings-bar-reset").unwrap();
        assert!(add_r.max_x() < reset_r.x);

        let tree = host.build_accessibility_tree();
        let (_, mask_node) = tree.nodes.iter().find(|(_, n)| n.author_id() == Some("settings-bar-popover-mask")).unwrap();
        assert_eq!(mask_node.label(), Some("Mask"));
        let mr = mask_node.bounds().unwrap();
        let mpt = [(mr.x0 + mr.x1) as f32 * 0.5, (mr.y0 + mr.y1) as f32 * 0.5];
        host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, mpt, vp, rev + 3));
        assert!(host.active_menu_popup().is_none(), "hover never opens selection menu");
        let opened = click_a11y(&mut host, "settings-bar-popover-mask", rev + 4);
        assert!(opened.popup_changed && host.active_menu_popup().is_some());
        assert_eq!(host.active_menu_popup().unwrap().placement_side, ctk::PlacementSide::Right);

        let esc = key_press(ctk::text_edit::KEYSYM_ESCAPE, "");
        host.key_event(&esc, rev + 5);
        assert!(host.active_menu_popup().is_none(), "Escape closes submenu first");
        assert!(a11y_bounds(&mut host, "settings-bar-reset").is_some(), "popover stays open");

        click_a11y(&mut host, "settings-bar-popover-mask", rev + 6);
        let qm_item = host.active_menu_popup().unwrap().items.iter().find(|i| i.label.contains("Quick Mask")).unwrap().rect;
        let qm_out = host.popup_pointer_click(host.menu_row_center(qm_item));
        assert!(qm_out.ui_actions().any(|a| matches!(a, UiAction::Control { input } if matches!(input.inner_action(), Some(UiAction::Invoke { command: CommandId::QuickMask })))));
        sync_sel(&mut s, &mut host, &mut snap, &mut rev, qm_out.into_ui_actions().collect());
        assert!(host.active_menu_popup().is_none() && a11y_bounds(&mut host, "settings-bar-reset").is_none());

        sync_sel(&mut s, &mut host, &mut snap, &mut rev, vec![UiAction::Invoke { command: CommandId::QuickMask }]);
        click_a11y(&mut host, "canvas-bar-more", rev + 1);
        host.build_scene(vp, 1.0, Some(true), rev + 2);
        let (_, mask_r) = a11y_bounds(&mut host, "settings-bar-popover-mask").unwrap();
        let _ = host.scroll_event([mask_r.x + 10.0, mask_r.y + 10.0], [0.0, 2000.0], rev + 2);
        host.build_scene(vp, 1.0, Some(true), rev + 3);
        let out_check = click_a11y(&mut host, "settings-bar-popover-selection_outline", rev + 4);
        sync_sel(&mut s, &mut host, &mut snap, &mut rev, out_check.into_ui_actions().collect());
        assert!(a11y_bounds(&mut host, "settings-bar-reset").is_some(), "Selection Outline keeps list open");
        let _ = host.scroll_event([mask_r.x + 10.0, mask_r.y + 10.0], [0.0, -2000.0], rev + 5);
        host.key_event(&esc, rev + 6);

        let ret = key_press(ctk::text_edit::KEYSYM_RETURN, "");
        let home = key_press(ctk::text_edit::KEYSYM_HOME, "");
        let down = key_press(ctk::text_edit::KEYSYM_DOWN, "");
        for (idx, mode) in ["pointer", "touch", "key", "a11y"].into_iter().enumerate() {
            click_a11y(&mut host, "canvas-bar-more", rev + 1);
            host.build_scene(vp, 1.0, Some(true), rev + 2);
            let (inv_node, inv_r) = a11y_bounds(&mut host, "settings-bar-popover-invert").unwrap();
            let pt = [inv_r.x + inv_r.width * 0.5, inv_r.y + inv_r.height * 0.5];
            let acts: Vec<_> = match mode {
                "pointer" => {
                    let mut a: Vec<_> = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pt, vp, rev + 3)).into_ui_actions().collect();
                    a.extend(host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, pt, vp, rev + 4)).into_ui_actions());
                    a
                }
                "touch" => {
                    let mut a: Vec<_> = host.dispatch_pointer(PointerEvent::touch(10 + idx as u64, PointerPhase::Down, pt, vp, rev + 3)).into_ui_actions().collect();
                    a.extend(host.dispatch_pointer(PointerEvent::touch(10 + idx as u64, PointerPhase::Up, pt, vp, rev + 4)).into_ui_actions());
                    a
                }
                "key" => {
                    host.set_focused_a11y_node_keyboard(Some(inv_node));
                    host.key_event(&ret, rev + 3).into_ui_actions().collect()
                }
                _ => click_a11y(&mut host, "settings-bar-popover-invert", rev + 3).into_ui_actions().collect(),
            };
            assert!(!acts.is_empty(), "list row {mode} dispatches");
            sync_sel(&mut s, &mut host, &mut snap, &mut rev, acts);
            assert!(a11y_bounds(&mut host, "settings-bar-reset").is_none(), "list row {mode} closes list");

            click_a11y(&mut host, "canvas-bar-more", rev + 1);
            host.build_scene(vp, 1.0, Some(true), rev + 2);
            click_a11y(&mut host, "settings-bar-popover-mask", rev + 3);
            rev += 500_000_000;
            host.build_scene(vp, 1.0, Some(true), rev + 4);
            let leaf = host.active_menu_popup().unwrap().items.iter().find(|i| i.label.contains("Quick Mask")).unwrap().rect;
            let lpt = host.menu_row_center(leaf);
            let sub_acts: Vec<_> = match mode {
                "pointer" => host.popup_pointer_click(lpt).into_ui_actions().collect(),
                "touch" => {
                    let src = ctk::PointerSource::Touch { id: 20 + idx as u64 };
                    let mut a: Vec<_> = host.popup_touch(src, PointerPhase::Down, lpt, rev + 5, rev + 5).into_ui_actions().collect();
                    a.extend(host.popup_touch(src, PointerPhase::Up, lpt, rev + 6, rev + 6).into_ui_actions());
                    a
                }
                "key" => {
                    host.key_event(&home, rev + 5);
                    host.key_event(&down, rev + 6);
                    host.key_event(&down, rev + 7);
                    host.key_event(&ret, rev + 8).into_ui_actions().collect()
                }
                _ => {
                    let qm_node = host.build_accessibility_tree().nodes.into_iter()
                        .find(|(_, n)| n.role() == accesskit::Role::MenuItem && n.label().is_some_and(|l| l.contains("Quick Mask"))).unwrap().0;
                    host.apply_accessibility_action(accesskit::ActionRequest {
                        action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: qm_node, data: None,
                    }, rev + 5).into_ui_actions().collect()
                }
            };
            assert!(!sub_acts.is_empty(), "submenu row {mode} dispatches");
            sync_sel(&mut s, &mut host, &mut snap, &mut rev, sub_acts);
            assert!(host.active_menu_popup().is_none() && a11y_bounds(&mut host, "settings-bar-reset").is_none(), "submenu row {mode} closes both");
            sync_sel(&mut s, &mut host, &mut snap, &mut rev, vec![UiAction::Invoke { command: CommandId::QuickMask }]);
        }

        let layer_id = s.state().layers.iter().find(|l| l.editing).unwrap().id;
        sync_sel(&mut s, &mut host, &mut snap, &mut rev, vec![
            UiAction::Layer { action: layer_ui::LayerAction::Lock { id: layer_id, value: true } },
        ]);
        click_a11y(&mut host, "canvas-bar-more", rev + 1);
        host.build_scene(vp, 1.0, Some(true), rev + 2);
        let (_, inv_scroll_r) = a11y_bounds(&mut host, "settings-bar-popover-invert").unwrap();
        let _ = host.scroll_event([inv_scroll_r.x + 10.0, inv_scroll_r.y + 10.0], [0.0, 600.0], rev + 2);
        host.build_scene(vp, 1.0, Some(true), rev + 3);
        assert!(host.build_accessibility_tree().nodes.iter().find(|(_, n)| n.author_id() == Some("settings-bar-popover-mask_reveal")).unwrap().1.is_disabled());
        let eye_out = click_a11y(&mut host, "settings-bar-eye-mask_reveal", rev + 4);
        sync_sel(&mut s, &mut host, &mut snap, &mut rev, eye_out.into_ui_actions().collect());
        assert!(snap.bar_view(CanvasBarSlot::Command).unwrap().entries.iter().find(|e| e.id == "mask_reveal").unwrap().visible);
        let _ = host.scroll_event([inv_scroll_r.x + 10.0, inv_scroll_r.y + 10.0], [0.0, -2000.0], rev + 5);
        host.build_scene(vp, 1.0, Some(true), rev + 6);

        let add_out = click_a11y(&mut host, "settings-bar-add-divider", rev + 4);
        let built_fresh = sync_sel(&mut s, &mut host, &mut snap, &mut rev, add_out.into_ui_actions().collect());
        assert!(snap.bar_view(CanvasBarSlot::Command).unwrap().entries.iter().any(|e| e.id == "divider/1"));
        assert!(built_fresh.motion.declared_opacities().iter().any(|o| o.transition.duration == std::time::Duration::from_millis(1200) && o.from == 1.0 && o.to == 0.0));
        host.set_reduced_motion(true);
        let add_red = click_a11y(&mut host, "settings-bar-add-divider", rev + 4);
        let built_red = sync_sel(&mut s, &mut host, &mut snap, &mut rev, add_red.into_ui_actions().collect());
        assert!(built_red.motion.declared_opacities().is_empty(), "reduced motion skips fresh divider fade");
        host.set_reduced_motion(false);
        let _ = host.scroll_event([inv_scroll_r.x + 10.0, inv_scroll_r.y + 10.0], [0.0, -2000.0], rev + 5);
        host.build_scene(vp, 1.0, Some(true), rev + 6);

        let (_, grip_r) = a11y_bounds(&mut host, "settings-bar-grip-divider/0").unwrap();
        let before_ids: Vec<String> = snap.bar_view(CanvasBarSlot::Command).unwrap().entries.iter().map(|e| e.id.clone()).collect();
        host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [grip_r.x + 5.0, grip_r.y + 5.0], vp, rev + 5));
        host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [grip_r.x + 5.0, grip_r.y - 40.0], vp, rev + 6));
        let cancelled = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Cancel, [grip_r.x + 5.0, grip_r.y - 40.0], vp, rev + 7));
        assert!(cancelled.ui_actions().next().is_none(), "interrupted drag changes nothing");
        assert_eq!(snap.bar_view(CanvasBarSlot::Command).unwrap().entries.iter().map(|e| e.id.clone()).collect::<Vec<_>>(), before_ids);

        let step = step_bar_entry(snap.bar_view(CanvasBarSlot::Command).unwrap(), hash_key("divider/0"), -1).unwrap();
        sync_sel(&mut s, &mut host, &mut snap, &mut rev, vec![step]);
        let rm_out = click_a11y(&mut host, "settings-bar-remove-divider/0", rev + 8);
        sync_sel(&mut s, &mut host, &mut snap, &mut rev, rm_out.into_ui_actions().collect());
        assert!(!snap.bar_view(CanvasBarSlot::Command).unwrap().entries.iter().any(|e| e.id == "divider/0"));
        let focused = host.focused_a11y_node().expect("removing divider moves focus to next row");
        assert!(host.build_accessibility_tree().nodes.iter().any(|(id, n)| *id == focused && n.author_id().is_some_and(|a| a.starts_with("settings-bar-eye-"))));

        let phone_vp = [360.0, 740.0];
        let (mut ps, mut phost, mut psnap, mut pt) = preset_host(Platform::Android, layer_ui::WorkspacePreset::Painter, phone_vp);
        sync_host_at(&mut ps, &mut phost, &mut psnap, &mut pt, phone_vp, vec![
            UiAction::Invoke { command: CommandId::RectangleSelect },
            UiAction::Invoke { command: CommandId::SelectAll },
        ]);
        let sel_ctx = ps.state().canvas_bar.as_ref().unwrap().context;
        sync_host_at(&mut ps, &mut phost, &mut psnap, &mut pt, phone_vp, vec![
            UiAction::Phone { action: layer_ui::PhoneAction::SettingsBar { context: Some(sel_ctx), sheet: None } },
        ]);
        pt += 1_000_000_000;
        let pbuilt = phost.build_scene(phone_vp, 1.0, Some(true), pt);
        assert!(!pbuilt.scene.display_list.commands.iter().any(|c| matches!(c, ctk_scene::DrawCmd::TextRun(r) if r.text.as_ref() == "Ctrl+T")), "no shortcuts on phone");

        let (_, filter_r) = a11y_bounds(&mut phost, "settings-bar-popover-filter").unwrap();
        let scroll_key = phost.latest_layout().scroll_bindings.iter()
            .find(|(_, b)| b.max_scroll_y > 40.0 && b.viewport_rect.contains([filter_r.x + 10.0, filter_r.y + 10.0]))
            .map(|(k, _)| *k)
            .expect("phone selection sheet scroll binding");
        let _ = phost.scroll_event([filter_r.x + 10.0, filter_r.y + 10.0], [0.0, 72.0], pt + 1);
        let scrolled = phost.scroll_offset(scroll_key);
        assert!(scrolled > 40.0, "phone sheet scrolled: {scrolled}");
        phost.build_scene(phone_vp, 1.0, Some(true), pt + 2);
        click_a11y(&mut phost, "settings-bar-popover-filter", pt + 3);
        phost.build_scene(phone_vp, 1.0, Some(true), pt + 4);
        assert!(a11y_bounds(&mut phost, "settings-bar-phone-menu-back").is_some());
        click_a11y(&mut phost, "settings-bar-phone-submenu-0", pt + 5);
        phost.build_scene(phone_vp, 1.0, Some(true), pt + 6);
        assert!(a11y_bounds(&mut phost, "settings-bar-phone-leaf-0").is_some());

        phost.key_event(&esc, pt + 7);
        phost.build_scene(phone_vp, 1.0, Some(true), pt + 8);
        assert!(a11y_bounds(&mut phost, "settings-bar-phone-submenu-0").is_some(), "Escape goes up one submenu level");
        click_a11y(&mut phost, "settings-bar-phone-menu-back", pt + 9);
        phost.build_scene(phone_vp, 1.0, Some(true), pt + 10);
        assert!(a11y_bounds(&mut phost, "settings-bar-reset").is_some(), "Back returns to root list");
        let restored = phost.scroll_offset(scroll_key);
        assert!((restored - scrolled).abs() < 1.0, "root scroll restored: {restored} vs {scrolled}");

        click_a11y(&mut phost, "settings-bar-popover-mask", pt + 11);
        phost.build_scene(phone_vp, 1.0, Some(true), pt + 12);
        let leaf_out = click_a11y(&mut phost, "settings-bar-phone-leaf-0", pt + 13);
        assert!(leaf_out.ui_actions().any(|a| matches!(a, UiAction::Phone { action: layer_ui::PhoneAction::DismissSheet { .. } })));
    }

    #[test]
    fn selection_bar_popover_keeps_x_across_eye_toggles_and_submenus_follow_held_rect() {
        let vp = [1400.0, 900.0];
        let (mut s, mut host, mut snap, mut rev) = sketch_host(vp);
        s.set_viewport(vp, [1400, 900]).unwrap();
        let sync_sel = |s: &mut UiSession<TestRenderer>, host: &mut WorkspaceHost, snap: &mut Arc<layer_ui::UiSnapshot>, rev: &mut u64, acts: Vec<UiAction>| {
            sync_sketch(s, host, snap, rev, vp, acts);
            if let Some(shown) = s.canvas_bar_presentation().copied() {
                sync_sketch(s, host, snap, rev, vp, [UiAction::RevealCanvasBar { context: shown.context, hold: shown.hold }]);
            }
            let built = host.build_scene(vp, 1.0, Some(true), *rev + 10);
            *rev += 20;
            built
        };
        let popover_outline = |scene: &ctk_scene::SceneTransaction| {
            scene.display_list.commands.iter().rev().find_map(|cmd| match cmd {
                ctk_scene::DrawCmd::Popover { outline, glass: Some(ctk_scene::GlassMode::ElevatedBlur), .. } => Some(*outline),
                _ => None,
            })
        };
        let click_at = |host: &mut WorkspaceHost, pt: [f32; 2], t: u64| {
            let mut acts: Vec<UiAction> = host
                .dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pt, vp, t))
                .into_ui_actions()
                .collect();
            acts.extend(
                host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, pt, vp, t + 1))
                    .into_ui_actions(),
            );
            acts
        };

        sync_sel(&mut s, &mut host, &mut snap, &mut rev, vec![
            UiAction::Invoke { command: CommandId::RectangleSelect },
            UiAction::Invoke { command: CommandId::ZoomOut },
            UiAction::Invoke { command: CommandId::ZoomOut },
            UiAction::Invoke { command: CommandId::SelectAll },
        ]);
        let (more_node, more0) = a11y_bounds(&mut host, "canvas-bar-more").expect("selection bar more");
        let _ = host.apply_accessibility_action(accesskit::ActionRequest {
            action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: more_node, data: None,
        }, rev + 1);
        let _ = host.build_scene(vp, 1.0, Some(true), rev + 2);
        rev += 500_000_000;
        let scene0 = host.build_scene(vp, 1.0, Some(true), rev);
        let out0 = popover_outline(&scene0.scene).expect("selection popover outline");
        assert!(out0.rect.intersect(more0).is_empty(), "selection popover must not cover ⋮ before toggles: {:?} vs {:?}", out0.rect, more0);
        let (_, eye0) = a11y_bounds(&mut host, "settings-bar-eye-clear").expect("Clear eye");
        let pt = [eye0.x + eye0.width * 0.5, eye0.y + eye0.height * 0.5];

        let acts1 = click_at(&mut host, pt, rev + 10);
        assert_eq!(acts1.len(), 1, "first click emits only the eye toggle: {acts1:?}");
        assert!(matches!(&acts1[0], UiAction::Customize { action: CustomizationAction::SetBarSettings { key, entries } }
            if key == layer_ui::SELECTION_BAR_KEY && entries.iter().any(|e| e.id == "clear" && !e.visible)));
        let scene1 = sync_sel(&mut s, &mut host, &mut snap, &mut rev, acts1);
        let out1 = popover_outline(&scene1.scene).expect("selection popover outline after toggle");
        let (_, more1) = a11y_bounds(&mut host, "canvas-bar-more").expect("moved selection bar more");
        let (_, eye1) = a11y_bounds(&mut host, "settings-bar-eye-clear").expect("Clear eye after toggle");
        assert!(out1.rect.intersect(more1).is_empty(), "selection popover must not cover ⋮ after toggle: {:?} vs {:?}", out1.rect, more1);
        assert!((more1.x - more0.x).abs() > 10.0, "selection bar resized and moved ⋮: {} -> {}", more0.x, more1.x);
        assert!((out1.rect.x - out0.rect.x).abs() < 0.01, "selection popover kept x: {} -> {}", out0.rect.x, out1.rect.x);
        assert!((eye1.x - eye0.x).abs() < 0.01, "Clear eye kept x: {} -> {}", eye0.x, eye1.x);
        let tip0 = out0.pointer.expect("pointer before").tip[0];
        let tip1 = out1.pointer.expect("pointer after").tip[0];
        assert!(tip1 < tip0, "pointer followed ⋮ left: {tip0} -> {tip1}");

        let acts2 = click_at(&mut host, pt, rev + 10);
        assert_eq!(acts2.len(), 1, "second click at same point hits only the eye: {acts2:?}");
        assert!(matches!(&acts2[0], UiAction::Customize { action: CustomizationAction::SetBarSettings { key, entries } }
            if key == layer_ui::SELECTION_BAR_KEY && entries.iter().any(|e| e.id == "clear" && e.visible)));
        let scene2 = sync_sel(&mut s, &mut host, &mut snap, &mut rev, acts2);
        let out2 = popover_outline(&scene2.scene).expect("selection popover outline after second toggle");
        let (_, more2) = a11y_bounds(&mut host, "canvas-bar-more").expect("selection bar more after second toggle");
        let (_, eye2) = a11y_bounds(&mut host, "settings-bar-eye-clear").expect("Clear eye after second toggle");
        assert!(out2.rect.intersect(more2).is_empty(), "selection popover must not cover ⋮ after second toggle");
        assert!((eye2.x - eye0.x).abs() < 0.01, "Clear eye kept x after second toggle");

        let (add_node, _) = a11y_bounds(&mut host, "settings-bar-add-divider").expect("Add Divider button");
        let add_acts: Vec<_> = host.apply_accessibility_action(accesskit::ActionRequest {
            action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: add_node, data: None,
        }, rev + 10).into_ui_actions().collect();
        let _ = sync_sel(&mut s, &mut host, &mut snap, &mut rev, add_acts);
        let (_, div_r) = a11y_bounds(&mut host, "settings-bar-remove-divider/1").expect("new divider row");
        let list_vp = host.latest_layout().scroll_bindings.iter()
            .find_map(|(_, b)| (b.max_scroll_y > 40.0 && out0.rect.contains([b.viewport_rect.x + 4.0, b.viewport_rect.y + 4.0])).then_some(b.viewport_rect))
            .expect("shorter selection list scroll viewport");
        assert!(div_r.y >= list_vp.y - 1.0 && div_r.max_y() <= list_vp.max_y() + 1.0,
            "new divider row {div_r:?} must be inside visible list {list_vp:?}");

        let _ = host.scroll_event([list_vp.x + 10.0, list_vp.y + 10.0], [0.0, -2000.0], rev + 10);
        let _ = host.build_scene(vp, 1.0, Some(true), rev + 12);
        let (mask_node, _) = a11y_bounds(&mut host, "settings-bar-popover-mask").expect("Mask row");
        let opened = host.apply_accessibility_action(accesskit::ActionRequest {
            action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: mask_node, data: None,
        }, rev + 20);
        assert!(opened.popup_changed);
        let popup = host.active_menu_popup().expect("Mask side submenu");
        assert!((popup.anchor_rect.x - out0.bounds().x).abs() < 0.01 && (popup.anchor_rect.max_x() - out0.bounds().max_x()).abs() < 0.01,
            "side submenu follows held popover rect: {:?} vs {:?}", popup.anchor_rect, out0.bounds());
        let sub_scene = host.build_scene(vp, 1.0, Some(true), rev + 22);
        let sub_out = popover_outline(&sub_scene.scene).expect("Mask submenu outline");
        assert!(sub_out.rect.x >= out0.rect.max_x() - 1.0, "submenu outline is to the right of the list: {:?} vs {:?}", sub_out.rect, out0.rect);
        assert_eq!(sub_out.pointer, None, "selection list submenu draws no pointer triangle");
        let refreshed_scene = sync_sel(&mut s, &mut host, &mut snap, &mut rev, vec![]);
        let refreshed_out = popover_outline(&refreshed_scene.scene).expect("refreshed Mask submenu outline");
        assert!(refreshed_out.rect.x >= out0.rect.max_x() - 1.0);
        assert_eq!(refreshed_out.pointer, None, "refreshed selection list submenu draws no pointer triangle");
    }

    #[test]
    fn selection_bar_more_stays_lit_while_list_submenu_is_open() {
        let vp = [1400.0, 900.0];
        let (mut s, mut host, mut snap, mut rev) = sketch_host(vp);
        s.set_viewport(vp, [1400, 900]).unwrap();
        let sync_sel = |s: &mut UiSession<TestRenderer>, host: &mut WorkspaceHost, snap: &mut Arc<layer_ui::UiSnapshot>, rev: &mut u64, acts: Vec<UiAction>| {
            sync_sketch(s, host, snap, rev, vp, acts);
            if let Some(shown) = s.canvas_bar_presentation().copied() {
                sync_sketch(s, host, snap, rev, vp, [UiAction::RevealCanvasBar { context: shown.context, hold: shown.hold }]);
            }
            *rev += 500_000_000;
            host.build_scene(vp, 1.0, Some(true), *rev)
        };
        let click_a11y = |host: &mut WorkspaceHost, author: &str, t: u64| {
            let (node, _) = a11y_bounds(host, author).unwrap_or_else(|| panic!("missing {author}"));
            host.apply_accessibility_action(accesskit::ActionRequest {
                action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: node, data: None,
            }, t)
        };
        let bar_expanded = |host: &WorkspaceHost, author: &str| {
            host.build_accessibility_tree().nodes.into_iter()
                .find(|(_, n)| n.author_id() == Some(author))
                .unwrap_or_else(|| panic!("missing bar node {author}"))
                .1.is_expanded()
        };
        let quad_lit = |scene: &ctk_scene::SceneTransaction, rect: Rect| {
            scene.display_list.commands.iter().any(|c| match c {
                ctk_scene::DrawCmd::QuadSdf { rect: r, fill, .. } => {
                    (r.x - rect.x).abs() < 1.0 && (r.y - rect.y).abs() < 1.0
                        && (r.width - rect.width).abs() < 1.0 && (r.height - rect.height).abs() < 1.0
                        && fill[3] > 0.0
                }
                _ => false,
            })
        };

        sync_sel(&mut s, &mut host, &mut snap, &mut rev, vec![
            UiAction::Invoke { command: CommandId::RectangleSelect },
            UiAction::Invoke { command: CommandId::ZoomOut },
            UiAction::Invoke { command: CommandId::ZoomOut },
            UiAction::Invoke { command: CommandId::SelectAll },
        ]);

        let _ = click_a11y(&mut host, "canvas-bar-more", rev + 1);
        let _ = host.build_scene(vp, 1.0, Some(true), rev + 2);
        rev += 500_000_000;
        let s1 = host.build_scene(vp, 1.0, Some(true), rev);
        let (_, more_r) = a11y_bounds(&mut host, "canvas-bar-more").expect("bar More");
        let (_, bar_copy_r) = a11y_bounds(&mut host, "canvas-bar-menu-copy").expect("bar Copy");
        let (_, row_copy_r) = a11y_bounds(&mut host, "settings-bar-popover-copy").expect("list Copy row");
        let (_, row_mask_r) = a11y_bounds(&mut host, "settings-bar-popover-mask").expect("list Mask row");
        assert_eq!(bar_expanded(&host, "canvas-bar-more"), Some(true));
        assert_eq!(bar_expanded(&host, "canvas-bar-menu-copy"), Some(false));
        assert!(quad_lit(&s1.scene, more_r) && !quad_lit(&s1.scene, bar_copy_r));
        assert!(!quad_lit(&s1.scene, row_copy_r) && !quad_lit(&s1.scene, row_mask_r));

        let _ = click_a11y(&mut host, "settings-bar-popover-copy", rev + 1);
        rev += 500_000_000;
        let s2 = host.build_scene(vp, 1.0, Some(true), rev);
        assert_eq!(bar_expanded(&host, "canvas-bar-more"), Some(true), "⋮ stays lit while Copy submenu is open");
        assert_eq!(bar_expanded(&host, "canvas-bar-menu-copy"), Some(false), "bar Copy button stays unlit for list submenu");
        assert!(quad_lit(&s2.scene, more_r) && !quad_lit(&s2.scene, bar_copy_r));
        assert!(quad_lit(&s2.scene, row_copy_r) && !quad_lit(&s2.scene, row_mask_r));

        let _ = click_a11y(&mut host, "settings-bar-popover-mask", rev + 1);
        rev += 500_000_000;
        let s3 = host.build_scene(vp, 1.0, Some(true), rev);
        assert_eq!(bar_expanded(&host, "canvas-bar-more"), Some(true));
        assert_eq!(bar_expanded(&host, "canvas-bar-menu-copy"), Some(false));
        assert!(quad_lit(&s3.scene, row_mask_r) && !quad_lit(&s3.scene, row_copy_r));

        let esc = key_press(KEYSYM_ESCAPE, "");
        let _ = host.key_event(&esc, rev + 1);
        rev += 500_000_000;
        let s4 = host.build_scene(vp, 1.0, Some(true), rev);
        assert!(host.active_menu_popup().is_none() && a11y_bounds(&mut host, "settings-bar-reset").is_some());
        assert_eq!(bar_expanded(&host, "canvas-bar-more"), Some(true));
        assert!(quad_lit(&s4.scene, more_r));
        assert!(!quad_lit(&s4.scene, row_copy_r) && !quad_lit(&s4.scene, row_mask_r));

        let _ = host.key_event(&esc, rev + 1);
        let _ = host.build_scene(vp, 1.0, Some(true), rev + 2);
        rev += 500_000_000;
        let _ = host.build_scene(vp, 1.0, Some(true), rev);
        assert!(a11y_bounds(&mut host, "settings-bar-reset").is_none());

        let bar_copy_pt = [bar_copy_r.x + bar_copy_r.width * 0.5, bar_copy_r.y + bar_copy_r.height * 0.5];
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, bar_copy_pt, vp, rev + 1));
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, bar_copy_pt, vp, rev + 2));
        let _ = host.build_scene(vp, 1.0, Some(true), rev + 3);
        rev += 500_000_000;
        let s5 = host.build_scene(vp, 1.0, Some(true), rev);
        assert!(host.active_menu_popup().is_some());
        assert_eq!(bar_expanded(&host, "canvas-bar-menu-copy"), Some(true));
        assert_eq!(bar_expanded(&host, "canvas-bar-more"), Some(false));
        assert!(quad_lit(&s5.scene, bar_copy_r) && !quad_lit(&s5.scene, more_r));
    }

    fn contact_step(
        s: &mut UiSession<TestRenderer>,
        host: &mut WorkspaceHost,
        snap: &mut Arc<UiSnapshot>,
        (source, vp): (ctk::PointerSource, [f32; 2]),
        phase: PointerPhase,
        pos: [f32; 2],
        at_ns: u64,
    ) {
        let mut t_ns = at_ns;
        let actions = host.dispatch_pointer(PointerEvent::from_source(source, phase, pos, vp, at_ns)).into_ui_actions().collect();
        sync_host_at(s, host, snap, &mut t_ns, vp, actions);
    }

    const HELD_BY: [ctk::PointerSource; 2] = [ctk::PointerSource::Touch { id: 1 }, ctk::PointerSource::Pen { tool_id: 1 }];

    #[test]
    fn fill_tolerance_held_in_the_more_drawer_still_drags_and_still_lets_the_phone_sheet_travel() {
        const MS: u64 = 1_000_000;
        for (label, platform, vp, is_phone) in [
            ("desktop", Platform::Gtk, [1366.0, 900.0], false),
            ("phone", Platform::Android, [390.0, 844.0], true),
        ] {
            for source in HELD_BY {
                for moves_sheet in [false, true] {
                    if moves_sheet && !is_phone { continue; }
                    let case = format!("{label}, {source:?}, moves_sheet {moves_sheet}");
                    let preset = layer_ui::WorkspacePreset::Painter;
                    let (mut s, mut host, mut snap, mut t_ns) = preset_host(platform, preset, vp);
                    let shown = if is_phone { s.state().workspace.layout.phone_tool_settings_bar(preset) } else { s.state().workspace.layout.tool_settings_bar };
                    let mut setup = vec![UiAction::Invoke { command: CommandId::Fill }];
                    if !shown { setup.insert(0, UiAction::Invoke { command: CommandId::ShowToolSettingsBar }); }
                    sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, setup);
                    open_settings_drawer(&mut s, &mut host, &mut snap, &mut t_ns, vp);
                    let track = find_slider_rect(&host, true, &SliderId::ToolSetting("tolerance")).unwrap_or_else(|| panic!("{case}: drawer tolerance"));
                    let on_track = |fraction: f32| [track.x + track.width * fraction, track.y + track.height * 0.5];
                    let untouched = setting_value(&s, "tolerance");
                    let grip_y = |host: &mut WorkspaceHost| a11y_bounds(host, "phone-sheet-grip").map(|(_, r)| r.y);
                    let sheet_at = grip_y(&mut host);
                    let (from, down) = (on_track(0.3), t_ns + 1_000 * MS);
                    let contact = (source, vp);

                    contact_step(&mut s, &mut host, &mut snap, contact, PointerPhase::Down, from, down);
                    let ticked = host.tick_timers(down + 400 * MS).into_ui_actions().collect();
                    t_ns = down + 400 * MS;
                    sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, ticked);
                    assert!(!host.menu_live(), "{case}: resting on the track opens no panel menu");

                    let to = if moves_sheet { [from[0], from[1] + 60.0] } else { on_track(0.8) };
                    let first = if moves_sheet { [from[0], from[1] + 12.0] } else { [from[0] + 12.0, from[1]] };
                    contact_step(&mut s, &mut host, &mut snap, contact, PointerPhase::Move, first, down + 430 * MS);
                    contact_step(&mut s, &mut host, &mut snap, contact, PointerPhase::Move, to, down + 480 * MS);
                    if moves_sheet {
                        let travel = grip_y(&mut host).unwrap() - sheet_at.unwrap();
                        assert!((travel - 60.0).abs() < 2.0, "{case}: the sheet follows by 60, got {travel}");
                        assert_eq!(setting_value(&s, "tolerance"), untouched, "{case}");
                    } else {
                        assert!((setting_value(&s, "tolerance") - 0.8).abs() < 0.05, "{case}: {}", setting_value(&s, "tolerance"));
                        assert_eq!(grip_y(&mut host), sheet_at, "{case}: the sheet stays");
                    }
                    contact_step(&mut s, &mut host, &mut snap, contact, PointerPhase::Up, to, down + 540 * MS);
                    assert!(!host.menu_live() && !host.has_pointer_capture(), "{case}: the lift leaves nothing behind");
                }
            }
        }
    }

    #[test]
    fn hardness_held_in_brush_settings_opens_its_own_menu_and_a_drag_closes_it_and_carries_on() {
        use layer_ui_kit::components::form::FormTarget;
        const MS: u64 = 1_000_000;
        let vp = [1366.0, 900.0];
        for source in HELD_BY {
            let (mut s, mut host, mut snap, mut t_ns) = preset_host(Platform::Gtk, layer_ui::WorkspacePreset::Painter, vp);
            sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, vec![
                UiAction::SelectBrush { id: layer_core::DefaultBrushPreset::Paintbrush as u32 },
                UiAction::Invoke { command: CommandId::EditBrush },
            ]);
            t_ns += 1_000 * MS;
            sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, Vec::new());
            let node = crate::tests::dialog_node(crate::dialogs::DialogItem::Brush(crate::brush_settings::BrushItem::Setting("hardness")), FormTarget::Slider);
            let track = host.build_accessibility_tree().nodes.iter().find(|(id, _)| *id == node).and_then(|(_, n)| n.bounds()).expect("Hardness slider");
            let on_track = |fraction: f64| [(track.x0 + (track.x1 - track.x0) * fraction) as f32, ((track.y0 + track.y1) * 0.5) as f32];
            let (from, to, down) = (on_track(0.3), on_track(0.65), t_ns + 1_000 * MS);
            let contact = (source, vp);

            contact_step(&mut s, &mut host, &mut snap, contact, PointerPhase::Down, from, down);
            let ticked = host.tick_timers(down + 400 * MS).into_ui_actions().collect();
            t_ns = down + 400 * MS;
            sync_host_at(&mut s, &mut host, &mut snap, &mut t_ns, vp, ticked);
            assert!(host.menu_live(), "{source:?}: a hold on Hardness opens its menu");
            contact_step(&mut s, &mut host, &mut snap, contact, PointerPhase::Move, [from[0] + 12.0, from[1]], down + 430 * MS);
            contact_step(&mut s, &mut host, &mut snap, contact, PointerPhase::Move, to, down + 480 * MS);
            assert!(!host.menu_live(), "{source:?}: the drag closes the menu");
            assert!((setting_value(&s, "hardness") - 0.65).abs() < 0.05, "{source:?}: {}", setting_value(&s, "hardness"));
            contact_step(&mut s, &mut host, &mut snap, contact, PointerPhase::Up, to, down + 540 * MS);
            assert!(!host.has_pointer_capture(), "{source:?}");
        }
    }
}

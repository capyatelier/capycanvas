use crate::toolbar_components::SettingEntry;
use crate::{
    CommandId, CommandState, MessageId, SelectionTool, ToolActionGroup, ToolActionRow, ToolOption, ToolSetItem,
    ToolSetting, ToolSettingAction, ToolbarContext, UiAction, UiState,
};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub struct ToolPanelView {
    pub context: ToolbarContext,
    pub rows: Vec<ToolPanelRow>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolPanelEntry { Slider, Inline, Spin }

#[derive(Clone, Debug, PartialEq)]
pub struct ToolPanelNumber {
    pub setting: ToolSetting,
    pub entry: ToolPanelEntry,
    pub reset: Option<ToolPanelReset>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct ToolPanelReset {
    pub tooltip: Arc<str>,
    pub action: UiAction,
}

impl ToolPanelReset {
    pub fn for_setting(setting: &ToolSetting) -> Option<Self> {
        (setting.details.changed && !crate::tool_settings::is_working_setting(setting.id)).then(|| Self {
            tooltip: setting.details.default_tooltip.clone(),
            action: UiAction::BrushSettings { action: crate::BrushSettingsAction::ResetSetting { id: setting.id.into() } },
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolPanelCommand {
    pub command: CommandId,
    pub label: Arc<str>,
    pub name: Arc<str>,
    pub tooltip: Arc<str>,
    pub icon: Option<&'static str>,
    pub enabled: bool,
    pub visible: bool,
    pub selected: bool,
    pub changed: bool,
    pub action: UiAction,
    pub menu: Option<Arc<crate::ContextMenu>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolPanelChoice {
    pub id: &'static str,
    pub label: Arc<str>,
    pub items: Vec<ToolSetItem>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ToolPanelRow {
    Modes { label: Arc<str>, items: Vec<ToolPanelCommand> },
    SelectMenu { label: Arc<str> },
    Sampler { source: Option<ToolPanelChoice>, size: ToolPanelChoice },
    Option(ToolOption, Option<ToolPanelReset>),
    Heading { id: &'static str, text: Arc<str> },
    Number(ToolPanelNumber),
    Range { id: &'static str, label: Arc<str>, bounds: Box<[ToolPanelNumber; 2]> },
    Grid { choice: ToolOption, numbers: Vec<ToolPanelNumber> },
    Dropdown { id: &'static str, label: Arc<str>, items: Vec<ToolPanelCommand>, reset: Option<ToolPanelReset> },
    Segmented { id: &'static str, label: Arc<str>, items: Vec<ToolPanelCommand>, reset: Option<ToolPanelReset> },
    Check(ToolPanelCommand),
    Button(ToolPanelCommand),
    Buttons { row: ToolActionRow, items: Vec<ToolPanelCommand> },
}

impl ToolPanelView {
    pub fn same_schema(&self, other: &Self) -> bool {
        self.context == other.context && self.rows.len() == other.rows.len()
            && self.rows.iter().zip(&other.rows).all(|(a, b)| a.same_schema(b))
    }

    pub fn numbers(&self) -> impl Iterator<Item = &ToolPanelNumber> {
        self.rows.iter().flat_map(|row| match row {
            ToolPanelRow::Number(number) => std::slice::from_ref(number),
            ToolPanelRow::Range { bounds, .. } => bounds.as_slice(),
            ToolPanelRow::Grid { numbers, .. } => numbers.as_slice(),
            _ => &[],
        })
    }
}

impl ToolPanelNumber {
    fn same_schema(&self, other: &Self) -> bool {
        let (a, b) = (&self.setting, &other.setting);
        a.id == b.id && a.group_id == b.group_id && self.entry == other.entry
            && a.details.dynamics.is_empty() == b.details.dynamics.is_empty()
            && if self.entry == ToolPanelEntry::Inline { a.numeric == b.numeric } else { a.numeric.kind == b.numeric.kind }
    }
}

fn same_commands(a: &[ToolPanelCommand], b: &[ToolPanelCommand]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.command == b.command)
}

impl ToolPanelRow {
    pub fn same_schema(&self, other: &Self) -> bool {
        use ToolPanelRow as R;
        match (self, other) {
            (R::Modes { items: a, .. }, R::Modes { items: b, .. }) => same_commands(a, b),
            (R::SelectMenu { .. }, R::SelectMenu { .. }) => true,
            (R::Sampler { source: a, size: x }, R::Sampler { source: b, size: y }) =>
                a.as_ref().map(|c| c.items.len()) == b.as_ref().map(|c| c.items.len()) && x.items.len() == y.items.len(),
            (R::Option(a, _), R::Option(b, _)) => a.same_schema(b),
            (R::Heading { id: a, .. }, R::Heading { id: b, .. }) => a == b,
            (R::Number(a), R::Number(b)) => a.same_schema(b),
            (R::Range { id: a, bounds: x, .. }, R::Range { id: b, bounds: y, .. }) =>
                a == b && x.iter().zip(y).all(|(x, y)| x.same_schema(y) && x.setting.numeric == y.setting.numeric),
            (R::Grid { choice: a, numbers: x }, R::Grid { choice: b, numbers: y }) =>
                a.same_schema(b) && x.len() == y.len() && x.iter().zip(y).all(|(x, y)| x.same_schema(y)),
            (R::Dropdown { id: a, items: x, .. }, R::Dropdown { id: b, items: y, .. })
            | (R::Segmented { id: a, items: x, .. }, R::Segmented { id: b, items: y, .. }) => a == b && same_commands(x, y),
            (R::Check(a), R::Check(b)) | (R::Button(a), R::Button(b)) => a.command == b.command,
            (R::Buttons { row: a, items: x }, R::Buttons { row: b, items: y }) => a == b && same_commands(x, y),
            _ => false,
        }
    }
}

impl UiState {
    fn choice_reset(&self, id: &str) -> Option<ToolPanelReset> {
        let id = crate::brush_settings::choice_setting_id(id);
        self.changed_choices.iter().find(|(choice, ..)| *choice == id)
            .map(|(_, tooltip, action)| ToolPanelReset { tooltip: tooltip.clone(), action: action.clone() })
    }

    pub(crate) fn option_reset(&self, option: &ToolOption) -> Option<ToolPanelReset> {
        match option {
            ToolOption::Numeric(setting) => ToolPanelReset::for_setting(setting),
            ToolOption::Choice { id, .. } | ToolOption::Checklist { id, .. } => self.choice_reset(id),
            ToolOption::Property { control, .. } => control.reset.clone(),
            _ => None,
        }
    }

    pub fn tool_settings_panel(&self) -> ToolPanelView {
        let context = self.toolbar_context();
        let option = |option: &ToolOption| {
            let reset = match option {
                ToolOption::Choice { id, .. } | ToolOption::Checklist { id, .. } => self.choice_reset(id),
                _ => None,
            };
            ToolPanelRow::Option(option.clone(), reset)
        };
        let l = &self.localization;
        if self.layer_tools.tool.picks_color() {
            let mut choices: Vec<_> = self.color_picker.panel_choices(l)
                .map(|(id, label, list)| ToolPanelChoice { id, label, items: list }).collect();
            let size = choices.pop();
            return ToolPanelView { context, rows: size.into_iter().map(|size| ToolPanelRow::Sampler { source: choices.pop(), size }).collect() };
        }
        let joined = self.joined_tool_actions();
        let caption = |c: &CommandState| self.canvas_bar.as_ref().into_iter().flat_map(|bar| &bar.completion)
            .find_map(|item| match &item.option { ToolOption::Action { state, .. } if state.id == c.id => Some(item.label.clone()), _ => None })
            .unwrap_or_else(|| crate::tool_action_label(c, l));
        let command = |a: &ToolSettingAction, c: &CommandState, label: Arc<str>| ToolPanelCommand {
            command: c.id, label, name: c.label.clone(), tooltip: c.tooltip.as_str().into(), icon: c.icon,
            enabled: c.enabled, selected: c.selected,
            visible: c.enabled || !a.row().is_some_and(ToolActionRow::hides_disabled),
            changed: c.id == CommandId::EditBrush && self.brush_changed,
            action: UiAction::Invoke { command: c.id },
            menu: a.menu.clone(),
        };
        let compact = self.layer_tools.tool.selection_tool() == Some(SelectionTool::Tonal);
        let top_mode = |group: ToolActionGroup| group.segmented() && group != ToolActionGroup::ColorMixing;
        let mut rows = Vec::new();
        if let Some(group) = joined.iter().find_map(|(a, _)| a.group().filter(|g| top_mode(*g))) {
            let items = joined.iter().filter(|(a, _)| a.group().is_some_and(top_mode))
                .map(|(a, c)| command(a, c, caption(c))).collect();
            rows.push(ToolPanelRow::Modes { label: group.localized_label(l), items });
            if !compact && self.layer_tools.tool.selection_tool().is_some() {
                rows.push(ToolPanelRow::SelectMenu { label: l.text(MessageId::MENU_SELECT) });
            }
            if let Some(&(action, state)) = joined.iter().find(|(_, c)| c.id == CommandId::SelectionSnap) {
                rows.push(ToolPanelRow::Check(command(action, state, caption(state))));
            }
        }
        let settings: Vec<_> = self.tool_panel_settings().collect();
        let switch_after = |o: &ToolOption| match o {
            ToolOption::Choice { id, .. } | ToolOption::Checklist { id, .. } => crate::tool_settings::panel_anchor(id, &settings),
            _ => None,
        };
        rows.extend(self.tool_extra.iter().filter(|o| o.anchor().is_none() && switch_after(o).is_none()).map(option));
        let number = |setting: &ToolSetting, entry| ToolPanelNumber { setting: setting.clone(), entry, reset: ToolPanelReset::for_setting(setting) };
        let entries = self.setting_entries(self.tool_panel_settings(), compact);
        let taper_shown = self.key_settings.as_ref().is_none_or(|keys| keys.contains(&crate::tool_settings::TAPER));
        let taper_option = taper_shown.then(|| {
            self.tool_extra.iter().find(|o| matches!(o, ToolOption::Choice { id: crate::tool_settings::TAPER, .. }))
        }).flatten();
        let taper_order = crate::tool_settings::group_order(MessageId::TOOL_SETTING_GROUP_TAPER.key());
        let mut taper_emitted = taper_option.is_none();
        let mut group = "";
        let mut grid = None;
        for entry in entries {
            let control = match entry {
                SettingEntry::Range { id, label, bounds: [lower, upper] } => {
                    rows.push(ToolPanelRow::Range {
                        id, label,
                        bounds: Box::new([number(lower, ToolPanelEntry::Inline), number(upper, ToolPanelEntry::Inline)]),
                    });
                    continue;
                }
                SettingEntry::Single(control) => control,
            };
            if group.is_empty() || group != control.group_id {
                group = control.group_id;
                grid = None;
                if !taper_emitted && crate::tool_settings::group_order(control.group_id) >= taper_order
                    && let Some(taper_opt) = taper_option
                    && control.group_id != MessageId::TOOL_SETTING_GROUP_TAPER.key()
                {
                    rows.push(ToolPanelRow::Heading { id: crate::tool_settings::TAPER, text: l.text(MessageId::TOOL_SETTING_GROUP_TAPER) });
                    rows.push(option(taper_opt));
                    taper_emitted = true;
                }
                let opening = |own: bool| self.tool_extra.iter().filter(move |o| match o {
                    ToolOption::Choice { id: opt_id, before: Some(id), heading, .. } => {
                        *id == control.id && heading.is_some() == own && *opt_id != crate::tool_settings::TAPER
                    }
                    ToolOption::Checklist { before: Some(id), .. } | ToolOption::Button { before: Some(id), .. } => !own && *id == control.id,
                    _ => false,
                });
                if group.is_empty() {
                    rows.extend(opening(false).map(option));
                }
                for choice in opening(true) {
                    if let ToolOption::Choice { id, heading: Some(text), .. } = choice { rows.push(ToolPanelRow::Heading { id, text: text.clone() }); }
                    rows.push(option(choice));
                }
                let beside = self.tool_extra.iter().find(|o| matches!(o, ToolOption::Choice { beside: Some(id), .. } if *id == control.id));
                let titled = !group.is_empty();
                if titled { rows.push(ToolPanelRow::Heading { id: control.id, text: control.group.clone() }); }
                if !taper_emitted && control.group_id == MessageId::TOOL_SETTING_GROUP_TAPER.key()
                    && let Some(taper_opt) = taper_option
                {
                    rows.push(option(taper_opt));
                    taper_emitted = true;
                }
                if titled { rows.extend(opening(false).map(option)); }
                match beside.map(option) {
                    Some(ToolPanelRow::Option(choice @ ToolOption::Choice { columns: Some(_), .. }, _)) => {
                        rows.push(ToolPanelRow::Grid { choice, numbers: Vec::new() });
                        grid = Some(rows.len() - 1);
                    }
                    other => rows.extend(other),
                }
            }
            match grid.and_then(|index| rows.get_mut(index)) {
                Some(ToolPanelRow::Grid { numbers, .. }) => numbers.push(number(control, ToolPanelEntry::Spin)),
                _ => rows.push(ToolPanelRow::Number(number(control, if compact { ToolPanelEntry::Inline } else { ToolPanelEntry::Slider }))),
            }
            rows.extend(self.tool_extra.iter().filter(|o| switch_after(o) == Some(control.id)).map(option));
        }
        if !taper_emitted && let Some(taper_opt) = taper_option {
            rows.push(option(taper_opt));
        }
        let mut dropdowns = Vec::new();
        let mut open_row = None;
        for &(action, state) in &joined {
            if state.id == CommandId::SelectionSnap {
                continue;
            }
            if let Some(group) = action.group() {
                if top_mode(group) { continue; }
                if action.checkable {
                    open_row = None;
                    if !dropdowns.contains(&group) {
                        dropdowns.push(group);
                        let items = joined.iter().filter(|(a, _)| a.checkable && a.group() == Some(group))
                            .map(|(a, c)| command(a, c, crate::tool_action_label(c, l))).collect();
                        let reset = (group == ToolActionGroup::ColorMixing).then(|| self.choice_reset(group.id())).flatten();
                        rows.push(if group.segmented() {
                            ToolPanelRow::Segmented { id: group.id(), label: group.localized_label(l), items, reset }
                        } else {
                            ToolPanelRow::Dropdown { id: group.id(), label: group.localized_label(l), items, reset }
                        });
                    }
                    continue;
                }
            }
            let item = command(action, state, caption(state));
            match (action.row(), open_row) {
                (Some(row), Some((open, index))) if row == open => {
                    if let Some(ToolPanelRow::Buttons { items, .. }) = rows.get_mut(index) { items.push(item); }
                }
                (Some(row), _) => {
                    rows.push(ToolPanelRow::Buttons { row, items: vec![item] });
                    open_row = Some((row, rows.len() - 1));
                }
                (None, _) => {
                    open_row = None;
                    rows.push(if action.checkable { ToolPanelRow::Check(item) } else { ToolPanelRow::Button(item) });
                }
            }
        }
        ToolPanelView { context, rows }
    }
}

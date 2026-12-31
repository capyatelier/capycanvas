//! Toolbar control semantics and fitting. Hosts supply native measurements and
//! retain widgets; this module owns bindings, context, ordering and overflow.
use crate::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolbarSliderStyle {
    pub show_value: bool,
    pub expand: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolOptionsStyle {
    pub text: bool,
    pub sliders: bool,
}
impl Default for ToolOptionsStyle {
    fn default() -> Self {
        Self {
            text: true,
            sliders: true,
        }
    }
}

pub fn tool_choice_style(labeled: bool, style: TileStyle) -> TileStyle {
    if labeled { TileStyle::Small } else { style }
}

impl ToolbarControl {
    pub const TOOL_OPTIONS: Self = Self::ToolOptions {
        style: ToolOptionsStyle {
            text: true,
            sliders: true,
        },
    };
    pub fn options_style(self) -> Option<ToolOptionsStyle> {
        match self {
            Self::ToolOptions { style } => Some(style),
            _ => None,
        }
    }

    pub fn is_component(self) -> bool {
        matches!(
            self,
            Self::BrushSizeSlider | Self::BrushStrengthSlider | Self::ToolOptions { .. }
        )
    }
    pub fn slider(self) -> Option<ToolbarNumericBinding> {
        match self {
            Self::BrushSizeSlider => Some(ToolbarNumericBinding::BrushSize),
            Self::BrushStrengthSlider => Some(ToolbarNumericBinding::BrushStrength),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ToolbarContext {
    pub generation: u64,
    pub document: u64,
    pub tool: LayerCanvasTool,
    pub brush: u32,
    pub layer: Option<u64>,
    pub mask: bool,
    pub operation: bool,
}

/// Owned projection: native refreshes can dismiss popups and emit focus events
/// without holding a session borrow. Value-only updates retain this schema.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ToolbarComponentView {
    pub context: ToolbarContext,
    pub value_label: std::sync::Arc<str>,
    pub numeric: Option<ToolSetting>,
    pub options: Vec<ToolOption>,
    pub bookmarks: Vec<SliderBookmark>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum ToolbarNumericBinding {
    BrushSize,
    BrushStrength,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SizePresetState { pub enabled: bool, pub selected: bool }
impl ToolbarNumericBinding {
    pub fn label(&self) -> MessageId {
        match self {
            Self::BrushSize => MessageId::TOOL_SETTING_SIZE,
            Self::BrushStrength => MessageId::TOOL_SETTING_STRENGTH,
        }
    }
    pub fn caption(&self, on_screen: bool) -> MessageId {
        match self {
            Self::BrushSize if on_screen => MessageId::BRUSH_SETTINGS_SCREEN_SIZE,
            Self::BrushSize => MessageId::TOOL_CONTROL_GROUP_SIZE,
            Self::BrushStrength => self.label(),
        }
    }
    pub fn numeric(&self) -> NumericControl {
        match self {
            Self::BrushSize => NumericControl::brush_size(),
            Self::BrushStrength => NumericControl {
                digits: 0,
                resolution: 0.01,
                ..NumericControl::percent()
            },
        }
    }
    pub fn setting(&self) -> &'static str {
        match self {
            Self::BrushSize => "size",
            Self::BrushStrength => "flow",
        }
    }
    pub fn bound_setting<'a>(&self, settings: &'a [ToolSetting]) -> Option<&'a ToolSetting> {
        settings.iter().find(|field| match self {
            Self::BrushSize => matches!(field.id, "size" | "selection_brush_size" | "unfilled_size" | "refine_edge_size")
                || field.id == "selection_snap_distance" && !field.details.disabled,
            Self::BrushStrength => matches!(field.id, "flow" | "strength" | "watercolor_strength"),
        })
    }
    pub fn numeric_in(&self, settings: &[ToolSetting]) -> NumericControl {
        match self {
            Self::BrushSize => self.bound_setting(settings).map_or_else(|| self.numeric(), |field| field.numeric.clone()),
            Self::BrushStrength => self.numeric(),
        }
    }
    pub fn field_in(&self, settings: &[ToolSetting]) -> Option<ToolSetting> {
        self.bound_setting(settings).cloned()
            .map(|mut field| {
                field.numeric = self.numeric_in(settings);
                field
            })
    }
    pub fn field(&self, state: &UiState) -> Option<ToolSetting> {
        self.field_in(&state.tool_settings)
    }
    pub fn size_preset(settings: &[ToolSetting], diameter: f32, preset: f32) -> SizePresetState {
        let bound = Self::BrushSize.bound_setting(settings);
        SizePresetState {
            enabled: bound.is_none_or(|field| field.numeric.validate(preset, "").is_ok()),
            selected: (bound.map_or(diameter, |field| field.value) - preset).abs() < 0.05,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum ChoiceReset {
    Item(usize),
    Action(UiAction),
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[expect(clippy::large_enum_variant, reason = "Tool option publications retain inline range fields without allocating")]
pub enum ToolOption {
    Checklist {
        id: &'static str,
        label: std::sync::Arc<str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        before: Option<&'static str>,
        items: Vec<ToolSetItem>,
    },
    Gradient(Box<PropertyControl>),
    Property {
        layer: u64,
        epoch: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trial_serial: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        curve_white: Option<f32>,
        control: Box<PropertyControl>,
    },
    Levels(Box<crate::LevelsBarModel>),
    Numeric(ToolSetting),
    /// One atomic interval field; endpoint edits use the existing setting IDs.
    Range {
        id: &'static str,
        label: std::sync::Arc<str>,
        bounds: [ToolSetting; 2],
    },
    Choice {
        id: &'static str,
        label: std::sync::Arc<str>,
        segmented: bool,
        labeled: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        columns: Option<u8>,
        #[serde(skip_serializing_if = "Option::is_none")]
        beside: Option<&'static str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        before: Option<&'static str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        heading: Option<std::sync::Arc<str>>,
        #[serde(skip)]
        reset: Option<ChoiceReset>,
        items: Vec<ToolSetItem>,
    },
    Button {
        id: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        before: Option<&'static str>,
        item: ToolSetItem,
    },
    Action {
        state: CommandState,
        checkable: bool,
        #[serde(skip)]
        menu: Option<std::sync::Arc<crate::ContextMenu>>,
    },
}

impl ToolOption {
    pub fn anchor(&self) -> Option<&'static str> {
        match self {
            Self::Choice { beside, before, .. } => beside.or(*before),
            Self::Checklist { before, .. } | Self::Button { before, .. } => *before,
            _ => None,
        }
    }
    pub(crate) fn with_choice_reset(mut self, choice_reset: Option<ChoiceReset>) -> Self {
        if let Self::Choice { reset, .. } = &mut self { *reset = choice_reset; }
        self
    }
    /// Values, selection and presentation copy do not invalidate native editors.
    pub fn same_schema(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Checklist { id:a, before:m, items:x, .. }, Self::Checklist { id:b, before:n, items:y, .. }) => a==b && m==n && x.len()==y.len() && x.iter().zip(y).all(|(a,b)|a.action==b.action),
            (Self::Button { id: a, before: m, item: x }, Self::Button { id: b, before: n, item: y }) => a == b && m == n && x.action == y.action,
            (Self::Gradient(a),Self::Gradient(b))=>a.key==b.key && a.gradient.as_ref().map(|c|&c.destination)==b.gradient.as_ref().map(|c|&c.destination),
            (
                Self::Property { layer: al, epoch: ae, trial_serial: at, control: ac, .. },
                Self::Property { layer: bl, epoch: be, trial_serial: bt, control: bc, .. },
            ) => al == bl && ae == be && at == bt && ac.key == bc.key && ac.kind == bc.kind && ac.paper.is_some() == bc.paper.is_some(),
            (Self::Levels(a), Self::Levels(b)) => {
                a.layer == b.layer
                    && a.epoch == b.epoch
                    && a.trial_serial == b.trial_serial
                    && a.markers().iter().zip(b.markers()).all(|(x, y)| x.key == y.key)
            }
            (Self::Numeric(a), Self::Numeric(b)) => {
                a.id == b.id && a.group_id == b.group_id && a.numeric.same_rules(&b.numeric)
            }
            (Self::Range { id: a, bounds: p, .. }, Self::Range { id: b, bounds: q, .. }) => {
                a == b && p.iter().zip(q.iter()).all(|(a, b)| {
                    a.id == b.id && a.group_id == b.group_id && a.numeric.same_rules(&b.numeric)
                })
            }
            (
                Self::Choice {
                    id: a,
                    segmented: p,
                    labeled: g,
                    columns: c,
                    beside: e,
                    before: m,
                    heading: k,
                    items: x,
                    ..
                },
                Self::Choice {
                    id: b,
                    segmented: q,
                    labeled: h,
                    columns: d,
                    beside: f,
                    before: n,
                    heading: l,
                    items: y,
                    ..
                },
            ) => {
                a == b
                    && p == q && g == h && c == d && e == f && m == n && k.is_some() == l.is_some()
                    && x.len() == y.len()
                    && x.iter()
                        .zip(y)
                        .all(|(a, b)| a.action == b.action)
            }
            (
                Self::Action {
                    state: a,
                    checkable: x,
                    menu: m,
                },
                Self::Action {
                    state: b,
                    checkable: y,
                    menu: n,
                },
            ) => a.id == b.id && x == y && a.icon.is_some() == b.icon.is_some() && m.is_some() == n.is_some(),
            _ => false,
        }
    }
}

impl CommandState {
    pub(crate) fn resolved_icon(&self) -> Option<&'static str> {
        self.icon.or_else(|| self.id.icon())
    }

    pub(crate) fn choice_item(&self, label: std::sync::Arc<str>) -> ToolSetItem {
        ToolSetItem { enabled: self.enabled,
            disabled_reason: self.disabled_reason.clone(),
            tooltip: None,
            label,
            icon: self.resolved_icon().unwrap_or("select"),
            action: UiAction::Invoke { command: self.id },
            tap_action: None,
            selected: self.selected,
            preview: None,
            changed: false,
        }
    }
}

impl ColorPickerState {
    pub fn panel_choices(&self, l: &Localizer) -> impl Iterator<Item = (&'static str, std::sync::Arc<str>, Vec<ToolSetItem>)> {
        let copy = crate::native_copy::SamplerCopy::new(l);
        let item = |label, icon, action, selected| ToolSetItem {
            label, icon, action, selected, enabled: true, disabled_reason: None, tooltip: None,
            tap_action: None, preview: None, changed: false,
        };
        let sources = (!self.calibrating).then(|| {
            let items = [(false, copy.visible_color), (true, copy.selected_layer)].into_iter()
                .filter(|(layer, _)| !layer || self.can_sample_layer)
                .map(|(layer, label)| item(label, if layer { "layers" } else { "eye" },
                    UiAction::ColorPicker { action: ColorPickerAction::Source { layer } }, self.layer == layer)).collect();
            ("variant", copy.source, items)
        });
        let sizes = self.sample_sizes.iter().filter_map(|width| copy.sizes.iter().find(|(w, _)| w == width))
            .map(|(width, label)| item(label.clone(), "eyedropper",
                UiAction::SetColorSampleSize { width: *width }, self.sample_width == *width)).collect();
        sources.into_iter().chain(std::iter::once(("sample-size", copy.sample_size, sizes)))
    }
}

pub(crate) enum SettingEntry<'a> {
    Single(&'a ToolSetting),
    Range { id: &'static str, label: std::sync::Arc<str>, bounds: [&'a ToolSetting; 2] },
}

pub(crate) fn tool_panel_settings<'a>(
    settings: &'a [ToolSetting], keys: Option<&'a [&'static str]>,
) -> impl Iterator<Item = &'a ToolSetting> {
    settings.iter().filter(move |s| keys.is_none_or(|ids| ids.contains(&s.id)))
}

impl UiState {
    pub(crate) fn joined_tool_actions(&self) -> Vec<(&ToolSettingAction, &CommandState)> {
        self.tool_actions.iter()
            .filter_map(|action| self.commands.iter().find(|c| c.id == action.command).map(|state| (action, state)))
            .collect()
    }

    pub(crate) fn choice_option(id: &'static str, label: std::sync::Arc<str>, segmented: bool, mut items: Vec<ToolSetItem>) -> Option<ToolOption> {
        if let Some(selected) = items.iter().rposition(|item| item.selected) {
            for (index, item) in items.iter_mut().enumerate() { item.selected = index == selected; }
        }
        (items.len() > 1).then_some(ToolOption::Choice {
            id, label, segmented, labeled: false, columns: None, beside: None, before: None, heading: None, reset: None, items,
        })
    }

    pub(crate) fn grouped_action_choice(&self, group: ToolActionGroup, joined: &[(&ToolSettingAction, &CommandState)]) -> Option<ToolOption> {
        let mut default_item = None;
        let mut items = Vec::new();
        for &(action, state) in joined {
            if action.group() != Some(group) { continue; }
            if action.reset_default { default_item = Some(items.len()); }
            items.push(state.choice_item(crate::tool_action_label(state, &self.localization)));
        }
        Self::choice_option(group.id(), group.localized_label(&self.localization), group.segmented(), items)
            .map(|opt| opt.with_choice_reset(default_item.map(ChoiceReset::Item)))
    }

    pub(crate) fn setting_entries<'a>(&self, settings: impl IntoIterator<Item = &'a ToolSetting>, pair_tonal: bool) -> Vec<SettingEntry<'a>> {
        let mut out = Vec::new();
        let mut fields = settings.into_iter().peekable();
        while let Some(field) = fields.next() {
            if pair_tonal && field.id == "tonal_lower" && fields.peek().is_some_and(|next| next.id == "tonal_upper") {
                out.push(SettingEntry::Range {
                    id: "tonal",
                    label: self.localization.text(MessageId::TOOLBAR_RANGE_IN_STOPS_RELATIVE_TO_REFERENCE_WHITE_0),
                    bounds: [field, fields.next().unwrap()],
                });
            } else {
                out.push(SettingEntry::Single(field));
            }
        }
        out
    }

    pub(crate) fn tool_setting_options(&self) -> Vec<ToolOption> {
        let mut options = Vec::new();
        if let LayerCanvasTool::Figure { shape, .. } = self.layer_tools.tool {
            let modes: Vec<_> = self.tool_set.subtools.iter().filter(|item| matches!(
                item.action,
                UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: s, .. } } } if s == shape
            )).cloned().collect();
            let default = modes.iter().position(|item| matches!(
                item.action,
                UiAction::Layer { action: LayerAction::Tool { tool: LayerCanvasTool::Figure { paint, .. } } }
                    if paint == layer_core::FigurePaint::default()
            )).map(ChoiceReset::Item);
            options.extend(Self::choice_option("figure-mode", self.localization.text(MessageId::TOOL_CONTROL_OUTLINE_OR_FILL), true, modes)
                .map(|opt| opt.with_choice_reset(default)));
        }
        let eraser_modes: Vec<_> = self.tool_set.subtools.iter().filter(|item| matches!(
            item.action,
            UiAction::Invoke { command: CommandId::EraseTouchedPart | CommandId::EraseWholePaths | CommandId::EraseToIntersection }
        )).cloned().collect();
        let eraser_default = eraser_modes.iter().position(|item| matches!(
            item.action,
            UiAction::Invoke { command } if crate::session::vector_eraser(command) == Some(crate::settings::VectorEraser::default())
        )).map(ChoiceReset::Item);
        if let Some(choice) = Self::choice_option("vector-eraser-mode", self.localization.text(MessageId::COMMAND_ERASER), true, eraser_modes) {
            return vec![choice.with_choice_reset(eraser_default)];
        }
        let joined = self.joined_tool_actions();
        let mut seen_groups = Vec::new();
        for &(action, state) in &joined {
            if let Some(group) = action.group() && action.checkable {
                if !seen_groups.contains(&group) {
                    seen_groups.push(group);
                    options.extend(self.grouped_action_choice(group, &joined));
                }
                continue;
            }
            options.push(ToolOption::Action { state: state.clone(), checkable: action.checkable, menu: action.menu.clone() });
        }
        options.extend(self.tool_extra.iter().cloned());
        for entry in self.setting_entries(&self.tool_settings, true) {
            options.push(match entry {
                SettingEntry::Single(field) => ToolOption::Numeric(field.clone()),
                SettingEntry::Range { id, label, bounds: [low, high] } => ToolOption::Range { id, label, bounds: [low.clone(), high.clone()] },
            });
        }
        options
    }

    pub fn tool_panel_settings(&self) -> impl Iterator<Item = &ToolSetting> {
        tool_panel_settings(&self.tool_settings, self.key_settings.as_deref())
    }
    pub fn toolbar_component(&self, control: ToolbarControl) -> Option<ToolbarComponentView> {
        control.is_component().then(|| ToolbarComponentView {
            context: self.toolbar_context(),
            value_label: control.slider().map_or_else(|| "".into(), |binding| self.localization.text(
                binding.caption(binding.field(self).is_some_and(|field| field.numeric.on_screen)))),
            numeric: control.slider().and_then(|binding| binding.field(self)),
            bookmarks: control.slider().map_or_else(Vec::new, |binding| {
                let current = binding.field(self).map(|f| f.value);
                self.settings.slider_bookmarks.get(&self.brush.preset.to_string())
                    .map_or_else(Vec::new, |marks| marks.view(&binding, current))
            }),
            options: if control.options_style().is_some() {
                self.tool_options()
            } else {
                Vec::new()
            },
        })
    }
    pub fn toolbar_context(&self) -> ToolbarContext {
        ToolbarContext {
            generation: self.toolbar_context_generation,
            document: self.document_file.epoch,
            tool: self.layer_tools.tool,
            brush: self.brush.preset,
            layer: self.layer_tools.editing_layer.as_ref().map(|l| l.id),
            mask: self
                .layer_tools
                .editing_layer
                .as_ref()
                .is_some_and(|l| l.mask_selected),
            operation: self
                .tool_actions
                .iter()
                .any(|a| a.command == CommandId::ApplyTransform),
        }
    }
    pub(crate) fn tool_choices_follow_commands(&mut self) {
        let choices = self.tool_extra.iter_mut().filter_map(|option| match option { ToolOption::Choice { items, .. } => Some(items), _ => None });
        for item in choices.flatten() {
            let UiAction::Invoke { command } = item.action else { continue };
            let Some(state) = self.commands.iter().find(|state| state.id == command) else { continue };
            (item.enabled, item.selected) = (state.enabled, state.selected);
            item.disabled_reason.clone_from(&state.disabled_reason);
        }
    }
    pub fn tool_options(&self) -> Vec<ToolOption> {
        use CommandId::*;
        let mut options = Vec::new();
        // Completion actions precede values. Overflow always retains access
        // to the complete form, even when neither action fits inline.
        let completion = |c| {
            matches!(
                c,
                ApplyTransform | CancelTransform | CompleteSelection | CancelSelection
            )
        };
        let joined = self.joined_tool_actions();
        let to_action = |(a, state): &(&ToolSettingAction, &CommandState)| ToolOption::Action {
            state: (*state).clone(),
            checkable: a.checkable,
            menu: a.menu.clone(),
        };
        options.extend(joined.iter().filter(|(a, _)| completion(a.command)).map(to_action));
        let choice = Self::choice_option;
        if !self.toolbar_context().operation {
            options.extend(choice("tool", self.localization.text(MessageId::TOOLBAR_TOOL), false, self.tool_set.groups.clone()));
            let (samples, variants): (Vec<_>, Vec<_>) = self
                .tool_set
                .subtools
                .iter()
                .cloned()
                .partition(|i| matches!(i.action, UiAction::SetColorSampleSize { .. }));
            let label = if self.layer_tools.tool.picks_color()
                || matches!(self.layer_tools.tool, LayerCanvasTool::Region { .. })
            {
                self.localization.text(MessageId::TOOLBAR_SOURCE)
            } else {
                self.localization.text(MessageId::TOOLBAR_VARIANT)
            };
            if self.layer_tools.tool.picks_color() {
                if !self.color_picker.calibrating { options.extend(choice("picker-style", self.localization.text(MessageId::TOOLBAR_STYLE), false, variants)); }
                options.extend(self.color_picker.panel_choices(&self.localization)
                    .filter_map(|(id, label, items)| choice(id, label, false, items)));
            } else {
                options.extend(choice("variant", label, false, variants));
                options.extend(choice("sample-size", self.localization.text(MessageId::TOOLBAR_SAMPLE_SIZE), false, samples));
            }
        }
        let mut grouped_choices = Vec::new();
        for group in [
            ToolActionGroup::TransformMode,
            ToolActionGroup::TransformInterpolation,
            ToolActionGroup::TransformWarpGrid,
            ToolActionGroup::SelectionMode,
            ToolActionGroup::SelectionSource,
            ToolActionGroup::FillScope,
            ToolActionGroup::ColorMixing,
        ] {
            let option = self.grouped_action_choice(group, &joined);
            if group == ToolActionGroup::ColorMixing { grouped_choices.extend(option); }
            else { options.extend(option); }
        }
        let (mut anchored, extras): (Vec<_>, Vec<_>) = self.tool_extra.iter()
            .filter(|option| !matches!(option,ToolOption::Choice {id:"gradient-shape",..})).cloned().partition(|option| option.anchor().is_some());
        options.extend(extras);
        let details = options.len();
        for entry in self.setting_entries(&self.tool_settings, true) {
            let anchor_id = match &entry {
                SettingEntry::Single(field) => field.id,
                SettingEntry::Range { bounds: [low, _], .. } => low.id,
            };
            while let Some(index) = anchored.iter().position(|option| option.anchor() == Some(anchor_id)) {
                options.push(anchored.remove(index));
            }
            options.push(match entry {
                SettingEntry::Single(field) => ToolOption::Numeric(field.clone()),
                SettingEntry::Range { id, label, bounds: [low, high] } => ToolOption::Range {
                    id,
                    label,
                    bounds: [low.clone(), high.clone()],
                },
            });
        }
        options.extend(anchored);
        if !grouped_choices.is_empty() {
            options.extend(grouped_choices);
            options[details..].sort_by_key(|option| crate::tool_settings::group_order(match option {
                ToolOption::Numeric(field) => field.group_id,
                ToolOption::Range { bounds, .. } => bounds[0].group_id,
                ToolOption::Choice { id: "color-mixing", .. } => MessageId::TOOL_SETTING_GROUP_MIXING.key(),
                choice @ ToolOption::Choice { .. } => choice.anchor()
                    .and_then(|id| self.tool_settings.iter().find(|field| field.id == id)).map_or("", |field| field.group_id),
                _ => "",
            }));
        }
        options.extend(joined.iter().filter(|(a, _)| !completion(a.command) && a.group().is_none()).map(to_action));
        options
    }
}

/// Native natural sizes and theme spacing are supplied by the host. The core
/// chooses a contiguous prefix and always reserves access to the complete form.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct ToolOptionsLayout {
    pub fields: Vec<Option<Bounds>>,
    pub more: Bounds,
}
impl ToolOptionsLayout {
    pub fn pin_trailing(&mut self, index: usize, size: [f32; 2], axis: Axis, gap: f32) {
        if self.fields.get(index).is_none_or(Option::is_some) { return; }
        let ([w, h], gap, horiz) = (size.map(finite_size), finite_size(gap), axis == Axis::Horizontal);
        let limit = if horiz { self.more.x - gap } else { self.more.y - gap };
        if w == 0. || h == 0. || (if horiz { w } else { h }) > limit { return; }
        loop {
            match self.fields.iter().enumerate().rev().find_map(|(i, f)| f.map(|b| (i, b))) {
                Some((_, b)) if horiz && b.x + b.width + gap + w <= limit => {
                    self.fields[index] = Some(Bounds { x: b.x + b.width + gap, y: b.y, width: w, height: b.height.max(h) });
                    return;
                }
                Some((_, b)) if !horiz && b.y + b.height + gap + h <= limit => {
                    self.fields[index] = Some(Bounds { x: 0., y: b.y + b.height + gap, width: w, height: h });
                    return;
                }
                Some((i, _)) => self.fields[i] = None,
                None => { self.fields[index] = Some(Bounds { x: 0., y: 0., width: w, height: h }); return; }
            }
        }
    }
}
pub fn tool_options_layout(
    width: f32,
    height: f32,
    axis: Axis,
    sizes: &[[f32; 2]],
    button: [f32; 2],
    gap: f32,
) -> ToolOptionsLayout {
    let width = finite_size(width);
    let height = finite_size(height);
    let gap = finite_size(gap);
    let vertical = axis == Axis::Vertical;
    let more = Bounds {
        x: (width - finite_size(button[0])).max(0.),
        y: (height - finite_size(button[1])).max(0.),
        width: finite_size(button[0]).min(width),
        height: finite_size(button[1]).min(height),
    };
    let mut fields = vec![None; sizes.len()];
    let (mut start, mut y) = (0, 0.);
    while start < sizes.len() {
        let (mut end, mut x) = (start, 0.);
        let mut row_height = finite_size(button[1]);
        // Measure each row separately: a stacked segmented choice must not
        // stretch every other row to the height of its whole button bar.
        while end < sizes.len() {
            let [w, h] = sizes[end].map(finite_size);
            if w == 0. || h == 0. || w > width {
                break;
            }
            let w = if vertical && width < w * 2. + gap {
                width
            } else {
                w
            };
            if x + w > width || y + row_height.max(h) > height {
                break;
            }
            fields[end] = Some(Bounds {
                x,
                y,
                width: w,
                height: h,
            });
            row_height = row_height.max(h);
            x += w + gap;
            end += 1;
        }
        if end == start {
            break;
        }
        for i in start..end {
            let b = fields[i].as_mut().unwrap();
            b.height = row_height;
            if b.y + b.height + gap > more.y && b.x + b.width + gap > more.x {
                fields[i..].fill(None);
                return ToolOptionsLayout { fields, more };
            }
        }
        start = end;
        y += row_height + gap;
    }
    ToolOptionsLayout { fields, more }
}

fn finite_size(v: f32) -> f32 {
    if v.is_finite() { v.max(0.0) } else { 0.0 }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct ToolbarSliderReadoutMetrics {
    pub units_below: bool,
    pub inset: f32,
    pub gap: f32,
    pub extent: f32,
}

pub fn toolbar_slider_readout_metrics(style: TileStyle, axis: Axis) -> ToolbarSliderReadoutMetrics {
    ToolbarSliderReadoutMetrics {
        units_below: axis == Axis::Vertical && matches!(style, TileStyle::Small | TileStyle::Medium),
        inset: PANEL_CONTROL_METRICS.field_padding,
        gap: PANEL_COMPOUND_SPACING,
        extent: toolbar_slider_readout_extent(style.size()[usize::from(axis == Axis::Vertical)], axis),
    }
}

pub fn toolbar_slider_readout_extent(along: f32, axis: Axis) -> f32 {
    along.max(if axis == Axis::Horizontal { TILE_SIZE * 2. }
        else { PANEL_CONTROL_METRICS.control_height * 2. + PANEL_COMPOUND_SPACING })
}

/// Equal end insets around the editable track. The empty leading inset remains
/// a hold-to-reorder target without reserving space for a numeric readout.
pub fn toolbar_slider_layout(width: f32, height: f32, axis: Axis) -> [Bounds; 2] {
    let layout = toolbar_slider_styled_layout(width, height, axis, TileStyle::Small, ToolbarSliderStyle::default(), true);
    [layout.cap, layout.track]
}

pub fn toolbar_slider_scale(cross: f32) -> f32 {
    if cross.is_finite() && cross > 0. { cross / TILE_SIZE } else { 1. }
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct ToolbarSliderPaint {
    pub inset: f32,
    pub cross: f32,
    pub wide: f32,
    pub narrow: f32,
    pub tip: [f32; 2],
    pub mark: [f32; 2],
    pub thumb: [f32; 2],
    pub radius: f32,
}
pub const TOOLBAR_SLIDER_PAINT: ToolbarSliderPaint = ToolbarSliderPaint {
    inset: 2.,
    cross: 18.,
    wide: 8.,
    narrow: 2.5,
    tip: [3., 1.],
    mark: [14., 2.],
    thumb: [layer_render::BRUSH_THUMB_SHAPE.along, layer_render::BRUSH_THUMB_SHAPE.across],
    radius: 4.,
};

pub const TOOLBAR_SLIDER_MOUSE_SLOP: f32 = 3.0;

pub fn toolbar_slider_dragging_with_slop(moved: bool, delta: [f32; 2], slop: f32) -> bool {
    moved || delta[0].hypot(delta[1]) >= slop
}

pub fn toolbar_slider_dragging(moved: bool, delta: [f32; 2]) -> bool {
    toolbar_slider_dragging_with_slop(moved, delta, TOOLBAR_SLIDER_MOUSE_SLOP)
}

#[test]
fn slider_contacts_leave_a_tap_preview_open_and_retain_drag_admission() {
    assert!(!toolbar_slider_dragging(false, [1., 2.]));
    assert!(toolbar_slider_dragging(false, [0., 3.]));
    assert!(toolbar_slider_dragging(false, [-3., 0.]));
    assert!(toolbar_slider_dragging(true, [0., 0.]));
}

pub fn toolbar_slider_preview_placement(handle: Bounds, strip: Bounds, viewport: Bounds, axis: Axis, side: f32) -> (Edge, Bounds) {
    let vertical = axis == Axis::Vertical;
    let leading = if vertical { strip.x + strip.width * 0.5 < viewport.x + viewport.width * 0.5 }
        else { strip.y + strip.height * 0.5 < viewport.y + viewport.height * 0.5 };
    let before = if vertical { strip.x - viewport.x } else { strip.y - viewport.y };
    let after = if vertical { viewport.x + viewport.width - strip.x - strip.width }
        else { viewport.y + viewport.height - strip.y - strip.height };
    let leading = if leading { after >= side + 8. || after >= before } else { before < side + 8. && after > before };
    let direction = if vertical { if leading { Edge::Right } else { Edge::Left } }
        else if leading { Edge::Bottom } else { Edge::Top };
    let (x, y) = match direction {
        Edge::Right => (strip.x + strip.width + 8., handle.y + handle.height * 0.5 - side * 0.5),
        Edge::Left => (strip.x - side - 8., handle.y + handle.height * 0.5 - side * 0.5),
        Edge::Bottom => (handle.x + handle.width * 0.5 - side * 0.5, strip.y + strip.height + 8.),
        Edge::Top => (handle.x + handle.width * 0.5 - side * 0.5, strip.y - side - 8.),
    };
    (direction, Bounds { x: x.clamp(viewport.x + 8., (viewport.x + viewport.width - side - 8.).max(viewport.x + 8.)),
        y: y.clamp(viewport.y + 8., (viewport.y + viewport.height - side - 8.).max(viewport.y + 8.)), width: side, height: side })
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct ToolbarSliderLayout {
    pub cap: Bounds,
    pub track: Bounds,
    pub show_value: bool,
}

pub fn toolbar_slider_styled_layout(width: f32, height: f32, axis: Axis, tile: TileStyle, style: ToolbarSliderStyle, grip: bool) -> ToolbarSliderLayout {
    let width = finite_size(width);
    let height = finite_size(height);
    let vertical = axis == Axis::Vertical;
    let cap = if grip { 8_f32.min(if vertical { height } else { width } / 2.) } else { 0. };
    let show_value = grip && style.show_value && (if vertical { height } else { width }) >= 4. * tile.size()[usize::from(vertical)];
    let header = if show_value {
        toolbar_slider_readout_extent(tile.size()[usize::from(vertical)], axis).min(
            (if vertical { height } else { width }) - cap)
    } else { cap }.max(0.);
    let [cap, track] = if vertical {
        [
            Bounds {
                width,
                height: header,
                ..Bounds::default()
            },
            Bounds {
                y: header,
                width,
                height: height - header - cap,
                ..Bounds::default()
            },
        ]
    } else {
        [
            Bounds {
                width: header,
                height,
                ..Bounds::default()
            },
            Bounds {
                x: header,
                width: width - header - cap,
                height,
                ..Bounds::default()
            },
        ]
    };
    ToolbarSliderLayout { cap, track, show_value }
}

/// Icons belong to the shared field schema, including compact native hosts.
pub fn tool_setting_icon(id: &str) -> &'static str {
    match id {
        "size" | "selection_brush_size" | "refine_edge_size" => "brush-size",
        "refine_edge_width" => "edge-width",
        "thinnest_line" => "correct-thin",
        "unfilled_size" => "size",
        "figure_corner_radius" | "corner_sharpness" | "point_corner" => "corner-points",
        "figure_corners" => "polygon",
        "figure_points" | "figure_inner_radius" => "star",
        "size_jitter" => "size-variation",
        "opacity" | "opacity@random" | "stamp_opacity" | "selection_brush_opacity" => "opacity",
        "flow" | "flow@random" | "grain_contact_gain" | "paper_pressure" | "watercolor_flow" | "blend_pressure" => "flow",
        "smoothing_strength" | "pressure_smoothing" => "edge-smooth",
        "hardness" | "point_softness" | "watercolor_edge_softness" | "selection_brush_hardness" | "grain_edge_softness" | "blend_contact_softness" => "hardness",
        "roundness" => "ellipse",
        "thickness" => "rectangle",
        "material_hardness" => "material-hardness",
        "edge_roughness" => "ink",
        "spacing" | "spacing_jitter" | "spacing_offset_px" => "brush-spacing",
        "count" | "count_jitter" => "spray",
        "scatter_along" | "scatter_across" | "scatter_bias" | "shift_along" | "shift_across" => "scatter",
        "timed_emission" => "airbrush",
        "fade_steps" | "falloff_distance" | "ink_depletion" => "pen-fade",
        "flip_x" => "flip-horizontal",
        "flip_y" => "flip-vertical",
        "stamp_hue_jitter" | "stroke_hue_jitter" | "stamp_saturation_jitter" | "stroke_saturation_jitter" | "hue_shift" | "saturation_shift" => "hue_saturation",
        "stamp_lightness_jitter" | "stroke_lightness_jitter" | "lightness_shift" | "point_shift" => "blend-lightness",
        "stamp_secondary_jitter" | "stroke_secondary_jitter" | "second_color_mix" => "color-swap",
        "angle" | "transform_angle" | "ruler_angle" => "angle",
        "ruler_grid_size" => "size",
        "ruler_lens" => "zoom-in",
        "ruler_turn" => "rotate-right",
        "ruler_bend" => "warp",
        "rotation_jitter" => "rotation-variation",
        "grain_depth" | "grain_depth@random" | "grain_fill_gaps" | "grain_contact_contrast" => "grain",
        "grain_paper_tooth" => "paper",
        "grain_scale" | "grain_repeat_length" | "edge_size" | "edge_scale_px" | "second_size" | "second_size_offset" => "size",
        "grain_rotation" => "rotate-right",
        "grain_brightness" => "exposure",
        "grain_contrast" => "brightness_contrast",
        "grain_grows" => "brush-size",
        "grain_turns" => "rotation-variation",
        "alpha_threshold" => "threshold",
        "follow_direction" => "pen-direction",
        "follow_twist" => "pen-twist",
        "tilt_gradation" | "follow_tilt" => "pen-tilt",
        "paint" | "charge" => "paint-load",
        "water_load" | "watercolor_capacity" | "drying_time" | "wetness_jitter" => "water",
        "pull" | "watercolor_pull_scale" | "blend_lift" => "color-pickup",
        "dilution" => "dilution",
        "attack" => "pressure-refill",
        "charge_depletion" => "pen-fade",
        "blur" => "feather",
        "wet_edge" | "grain_contact_rim_relief" | "blend_rim" => "edge-strength",
        "burnt_edge" => "dodge-burn",
        "edge_width" | "grain_contact_rim_fade" => "edge-width",
        "transform_width" | "selection_width" | "selection_ratio_width" | "grain_texture_width" => "width",
        "transform_height" | "selection_height" | "selection_ratio_height" => "height",
        "transform_x" => "position-x",
        "transform_y" => "position-y",
        "selection_feather" | "tonal_softness" => "feather",
        "selection_snap_distance" => "ruler-snap",
        "tonal_lower" | "tonal_upper" => "tonal-select",
        "edge_offset" => "expand",
        "strength" | "watercolor_strength" | "blend_rate" => "strength",
        "distortion" => "distort",
        "momentum" => "motion-blur",
        "tolerance" => "color-select",
        "spread" | "grain_spread_with_pressure" => "spread",
        "streaks" | "streak_count" | "streak_strength" | "streak_fineness" | "watercolor_ridge" | "watercolor_character_scale" | "grain_interior_streaks" => "streaks",
        "sharpness" => "sharpen",
        "texture_kept" => "frequency-separation",
        "blend_lightness" => "blend-lightness",
        "grit" => "grit",
        "stretch" => "stretch",
        "swirl" => "swirl",
        "edge_keeping" => "edge-keeping",
        "detail" | "detail_size" => "high-pass",
        "cell_size" | "dither_cell_size" | "scatter_cell_size" => "mosaic",
        "swirl_size" => "swirl-size",
        "over_paint" => "over-paint",
        "average_pickup" => "average-pickup",
        "persistence" => "persistence",
        "pressure_refill" => "pressure-refill",
        id if crate::tool_settings::tip_image_of(id).is_some() => "image",
        id if crate::tool_settings::point_place(id).is_some() => "pen-tilt",
        "min_size" | "max_size" | "grain_zoom" => "brush-size",
        "height_jitter" => "height",
        "width_jitter" => "width",
        "run_out" => "pen-distance",
        "motion_filter" | "motion_filter_expression" | "stabilization" => "edge-smooth",
        "taper_pressure" => "taper-fixed",
        id if id.starts_with("pen_taper_") || id.starts_with("touch_taper_") => "taper-fixed",
        "grain_depth_min" | "grain_depth_jitter" | "grain_movement" => "grain",
        "min_opacity" | "max_opacity" => "opacity",
        "stamp_darkness_jitter" | "stroke_darkness_jitter" => "blend-lightness",
        "pressure_lag" | "finger_pressure" | "finger_pressure_erasing" | "bleed_by_pressure" => "pen-pressure",
        "tilt_start" => "pen-tilt",
        id => match crate::tool_settings::words::part_of(id).and_then(|part| part.input()) {
            Some(crate::PenInput::Tilt) => "pen-tilt",
            Some(crate::PenInput::Twist) => "pen-twist",
            Some(crate::PenInput::Speed) => "pen-speed",
            Some(_) => "pen-pressure",
            None => id.strip_prefix("second_").or_else(|| crate::tool_settings::fixed_change(id).map(|change| change.setting)).map_or("settings", tool_setting_icon),
        },
    }
}

#[cfg(test)]
mod slider_geometry_tests {
    use super::*;

    #[test]
    fn phone_slider_scales_the_existing_small_brush_control() {
        for cross in [28., 35.5, 36., 40.5, 42.375, 47., 48.] {
            let scale = toolbar_slider_scale(cross);
            assert!((36. * scale - cross).abs() < 0.0001);
            assert!((16. * scale / cross - 16. / 36.).abs() < 0.0001);
            assert!((26. * scale / cross - 26. / 36.).abs() < 0.0001);
        }
    }

    #[test]
    fn slider_preview_follows_the_handle_inside_every_window_edge() {
        for viewport in [Bounds {width:412.,height:891.,..Bounds::default()},
            Bounds {width:891.,height:412.,..Bounds::default()},Bounds {width:320.,height:568.,..Bounds::default()},
            Bounds {width:320.,height:320.,..Bounds::default()}] {
            for edge in [Edge::Top,Edge::Right,Edge::Bottom,Edge::Left] {
                let vertical=matches!(edge,Edge::Left|Edge::Right);
                let axis=if vertical {Axis::Vertical} else {Axis::Horizontal};
                let strip=match edge {
                    Edge::Top=>Bounds {x:8.,y:8.,width:viewport.width-16.,height:47.},
                    Edge::Bottom=>Bounds {x:8.,y:viewport.height-55.,width:viewport.width-16.,height:47.},
                    Edge::Left=>Bounds {x:8.,y:8.,width:47.,height:viewport.height-16.},
                    Edge::Right=>Bounds {x:viewport.width-55.,y:8.,width:47.,height:viewport.height-16.},
                };
                for position in [0.,0.25,0.5,0.75,1.] {
                    let handle=if vertical {Bounds {y:strip.y+(strip.height-10.)*position,height:10.,..strip}}
                        else {Bounds {x:strip.x+(strip.width-10.)*position,width:10.,..strip}};
                    let (direction,popup)=toolbar_slider_preview_placement(handle,strip,viewport,axis,180.);
                    assert_eq!(direction,match edge {Edge::Top=>Edge::Bottom,Edge::Bottom=>Edge::Top,Edge::Left=>Edge::Right,Edge::Right=>Edge::Left});
                    assert!(popup.x>=8. && popup.y>=8. && popup.x+popup.width<=viewport.width-8. && popup.y+popup.height<=viewport.height-8.);
                    let center=if vertical {popup.y+90.} else {popup.x+90.};
                    let expected=if vertical {handle.y+handle.height*0.5} else {handle.x+handle.width*0.5};
                    let length=if vertical {viewport.height} else {viewport.width};
                    assert!((center-expected.clamp(98.,length-98.)).abs()<0.0001);
                }
            }
        }
    }
}

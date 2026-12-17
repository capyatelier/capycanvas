use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CanvasBarRow {
    Bottom,
    Upper,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CanvasBarFace {
    Action,
    Toggle,
    ChoiceIcon,
    ChoiceWord,
    ChoiceMode,
    ToneStrip,
    ScalarGlyph,
    ScalarName,
    Count,
    GradientStrip,
    Checklist,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CanvasBarSetting {
    pub id: String,
    pub face: CanvasBarFace,
    pub row: CanvasBarRow,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SettingsBarEntry {
    pub id: String,
    pub visible: bool,
    pub item: Option<CanvasBarItem>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FittedBarRect {
    pub id: String,
    pub bounds: Bounds,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub compact: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SettingsBarFit {
    pub size: [f32; 2],
    pub items: Vec<FittedBarRect>,
    pub more: Bounds,
    pub completion: Vec<FittedBarRect>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paged_sliders: Vec<String>,
}

const MAX_ORDINARY_SLIDERS: usize = 3;
const TWO_ROW_OUTER_PADDING: f32 = 4.;
const TWO_ROW_GAP: f32 = 2.;

fn is_ordinary_slider(face: CanvasBarFace) -> bool {
    matches!(face, CanvasBarFace::ScalarGlyph | CanvasBarFace::ScalarName)
}

pub fn fit_settings_bar_in(
    bar: &CanvasBarView,
    measure: &CanvasBarMeasure,
    max_width: f32,
    phone: bool,
) -> SettingsBarFit {
    struct Slot<'a> { id: &'a str, face: CanvasBarFace, natural: f32, min: f32, compact_w: Option<f32>, width: f32, compact: bool }
    let gap = measure.gap.max(0.);
    let bottom_height = measure.height.max(0.);
    let has_upper = bar.items.iter().any(|item| item.setting.as_ref().is_some_and(|s| s.row == CanvasBarRow::Upper));
    let (outer_padding, row_gap) = if has_upper { (TWO_ROW_OUTER_PADDING, TWO_ROW_GAP) } else { (0., 0.) };
    let bottom_y = outer_padding + if has_upper { bottom_height + row_gap } else { 0. };
    let inner_limit = (max_width - 2. * outer_padding).max(0.);

    let (mut scope_width, mut slots, mut upper_indices, mut sliders_kept) = (None, Vec::new(), Vec::new(), 0usize);
    for (index, item) in bar.items.iter().enumerate() {
        let Some(setting) = item.setting.as_ref() else { continue };
        let natural = measure.items.get(index).copied().unwrap_or(0.);
        if setting.id == "filter-scope" {
            scope_width = Some(natural);
        } else if setting.row == CanvasBarRow::Upper {
            upper_indices.push((index, setting.id.as_str(), natural));
        } else {
            if is_ordinary_slider(setting.face) {
                if sliders_kept >= MAX_ORDINARY_SLIDERS { continue; }
                sliders_kept += 1;
            }
            let (min, compact_w) = match setting.face {
                CanvasBarFace::ScalarGlyph => ((natural * 0.65).clamp(68., 120.).min(natural), None),
                CanvasBarFace::ScalarName => ((natural * 0.62).clamp(84., 120.).min(natural), None),
                CanvasBarFace::GradientStrip => (76.0_f32.min(natural), None),
                CanvasBarFace::ChoiceWord | CanvasBarFace::Checklist => ((natural * 0.72).max(56.).min(natural), None),
                CanvasBarFace::Count => ((bottom_height * 2. + 2. * gap + 32.).min(natural), None),
                CanvasBarFace::ChoiceMode => (natural, Some(bottom_height)),
                CanvasBarFace::ToneStrip => ((natural * 0.72).max(112.).min(natural), Some(bottom_height)),
                CanvasBarFace::Action | CanvasBarFace::Toggle | CanvasBarFace::ChoiceIcon => (natural, None),
            };
            slots.push(Slot { id: setting.id.as_str(), face: setting.face, natural, min, compact_w, width: natural, compact: false });
        }
    }

    let mut reserved_w = measure.more.max(0.) + scope_width.map_or(0., |w| w + gap);
    for index in 0..bar.completion.len() {
        reserved_w += gap + measure.completion.get(index).copied().unwrap_or(0.);
    }
    let total_w = |slots: &[Slot<'_>]| if slots.is_empty() { reserved_w } else {
        slots.iter().map(|s| s.width).sum::<f32>() + gap * (slots.len() - 1) as f32 + if reserved_w > 0. { gap + reserved_w } else { 0. }
    };
    let shrink = |slots: &mut [Slot<'_>]| {
        for s in slots.iter_mut() { s.width = if s.compact { s.compact_w.unwrap_or(s.natural) } else { s.natural }; }
        let excess = total_w(slots) - inner_limit;
        if excess <= 0. { return true; }
        let floor = |s: &Slot<'_>| if s.compact { 56.0_f32.min(s.width) } else { s.min };
        let slack: f32 = slots.iter().map(|s| (s.width - floor(s)).max(0.)).sum();
        if slack > 0. {
            let ratio = (excess / slack).min(1.);
            for s in slots.iter_mut() {
                let fl = floor(s);
                s.width = (s.width - (s.width - fl).max(0.) * ratio).floor().max(fl);
            }
        }
        total_w(slots) <= inner_limit + 0.5
    };
    let mut paged_sliders = Vec::new();
    let page = |slots: &mut Vec<Slot<'_>>, paged: &mut Vec<String>| {
        if !paged.is_empty() { return false; }
        let ids: Vec<String> = slots.iter().filter(|s| is_ordinary_slider(s.face)).map(|s| s.id.to_owned()).collect();
        if ids.len() < 2 { return false; }
        let chosen_id = ids[0].as_str();
        let (max_nat, max_min) = slots.iter().filter(|s| is_ordinary_slider(s.face))
            .fold((0.0_f32, 0.0_f32), |(n, m), s| (n.max(s.natural), m.max(s.min)));
        slots.retain(|s| !is_ordinary_slider(s.face) || s.id == chosen_id);
        if let Some(slot) = slots.iter_mut().find(|s| s.id == chosen_id) {
            slot.natural = max_nat;
            slot.min = max_min;
            slot.width = max_nat;
        }
        *paged = ids;
        true
    };

    if phone { page(&mut slots, &mut paged_sliders); }
    if !shrink(&mut slots) {
        let collapsed = slots.iter_mut().fold(false, |any, s| if s.compact_w.is_some() && !s.compact { s.compact = true; true } else { any });
        if (!collapsed || !shrink(&mut slots)) && (!page(&mut slots, &mut paged_sliders) || !shrink(&mut slots)) {
            while !slots.is_empty() && !shrink(&mut slots) {
                if slots.len() == 1 && (slots[0].compact || !matches!(slots[0].face, CanvasBarFace::Action | CanvasBarFace::Toggle | CanvasBarFace::ChoiceIcon | CanvasBarFace::Count | CanvasBarFace::ChoiceMode)) {
                    let room = (inner_limit - if reserved_w > 0. { reserved_w + gap } else { 0. }).floor();
                    if room >= 48. { slots[0].width = room; break; }
                }
                if is_ordinary_slider(slots.pop().unwrap().face) { paged_sliders.clear(); }
            }
        }
    }

    let mut items = Vec::with_capacity(upper_indices.len() + slots.len() + usize::from(scope_width.is_some()));
    let mut upper_w = 0.0_f32;
    for (index, id, width) in upper_indices {
        if upper_w > 0. && upper_w + gap + width > inner_limit && index > 0 { continue; }
        let x = outer_padding + if upper_w > 0. { upper_w + gap } else { 0. };
        items.push(FittedBarRect { id: id.into(), bounds: Bounds { x, y: outer_padding, width, height: bottom_height }, compact: false });
        upper_w = (x - outer_padding) + width;
    }
    let mut cursor = outer_padding;
    for slot in slots {
        if cursor > outer_padding { cursor += gap; }
        items.push(FittedBarRect { id: slot.id.into(), bounds: Bounds { x: cursor, y: bottom_y, width: slot.width, height: bottom_height }, compact: slot.compact });
        cursor += slot.width;
    }
    if let Some(width) = scope_width {
        if cursor > outer_padding { cursor += gap; }
        items.push(FittedBarRect { id: "filter-scope".into(), bounds: Bounds { x: cursor, y: bottom_y, width, height: bottom_height }, compact: false });
        cursor += width;
    }
    if cursor > outer_padding { cursor += gap; }
    let more = Bounds { x: cursor, y: bottom_y, width: measure.more.max(0.), height: bottom_height };
    cursor += more.width;
    let completion = bar.completion.iter().enumerate().filter_map(|(index, item)| {
        let id = item.setting_id()?;
        let width = measure.completion.get(index).copied().unwrap_or(0.);
        cursor += gap;
        let rect = FittedBarRect { id: id.into(), bounds: Bounds { x: cursor, y: bottom_y, width, height: bottom_height }, compact: false };
        cursor += width;
        Some(rect)
    }).collect();

    SettingsBarFit {
        size: [((cursor - outer_padding).max(upper_w) + 2. * outer_padding).ceil(), (bottom_y + bottom_height + outer_padding).ceil()],
        items, more, completion, paged_sliders,
    }
}

pub fn place_settings_bar(
    bar: &CanvasBarView,
    measure: &CanvasBarMeasure,
    resolved: &ResolvedLayout,
) -> (CanvasBarLayout, SettingsBarFit) {
    let mut area = resolved.work_area;
    if resolved.status.height > 0. && resolved.status.y < area.y + area.height {
        area.height = (resolved.status.y - area.y).max(0.);
    }
    let fit = fit_settings_bar_in(bar, measure, area.width - 2. * CANVAS_BAR_MARGIN, resolved.phone.is_some());
    let (bounds, side) = place_canvas_bar(area, &[], None, fit.size, CanvasBarPlacement::BottomEdge);
    (CanvasBarLayout { bounds, items: fit.items.len(), side }, fit)
}

impl CanvasBarItem {
    pub fn setting_id(&self) -> Option<&str> {
        self.setting.as_ref().map(|s| s.id.as_str())
    }

    pub(crate) fn accepts_action(&self, action: &UiAction) -> bool {
        let action = match action {
            UiAction::ToolbarEdit { action, .. } => action.as_ref(),
            other => other,
        };
        self.action_state(action).is_some_and(|state| state.enabled) || match &self.option {
            ToolOption::Numeric(field) => matches!(
                action,
                UiAction::SetToolSetting { id, .. }
                    | UiAction::StepToolSetting { id, .. }
                    | UiAction::ResetToolSetting { id }
                    | UiAction::ToolSettingContact { id, .. }
                    if id == field.id
            ),
            ToolOption::Range { bounds, .. } => matches!(
                action,
                UiAction::SetToolSetting { id, .. }
                    | UiAction::StepToolSetting { id, .. }
                    | UiAction::ResetToolSetting { id }
                    | UiAction::ToolSettingContact { id, .. }
                    if id == bounds[0].id || id == bounds[1].id
            ),
            ToolOption::Gradient(control) => {
                let UiAction::Effect { action: effect } = action else { return false };
                let effect = match effect {
                    EffectAction::Gesture { action, .. } => action.as_ref(),
                    other => other,
                };
                matches!(
                    effect,
                    EffectAction::Gradient { target, .. }
                        if control.gradient.as_ref().is_some_and(|g| &g.destination == target)
                )
            }
            _ => false,
        }
    }
}

const TOOL_BAR_SCHEMAS: &[(&str, &[(&str, bool)])] = &[
    ("fill", &[
        ("selection-source", true), ("close-gaps", true), ("tolerance", true),
        ("opacity", false), ("fill-scope", false), ("region-edges", false),
        ("edge_offset", false), ("smooth_region_edges", false), ("grain_depth", false),
        ("reference-layers", false), ("stop_at_colors", false),
    ]),
    ("lasso_fill", &[("opacity", true), ("grain_depth", false)]),
    ("enclose_fill", &[
        ("selection-source", true), ("fill-areas", true), ("close-gaps", true),
        ("tolerance", false), ("opacity", false), ("region-edges", false),
        ("edge_offset", false), ("smooth_region_edges", false), ("grain_depth", false),
        ("reference-layers", false),
    ]),
    ("paint_unfilled", &[
        ("unfilled_size", true), ("close-gaps", true), ("selection-source", false),
        ("fill-areas", false), ("tolerance", false), ("opacity", false),
        ("region-edges", false), ("edge_offset", false), ("smooth_region_edges", false),
        ("grain_depth", false), ("reference-layers", false),
    ]),
    ("gradient", &[
        ("gradient", true), ("gradient-reverse", true), ("opacity", true),
        ("gradient-interpolation", false), ("gradient-remove-stop", false), ("gradient-reset", false),
        ("grain_depth", false),
    ]),
    ("figure/line", &[("size", true), ("opacity", true)]),
    ("figure/rectangle", &[
        ("figure-mode", true), ("size", true), ("figure_corner_radius", true), ("opacity", false),
    ]),
    ("figure/ellipse", &[("figure-mode", true), ("size", true), ("opacity", false)]),
    ("figure/path", &[("figure-mode", true), ("size", true), ("opacity", false)]),
    ("figure/polygon", &[
        ("figure-mode", true), ("size", true), ("figure_corners", true), ("opacity", false),
    ]),
    ("figure/star", &[
        ("figure-mode", true), ("size", true), ("figure_points", true),
        ("figure_inner_radius", false), ("opacity", false),
    ]),
    ("ruler", &[("show_rulers", true), ("snap_rulers", true), ("delete_ruler", true)]),
    ("move", &[("move_leave_copy", true), ("transform_snapping", true)]),
    ("zoom", &[("zoom-click", true), ("zoom-drag", true), ("center_zoom_clicks", false)]),
    ("vector_eraser", &[("vector-eraser-mode", true)]),
    ("select/lasso", &[
        ("selection-mode", true),
        ("selection_feather", false),
        ("selection_antialias", false),
    ]),
    ("select/rectangle", &[
        ("selection-mode", true),
        ("selection_feather", false),
        ("selection_antialias", false),
        ("selection_fixed_ratio", false),
        ("selection_fixed_size", false),
        ("selection_from_center", false),
        ("selection_ratio_width", false),
        ("selection_ratio_height", false),
        ("selection_width", false),
        ("selection_height", false),
    ]),
    ("select/ellipse", &[
        ("selection-mode", true),
        ("selection_feather", false),
        ("selection_antialias", false),
        ("selection_fixed_ratio", false),
        ("selection_fixed_size", false),
        ("selection_from_center", false),
        ("selection_ratio_width", false),
        ("selection_ratio_height", false),
        ("selection_width", false),
        ("selection_height", false),
    ]),
    ("select/polygon", &[
        ("selection-mode", true),
        ("selection_feather", false),
        ("selection_antialias", false),
        ("selection_constrain_angles", false),
    ]),
    ("select/auto", &[
        ("selection-mode", true),
        ("tolerance", true),
        ("close-gaps", true),
        ("selection-source", false),
        ("selection_feather", false),
        ("selection_antialias", false),
        ("region-edges", false),
        ("edge_offset", false),
        ("reference-layers", false),
        ("stop_at_colors", false),
    ]),
    ("select/color", &[
        ("selection-mode", true),
        ("tolerance", true),
        ("selection-source", false),
        ("selection_feather", false),
        ("selection_antialias", false),
        ("region-edges", false),
        ("edge_offset", false),
        ("reference-layers", false),
        ("stop_at_colors", false),
    ]),
    ("select/tonal", &[
        ("selection-mode", true),
        ("tonal-tones", true),
        ("tonal_softness", true),
        ("tonal", false),
        ("selection_feather", false),
    ]),
    ("select/brush", &[
        ("selection-mode", true),
        ("selection_brush_size", true),
        ("selection_brush_hardness", true),
        ("selection_brush_opacity", false),
        ("selection_brush_pressure", false),
    ]),
];

pub fn is_settings_bar_key(key: &str) -> bool {
    TOOL_BAR_SCHEMAS.iter().any(|(name, _)| *name == key)
        || key.strip_prefix("filter/").is_some_and(|program| !program.is_empty())
}

pub fn resolve_bar_entries(saved: Option<&[BarEntry]>, defaults: &[(&str, bool)]) -> Vec<BarEntry> {
    let mut out = Vec::with_capacity(defaults.len());
    for entry in saved.unwrap_or(&[]) {
        if defaults.iter().any(|(id, _)| *id == entry.id) && !out.iter().any(|e: &BarEntry| e.id == entry.id) {
            out.push(entry.clone());
        }
    }
    for &(id, visible) in defaults {
        if !out.iter().any(|e| e.id == id) {
            out.push(BarEntry { id: id.into(), visible });
        }
    }
    out
}

fn schema_defaults(key: &str) -> Option<&'static [(&'static str, bool)]> {
    TOOL_BAR_SCHEMAS.iter().find_map(|&(name, defaults)| (name == key).then_some(defaults))
}

fn command_setting_id(command: CommandId) -> Option<&'static str> {
    Some(match command {
        CommandId::SmoothRegionEdges => "smooth_region_edges",
        CommandId::StopAtColors => "stop_at_colors",
        CommandId::ShowRulers => "show_rulers",
        CommandId::SnapRulers => "snap_rulers",
        CommandId::DeleteRuler => "delete_ruler",
        CommandId::SelectionAntialias => "selection_antialias",
        CommandId::SelectionFixedRatio => "selection_fixed_ratio",
        CommandId::SelectionFixedSize => "selection_fixed_size",
        CommandId::SelectionFromCenter => "selection_from_center",
        CommandId::SelectionConstrainAngles => "selection_constrain_angles",
        CommandId::SelectionBrushPressure => "selection_brush_pressure",
        CommandId::MoveLeaveCopy => "move_leave_copy",
        CommandId::TransformSnapping => "transform_snapping",
        CommandId::CenterZoomClicks => "center_zoom_clicks",
        _ => return None,
    })
}

fn setting_face(id: &str, option: &ToolOption) -> CanvasBarFace {
    match id {
        "selection-source" => CanvasBarFace::ChoiceIcon,
        "close-gaps" => CanvasBarFace::Toggle,
        "fill-areas" | "region-edges" | "fill-scope" | "gradient-interpolation" => CanvasBarFace::ChoiceWord,
        "figure-mode" | "vector-eraser-mode" | "selection-mode" => CanvasBarFace::ChoiceMode,
        "tonal-tones" => CanvasBarFace::ToneStrip,
        "size" | "unfilled_size" | "figure_corner_radius" | "opacity" | "selection_brush_size" | "selection_brush_opacity" => {
            CanvasBarFace::ScalarGlyph
        }
        "figure_corners" | "figure_points" => CanvasBarFace::Count,
        _ => match option {
            ToolOption::Numeric(_) | ToolOption::Range { .. } => CanvasBarFace::ScalarName,
            ToolOption::Gradient(_) => CanvasBarFace::GradientStrip,
            ToolOption::Checklist { .. } => CanvasBarFace::Checklist,
            ToolOption::Action { checkable: true, .. } => CanvasBarFace::Toggle,
            ToolOption::Action { checkable: false, .. } => CanvasBarFace::Action,
            ToolOption::Choice { segmented: true, .. } => CanvasBarFace::ChoiceMode,
            ToolOption::Choice { segmented: false, .. } => CanvasBarFace::ChoiceWord,
        },
    }
}

pub fn format_bar_count(id: &str, value: f32, localizer: &Localizer) -> Option<String> {
    let msg = match id {
        "figure_corners" => MessageId::TOOL_CONTROL_CORNERS_COUNT,
        "figure_points" => MessageId::TOOL_CONTROL_POINTS_COUNT,
        _ => return None,
    };
    let mut args = fluent_bundle::FluentArgs::new();
    args.set("count", value.round().max(0.0) as i64);
    Some(localizer.format(msg, &args))
}

fn color_mix_icon(space: layer_core::ColorMixSpace) -> &'static str {
    match space {
        layer_core::ColorMixSpace::Oklab => "color-mix-oklab",
        layer_core::ColorMixSpace::LinearRgb | layer_core::ColorMixSpace::Paint => "color-mix-linear",
        layer_core::ColorMixSpace::Classic => "color-mix-classic",
    }
}

fn gradient_sub_item(options: &[ToolOption], id: &str, localizer: &Localizer) -> Option<CanvasBarItem> {
    let (control, gradient, g) = options.iter().find_map(|option| match option {
        ToolOption::Gradient(control) => match (&control.value, control.gradient.as_ref()) {
            (layer_core::EffectValue::Gradient(grad), Some(g)) => Some((control.as_ref(), grad, g)),
            _ => None,
        },
        _ => None,
    })?;
    let enabled = !control.disabled;
    let action_item = |setting_id: &'static str, label: std::sync::Arc<str>, icon: &'static str, edit: GradientEdit| {
        let mut item = CanvasBarItem::from_item(
            setting_id,
            ToolSetItem {
                label, icon, action: g.destination.edit_action(edit, None),
                tap_action: None, selected: false, enabled, disabled_reason: None,
                tooltip: None, preview: None, changed: false,
            },
            true, false,
        ).with_setting(setting_id, CanvasBarFace::Action, CanvasBarRow::Bottom);
        item.icon = Some(icon);
        item
    };
    match id {
        "gradient-reverse" => Some(action_item("gradient-reverse", g.reverse_label.as_str().into(), "swap-sides", GradientEdit::Reverse)),
        "gradient-interpolation" => {
            let items: Vec<ToolSetItem> = g.interpolations.iter().map(|(space, text)| ToolSetItem {
                label: text.as_str().into(),
                icon: color_mix_icon(*space),
                action: g.destination.edit_action(GradientEdit::Interpolation { value: *space }, None),
                tap_action: None,
                selected: gradient.interpolation == *space,
                enabled,
                disabled_reason: None,
                tooltip: None,
                preview: None,
                changed: false,
            }).collect();
            let icon = Some(color_mix_icon(gradient.interpolation));
            let label: std::sync::Arc<str> = g.interpolation_label.as_str().into();
            let option = ToolOption::Choice {
                id: "gradient-interpolation",
                label: label.clone(),
                segmented: false,
                labeled: true,
                columns: None,
                beside: None,
                before: None,
                heading: None,
                items,
            };
            Some(
                CanvasBarItem { icon, ..CanvasBarItem::plain(option, label) }
                    .with_setting("gradient-interpolation", CanvasBarFace::ChoiceWord, CanvasBarRow::Bottom),
            )
        }
        "gradient-remove-stop" => GradientTrack::movable_stop(g.selected, gradient.stops.len()).then(|| {
            action_item("gradient-remove-stop", localizer.text(MessageId::NATIVE_COLOR_REMOVE_STOP), "minus", GradientEdit::remove_stop(g.selected))
        }),
        "gradient-reset" => Some(action_item("gradient-reset", localizer.text(MessageId::NATIVE_COLOR_RESET_GRADIENT), "reset", GradientEdit::Reset)),
        _ => None,
    }
}

fn bind_setting_item(options: &mut Vec<ToolOption>, id: &str, localizer: &Localizer) -> Option<CanvasBarItem> {
    if matches!(id, "gradient-reverse" | "gradient-interpolation" | "gradient-remove-stop" | "gradient-reset") {
        return gradient_sub_item(options, id, localizer);
    }
    let index = options.iter().position(|option| match option {
        ToolOption::Numeric(field) => field.id == id,
        ToolOption::Range { id: opt, .. } | ToolOption::Choice { id: opt, .. } | ToolOption::Checklist { id: opt, .. } => *opt == id,
        ToolOption::Gradient(_) => id == "gradient",
        ToolOption::Action { state, .. } => command_setting_id(state.id) == Some(id),
    })?;
    let mut option = if matches!(options[index], ToolOption::Gradient(_)) {
        options[index].clone()
    } else {
        options.swap_remove(index)
    };
    let face = setting_face(id, &option);
    let (icon, icon_only, label) = match &mut option {
        ToolOption::Action { state, .. } => {
            let label = if state.icon.is_some() { "".into() } else { short_label(state.id, localizer) };
            (state.icon, state.icon.is_some(), label)
        }
        ToolOption::Choice { label, segmented, items, .. } => {
            if id == "selection-source" {
                for choice in items.iter_mut() {
                    if matches!(choice.action, UiAction::Invoke { command: CommandId::SelectionVisible }) {
                        choice.icon = "layers";
                    }
                }
            }
            if matches!(face, CanvasBarFace::ChoiceIcon | CanvasBarFace::ChoiceWord | CanvasBarFace::Toggle) {
                *segmented = false;
            }
            let icon = if id == "close-gaps" {
                Some("close-gap")
            } else if id == "tonal-tones" {
                items
                    .iter()
                    .find(|c| c.selected && !c.icon.is_empty())
                    .map(|c| c.icon)
                    .or(Some("tonal-select"))
            } else {
                items
                    .iter()
                    .find(|c| c.selected && !c.icon.is_empty())
                    .or_else(|| items.iter().find(|c| !c.icon.is_empty()))
                    .map(|c| c.icon)
            };
            let icon_only = matches!(
                face,
                CanvasBarFace::ChoiceIcon | CanvasBarFace::ChoiceMode | CanvasBarFace::ToneStrip | CanvasBarFace::Toggle
            );
            (icon, icon_only, label.clone())
        }
        ToolOption::Numeric(field) => (Some(tool_setting_icon(field.id)), false, field.label.clone()),
        ToolOption::Range { label, bounds, .. } => (Some(tool_setting_icon(bounds[0].id)), false, label.clone()),
        ToolOption::Checklist { label, .. } => (Some("reference"), false, label.clone()),
        ToolOption::Gradient(control) => (Some("gradient"), false, control.label.as_str().into()),
    };
    Some(CanvasBarItem { icon, icon_only, ..CanvasBarItem::plain(option, label) }.with_setting(id, face, CanvasBarRow::Bottom))
}

impl UiState {
    pub fn settings_bar_key(&self) -> Option<&'static str> {
        Some(match self.layer_tools.tool {
            LayerCanvasTool::Region { fill: true, .. } => "fill",
            LayerCanvasTool::LassoFill => "lasso_fill",
            LayerCanvasTool::EncloseFill { .. } => "enclose_fill",
            LayerCanvasTool::PaintUnfilled { .. } => "paint_unfilled",
            LayerCanvasTool::Gradient { .. } => "gradient",
            LayerCanvasTool::Figure { shape: FigureShape::Line, .. } => "figure/line",
            LayerCanvasTool::Figure { shape: FigureShape::Rectangle, .. } => "figure/rectangle",
            LayerCanvasTool::Figure { shape: FigureShape::Ellipse, .. } => "figure/ellipse",
            LayerCanvasTool::Figure { shape: FigureShape::Path, .. } => "figure/path",
            LayerCanvasTool::Figure { shape: FigureShape::Polygon, .. } => "figure/polygon",
            LayerCanvasTool::Figure { shape: FigureShape::Star, .. } => "figure/star",
            LayerCanvasTool::Ruler { .. } => "ruler",
            LayerCanvasTool::Move => "move",
            LayerCanvasTool::Zoom => "zoom",
            tool if tool.selection_tool().is_some() => match tool.selection_tool().unwrap() {
                SelectionTool::Lasso => "select/lasso",
                SelectionTool::Rectangle => "select/rectangle",
                SelectionTool::Ellipse => "select/ellipse",
                SelectionTool::Polygon => "select/polygon",
                SelectionTool::Wand => "select/auto",
                SelectionTool::Color => "select/color",
                SelectionTool::Tonal => "select/tonal",
                SelectionTool::Brush => "select/brush",
            },
            LayerCanvasTool::Paint if self.tool_set.subtools.iter().any(|item| matches!(
                item.action,
                UiAction::Invoke {
                    command: CommandId::EraseTouchedPart | CommandId::EraseWholePaths | CommandId::EraseToIntersection
                }
            )) => "vector_eraser",
            _ => return None,
        })
    }

    pub(crate) fn settings_bar_title(&self, key: &str) -> String {
        if key == "vector_eraser" {
            return CommandId::Eraser.localized_label(&self.localization).to_string();
        }
        if key == "zoom" {
            return CommandId::Zoom.localized_label(&self.localization).to_string();
        }
        ToolVariant::active(self)
            .map(|variant| variant.label_in(self))
            .unwrap_or_else(|| self.localization.text(MessageId::WORKSPACE_PANEL_TOOL_SETTINGS).to_string())
    }

    pub fn settings_bar_items(&self) -> Option<(&'static str, Vec<SettingsBarEntry>)> {
        let key = self.settings_bar_key()?;
        let defaults = schema_defaults(key)?;
        let mut options = self.tool_setting_options();
        let saved = self.workspace.layout.bar_settings.get(key).map(Vec::as_slice);
        let entries = resolve_bar_entries(saved, defaults)
            .into_iter()
            .map(|entry| {
                let item = bind_setting_item(&mut options, &entry.id, &self.localization);
                SettingsBarEntry { id: entry.id, visible: entry.visible, item }
            })
            .collect();
        Some((key, entries))
    }
}

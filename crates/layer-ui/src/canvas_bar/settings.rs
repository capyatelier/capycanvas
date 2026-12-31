use super::*;
use super::super::text_shape::Shaping;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CanvasBarRow {
    Bottom,
    Upper,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorTrackKind {
    Hue,
    Saturation,
    Lightness,
    Temperature,
    Tint,
    CyanRed,
    MagentaGreen,
    YellowBlue,
    Cyan,
    Magenta,
    Yellow,
    Black,
    Red,
    Green,
    Blue,
    Constant,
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
    ColorTrack(ColorTrackKind),
    ColorDots,
    ColorSwatch,
    Caption,
    LevelsPlot,
    CurvePlot,
}

pub fn property_menu_id(layer: u64, key: &str) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in layer.to_le_bytes().into_iter().chain(key.bytes()) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorDotRole {
    Spectrum,
    Tone,
    Red,
    Yellow,
    Green,
    Cyan,
    Blue,
    Magenta,
    White,
    Neutral,
    Black,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LevelsMarkerRole {
    Black,
    Gamma,
    White,
}

impl LevelsMarkerRole {
    pub const ALL: [Self; 3] = [Self::Black, Self::Gamma, Self::White];

    pub fn index(self) -> usize {
        match self {
            Self::Black => 0,
            Self::Gamma => 1,
            Self::White => 2,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LevelsMarker {
    pub key: String,
    pub label: String,
    pub value: f32,
    pub min: f32,
    pub max: f32,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LevelsBarModel {
    pub layer: u64,
    pub epoch: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trial_serial: Option<u64>,
    pub black: LevelsMarker,
    pub gamma: LevelsMarker,
    pub white: LevelsMarker,
}

const LEVELS_ENDPOINT_GAP: f32 = 0.01;
const LEVELS_GAMMA_MIN: f32 = 0.1;
const LEVELS_GAMMA_MAX: f32 = 10.0;
const LEVELS_MIN_SPAN: f32 = 1e-4;

impl LevelsBarModel {
    pub fn marker(&self, role: LevelsMarkerRole) -> &LevelsMarker {
        match role {
            LevelsMarkerRole::Black => &self.black,
            LevelsMarkerRole::Gamma => &self.gamma,
            LevelsMarkerRole::White => &self.white,
        }
    }

    pub fn markers(&self) -> [&LevelsMarker; 3] {
        [&self.black, &self.gamma, &self.white]
    }

    pub fn markers_mut(&mut self) -> [&mut LevelsMarker; 3] {
        [&mut self.black, &mut self.gamma, &mut self.white]
    }

    pub fn enabled(&self) -> bool {
        self.black.enabled || self.gamma.enabled || self.white.enabled
    }

    pub fn summary(&self) -> String {
        format!("{:.2} · {:.2} · {:.2}", self.black.value, self.gamma.value, self.white.value)
    }

    pub fn marker_positions(&self) -> [f32; 3] {
        let b = self.black.value.clamp(0.0, 1.0);
        let wh = self.white.value.clamp(b, 1.0);
        let gamma_lo = self.gamma.min.max(LEVELS_GAMMA_MIN);
        let gamma_hi = self.gamma.max.max(gamma_lo);
        let gamma = self.gamma.value.clamp(gamma_lo, gamma_hi);
        let mid = (b + (wh - b) * 0.5_f32.powf(gamma)).clamp(b, wh);
        [b, mid, wh]
    }

    pub fn pick_marker(&self, t: f32) -> Option<LevelsMarkerRole> {
        let positions = self.marker_positions();
        LevelsMarkerRole::ALL
            .into_iter()
            .filter(|role| self.marker(*role).enabled)
            .min_by(|a, b| (t - positions[a.index()]).abs().total_cmp(&(t - positions[b.index()]).abs()))
    }

    pub fn value_for_position(&self, role: LevelsMarkerRole, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        let m = self.marker(role);
        match role {
            LevelsMarkerRole::Black => t.min(self.white.value - LEVELS_ENDPOINT_GAP).clamp(m.min.max(0.0), m.max.min(1.0)),
            LevelsMarkerRole::Gamma => {
                let lo = m.min.max(LEVELS_GAMMA_MIN);
                let hi = m.max.max(lo);
                let frac = ((t - self.black.value) / (self.white.value - self.black.value).max(LEVELS_MIN_SPAN))
                    .clamp(1e-6, 1.0 - 1e-6);
                (frac.ln() / 0.5_f32.ln()).clamp(lo, hi)
            }
            LevelsMarkerRole::White => t.max(self.black.value + LEVELS_ENDPOINT_GAP).clamp(m.min.max(0.0), m.max.min(1.0)),
        }
    }

    pub fn gesture_action(&self, role: LevelsMarkerRole, phase: ContactPhase, value: f32) -> UiAction {
        UiAction::Effect {
            action: EffectAction::Gesture {
                phase,
                action: Box::new(EffectAction::Set {
                    layer: self.layer,
                    key: self.marker(role).key.clone(),
                    value: layer_core::EffectValue::Number(value),
                }),
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CanvasBarSetting {
    pub id: String,
    pub face: CanvasBarFace,
    pub row: CanvasBarRow,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dot_roles: Vec<ColorDotRole>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SettingsBarEntry {
    pub id: String,
    pub visible: bool,
    pub item: Option<CanvasBarItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reset: Option<crate::ToolPanelReset>,
}

impl SettingsBarEntry {
    pub fn is_divider(&self) -> bool {
        is_bar_divider_id(&self.id)
    }

    pub fn in_list(&self) -> bool {
        self.item.is_some() || self.is_divider()
    }

    fn bound(entry: BarEntry, item: Option<CanvasBarItem>, state: &UiState) -> Self {
        let reset = item.as_ref().and_then(|item| state.option_reset(&item.option));
        Self { id: entry.id, visible: entry.visible, item, reset }
    }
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
}

pub const BRUSH_GUIDES_SETTING_ID: &str = "brush-guides";
pub const SELECTION_BAR_KEY: &str = "action/selection";

pub fn is_bar_divider_id(id: &str) -> bool {
    id.strip_prefix("divider/").is_some_and(|n| {
        !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) && (n.len() == 1 || !n.starts_with('0')) && n.parse::<u32>().is_ok()
    })
}
const DEFAULT_FILTER_SLIDERS: usize = 3;
pub(crate) const TWO_ROW_OUTER_PADDING: f32 = 4.;
pub(crate) const TWO_ROW_GAP: f32 = 2.;
const LEVELS_PLOT_HEIGHT: f32 = 76.;
const CURVE_PLOT_HEIGHT_DESKTOP: f32 = 132.;
const CURVE_PLOT_HEIGHT_PHONE: f32 = 96.;

pub(crate) const fn max_two_row_settings_bar_height(phone: bool) -> f32 {
    let upper = if phone { CURVE_PLOT_HEIGHT_PHONE } else { CURVE_PLOT_HEIGHT_DESKTOP };
    upper + TWO_ROW_GAP + TILE_SIZE + 2. * TWO_ROW_OUTER_PADDING
}

fn is_ordinary_slider(face: CanvasBarFace) -> bool {
    matches!(face, CanvasBarFace::ScalarGlyph | CanvasBarFace::ScalarName)
}

pub fn fit_settings_bar_in(
    bar: &CanvasBarView,
    measure: &CanvasBarMeasure,
    max_width: f32,
    phone: bool,
) -> SettingsBarFit {
    struct Slot<'a> { id: &'a str, face: CanvasBarFace, natural: f32, tight: f32, min: f32, compact_w: Option<f32>, width: f32, compact: bool }
    struct UpperSlot<'a> { id: &'a str, face: CanvasBarFace, natural: f32 }
    let gap = measure.gap.max(0.);
    let bottom_height = measure.height.max(0.);
    let more_width = measure.more.max(0.);
    let (mut scope_natural, mut slots, mut upper_slots) = (None, Vec::new(), Vec::new());
    for (index, item) in bar.items.iter().enumerate() {
        let Some(setting) = item.setting.as_ref() else { continue };
        let natural = measure.items.get(index).copied().unwrap_or(0.);
        if setting.id == "filter-scope" {
            scope_natural = Some(natural);
        } else if setting.row == CanvasBarRow::Upper {
            upper_slots.push(UpperSlot { id: setting.id.as_str(), face: setting.face, natural });
        } else {
            let (min, compact_w) = match setting.face {
                CanvasBarFace::ScalarGlyph => ((natural * 0.65).clamp(68., 120.).min(natural), None),
                CanvasBarFace::ScalarName => ((natural * 0.62).clamp(84., 120.).min(natural), None),
                CanvasBarFace::ColorTrack(_) => ((natural * 0.65).clamp(72., 120.).min(natural), None),
                CanvasBarFace::GradientStrip => (76.0_f32.min(natural), None),
                CanvasBarFace::ChoiceWord | CanvasBarFace::Checklist => ((natural * 0.72).max(56.).min(natural), None),
                CanvasBarFace::Caption if slots.is_empty() => (56.0_f32.min(natural), None),
                CanvasBarFace::Count => ((bottom_height * 2. + 2. * gap + 32.).min(natural), None),
                CanvasBarFace::ChoiceMode | CanvasBarFace::ColorDots => (natural, Some(bottom_height)),
                CanvasBarFace::ToneStrip => ((natural * 0.72).max(112.).min(natural), Some(bottom_height)),
                CanvasBarFace::Caption | CanvasBarFace::Action | CanvasBarFace::Toggle | CanvasBarFace::ChoiceIcon | CanvasBarFace::ColorSwatch => (natural, None),
                CanvasBarFace::LevelsPlot | CanvasBarFace::CurvePlot => (140.0_f32.min(natural), None),
            };
            let tight = if is_ordinary_slider(setting.face) {
                (natural - PANEL_CONTROL_METRICS.field_padding).max(min)
            } else {
                natural
            };
            slots.push(Slot { id: setting.id.as_str(), face: setting.face, natural, tight, min, compact_w, width: natural, compact: false });
        }
    }

    let has_upper = !upper_slots.is_empty();
    let (outer_padding, row_gap) = if has_upper { (TWO_ROW_OUTER_PADDING, TWO_ROW_GAP) } else { (0., 0.) };
    let inner_limit = (max_width - 2. * outer_padding).max(0.);
    let mut scope_compact = false;
    let completion_gap = |item: &CanvasBarItem| {
        gap + if item.separated { TOOLBAR_DIVIDER_SIZE + gap } else { 0. }
    };
    let mut completion_w = 0.0_f32;
    for (index, item) in bar.completion.iter().enumerate() {
        completion_w += completion_gap(item) + measure.completion.get(index).copied().unwrap_or(0.);
    }
    let scope_w_for = |compact: bool| scope_natural.map(|w| if compact { bottom_height.min(w) } else { w });
    let reserved_for = |compact: bool| more_width + completion_w + scope_w_for(compact).map_or(0., |w| w + gap);
    let total_w_for = |slots: &[Slot<'_>], compact: bool| {
        let reserved = reserved_for(compact);
        if slots.is_empty() { reserved } else {
            slots.iter().map(|s| s.width).sum::<f32>() + gap * (slots.len() - 1) as f32 + if reserved > 0. { gap + reserved } else { 0. }
        }
    };
    if !bar.has_drawer() && total_w_for(&slots, false) > inner_limit {
        slots.retain(|s| s.id != "text-bend-reset");
    }
    let shed = |slots: &mut [Slot<'_>], excess: f32, floor_of: &dyn Fn(&Slot<'_>) -> f32| {
        let slack: f32 = slots.iter().map(|s| (s.width - floor_of(s)).max(0.)).sum();
        if slack > 0. {
            let ratio = (excess / slack).min(1.);
            for s in slots.iter_mut() {
                let fl = floor_of(s);
                s.width = (s.width - (s.width - fl).max(0.) * ratio).floor().max(fl);
            }
        }
    };
    let shrink = |slots: &mut [Slot<'_>], compact: bool| {
        for s in slots.iter_mut() { s.width = if s.compact { s.compact_w.unwrap_or(s.natural) } else { s.natural }; }
        let excess = total_w_for(slots, compact) - inner_limit;
        if excess <= 0. { return true; }
        shed(slots, excess, &|s| if s.compact { s.width } else { s.tight });
        let remaining = total_w_for(slots, compact) - inner_limit;
        if remaining <= 0.5 { return true; }
        shed(slots, remaining, &|s| if s.compact { 56.0_f32.min(s.width) } else { s.min });
        total_w_for(slots, compact) <= inner_limit + 0.5
    };
    let fit_now = |slots: &mut [Slot<'_>], scope_compact: &mut bool| {
        for s in slots.iter_mut() { s.compact = false; }
        *scope_compact = false;
        if shrink(slots, *scope_compact) { return true; }
        let collapsed = slots.iter_mut().fold(false, |any, s| if s.compact_w.is_some() && !s.compact { s.compact = true; true } else { any });
        if collapsed && shrink(slots, *scope_compact) { return true; }
        if scope_natural.is_some_and(|w| w > bottom_height) {
            *scope_compact = true;
            if shrink(slots, *scope_compact) { return true; }
        }
        false
    };
    while !slots.is_empty() && !fit_now(&mut slots, &mut scope_compact) {
        let reserved = reserved_for(scope_compact);
        if slots.len() == 1
            && (slots[0].compact
                || !matches!(
                    slots[0].face,
                    CanvasBarFace::Action
                        | CanvasBarFace::Toggle
                        | CanvasBarFace::ChoiceIcon
                        | CanvasBarFace::ColorSwatch
                        | CanvasBarFace::Count
                        | CanvasBarFace::ChoiceMode
                        | CanvasBarFace::ColorDots
                ))
        {
            let room = (inner_limit - if reserved > 0. { reserved + gap } else { 0. }).floor();
            if room >= 48. {
                slots[0].width = room;
                break;
            }
        }
        let drop_idx = slots
            .iter()
            .rposition(|s| s.id != BRUSH_GUIDES_SETTING_ID)
            .unwrap_or(slots.len() - 1);
        slots.remove(drop_idx);
    }

    let bottom_w = total_w_for(&slots, scope_compact);
    let mut items = Vec::with_capacity(upper_slots.len() + slots.len() + usize::from(scope_natural.is_some()));
    let (upper_w, upper_height) = if !has_upper {
        (0.0_f32, 0.0_f32)
    } else if upper_slots.len() == 1 && matches!(upper_slots[0].face, CanvasBarFace::LevelsPlot | CanvasBarFace::CurvePlot) {
        let u = &upper_slots[0];
        let h = if u.face == CanvasBarFace::LevelsPlot {
            LEVELS_PLOT_HEIGHT
        } else if phone {
            CURVE_PLOT_HEIGHT_PHONE
        } else {
            CURVE_PLOT_HEIGHT_DESKTOP
        };
        let w = bottom_w.max(u.natural).min(inner_limit).max(0.);
        items.push(FittedBarRect { id: u.id.into(), bounds: Bounds { x: outer_padding, y: outer_padding, width: w, height: h }, compact: false });
        (w, h)
    } else if !phone
        && upper_slots.len() == 4
        && upper_slots.iter().all(|u| matches!(u.face, CanvasBarFace::ColorTrack(_)))
        && 2.0 * 136.0 + 12.0 <= inner_limit
    {
        let (pair_hgap, sub_h, pair_vgap) = (12.0_f32, 26.0_f32, 4.0_f32);
        let nat_pair = upper_slots.chunks(2).map(|c| c[0].natural + c[1].natural + pair_hgap).fold(0.0_f32, f32::max);
        let w = bottom_w.max(nat_pair).min(inner_limit).max(0.);
        let col_w = ((w - pair_hgap) * 0.5).max(0.).floor();
        for (i, u) in upper_slots.iter().enumerate() {
            let x = outer_padding + if i % 2 == 0 { 0. } else { w - col_w };
            let y = outer_padding + (i / 2) as f32 * (sub_h + pair_vgap);
            items.push(FittedBarRect { id: u.id.into(), bounds: Bounds { x, y, width: col_w, height: sub_h }, compact: false });
        }
        (w, sub_h * 2.0 + pair_vgap)
    } else {
        let all_tracks = upper_slots.iter().all(|u| matches!(u.face, CanvasBarFace::ColorTrack(_)));
        let mut n = upper_slots.len();
        if all_tracks {
            while n > 1 && n as f32 * 108.0 + (n - 1) as f32 * gap > inner_limit {
                n -= 1;
            }
        }
        let shown = &upper_slots[..n];
        let nat_sum = shown.iter().map(|u| u.natural).sum::<f32>() + gap * (n.saturating_sub(1) as f32);
        let w = bottom_w.max(nat_sum).min(inner_limit).max(0.);
        let cell_w = ((w - gap * (n.saturating_sub(1) as f32)) / n as f32).max(0.).floor();
        for (i, u) in shown.iter().enumerate() {
            let x = outer_padding + i as f32 * (cell_w + gap);
            let width = if i + 1 == n { (outer_padding + w - x).max(0.) } else { cell_w };
            items.push(FittedBarRect { id: u.id.into(), bounds: Bounds { x, y: outer_padding, width, height: bottom_height }, compact: false });
        }
        (w, bottom_height)
    };

    let bottom_y = outer_padding + if has_upper { upper_height + row_gap } else { 0. };
    let inner_w = bottom_w.max(upper_w);
    let mut cursor = outer_padding;
    for slot in slots {
        if cursor > outer_padding { cursor += gap; }
        items.push(FittedBarRect { id: slot.id.into(), bounds: Bounds { x: cursor, y: bottom_y, width: slot.width, height: bottom_height }, compact: slot.compact });
        cursor += slot.width;
    }
    let reserved = reserved_for(scope_compact);
    let right_start = if has_upper && inner_w > bottom_w {
        (outer_padding + inner_w - reserved).max(if cursor > outer_padding { cursor + gap } else { outer_padding })
    } else if cursor > outer_padding {
        cursor + gap
    } else {
        outer_padding
    };
    let mut right_cursor = right_start;
    if let Some(width) = scope_w_for(scope_compact) {
        items.push(FittedBarRect { id: "filter-scope".into(), bounds: Bounds { x: right_cursor, y: bottom_y, width, height: bottom_height }, compact: scope_compact });
        right_cursor += width + gap;
    }
    let more = Bounds { x: right_cursor, y: bottom_y, width: more_width, height: bottom_height };
    right_cursor += more.width;
    let completion = bar.completion.iter().enumerate().filter_map(|(index, item)| {
        let id = item.setting_id()?;
        let width = measure.completion.get(index).copied().unwrap_or(0.);
        right_cursor += completion_gap(item);
        let rect = FittedBarRect { id: id.into(), bounds: Bounds { x: right_cursor, y: bottom_y, width, height: bottom_height }, compact: false };
        right_cursor += width;
        Some(rect)
    }).collect();

    SettingsBarFit {
        size: [((right_cursor - outer_padding).max(inner_w) + 2. * outer_padding).ceil(), (bottom_y + bottom_height + outer_padding).ceil()],
        items, more, completion,
    }
}

pub fn settings_bar_area(resolved: &ResolvedLayout) -> Bounds {
    if let Some(phone) = &resolved.phone {
        return phone.bar_area();
    }
    let mut area = resolved.work_area;
    if resolved.status.height > 0. && resolved.status.y < area.y + area.height {
        area.height = (resolved.status.y - area.y).max(0.);
    }
    above_keyboard(resolved, area)
}

fn above_keyboard(resolved: &ResolvedLayout, area: Bounds) -> Bounds {
    let floor = resolved.viewport[1] - resolved.keyboard;
    if resolved.keyboard <= 0. || area.y + area.height <= floor { return area; }
    Bounds { height: (floor - area.y).max(TILE_SIZE), ..area }
}

fn canvas_info_pill_trailing_status_obstacle(resolved: &ResolvedLayout, position: SettingsBarPosition) -> Option<Bounds> {
    (resolved.status.height > 0. && position == SettingsBarPosition::BottomRight).then_some(resolved.status)
}

fn place_settings_bar_rect(area: Bounds, obstacles: &[Bounds], size: [f32; 2], two_row: bool, position: SettingsBarPosition) -> Bounds {
    let margin = CANVAS_BAR_MARGIN;
    let [width, height] = [size[0].min(area.width - 2. * margin).max(0.), size[1]];
    let (min_x, max_x) = (area.x + margin, (area.x + area.width - margin - width).max(area.x + margin));
    let limit = area.x + area.width - margin;
    let ideal_x = match position.horizontal() {
        0 => min_x,
        1 => (area.x + (area.width - width) * 0.5).clamp(min_x, max_x),
        _ => max_x,
    };
    let (min_y, max_y) = (area.y + margin, (area.y + area.height - margin - height).max(area.y + margin));
    let base_y = if position.is_top() {
        min_y
    } else if two_row {
        (max_y + TWO_ROW_OUTER_PADDING).min(area.y + area.height - height).max(min_y)
    } else {
        max_y
    };
    let best_x = |y: f32, pad: f32| -> Option<f32> {
        crate::layout::uncovered_spans(min_x, limit, y, y + height, pad, obstacles)
            .into_iter()
            .filter(|(s, e)| e - s + 0.01 >= width)
            .map(|(s, e)| {
                let left_pad = if pad == 0. && s > min_x { margin } else { 0. };
                let right_pad = if pad == 0. && e < limit { margin } else { 0. };
                let scale = if left_pad + right_pad > 0. { ((e - s - width).max(0.) / (left_pad + right_pad)).min(1.) } else { 0. };
                let lo = s + left_pad * scale;
                ideal_x.clamp(lo, (e - width - right_pad * scale).max(lo))
            })
            .min_by(|a, b| (a - ideal_x).abs().total_cmp(&(b - ideal_x).abs()))
    };
    let mut ys = vec![base_y];
    ys.extend(obstacles.iter()
        .flat_map(|o| [o.y + o.height + margin, o.y - margin - height])
        .filter(|&cy| cy >= min_y && cy <= max_y));
    ys[1..].sort_by(|a, b| (a - base_y).abs().total_cmp(&(b - base_y).abs()));
    for &y in &ys {
        if let Some(x) = best_x(y, margin) {
            return Bounds { x, y, width, height };
        }
    }
    ys.extend([min_y, max_y]);
    ys.extend(obstacles.iter()
        .flat_map(|o| [o.y + o.height, o.y - height])
        .filter(|&cy| cy >= min_y && cy <= max_y));
    ys[1..].sort_by(|a, b| (a - base_y).abs().total_cmp(&(b - base_y).abs()));
    for &y in &ys {
        if let Some(x) = best_x(y, 0.) {
            return Bounds { x, y, width, height };
        }
    }
    let mut xs = vec![ideal_x, min_x, max_x];
    for o in obstacles {
        xs.extend([(o.x - width).clamp(min_x, max_x), (o.x + o.width).clamp(min_x, max_x)]);
    }
    let score = |b: Bounds| {
        let overlap: f32 = obstacles.iter().filter_map(|o| b.intersection(*o)).map(|i| i.width * i.height).sum();
        (overlap, (b.x - ideal_x).powi(2) + (b.y - base_y).powi(2))
    };
    xs.into_iter().flat_map(|x| ys.iter().map(move |&y| Bounds { x, y, width, height }))
        .min_by(|a, b| { let (oa, da) = score(*a); let (ob, db) = score(*b); oa.total_cmp(&ob).then_with(|| da.total_cmp(&db)) })
        .unwrap_or(Bounds { x: ideal_x, y: base_y, width, height })
}

fn bar_has_upper_row(bar: &CanvasBarView) -> bool {
    bar.items.iter().any(|item| item.setting.as_ref().is_some_and(|s| s.row == CanvasBarRow::Upper))
}

fn place_settings_bar_slot<'a>(
    area: Bounds, obstacles: impl IntoIterator<Item = &'a Bounds>, size: [f32; 2], two_row: bool, position: SettingsBarPosition,
) -> Option<Bounds> {
    let m = CANVAS_BAR_MARGIN;
    let [width, height] = [size[0].min(area.width - 2. * m).max(0.), size[1]];
    let (min_x, max_x) = (area.x + m, (area.x + area.width - m - width).max(area.x + m));
    let (min_y, max_y) = (area.y + m, (area.y + area.height - m - height).max(area.y + m));
    let x = match position.horizontal() {
        0 => min_x,
        1 => (area.x + (area.width - width) * 0.5).clamp(min_x, max_x),
        _ => max_x,
    };
    let y = if position.is_top() { min_y } else if two_row { (max_y + TWO_ROW_OUTER_PADDING).min(area.y + area.height - height).max(min_y) } else { max_y };
    let candidate = Bounds { x, y, width, height };
    let pad = (m - 0.01).max(0.);
    obstacles.into_iter().all(|o| {
        candidate.intersection(Bounds { x: o.x - pad, y: o.y - pad, width: o.width + 2. * pad, height: o.height + 2. * pad }).is_none()
    }).then_some(candidate)
}

fn place_settings_bar_in(resolved: &ResolvedLayout, obstacles: &[Bounds], size: [f32; 2], two_row: bool, position: SettingsBarPosition) -> Bounds {
    let area = if position.is_top() { resolved.work_area } else { settings_bar_area(resolved) };
    place_settings_bar_within(area, resolved, obstacles, size, two_row, position)
}

fn place_settings_bar_within(
    area: Bounds, resolved: &ResolvedLayout, obstacles: &[Bounds], size: [f32; 2], two_row: bool, position: SettingsBarPosition,
) -> Bounds {
    let toolbars = resolved.compact_edges.iter().flat_map(|strip| &strip.toolbars);
    let status = canvas_info_pill_trailing_status_obstacle(resolved, position);
    let mut slot = settings_bar_slot_area(resolved);
    if position.horizontal() == 1 {
        (slot.y, slot.height) = (area.y, area.height);
    }
    if resolved.phone.is_none()
        && let Some(bounds) = place_settings_bar_slot(slot, obstacles.iter().chain(toolbars).chain(&status), size, two_row, position)
    {
        return bounds;
    }
    place_settings_bar_rect(area, obstacles, size, two_row, position)
}

pub fn settings_bar_slot_area(resolved: &ResolvedLayout) -> Bounds {
    let mut area = settings_bar_area(resolved);
    let (work, status) = (resolved.work_area, resolved.status);
    let floor = (work.y + work.height).max(status.y + status.height);
    let meets = |a: f32, b: f32| (a - b).abs() <= 0.5;
    for crate::CompactEdgeStrip { edge, band, .. } in &resolved.compact_edges {
        match edge {
            crate::Edge::Left if meets(band.x + band.width, area.x) => (area.x, area.width) = (band.x, area.x + area.width - band.x),
            crate::Edge::Right if meets(band.x, area.x + area.width) => area.width = band.x + band.width - area.x,
            crate::Edge::Top if meets(band.y + band.height, area.y) => (area.y, area.height) = (band.y, area.y + area.height - band.y),
            crate::Edge::Bottom if meets(band.y, floor) => area.height = band.y + band.height - area.y,
            _ => {}
        }
    }
    above_keyboard(resolved, area)
}

pub fn place_settings_bar_box(size: [f32; 2], resolved: &ResolvedLayout) -> Bounds {
    let position = if resolved.phone.is_some() { SettingsBarPosition::BottomCenter } else { resolved.settings_bar_position };
    let obstacles = super::floating_obstacles(resolved);
    place_settings_bar_in(resolved, &obstacles, size, false, position)
}

pub(super) fn place_edge_bar(area: Bounds, widened: bool, settings: Option<Bounds>, size: [f32; 2], resolved: &ResolvedLayout) -> Bounds {
    let obstacles = super::floating_obstacles(resolved);
    let place = |area| if widened {
        place_settings_bar_rect(area, &[], size, false, SettingsBarPosition::BottomCenter)
    } else {
        place_settings_bar_within(area, resolved, &obstacles, size, false, SettingsBarPosition::BottomCenter)
    };
    let bounds = place(area);
    match settings {
        Some(settings) if bounds.intersection(settings).is_some() => place(Bounds { height: settings.y - area.y, ..area }),
        _ => bounds,
    }
}

pub fn place_settings_bar_at(bar: &CanvasBarView, measure: &CanvasBarMeasure, resolved: &ResolvedLayout, position: SettingsBarPosition) -> (CanvasBarLayout, SettingsBarFit) {
    let position = if resolved.phone.is_some() { SettingsBarPosition::BottomCenter } else { position };
    let fit = fit_settings_bar_in(bar, measure, resolved.work_area.width - 2. * CANVAS_BAR_MARGIN, resolved.phone.is_some());
    let obstacles = super::floating_obstacles(resolved);
    let bounds = place_settings_bar_in(resolved, &obstacles, fit.size, bar_has_upper_row(bar), position);
    (CanvasBarLayout { bounds, items: fit.items.len(), side: CanvasBarSide::BottomEdge, add_divider_before: None }, fit)
}

pub fn place_settings_bar(bar: &CanvasBarView, measure: &CanvasBarMeasure, resolved: &ResolvedLayout) -> (CanvasBarLayout, SettingsBarFit) {
    place_settings_bar_at(bar, measure, resolved, resolved.settings_bar_position)
}

pub fn nearest_settings_bar_position(bar: &CanvasBarView, measure: &CanvasBarMeasure, resolved: &ResolvedLayout, center: [f32; 2]) -> (SettingsBarPosition, Bounds) {
    let fit = fit_settings_bar_in(bar, measure, resolved.work_area.width - 2. * CANVAS_BAR_MARGIN, resolved.phone.is_some());
    let obstacles = super::floating_obstacles(resolved);
    let two_row = bar_has_upper_row(bar);
    SettingsBarPosition::ALL.into_iter().map(|pos| {
        let b = place_settings_bar_in(resolved, &obstacles, fit.size, two_row, pos);
        ((pos, b), (b.x + b.width * 0.5 - center[0]).hypot(b.y + b.height * 0.5 - center[1]))
    }).min_by(|a, b| a.1.total_cmp(&b.1))
        .map_or_else(|| (SettingsBarPosition::BottomCenter, place_settings_bar_in(resolved, &obstacles, fit.size, two_row, SettingsBarPosition::BottomCenter)), |(slot, _)| slot)
}

impl CanvasBarItem {
    pub fn setting_id(&self) -> Option<&str> {
        self.setting.as_ref().map(|s| s.id.as_str())
    }
}

struct TextBarRow {
    id: &'static str,
    aliases: &'static [&'static str],
    icon: &'static str,
    default_visible: bool,
}

const fn text_row(id: &'static str, icon: &'static str) -> TextBarRow {
    TextBarRow { id, aliases: &[], icon, default_visible: false }
}

const TEXT_BAR_ROWS: &[TextBarRow] = &[
    TextBarRow { id: "text-font", aliases: &["text_font"], icon: "text", default_visible: true },
    TextBarRow { id: "size", aliases: &["text_size"], icon: "size", default_visible: true },
    TextBarRow { id: "text-style", aliases: &["text_bold", "text_italic"], icon: "text-bold", default_visible: true },
    TextBarRow { id: "text-align", aliases: &["text_align"], icon: "text-start", default_visible: true },
    TextBarRow { id: "text-flow", aliases: &["text_flow"], icon: "text-horizontal", default_visible: false },
    text_row("text_color", "text-color"),
    text_row("text_tracking", "text-tracking"),
    text_row("text_leading_auto", "text-leading-auto"),
    text_row("text_leading", "text-leading"),
    text_row("text_outline", "text-outline"),
    text_row("text_outline_width", "edge-width"),
    text_row("text_outline_color", "color-circle"),
    text_row("text_outline_corners", "corner-points"),
    text_row("text_outline_miter_limit", "angle"),
    text_row("text_pair_kerning", "text-kerning"),
    text_row("text_baseline", "text-baseline"),
    text_row("text_scale_x", "text-scale-x"),
    text_row("text_scale_y", "text-scale-y"),
    text_row("text_case", "text-case"),
    text_row("text_position", "text-position"),
    text_row("text_underline", "text-underline"),
    text_row("text_strike", "text-strike"),
    text_row("text_letter_offset_x", "position-x"),
    text_row("text_letter_offset_y", "position-y"),
    text_row("text_letter_scale_x", "stretch"),
    text_row("text_letter_scale_y", "scale"),
    text_row("text_letter_rotation", "rotate-right"),
    text_row("text_letter_send_back", "send-to-back"),
    text_row("text_letter_bring_forward", "bring-to-front"),
    text_row("text_letter_reset", "reset"),
    text_row("text_last_line", "text-last-line"),
    text_row("text_first_indent", "text-first-indent"),
    text_row("text_start_indent", "text-start-indent"),
    text_row("text_end_indent", "text-end-indent"),
    text_row("text_space_before", "text-space-before"),
    text_row("text_space_after", "text-space-after"),
    text_row("text_line_breaks", "text-line-breaks"),
    text_row("text_direction", "text-direction"),
    text_row("text_upright_digits", "text-upright-digits"),
    text_row("text_hanging_stops", "text-hanging-stops"),
    text_row("text_punctuation_width", "text-punctuation-width"),
    text_row("text_gap_beside_latin", "space-across"),
    text_row("text_box_width", "width"),
    text_row("text_box_sizing", "text-to-box"),
    text_row("text_box_height", "height"),
    text_row("text_box_align", "align-middle"),
    text_row("text_language", "text-language"),
    text_row("text_emphasis_dots", "text-emphasis-dots"),
    text_row("text_reading", "text-reading"),
    text_row("text_reading_side", "swap-sides"),
    text_row("text_reading_size", "text-reading-size"),
    text_row("balloon_margin_mode", "swap-orientation"),
    text_row("balloon_margin_all", "selection-border"),
    text_row("balloon_margin_top", "align-top"),
    text_row("balloon_margin_right", "align-right"),
    text_row("balloon_margin_bottom", "align-bottom"),
    text_row("balloon_margin_left", "align-left"),
    text_row("balloon_size", "fit"),
    text_row("balloon_lines", "spread"),
    text_row("balloon_words", "align-center"),
    text_row("balloon_flow_distance", "flow"),
    text_row("balloon_clear_flow", "clear"),
    text_row("balloon_body_shape", "balloon"),
    text_row("balloon_corner_radius", "balloon-rounded"),
    text_row("balloon_pattern_count", "balloon-cloud"),
    text_row("balloon_pattern_depth", "balloon-wavy"),
    text_row("balloon_tail_kind", "balloon-burst"),
];

const TEXT_BAR_DEFAULTS: [(&str, bool); TEXT_BAR_ROWS.len()] = {
    let mut out = [("", false); TEXT_BAR_ROWS.len()];
    let mut i = 0;
    while i < TEXT_BAR_ROWS.len() {
        out[i] = (TEXT_BAR_ROWS[i].id, TEXT_BAR_ROWS[i].default_visible);
        i += 1;
    }
    out
};

fn text_bar_row(key: &str) -> Option<&'static TextBarRow> {
    TEXT_BAR_ROWS.iter().find(|row| row.id == key || row.aliases.contains(&key))
}

#[cfg(test)]
pub(crate) fn text_property_bar_id(key: &str) -> &str {
    text_bar_row(key).map_or(key, |row| row.id)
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
    ("text", &TEXT_BAR_DEFAULTS),
    ("balloon", &[("balloon-shape", true), ("balloon_margin", true), ("size", true), ("balloon-outline", true)]),
    ("figure/line", &[("size", true), ("opacity", true)]),
    ("figure/rectangle", &[
        ("figure-mode", true), ("figure_square", true), ("perspective-face", true),
        ("size", true), ("figure_corner_radius", true), ("opacity", false),
    ]),
    ("figure/ellipse", &[
        ("figure-mode", true), ("figure_square", true), ("perspective-face", true),
        ("size", true), ("opacity", false),
    ]),
    ("figure/path", &[("figure-mode", true), ("size", true), ("opacity", false)]),
    ("figure/polygon", &[
        ("figure-mode", true), ("figure_square", true), ("perspective-face", true),
        ("size", true), ("figure_corners", true), ("opacity", false),
    ]),
    ("figure/star", &[
        ("figure-mode", true), ("figure_square", true), ("perspective-face", true),
        ("size", true), ("figure_points", true), ("figure_inner_radius", false), ("opacity", false),
    ]),
    ("ruler", &[("snap_rulers", true), ("straight-parallel", true), ("ellipse-circle", true), ("ellipse-rings", true), ("ruler-guide", true), ("show_rulers", true), ("delete_ruler", true),
        ("perspective-face", false),
        ("symmetry-mode", false), ("ruler_sections", false), ("perspective-directions", false), ("perspective-edge-sets", false),
        ("perspective-grid", false), ("ruler_grid_size", false), ("perspective-grid-snap", false), ("perspective-grid-square", false),
        ("ruler_angle", false), ("ruler_lens", false), ("ruler_turn", false), ("ruler_bend", false),
        ("ruler-layer", false), ("pause_ruler", false), ("center_ruler", false), ("new_symmetry_ruler", false), ("new_perspective_ruler", false),
        ("guide-color", false), ("guide_opacity", false), ("guide_thickness", false), ("guide_lines", false),
    ]),
    ("move", &[("move_leave_copy", true), ("transform_snapping", true), ("object_all_layers", true)]),
    ("correct_line", &[("correct-mode", true), ("size", true)]),
    ("zoom", &[("zoom-click", true), ("zoom-drag", true), ("center_zoom_clicks", false)]),
    ("vector_eraser", &[("vector-eraser-mode", true)]),
    ("select/lasso", &[
        ("selection-mode", true),
        ("selection_snap", true),
        ("selection_snap_distance", false),
        ("selection-source", false),
        ("reference-layers", false),
        ("selection_feather", false),
        ("selection_antialias", false),
    ]),
    ("select/rectangle", &[
        ("selection-mode", true),
        ("perspective-face", true),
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
        ("perspective-face", true),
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
        ("selection_snap", true),
        ("selection_snap_distance", false),
        ("selection-source", false),
        ("reference-layers", false),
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
        ("selection_snap", true),
        ("selection-source", false),
        ("selection_brush_hardness", true),
        ("selection_brush_opacity", false),
        ("selection_brush_pressure", false),
        ("reference-layers", false),
    ]),
];

pub(crate) fn brush_bar_key_id(key: &str) -> Option<u32> {
    let raw = key.strip_prefix("brush/")?;
    let id = raw.parse::<u32>().ok()?;
    (raw == id.to_string() && crate::tools::is_valid_brush_id(id)).then_some(id)
}

#[derive(Clone, Copy)]
pub(super) enum SelectionRowKind {
    Command { command: CommandId, label: Option<MessageId>, icon: Option<&'static str> },
    Menu(CanvasBarMenu),
    Mask { hide: bool },
    Divider,
}

pub(super) struct SelectionRowSpec {
    pub(super) id: &'static str,
    pub(super) default_visible: bool,
    pub(super) kind: SelectionRowKind,
}

const fn sel_cmd(id: &'static str, default_visible: bool, command: CommandId, label: Option<MessageId>, icon: Option<&'static str>) -> SelectionRowSpec {
    SelectionRowSpec { id, default_visible, kind: SelectionRowKind::Command { command, label, icon } }
}

const fn sel_menu(id: &'static str, default_visible: bool, menu: CanvasBarMenu) -> SelectionRowSpec {
    SelectionRowSpec { id, default_visible, kind: SelectionRowKind::Menu(menu) }
}

pub(super) const SELECTION_BAR_SPECS: &[SelectionRowSpec] = &[
    sel_cmd("transform", true, CommandId::ScaleRotate, None, None),
    sel_menu("copy", true, CanvasBarMenu::Copy),
    sel_cmd("refine_edge", true, CommandId::RefineEdge, None, None),
    sel_cmd("fill", true, CommandId::FillSelection, Some(MessageId::RESOURCES_SELECTION_MENU_FILL), None),
    sel_cmd("clear", true, CommandId::ClearSelected, Some(MessageId::RESOURCES_SELECTION_MENU_CLEAR), None),
    sel_menu("filter", true, CanvasBarMenu::Adjust),
    sel_menu("mask", true, CanvasBarMenu::Mask),
    SelectionRowSpec { id: "divider/0", default_visible: true, kind: SelectionRowKind::Divider },
    sel_cmd("invert", true, CommandId::InvertSelection, Some(MessageId::RESOURCES_SELECTION_MENU_INVERT), None),
    sel_menu("refine", true, CanvasBarMenu::Refine),
    sel_cmd("clear_outside", false, CommandId::ClearOutside, None, None),
    sel_cmd("crop", false, CommandId::CropCanvasToSelection, None, None),
    sel_cmd("grow", false, CommandId::GrowSelection, Some(MessageId::TOOLBAR_GROW), None),
    sel_cmd("shrink", false, CommandId::ShrinkSelection, Some(MessageId::TOOLBAR_SHRINK), None),
    sel_cmd("feather", false, CommandId::FeatherSelection, Some(MessageId::TOOLBAR_FEATHER), None),
    sel_cmd("border", false, CommandId::BorderSelection, Some(MessageId::TOOLBAR_BORDER), None),
    sel_cmd("smooth", false, CommandId::SmoothSelection, Some(MessageId::TOOLBAR_SMOOTH), None),
    sel_cmd("transform_outline", false, CommandId::TransformSelectionOutline, Some(MessageId::TOOLBAR_TRANSFORM_OUTLINE), None),
    sel_cmd("copy_to_layer", false, CommandId::CopySelectionToLayer, None, None),
    sel_cmd("cut_to_layer", false, CommandId::CutSelectionToLayer, None, None),
    sel_cmd("copy_pixels", false, CommandId::Copy, None, None),
    sel_cmd("copy_merged", false, CommandId::CopyMerged, None, None),
    sel_cmd("cut", false, CommandId::Cut, None, None),
    SelectionRowSpec { id: "mask_reveal", default_visible: false, kind: SelectionRowKind::Mask { hide: false } },
    SelectionRowSpec { id: "mask_hide", default_visible: false, kind: SelectionRowKind::Mask { hide: true } },
    sel_cmd("quick_mask", false, CommandId::QuickMask, None, Some("selection-brush")),
    sel_cmd("save_selection_layer", false, CommandId::SaveSelectionLayer, None, None),
    sel_cmd("select_all", false, CommandId::SelectAll, None, None),
    sel_cmd("new_selection_layer", false, CommandId::NewSelectionLayer, None, None),
    sel_menu("from_layer_opacity", false, CanvasBarMenu::FromLayerOpacity),
    sel_menu("from_layer_mask", false, CanvasBarMenu::FromLayerMask),
    sel_menu("load_selection", false, CanvasBarMenu::LoadSelection),
    sel_menu("replace_selection_layer", false, CanvasBarMenu::ReplaceSelectionLayer),
    sel_cmd("selection_outline", false, CommandId::SelectionOutline, Some(MessageId::TOOLBAR_SELECTION_OUTLINE), None),
];

pub(crate) fn resolve_selection_bar_entries(saved: Option<&[BarEntry]>) -> Vec<BarEntry> {
    let saved = saved.filter(|entries| {
        entries.iter().any(|entry| {
            SELECTION_BAR_SPECS
                .iter()
                .any(|row| !matches!(row.kind, SelectionRowKind::Divider) && row.id == entry.id)
        })
    });
    let mut defaults: Vec<(&str, bool)> = SELECTION_BAR_SPECS
        .iter()
        .filter(|row| saved.is_none() || !matches!(row.kind, SelectionRowKind::Divider))
        .map(|row| (row.id, if saved.is_none() { row.default_visible } else { false }))
        .collect();
    if let Some(saved) = saved {
        for entry in saved {
            if is_bar_divider_id(&entry.id) && !defaults.iter().any(|(id, _)| *id == entry.id) {
                defaults.push((entry.id.as_str(), true));
            }
        }
    }
    let mut out = resolve_bar_entries(saved, &defaults);
    for entry in &mut out {
        if is_bar_divider_id(&entry.id) {
            entry.visible = true;
        }
    }
    out
}

pub fn is_settings_bar_key(key: &str) -> bool {
    key == SELECTION_BAR_KEY
        || TOOL_BAR_SCHEMAS.iter().any(|(name, _)| *name == key)
        || key.strip_prefix("filter/").is_some_and(|program| !program.is_empty())
        || brush_bar_key_id(key).is_some()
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
        CommandId::PauseRuler => "pause_ruler",
        CommandId::CenterRuler => "center_ruler",
        CommandId::NewSymmetryRuler => "new_symmetry_ruler",
        CommandId::NewPerspectiveRuler => "new_perspective_ruler",
        CommandId::SelectionAntialias => "selection_antialias",
        CommandId::SelectionFixedRatio => "selection_fixed_ratio",
        CommandId::SelectionFixedSize => "selection_fixed_size",
        CommandId::SelectionFromCenter => "selection_from_center",
        CommandId::FigureSquare => "figure_square",
        CommandId::SelectionConstrainAngles => "selection_constrain_angles",
        CommandId::SelectionBrushPressure => "selection_brush_pressure",
        CommandId::SelectionSnap => "selection_snap",
        CommandId::MoveLeaveCopy => "move_leave_copy",
        CommandId::TransformSnapping => "transform_snapping",
        CommandId::ObjectAllLayers => "object_all_layers",
        CommandId::CenterZoomClicks => "center_zoom_clicks",
        CommandId::EditLastStroke => "edit_last_stroke",
        CommandId::ResetBrush => "reset_brush",
        CommandId::LiquifyAdjust => "liquify_adjust",
        CommandId::LiquifyReset => "liquify_reset",
        CommandId::CloneAligned => "clone_aligned",
        CommandId::CloneFlipHorizontal => "clone_flip_horizontal",
        CommandId::CloneFlipVertical => "clone_flip_vertical",
        CommandId::CloneResetOffset => "clone_reset_offset",
        CommandId::CloneSourceArm => "clone_source_arm",
        _ => return None,
    })
}

pub fn option_setting_id(option: &ToolOption) -> Option<&'static str> {
    match option {
        ToolOption::Numeric(field) => Some(field.id),
        ToolOption::Range { id, .. } | ToolOption::Choice { id, .. } | ToolOption::Checklist { id, .. } | ToolOption::Button { id, .. } => Some(*id),
        ToolOption::Gradient(_) => Some("gradient"),
        ToolOption::Action { state, .. } => command_setting_id(state.id),
        ToolOption::Property { .. } | ToolOption::Levels { .. } => None,
    }
}

pub fn setting_face(id: &str, option: &ToolOption) -> CanvasBarFace {
    match id {
        "selection-source" | "text-align" => CanvasBarFace::ChoiceIcon,
        "close-gaps" | "straight-parallel" | "ellipse-circle" | "ellipse-rings" => CanvasBarFace::Toggle,
        "fill-areas" | "region-edges" | "fill-scope" | "gradient-interpolation" | "text-font" | tool_settings::ANTI_ALIASING => CanvasBarFace::ChoiceWord,
        "figure-mode" | "vector-eraser-mode" | "selection-mode" | "correct-mode" => CanvasBarFace::ChoiceMode,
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
            ToolOption::Action { checkable: false, .. } | ToolOption::Button { .. } => CanvasBarFace::Action,
            ToolOption::Choice { segmented: true, .. } => CanvasBarFace::ChoiceMode,
            ToolOption::Choice { segmented: false, .. } => CanvasBarFace::ChoiceWord,
            ToolOption::Property { .. } | ToolOption::Levels { .. } => CanvasBarFace::ScalarName,
        },
    }
}

pub fn tool_option_face(option: &ToolOption) -> CanvasBarFace {
    setting_face(option_setting_id(option).unwrap_or(""), option)
}

pub fn tool_option_icon(id: &str, option: &ToolOption) -> Option<&'static str> {
    match option {
        ToolOption::Action { state, .. } => state.resolved_icon(),
        ToolOption::Choice { items, .. } => {
            if id == "close-gaps" {
                Some("close-gap")
            } else if matches!(id, "perspective-face" | "perspective-edge-sets" | "perspective-grid") {
                Some("ruler-perspective")
            } else if id == "tonal-tones" {
                items.iter().find(|c| c.selected && !c.icon.is_empty()).map(|c| c.icon).or(Some("tonal-select"))
            } else {
                items.iter().find(|c| c.selected && !c.icon.is_empty())
                    .or_else(|| items.iter().find(|c| !c.icon.is_empty()))
                    .map(|c| c.icon)
            }
        }
        ToolOption::Button { item, .. } => (!item.icon.is_empty()).then_some(item.icon).or_else(|| (id == "perspective-grid-square").then_some("ruler-perspective")),
        ToolOption::Numeric(field) => Some(tool_setting_icon(field.id)),
        ToolOption::Range { bounds, .. } => Some(tool_setting_icon(bounds[0].id)),
        ToolOption::Checklist { .. } => Some(match id {
            "perspective-grid-snap" => "ruler-snap",
            "straight-parallel" => "ruler-parallel",
            "ellipse-circle" => "aspect-ratio",
            "ellipse-rings" => "ruler-ellipse",
            tool_settings::SCREEN_SIZE => "size-on-screen",
            _ => "reference",
        }),
        ToolOption::Gradient(_) | ToolOption::Property { .. } | ToolOption::Levels { .. } => None,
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

fn bar_set_item(
    label: std::sync::Arc<str>,
    icon: &'static str,
    action: UiAction,
    selected: bool,
    enabled: bool,
    tooltip: Option<std::sync::Arc<str>>,
) -> ToolSetItem {
    ToolSetItem {
        label, icon, action, tap_action: None, selected, enabled,
        disabled_reason: None, tooltip, preview: None, changed: false,
    }
}

fn bar_choice_option(
    id: &'static str,
    label: std::sync::Arc<str>,
    segmented: bool,
    labeled: bool,
    items: Vec<ToolSetItem>,
) -> ToolOption {
    ToolOption::Choice {
        id, label, segmented, labeled, columns: None, beside: None, before: None, heading: None, reset: None, items,
    }
}

fn bar_action_item(
    id: &'static str,
    label: std::sync::Arc<str>,
    icon: &'static str,
    action: UiAction,
    enabled: bool,
    accent: bool,
) -> CanvasBarItem {
    let mut item = CanvasBarItem::from_item(
        id, bar_set_item(label, icon, action, false, enabled, None), true, accent,
    ).with_setting(id, CanvasBarFace::Action, CanvasBarRow::Bottom);
    item.icon = Some(icon);
    item
}

pub(super) fn text_completion(loc: &Localizer) -> Vec<CanvasBarItem> {
    let done = bar_action_item("text-done", loc.text(MessageId::COMMON_DONE), "check", UiAction::Text { action: TextAction::Done }, true, true);
    vec![CanvasBarItem { separated: true, ..done }]
}

const BEND_STYLE_NAMES: [MessageId; layer_core::authored::vector::BEND_STYLES as usize] = [
    MessageId::TEXT_BEND_ARC, MessageId::TEXT_BEND_ARC_LOWER, MessageId::TEXT_BEND_ARC_UPPER, MessageId::TEXT_BEND_ARCH, MessageId::TEXT_BEND_BULGE,
    MessageId::TEXT_BEND_SHELL_LOWER, MessageId::TEXT_BEND_SHELL_UPPER, MessageId::TEXT_BEND_FLAG, MessageId::TEXT_BEND_WAVE, MessageId::TEXT_BEND_FISH,
    MessageId::TEXT_BEND_RISE, MessageId::TEXT_BEND_FISHEYE, MessageId::TEXT_BEND_INFLATE, MessageId::TEXT_BEND_SQUEEZE, MessageId::TEXT_BEND_TWIST,
];

fn trial_completion(loc: &Localizer, [cancel_id, apply_id]: [&'static str; 2], [cancel, apply]: [UiAction; 2], can_apply: bool) -> Vec<CanvasBarItem> {
    let cancel = bar_action_item(cancel_id, loc.text(MessageId::COMMON_CANCEL), "close", cancel, true, false);
    let apply = bar_action_item(apply_id, loc.text(MessageId::COMMON_APPLY), "check", apply, can_apply, true);
    vec![CanvasBarItem { separated: true, ..cancel }, apply]
}

fn gradient_sub_item(control: Option<&PropertyControl>, id: &str, localizer: &Localizer) -> Option<CanvasBarItem> {
    let control = control?;
    let (layer_core::EffectValue::Gradient(gradient), Some(g)) = (&control.value, control.gradient.as_ref()) else {
        return None;
    };
    let enabled = !control.disabled;
    let action_item = |setting_id: &'static str, label: std::sync::Arc<str>, icon: &'static str, edit: GradientEdit| {
        bar_action_item(setting_id, label, icon, g.destination.edit_action(edit, None), enabled, false)
    };
    match id {
        "gradient-reverse" => Some(action_item("gradient-reverse", g.reverse_label.as_str().into(), "swap-sides", GradientEdit::Reverse)),
        "gradient-interpolation" => {
            let items: Vec<_> = g.interpolations.iter().map(|(space, text)| {
                bar_set_item(
                    text.as_str().into(), color_mix_icon(*space),
                    g.destination.edit_action(GradientEdit::Interpolation { value: *space }, None),
                    gradient.interpolation == *space, enabled, None,
                )
            }).collect();
            let icon = Some(color_mix_icon(gradient.interpolation));
            let label: std::sync::Arc<str> = g.interpolation_label.as_str().into();
            let option = bar_choice_option("gradient-interpolation", label.clone(), false, true, items);
            let default_interp = match &control.default {
                layer_core::EffectValue::Gradient(def) => def.interpolation,
                _ => layer_core::GradientDefinition::default().interpolation,
            };
            let reset = enabled.then(|| control_offers::ResetPlan::Action(g.destination.edit_action(GradientEdit::Interpolation { value: default_interp }, None)));
            Some(CanvasBarItem { icon, ..CanvasBarItem::plain(option, label) }.with_setting("gradient-interpolation", CanvasBarFace::ChoiceWord, CanvasBarRow::Bottom).with_reset_plan(reset))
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
        let control = options.iter().find_map(|o| match o { ToolOption::Gradient(c) => Some(c.as_ref()), _ => None });
        return gradient_sub_item(control, id, localizer);
    }
    let index = options.iter().position(|option| option_setting_id(option) == Some(id))?;
    let mut option = if matches!(options[index], ToolOption::Gradient(_)) {
        options[index].clone()
    } else {
        options.swap_remove(index)
    };
    let face = setting_face(id, &option);
    let icon = tool_option_icon(id, &option);
    let (icon, icon_only, label) = match &mut option {
        ToolOption::Action { state, .. } => {
            let icon_only = state.id != CommandId::FigureSquare && state.icon.is_some();
            let label = if icon_only { "".into() } else { short_label(state.id, localizer) };
            (state.icon, icon_only, label)
        }
        ToolOption::Choice { label, segmented, .. } => {
            if matches!(face, CanvasBarFace::ChoiceIcon | CanvasBarFace::ChoiceWord | CanvasBarFace::Toggle) {
                *segmented = false;
            }
            let icon_only = matches!(
                face,
                CanvasBarFace::ChoiceIcon | CanvasBarFace::ChoiceMode | CanvasBarFace::ToneStrip | CanvasBarFace::Toggle
            );
            (icon, icon_only, label.clone())
        }
        ToolOption::Numeric(field) => (icon, false, field.label.clone()),
        ToolOption::Range { label, .. } => (icon, false, label.clone()),
        ToolOption::Checklist { label, items, .. } => {
            if label.is_empty() && items.len() == 1 {
                *label = items[0].label.clone();
            }
            (icon, false, label.clone())
        }
        ToolOption::Button { item, .. } => (icon, false, item.label.clone()),
        ToolOption::Gradient(control) => (Some("gradient"), false, control.label.as_str().into()),
        ToolOption::Property { .. } | ToolOption::Levels { .. } => unreachable!("tool settings never bind filter properties"),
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
            LayerCanvasTool::Text => "text",
            LayerCanvasTool::Balloon => "balloon",
            LayerCanvasTool::Move => "move",
            LayerCanvasTool::CorrectLine => "correct_line",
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
                SettingsBarEntry::bound(entry, item, self)
            })
            .collect();
        Some((key, entries))
    }
}

pub(super) struct SettingsBarSource {
    pub key: Option<String>,
    pub mode: BarMode,
    pub label: String,
    pub items: Vec<CanvasBarItem>,
    pub entries: Vec<SettingsBarEntry>,
    pub completion: Vec<CanvasBarItem>,
    pub resettable: bool,
}

fn filter_param_icon(key: &str, kind: &layer_core::EffectParameterKind, dimension: layer_core::authored::Dimension) -> &'static str {
    if matches!(key, "angle" | "light") || dimension == layer_core::authored::Dimension::Angle {
        return "angle";
    }
    match key {
        "size" | "cell_size" | "spacing" => "size",
        "width" | "radius" | "sigma" | "distance" | "wavelength" | "feather" => "width",
        "opacity" | "density" | "amount" | "strength" | "intensity" | "relief" | "through_paint" => "opacity",
        "center_x" => "position-x",
        "center_y" => "position-y",
        "scale" => "scale",
        "spread" => "spread",
        "stretch" => "stretch",
        "turn" => "swirl",
        "animate" | "speed" | "time" => "animation",
        "invert" => "invert",
        "preserve_luminance" | "protect_skin" => "lock",
        "threshold" | "alpha_threshold" => "threshold",
        "exposure" | "hdr_stops" => "exposure",
        "gamma" => "tone",
        "offset" | "brightness" | "contrast" => "brightness_contrast",
        "shadows" | "black" | "output_black" => "tonal-shadows",
        "highlights" | "white" | "output_white" => "tonal-highlights",
        "balance" => "color_balance",
        "vibrance" | "saturation" => "vibrance",
        "hue" => "hue_saturation",
        "lightness" => "blend-lightness",
        "colorize" | "tint" | "monochrome" => "color",
        "temperature" => "white-balance",
        "texture" => "paper",
        "style" => "gradient",
        _ if key.ends_with("_hue") => "hue_saturation",
        _ if key.ends_with("_saturation") => "vibrance",
        _ if key.ends_with("_lightness") => "blend-lightness",
        _ if key.ends_with("_black") => "tonal-shadows",
        _ if key.ends_with("_white") => "tonal-highlights",
        _ if key.ends_with("_gamma") => "tone",
        _ if key.ends_with("_center") | key.ends_with("_width") | key.ends_with("_feather") => "angle",
        _ if key.ends_with("_red") | key.ends_with("_green") | key.ends_with("_blue")
            | key.ends_with("_cyan") | key.ends_with("_magenta") | key.ends_with("_yellow")
            | key.ends_with("_constant") => "color-channel",
        _ => match kind {
            layer_core::EffectParameterKind::Color => "color",
            layer_core::EffectParameterKind::Gradient => "gradient",
            layer_core::EffectParameterKind::Curve => "curves",
            _ => "settings",
        },
    }
}

fn filter_action_spec(action: &EffectAction) -> Option<(&'static str, &'static str)> {
    use layer_core::levels::CalibrationRole;
    Some(match action {
        EffectAction::Calibrate { role: CalibrationRole::Black, .. } => ("filter-action-calibrate-black", "eyedropper"),
        EffectAction::Calibrate { role: CalibrationRole::Gray, .. } => ("filter-action-calibrate-gray", "eyedropper"),
        EffectAction::Calibrate { role: CalibrationRole::White, .. } => ("filter-action-calibrate-white", "eyedropper"),
        EffectAction::AutoLevels { .. } => ("filter-action-auto-levels", "levels"),
        EffectAction::TargetCurve { .. } => ("filter-action-target-curve", "cursor-sight"),
        EffectAction::ImportLookup { .. } => ("filter-action-import-lookup", "folder-open"),
        _ => return None,
    })
}

fn filter_color_track(program_id: &str, role: &str) -> Option<(ColorTrackKind, CanvasBarRow)> {
    use ColorTrackKind as K;
    use CanvasBarRow::{Bottom, Upper};
    Some(match (program_id, role) {
        ("hue_saturation", "hue" | "colorize_hue") => (K::Hue, Upper),
        ("hue_saturation", "saturation" | "colorize_saturation") => (K::Saturation, Upper),
        ("hue_saturation", "lightness") => (K::Lightness, Upper),
        ("color_balance", "red") => (K::CyanRed, Upper),
        ("color_balance", "green") => (K::MagentaGreen, Upper),
        ("color_balance", "blue") => (K::YellowBlue, Upper),
        ("selective_color", "cyan") => (K::Cyan, Upper),
        ("selective_color", "magenta") => (K::Magenta, Upper),
        ("selective_color", "yellow") => (K::Yellow, Upper),
        ("selective_color", "black") => (K::Black, Upper),
        ("channel_mixer", "red") => (K::Red, Upper),
        ("channel_mixer", "green") => (K::Green, Upper),
        ("channel_mixer", "blue") => (K::Blue, Upper),
        ("channel_mixer", "constant") => (K::Constant, Upper),
        ("white_balance", "temperature") => (K::Temperature, Bottom),
        ("white_balance", "tint") => (K::Tint, Bottom),
        ("black_white", k) if super::filter_trial::BW_CHANNEL_KEYS.contains(&k) => (K::Lightness, Bottom),
        _ => return None,
    })
}

fn page_role<'a>(page: Option<&str>, key: &'a str) -> &'a str {
    match page {
        Some(p) if p != "rgb" => key.strip_prefix(p).and_then(|rest| rest.strip_prefix('_')).unwrap_or(key),
        _ => key,
    }
}

fn is_spatial_hidden(program_id: &str, key: &str) -> bool {
    match program_id {
        "vignette" | "ripple" => matches!(key, "center_x" | "center_y"),
        "swirl" => matches!(key, "turn" | "center_x" | "center_y"),
        "kaleidoscope" => matches!(key, "angle" | "center_x" | "center_y"),
        "gradient_fill" => matches!(key, "angle" | "scale" | "center_x" | "center_y"),
        _ => false,
    }
}

fn filter_page_choice_icon(program_id: &str, page_id: &str) -> &'static str {
    match (program_id, page_id) {
        ("color_balance", "shadows") => "tonal-shadows",
        ("color_balance", "midtones") => "tonal-midtones",
        ("color_balance", "highlights") => "tonal-highlights",
        ("hue_saturation", "rgb") => "color-circle",
        ("levels" | "curves", "rgb") => "tone",
        _ => "color-channel",
    }
}

fn filter_page_dot_role(program_id: &str, page_id: &str) -> ColorDotRole {
    match (program_id, page_id) {
        ("hue_saturation", "rgb") => ColorDotRole::Spectrum,
        ("levels" | "curves", "rgb") => ColorDotRole::Tone,
        (_, "reds" | "red") => ColorDotRole::Red,
        (_, "yellows") => ColorDotRole::Yellow,
        (_, "greens" | "green") => ColorDotRole::Green,
        (_, "cyans") => ColorDotRole::Cyan,
        (_, "blues" | "blue") => ColorDotRole::Blue,
        (_, "magentas") => ColorDotRole::Magenta,
        (_, "whites") => ColorDotRole::White,
        (_, "blacks") => ColorDotRole::Black,
        _ => ColorDotRole::Neutral,
    }
}

fn levels_marker_from_control(control: &PropertyControl, fallback_bounds: [f32; 2], enabled: bool) -> LevelsMarker {
    let value = match control.value {
        layer_core::EffectValue::Number(v) => v,
        _ => fallback_bounds[0],
    };
    let [min, max] = match &control.kind {
        PropertyKind::Number { numeric } => [numeric.min as f32, numeric.max as f32],
        _ => fallback_bounds,
    };
    LevelsMarker {
        key: control.key.clone(),
        label: control.label.clone(),
        value,
        min,
        max,
        enabled: enabled && !control.disabled,
    }
}

struct FilterParamMeta<'a> {
    key: &'a str,
    face: CanvasBarFace,
    row: CanvasBarRow,
    icon: &'static str,
}

pub(super) fn patch_filter_bar_values(bar: &mut CanvasBarView, controls: &[PropertyControl]) -> bool {
    let find = |key: &str| controls.iter().find(|c| c.key == key);
    let patch_option = |option: &mut ToolOption| {
        match option {
            ToolOption::Property { control, .. } if matches!(control.kind, PropertyKind::Number { .. }) => {
                let Some(live) = find(&control.key) else { return false };
                control.value = live.value.clone();
            }
            ToolOption::Levels(model) => {
                for marker in model.markers_mut() {
                    let Some(live) = find(&marker.key) else { return false };
                    if let layer_core::EffectValue::Number(v) = live.value {
                        marker.value = v;
                    }
                }
            }
            _ => {}
        }
        true
    };
    for item in &mut bar.items {
        if !patch_option(&mut item.option) {
            return false;
        }
    }
    for entry in &mut bar.entries {
        if let Some(item) = entry.item.as_mut()
            && !patch_option(&mut item.option)
        {
            return false;
        }
    }
    true
}

fn panel_row_setting_ids(panel: &crate::ToolPanelView) -> Vec<&'static str> {
    use crate::ToolPanelRow;
    let mut ids = Vec::new();
    let mut push = |id: &'static str| {
        if !ids.contains(&id) { ids.push(id); }
    };
    for row in &panel.rows {
        match row {
            ToolPanelRow::Number(n) => push(n.setting.id),
            ToolPanelRow::Range { id, .. } => push(id),
            ToolPanelRow::Option(opt, _) => match opt {
                ToolOption::Numeric(s) => push(s.id),
                ToolOption::Range { id, .. } | ToolOption::Choice { id, .. } | ToolOption::Checklist { id, .. } | ToolOption::Button { id, .. } => push(id),
                ToolOption::Gradient(_) => push("gradient"),
                ToolOption::Action { state, .. } if state.id != CommandId::EditBrush => {
                    if let Some(id) = command_setting_id(state.id) { push(id); }
                }
                _ => {}
            },
            ToolPanelRow::Dropdown { id, .. } | ToolPanelRow::Segmented { id, .. } => push(id),
            ToolPanelRow::Check(cmd) | ToolPanelRow::Button(cmd) if cmd.command != CommandId::EditBrush => {
                if let Some(id) = command_setting_id(cmd.command) { push(id); }
            }
            ToolPanelRow::Buttons { items, .. } => {
                for cmd in items {
                    if cmd.command != CommandId::EditBrush
                        && let Some(id) = command_setting_id(cmd.command)
                    {
                        push(id);
                    }
                }
            }
            _ => {}
        }
    }
    ids
}

fn property_bar_face(control: &PropertyControl) -> CanvasBarFace {
    match &control.kind {
        PropertyKind::Number { .. } => CanvasBarFace::ScalarName,
        PropertyKind::Toggle => CanvasBarFace::Toggle,
        PropertyKind::Choice { .. } => CanvasBarFace::ChoiceWord,
        PropertyKind::Color { .. } => CanvasBarFace::ColorSwatch,
        PropertyKind::Gradient => CanvasBarFace::GradientStrip,
        PropertyKind::Curve => CanvasBarFace::CurvePlot,
        PropertyKind::Action { .. } => CanvasBarFace::Action,
    }
}

fn property_bar_item(
    (layer, epoch): (u64, u64),
    trial: Option<(u64, Option<f32>)>,
    control: PropertyControl,
    face: CanvasBarFace,
    row: CanvasBarRow,
    icon: &'static str,
    can_reset: bool,
) -> CanvasBarItem {
    let reset_plan = (!control.disabled && can_reset).then(|| {
        if matches!(control.kind, PropertyKind::Gradient) {
            control.gradient.as_ref().map(|g| control_offers::ResetPlan::Action(g.destination.edit_action(GradientEdit::Reset, None)))
        } else {
            Some(control_offers::ResetPlan::Action(UiAction::Effect { action: EffectAction::Reset { layer, key: control.key.clone() } }))
        }
    }).flatten();
    let id = control.key.clone();
    let label: std::sync::Arc<str> = control.label.as_str().into();
    let icon_only = matches!(face, CanvasBarFace::Toggle | CanvasBarFace::ColorSwatch | CanvasBarFace::ChoiceIcon);
    let option = if matches!(control.kind, PropertyKind::Gradient) {
        ToolOption::Gradient(Box::new(control))
    } else {
        let (trial_serial, curve_white) = trial.map_or((None, None), |(s, w)| (Some(s), w));
        ToolOption::Property { layer, epoch, trial_serial, curve_white, control: Box::new(control) }
    };
    CanvasBarItem { icon: Some(icon), icon_only, ..CanvasBarItem::plain(option, label) }
        .with_setting(&id, face, row)
        .with_reset_plan(reset_plan)
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(crate) fn brush_settings_shown_elsewhere(&self) -> bool {
        if self.halo().is_some()
            || self.panel_visible(Panel::ToolSettings)
            || self.brush_settings.as_ref().is_some_and(|s| s.page == crate::brush_library::LibraryPage::Brush)
        {
            return true;
        }
        self.state.workspace.layout.panels.iter().any(|config| {
            matches!(
                &config.content,
                PanelContent::Toolbar { tiles, .. }
                    if tiles.iter().any(|t| matches!(t.control, ToolbarControl::ToolOptions { .. }))
            ) && self.panel_visible(config.id)
        })
    }

    pub(super) fn brush_guides_bar_item(&self) -> CanvasBarItem {
        let state = self.published_command(CommandId::SnapRulers).into_owned();
        CanvasBarItem {
            icon: state.icon.or(Some("ruler-snap")),
            icon_only: true,
            menu: Some(CanvasBarMenu::Guides),
            ..CanvasBarItem::plain(
                ToolOption::Action { checkable: true, state, menu: None },
                self.localization().text(MessageId::TOOL_RULER_GUIDES),
            )
        }
        .with_setting(BRUSH_GUIDES_SETTING_ID, CanvasBarFace::Toggle, CanvasBarRow::Bottom)
    }

    pub(super) fn brush_settings_bar(&self) -> Option<SettingsBarSource> {
        if self.state.layer_tools.tool != LayerCanvasTool::Paint
            || self.state.settings_bar_key().is_some()
            || self.brush_settings_shown_elsewhere()
        {
            return None;
        }
        let preset = self.state.brush.preset;
        let base = self.tools.base_id(preset);
        let key = format!("brush/{preset}");
        let loc = self.localization();
        let label = self.tools.label(preset, loc)
            .map(|name| name.to_string())
            .unwrap_or_else(|| self.state.settings_bar_title(&key));
        let own = self.state.workspace.layout.bar_settings.get(&key);
        let saved = own
            .or_else(|| (base != preset).then(|| self.state.workspace.layout.bar_settings.get(&format!("brush/{base}"))).flatten())
            .map(Vec::as_slice);
        let (resolved, mut options) = self.brush_bar_entries(saved);
        let entries: Vec<SettingsBarEntry> = resolved
            .into_iter()
            .map(|entry| {
                let item = bind_setting_item(&mut options, &entry.id, loc).map(|mut item| {
                    if item.reset_plan.is_none() {
                        item.reset_plan = self.option_reset_plan(&item.option);
                    }
                    item
                });
                SettingsBarEntry::bound(entry, item, &self.state)
            })
            .collect();
        if !entries.iter().any(|e| e.item.is_some()) {
            return None;
        }
        let mut items: Vec<CanvasBarItem> = entries
            .iter()
            .filter(|e| e.visible)
            .filter_map(|e| e.item.clone())
            .collect();
        if self.brush_guides_active() {
            items.push(self.brush_guides_bar_item());
        }
        let resettable = own.is_some() || self.command_flags(CommandId::ResetBrush).0;
        Some(SettingsBarSource { key: Some(key), mode: BarMode::Standard, label, items, entries, completion: Vec::new(), resettable })
    }

    fn brush_bar_entries(&self, saved: Option<&[BarEntry]>) -> (Vec<BarEntry>, Vec<ToolOption>) {
        let ring_ids: Vec<&'static str> = self.brush_ring_settings().iter().map(|s| s.id).collect();
        let panel_ids: Vec<&'static str> = panel_row_setting_ids(&self.state.tool_settings_panel())
            .into_iter()
            .filter(|&id| id != "snap_rulers")
            .collect();
        let mut options = self.state.tool_setting_options();
        for setting in self.bound_brush_settings() {
            if !options.iter().any(|o| matches!(o, ToolOption::Numeric(f) if f.id == setting.id)) {
                options.push(ToolOption::Numeric(setting));
            }
        }
        let mut defaults: Vec<(&str, bool)> = ring_ids.iter().map(|&id| (id, saved.is_none())).collect();
        for &id in &panel_ids {
            if !defaults.iter().any(|(d, _)| *d == id) {
                defaults.push((id, false));
            }
        }
        for entry in saved.unwrap_or_default() {
            if !defaults.iter().any(|(d, _)| *d == entry.id)
                && let Some(id) = options.iter().find_map(|o| match o {
                    ToolOption::Numeric(f) if f.id == entry.id => Some(f.id),
                    _ => None,
                })
            {
                defaults.push((id, false));
            }
        }
        let entries = resolve_bar_entries(saved, &defaults);
        if let Some(defaults) = self.paint_setting_defaults() {
            self.add_details(&defaults, options.iter_mut().filter_map(|option| match option {
                ToolOption::Numeric(setting) if !panel_ids.contains(&setting.id) && entries.iter().any(|entry| entry.id == setting.id) => Some(setting),
                _ => None,
            }));
        }
        (entries, options)
    }

    pub(super) fn bind_typing_properties(&self, entries: &mut [SettingsBarEntry], phone: bool) {
        let Some(tp) = self.typing_property_target().and_then(|t| self.story_text_properties(t.layer)) else {
            return;
        };
        let (layer, epoch, locked) = (
            occurrence_token(tp.layer),
            self.state.layer_properties.epoch,
            self.engine.document().is_locked(tp.layer),
        );
        let mut controls = super::text_properties::controls(&tp, self.localization());
        for entry in entries {
            if entry.item.is_some() {
                continue;
            }
            let Some(idx) = controls.iter().position(|c| c.key == entry.id) else {
                continue;
            };
            let mut control = controls.swap_remove(idx);
            if locked {
                control.disabled = true;
            }
            if phone && control.disabled {
                continue;
            }
            let (face, icon) = (property_bar_face(&control), text_bar_row(&control.key).map_or("settings", |row| row.icon));
            let can_reset = !matches!(control.kind, PropertyKind::Action { .. } | PropertyKind::Color { .. });
            let item = property_bar_item((layer, epoch), None, control, face, CanvasBarRow::Bottom, icon, can_reset);
            entry.reset = self.state.option_reset(&item.option);
            entry.item = Some(item);
        }
    }

    pub(crate) fn bar_list_is_default(&self, key: &str, entries: &[BarEntry]) -> bool {
        if key == SELECTION_BAR_KEY {
            return resolve_selection_bar_entries(Some(entries)) == resolve_selection_bar_entries(None);
        }
        if let Some(defaults) = schema_defaults(key) {
            return resolve_bar_entries(Some(entries), defaults) == resolve_bar_entries(None, defaults);
        }
        let preset = self.state.brush.preset;
        if key != format!("brush/{preset}") || self.brush_settings_bar().is_none() {
            return false;
        }
        let base = self.tools.base_id(preset);
        let inherited = (base != preset).then(|| self.state.workspace.layout.bar_settings.get(&format!("brush/{base}"))).flatten();
        self.brush_bar_entries(Some(entries)).0 == self.brush_bar_entries(inherited.map(Vec::as_slice)).0
    }

    pub(super) fn filter_settings_bar(&self) -> Option<SettingsBarSource> {
        let trial = self.filter_trial.as_ref()?;
        #[cfg(test)]
        crate::session::test_support::FILTER_BAR_SOURCE_BUILDS.with(|count| count.set(count.get() + 1));
        let program = &trial.draft().program;
        let program_id = program.id.as_ref();
        let view = &trial.properties;
        let layer = view.layer?;
        let (epoch, serial, enabled) = (view.epoch, trial.serial, view.enabled);
        let loc = self.localization();
        let key = format!("filter/{program_id}");
        let title = view.title.clone();
        let is_six_upper = !program.pages.is_empty()
            && matches!(program_id, "hue_saturation" | "color_balance" | "selective_color" | "channel_mixer" | "levels" | "curves");
        let is_paper = layer_core::paper::is_paper(program);
        let is_lookup = matches!(program.auxiliary, Some(layer_core::EffectAuxiliary::Lut3d { .. }));

        let mut defaults: Vec<(&str, bool)> = Vec::new();
        fn add_default<'a>(defaults: &mut Vec<(&'a str, bool)>, id: &'a str, visible: bool) {
            if !defaults.iter().any(|(existing, _)| *existing == id) { defaults.push((id, visible)); }
        }
        if is_six_upper || program_id == "black_white" { add_default(&mut defaults, "filter-page", true); }
        if program_id == "levels" && is_six_upper { add_default(&mut defaults, "filter-levels", true); }
        if is_lookup { add_default(&mut defaults, "filter-resource", true); }

        let (mut visible_numbers, mut seen_choice, mut has_gradient) = (0usize, false, false);
        let mut param_meta: Vec<FilterParamMeta<'_>> = Vec::new();
        for param in program.parameters.iter() {
            let pkey = param.key.as_ref();
            if matches!(param.kind, layer_core::EffectParameterKind::Texture | layer_core::EffectParameterKind::Lut3d) {
                if is_paper && pkey == "texture" {
                    defaults.push((pkey, true));
                    param_meta.push(FilterParamMeta { key: pkey, face: CanvasBarFace::ChoiceWord, row: CanvasBarRow::Bottom, icon: "paper" });
                }
                continue;
            }
            let role = page_role(param.page.as_deref(), pkey);
            let (face, row, default_visible) = if let Some((track, row)) = filter_color_track(program_id, role)
                .filter(|&(_, r)| r == CanvasBarRow::Bottom || is_six_upper)
            {
                (CanvasBarFace::ColorTrack(track), row, true)
            } else if is_six_upper {
                match (&param.kind, program_id) {
                    (layer_core::EffectParameterKind::Curve, "curves") => (CanvasBarFace::CurvePlot, CanvasBarRow::Upper, true),
                    (layer_core::EffectParameterKind::Toggle, _) => (CanvasBarFace::Toggle, CanvasBarRow::Bottom, false),
                    (layer_core::EffectParameterKind::Choice { .. }, _) => (CanvasBarFace::ChoiceWord, CanvasBarRow::Bottom, false),
                    _ => (CanvasBarFace::ScalarName, CanvasBarRow::Bottom, false),
                }
            } else {
                match (program_id, pkey, &param.kind) {
                    ("white_balance" | "black_white", "tint", layer_core::EffectParameterKind::Toggle) => (CanvasBarFace::Toggle, CanvasBarRow::Bottom, false),
                    ("black_white", "tint_color", _) => (CanvasBarFace::ColorSwatch, CanvasBarRow::Bottom, false),
                    ("paper", "color", _) => (CanvasBarFace::ColorSwatch, CanvasBarRow::Bottom, true),
                    ("paper", "relief", _) => (CanvasBarFace::ScalarName, CanvasBarRow::Bottom, true),
                    ("paper", "light", _) => (CanvasBarFace::ScalarGlyph, CanvasBarRow::Bottom, false),
                    ("color_lookup", "intensity", _) => (CanvasBarFace::ScalarName, CanvasBarRow::Bottom, true),
                    ("color_lookup", _, _) => (CanvasBarFace::ChoiceWord, CanvasBarRow::Bottom, false),
                    ("gradient_fill", "style", _) => (CanvasBarFace::ChoiceMode, CanvasBarRow::Bottom, true),
                    ("gradient_fill", "angle", _) => (CanvasBarFace::ScalarGlyph, CanvasBarRow::Bottom, false),
                    ("gradient_map", _, layer_core::EffectParameterKind::Number { .. }) => (CanvasBarFace::ScalarName, CanvasBarRow::Bottom, true),
                    (_, _, layer_core::EffectParameterKind::Gradient) => { has_gradient = true; (CanvasBarFace::GradientStrip, CanvasBarRow::Bottom, true) }
                    (_, _, layer_core::EffectParameterKind::Number { .. }) => {
                        let hidden = (program.time && matches!(pkey, "speed" | "time"))
                            || is_spatial_hidden(program_id, pkey)
                            || matches!(program_id, "paper" | "gradient_fill" | "white_balance" | "black_white");
                        let vis = if hidden || visible_numbers >= DEFAULT_FILTER_SLIDERS {
                            false
                        } else {
                            visible_numbers += 1;
                            true
                        };
                        let face = if matches!(pkey, "size" | "width" | "angle" | "opacity") {
                            CanvasBarFace::ScalarGlyph
                        } else {
                            CanvasBarFace::ScalarName
                        };
                        (face, CanvasBarRow::Bottom, vis)
                    }
                    (_, _, layer_core::EffectParameterKind::Color) => (CanvasBarFace::ColorSwatch, CanvasBarRow::Bottom, true),
                    (_, _, layer_core::EffectParameterKind::Choice { .. }) => {
                        let vis = !seen_choice;
                        seen_choice = true;
                        (CanvasBarFace::ChoiceWord, CanvasBarRow::Bottom, vis)
                    }
                    (_, _, layer_core::EffectParameterKind::Toggle) => {
                        (CanvasBarFace::Toggle, CanvasBarRow::Bottom, (program.time && pkey == "animate") || (program_id == "edge_detect" && pkey == "invert"))
                    }
                    (_, _, layer_core::EffectParameterKind::Curve) => (CanvasBarFace::CurvePlot, CanvasBarRow::Bottom, true),
                    (_, _, layer_core::EffectParameterKind::Texture | layer_core::EffectParameterKind::Lut3d) => unreachable!(),
                }
            };
            defaults.push((pkey, default_visible));
            param_meta.push(FilterParamMeta { key: pkey, face, row, icon: filter_param_icon(pkey, &param.kind, param.dimension) });
            if is_paper && pkey == "relief" {
                defaults.push(("scale", false));
                param_meta.push(FilterParamMeta { key: "scale", face: CanvasBarFace::ScalarName, row: CanvasBarRow::Bottom, icon: "scale" });
            }
        }
        if has_gradient {
            for sub in ["gradient-reverse", "gradient-interpolation", "gradient-remove-stop", "gradient-reset"] {
                add_default(&mut defaults, sub, false);
            }
        }
        for action in &view.actions {
            if let Some((aid, _)) = filter_action_spec(&action.action) { add_default(&mut defaults, aid, false); }
        }

        let gradient_control = view.controls.iter().find(|c| matches!(c.kind, PropertyKind::Gradient));
        let saved = self.state.workspace.layout.bar_settings.get(&key).map(Vec::as_slice);
        let resolved = resolve_bar_entries(saved, &defaults);
        let active_bw_key = (program_id == "black_white").then(|| {
            super::filter_trial::BW_CHANNEL_KEYS[usize::from(trial.bw_channel).min(super::filter_trial::BW_CHANNEL_KEYS.len() - 1)]
        });

        let mut entries: Vec<SettingsBarEntry> = resolved.into_iter().map(|entry| {
            let item = match entry.id.as_str() {
                "filter-page" => {
                    let (face, icon, label, items, dot_roles) = if program_id == "black_white" {
                        let mut items = Vec::new();
                        let mut roles = Vec::new();
                        for (i, &k) in super::filter_trial::BW_CHANNEL_KEYS.iter().enumerate() {
                            let Some(ctrl) = view.controls.iter().find(|c| c.key == k) else { continue };
                            let label: std::sync::Arc<str> = ctrl.label.as_str().into();
                            items.push(bar_set_item(
                                label.clone(), "color-channel",
                                UiAction::Effect { action: EffectAction::SelectPage { layer, page: k.into() } },
                                i == usize::from(trial.bw_channel), enabled && !ctrl.disabled, Some(label),
                            ));
                            roles.push(filter_page_dot_role(program_id, k));
                        }
                        (CanvasBarFace::ColorDots, "colors", loc.text(MessageId::RESOURCES_ILLUSTRATION_COLORS), items, roles)
                    } else if view.pages.len() > 1 || (program_id == "channel_mixer" && !view.pages.is_empty()) {
                        let (face, icon, label) = match program_id {
                            "color_balance" => (CanvasBarFace::ChoiceMode, "tone", loc.text(MessageId::RESOURCES_CATEGORY_TONE)),
                            "hue_saturation" | "selective_color" => (CanvasBarFace::ColorDots, "colors", loc.text(MessageId::RESOURCES_ILLUSTRATION_COLORS)),
                            _ => (CanvasBarFace::ColorDots, "color-channel", loc.text(MessageId::NATIVE_COLOR_CHANNEL)),
                        };
                        let mut items = Vec::with_capacity(view.pages.len());
                        let mut roles = Vec::new();
                        for page in &view.pages {
                            let label: std::sync::Arc<str> = page.label.as_str().into();
                            items.push(bar_set_item(
                                label.clone(), filter_page_choice_icon(program_id, &page.id),
                                UiAction::Effect { action: EffectAction::SelectPage { layer, page: page.id.clone() } },
                                view.page.as_deref() == Some(page.id.as_str()), enabled, Some(label),
                            ));
                            if face == CanvasBarFace::ColorDots {
                                roles.push(filter_page_dot_role(program_id, &page.id));
                            }
                        }
                        (face, icon, label, items, roles)
                    } else {
                        (CanvasBarFace::ColorDots, "colors", loc.text(MessageId::RESOURCES_ILLUSTRATION_COLORS), Vec::new(), Vec::new())
                    };
                    (!items.is_empty()).then(|| CanvasBarItem {
                        icon: Some(icon),
                        icon_only: true,
                        ..CanvasBarItem::plain(bar_choice_option("filter-page", label.clone(), true, false, items), label)
                    }.with_setting("filter-page", face, CanvasBarRow::Bottom).with_dot_roles(dot_roles))
                }
                "filter-levels" => {
                    let prefix = view.page.as_deref().filter(|p| *p != "rgb");
                    let find = |suffix: &str| {
                        let want = prefix.map_or_else(|| suffix.to_string(), |p| format!("{p}_{suffix}"));
                        view.controls.iter().find(|c| c.key == want)
                    };
                    match (find("black"), find("gamma"), find("white")) {
                        (Some(black), Some(gamma), Some(white)) => Some({
                            let model = LevelsBarModel {
                                layer,
                                epoch,
                                trial_serial: Some(serial),
                                black: levels_marker_from_control(black, [0.0, 1.0], enabled),
                                gamma: levels_marker_from_control(gamma, [LEVELS_GAMMA_MIN, LEVELS_GAMMA_MAX], enabled),
                                white: levels_marker_from_control(white, [0.0, 1.0], enabled),
                            };
                            let resets: Vec<_> = model.markers().into_iter().filter(|m| m.enabled)
                                .map(|m| UiAction::Effect { action: EffectAction::Reset { layer, key: m.key.clone() } }).collect();
                            CanvasBarItem {
                                icon: Some("levels"),
                                ..CanvasBarItem::plain(ToolOption::Levels(Box::new(model)), loc.text(MessageId::RESOURCES_FILTER_LEVELS))
                            }.with_setting("filter-levels", CanvasBarFace::LevelsPlot, CanvasBarRow::Upper)
                                .with_reset_plan((!resets.is_empty()).then_some(control_offers::ResetPlan::Compound(resets)))
                        }),
                        _ => None,
                    }
                }
                "filter-resource" => {
                    let items: Vec<_> = view.actions.iter().enumerate()
                        .filter(|&(_, act)| matches!(act.action, EffectAction::LookupPreset { .. }))
                        .map(|(i, act)| bar_set_item(
                            act.label.as_str().into(), "color_lookup",
                            UiAction::Effect { action: act.action.clone() },
                            view.resource_selection == Some(i), enabled, None,
                        ))
                        .collect();
                    let label: std::sync::Arc<str> = view.resource_label.as_deref().unwrap_or("").into();
                    let caption: std::sync::Arc<str> = view.resource_name.as_deref().unwrap_or(label.as_ref()).into();
                    let reset_plan = items.iter()
                        .find(|i| i.enabled && matches!(i.action, UiAction::Effect { action: EffectAction::LookupPreset { preset: None, .. } }))
                        .map(|i| control_offers::ResetPlan::Action(i.action.clone()));
                    (!items.is_empty()).then(|| CanvasBarItem {
                        icon: Some("color_lookup"),
                        ..CanvasBarItem::plain(bar_choice_option("filter-resource", label, false, true, items), caption)
                    }.with_setting("filter-resource", CanvasBarFace::ChoiceWord, CanvasBarRow::Bottom).with_reset_plan(reset_plan))
                }
                sub @ ("gradient-reverse" | "gradient-interpolation" | "gradient-remove-stop" | "gradient-reset") => {
                    gradient_sub_item(gradient_control, sub, loc)
                }
                id if id.starts_with("filter-action-") => view.actions.iter().find_map(|act| {
                    let (aid, icon) = filter_action_spec(&act.action)?;
                    (aid == id).then(|| bar_action_item(aid, act.label.as_str().into(), icon, UiAction::Effect { action: act.action.clone() }, enabled, false))
                }),
                id => if active_bw_key.is_some_and(|active| super::filter_trial::BW_CHANNEL_KEYS.contains(&id) && id != active) {
                    None
                } else {
                    view.controls.iter().find(|c| c.key == id).map(|control| {
                        let meta = param_meta.iter().find(|m| m.key == id);
                        let (face, row, icon) = meta.map_or(
                            (CanvasBarFace::ScalarName, CanvasBarRow::Bottom, "settings"),
                            |m| (m.face, m.row, m.icon),
                        );
                        if program_id == "gradient_fill" && id == "style" && let PropertyKind::Choice { options } = &control.kind {
                            let selected = match control.value { layer_core::EffectValue::Choice(i) => i as usize, _ => 0 };
                            let icons = ["gradient", "gradient-radial", "gradient-reflected"];
                            let items = options.iter().enumerate().map(|(i, opt)| bar_set_item(
                                opt.clone(), icons.get(i).copied().unwrap_or("gradient"),
                                UiAction::Effect { action: EffectAction::Set { layer, key: control.key.clone(), value: layer_core::EffectValue::Choice(i as u32) } },
                                i == selected, enabled && !control.disabled, Some(opt.clone()),
                            )).collect();
                            let label: std::sync::Arc<str> = control.label.as_str().into();
                            let reset_plan = (enabled && !control.disabled).then(|| control_offers::ResetPlan::Action(
                                UiAction::Effect { action: EffectAction::Reset { layer, key: control.key.clone() } },
                            ));
                            return CanvasBarItem {
                                icon: Some("gradient"), icon_only: true,
                                ..CanvasBarItem::plain(bar_choice_option("style", label.clone(), true, false, items), label)
                            }.with_setting("style", CanvasBarFace::ChoiceMode, CanvasBarRow::Bottom).with_reset_plan(reset_plan);
                        }
                        let mut control = control.clone();
                        control.disabled |= !enabled;
                        property_bar_item((layer, epoch), Some((serial, view.curve_white)), control, face, row, icon, true)
                    })
                },
            };
            SettingsBarEntry::bound(entry, item, &self.state)
        }).collect();

        let visible_indices: Vec<usize> = entries.iter().enumerate()
            .filter_map(|(i, e)| (e.visible && e.item.is_some()).then_some(i))
            .collect();
        if let [sole] = visible_indices.as_slice()
            && let Some(item) = entries[*sole].item.as_mut()
            && item.setting.as_ref().is_some_and(|s| is_ordinary_slider(s.face))
            && matches!(item.option, ToolOption::Property { .. })
        {
            item.label = title.as_str().into();
            if let Some(setting) = item.setting.as_mut() { setting.face = CanvasBarFace::ScalarName; }
        }
        let mut items: Vec<CanvasBarItem> = entries.iter().filter(|e| e.visible).filter_map(|e| e.item.clone()).collect();
        if items.is_empty() {
            let label: std::sync::Arc<str> = title.as_str().into();
            items.push(
                CanvasBarItem::plain(bar_choice_option("filter-caption", label.clone(), false, false, Vec::new()), label)
                    .with_setting("filter-caption", CanvasBarFace::Caption, CanvasBarRow::Bottom),
            );
        }
        if !trial.plan.availability.fixed {
            let scope_label = loc.text(MessageId::RESOURCES_FILTER_SCOPE);
            let scope_item = |scope: FilterScope, label: std::sync::Arc<str>, icon: &'static str, enabled: bool, reason: &Option<std::sync::Arc<str>>| {
                let mut item = bar_set_item(
                    label.clone(), icon,
                    UiAction::Effect { action: EffectAction::TrialScope { serial, scope } },
                    trial.plan.scope == Some(scope), enabled, Some(reason.clone().unwrap_or(label)),
                );
                item.disabled_reason = reason.clone();
                item
            };
            let scope_items = vec![
                scope_item(FilterScope::Layer, loc.text(MessageId::RESOURCES_FILTER_SCOPE_LAYER), "layer-one", trial.plan.availability.layer_enabled(), &trial.plan.availability.layer_reason),
                scope_item(FilterScope::WholeImage, loc.text(MessageId::RESOURCES_FILTER_SCOPE_WHOLE_IMAGE), "layers", trial.plan.availability.whole_enabled(), &trial.plan.availability.whole_reason),
            ];
            let reset_plan = trial.initial_scope.and_then(|initial| {
                let target = UiAction::Effect { action: EffectAction::TrialScope { serial, scope: initial } };
                scope_items.iter().find(|i| i.enabled && i.action == target)
                    .map(|i| control_offers::ResetPlan::Action(i.action.clone()))
            });
            let icon = Some(if trial.plan.scope == Some(FilterScope::Layer) { "layer-one" } else { "layers" });
            items.push(CanvasBarItem {
                icon, icon_only: true, separated: true,
                ..CanvasBarItem::plain(bar_choice_option("filter-scope", scope_label.clone(), true, false, scope_items), scope_label)
            }.with_setting("filter-scope", CanvasBarFace::ChoiceMode, CanvasBarRow::Bottom).with_reset_plan(reset_plan));
        }

        let completion = trial_completion(loc, ["filter-cancel", "filter-apply"],
            [EffectAction::DiscardTrial { serial }, EffectAction::ApplyTrial { serial }].map(|action| UiAction::Effect { action }), true);

        let resettable = self.state.workspace.layout.bar_settings.contains_key(&key);
        Some(SettingsBarSource { key: Some(key), mode: BarMode::Trial, label: title, items, entries, completion, resettable })
    }

    pub(super) fn simplify_settings_bar(&self) -> Option<SettingsBarSource> {
        let draft = self.vector_simplify.as_ref()?;
        let loc = self.localization();
        let amount = self.simplify_setting()?;
        let (id, title) = (amount.id, amount.label.clone());
        let amount = ToolOption::Numeric(amount);
        let reset = self.option_reset_plan(&amount);
        let points = |left: String| {
            let mut args = crate::localization::FluentArgs::new();
            args.set("before", draft.points);
            args.set("after", left);
            loc.format(MessageId::COMMANDS_SIMPLIFY_POINTS, &args)
        };
        let widest = points(draft.points.to_string()).replace(|c: char| c.is_ascii_digit(), "0");
        let shown = points(draft.points_left.map_or_else(|| "…".into(), |left| left.to_string()));
        let finish = |action| UiAction::SimplifyPaths { id: draft.id, action };
        Some(SettingsBarSource {
            key: None,
            mode: BarMode::Trial,
            label: title.to_string(),
            items: vec![
                CanvasBarItem::plain(amount, title).with_setting(id, CanvasBarFace::ScalarName, CanvasBarRow::Bottom).with_reset_plan(reset),
                CanvasBarItem::plain(bar_choice_option("simplify-points", widest.into(), false, false, Vec::new()), shown.into())
                    .with_setting("simplify-points", CanvasBarFace::Caption, CanvasBarRow::Bottom),
            ],
            entries: Vec::new(),
            completion: trial_completion(loc, ["simplify-cancel", "simplify-apply"], [SimplifyPathsAction::Cancel, SimplifyPathsAction::Apply].map(finish), draft.points_left.is_some()),
            resettable: false,
        })
    }

    pub(super) fn text_bend_ways(&self) -> Option<Vec<ToolSetItem>> {
        let draft = self.text_shape.as_ref()?;
        Some([(MessageId::TEXT_FLOW_HORIZONTAL, "text-horizontal", false), (MessageId::TEXT_FLOW_VERTICAL, "text-vertical", true)]
            .map(|(name, icon, down)| bar_set_item(self.localization().text(name), icon, UiAction::TextShape { id: draft.id, action: TextShapeAction::Down { down } }, draft.bend.down == down, true, None)).into())
    }
    pub(super) fn text_shape_settings_bar(&self) -> Option<SettingsBarSource> {
        let draft = self.text_shape.as_ref()?;
        let loc = self.localization();
        let act = |action| UiAction::TextShape { id: draft.id, action };
        let choice = |label: MessageId, icon, action, selected| bar_set_item(loc.text(label), icon, act(action), selected, true, None);
        let (bend, bends) = (draft.bend, draft.bends());
        let modes = vec![
            ToolSetItem {
                enabled: bends, disabled_reason: (!bends).then(|| loc.text(MessageId::TEXT_PATH_BENDS_IT)),
                ..choice(MessageId::TEXT_BEND, "text-bend", TextShapeAction::Bend, draft.shaping == Shaping::Bend)
            },
            choice(MessageId::COMMAND_TRANSFORM_DISTORT, "distort", TextShapeAction::Distort, draft.shaping == Shaping::Distort),
        ];
        let label = loc.text(MessageId::TEXT_SHAPE);
        let mut items = vec![CanvasBarItem::plain(bar_choice_option("text-shape", label.clone(), true, false, modes), label.clone())
            .with_setting("text-shape", CanvasBarFace::ChoiceMode, CanvasBarRow::Bottom)];
        let reset = |id, label| bar_action_item(id, loc.text(label), "reset", act(TextShapeAction::Reset), draft.reshaped(), false);
        match draft.shaping {
            Shaping::Bend => {
                let styles = (1u8..).zip(BEND_STYLE_NAMES).map(|(style, name)| choice(name, "", TextShapeAction::Style { style }, bend.style == style));
                let label = loc.text(MessageId::TEXT_BEND_STYLE);
                items.push(CanvasBarItem::plain(bar_choice_option("text-bend-style", label.clone(), false, false, styles.collect()), label)
                    .with_setting("text-bend-style", CanvasBarFace::ChoiceWord, CanvasBarRow::Bottom));
                let amount = self.text_bend_setting()?;
                let (id, title) = (amount.id, amount.label.clone());
                let amount = ToolOption::Numeric(amount);
                let plan = self.option_reset_plan(&amount);
                items.push(CanvasBarItem::plain(amount, title).with_setting(id, CanvasBarFace::ScalarName, CanvasBarRow::Bottom).with_reset_plan(plan));
                items.push(reset("text-bend-reset", MessageId::TEXT_BEND_RESET));
            }
            Shaping::Distort => {
                let commands = [Some(("text-perspective", CommandId::TransformPerspective)), self.text_shape_guide().map(|_| ("text-snap", CommandId::SnapRulers))];
                items.extend(commands.into_iter().flatten().map(|(id, command)| {
                    let state = self.published_command(command).into_owned();
                    let (icon, label) = (state.resolved_icon(), state.label.clone());
                    CanvasBarItem { icon, icon_only: true, ..CanvasBarItem::plain(ToolOption::Action { state, checkable: true, menu: None }, label) }
                        .with_setting(id, CanvasBarFace::Toggle, CanvasBarRow::Bottom)
                }));
                items.push(reset("text-corners-reset", MessageId::TEXT_CORNERS_RESET));
            }
        }
        Some(SettingsBarSource {
            key: None,
            mode: BarMode::Trial,
            label: label.to_string(),
            items,
            entries: Vec::new(),
            completion: trial_completion(loc, ["text-shape-cancel", "text-shape-apply"], [TextShapeAction::Cancel, TextShapeAction::Apply].map(act), true),
            resettable: false,
        })
    }
}

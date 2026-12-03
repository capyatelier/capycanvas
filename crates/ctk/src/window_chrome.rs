use std::hash::{Hash, Hasher};

use accesskit::{Action, ActionRequest, Node, NodeId};

use crate::a11y::action_button;
use crate::dispatch::{DoubleClickTracker, EventResponse, PointerEvent, PointerPhase};
use crate::interaction::Interaction;
use crate::retained::SubtreeBuilder;
use crate::style::{IconNames, IconRole, StateStyle};
use crate::tree::{PaintCtx, Widget, paint_widget};
use ctk_scene::{Color, EffectId, Radii, Rect, ShapeKind, TransformId};

pub const FLOATING_WINDOW_CORNER_RADIUS: f32 = 15.0;
pub const WINDOW_CONTROL_SPACING: f32 = 3.0;
const WINDOW_DRAG_SLOP: f32 = 4.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TiledEdges {
    pub left: bool,
    pub right: bool,
    pub top: bool,
    pub bottom: bool,
}

impl TiledEdges {
    pub fn any(self) -> bool {
        self.left || self.right || self.top || self.bottom
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WindowCapabilities {
    pub window_menu: bool,
    pub maximize: bool,
    pub minimize: bool,
}

impl Default for WindowCapabilities {
    fn default() -> Self {
        Self {
            window_menu: true,
            maximize: true,
            minimize: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WindowControlButton {
    Minimize,
    Maximize,
    Close,
}

impl WindowControlButton {
    pub const ALL: [Self; 3] = [Self::Minimize, Self::Maximize, Self::Close];

    pub const fn index(self) -> usize {
        match self {
            Self::Minimize => 0,
            Self::Maximize => 1,
            Self::Close => 2,
        }
    }

    pub const fn command(self) -> WindowCommand {
        match self {
            Self::Minimize => WindowCommand::Minimize,
            Self::Maximize => WindowCommand::ToggleMaximize,
            Self::Close => WindowCommand::Close,
        }
    }

    pub const fn icon_role(self, maximized: bool) -> IconRole {
        match self {
            Self::Minimize => IconRole::WindowMinimize,
            Self::Maximize if maximized => IconRole::WindowRestore,
            Self::Maximize => IconRole::WindowMaximize,
            Self::Close => IconRole::WindowClose,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WindowCommand {
    Minimize,
    ToggleMaximize,
    Close,
    StartMove,
    ShowWindowMenu { position: [f32; 2] },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowControlLabels<S = String> {
    pub minimize: S,
    pub maximize: S,
    pub restore: S,
    pub close: S,
}

impl<S: AsRef<str>> WindowControlLabels<S> {
    pub fn label_for(&self, button: WindowControlButton, maximized: bool) -> &str {
        match button {
            WindowControlButton::Minimize => self.minimize.as_ref(),
            WindowControlButton::Maximize => {
                if maximized {
                    self.restore.as_ref()
                } else {
                    self.maximize.as_ref()
                }
            }
            WindowControlButton::Close => self.close.as_ref(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowChromeState {
    pub maximized: bool,
    pub fullscreen: bool,
    pub outer_corner_radius: f32,
    pub capabilities: WindowCapabilities,
}

impl Hash for WindowChromeState {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.maximized.hash(state);
        self.fullscreen.hash(state);
        self.outer_corner_radius.to_bits().hash(state);
        self.capabilities.hash(state);
    }
}

impl Default for WindowChromeState {
    fn default() -> Self {
        Self {
            maximized: false,
            fullscreen: false,
            outer_corner_radius: FLOATING_WINDOW_CORNER_RADIUS,
            capabilities: WindowCapabilities::default(),
        }
    }
}

impl WindowChromeState {
    pub fn from_flags(
        maximized: bool,
        fullscreen: bool,
        tiled: TiledEdges,
        capabilities: WindowCapabilities,
    ) -> Self {
        Self {
            maximized,
            fullscreen,
            outer_corner_radius: if maximized || fullscreen || tiled.any() {
                0.0
            } else {
                FLOATING_WINDOW_CORNER_RADIUS
            },
            capabilities,
        }
    }

    pub fn has_button(self, button: WindowControlButton) -> bool {
        if self.fullscreen {
            return false;
        }
        match button {
            WindowControlButton::Minimize => self.capabilities.minimize,
            WindowControlButton::Maximize => self.capabilities.maximize,
            WindowControlButton::Close => true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowControlMetrics {
    pub tile: f32,
    pub margin: f32,
    pub icon_size: f32,
    pub spacing: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowControlLayout {
    items: [(WindowControlButton, Rect); 3],
    len: usize,
}

impl WindowControlLayout {
    pub fn as_slice(&self) -> &[(WindowControlButton, Rect)] { &self.items[..self.len] }
}

impl WindowControlMetrics {
    fn visible_buttons(chrome: WindowChromeState) -> ([WindowControlButton; 3], usize) {
        let mut items = [WindowControlButton::Close; 3];
        if chrome.fullscreen { return (items, 0); }
        let mut len = 0;
        if chrome.capabilities.minimize { items[len] = WindowControlButton::Minimize; len += 1; }
        if chrome.capabilities.maximize { items[len] = WindowControlButton::Maximize; len += 1; }
        items[len] = WindowControlButton::Close;
        (items, len + 1)
    }

    fn total_width_for(self, count: usize) -> f32 {
        if count == 0 { 0.0 } else { count as f32 * self.tile + (count - 1) as f32 * self.spacing }
    }

    pub fn right_inset(self, chrome: WindowChromeState) -> f32 {
        let (_, count) = Self::visible_buttons(chrome);
        if count == 0 { 0.0 } else { self.total_width_for(count) + self.margin }
    }

    pub fn layout(self, viewport_width: f32, chrome: WindowChromeState) -> WindowControlLayout {
        let (visible, len) = Self::visible_buttons(chrome);
        let mut items = [(WindowControlButton::Close, Rect::ZERO); 3];
        if len == 0 { return WindowControlLayout { items, len: 0 }; }
        let group_x = viewport_width - self.total_width_for(len) - self.margin;
        let step = self.tile + self.spacing;
        for (idx, button) in visible.into_iter().take(len).enumerate() {
            items[idx] = (button, Rect::new(group_x + step * idx as f32, self.margin, self.tile, self.tile));
        }
        WindowControlLayout { items, len }
    }

    pub fn buttons(self, viewport_width: f32, chrome: WindowChromeState) -> Vec<(WindowControlButton, Rect)> {
        self.layout(viewport_width, chrome).as_slice().to_vec()
    }
}

pub fn resolve_window_control_states(mut interaction_of: impl FnMut(WindowControlButton) -> Interaction) -> [Interaction; 3] {
    WindowControlButton::ALL.map(|b| {
        let raw = interaction_of(b);
        if raw.contains(Interaction::PRESSED) && !raw.contains(Interaction::HOVER) { Interaction::NONE } else { raw }
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowControlA11yIds {
    pub minimize: NodeId,
    pub maximize: NodeId,
    pub close: NodeId,
}

impl WindowControlA11yIds {
    pub const fn id_for(self, button: WindowControlButton) -> NodeId {
        match button {
            WindowControlButton::Minimize => self.minimize,
            WindowControlButton::Maximize => self.maximize,
            WindowControlButton::Close => self.close,
        }
    }

    pub fn button_for(self, node: NodeId) -> Option<WindowControlButton> {
        WindowControlButton::ALL.into_iter().find(|&b| self.id_for(b) == node)
    }

    pub fn declare<S: AsRef<str>>(
        self, labels: &WindowControlLabels<S>, maximized: bool,
        mut rect_for: impl FnMut(WindowControlButton) -> Option<Rect>, mut push: impl FnMut(NodeId, Node),
    ) {
        for button in WindowControlButton::ALL {
            if let Some(rect) = rect_for(button) {
                push(self.id_for(button), action_button(labels.label_for(button, maximized), rect));
            }
        }
    }

    pub fn accessibility_action<Msg>(
        self, req: &ActionRequest, has_button: impl FnOnce(WindowControlButton) -> bool, make_msg: impl FnOnce(WindowCommand) -> Msg,
    ) -> Option<EventResponse<Msg>> {
        if req.action != Action::Click { return None; }
        let button = self.button_for(req.target_node)?;
        Some(if has_button(button) {
            EventResponse::consumed().with_msg(make_msg(button.command()))
        } else {
            EventResponse::default()
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowControlColors {
    pub fill: [f32; 4],
    pub border: [f32; 4],
    pub icon: [f32; 4],
}

fn alpha_over(base: [f32; 4], overlay_rgb: [f32; 4], overlay_alpha: f32) -> [f32; 4] {
    let oa = overlay_alpha.clamp(0.0, 1.0);
    let ba = base[3].clamp(0.0, 1.0);
    let out_a = oa + ba * (1.0 - oa);
    if out_a <= 1e-6 {
        return [0.0; 4];
    }
    let inv = 1.0 / out_a;
    [
        (overlay_rgb[0] * oa + base[0] * ba * (1.0 - oa)) * inv,
        (overlay_rgb[1] * oa + base[1] * ba * (1.0 - oa)) * inv,
        (overlay_rgb[2] * oa + base[2] * ba * (1.0 - oa)) * inv,
        out_a,
    ]
}

pub fn concentric_window_radii(
    rect: Rect,
    radii: Radii,
    viewport: [f32; 2],
    window_radius: f32,
) -> Radii {
    if window_radius <= 0.0 || rect.is_empty() {
        return radii;
    }
    let left = rect.x;
    let top = rect.y;
    let right = viewport[0] - rect.max_x();
    let bottom = viewport[1] - rect.max_y();
    let mut out = radii.0;
    let margins = [[left, top], [right, top], [right, bottom], [left, bottom]];
    for (corner, [dx, dy]) in out.iter_mut().zip(margins) {
        if dx >= 0.0 && dy >= 0.0 && dx < window_radius && dy < window_radius {
            *corner = (*corner).max(window_radius - dx.min(dy));
        }
    }
    Radii(out)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowControls<'a> {
    pub buttons: &'a [(WindowControlButton, Rect)],
    pub metrics: WindowControlMetrics,
    pub maximized: bool,
    pub states: [Interaction; 3],
    pub colors: WindowControlColors,
    pub icons: IconNames,
}

impl WindowControls<'_> {
    #[allow(clippy::too_many_arguments)]
    pub fn emit_into<T, O>(
        metrics: WindowControlMetrics, viewport_width: f32, chrome: WindowChromeState, states: [Interaction; 3],
        colors: WindowControlColors, icons: IconNames, effect: EffectId, emit_hits: bool, out: &mut SubtreeBuilder<T, O>,
        mut make_hit: impl FnMut(WindowControlButton) -> T,
    ) -> Rect {
        let layout = metrics.layout(viewport_width, chrome);
        let buttons = layout.as_slice();
        let mut controls = WindowControls { buttons, metrics, maximized: chrome.maximized, states, colors, icons };
        paint_widget(&mut controls, &mut out.list, &mut out.clips, TransformId::ROOT, None, effect);
        let mut bounds = Rect::ZERO;
        for &(button, rect) in buttons {
            bounds = if bounds.is_empty() { rect } else { bounds.union(rect) };
            out.content_damage_base.push(rect);
            if emit_hits { out.hits.push(rect, true, None, make_hit(button)); }
        }
        bounds
    }
}

impl Widget for WindowControls<'_> {
    fn paint(&mut self, ctx: &mut PaintCtx<'_>) {
        let disc_d = (self.metrics.tile * (2.0 / 3.0)).round();
        let fill_style = StateStyle {
            base: Color(self.colors.fill),
            hover: Some(Color(alpha_over(self.colors.fill, self.colors.icon, 0.10))),
            pressed: Some(Color(alpha_over(self.colors.fill, self.colors.icon, 0.16))),
            ..StateStyle::uniform(Color(self.colors.fill))
        };
        for &(button, rect) in self.buttons {
            let disc_rect = Rect::new(
                rect.x + (rect.width - disc_d) * 0.5,
                rect.y + (rect.height - disc_d) * 0.5,
                disc_d,
                disc_d,
            );
            let fill = *fill_style.resolve(self.states[button.index()]);
            let icon_name = self.icons.name(button.icon_role(self.maximized));
            ctx.declare(disc_rect)
                .shape(ShapeKind::Circle)
                .radii(Radii::uniform(disc_d * 0.5))
                .fill(fill)
                .border(Color(self.colors.border), 1.0)
                .icon(icon_name, Color(self.colors.icon), Some(self.metrics.icon_size))
                .finish();
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct WindowChromeInteraction {
    chrome: WindowChromeState,
    pending_move_origin: Option<[f32; 2]>,
    drag_click: DoubleClickTracker,
}

impl WindowChromeInteraction {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn chrome(&self) -> WindowChromeState {
        self.chrome
    }

    pub fn set_chrome(&mut self, chrome: WindowChromeState) -> bool {
        let changed = self.chrome.maximized != chrome.maximized
            || self.chrome.fullscreen != chrome.fullscreen
            || self.chrome.capabilities != chrome.capabilities
            || (self.chrome.outer_corner_radius - chrome.outer_corner_radius).abs() > 1e-3;
        if changed {
            self.chrome = chrome;
        }
        changed
    }

    pub fn clear_drag_click(&mut self) {
        self.drag_click.clear();
    }

    pub fn drag_region_down(&mut self, pos: [f32; 2], now_ns: u64) -> Option<WindowCommand> {
        if self.drag_click.record((), pos, now_ns) {
            self.pending_move_origin = None;
            (!self.chrome.fullscreen && self.chrome.capabilities.maximize)
                .then_some(WindowCommand::ToggleMaximize)
        } else {
            self.pending_move_origin = Some(pos);
            None
        }
    }

    pub fn drag_region_move(&mut self, pos: [f32; 2]) -> Option<Option<WindowCommand>> {
        let origin = self.pending_move_origin?;
        if (pos[0] - origin[0]).hypot(pos[1] - origin[1]) >= WINDOW_DRAG_SLOP {
            self.pending_move_origin = None;
            self.drag_click.clear();
            Some(Some(WindowCommand::StartMove))
        } else {
            Some(None)
        }
    }

    pub fn drag_region_up(&mut self) -> bool {
        self.pending_move_origin.take().is_some()
    }

    pub fn drag_region_secondary_click(&mut self, pos: [f32; 2]) -> Option<WindowCommand> {
        self.pending_move_origin = None;
        self.chrome
            .capabilities
            .window_menu
            .then_some(WindowCommand::ShowWindowMenu { position: pos })
    }

    pub fn cancel(&mut self) -> bool {
        self.pending_move_origin.take().is_some()
    }

    pub fn clear_pending_move(&mut self) {
        self.pending_move_origin = None;
    }

    pub fn handle_pointer<Msg>(
        &mut self, is_drag_region: bool, control: Option<WindowControlButton>,
        event: &PointerEvent, interaction: Interaction, make_msg: impl FnOnce(WindowCommand) -> Msg,
    ) -> Option<EventResponse<Msg>> {
        match event.phase {
            PointerPhase::Down if is_drag_region => Some(match self.drag_region_down(event.pos, event.now_ns) {
                Some(cmd) => EventResponse::consumed().with_msg(make_msg(cmd)),
                None => EventResponse::consumed().with_capture(),
            }),
            PointerPhase::Down if control.is_some() => {
                self.clear_pending_move();
                Some(EventResponse::consumed().with_capture().with_rebuild())
            }
            PointerPhase::Move if control.is_some() => Some(EventResponse::consumed()),
            PointerPhase::Move => self.drag_region_move(event.pos).map(|cmd| match cmd {
                Some(cmd) => EventResponse::consumed().with_release().with_msg(make_msg(cmd)),
                None => EventResponse::consumed(),
            }),
            PointerPhase::Up => if let Some(button) = control {
                let mut r = EventResponse::consumed().with_release().with_rebuild();
                if interaction.contains(Interaction::HOVER) { r.messages.push(make_msg(button.command())); }
                Some(r)
            } else {
                self.drag_region_up().then(|| EventResponse::consumed().with_release())
            },
            PointerPhase::Cancel | PointerPhase::Leave if control.is_some() => {
                Some(EventResponse::consumed().with_release().with_rebuild())
            }
            PointerPhase::Cancel | PointerPhase::Leave => {
                self.cancel().then(|| EventResponse::consumed().with_release())
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ctk_scene::{ClipTree, DisplayList, DrawCmd, EffectId, Size, TransformId};

    const SMALL_METRICS: WindowControlMetrics = WindowControlMetrics {
        tile: 36.0,
        margin: 6.0,
        icon_size: 16.0,
        spacing: WINDOW_CONTROL_SPACING,
    };

    #[test]
    fn chrome_state_matches_gtk_radius_floating_and_zero_when_maximized_tiled_or_fullscreen() {
        let caps = WindowCapabilities::default();
        assert_eq!(
            WindowChromeState::default().outer_corner_radius,
            FLOATING_WINDOW_CORNER_RADIUS
        );
        assert_eq!(
            WindowChromeState::from_flags(false, false, TiledEdges::default(), caps)
                .outer_corner_radius,
            15.0
        );
        assert_eq!(
            WindowChromeState::from_flags(true, false, TiledEdges::default(), caps)
                .outer_corner_radius,
            0.0
        );
        assert_eq!(
            WindowChromeState::from_flags(false, true, TiledEdges::default(), caps)
                .outer_corner_radius,
            0.0
        );
        assert_eq!(
            WindowChromeState::from_flags(
                false,
                false,
                TiledEdges {
                    left: true,
                    ..Default::default()
                },
                caps,
            )
            .outer_corner_radius,
            0.0
        );
    }

    #[test]
    fn window_control_buttons_align_right_and_honour_fullscreen_and_capabilities() {
        let floating = WindowChromeState::default();
        let btns = SMALL_METRICS.buttons(1200.0, floating);
        assert_eq!(btns.len(), 3);
        assert_eq!(btns[0].0, WindowControlButton::Minimize);
        assert_eq!(btns[1].0, WindowControlButton::Maximize);
        assert_eq!(btns[2].0, WindowControlButton::Close);
        assert_eq!(btns[2].1.max_x(), 1200.0 - 6.0);
        assert_eq!(btns[0].1.y, 6.0);
        assert_eq!(btns[1].1.x - btns[0].1.max_x(), WINDOW_CONTROL_SPACING);
        assert_eq!(btns[2].1.x - btns[1].1.max_x(), WINDOW_CONTROL_SPACING);
        assert_eq!(
            SMALL_METRICS.right_inset(floating),
            3.0 * 36.0 + 2.0 * WINDOW_CONTROL_SPACING + 6.0
        );

        let no_min = WindowChromeState::from_flags(
            false,
            false,
            TiledEdges::default(),
            WindowCapabilities {
                minimize: false,
                maximize: true,
                window_menu: true,
            },
        );
        let two_btns = SMALL_METRICS.buttons(1200.0, no_min);
        assert_eq!(two_btns.len(), 2);
        assert_eq!(two_btns[0].0, WindowControlButton::Maximize);
        assert_eq!(two_btns[1].0, WindowControlButton::Close);
        assert_eq!(two_btns[1].1.max_x(), 1200.0 - 6.0);
        assert_eq!(
            SMALL_METRICS.right_inset(no_min),
            2.0 * 36.0 + WINDOW_CONTROL_SPACING + 6.0
        );

        let fullscreen =
            WindowChromeState::from_flags(false, true, TiledEdges::default(), WindowCapabilities::default());
        assert!(SMALL_METRICS.buttons(1200.0, fullscreen).is_empty());
        assert_eq!(SMALL_METRICS.right_inset(fullscreen), 0.0);
    }

    #[test]
    fn control_labels_delegate_to_caller_supplied_strings() {
        let labels = WindowControlLabels {
            minimize: "min-localized",
            maximize: "max-localized",
            restore: "restore-localized",
            close: "close-localized",
        };
        assert_eq!(labels.label_for(WindowControlButton::Minimize, false), "min-localized");
        assert_eq!(labels.label_for(WindowControlButton::Maximize, false), "max-localized");
        assert_eq!(labels.label_for(WindowControlButton::Maximize, true), "restore-localized");
        assert_eq!(labels.label_for(WindowControlButton::Close, false), "close-localized");
    }

    #[test]
    fn paint_window_controls_renders_light_dark_hover_press_and_restore_icon() {
        let dark_colors = WindowControlColors {
            fill: [0.16, 0.16, 0.18, 0.72],
            border: [1.0, 1.0, 1.0, 0.10],
            icon: [0.95, 0.95, 0.96, 1.0],
        };
        let light_colors = WindowControlColors {
            fill: [0.94, 0.94, 0.96, 0.78],
            border: [0.0, 0.0, 0.0, 0.10],
            icon: [0.12, 0.12, 0.14, 1.0],
        };

        let paint = |chrome: WindowChromeState, states: [Interaction; 3], colors| {
            let buttons = SMALL_METRICS.buttons(1200.0, chrome);
            let mut list = DisplayList::new(Size::new(1200.0, 800.0), 1.0);
            let mut controls = WindowControls {
                buttons: &buttons,
                metrics: SMALL_METRICS,
                maximized: chrome.maximized,
                states,
                colors,
                icons: IconNames::GENERIC,
            };
            crate::paint_widget(&mut controls, &mut list, &mut ClipTree::new(), TransformId::ROOT, None, EffectId::ROOT);
            list
        };
        let dark_list = paint(
            WindowChromeState::default(),
            [Interaction::HOVER, Interaction::NONE, Interaction::PRESSED | Interaction::HOVER],
            dark_colors,
        );
        let light_list = paint(
            WindowChromeState::from_flags(true, false, TiledEdges::default(), WindowCapabilities::default()),
            [Interaction::NONE; 3],
            light_colors,
        );

        let dark_icons: Vec<&str> = dark_list
            .commands
            .iter()
            .filter_map(|cmd| match cmd {
                DrawCmd::Icon { name, .. } => Some(*name),
                _ => None,
            })
            .collect();
        assert_eq!(
            dark_icons,
            vec!["minimize", "maximize", "close"]
        );

        let light_icons: Vec<&str> = light_list
            .commands
            .iter()
            .filter_map(|cmd| match cmd {
                DrawCmd::Icon { name, .. } => Some(*name),
                _ => None,
            })
            .collect();
        assert_eq!(
            light_icons,
            vec!["minimize", "restore", "close"]
        );

        let dark_fills: Vec<[f32; 4]> = dark_list
            .commands
            .iter()
            .filter_map(|cmd| match cmd {
                DrawCmd::QuadSdf { fill, shape: ShapeKind::Circle, .. } => Some(*fill),
                _ => None,
            })
            .collect();
        assert_eq!(dark_fills.len(), 3);
        assert_ne!(dark_fills[0], dark_fills[1]);
        assert_ne!(dark_fills[2], dark_fills[0]);
        assert_eq!(dark_fills[1], dark_colors.fill);

        let light_fills: Vec<[f32; 4]> = light_list
            .commands
            .iter()
            .filter_map(|cmd| match cmd {
                DrawCmd::QuadSdf { fill, shape: ShapeKind::Circle, .. } => Some(*fill),
                _ => None,
            })
            .collect();
        assert_ne!(dark_fills[1], light_fills[1]);
    }

    #[test]
    fn interaction_handles_drag_double_click_right_click_capabilities_and_button_cancel() {
        let mut chrome = WindowChromeInteraction::new();

        assert_eq!(chrome.drag_region_down([400.0, 20.0], 1_000_000), None);
        assert_eq!(chrome.drag_region_move([402.0, 20.0]), Some(None));
        assert_eq!(
            chrome.drag_region_move([406.0, 20.0]),
            Some(Some(WindowCommand::StartMove))
        );
        assert!(!chrome.drag_region_up());

        assert_eq!(chrome.drag_region_down([400.0, 20.0], 10_000_000), None);
        assert!(chrome.drag_region_up());
        assert_eq!(
            chrome.drag_region_down([401.0, 21.0], 120_000_000),
            Some(WindowCommand::ToggleMaximize)
        );

        assert_eq!(
            chrome.drag_region_secondary_click([420.0, 18.0]),
            Some(WindowCommand::ShowWindowMenu {
                position: [420.0, 18.0]
            })
        );

        chrome.set_chrome(WindowChromeState::from_flags(
            false,
            false,
            TiledEdges::default(),
            WindowCapabilities {
                window_menu: false,
                maximize: false,
                minimize: false,
            },
        ));
        assert_eq!(chrome.drag_region_secondary_click([420.0, 18.0]), None);
        assert_eq!(chrome.drag_region_down([400.0, 20.0], 500_000_000), None);
        assert!(chrome.drag_region_up());
        assert_eq!(chrome.drag_region_down([400.0, 20.0], 600_000_000), None);
        assert_eq!(chrome.drag_region_down([400.0, 20.0], 1_000_000_000), None);
        assert!(chrome.cancel());
        assert!(!chrome.cancel());
    }

    #[test]
    fn concentric_window_radii_matches_outer_window_corners() {
        let base = Radii::uniform(12.0);
        let inset_rect = Rect::new(2.0, 2.0, 200.0, 200.0);
        let adjusted = concentric_window_radii(inset_rect, base, [1200.0, 800.0], 15.0);
        assert_eq!(adjusted.0, [13.0, 12.0, 12.0, 12.0]);

        let flush_rect = Rect::new(0.0, 0.0, 200.0, 200.0);
        let flush = concentric_window_radii(flush_rect, base, [1200.0, 800.0], 15.0);
        assert_eq!(flush.0, [15.0, 12.0, 12.0, 12.0]);

        let bottom_right_rect = Rect::new(1000.0, 600.0, 200.0, 200.0);
        let bottom_right = concentric_window_radii(bottom_right_rect, base, [1200.0, 800.0], 15.0);
        assert_eq!(bottom_right.0, [12.0, 12.0, 15.0, 12.0]);

        let square = concentric_window_radii(flush_rect, base, [1200.0, 800.0], 0.0);
        assert_eq!(square, base);
    }

    #[test]
    fn window_control_helpers_emit_a11y_states_and_pointer_commands() {
        use crate::dispatch::{CaptureAction, MouseButton, PointerSource};

        let states = resolve_window_control_states(|b| match b {
            WindowControlButton::Minimize => Interaction::PRESSED,
            WindowControlButton::Maximize => Interaction::HOVER,
            WindowControlButton::Close => Interaction::PRESSED | Interaction::HOVER,
        });
        assert_eq!(states[0], Interaction::NONE);
        assert_eq!(states[1], Interaction::HOVER);
        assert_eq!(states[2], Interaction::PRESSED | Interaction::HOVER);

        let mut out: SubtreeBuilder<WindowControlButton, ()> = SubtreeBuilder::new([1200.0, 800.0], 1.0, true);
        let bounds = WindowControls::emit_into(
            SMALL_METRICS,
            1200.0,
            WindowChromeState::default(),
            states,
            WindowControlColors { fill: [0.2; 4], border: [0.4; 4], icon: [1.0; 4] },
            IconNames::GENERIC,
            EffectId::ROOT,
            true,
            &mut out,
            |b| b,
        );
        assert!(!bounds.is_empty());
        assert_eq!(out.content_damage_base.len(), 3);
        assert_eq!(out.hits.iter().count(), 3);

        let ids = WindowControlA11yIds { minimize: NodeId(1), maximize: NodeId(2), close: NodeId(3) };
        let labels = WindowControlLabels { minimize: "Min", maximize: "Max", restore: "Restore", close: "Close" };
        let mut declared = Vec::new();
        ids.declare(&labels, true, |b| out.hits.iter().find_map(|(r, t)| (*t == b).then_some(*r)), |id, n| declared.push((id, n)));
        assert_eq!(declared.len(), 3);
        assert_eq!(declared[1].1.label(), Some("Restore"));

        let req = ActionRequest { action: Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: NodeId(3), data: None };
        let resp = ids.accessibility_action(&req, |_| true, |c| c).expect("close click");
        assert_eq!(resp.messages, vec![WindowCommand::Close]);

        let mut chrome = WindowChromeInteraction::new();
        let ev = |phase, pos| PointerEvent {
            source: PointerSource::Mouse { button: MouseButton::Primary },
            phase,
            pos,
            viewport: [1200.0, 800.0],
            now_ns: 1_000,
        };
        let down = chrome.handle_pointer(false, Some(WindowControlButton::Close), &ev(PointerPhase::Down, [1180.0, 20.0]), Interaction::HOVER, |c| c).unwrap();
        assert_eq!(down.capture, CaptureAction::Request);
        let up = chrome.handle_pointer(false, Some(WindowControlButton::Close), &ev(PointerPhase::Up, [1180.0, 20.0]), Interaction::HOVER, |c| c).unwrap();
        assert_eq!(up.capture, CaptureAction::Release);
        assert_eq!(up.messages, vec![WindowCommand::Close]);
    }
}

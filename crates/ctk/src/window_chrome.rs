use crate::dispatch::{DEFAULT_DOUBLE_CLICK_DIST, DEFAULT_DOUBLE_CLICK_NS};
use ctk_scene::{DisplayList, DrawCmd, EffectId, Radii, Rect, ShapeKind, TransformId};

pub const FLOATING_WINDOW_CORNER_RADIUS: f32 = 15.0;
pub const WINDOW_CONTROL_SPACING: f32 = 3.0;
const WINDOW_DRAG_SLOP: f32 = 4.0;
const DOUBLE_CLICK_NS: u64 = DEFAULT_DOUBLE_CLICK_NS;
const DOUBLE_CLICK_DIST: f32 = DEFAULT_DOUBLE_CLICK_DIST;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowControlMetrics {
    pub tile: f32,
    pub margin: f32,
    pub icon_size: f32,
    pub spacing: f32,
}

impl WindowControlMetrics {
    fn visible_buttons(chrome: WindowChromeState) -> Vec<WindowControlButton> {
        if chrome.fullscreen {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(3);
        if chrome.capabilities.minimize {
            out.push(WindowControlButton::Minimize);
        }
        if chrome.capabilities.maximize {
            out.push(WindowControlButton::Maximize);
        }
        out.push(WindowControlButton::Close);
        out
    }

    fn total_width_for(self, count: usize) -> f32 {
        if count == 0 {
            0.0
        } else {
            count as f32 * self.tile + (count - 1) as f32 * self.spacing
        }
    }

    pub fn right_inset(self, chrome: WindowChromeState) -> f32 {
        let count = Self::visible_buttons(chrome).len();
        if count == 0 {
            0.0
        } else {
            self.total_width_for(count) + self.margin
        }
    }

    pub fn buttons(
        self,
        viewport_width: f32,
        chrome: WindowChromeState,
    ) -> Vec<(WindowControlButton, Rect)> {
        let visible = Self::visible_buttons(chrome);
        if visible.is_empty() {
            return Vec::new();
        }
        let total_w = self.total_width_for(visible.len());
        let group_x = viewport_width - total_w - self.margin;
        let group_y = self.margin;
        let step = self.tile + self.spacing;
        visible
            .into_iter()
            .enumerate()
            .map(|(idx, button)| {
                (
                    button,
                    Rect::new(group_x + step * idx as f32, group_y, self.tile, self.tile),
                )
            })
            .collect()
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
pub struct WindowControlsProps {
    pub metrics: WindowControlMetrics,
    pub viewport_width: f32,
    pub chrome: WindowChromeState,
    pub hovered: Option<WindowControlButton>,
    pub pressed: Option<WindowControlButton>,
    pub colors: WindowControlColors,
    pub effect: EffectId,
}

impl WindowControlsProps {
    pub fn paint(&self, list: &mut DisplayList) -> Vec<(WindowControlButton, Rect)> {
        let disc_d = (self.metrics.tile * (2.0 / 3.0)).round();
        let buttons = self.metrics.buttons(self.viewport_width, self.chrome);
        for &(button, rect) in &buttons {
            let disc_rect = Rect::new(
                rect.x + (rect.width - disc_d) * 0.5,
                rect.y + (rect.height - disc_d) * 0.5,
                disc_d,
                disc_d,
            );
            let fill = if self.pressed == Some(button) {
                alpha_over(self.colors.fill, self.colors.icon, 0.16)
            } else if self.hovered == Some(button) {
                alpha_over(self.colors.fill, self.colors.icon, 0.10)
            } else {
                self.colors.fill
            };
            list.push(DrawCmd::QuadSdf {
                rect: disc_rect,
                radii: Radii::uniform(disc_d * 0.5),
                shape: ShapeKind::Circle,
                fill,
                border_color: self.colors.border,
                border_width: 1.0,
                transform: TransformId::ROOT,
                clip: None,
                effect: self.effect,
            });
            let icon_name = match button {
                WindowControlButton::Minimize => "window-minimize",
                WindowControlButton::Maximize => {
                    if self.chrome.maximized {
                        "window-restore"
                    } else {
                        "window-maximize"
                    }
                }
                WindowControlButton::Close => "window-close",
            };
            list.push(DrawCmd::Icon {
                rect: Rect::new(
                    disc_rect.x + (disc_rect.width - self.metrics.icon_size) * 0.5,
                    disc_rect.y + (disc_rect.height - self.metrics.icon_size) * 0.5,
                    self.metrics.icon_size,
                    self.metrics.icon_size,
                ),
                name: icon_name,
                tint: self.colors.icon,
                transform: TransformId::ROOT,
                clip: None,
                effect: self.effect,
            });
        }
        buttons
    }
}

#[derive(Clone, Debug, Default)]
pub struct WindowChromeInteraction {
    chrome: WindowChromeState,
    hovered: Option<WindowControlButton>,
    pressed: Option<WindowControlButton>,
    pending_move_origin: Option<[f32; 2]>,
    last_drag_click: Option<([f32; 2], u64)>,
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
            let visible = WindowControlMetrics::visible_buttons(chrome);
            if let Some(h) = self.hovered && !visible.contains(&h) {
                self.hovered = None;
            }
            if let Some(p) = self.pressed && !visible.contains(&p) {
                self.pressed = None;
            }
        }
        changed
    }

    pub fn hovered_button(&self) -> Option<WindowControlButton> {
        self.hovered
    }

    pub fn active_pressed_button(&self) -> Option<WindowControlButton> {
        self.pressed.filter(|&btn| self.hovered == Some(btn))
    }

    pub fn clear_drag_click(&mut self) {
        self.last_drag_click = None;
    }

    pub fn hover(&mut self, button: Option<WindowControlButton>) -> bool {
        if self.hovered != button {
            self.hovered = button;
            true
        } else {
            false
        }
    }

    pub fn button_down(&mut self, button: WindowControlButton) -> bool {
        self.last_drag_click = None;
        self.pending_move_origin = None;
        self.pressed = Some(button);
        self.hovered = Some(button);
        true
    }

    pub fn button_move(&mut self, over_button: Option<WindowControlButton>) -> Option<bool> {
        let pressed = self.pressed?;
        let next_hover = (over_button == Some(pressed)).then_some(pressed);
        let changed = next_hover != self.hovered;
        self.hovered = next_hover;
        Some(changed)
    }

    pub fn button_up(
        &mut self,
        over_button: Option<WindowControlButton>,
    ) -> Option<Option<WindowCommand>> {
        let pressed = self.pressed.take()?;
        let over = over_button == Some(pressed);
        self.hovered = over.then_some(pressed);
        Some(over.then(|| Self::command_for_button(pressed)))
    }

    pub fn drag_region_down(&mut self, pos: [f32; 2], now_ns: u64) -> Option<WindowCommand> {
        let is_double = self.last_drag_click.is_some_and(|(prev_pos, prev_ns)| {
            now_ns.saturating_sub(prev_ns) <= DOUBLE_CLICK_NS
                && (pos[0] - prev_pos[0]).hypot(pos[1] - prev_pos[1]) <= DOUBLE_CLICK_DIST
        });
        if is_double {
            self.last_drag_click = None;
            self.pending_move_origin = None;
            (!self.chrome.fullscreen && self.chrome.capabilities.maximize)
                .then_some(WindowCommand::ToggleMaximize)
        } else {
            self.last_drag_click = Some((pos, now_ns));
            self.pending_move_origin = Some(pos);
            None
        }
    }

    pub fn drag_region_move(&mut self, pos: [f32; 2]) -> Option<Option<WindowCommand>> {
        let origin = self.pending_move_origin?;
        if (pos[0] - origin[0]).hypot(pos[1] - origin[1]) >= WINDOW_DRAG_SLOP {
            self.pending_move_origin = None;
            self.last_drag_click = None;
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

    pub fn cancel(&mut self) -> (bool, bool) {
        if self.pending_move_origin.take().is_some() {
            return (true, false);
        }
        if self.pressed.take().is_some() {
            return (true, true);
        }
        (false, false)
    }

    pub fn clear_pending_move(&mut self) {
        self.pending_move_origin = None;
    }

    fn command_for_button(button: WindowControlButton) -> WindowCommand {
        match button {
            WindowControlButton::Minimize => WindowCommand::Minimize,
            WindowControlButton::Maximize => WindowCommand::ToggleMaximize,
            WindowControlButton::Close => WindowCommand::Close,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ctk_scene::Size;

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

        let mut dark_list = DisplayList::new(Size::new(1200.0, 800.0), 1.0);
        WindowControlsProps {
            metrics: SMALL_METRICS,
            viewport_width: 1200.0,
            chrome: WindowChromeState::default(),
            hovered: Some(WindowControlButton::Minimize),
            pressed: Some(WindowControlButton::Close),
            colors: dark_colors,
            effect: EffectId::ROOT,
        }
        .paint(&mut dark_list);

        let mut light_list = DisplayList::new(Size::new(1200.0, 800.0), 1.0);
        WindowControlsProps {
            metrics: SMALL_METRICS,
            viewport_width: 1200.0,
            chrome: WindowChromeState::from_flags(
                true,
                false,
                TiledEdges::default(),
                WindowCapabilities::default(),
            ),
            hovered: None,
            pressed: None,
            colors: light_colors,
            effect: EffectId::ROOT,
        }
        .paint(&mut light_list);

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
            vec!["window-minimize", "window-maximize", "window-close"]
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
            vec!["window-minimize", "window-restore", "window-close"]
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

        chrome.set_chrome(WindowChromeState::default());
        assert!(chrome.button_down(WindowControlButton::Close));
        assert_eq!(chrome.button_move(None), Some(true));
        assert_eq!(chrome.active_pressed_button(), None);
        assert_eq!(chrome.button_up(None), Some(None));

        assert!(chrome.button_down(WindowControlButton::Close));
        assert_eq!(
            chrome.button_up(Some(WindowControlButton::Close)),
            Some(Some(WindowCommand::Close))
        );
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
}

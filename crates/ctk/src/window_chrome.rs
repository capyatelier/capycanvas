use std::hash::{Hash, Hasher};

use crate::coords::DisplayDensity;
use crate::dispatch::{DoubleClickPolicy, PointerEvent, PointerPhase};
use crate::interaction::Interaction;
use crate::paint::PaintCtx;
use crate::style::WindowControlsCatalog;
use crate::tree::hash_key;
use crate::update::{PressGrant, Update};
use ctk_scene::{Radii, Rect};

pub const FLOATING_WINDOW_CORNER_RADIUS: f32 = 15.0;
pub const CAPTION_BUTTON_WIDTH: f32 = 46.0;
pub const BREEZE_WINDOW_CORNER_RADIUS: f32 = 5.0;
const BREEZE_BUTTON_PITCH: f32 = 24.0;
pub const CAPTION_BUTTON_MAX_HEIGHT: f32 = 48.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WindowControlShape {
    #[default]
    Disc,
    Caption,
    Breeze,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowConventions {
    pub corner_radius: f32,
    pub controls: WindowControlShape,
    pub outline: bool,
}

impl Default for WindowConventions {
    fn default() -> Self { Self { corner_radius: FLOATING_WINDOW_CORNER_RADIUS, controls: WindowControlShape::Disc, outline: false } }
}
pub const WINDOW_CONTROL_SPACING: f32 = 3.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TiledEdges { pub left: bool, pub right: bool, pub top: bool, pub bottom: bool }

impl TiledEdges {
    pub fn any(self) -> bool { self.left || self.right || self.top || self.bottom }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WindowCapabilities { pub window_menu: bool, pub maximize: bool, pub minimize: bool, pub close: bool }

impl Default for WindowCapabilities {
    fn default() -> Self { Self { window_menu: true, maximize: true, minimize: true, close: true } }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WindowControlButton { Minimize, Maximize, Close }

impl WindowControlButton {
    pub const ALL: [Self; 3] = [Self::Minimize, Self::Maximize, Self::Close];

    pub const fn index(self) -> usize {
        match self { Self::Minimize => 0, Self::Maximize => 1, Self::Close => 2 }
    }

    pub const fn command(self) -> WindowCommand {
        match self {
            Self::Minimize => WindowCommand::Minimize,
            Self::Maximize => WindowCommand::ToggleMaximize,
            Self::Close => WindowCommand::Close,
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum WindowCommand {
    Minimize,
    ToggleMaximize,
    Close,
    StartMove(PressGrant),
    ShowWindowMenu { position: [f32; 2] },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowControlLabels<S = String> {
    pub minimize: S, pub maximize: S, pub restore: S, pub close: S,
}

impl<S: AsRef<str>> WindowControlLabels<S> {
    pub fn label_for(&self, button: WindowControlButton, maximized: bool) -> &str {
        match button {
            WindowControlButton::Minimize => self.minimize.as_ref(),
            WindowControlButton::Maximize => {
                if maximized { self.restore.as_ref() } else { self.maximize.as_ref() }
            }
            WindowControlButton::Close => self.close.as_ref(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EdgeInsets { pub top: f32, pub right: f32, pub bottom: f32, pub left: f32 }

impl Hash for EdgeInsets {
    fn hash<H: Hasher>(&self, state: &mut H) {
        [self.top, self.right, self.bottom, self.left].map(f32::to_bits).hash(state);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CornerRadii { pub top_left: f32, pub top_right: f32, pub bottom_right: f32, pub bottom_left: f32 }

impl CornerRadii {
    pub const fn to_array(self) -> [f32; 4] { [self.top_left, self.top_right, self.bottom_right, self.bottom_left] }
}

impl Hash for CornerRadii {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.to_array().map(f32::to_bits).hash(state);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WindowInsets {
    pub safe_area: EdgeInsets,
    pub titlebar_controls: EdgeInsets,
    pub cutout: EdgeInsets,
    pub system_bars: EdgeInsets,
    pub keyboard: EdgeInsets,
    pub system_gestures: EdgeInsets,
    pub corners: CornerRadii,
    pub system_bars_visible: bool,
    pub status_bar_top: f32,
}

impl Hash for WindowInsets {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.safe_area.hash(state);
        self.titlebar_controls.hash(state);
        self.cutout.hash(state);
        self.system_bars.hash(state);
        self.keyboard.hash(state);
        self.system_gestures.hash(state);
        self.corners.hash(state);
        self.system_bars_visible.hash(state);
        self.status_bar_top.to_bits().hash(state);
    }
}

impl WindowInsets {
    pub fn header_clearance(self) -> EdgeInsets {
        EdgeInsets {
            top: self.safe_area.top.max(self.titlebar_controls.top),
            right: self.safe_area.right.max(self.titlebar_controls.right),
            bottom: self.safe_area.bottom.max(self.titlebar_controls.bottom),
            left: self.safe_area.left.max(self.titlebar_controls.left),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowChromeState {
    pub maximized: bool,
    pub fullscreen: bool,
    pub outer_corner_radius: f32,
    pub capabilities: WindowCapabilities,
    pub double_click: DoubleClickPolicy,
    pub display_density: DisplayDensity,
    pub insets: WindowInsets,
    pub rtl: bool,
    pub control_shape: WindowControlShape,
    pub outline: bool,
}

impl Hash for WindowChromeState {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.maximized.hash(state);
        self.fullscreen.hash(state);
        self.outer_corner_radius.to_bits().hash(state);
        self.capabilities.hash(state);
        self.insets.hash(state);
        self.rtl.hash(state);
        self.control_shape.hash(state);
        self.outline.hash(state);
    }
}

impl Default for WindowChromeState {
    fn default() -> Self {
        Self {
            maximized: false, fullscreen: false,
            outer_corner_radius: FLOATING_WINDOW_CORNER_RADIUS,
            capabilities: WindowCapabilities::default(),
            double_click: DoubleClickPolicy::default(),
            display_density: DisplayDensity::DEFAULT,
            insets: WindowInsets::default(),
            rtl: false,
            control_shape: WindowControlShape::Disc,
            outline: false,
        }
    }
}

impl WindowChromeState {
    pub fn from_flags(
        maximized: bool, fullscreen: bool, tiled: TiledEdges, capabilities: WindowCapabilities,
    ) -> Self {
        let outer_corner_radius = if maximized || fullscreen || tiled.any() {
            0.0
        } else {
            FLOATING_WINDOW_CORNER_RADIUS
        };
        Self {
            maximized, fullscreen, outer_corner_radius, capabilities,
            double_click: DoubleClickPolicy::default(),
            display_density: DisplayDensity::DEFAULT,
            insets: WindowInsets::default(),
            rtl: false, control_shape: WindowControlShape::Disc, outline: false,
        }
    }

    pub fn with_conventions(self, conventions: WindowConventions) -> Self {
        let outer_corner_radius = if self.outer_corner_radius > 0.0 { conventions.corner_radius } else { 0.0 };
        let outline = conventions.outline && self.outer_corner_radius > 0.0;
        Self { outer_corner_radius, control_shape: conventions.controls, outline, ..self }
    }

    pub fn with_double_click(self, double_click: DoubleClickPolicy) -> Self {
        Self { double_click, ..self }
    }

    pub const fn with_display_density(self, display_density: DisplayDensity) -> Self {
        Self { display_density, ..self }
    }

    pub const fn with_insets(self, insets: WindowInsets) -> Self {
        Self { insets, ..self }
    }

    pub const fn with_rtl(self, rtl: bool) -> Self {
        Self { rtl, ..self }
    }

    pub fn has_button(self, button: WindowControlButton) -> bool {
        if self.fullscreen { return false; }
        match button {
            WindowControlButton::Minimize => self.capabilities.minimize,
            WindowControlButton::Maximize => self.capabilities.maximize,
            WindowControlButton::Close => self.capabilities.close,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WindowControlOrder {
    groups: [[Option<WindowControlButton>; 3]; 2],
}

impl WindowControlOrder {
    pub const RIGHT: Self = Self { groups: [
        [None; 3],
        [Some(WindowControlButton::Minimize), Some(WindowControlButton::Maximize), Some(WindowControlButton::Close)],
    ] };
    pub const LEFT: Self = Self { groups: [
        [Some(WindowControlButton::Close), Some(WindowControlButton::Minimize), Some(WindowControlButton::Maximize)],
        [None; 3],
    ] };

    pub fn from_decoration_layout(layout: &str) -> Option<Self> {
        let (left, right) = if layout.trim().is_empty() { ("", "") } else { layout.split_once(':')? };
        if right.contains(':') { return None; }
        let mut groups = [[None; 3]; 2];
        let mut seen = [false; 3];
        for (group, text) in groups.iter_mut().zip([left, right]) {
            let mut index = 0;
            for token in text.split(',').map(str::trim) {
                let button = match token {
                    "minimize" => WindowControlButton::Minimize,
                    "maximize" => WindowControlButton::Maximize,
                    "close" => WindowControlButton::Close,
                    _ => continue,
                };
                if std::mem::replace(&mut seen[button.index()], true) { continue; }
                group[index] = Some(button);
                index += 1;
            }
        }
        Some(Self { groups })
    }
}

impl WindowControlOrder {
    pub fn side(self, side: usize, chrome: WindowChromeState) -> impl Iterator<Item = WindowControlButton> + Clone {
        self.groups.get(side).copied().unwrap_or_default().into_iter().flatten().filter(move |button| chrome.has_button(*button))
    }

    pub fn side_counts(self, chrome: WindowChromeState) -> [usize; 2] {
        [0, 1].map(|side| self.side(side, chrome).count())
    }
}

impl Default for WindowControlOrder {
    fn default() -> Self { Self::RIGHT }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowControlMetrics {
    pub tile: f32, pub margin: f32, pub spacing: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowControlLayout { items: [(WindowControlButton, Rect); 3], len: usize }

impl WindowControlLayout {
    pub fn as_slice(&self) -> &[(WindowControlButton, Rect)] { &self.items[..self.len] }
}

impl WindowControlMetrics {
    fn placement(self, chrome: WindowChromeState) -> (f32, f32, [f32; 2]) {
        match chrome.control_shape {
            WindowControlShape::Disc => (self.margin, self.spacing, [self.tile; 2]),
            WindowControlShape::Caption => (0.0, 0.0, [CAPTION_BUTTON_WIDTH, (self.tile + 2.0 * self.margin).min(CAPTION_BUTTON_MAX_HEIGHT)]),
            WindowControlShape::Breeze => (self.margin, 0.0, [BREEZE_BUTTON_PITCH, self.tile]),
        }
    }

    fn total_width_for(self, count: usize, chrome: WindowChromeState) -> f32 {
        let (_, spacing, [width, _]) = self.placement(chrome);
        if count == 0 { 0.0 } else { count as f32 * width + (count - 1) as f32 * spacing }
    }

    pub fn button_size(self, chrome: WindowChromeState) -> [f32; 2] {
        self.placement(chrome).2
    }

    pub fn button_spacing(self, chrome: WindowChromeState) -> f32 {
        self.placement(chrome).1
    }

    pub fn side_width(self, count: usize, chrome: WindowChromeState) -> f32 {
        self.total_width_for(count, chrome)
    }

    pub fn side_widths(self, chrome: WindowChromeState, order: WindowControlOrder) -> [f32; 2] {
        order.side_counts(chrome).map(|count| self.total_width_for(count, chrome))
    }

    pub fn layout_side_in(
        self,
        side: usize,
        rect: Rect,
        chrome: WindowChromeState,
        order: WindowControlOrder,
    ) -> WindowControlLayout {
        let mut items = [(WindowControlButton::Close, Rect::ZERO); 3];
        let mut len = 0;
        let (_, spacing, [width, height]) = self.placement(chrome);
        let buttons = order.side(side, chrome);
        let count = buttons.clone().count();
        if count == 0 || rect.is_empty() {
            return WindowControlLayout { items, len };
        }
        let span = self.total_width_for(count, chrome);
        let x0 = rect.x + (rect.width - span) * 0.5;
        let h = if chrome.control_shape == WindowControlShape::Caption {
            rect.height
        } else {
            height.min(rect.height)
        };
        let y = rect.y + (rect.height - h) * 0.5;
        for (index, button) in buttons.enumerate() {
            items[len] = (button, Rect::new(x0 + (width + spacing) * index as f32, y, width, h));
            len += 1;
        }
        WindowControlLayout { items, len }
    }

    pub fn right_inset(self, chrome: WindowChromeState) -> f32 {
        self.insets_for(chrome, WindowControlOrder::RIGHT)[1]
    }

    pub fn insets_for(self, chrome: WindowChromeState, order: WindowControlOrder) -> [f32; 2] {
        order.groups.map(|buttons| {
            let count = buttons.into_iter().flatten().filter(|button| chrome.has_button(*button)).count();
            if count == 0 { 0.0 } else { self.total_width_for(count, chrome) + self.placement(chrome).0 }
        })
    }

    pub fn layout(self, viewport_width: f32, chrome: WindowChromeState) -> WindowControlLayout {
        self.layout_ordered(viewport_width, chrome, WindowControlOrder::RIGHT)
    }

    pub fn layout_ordered(
        self,
        viewport_width: f32,
        chrome: WindowChromeState,
        order: WindowControlOrder,
    ) -> WindowControlLayout {
        let mut items = [(WindowControlButton::Close, Rect::ZERO); 3];
        let mut len = 0;
        let (margin, spacing, [width, height]) = self.placement(chrome);
        for (side, group) in order.groups.into_iter().enumerate() {
            let buttons = group.into_iter().flatten().filter(|button| chrome.has_button(*button));
            let count = buttons.clone().count();
            let x = if side == 0 { margin } else { viewport_width - self.total_width_for(count, chrome) - margin };
            for (index, button) in buttons.enumerate() {
                let rect = Rect::new(x + (width + spacing) * index as f32, margin, width, height);
                items[len] = (button, rect);
                len += 1;
            }
        }
        WindowControlLayout { items, len }
    }

    pub fn buttons(
        self, viewport_width: f32, chrome: WindowChromeState,
    ) -> Vec<(WindowControlButton, Rect)> {
        self.layout(viewport_width, chrome).as_slice().to_vec()
    }
}

fn window_control_interaction(raw: Interaction) -> Interaction {
    raw.with(Interaction::PRESSED, raw.is_pressed() && raw.is_hovered())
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
pub struct WindowControls<C> {
    pub class_standard: C,
    pub class_close: C,
    pub metrics: WindowControlMetrics,
    pub viewport_width: f32,
    pub chrome: WindowChromeState,
}

impl<C: Copy> WindowControls<C> {
    pub fn paint<T, O, Th: WindowControlsCatalog<Class = C>>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
        states: [Interaction; 3], emit_hits: bool,
        mut make_hit: impl FnMut(WindowControlButton) -> T,
    ) -> Rect {
        self.paint_ordered(ctx, theme, WindowControlOrder::RIGHT, |ctx, button, rect| {
            if emit_hits { ctx.hit_unconditional(rect, make_hit(button)); }
            states[button.index()]
        })
    }

    pub fn paint_ordered<T, O, Th: WindowControlsCatalog<Class = C>>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
        order: WindowControlOrder,
        mut bind: impl FnMut(&mut PaintCtx<'_, T, O>, WindowControlButton, Rect) -> Interaction,
    ) -> Rect {
        let layout = self.metrics.layout_ordered(self.viewport_width, self.chrome, order);
        let mut bounds = Rect::ZERO;
        for &(button, rect) in layout.as_slice() {
            let state = bind(ctx, button, rect);
            if button == WindowControlButton::Maximize {
                ctx.mark_window_part(rect, ctk_scene::WindowPart::Maximize);
            }
            self.paint_button(ctx, theme, button, rect, state);
            bounds = if bounds.is_empty() { rect } else { bounds.union(rect) };
        }
        bounds
    }

    pub fn paint_button<T, O, Th: WindowControlsCatalog<Class = C>>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
        button: WindowControlButton,
        rect: Rect,
        state: Interaction,
    ) {
        let class = if button == WindowControlButton::Close {
            self.class_close
        } else {
            self.class_standard
        };
        let state = window_control_interaction(state);
        let style = theme.window_controls_style(class, button, self.chrome.control_shape, ctx.tone, state);
        ctx.set_transition_key(hash_key((0x5743_u32, button.index())), state);
        let disc_fill = ctx.transition_fill(style.disc_fill, style.transition);
        let captions = self.chrome.control_shape == WindowControlShape::Caption;
        let disc_rect = if captions { rect } else { style.disc(rect) };
        let icon_name = match button {
            WindowControlButton::Minimize => style.minimize_icon,
            WindowControlButton::Maximize if self.chrome.maximized => style.restore_icon,
            WindowControlButton::Maximize => style.maximize_icon,
            WindowControlButton::Close => style.close_icon,
        };
        let disc = ctx.declare(disc_rect);
        if captions { disc } else { disc.circle() }
            .fill(disc_fill)
            .border(style.disc_border)
            .focus_ring(style.focus_ring)
            .icon(icon_name, style.icon_color, Some(style.icon_size))
            .finish();
        ctx.record_damage(rect);
    }
}

#[derive(Debug, Default)]
pub struct WindowChromeInteraction {
    chrome: WindowChromeState,
    pending_move: Option<([f32; 2], PressGrant)>,
    tracking_drag: Option<crate::PressId>,
}

impl WindowChromeInteraction {
    pub fn new() -> Self { Self::default() }
    pub fn chrome(&self) -> WindowChromeState { self.chrome }

    pub fn set_chrome(&mut self, chrome: WindowChromeState) -> bool {
        let changed = WindowChromeState {
            double_click: self.chrome.double_click,
            display_density: self.chrome.display_density,
            insets: self.chrome.insets,
            ..chrome
        } != self.chrome;
        let insets = self.chrome.insets != chrome.insets;
        if changed { self.chrome = chrome; }
        self.chrome.double_click = chrome.double_click;
        self.chrome.display_density = chrome.display_density;
        self.chrome.insets = chrome.insets;
        changed || insets
    }

    pub fn drag_region_move(&mut self, event: &PointerEvent) -> Option<Option<WindowCommand>> {
        if self.tracking_drag.is_some_and(|p| !event.belongs_to(p)) { return None; }
        let (origin, _) = self.pending_move.as_ref()?;
        if event.moved_past(*origin) {
            let (_, grant) = self.pending_move.take()?;
            self.tracking_drag = None;
            Some(Some(WindowCommand::StartMove(grant)))
        } else {
            Some(None)
        }
    }

    pub fn drag_region_secondary_click(&mut self, pos: [f32; 2]) -> Option<WindowCommand> {
        self.pending_move = None;
        self.tracking_drag = None;
        self.chrome.capabilities.window_menu.then_some(WindowCommand::ShowWindowMenu { position: pos })
    }

    pub fn cancel(&mut self) -> bool {
        let had_move = self.pending_move.take().is_some();
        let had_drag = self.tracking_drag.take().is_some();
        had_move || had_drag
    }
    pub fn clear_pending_move(&mut self) {
        self.pending_move = None;
        self.tracking_drag = None;
    }

    pub fn handle_pointer<Msg>(
        &mut self,
        is_drag_region: bool,
        control: Option<WindowControlButton>,
        event: &PointerEvent,
        interaction: Interaction,
    ) -> Option<Update<Msg>> {
        match event.phase {
            PointerPhase::Down if is_drag_region => {
                if event.yields_to(self.tracking_drag) { return None; }
                let grant = event.take_press_grant();
                if event.is_double_click() {
                    self.clear_pending_move();
                    return Some(if !self.chrome.fullscreen && self.chrome.capabilities.maximize {
                        Update::consumed().with_window_command(WindowCommand::ToggleMaximize).with_rebuild()
                    } else {
                        Update::consumed()
                    });
                }
                self.pending_move = grant.map(|g| (event.pos, g));
                self.tracking_drag = Some(event.press_or_alloc());
                Some(Update::consumed().with_capture())
            }
            PointerPhase::Down if control.is_some() => {
                self.clear_pending_move();
                Some(Update::consumed().with_capture())
            }
            PointerPhase::Move if control.is_some() => Some(Update::consumed()),
            PointerPhase::Move => match self.drag_region_move(event) {
                Some(Some(cmd)) => Some(Update::consumed().with_window_command(cmd).with_rebuild().with_release()),
                Some(None) => Some(Update::consumed()),
                None if event.belongs_to(self.tracking_drag) => Some(Update::consumed()),
                None => None,
            },
            PointerPhase::Up => {
                if let Some(button) = control {
                    let mut u = Update::consumed().with_release();
                    if interaction.is_hovered() {
                        u.push_window_command(button.command());
                        u.rebuild = true;
                    }
                    Some(u)
                } else {
                    (event.belongs_to(self.tracking_drag) && self.cancel()).then(|| Update::consumed().with_release())
                }
            }
            PointerPhase::Cancel | PointerPhase::Leave if control.is_some() => {
                Some(Update::consumed().with_release())
            }
            PointerPhase::Cancel | PointerPhase::Leave => {
                (event.belongs_to(self.tracking_drag) && self.cancel()).then(|| Update::consumed().with_release())
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use ctk_scene::ShapeKind;
    use super::*;
    use crate::dispatch::PointerSource;

    const MOUSE: PointerSource = PointerSource::Mouse { button: crate::dispatch::MouseButton::Primary };

    struct TitleRig(WindowChromeInteraction);
    impl crate::Component for TitleRig {
        type Key = u8;
        type Target = u8;
        type Msg = ();
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> u8 { 1 }
        fn gesture_offers(_: &(), _: &u8, _: &PointerEvent, _: Rect) -> crate::LeafOffers {
            crate::LeafOffers::tap(crate::TapBinding::TITLE)
        }
        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, _: &mut crate::PaintCtx<'_, u8, u8>) {}
        fn handle(&mut self, _: &mut (), _: Option<&crate::RoutedHit<u8, u8>>, _: Rect, input: crate::ComponentInput<'_, u8, u8>) -> Update<()> {
            match input {
                crate::ComponentInput::Pointer(ev, inter) => self.0.handle_pointer(ev.phase == PointerPhase::Down, None, ev, inter).unwrap_or_else(Update::ignored),
                _ => Update::ignored(),
            }
        }
    }

    #[test]
    fn title_double_click_follows_the_platform_click_time_and_distance() {
        let windows = DoubleClickPolicy { interval_ns: 500_000_000, distance: 2.0 };
        let mut comps = crate::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(TitleRig(WindowChromeInteraction::new()));
        let mut shell: crate::WindowShell<(), (), u8, u8> = crate::WindowShell::new(0, 0, [0; 3], ctk_scene::CornerCurve::SQUIRCLE);
        shell.set_window_chrome(&mut comps, WindowChromeState::default().with_double_click(windows));
        let mut hits = crate::OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
        hits.push(Rect::new(0.0, 0.0, 800.0, 40.0), true, None, 1, 1);
        let send = |comps: &mut crate::Components<TitleRig>, shell: &mut crate::WindowShell<(), (), u8, u8>, source, phase, pos, device_ms: u64| {
            let ev = PointerEvent::from_source(source, phase, pos, [800.0, 600.0], 0).with_device_ns(device_ms * 1_000_000);
            let press = hits.resolve_press(ev.pos, &[], Some(ev.source));
            crate::dispatch_pointer_event(comps, press, shell, ev, |_, _| ())
        };
        let tap = |comps: &mut crate::Components<TitleRig>, shell: &mut crate::WindowShell<(), (), u8, u8>, source, pos, down_ms: u64, up_ms: u64| {
            let down = send(comps, shell, source, PointerPhase::Down, pos, down_ms);
            let _ = send(comps, shell, source, PointerPhase::Up, pos, up_ms);
            down.ops.iter().any(|op| matches!(op, crate::UpdateOp::WindowCommand(WindowCommand::ToggleMaximize)))
        };
        assert!(!tap(&mut comps, &mut shell, MOUSE, [400.0, 20.0], 1_000, 1_010));
        assert!(tap(&mut comps, &mut shell, MOUSE, [401.0, 21.0], 1_450, 1_460), "a click 450 ms later is a double-click on Windows");
        assert!(!tap(&mut comps, &mut shell, MOUSE, [400.0, 20.0], 3_000, 3_010));
        assert!(!tap(&mut comps, &mut shell, MOUSE, [403.0, 20.0], 3_100, 3_110), "the mouse must stay inside the system distance");
        let touch = PointerSource::Touch { id: 4 };
        assert!(!tap(&mut comps, &mut shell, touch, [400.0, 20.0], 5_000, 5_010));
        assert!(tap(&mut comps, &mut shell, touch, [406.0, 20.0], 5_300, 5_310), "a finger keeps the toolkit contact tolerance");
        assert!(!tap(&mut comps, &mut shell, touch, [400.0, 20.0], 6_000, 6_010));
        assert!(!tap(&mut comps, &mut shell, MOUSE, [400.0, 20.0], 6_100, 6_110), "touch and mouse stay isolated");
        assert!(!tap(&mut comps, &mut shell, MOUSE, [400.0, 20.0], 7_000, 7_010));
        assert!(!tap(&mut comps, &mut shell, MOUSE, [400.0, 20.0], 7_600, 7_610));
    }

    const SMALL_METRICS: WindowControlMetrics = WindowControlMetrics {
        tile: 36.0,
        margin: 6.0,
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
                close: true,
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
        use crate::retained::SubtreeBuilder;
        use crate::style::{DefaultTheme, DefaultWindowControlClass, SurfaceTone};
        use ctk_scene::DrawCmd;

        let dark_theme = DefaultTheme::dark();
        let light_theme = DefaultTheme::light();
        let rest = dark_theme.window_controls_style(DefaultWindowControlClass::Standard, WindowControlButton::Minimize, WindowControlShape::Disc, SurfaceTone::Opaque, Interaction::NONE);
        let hover = dark_theme.window_controls_style(DefaultWindowControlClass::Standard, WindowControlButton::Minimize, WindowControlShape::Disc, SurfaceTone::Opaque, Interaction::HOVER);
        let pressed = dark_theme.window_controls_style(DefaultWindowControlClass::Standard, WindowControlButton::Minimize, WindowControlShape::Disc, SurfaceTone::Opaque, Interaction::PRESSED);
        let focused = dark_theme.window_controls_style(DefaultWindowControlClass::Standard, WindowControlButton::Minimize, WindowControlShape::Disc, SurfaceTone::Opaque, Interaction::FOCUS_VISIBLE);
        let selected = dark_theme.window_controls_style(DefaultWindowControlClass::Standard, WindowControlButton::Minimize, WindowControlShape::Disc, SurfaceTone::Opaque, Interaction::SELECTED);
        let disabled = dark_theme.window_controls_style(DefaultWindowControlClass::Standard, WindowControlButton::Minimize, WindowControlShape::Disc, SurfaceTone::Opaque, Interaction::DISABLED);
        assert_ne!(hover.disc_fill, rest.disc_fill);
        assert_ne!(pressed.disc_fill, hover.disc_fill);
        assert_eq!(focused.disc_fill, rest.disc_fill);
        assert_eq!(selected.disc_fill, rest.disc_fill);
        assert_ne!(disabled.icon_color, rest.icon_color);

        let paint = |chrome: WindowChromeState, states: [Interaction; 3], theme: &DefaultTheme| {
            let mut out: SubtreeBuilder<WindowControlButton, ()> =
                SubtreeBuilder::new([1200.0, 800.0], 1.0, false, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
            let mut ctx = PaintCtx::from_builder(&mut out);
            WindowControls {
                class_standard: DefaultWindowControlClass::Standard,
                class_close: DefaultWindowControlClass::Close,
                metrics: SMALL_METRICS,
                viewport_width: 1200.0,
                chrome,
            }
            .paint(&mut ctx, theme, states, false, |b| b);
            out.list
        };
        let dark_list = paint(
            WindowChromeState::default(),
            [Interaction::HOVER, Interaction::NONE, Interaction::PRESSED | Interaction::HOVER],
            &dark_theme,
        );
        let light_list = paint(
            WindowChromeState::from_flags(true, false, TiledEdges::default(), WindowCapabilities::default()),
            [Interaction::NONE; 3],
            &light_theme,
        );

        let dark_icons: Vec<&str> = dark_list
            .commands
            .iter()
            .filter_map(|cmd| match cmd {
                DrawCmd::Icon { icon, .. } => Some(icon.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(dark_icons, vec!["minimize", "maximize", "close"]);

        let light_icons: Vec<&str> = light_list
            .commands
            .iter()
            .filter_map(|cmd| match cmd {
                DrawCmd::Icon { icon, .. } => Some(icon.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(light_icons, vec!["minimize", "restore", "close"]);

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
        assert_eq!(dark_fills[1], rest.disc_fill.0);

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
        use crate::update::PressAuthority;
        let grant = |serial| {
            PressGrant::from_native_boundary(PressAuthority::new(1, u64::from(serial)).with_native_serial(0, serial))
        };
        let mut comps = crate::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(TitleRig(WindowChromeInteraction::new()));
        let mut hits = crate::OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
        hits.push(Rect::new(0.0, 0.0, 800.0, 40.0), true, None, 1, 1);
        let send = |comps: &mut crate::Components<TitleRig>, phase, pos, ns, g: Option<PressGrant>| {
            let ev = PointerEvent::from_source(MOUSE, phase, pos, [800.0, 600.0], ns).with_press_grant(g);
            let hit = hits.routed_hit_scrolled(pos, &[]);
            comps.route_mounted_pointer(&mut (), &hits, &[], ev, hit).0
        };

        assert_eq!(send(&mut comps, PointerPhase::Down, [400.0, 20.0], 1_000_000, Some(grant(7))).first_window_command(), None);
        assert_eq!(send(&mut comps, PointerPhase::Move, [402.0, 20.0], 1_500_000, None).first_window_command(), None);
        let slop = PointerEvent::from_source(MOUSE, PointerPhase::Move, [0.0, 0.0], [800.0, 600.0], 0).slop();
        assert_eq!(send(&mut comps, PointerPhase::Move, [400.0 + slop, 20.0], 1_800_000, None).first_window_command(), Some(&WindowCommand::StartMove(grant(7))));

        assert_eq!(send(&mut comps, PointerPhase::Down, [400.0, 20.0], 2_000_000, None).first_window_command(), None);
        assert_eq!(send(&mut comps, PointerPhase::Move, [420.0, 20.0], 2_500_000, None).first_window_command(), None);
        assert_eq!(send(&mut comps, PointerPhase::Up, [420.0, 20.0], 2_800_000, None).first_window_command(), None);

        assert_eq!(send(&mut comps, PointerPhase::Down, [400.0, 20.0], 400_000_000, Some(grant(8))).first_window_command(), None);
        assert_eq!(send(&mut comps, PointerPhase::Up, [400.0, 20.0], 410_000_000, None).first_window_command(), None);
        assert_eq!(
            send(&mut comps, PointerPhase::Down, [401.0, 21.0], 500_000_000, Some(grant(9))).first_window_command(),
            Some(&WindowCommand::ToggleMaximize)
        );
        let _ = send(&mut comps, PointerPhase::Up, [401.0, 21.0], 510_000_000, None);

        let mut chrome = WindowChromeInteraction::new();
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
                close: true,
            },
        ));
        assert_eq!(chrome.drag_region_secondary_click([420.0, 18.0]), None);
        let mut comps = crate::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(TitleRig(chrome));
        assert_eq!(send(&mut comps, PointerPhase::Down, [400.0, 20.0], 500_000_000, Some(grant(10))).first_window_command(), None);
        assert_eq!(send(&mut comps, PointerPhase::Up, [400.0, 20.0], 510_000_000, None).first_window_command(), None);
        assert_eq!(send(&mut comps, PointerPhase::Down, [400.0, 20.0], 600_000_000, Some(grant(11))).first_window_command(), None);
        let _ = send(&mut comps, PointerPhase::Up, [400.0, 20.0], 610_000_000, None);
        assert_eq!(send(&mut comps, PointerPhase::Down, [400.0, 20.0], 1_000_000_000, Some(grant(12))).first_window_command(), None);
        let _ = send(&mut comps, PointerPhase::Cancel, [400.0, 20.0], 1_010_000_000, None);
        assert_eq!(send(&mut comps, PointerPhase::Down, [400.0, 20.0], 1_100_000_000, Some(grant(13))).first_window_command(), None,
            "a press the compositor took is handed over, so the next press is not its double-click");
    }

    #[test]
    fn a_shell_that_reports_only_its_desktop_conventions_still_changes_the_chrome() {
        let mut chrome = WindowChromeInteraction::new();
        let floating = WindowChromeState::from_flags(false, false, TiledEdges::default(), WindowCapabilities::default());
        assert_eq!(floating.outer_corner_radius, WindowChromeState::default().outer_corner_radius);
        let captions = floating.with_conventions(WindowConventions { controls: WindowControlShape::Caption, ..WindowConventions::default() });
        assert!(chrome.set_chrome(captions));
        assert_eq!(chrome.chrome().control_shape, WindowControlShape::Caption);
        assert!(!chrome.set_chrome(captions));

        let gnome = WindowConventions { outline: true, ..WindowConventions::default() };
        assert!(floating.with_conventions(gnome).outline);
        let tiled = TiledEdges { left: true, top: true, bottom: true, ..TiledEdges::default() };
        for (maximized, fullscreen, tiled) in [(true, false, TiledEdges::default()), (false, true, TiledEdges::default()), (false, false, tiled)] {
            let bounded = WindowChromeState::from_flags(maximized, fullscreen, tiled, WindowCapabilities::default());
            assert!(!bounded.with_conventions(gnome).outline, "no outline on a {maximized} {fullscreen} {tiled:?} window");
        }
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
        use crate::dispatch::{CaptureAction, MouseButton};

        let states = WindowControlButton::ALL.map(|b| window_control_interaction(match b {
            WindowControlButton::Minimize => Interaction::PRESSED,
            WindowControlButton::Maximize => Interaction::HOVER,
            WindowControlButton::Close => Interaction::PRESSED | Interaction::HOVER,
        }));
        assert_eq!(states[0], Interaction::NONE);
        assert_eq!(states[1], Interaction::HOVER);
        assert_eq!(states[2], Interaction::PRESSED | Interaction::HOVER);
        assert_eq!(window_control_interaction(Interaction::PRESSED | Interaction::FOCUS_VISIBLE), Interaction::FOCUS_VISIBLE);

        use crate::retained::SubtreeBuilder;
        use crate::style::{DefaultTheme, DefaultWindowControlClass};
        let theme = DefaultTheme::dark();
        let mut out: SubtreeBuilder<WindowControlButton, ()> = SubtreeBuilder::new([1200.0, 800.0], 1.0, true, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
        let bounds = {
            let mut ctx = PaintCtx::from_builder(&mut out);
            WindowControls {
                class_standard: DefaultWindowControlClass::Standard,
                class_close: DefaultWindowControlClass::Close,
                metrics: SMALL_METRICS,
                viewport_width: 1200.0,
                chrome: WindowChromeState::default(),
            }
            .paint(&mut ctx, &theme, states, true, |b| b)
        };
        assert!(!bounds.is_empty());
        assert_eq!(out.content_damage_base.len(), 3);
        assert_eq!(out.hits.iter().count(), 3);

        let mut chrome = WindowChromeInteraction::new();
        let ev = |phase, pos| PointerEvent::mouse(MouseButton::Primary, phase, pos, [1200.0, 800.0], 1_000);
        let down = chrome.handle_pointer::<()>(false, Some(WindowControlButton::Close), &ev(PointerPhase::Down, [1180.0, 20.0]), Interaction::HOVER).unwrap();
        assert_eq!(down.capture, CaptureAction::Request);
        let up = chrome.handle_pointer::<()>(false, Some(WindowControlButton::Close), &ev(PointerPhase::Up, [1180.0, 20.0]), Interaction::HOVER).unwrap();
        assert_eq!(up.capture, CaptureAction::Release);
        assert_eq!(up.first_window_command(), Some(&WindowCommand::Close));
    }

    #[test]
    fn caption_buttons_sit_flush_in_the_top_corner_across_the_header_height() {
        use WindowControlButton as B;
        let chrome = WindowChromeState::default()
            .with_conventions(WindowConventions { corner_radius: 8.0, controls: WindowControlShape::Caption, outline: false });
        let height = SMALL_METRICS.tile + 2.0 * SMALL_METRICS.margin;
        let tall = WindowControlMetrics { tile: 60.0, ..SMALL_METRICS };
        assert_eq!(tall.buttons(1200.0, chrome)[2].1, Rect::new(1154.0, 0.0, 46.0, CAPTION_BUTTON_MAX_HEIGHT));
        assert_eq!(SMALL_METRICS.buttons(1200.0, chrome), vec![
            (B::Minimize, Rect::new(1062.0, 0.0, 46.0, height)),
            (B::Maximize, Rect::new(1108.0, 0.0, 46.0, height)),
            (B::Close, Rect::new(1154.0, 0.0, 46.0, height)),
        ]);
        assert_eq!(SMALL_METRICS.insets_for(chrome, WindowControlOrder::RIGHT), [0.0, 138.0]);
        assert_eq!(SMALL_METRICS.insets_for(chrome.with_conventions(WindowConventions::default()), WindowControlOrder::RIGHT)[1],
            3.0 * SMALL_METRICS.tile + 2.0 * SMALL_METRICS.spacing + SMALL_METRICS.margin);
    }

    #[test]
    fn a_window_its_host_cannot_close_lays_out_no_window_controls() {
        let browser_tab = WindowChromeState::from_flags(true, false, TiledEdges::default(),
            WindowCapabilities { window_menu: false, maximize: false, minimize: false, close: false });
        for order in [WindowControlOrder::RIGHT, WindowControlOrder::LEFT] {
            assert!(SMALL_METRICS.layout_ordered(1200.0, browser_tab, order).as_slice().is_empty());
            assert_eq!(SMALL_METRICS.insets_for(browser_tab, order), [0.0, 0.0]);
        }
    }

    #[test]
    fn desktop_decoration_order_supports_split_subsets_empty_and_capabilities() {
        use WindowControlButton as B;
        let chrome = WindowChromeState::default();
        let order = |s| WindowControlOrder::from_decoration_layout(s).unwrap();
        let buttons = |s| SMALL_METRICS.layout_ordered(1200.0, chrome, order(s)).as_slice()
            .iter().map(|(button, rect)| (*button, rect.x)).collect::<Vec<_>>();
        assert_eq!(buttons("close:"), vec![(B::Close, SMALL_METRICS.margin)]);
        assert_eq!(buttons("appmenu:close"), vec![(B::Close, 1200.0 - SMALL_METRICS.margin - SMALL_METRICS.tile)]);
        let split = buttons("close:minimize,maximize,close");
        assert_eq!(split.iter().map(|(b, _)| *b).collect::<Vec<_>>(), [B::Close, B::Minimize, B::Maximize]);
        assert!(split[1].1 > 1000.0);
        assert_eq!(SMALL_METRICS.insets_for(chrome, order(":")), [0.0, 0.0]);
        assert!(buttons("").is_empty());
        let restricted = WindowChromeState::from_flags(false, false, TiledEdges::default(),
            WindowCapabilities { window_menu: true, maximize: false, minimize: false, close: true });
        assert_eq!(SMALL_METRICS.layout_ordered(1200.0, restricted, order("close:minimize,maximize")).as_slice().len(), 1);
        assert!(WindowControlOrder::from_decoration_layout("bad:split:layout").is_none());
    }

    #[test]
    fn window_controls_support_left_order_insets_disabled_and_focus_ring() {
        use crate::retained::SubtreeBuilder;
        use crate::style::{DefaultTheme, DefaultWindowControlClass};
        use ctk_scene::DrawCmd;

        let floating = WindowChromeState::default();
        let left_layout = SMALL_METRICS.layout_ordered(1200.0, floating, WindowControlOrder::LEFT);
        let left_slice = left_layout.as_slice();
        assert_eq!(left_slice.len(), 3);
        assert_eq!(left_slice[0].0, WindowControlButton::Close);
        assert_eq!(left_slice[1].0, WindowControlButton::Minimize);
        assert_eq!(left_slice[2].0, WindowControlButton::Maximize);
        assert_eq!(left_slice[0].1.x, SMALL_METRICS.margin);
        let left_insets = SMALL_METRICS.insets_for(floating, WindowControlOrder::LEFT);
        let right_insets = SMALL_METRICS.insets_for(floating, WindowControlOrder::RIGHT);
        assert_eq!(left_insets[1], 0.0);
        assert_eq!(right_insets[0], 0.0);
        assert_eq!(left_insets[0], right_insets[1]);

        let theme = DefaultTheme::dark();
        let mut out: SubtreeBuilder<WindowControlButton, ()> =
            SubtreeBuilder::new([1200.0, 800.0], 1.0, false, crate::InteractionSnapshot::empty(), ctk_scene::CornerCurve::SQUIRCLE);
        let mut ctx = PaintCtx::from_builder(&mut out);
        WindowControls {
            class_standard: DefaultWindowControlClass::Standard,
            class_close: DefaultWindowControlClass::Close,
            metrics: SMALL_METRICS,
            viewport_width: 1200.0,
            chrome: floating,
        }
        .paint_ordered(&mut ctx, &theme, WindowControlOrder::LEFT, |ctx, b, rect| {
            ctx.hit_unconditional(rect, b);
            [Interaction::DISABLED, Interaction::FOCUS_VISIBLE, Interaction::NONE][b.index()]
        });
        assert!(out.list.commands.iter().any(|c| matches!(c, DrawCmd::StrokeQuad { .. })));
    }

    #[test]
    fn split_window_control_order_reports_exact_side_widths_and_layouts_for_every_shape() {
        let split = WindowControlOrder::from_decoration_layout("close:minimize,maximize").unwrap();
        for shape in [WindowControlShape::Disc, WindowControlShape::Caption, WindowControlShape::Breeze] {
            let chrome = WindowChromeState { control_shape: shape, ..WindowChromeState::default() };
            assert_eq!(split.side_counts(chrome), [1, 2]);
            let [left_w, right_w] = SMALL_METRICS.side_widths(chrome, split);
            let [btn_w, btn_h] = SMALL_METRICS.button_size(chrome);
            let gap = SMALL_METRICS.button_spacing(chrome);
            assert!(left_w > 0.0 && right_w > 0.0);
            assert_eq!(left_w, btn_w);
            assert_eq!(right_w, btn_w * 2.0 + gap);
            assert_eq!(left_w, SMALL_METRICS.side_width(1, chrome));
            assert_eq!(right_w, SMALL_METRICS.side_width(2, chrome));

            let ordered = SMALL_METRICS.layout_ordered(1200.0, chrome, split);
            let ordered_slice = ordered.as_slice();
            assert_eq!(ordered_slice.len(), 3);
            let left_span = ordered_slice[0].1.width;
            let right_span = ordered_slice[2].1.max_x() - ordered_slice[1].1.x;
            assert!((left_span - left_w).abs() < 1e-4, "{shape:?}: {left_span} vs {left_w}");
            assert!((right_span - right_w).abs() < 1e-4, "{shape:?}: {right_span} vs {right_w}");

            let left_pill = Rect::new(8.0, 6.0, left_w + 12.0, btn_h.max(36.0));
            let left_items = SMALL_METRICS.layout_side_in(0, left_pill, chrome, split);
            assert_eq!(left_items.as_slice().len(), 1);
            assert_eq!(left_items.as_slice()[0].0, WindowControlButton::Close);
            assert!((left_items.as_slice()[0].1.x - (left_pill.x + 6.0)).abs() < 1e-4);
            assert_eq!(left_items.as_slice()[0].1.width, btn_w);

            let right_pill = Rect::new(260.0, 6.0, right_w + 12.0, btn_h.max(36.0));
            let right_items = SMALL_METRICS.layout_side_in(1, right_pill, chrome, split);
            let rs = right_items.as_slice();
            assert_eq!(rs.len(), 2);
            assert_eq!((rs[0].0, rs[1].0), (WindowControlButton::Minimize, WindowControlButton::Maximize));
            assert!((rs[0].1.x - (right_pill.x + 6.0)).abs() < 1e-4);
            assert!(((rs[1].1.max_x() - rs[0].1.x) - right_w).abs() < 1e-4);
        }
    }

    #[test]
    fn window_chrome_title_drag_ignores_other_contacts() {
        let vp = [800.0, 600.0];
        let mut chrome = WindowChromeInteraction::new();
        let touch = PointerSource::Touch { id: 1 };
        let pm = crate::PressId::alloc(MOUSE);
        let pt = crate::PressId::alloc(touch);
        let down = PointerEvent::from_source(MOUSE, PointerPhase::Down, [120.0, 20.0], vp, 1)
            .with_press_id(Some(pm))
            .with_press_grant(Some(PressGrant::from_native_boundary(crate::PressAuthority::new(1, 1))));
        let u = chrome.handle_pointer::<()>(true, None, &down, Interaction::PRESSED);
        assert!(u.is_some_and(|u| u.consumed));

        for phase in [PointerPhase::Down, PointerPhase::Move, PointerPhase::Up, PointerPhase::Cancel, PointerPhase::Leave] {
            let foreign = PointerEvent::from_source(touch, phase, [300.0, 20.0], vp, 2)
                .with_press_id(Some(pt))
                .with_held(pm);
            assert!(chrome.handle_pointer::<()>(true, None, &foreign, Interaction::NONE).is_none(), "touch {phase:?} must be ignored");
        }

        let moved = PointerEvent::from_source(MOUSE, PointerPhase::Move, [160.0, 20.0], vp, 3)
            .with_press_id(Some(pm));
        let u = chrome.handle_pointer::<()>(true, None, &moved, Interaction::PRESSED).unwrap();
        assert!(u.ops.iter().any(|op| matches!(op, crate::UpdateOp::WindowCommand(WindowCommand::StartMove(_)))), "mouse drag must still start window move");
    }
}

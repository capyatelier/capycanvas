use std::sync::Arc;

use layer_ui::{Bounds, ContactPhase, PhoneAction, PhoneLayout, Platform, UiAction, UiSession, UiSnapshot, WorkspacePreset};
use layer_ui_kit::components::header::phone::PhonePart;

use crate::WorkspaceHost;
use crate::tests::{DummyRenderer, OutcomeActions, apply_host_measurements, snap_from, test_session_with_preset};

pub(super) const PHONES: [[f32; 2]; 2] = [[390., 844.], [430., 932.]];

pub(super) struct Phone {
    pub session: UiSession<DummyRenderer>,
    pub host: WorkspaceHost,
    pub snap: Arc<UiSnapshot>,
    pub viewport: [f32; 2],
    pub seq: u64,
    pub now: u64,
}

impl Phone {
    pub fn new(viewport: [f32; 2], insets: ctk::EdgeInsets) -> Self {
        let mut session = test_session_with_preset(Platform::Gtk, viewport.map(|v| v as u32), WorkspacePreset::Painter);
        let snap = apply_host_measurements(&mut session, viewport, 1., 1);
        let mut host = WorkspaceHost::new();
        let mut chrome = ctk::WindowChromeState::from_flags(false, false, Default::default(), Default::default());
        chrome.insets.safe_area = insets;
        host.set_window_chrome(chrome);
        host.update_snapshot(snap.clone(), 0);
        let mut phone = Self { session, host, snap, viewport, seq: 2, now: 0 };
        phone.settle();
        phone
    }

    pub fn settle(&mut self) {
        for _ in 0..4 {
            self.now += 1_000_000;
            let actions = self.host.build_scene(self.viewport, 1., Some(false), self.now).actions;
            if actions.is_empty() { return; }
            for action in actions { self.session.dispatch(action).unwrap(); }
            self.publish();
        }
    }

    pub fn publish(&mut self) {
        self.seq += 1;
        self.snap = snap_from(&mut self.session, Some(&self.snap), self.seq);
        self.host.update_snapshot(self.snap.clone(), self.now);
    }

    pub fn apply(&mut self, actions: impl IntoIterator<Item = UiAction>) {
        for action in actions { self.session.dispatch(action).unwrap(); }
        self.publish();
        self.settle();
    }

    pub fn layout(&self) -> PhoneLayout { self.session.phone_layout().expect("phone presentation") }

    pub fn part_rect(&self, part: PhonePart) -> Option<ctk_scene::Rect> {
        let layout = self.host.latest_layout();
        layout.hits.iter().find_map(|(rect, hit)| (layout.parts.phone(*hit) == Some(part)).then_some(*rect))
    }

    pub fn tap(&mut self, point: [f32; 2]) -> Vec<UiAction> {
        self.now += 1_000_000;
        let mut actions: Vec<_> = self.host.touch_event(1, ContactPhase::Down, point, self.viewport, self.now).into_ui_actions().collect();
        self.now += 20_000_000;
        actions.extend(self.host.touch_event(1, ContactPhase::Up, point, self.viewport, self.now).into_ui_actions());
        actions
    }
}

pub(super) fn center(rect: Bounds) -> [f32; 2] { [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5] }

fn to_bounds(rect: ctk_scene::Rect) -> Bounds { Bounds { x: rect.x, y: rect.y, width: rect.width, height: rect.height } }

#[test]
fn phone_bars_mount_the_shared_layout_inside_shell_insets_and_tap_through_shared_actions() {
    let insets = ctk::EdgeInsets { top: 47., right: 0., bottom: 34., left: 0. };
    for viewport in PHONES {
        let mut phone = Phone::new(viewport, insets);
        assert_eq!(phone.session.state().phone.insets, [0., 47., 0., 34.], "{viewport:?}: the shell's safe area reaches the shared layout");
        let layout = phone.layout();
        assert_eq!(layout.edge, layer_ui::Edge::Top);
        let presented = phone.host.latest_layout().resolved.as_ref().and_then(|r| r.phone.clone()).unwrap();
        assert_eq!(presented.bars, layout.bars);
        assert!(layout.bars[0].y >= 47. && layout.bars[1].y + layout.bars[1].height <= viewport[1] - 34.);
        let hits = phone.host.latest_layout();
        assert!(hits.hits.iter().all(|(_, hit)| hits.parts.header(*hit).is_none()), "the title bar yields to the phone bars");
        let tiles = phone.session.state().workspace.layout.phone.clone().unwrap();
        for (index, tile) in tiles.iter().enumerate().filter(|(_, t)| t.control != layer_ui::ToolbarControl::Divider) {
            assert_eq!(phone.part_rect(PhonePart::Tool(tile.id)).map(to_bounds), Some(layout.tool_hits[index]), "{viewport:?} tile {index}");
        }
        assert_eq!(phone.part_rect(PhonePart::Capy).map(to_bounds), Some(layout.capy_target));
        assert_eq!(phone.part_rect(PhonePart::Settings).map(to_bounds), Some(layout.settings_hit));
        assert_eq!(phone.part_rect(PhonePart::Slider(0)).map(to_bounds), Some(layout.size));
        assert_eq!(phone.part_rect(PhonePart::Slider(1)).map(to_bounds), Some(layout.strength));

        let tool = tiles.iter().position(|t| matches!(t.control, layer_ui::ToolbarControl::Command { .. })).unwrap();
        let actions = phone.tap(center(layout.tools[tool]));
        assert!(actions.contains(&UiAction::Phone { action: PhoneAction::Tool { tile: tiles[tool].id } }), "{viewport:?}: {actions:?}");
        let actions = phone.tap(center(layout.capy));
        assert_eq!(actions, [UiAction::Phone { action: PhoneAction::Capy }]);
        phone.apply(actions);
        assert!(phone.session.state().phone.menu);
        let actions = phone.tap(center(layout.settings));
        assert_eq!(actions, [UiAction::Phone { action: PhoneAction::ToolSettings }]);
    }
}

#[test]
fn phone_sliders_scrub_the_brush_and_stretch_over_two_tiles() {
    let mut phone = Phone::new(PHONES[0], ctk::EdgeInsets::default());
    let layout = phone.layout();
    let size = layout.size;
    let start = [size.x + size.width * 0.5, size.y + size.height * 0.5];
    phone.now += 1_000_000;
    let down: Vec<_> = phone.host.touch_event(1, ContactPhase::Down, start, phone.viewport, phone.now).into_ui_actions().collect();
    assert!(down.contains(&UiAction::Phone { action: PhoneAction::Slider { control: PhoneLayout::SLIDERS[0], phase: ContactPhase::Down } }), "{down:?}");
    let before = phone.session.state().brush.diameter;
    let far = [size.x + size.width, start[1] + 2. * layout.tile];
    phone.now += 16_000_000;
    let moved: Vec<_> = phone.host.touch_event(1, ContactPhase::Move, far, phone.viewport, phone.now).into_ui_actions().collect();
    phone.now += 16_000_000;
    let up: Vec<_> = phone.host.touch_event(1, ContactPhase::Up, far, phone.viewport, phone.now).into_ui_actions().collect();
    assert!(up.contains(&UiAction::Phone { action: PhoneAction::Slider { control: PhoneLayout::SLIDERS[0], phase: ContactPhase::Up } }), "{up:?}");
    phone.apply(down.into_iter().chain(moved).chain(up));
    let after = phone.session.state().brush.diameter;
    assert!(after > before, "dragging right and two tiles away grows the brush: {before} -> {after}");
    let geometry = layer_ui_kit::components::header::phone::phone_slider_geometry(&layout, 0);
    assert_eq!(geometry.stretch_distance, layout.slider_stretch_distance());
}

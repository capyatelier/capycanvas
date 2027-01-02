use crate::insets::{RawInsets, window_insets};
use crate::placement::{TwoParentPlacement, compute_two_parent_placement, pack_placement_command};
use ctk::{TiledEdges, WindowCapabilities};
use ctk_runtime::lifecycle::{Lifecycle, MemoryPressure};
use ctk_runtime::state::{DisplayRotation, ScreenMetrics, ShellLayout, SurfaceSize};
use ctk_scene::physical_to_buffer_extent;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex};

const ON_START: i32 = 1;
const ON_RESUME: i32 = 2;
const ON_PAUSE: i32 = 3;
const ON_STOP: i32 = 4;
const TRIM_MEMORY_RUNNING_MODERATE: i32 = 5;
const TRIM_MEMORY_RUNNING_LOW: i32 = 10;
const TRIM_MEMORY_RUNNING_CRITICAL: i32 = 15;
const TRIM_MEMORY_MODERATE: i32 = 60;
const TRIM_MEMORY_COMPLETE: i32 = 80;

pub(crate) fn from_activity(callback: i32) -> Option<Lifecycle> {
    match callback {
        ON_RESUME => Some(Lifecycle::Active),
        ON_START | ON_PAUSE => Some(Lifecycle::Inactive),
        ON_STOP => Some(Lifecycle::Hidden),
        _ => None,
    }
}

pub(crate) fn from_trim(level: i32) -> Option<MemoryPressure> {
    match level {
        TRIM_MEMORY_RUNNING_CRITICAL => Some(MemoryPressure::Critical),
        level if level >= TRIM_MEMORY_COMPLETE => Some(MemoryPressure::Critical),
        TRIM_MEMORY_RUNNING_MODERATE | TRIM_MEMORY_RUNNING_LOW | TRIM_MEMORY_MODERATE => Some(MemoryPressure::Moderate),
        _ => None,
    }
}

pub use ctk_scene::DrawableTarget;

#[derive(Default)]
struct AttachmentState {
    drawable: Option<DrawableTarget>,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
}

#[derive(Default)]
pub(crate) struct Attachment {
    state: Mutex<AttachmentState>,
    window_use: Mutex<()>,
}

impl Attachment {
    pub(crate) fn drawable_target(&self) -> Option<DrawableTarget> {
        self.state.lock().unwrap().drawable
    }

    pub(crate) fn set_wake(&self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.state.lock().unwrap().wake = Some(wake);
    }

    pub(crate) fn revoke(&self) -> bool {
        self.state.lock().unwrap().drawable.take().is_some()
    }

    pub(crate) fn permit(&self, target: DrawableTarget) {
        let wake = {
            let mut state = self.state.lock().unwrap();
            state.drawable = Some(target);
            state.wake.clone()
        };
        if let Some(wake) = wake {
            wake();
        }
    }

    pub(crate) fn present_if_permitted(&self, expected: DrawableTarget, present: &mut dyn FnMut()) -> bool {
        let state = self.state.lock().unwrap();
        if state.drawable == Some(expected) {
            present();
            true
        } else {
            false
        }
    }

    pub(crate) fn present_attached(&self, present: &mut dyn FnMut()) -> bool {
        let state = self.state.lock().unwrap();
        if state.drawable.is_some() {
            present();
            true
        } else {
            false
        }
    }

    pub(crate) fn use_window_if_permitted(&self, expected: DrawableTarget, work: &mut dyn FnMut()) -> bool {
        let _window = self.window_use.lock().unwrap();
        if self.state.lock().unwrap().drawable != Some(expected) {
            return false;
        }
        work();
        true
    }

    pub(crate) fn wait_window_idle(&self) {
        self.with_window_idle(|| {});
    }

    pub(crate) fn with_window_idle<R>(&self, work: impl FnOnce() -> R) -> R {
        let _window = self.window_use.lock().unwrap();
        work()
    }
}

pub(crate) struct WindowSlot<T: Copy> {
    state: Mutex<(T, u64)>,
}

impl<T: Copy> WindowSlot<T> {
    pub(crate) fn new(initial: T) -> Self {
        Self { state: Mutex::new((initial, 0)) }
    }

    pub(crate) fn current(&self) -> T {
        self.state.lock().unwrap().0
    }

    pub(crate) fn generation(&self) -> u64 {
        self.state.lock().unwrap().1
    }

    pub(crate) fn replace(&self, next: T) -> (T, u64) {
        let mut state = self.state.lock().unwrap();
        let prev = std::mem::replace(&mut state.0, next);
        state.1 += 1;
        (prev, state.1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PlacementGeometry {
    pub(crate) display_id: i32,
    pub(crate) rotation: u32,
    pub(crate) physical: [u32; 2],
    pub(crate) display_bounds: [u32; 2],
    pub(crate) screen_origin: [i32; 2],
    pub(crate) root_origin: [i32; 2],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct AndroidSample {
    pub(crate) placement: PlacementGeometry,
    pub(crate) density: f32,
    pub(crate) xdpi: f32,
    pub(crate) ydpi: f32,
    pub(crate) refresh_hz: f32,
    pub(crate) insets: RawInsets,
}

impl AndroidSample {
    pub(crate) fn smallest_display_dp(&self) -> f32 {
        self.placement.display_bounds[0].min(self.placement.display_bounds[1]) as f32 / self.density
    }

    pub(crate) fn is_complete(&self) -> bool {
        let p = self.placement;
        let smallest_dp = self.smallest_display_dp();
        p.display_id >= 0
            && p.rotation < 4
            && !p.physical.contains(&0)
            && !p.display_bounds.contains(&0)
            && self.density.is_finite()
            && self.density > 0.0
            && smallest_dp.is_finite()
            && smallest_dp > 0.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PublishKind {
    Metrics,
    Placement,
    Rebind,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PublishedView {
    pub(crate) generation: u64,
    pub(crate) kind: PublishKind,
    pub(crate) sample: AndroidSample,
}

impl PublishedView {
    pub(crate) fn to_shell_layout(self, visible: bool) -> ShellLayout {
        let p = self.sample.placement;
        let scale = f64::from(self.sample.density).max(0.5);
        let rotation = DisplayRotation::from_quarter_turns(p.rotation);
        ShellLayout {
            geometry_epoch: self.generation,
            turned_at: if self.kind == PublishKind::Rebind { self.generation } else { 0 },
            size: SurfaceSize::Physical(p.physical),
            scale,
            refresh_hz: f64::from(self.sample.refresh_hz).max(1.0),
            maximized: true,
            fullscreen: true,
            tiled: TiledEdges::default(),
            capabilities: WindowCapabilities { window_menu: false, maximize: false, minimize: false, close: false },
            activated: visible,
            configured: true,
            display_id: p.display_id as u64,
            rotation: Some(rotation),
            insets: window_insets(self.sample.insets, scale),
            screen: Some(ScreenMetrics { extent: p.physical, ppi: None, physical_ppi: None }),
            display_density: ctk::DisplayDensity::from_android_dpi(self.sample.xdpi, self.sample.ydpi, scale),
            ..ShellLayout::default()
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PlacementCommand {
    pub(crate) generation: u64,
    pub(crate) attach_hierarchy: bool,
    pub(crate) resize_canvas: bool,
    pub(crate) placement: TwoParentPlacement,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ViewEvent {
    Published(PublishedView),
    Revoked { bound: u64, detached: bool },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum SampleAction {
    Unchanged,
    Event(ViewEvent),
    Place(PlacementCommand),
}

pub(crate) fn encode_sample_action(action: SampleAction) -> Option<Vec<i64>> {
    match action {
        SampleAction::Unchanged => None,
        SampleAction::Event(ViewEvent::Published(view)) => Some(vec![view.generation as i64]),
        SampleAction::Event(ViewEvent::Revoked { .. }) => Some(vec![0]),
        SampleAction::Place(cmd) => Some(pack_placement_command(cmd.generation, cmd.attach_hierarchy, cmd.resize_canvas, cmd.placement).to_vec()),
    }
}

#[derive(Default)]
pub(crate) struct SampleTracker {
    next_generation: u64,
    last_published: Option<PublishedView>,
    pending: Option<PublishedView>,
}

impl SampleTracker {
    fn mint_generation(&mut self) -> u64 {
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        self.next_generation
    }

    pub(crate) fn last_published(&self) -> Option<AndroidSample> {
        self.last_published.map(|view| view.sample)
    }

    pub(crate) fn initial_view(&self, attachment: &Attachment) -> Option<(PublishedView, u64, bool)> {
        let mut view = self.last_published?;
        view.kind = PublishKind::Rebind;
        Some((view, self.next_generation, attachment.drawable_target().is_some()))
    }

    pub(crate) fn revoke(&mut self, attachment: &Attachment, detached: bool) -> Option<ViewEvent> {
        let had_pending = self.pending.take().is_some();
        let was_permitted = attachment.revoke();
        if was_permitted || had_pending || detached {
            Some(ViewEvent::Revoked { bound: self.mint_generation(), detached })
        } else {
            None
        }
    }

    pub(crate) fn begin_sample(&mut self, attachment: &Attachment, sample: AndroidSample) -> SampleAction {
        if !sample.is_complete() {
            return self.revoke(attachment, false).map_or(SampleAction::Unchanged, SampleAction::Event);
        }
        let recovering = attachment.drawable_target().is_none();
        if !recovering && let Some(prev) = self.last_published {
            if prev.sample == sample {
                return SampleAction::Unchanged;
            }
            if prev.sample.placement == sample.placement {
                let published = PublishedView {
                    generation: self.mint_generation(),
                    kind: PublishKind::Metrics,
                    sample,
                };
                self.last_published = Some(published);
                return SampleAction::Event(ViewEvent::Published(published));
            }
        }
        let placement = compute_two_parent_placement(
            sample.placement.physical,
            sample.placement.root_origin,
            sample.placement.rotation,
        );
        attachment.revoke();
        let generation = self.mint_generation();
        let last_nat = self.last_published.map(|p| {
            physical_to_buffer_extent(p.sample.placement.physical, p.sample.placement.rotation)
        });
        let kind = if recovering { PublishKind::Rebind } else { PublishKind::Placement };
        self.pending = Some(PublishedView { generation, kind, sample });
        SampleAction::Place(PlacementCommand {
            generation,
            attach_hierarchy: recovering,
            resize_canvas: recovering || last_nat != Some(placement.natural_extent),
            placement,
        })
    }

    pub(crate) fn commit_placement(
        &mut self,
        attachment: &Attachment,
        generation: u64,
        applied: bool,
    ) -> Option<ViewEvent> {
        if self.pending.is_none_or(|p| p.generation != generation) {
            return None;
        }
        let pending = self.pending.take()?;
        if !applied {
            return Some(ViewEvent::Revoked { bound: pending.generation, detached: false });
        }
        attachment.permit(DrawableTarget {
            generation: pending.generation,
            quarter_turns: pending.sample.placement.rotation,
        });
        self.last_published = Some(pending);
        Some(ViewEvent::Published(pending))
    }
}

#[derive(Default)]
pub(crate) struct CurrentActivity(AtomicI32);

impl CurrentActivity {
    pub(crate) fn admits(&self, activity: i32) -> bool {
        self.0.fetch_max(activity, Ordering::AcqRel) <= activity
    }
}

pub(crate) fn presented(activity: Lifecycle, attached: bool) -> Lifecycle {
    if attached { activity } else { Lifecycle::Hidden }
}

pub(crate) struct WindowFocusState {
    window_focused: bool,
    published: bool,
}

impl Default for WindowFocusState {
    fn default() -> Self {
        Self { window_focused: true, published: true }
    }
}

impl WindowFocusState {
    pub(crate) fn set_focus(&mut self, focused: bool, lifecycle: Lifecycle) -> Option<bool> {
        self.window_focused = focused;
        self.sync(lifecycle)
    }

    pub(crate) fn sync(&mut self, lifecycle: Lifecycle) -> Option<bool> {
        let next = lifecycle == Lifecycle::Active && self.window_focused;
        (std::mem::replace(&mut self.published, next) != next).then_some(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    fn sample_portrait() -> AndroidSample {
        AndroidSample {
            placement: PlacementGeometry {
                display_id: 0,
                rotation: 0,
                physical: [1080, 2280],
                display_bounds: [1080, 2280],
                screen_origin: [0, 0],
                root_origin: [0, 0],
            },
            density: 2.625,
            xdpi: 400.0,
            ydpi: 400.0,
            refresh_hz: 60.0,
            insets: RawInsets::default(),
        }
    }

    fn sample_landscape(rotation: u32) -> AndroidSample {
        let mut s = sample_portrait();
        s.placement.rotation = rotation;
        s.placement.physical = [2280, 1080];
        s.placement.display_bounds = [2280, 1080];
        s
    }

    fn expect_published(event: Option<ViewEvent>) -> PublishedView {
        match event {
            Some(ViewEvent::Published(view)) => view,
            other => panic!("expected published view, got {other:?}"),
        }
    }

    #[test]
    fn inp_r6_layers_detached_from_the_window_are_hidden_and_get_no_layout_until_they_return() {
        use ctk_runtime::lifecycle::Lifecycle::{Active, Hidden, Inactive};
        assert_eq!([presented(Active, false), presented(Inactive, false)], [Hidden, Hidden], "a detached surface stops the compositor whatever the activity reports");
        assert_eq!([presented(Active, true), presented(Inactive, true), presented(Hidden, true)], [Active, Inactive, Hidden]);
        let attachment = Attachment::default();
        let mut tracker = SampleTracker::default();
        let mut zero = sample_portrait();
        zero.placement.physical = [0, 2190];
        assert_eq!(tracker.begin_sample(&attachment, zero), SampleAction::Unchanged, "zero-size sample before attach publishes no layout");
        let SampleAction::Place(cmd) = tracker.begin_sample(&attachment, sample_portrait()) else { panic!("valid sample places") };
        assert!(matches!(tracker.commit_placement(&attachment, cmd.generation, true), Some(ViewEvent::Published(_))));
        assert_eq!(tracker.begin_sample(&attachment, sample_portrait()), SampleAction::Unchanged);
    }

    #[test]
    fn inp_r6_detaching_waits_for_the_present_in_flight_and_refuses_every_later_present() {
        use std::sync::mpsc;
        let attachment = Arc::new(Attachment::default());
        let presents = Arc::new(Mutex::new(Vec::new()));
        let record = |presents: &Arc<Mutex<Vec<&'static str>>>, event| presents.lock().unwrap().push(event);
        let initial = DrawableTarget { generation: 1, quarter_turns: 0 };
        assert!(!attachment.present_if_permitted(initial, &mut || record(&presents, "before attach")), "layers present nothing before the surface first attaches");
        attachment.permit(initial);
        let leased = attachment.drawable_target().unwrap();
        assert!(attachment.present_if_permitted(leased, &mut || record(&presents, "attached")));
        let (entered, presenting) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        let presenter = std::thread::spawn({
            let (attachment, presents) = (Arc::clone(&attachment), Arc::clone(&presents));
            move || attachment.present_if_permitted(leased, &mut || {
                entered.send(()).unwrap();
                released.recv().unwrap();
                record(&presents, "in flight");
            })
        });
        presenting.recv().unwrap();
        let detacher = std::thread::spawn({
            let (attachment, presents) = (Arc::clone(&attachment), Arc::clone(&presents));
            move || {
                assert!(attachment.revoke());
                record(&presents, "detached");
            }
        });
        release.send(()).unwrap();
        assert!(presenter.join().unwrap());
        detacher.join().unwrap();
        assert!(!attachment.present_if_permitted(leased, &mut || record(&presents, "after detach")), "no present reaches layers the window let go of");
        assert!(attachment.drawable_target().is_none());
        assert_eq!(*presents.lock().unwrap(), ["attached", "in flight", "detached"], "surfaceDestroyed returns only after the present in flight");
    }

    #[test]
    fn hide_turn_show_rejects_frame_encoded_before_hide_and_wakes_on_reissue() {
        let attachment = Attachment::default();
        let wakes = Arc::new(AtomicUsize::new(0));
        attachment.set_wake({
            let wakes = Arc::clone(&wakes);
            Arc::new(move || { wakes.fetch_add(1, Ordering::AcqRel); })
        });
        let mut tracker = SampleTracker::default();

        let SampleAction::Place(cmd1) = tracker.begin_sample(&attachment, sample_portrait()) else { panic!("first sample places") };
        assert!(cmd1.attach_hierarchy && cmd1.resize_canvas);
        assert!(attachment.drawable_target().is_none(), "pending placement must not be drawable before apply");
        let pub1 = expect_published(tracker.commit_placement(&attachment, cmd1.generation, true));
        assert_eq!(wakes.load(Ordering::Acquire), 1);
        let pre_hide_target = attachment.drawable_target().expect("drawable after first placement");
        assert_eq!(pre_hide_target, DrawableTarget { generation: pub1.generation, quarter_turns: 0 });

        let Some(ViewEvent::Revoked { bound: revoked_gen, detached: true }) = tracker.revoke(&attachment, true) else {
            panic!("detach revokes");
        };
        assert!(revoked_gen > pub1.generation);
        assert!(attachment.drawable_target().is_none());
        assert!(!attachment.present_if_permitted(pre_hide_target, &mut || panic!("must not present while hidden")));

        let SampleAction::Place(cmd2) = tracker.begin_sample(&attachment, sample_landscape(1)) else { panic!("resume places") };
        assert!(cmd2.attach_hierarchy && cmd2.resize_canvas, "reattach after hide reasserts hierarchy and buffer size");
        assert!(cmd2.generation > revoked_gen);
        assert!(tracker.commit_placement(&attachment, cmd1.generation, true).is_none(), "stale commit callback must be rejected");
        assert!(tracker.commit_placement(&attachment, cmd1.generation, false).is_none(), "stale failed commit callback must neither consume pending nor report failure");
        let pub2 = expect_published(tracker.commit_placement(&attachment, cmd2.generation, true));
        assert_eq!(wakes.load(Ordering::Acquire), 2, "reissue must wake worker");
        assert!(!attachment.present_if_permitted(pre_hide_target, &mut || panic!("frame encoded before hide must be rejected after hide->turn->show")));
        let post_show_target = attachment.drawable_target().unwrap();
        assert_eq!(post_show_target, DrawableTarget { generation: pub2.generation, quarter_turns: 1 });
        let mut ran = false;
        assert!(attachment.present_if_permitted(post_show_target, &mut || { ran = true; }));
        assert!(ran);
    }

    #[test]
    fn ten_keyboard_steps_never_revoke_drawable_target_and_skip_placement_transaction() {
        let attachment = Attachment::default();
        let mut tracker = SampleTracker::default();
        let mut sample = sample_portrait();

        let SampleAction::Place(cmd) = tracker.begin_sample(&attachment, sample) else { panic!("initial place") };
        let pub0 = expect_published(tracker.commit_placement(&attachment, cmd.generation, true));
        let initial_target = attachment.drawable_target().unwrap();
        assert_eq!(initial_target, DrawableTarget { generation: pub0.generation, quarter_turns: 0 });

        assert_eq!(tracker.begin_sample(&attachment, sample), SampleAction::Unchanged, "identical sample dedupes");

        let mut last_gen = pub0.generation;
        for step in 1..=10u32 {
            sample.insets.keyboard_px = (step * 48) as f32;
            let SampleAction::Event(ViewEvent::Published(published)) = tracker.begin_sample(&attachment, sample) else {
                panic!("keyboard step {step} must publish without placement transaction or revocation");
            };
            assert_eq!(published.kind, PublishKind::Metrics);
            assert!(published.generation > last_gen);
            last_gen = published.generation;
            assert_eq!(attachment.drawable_target(), Some(initial_target), "keyboard step {step} must keep original placement key");
            let mut ran = false;
            assert!(attachment.present_if_permitted(initial_target, &mut || { ran = true; }));
            assert!(ran);
        }
    }

    #[test]
    fn identical_rebind_bypasses_dedupe_reissues_key_and_raises_bound_without_rotating_camera() {
        use ctk_runtime::router::{InputRouter, RouterInput};
        use ctk_runtime::state::{CompSender, RuntimeCore, ShellUiSender};

        let attachment = Attachment::default();
        let mut tracker = SampleTracker::default();
        let sample = sample_portrait();

        let SampleAction::Place(cmd1) = tracker.begin_sample(&attachment, sample) else { panic!("place 1") };
        let pub1 = expect_published(tracker.commit_placement(&attachment, cmd1.generation, true));
        let target1 = attachment.drawable_target().unwrap();

        struct NoopWake;
        impl ctk_runtime::platform::LoopWaker for NoopWake { fn wake(&self) {} fn wait_until(&self, _: Option<u64>) {} }
        let shared = Arc::new(RuntimeCore::default());
        let (comp_tx, _) = std::sync::mpsc::channel();
        let (ui_tx, _) = std::sync::mpsc::channel();
        let mut router = InputRouter::new(
            Arc::clone(&shared),
            CompSender::new(comp_tx, Arc::new(NoopWake)),
            ShellUiSender::from_channel(ui_tx),
        );
        let l1 = router.store_layout(pub1.to_shell_layout(true), 1, |_| {});

        tracker.revoke(&attachment, true);
        let SampleAction::Place(cmd2) = tracker.begin_sample(&attachment, sample) else {
            panic!("identical rebind after detach must bypass dedupe");
        };
        assert!(cmd2.attach_hierarchy && cmd2.resize_canvas);
        assert!(cmd2.generation > pub1.generation);
        let pub2 = expect_published(tracker.commit_placement(&attachment, cmd2.generation, true));
        assert_eq!(pub2.kind, PublishKind::Rebind);
        assert!(!attachment.present_if_permitted(target1, &mut || panic!("pre-rebind target must be refused")));

        let l2 = router.store_layout(pub2.to_shell_layout(true), 2, |_| {});
        assert_eq!(l2.quarter_turns_since(&l1), 0, "identical rebind must not rotate camera");
        assert_eq!(l2.turned_at, pub2.generation, "identical rebind must raise hit bound to fresh generation");

        let mut content_downs = 0usize;
        let stale_down = RouterInput::touch_frame(
            sample.density,
            vec![ctk_runtime::router::TouchInput {
                slot: 1,
                phase: ctk::PointerPhase::Down,
                position_logical: Some([100.0, 200.0]),
                press_grant: None,
                time: ctk_runtime::router::InputTimestamp::same(3),
            }],
        ).unwrap();
        router.handle(stale_down, |action| {
            if let ctk_runtime::router::RouterAction::ContentTouch(touches) = action {
                content_downs += touches.iter().filter(|t| t.phase == ctk::PointerPhase::Down).count();
            }
        });
        assert_eq!(content_downs, 0, "new press after identical rebind must wait for accepted frame");
    }

    #[test]
    fn detach_in_portrait_turn_attach_in_landscape_preserves_pure_turn_and_rejects_down_while_unavailable() {
        use ctk_runtime::router::{InputRouter, RouterInput};
        use ctk_runtime::state::{CompSender, RuntimeCore, ShellUiSender};

        let attachment = Attachment::default();
        let mut tracker = SampleTracker::default();
        let portrait = sample_portrait();

        let SampleAction::Place(cmd1) = tracker.begin_sample(&attachment, portrait) else { panic!("place portrait") };
        assert_eq!(
            tracker.commit_placement(&attachment, cmd1.generation, false),
            Some(ViewEvent::Revoked { bound: cmd1.generation, detached: false }),
            "failed applyTransactionOnDraw keeps surface unready and reports revocation",
        );
        assert!(attachment.drawable_target().is_none());

        let SampleAction::Place(cmd2) = tracker.begin_sample(&attachment, portrait) else { panic!("retry portrait") };
        assert!(cmd2.attach_hierarchy && cmd2.resize_canvas);
        let pub_a = expect_published(tracker.commit_placement(&attachment, cmd2.generation, true));

        struct NoopWake;
        impl ctk_runtime::platform::LoopWaker for NoopWake { fn wake(&self) {} fn wait_until(&self, _: Option<u64>) {} }
        let shared = Arc::new(RuntimeCore::default());
        let (comp_tx, _) = std::sync::mpsc::channel();
        let (ui_tx, _) = std::sync::mpsc::channel();
        let mut router = InputRouter::new(
            Arc::clone(&shared),
            CompSender::new(comp_tx, Arc::new(NoopWake)),
            ShellUiSender::from_channel(ui_tx),
        );
        let layout_a = router.store_layout(pub_a.to_shell_layout(true), 1, |_| {});

        let mut incomplete = portrait;
        incomplete.placement.physical = [0, 0];
        let SampleAction::Event(ViewEvent::Revoked { bound: revoke_bound, detached: false }) =
            tracker.begin_sample(&attachment, incomplete)
        else { panic!("incomplete revokes") };
        assert!(attachment.drawable_target().is_none());
        let prev = shared.shell.layout.load_full();
        let mut fenced = (*prev).clone();
        fenced.turned_at = fenced.turned_at.max(revoke_bound);
        shared.shell.layout.store(Arc::new(fenced));

        let mut content_downs = 0usize;
        let down = RouterInput::touch_frame(
            portrait.density,
            vec![ctk_runtime::router::TouchInput {
                slot: 2,
                phase: ctk::PointerPhase::Down,
                position_logical: Some([100.0, 200.0]),
                press_grant: None,
                time: ctk_runtime::router::InputTimestamp::same(2),
            }],
        ).unwrap();
        router.handle(down, |action| {
            if let ctk_runtime::router::RouterAction::ContentTouch(touches) = action {
                content_downs += touches.iter().filter(|t| t.phase == ctk::PointerPhase::Down).count();
            }
        });
        assert_eq!(content_downs, 0, "Down must be rejected while display/sample is unavailable");

        assert!(matches!(tracker.revoke(&attachment, true), Some(ViewEvent::Revoked { detached: true, .. })));
        let landscape = sample_landscape(1);
        let SampleAction::Place(cmd3) = tracker.begin_sample(&attachment, landscape) else { panic!("attach landscape") };
        assert!(cmd3.attach_hierarchy && cmd3.resize_canvas);
        let pub_b = expect_published(tracker.commit_placement(&attachment, cmd3.generation, true));
        let layout_b = router.store_layout(pub_b.to_shell_layout(true), 3, |_| {});

        assert_eq!(layout_b.quarter_turns_since(&layout_a), 1, "detach in portrait -> turn -> attach in landscape must keep delta 1 (A -> B, never A -> unknown -> B)");
        assert_eq!(layout_b.turned_at, pub_b.generation);
    }

    #[test]
    fn a_finished_activity_s_late_stop_and_surface_loss_leave_its_relaunched_successor_shown() {
        use ctk_runtime::lifecycle::Lifecycle::{Active, Hidden};
        const ON_CREATE: i32 = 0;
        let current = CurrentActivity::default();
        let (mut lifecycle, mut attached) = (Hidden, false);
        let callbacks = [
            (1, Some(ON_CREATE), None),
            (1, Some(ON_START), None),
            (1, Some(ON_RESUME), None),
            (1, None, Some(true)),
            (1, Some(ON_PAUSE), None),
            (2, Some(ON_CREATE), None),
            (2, Some(ON_START), None),
            (2, Some(ON_RESUME), None),
            (2, None, Some(true)),
            (1, Some(ON_STOP), None),
            (1, None, Some(false)),
        ];
        for (activity, callback, surface) in callbacks {
            if !current.admits(activity) {
                continue;
            }
            if let Some(state) = callback.and_then(from_activity) {
                lifecycle = state;
            }
            if let Some(surface) = surface {
                attached = surface;
            }
        }
        assert_eq!(
            presented(lifecycle, attached),
            Active,
            "Android stops and destroys the finished activity after the relaunched one resumes"
        );
    }

    #[test]
    fn mob_2_activity_callbacks_become_window_lifecycle_states() {
        use ctk_runtime::lifecycle::Lifecycle::{Active, Hidden, Inactive};
        assert_eq!([1, 2, 3, 4, 0].map(super::from_activity), [Some(Inactive), Some(Active), Some(Inactive), Some(Hidden), None]);
    }

    #[test]
    fn mob_2_only_critical_trims_are_critical_memory_pressure() {
        use ctk_runtime::lifecycle::MemoryPressure::{Critical, Moderate};
        assert_eq!([5, 10, 15, 20, 40, 60, 80].map(super::from_trim), [Some(Moderate), Some(Moderate), Some(Critical), None, None, Some(Moderate), Some(Critical)]);
    }

    #[test]
    fn window_focus_loss_without_activity_pause_publishes_unfocused_and_recovers() {
        use ctk_runtime::lifecycle::Lifecycle::{Active, Hidden, Inactive};
        let mut focus = WindowFocusState::default();

        assert_eq!(focus.set_focus(false, Active), Some(false),
            "losing window focus while resumed publishes WindowFocus(false) without waiting for onPause");
        assert_eq!(focus.set_focus(false, Active), None);
        assert_eq!(focus.set_focus(true, Active), Some(true));
        assert_eq!(focus.sync(Inactive), Some(false), "pausing also publishes WindowFocus(false)");
        assert_eq!(focus.set_focus(true, Inactive), None, "gaining focus while inactive stays unfocused");
        assert_eq!(focus.sync(Active), Some(true));
        assert_eq!(focus.sync(Hidden), Some(false));
    }

    #[test]
    fn three_incomplete_samples_in_a_row_send_one_event_and_pre_surface_revokes_are_silent() {
        let attachment = Attachment::default();
        let mut tracker = SampleTracker::default();
        let mut incomplete = sample_portrait();
        incomplete.placement.physical = [0, 0];
        let mut bad_display = sample_portrait();
        bad_display.placement.display_id = -1;
        let mut zero_bounds = sample_portrait();
        zero_bounds.placement.display_bounds = [0, 2280];

        for sample in [incomplete, bad_display, zero_bounds] {
            assert_eq!(
                tracker.begin_sample(&attachment, sample),
                SampleAction::Unchanged,
                "incomplete sample before any surface is permitted must neither mint nor send",
            );
            assert_eq!(tracker.next_generation, 0);
        }
        assert_eq!(tracker.revoke(&attachment, false), None);
        assert_eq!(tracker.next_generation, 0);

        let SampleAction::Place(cmd) = tracker.begin_sample(&attachment, sample_portrait()) else {
            panic!("first complete sample places");
        };
        let published = expect_published(tracker.commit_placement(&attachment, cmd.generation, true));

        let mut bad_rot = sample_portrait();
        bad_rot.placement.rotation = 4;
        let mut zero_density = sample_portrait();
        zero_density.density = 0.0;
        let actions = [
            tracker.begin_sample(&attachment, incomplete),
            tracker.begin_sample(&attachment, bad_rot),
            tracker.begin_sample(&attachment, zero_density),
        ];
        let revokes: Vec<u64> = actions
            .iter()
            .filter_map(|action| match *action {
                SampleAction::Event(ViewEvent::Revoked { bound, detached: false }) => Some(bound),
                _ => None,
            })
            .collect();
        assert_eq!(revokes.len(), 1, "three incomplete samples in a row must send exactly one revoke: {actions:?}");
        assert!(revokes[0] > published.generation);
        assert_eq!(actions[1], SampleAction::Unchanged);
        assert_eq!(actions[2], SampleAction::Unchanged);
        assert_eq!(tracker.next_generation, revokes[0], "second and third incomplete samples must not advance generation");

        let Some(ViewEvent::Revoked { bound: detached, detached: true }) = tracker.revoke(&attachment, true) else {
            panic!("detach must still publish even when already revoked");
        };
        assert!(detached > revokes[0], "detach must still mint a new bound even when already revoked");
    }

    #[test]
    fn first_surface_starts_runtime_only_after_successful_commit_not_surface_changed() {
        use ctk_runtime::platform::FormFactor;

        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../apps/layer-android/gpu/src/main/java/art/capycanvas/ctk/CtkShell.kt");
        let source = std::fs::read_to_string(&path).expect("read CtkShell.kt");
        let surface_changed = source
            .split("override fun surfaceChanged(")
            .nth(1)
            .and_then(|rest| rest.split("override fun surfaceDestroyed(").next())
            .expect("surfaceChanged body");
        assert!(
            !surface_changed.contains("onFirstSurface"),
            "surfaceChanged must not invoke onFirstSurface before a placement commits",
        );
        let after_commit = source
            .split("nativeCommitPlacement(")
            .nth(1)
            .and_then(|rest| rest.split("private fun applyTwoParentTransaction(").next())
            .expect("sampleAndPlace after nativeCommitPlacement");
        assert!(
            after_commit.contains("onFirstSurface"),
            "onFirstSurface must fire only after nativeCommitPlacement commits",
        );

        let attachment = Attachment::default();
        let mut tracker = SampleTracker::default();
        assert!(tracker.initial_view(&attachment).is_none(), "no initial view before first commit");
        let mut tablet = sample_portrait();
        tablet.placement.physical = [1600, 2560];
        tablet.placement.display_bounds = [1600, 2560];
        tablet.density = 2.0;
        tablet.refresh_hz = 120.0;
        let SampleAction::Place(cmd1) = tracker.begin_sample(&attachment, tablet) else { panic!("place tablet") };
        assert!(matches!(tracker.commit_placement(&attachment, cmd1.generation, false), Some(ViewEvent::Revoked { .. })));
        assert!(tracker.initial_view(&attachment).is_none(), "failed commit must not publish an initial view");

        let SampleAction::Place(cmd2) = tracker.begin_sample(&attachment, tablet) else { panic!("retry tablet") };
        let pub1 = expect_published(tracker.commit_placement(&attachment, cmd2.generation, true));
        let (initial, bound, attached) = tracker.initial_view(&attachment).expect("initial view after first commit");
        assert!(attached);
        assert_eq!(initial.generation, pub1.generation);
        assert_eq!(bound, pub1.generation);
        assert_eq!(initial.sample, tablet);
        assert_eq!(FormFactor::from_smallest_display_width(initial.sample.smallest_display_dp()), FormFactor::Tablet);

        let mut with_ime = tablet;
        with_ime.insets.keyboard_px = 420.0;
        let SampleAction::Event(ViewEvent::Published(ime_pub)) = tracker.begin_sample(&attachment, with_ime) else { panic!("ime immediate") };
        let (after_ime, ime_bound, attached_ime) = tracker.initial_view(&attachment).unwrap();
        assert!(attached_ime);
        assert_eq!(after_ime.generation, ime_pub.generation);
        assert_eq!(ime_bound, ime_pub.generation);
        assert_eq!(after_ime.sample, with_ime);

        let Some(ViewEvent::Revoked { bound: detached_gen, detached: true }) = tracker.revoke(&attachment, true) else {
            panic!("detach revokes");
        };
        let (after_detach, detach_bound, attached_after_detach) = tracker.initial_view(&attachment).expect("detach race preserves tablet metrics");
        assert!(!attached_after_detach);
        assert_eq!(after_detach.generation, ime_pub.generation);
        assert_eq!(detach_bound, detached_gen);
        assert_eq!(FormFactor::from_smallest_display_width(after_detach.sample.smallest_display_dp()), FormFactor::Tablet);
        assert_eq!(after_detach.sample.density, 2.0);
        assert_eq!(after_detach.sample.refresh_hz, 120.0);
    }

    #[test]
    fn surface_changed_rotation_ignores_early_display_flip_until_surface_changed_and_places_once_in_predraw() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../apps/layer-android/gpu/src/main/java/art/capycanvas/ctk/CtkShell.kt");
        let source = std::fs::read_to_string(&path).expect("read CtkShell.kt");
        assert!(!source.contains("surfaceAlive"), "surfaceAlive must be replaced by surfaceRotation");
        let surface_changed = source
            .split("override fun surfaceChanged(")
            .nth(1)
            .and_then(|rest| rest.split("override fun surfaceDestroyed(").next())
            .expect("surfaceChanged body");
        assert!(
            !surface_changed.contains("sampleAndPlace"),
            "surfaceChanged must not place; sampleAndPlace runs once in pre-draw",
        );
        let sample_and_place = source
            .split("private fun sampleAndPlace(")
            .nth(1)
            .and_then(|rest| rest.split("private fun applyTwoParentTransaction(").next())
            .expect("sampleAndPlace body");
        assert!(
            sample_and_place.contains("sampleInts[1] = surfaceRotation"),
            "sampleAndPlace must send the surfaceChanged rotation, not raw display.rotation",
        );

        let attachment = Attachment::default();
        let mut tracker = SampleTracker::default();
        let rot1 = sample_landscape(1);
        let SampleAction::Place(cmd1) = tracker.begin_sample(&attachment, rot1) else { panic!("place rot 1") };
        let pub1 = expect_published(tracker.commit_placement(&attachment, cmd1.generation, true));

        let stray_before_surface_changed = tracker.begin_sample(&attachment, rot1);
        assert_eq!(
            stray_before_surface_changed,
            SampleAction::Unchanged,
            "stray traversal between display flip and surfaceChanged carries old rotation and changes nothing",
        );
        assert_eq!(attachment.drawable_target(), Some(DrawableTarget { generation: pub1.generation, quarter_turns: 1 }));

        let rot3 = sample_landscape(3);
        let SampleAction::Place(cmd3) = tracker.begin_sample(&attachment, rot3) else {
            panic!("pre-draw after surfaceChanged observes new rotation 3");
        };
        assert!(!cmd3.attach_hierarchy && !cmd3.resize_canvas);
        let pub3 = expect_published(tracker.commit_placement(&attachment, cmd3.generation, true));
        assert_eq!(pub3.sample.placement.rotation, 3);
    }

    #[test]
    fn fault1_connect_between_begin_and_commit_keeps_published_epoch_so_pending_placement_is_not_discarded() {
        let attachment = Attachment::default();
        let mut tracker = SampleTracker::default();
        let sample_a = sample_portrait();
        let SampleAction::Place(cmd_a) = tracker.begin_sample(&attachment, sample_a) else { panic!("place A") };
        let pub_a = expect_published(tracker.commit_placement(&attachment, cmd_a.generation, true));

        let mut sample_b = sample_portrait();
        sample_b.placement.physical = [1080, 2000];
        let SampleAction::Place(cmd_b) = tracker.begin_sample(&attachment, sample_b) else { panic!("place B") };
        assert!(cmd_b.generation > pub_a.generation);

        let (initial, bound, attached) = tracker.initial_view(&attachment).expect("initial view while B pending");
        assert!(!attached, "pending placement is not drawable yet");
        assert_eq!(initial.sample, sample_a);
        assert_eq!(initial.generation, pub_a.generation, "bootstrap must keep A's published epoch below pending B");
        assert_eq!(bound, cmd_b.generation, "outstanding pending number serves as admission bound until B commits");

        let pub_b = expect_published(tracker.commit_placement(&attachment, cmd_b.generation, true));
        assert!(pub_b.generation > initial.generation);
    }

    #[test]
    fn fault2_failed_resize_then_return_to_previous_size_reasserts_buffer_size() {
        let attachment = Attachment::default();
        let mut tracker = SampleTracker::default();
        let sample_a = sample_portrait();
        let SampleAction::Place(cmd_a) = tracker.begin_sample(&attachment, sample_a) else { panic!("place A") };
        let _ = expect_published(tracker.commit_placement(&attachment, cmd_a.generation, true));

        let mut sample_b = sample_portrait();
        sample_b.placement.physical = [1080, 2000];
        let SampleAction::Place(cmd_b) = tracker.begin_sample(&attachment, sample_b) else { panic!("place B") };
        assert!(cmd_b.resize_canvas);
        assert_eq!(
            tracker.commit_placement(&attachment, cmd_b.generation, false),
            Some(ViewEvent::Revoked { bound: cmd_b.generation, detached: false }),
        );

        let SampleAction::Place(cmd_a2) = tracker.begin_sample(&attachment, sample_a) else { panic!("return to A must place") };
        assert!(
            cmd_a2.resize_canvas,
            "returning to A after a failed resize B must reassert buffer size because Kotlin applied setBufferSize(B) directly",
        );
        assert!(tracker.commit_placement(&attachment, cmd_b.generation, false).is_none());
        let _ = expect_published(tracker.commit_placement(&attachment, cmd_a2.generation, true));
    }

    #[test]
    fn fault4_origin_move_placement_dismisses_tooltip_unlike_insets_only_update() {
        let attachment = Attachment::default();
        let mut tracker = SampleTracker::default();
        let sample_a = sample_portrait();
        let SampleAction::Place(cmd_a) = tracker.begin_sample(&attachment, sample_a) else { panic!("place A") };
        let _ = expect_published(tracker.commit_placement(&attachment, cmd_a.generation, true));

        let mut moved = sample_a;
        moved.placement.root_origin = [40, 80];
        let SampleAction::Place(cmd_m) = tracker.begin_sample(&attachment, moved) else {
            panic!("origin move requires a new placement transaction");
        };
        let pub_m = expect_published(tracker.commit_placement(&attachment, cmd_m.generation, true));
        assert_eq!(pub_m.kind, PublishKind::Placement);
        assert_ne!(pub_m.kind, PublishKind::Metrics, "origin-move placement hides tooltip in Kotlin so shell must close tooltip too");
        assert_eq!(pub_m.to_shell_layout(true).turned_at, 0, "ordinary placement does not unconditionally raise turned_at");

        let mut with_ime = moved;
        with_ime.insets.keyboard_px = 120.0;
        let SampleAction::Event(ViewEvent::Published(pub_ime)) = tracker.begin_sample(&attachment, with_ime) else {
            panic!("insets-only update publishes metrics immediately");
        };
        assert_eq!(pub_ime.kind, PublishKind::Metrics, "metrics-only update leaves tooltip open");
    }

    #[test]
    fn sample_action_encoding_distinguishes_unchanged_metrics_revoked_and_placement() {
        let attachment = Attachment::default();
        let mut tracker = SampleTracker::default();
        let sample = sample_portrait();

        let place = tracker.begin_sample(&attachment, sample);
        let SampleAction::Place(cmd) = place else { panic!("initial sample places") };
        let place_encoded = encode_sample_action(place).expect("place returns array");
        assert_eq!(place_encoded.len(), 14);
        assert_eq!(place_encoded[0], cmd.generation as i64);
        let _ = expect_published(tracker.commit_placement(&attachment, cmd.generation, true));

        let unchanged = tracker.begin_sample(&attachment, sample);
        assert_eq!(unchanged, SampleAction::Unchanged);
        assert_eq!(encode_sample_action(unchanged), None);

        let mut metrics = sample;
        metrics.insets.keyboard_px = 180.0;
        let metrics_action = tracker.begin_sample(&attachment, metrics);
        let SampleAction::Event(ViewEvent::Published(published)) = metrics_action else {
            panic!("keyboard change publishes metrics");
        };
        assert_eq!(published.kind, PublishKind::Metrics);
        assert_eq!(encode_sample_action(metrics_action), Some(vec![published.generation as i64]));

        let mut incomplete = metrics;
        incomplete.placement.physical = [0, 0];
        let revoked = tracker.begin_sample(&attachment, incomplete);
        assert!(matches!(revoked, SampleAction::Event(ViewEvent::Revoked { .. })));
        assert_eq!(encode_sample_action(revoked), Some(vec![0]));
    }

    #[test]
    fn window_slot_and_attachment_revoke_before_replacing_native_window() {
        let attachment = Attachment::default();
        let slot = WindowSlot::new(101usize);
        let first = DrawableTarget { generation: 1, quarter_turns: 0 };
        attachment.permit(first);
        let mut ran = 0;
        assert!(attachment.present_if_permitted(first, &mut || ran += 1));
        assert_eq!((ran, slot.current(), slot.generation()), (1, 101, 0));

        assert!(attachment.revoke());
        let (old, generation) = slot.replace(202usize);
        assert_eq!((old, generation, slot.current(), slot.generation()), (101, 1, 202, 1));
        assert!(!attachment.present_if_permitted(first, &mut || ran += 1));
        assert_eq!(ran, 1);

        let second = DrawableTarget { generation: 2, quarter_turns: 1 };
        attachment.permit(second);
        assert!(attachment.present_if_permitted(second, &mut || ran += 1));
        assert_eq!(ran, 2);
    }

    #[test]
    fn window_use_does_not_block_sampling_permit_or_revoke_while_revoke_and_wait_drains_in_flight_work() {
        use std::sync::mpsc::{self, RecvTimeoutError};
        use std::time::Duration;

        let attachment = Arc::new(Attachment::default());
        let mut tracker = SampleTracker::default();
        let SampleAction::Place(cmd1) = tracker.begin_sample(&attachment, sample_portrait()) else {
            panic!("initial sample places");
        };
        let pub1 = expect_published(tracker.commit_placement(&attachment, cmd1.generation, true));
        let t1 = DrawableTarget { generation: pub1.generation, quarter_turns: 0 };
        let events = Arc::new(Mutex::new(Vec::new()));

        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let worker = std::thread::spawn({
            let (attachment, events) = (Arc::clone(&attachment), Arc::clone(&events));
            move || {
                attachment.use_window_if_permitted(t1, &mut || {
                    entered_tx.send(()).unwrap();
                    release_rx.recv().unwrap();
                    events.lock().unwrap().push("window-end");
                })
            }
        });
        entered_rx.recv_timeout(Duration::from_secs(2)).unwrap();

        let (ui_done_tx, ui_done_rx) = mpsc::channel();
        let ui_thread = std::thread::spawn({
            let attachment = Arc::clone(&attachment);
            move || {
                assert_eq!(attachment.drawable_target(), Some(t1));
                let SampleAction::Place(cmd2) = tracker.begin_sample(&attachment, sample_landscape(1)) else {
                    panic!("landscape sample places");
                };
                assert!(attachment.drawable_target().is_none());
                let pub2 = expect_published(tracker.commit_placement(&attachment, cmd2.generation, true));
                let t2 = DrawableTarget { generation: pub2.generation, quarter_turns: 1 };
                assert_eq!(attachment.drawable_target(), Some(t2));
                assert!(attachment.revoke());
                assert!(attachment.drawable_target().is_none());
                let t3 = DrawableTarget { generation: pub2.generation + 1, quarter_turns: 1 };
                attachment.permit(t3);
                assert_eq!(attachment.drawable_target(), Some(t3));
                ui_done_tx.send(t3).unwrap();
            }
        });
        let t3 = ui_done_rx.recv_timeout(Duration::from_secs(2)).expect("sampling, drawable_target, permit, and revoke must not wait on window_use");
        ui_thread.join().unwrap();

        let (revoked_tx, revoked_rx) = mpsc::channel();
        let (wait_done_tx, wait_done_rx) = mpsc::channel();
        let waiter = std::thread::spawn({
            let (attachment, events) = (Arc::clone(&attachment), Arc::clone(&events));
            move || {
                assert!(attachment.revoke());
                revoked_tx.send(()).unwrap();
                attachment.wait_window_idle();
                events.lock().unwrap().push("wait-returned");
                wait_done_tx.send(()).unwrap();
            }
        });
        revoked_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(wait_done_rx.recv_timeout(Duration::from_millis(50)), Err(RecvTimeoutError::Timeout));

        release_tx.send(()).unwrap();
        assert!(worker.join().unwrap());
        wait_done_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        waiter.join().unwrap();
        assert_eq!(*events.lock().unwrap(), ["window-end", "wait-returned"]);
        assert!(!attachment.use_window_if_permitted(t1, &mut || panic!("old target must not start after revoke-and-wait")));
        assert!(!attachment.use_window_if_permitted(t3, &mut || panic!("revoked target must not start after revoke-and-wait")));

        let slot = Arc::new(WindowSlot::new(101usize));
        let t4 = DrawableTarget { generation: t3.generation + 1, quarter_turns: 1 };
        attachment.permit(t4);
        let (entered2_tx, entered2_rx) = mpsc::channel();
        let (release2_tx, release2_rx) = mpsc::channel::<()>();
        let worker2 = std::thread::spawn({
            let (attachment, slot) = (Arc::clone(&attachment), Arc::clone(&slot));
            move || {
                let mut seen = None;
                let ran = attachment.use_window_if_permitted(t4, &mut || {
                    entered2_tx.send(()).unwrap();
                    release2_rx.recv().unwrap();
                    seen = Some(slot.current());
                });
                (ran, seen)
            }
        });
        entered2_rx.recv_timeout(Duration::from_secs(2)).unwrap();

        let (replace_done_tx, replace_done_rx) = mpsc::channel();
        let replacer = std::thread::spawn({
            let (attachment, slot) = (Arc::clone(&attachment), Arc::clone(&slot));
            move || {
                assert!(attachment.revoke());
                let (old, generation) = attachment.with_window_idle(|| slot.replace(202usize));
                replace_done_tx.send((old, generation)).unwrap();
            }
        });
        assert_eq!(replace_done_rx.recv_timeout(Duration::from_millis(50)), Err(RecvTimeoutError::Timeout));
        release2_tx.send(()).unwrap();
        assert_eq!(worker2.join().unwrap(), (true, Some(101usize)));
        assert_eq!(replace_done_rx.recv_timeout(Duration::from_secs(2)).unwrap(), (101usize, 1));
        replacer.join().unwrap();
        assert_eq!((slot.current(), slot.generation()), (202usize, 1));
        assert!(!attachment.use_window_if_permitted(t4, &mut || panic!("replaced target must not start")));
    }
}

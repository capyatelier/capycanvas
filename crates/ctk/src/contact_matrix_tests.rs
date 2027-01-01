use ctk_scene::{Rect, ScrollNode, ScrollTree, Size, SyncedScrollOffset, TransformId};

use crate::component::{Component, ComponentInput, Components, GestureOffers};
use crate::dispatch::{
    MouseButton, PalmPolicy, PointerEvent, PointerPhase, PointerSource, button_pointer_update,
};
use crate::hit::{OwnedHits, RoutedHit};
use crate::host::{
    WindowOutcome, WindowShell, close_menu_popup, dispatch_pointer_event, dispatch_timers,
    open_menu_popup, popup_pointer_click,
};
use crate::overlay::stack::PopupItemSpec;
use crate::paint::PaintCtx;
use crate::pointer::LONG_PRESS_NS;
use crate::style::{DefaultClass, DefaultTheme, MenuCatalog, SurfaceTone, TooltipCatalog};
use crate::text_edit::KeyModifiers;
use crate::update::{Update, UpdateOp};
use crate::widget::scrollbar::{ScrollAreaKey, ScrollBinding};
use crate::{BuildInputs, Interaction, Pickup, ScrollView, SliderController};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum MatrixOwner {
    Header,
    Toolbar,
    Slider,
    Scroller,
    Drag,
    Popup,
    Modal,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum MatrixTarget {
    Tab,
    Tile,
    SliderTrack,
    ScrollRow,
    ImmediateDrag,
    ModalButton,
    ModalBackdrop,
    WinMin,
    WinMax,
    WinClose,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MatrixMsg {
    TabClicked,
    TabContextHeld,
    TileClicked,
    TileTooltipHeld,
    SliderMoved(i32),
    SliderFinished,
    SliderCancelled,
    ScrollRowClicked,
    DragStarted,
    DragFinished,
    ModalClicked,
    MenuItemClicked(u8),
}

struct MatrixComponent {
    owner: MatrixOwner,
    slider: SliderController<u8>,
    scroll: ScrollView,
    drag_origin: Option<[f32; 2]>,
    dragging: bool,
}

impl MatrixComponent {
    fn new(owner: MatrixOwner) -> Self {
        Self {
            owner,
            slider: SliderController::new(),
            scroll: ScrollView::new(ScrollAreaKey(1)),
            drag_origin: None,
            dragging: false,
        }
    }
}

struct MatrixCtx {
    scroll_binding: ScrollBinding,
}

impl Default for MatrixCtx {
    fn default() -> Self {
        let mut scrolls = ScrollTree::new();
        let scroll_id = scrolls.push(ScrollNode {
            offset: SyncedScrollOffset::new([0.0, 0.0]),
            content_size: Size::new(120.0, 420.0),
            viewport_size: Size::new(120.0, 120.0),
            transform: TransformId::ROOT,
        });
        Self {
            scroll_binding: ScrollBinding {
                built_offset_y: 0.0,
                scroll_id,
                transform_id: TransformId::ROOT,
                viewport_rect: Rect::new(220.0, 80.0, 120.0, 120.0),
                max_scroll_y: 300.0,
                axis: contact_gestures::Axis::Vertical,
            },
        }
    }
}

impl Component for MatrixComponent {
    type Key = MatrixOwner;
    type BuildCtx<'a> = ();
    type EventCtx<'a> = MatrixCtx;
    type Target = MatrixTarget;
    type Msg = MatrixMsg;

    fn key(&self) -> Self::Key {
        self.owner
    }

    fn holds_for_context(_ctx: &Self::EventCtx<'_>, target: &Self::Target) -> bool {
        *target == MatrixTarget::Tab
    }

    fn holds_for_tooltip(_ctx: &Self::EventCtx<'_>, target: &Self::Target) -> bool {
        *target == MatrixTarget::Tile
    }

    fn scroll_area(ctx: &Self::EventCtx<'_>, target: &Self::Target) -> Option<ScrollBinding> {
        (*target == MatrixTarget::ScrollRow).then_some(ctx.scroll_binding)
    }

    fn scroll_view<'a, 'b>(
        &'a mut self,
        _ctx: &'a mut Self::EventCtx<'b>,
        target: &Self::Target,
    ) -> Option<&'a mut ScrollView> {
        (*target == MatrixTarget::ScrollRow).then_some(&mut self.scroll)
    }

    fn gesture_offers(
        _ctx: &Self::EventCtx<'_>,
        target: &Self::Target,
        event: &PointerEvent,
        _rect: Rect,
    ) -> crate::LeafOffers {
        match target {
            MatrixTarget::Tile => GestureOffers::TAP.into(),
            MatrixTarget::ScrollRow => GestureOffers::TAP_YIELDING_DRAGS.into(),
            MatrixTarget::ImmediateDrag => Pickup::Immediate.offers().into(),
            MatrixTarget::SliderTrack => GestureOffers::yielding_in_scroll(event.source, GestureOffers::TAP | GestureOffers::adjust(crate::DragClaim::Horizontal)).into(),
            _ => crate::LeafOffers::NONE,
        }
    }

    fn build(&mut self, _ctx: &mut BuildInputs<'_, '_, Self>, _out: &mut PaintCtx<'_, Self::Target, Self::Key>) {}

    fn handle(
        &mut self,
        _ctx: &mut Self::EventCtx<'_>,
        hit: Option<&RoutedHit<Self::Target, Self::Key>>,
        hit_rect: Rect,
        input: ComponentInput<'_, Self::Target, Self::Key>,
    ) -> Update<Self::Msg> {
        let target = hit.map(|h| h.target);
        match (self.owner, input) {
            (MatrixOwner::Header, ComponentInput::LongPress(_)) => {
                Update::intent(MatrixMsg::TabContextHeld)
            }
            (MatrixOwner::Toolbar, ComponentInput::LongPress(_)) => {
                Update::intent(MatrixMsg::TileTooltipHeld)
            }
            (MatrixOwner::Header, ComponentInput::Pointer(ev, _)) if target == Some(MatrixTarget::Tab) => {
                button_pointer_update(ev, || Update::intent(MatrixMsg::TabClicked))
            }
            (MatrixOwner::Toolbar, ComponentInput::Pointer(ev, _)) if target == Some(MatrixTarget::Tile) => {
                button_pointer_update(ev, || Update::intent(MatrixMsg::TileClicked))
            }
            (MatrixOwner::Scroller, ComponentInput::Pointer(ev, _))
                if target == Some(MatrixTarget::ScrollRow) =>
            {
                button_pointer_update(ev, || Update::intent(MatrixMsg::ScrollRowClicked))
            }
            (MatrixOwner::Modal, ComponentInput::Pointer(ev, _))
                if target == Some(MatrixTarget::ModalButton) =>
            {
                button_pointer_update(ev, || Update::intent(MatrixMsg::ModalClicked))
            }
            (MatrixOwner::Modal, ComponentInput::Pointer(ev, _))
                if target == Some(MatrixTarget::ModalBackdrop) =>
            {
                if ev.phase == PointerPhase::Down {
                    Update::consumed()
                } else {
                    Update::ignored()
                }
            }
            (MatrixOwner::Slider, ComponentInput::Pointer(ev, _)) => match ev.phase {
                PointerPhase::Down => {
                    let press = ev.press_or_alloc();
                    let (drag, fill) = crate::component::TrackDrag::begin(hit_rect, false, false, ev);
                    let v = self.slider.begin_drag(press, 1, 0.5, fill, drag, |f| f);
                    Update::intent(MatrixMsg::SliderMoved((v * 100.0).round() as i32)).with_capture()
                }
                PointerPhase::Move => {
                    if let Some(press) = self.slider.resolve(ev)
                        && let Some((_, v)) = self.slider.move_drag(press, ev, |_, _, f| f)
                    {
                        Update::intent(MatrixMsg::SliderMoved((v * 100.0).round() as i32))
                    } else {
                        Update::consumed()
                    }
                }
                PointerPhase::Up => {
                    if let Some(press) = self.slider.resolve(ev) {
                        let _ = self.slider.end_drag(press, ev, 0, |_, _, f| f);
                    }
                    Update::intent(MatrixMsg::SliderFinished)
                }
                PointerPhase::Cancel | PointerPhase::Leave => {
                    if let Some(press) = self.slider.resolve(ev) {
                        let _ = self.slider.cancel_press(press);
                    }
                    Update::intent(MatrixMsg::SliderCancelled)
                }
            },
            (MatrixOwner::Drag, ComponentInput::Pointer(ev, _)) => match ev.phase {
                PointerPhase::Down => {
                    self.drag_origin = Some(ev.pos);
                    self.dragging = false;
                    Update::consumed().with_capture()
                }
                PointerPhase::Move => {
                    if !self.dragging
                        && self.drag_origin.is_some_and(|origin| ev.moved_past(origin))
                    {
                        self.dragging = true;
                        return Update::intent(MatrixMsg::DragStarted);
                    }
                    Update::consumed()
                }
                PointerPhase::Up => {
                    let finished = std::mem::take(&mut self.dragging);
                    self.drag_origin = None;
                    if finished {
                        Update::intent(MatrixMsg::DragFinished)
                    } else {
                        Update::consumed()
                    }
                }
                PointerPhase::Cancel | PointerPhase::Leave => {
                    self.drag_origin = None;
                    self.dragging = false;
                    Update::consumed()
                }
            },
            _ => Update::ignored(),
        }
    }
}

struct MatrixRig {
    components: Components<MatrixComponent>,
    shell: WindowShell<u8, u8, MatrixTarget, MatrixOwner>,
    hits: OwnedHits<MatrixTarget, MatrixOwner>,
    viewport: [f32; 2],
    theme: DefaultTheme,
    events: Vec<MatrixMsg>,
    menu_clicks: Vec<u8>,
    blocked_popup_contact: Option<(PointerSource, Option<ctk_scene::SurfaceId>)>,
}

const TAB_RECT: Rect = Rect::new(100.0, 10.0, 80.0, 28.0);
const TILE_RECT: Rect = Rect::new(10.0, 80.0, 44.0, 44.0);
const SLIDER_RECT: Rect = Rect::new(10.0, 160.0, 180.0, 24.0);
const SCROLL_RECT: Rect = Rect::new(220.0, 80.0, 120.0, 120.0);
const DRAG_RECT: Rect = Rect::new(360.0, 80.0, 80.0, 32.0);
const MODAL_BTN_RECT: Rect = Rect::new(200.0, 240.0, 100.0, 36.0);
const MODAL_BACKDROP_RECT: Rect = Rect::new(0.0, 0.0, 600.0, 400.0);
const EMPTY_POS: [f32; 2] = [520.0, 350.0];

fn center(r: Rect) -> [f32; 2] {
    [r.x + r.width * 0.5, r.y + r.height * 0.5]
}

impl MatrixRig {
    fn new(modal: bool) -> Self {
        let mut components = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        for owner in [
            MatrixOwner::Header,
            MatrixOwner::Toolbar,
            MatrixOwner::Slider,
            MatrixOwner::Scroller,
            MatrixOwner::Drag,
            MatrixOwner::Popup,
            MatrixOwner::Modal,
        ] {
            components.push(MatrixComponent::new(owner));
        }
        let mut hits = OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
        if modal {
            hits.push(MODAL_BACKDROP_RECT, true, None, MatrixOwner::Modal, MatrixTarget::ModalBackdrop);
            hits.push(MODAL_BTN_RECT, true, None, MatrixOwner::Modal, MatrixTarget::ModalButton);
        } else {
            hits.push(TAB_RECT, true, None, MatrixOwner::Header, MatrixTarget::Tab);
            hits.push(TILE_RECT, true, None, MatrixOwner::Toolbar, MatrixTarget::Tile);
            hits.push(SLIDER_RECT, true, None, MatrixOwner::Slider, MatrixTarget::SliderTrack);
            hits.push(SCROLL_RECT, true, None, MatrixOwner::Scroller, MatrixTarget::ScrollRow);
            hits.push(DRAG_RECT, true, None, MatrixOwner::Drag, MatrixTarget::ImmediateDrag);
        }
        let mut shell = WindowShell::new(
            MatrixOwner::Header,
            MatrixOwner::Popup,
            [MatrixTarget::WinMin, MatrixTarget::WinMax, MatrixTarget::WinClose], ctk_scene::CornerCurve::SQUIRCLE);
        shell.popups.set_viewport(Rect::new(0.0, 0.0, 600.0, 400.0));
        Self {
            components,
            shell,
            hits,
            viewport: [600.0, 400.0],
            theme: DefaultTheme::light(),
            events: Vec::new(),
            menu_clicks: Vec::new(),
            blocked_popup_contact: None,
        }
    }

    fn hover(&mut self, source: PointerSource, pos: Option<[f32; 2]>, now_ns: u64) {
        let tip_style = self.theme.tooltip_style(DefaultClass, SurfaceTone::Opaque);
        let _ = self.shell.dispatch_hover::<MatrixComponent, MatrixMsg>(
            &mut self.components,
            &self.hits,
            false,
            pos,
            Some(source),
            KeyModifiers::default(),
            &[],
            0,
            now_ns,
            &tip_style,
            |_| None,
        );
    }

    fn pointer(&mut self, source: PointerSource, phase: PointerPhase, pos: [f32; 2], ns: u64) -> WindowOutcome<MatrixMsg> {
        let ev = PointerEvent::from_source(source, phase, pos, self.viewport, ns).with_device_ns(ns);
        let mut popup_state = ctk_scene::PopupPressState::NONE;
        if let Some((blocked, pending_up)) = self.blocked_popup_contact
            && blocked == source
        {
            if matches!(phase, PointerPhase::Up | PointerPhase::Cancel) {
                self.blocked_popup_contact = None;
                if phase == PointerPhase::Up && let Some(id) = pending_up && id.owner == ctk_scene::SurfaceOwner::Menu {
                    let mut close_out = WindowOutcome::default();
                    close_menu_popup(&mut self.components, &mut self.shell, ns, &mut close_out, |_| MatrixCtx::default());
                }
            }
            return WindowOutcome { consumed: true, ..Default::default() };
        }
        if phase == PointerPhase::Down
            && let Some(entry) = self.shell.popups.menu_surface_entry(None)
            && self.shell.popups.hit_pane(pos).is_none()
        {
            let kind = match source {
                PointerSource::Mouse { .. } => ctk_scene::HitPointerKind::Mouse,
                PointerSource::Touch { .. } => ctk_scene::HitPointerKind::Touch,
                PointerSource::Pen { .. } => ctk_scene::HitPointerKind::Pen,
            };
            let decision = ctk_scene::decide_popups(
                &[entry],
                ctk_scene::SurfacePress::control(None, None, kind, source.is_primary()),
                &[],
            );
            popup_state = decision.state;
            if decision.down.contains(&entry.id) {
                let mut close_out = WindowOutcome::default();
                close_menu_popup(&mut self.components, &mut self.shell, ns, &mut close_out, |_| MatrixCtx::default());
            }
            let pending_up = decision.up.first().copied();
            if decision.blocks_target {
                self.blocked_popup_contact = Some((source, pending_up));
                return WindowOutcome { consumed: true, ..Default::default() };
            }
        }
        let press = self.hits.resolve_press(ev.pos, &[], Some(ev.source)).with_popup_state(popup_state);
        let out = dispatch_pointer_event(&mut self.components, press, &mut self.shell, ev, |_, _| MatrixCtx::default());
        for op in &out.ops {
            if let UpdateOp::Intent(msg) = op {
                self.events.push(*msg);
            }
        }
        out
    }

    fn tick(&mut self, now_ns: u64) -> crate::TimerDispatch<MatrixMsg> {
        let tip_style = self.theme.tooltip_style(DefaultClass, SurfaceTone::Opaque);
        let out = dispatch_timers(&mut self.components, &mut self.shell, now_ns, &tip_style, |_| MatrixCtx::default());
        for (_, g) in &out.gestures {
            for op in &g.ops {
                if let UpdateOp::Intent(msg) = op {
                    self.events.push(*msg);
                }
            }
        }
        for op in &out.general.ops {
            if let UpdateOp::Intent(msg) = op {
                self.events.push(*msg);
            }
        }
        out
    }

    fn open_menu(&mut self, now_ns: u64) {
        let style = self.theme.menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::default());
        let mut out = WindowOutcome::default();
        open_menu_popup(
            &mut self.components,
            &mut self.shell,
            1u8,
            "Workspaces".into(),
            vec![vec![
                PopupItemSpec::command("Sketch", Some(1u8)),
                PopupItemSpec::command("Paint", Some(2u8)),
            ]],
            TAB_RECT,
            &style,
            now_ns,
            None,
            &mut out,
            |_| MatrixCtx::default(),
        );
    }

    fn click_menu(&mut self, _source: PointerSource, item_index: usize, now_ns: u64) {
        let viewport = self.shell.popups.viewport();
        let menu = self.shell.popups.top_menu().expect("menu open");
        let placed = menu.placed_rect(viewport);
        let rect = menu.items[item_index].rect;
        let world = [
            placed.x + rect.x + rect.width * 0.5,
            placed.y + rect.y + rect.height * 0.5,
        ];
        let out = popup_pointer_click(
            &mut self.components,
            &mut self.shell,
            world,
            now_ns,
            MatrixMsg::MenuItemClicked,
            |_| MatrixCtx::default(),
        );
        for op in out.ops {
            if let UpdateOp::Intent(MatrixMsg::MenuItemClicked(id)) = op {
                self.menu_clicks.push(id);
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Step {
    Hover(PointerSource, Option<[f32; 2]>, u64),
    Ptr(PointerSource, PointerPhase, [f32; 2], u64),
    Tick(u64),
    OpenMenu(u64),
    MenuClick(PointerSource, usize, u64),
}

struct MatrixRow {
    name: &'static str,
    modal: bool,
    steps: Vec<Step>,
    expected_events: &'static [MatrixMsg],
    expected_menu_clicks: &'static [u8],
    expect_menu_open: bool,
    expect_capture_after: bool,
}

#[test]
fn contact_matrix_table_enforces_independent_lanes_and_palm_policy() {
    use MatrixMsg::*;
    use PointerPhase::*;
    let pen = PointerSource::Pen { tool_id: 7 };
    let mouse = PointerSource::Mouse { button: MouseButton::Primary };
    let touch1 = PointerSource::Touch { id: 1 };
    let touch2 = PointerSource::Touch { id: 2 };
    let tab = center(TAB_RECT);
    let tile = center(TILE_RECT);
    let slider = center(SLIDER_RECT);
    let scroll = center(SCROLL_RECT);
    let drag = center(DRAG_RECT);
    let modal_btn = center(MODAL_BTN_RECT);
    let ms = |v: u64| v * 1_000_000;

    let rows: Vec<MatrixRow> = vec![
        MatrixRow {
            name: "row 1: pen hover then tap with 5px jitter within slop activates tab",
            modal: false,
            steps: vec![
                Step::Hover(pen, Some(tab), ms(1)),
                Step::Ptr(pen, Down, tab, ms(10)),
                Step::Ptr(pen, Move, [tab[0] + 4.0, tab[1] + 3.0], ms(18)),
                Step::Ptr(pen, Up, [tab[0] + 4.0, tab[1] + 3.0], ms(26)),
            ],
            expected_events: &[TabClicked],
            expected_menu_clicks: &[],
            expect_menu_open: false,
            expect_capture_after: false,
        },
        MatrixRow {
            name: "row 2: pen leaving control expanded bounds suppresses tap",
            modal: false,
            steps: vec![
                Step::Ptr(pen, Down, tab, ms(10)),
                Step::Ptr(pen, Move, [TAB_RECT.max_x() + 12.0, tab[1]], ms(20)),
                Step::Ptr(pen, Up, [TAB_RECT.max_x() + 12.0, tab[1]], ms(30)),
            ],
            expected_events: &[],
            expected_menu_clicks: &[],
            expect_menu_open: false,
            expect_capture_after: false,
        },
        MatrixRow {
            name: "row 3: pen long press opens context and suppresses release click",
            modal: false,
            steps: vec![
                Step::Ptr(pen, Down, tab, ms(10)),
                Step::Tick(ms(10) + LONG_PRESS_NS),
                Step::Ptr(pen, Up, tab, ms(10) + LONG_PRESS_NS + ms(20)),
            ],
            expected_events: &[TabContextHeld],
            expected_menu_clicks: &[],
            expect_menu_open: false,
            expect_capture_after: false,
        },
        MatrixRow {
            name: "row 4: pen drags immediate drag source past slop",
            modal: false,
            steps: vec![
                Step::Ptr(pen, Down, drag, ms(10)),
                Step::Ptr(pen, Move, [drag[0] + 14.0, drag[1]], ms(20)),
                Step::Ptr(pen, Move, [drag[0] + 28.0, drag[1]], ms(30)),
                Step::Ptr(pen, Up, [drag[0] + 28.0, drag[1]], ms(40)),
            ],
            expected_events: &[DragStarted, DragFinished],
            expected_menu_clicks: &[],
            expect_menu_open: false,
            expect_capture_after: false,
        },
        MatrixRow {
            name: "row 5a: pen tap inside scroll area within slop activates child",
            modal: false,
            steps: vec![
                Step::Ptr(pen, Down, scroll, ms(10)),
                Step::Ptr(pen, Move, [scroll[0] + 3.0, scroll[1] + 2.0], ms(18)),
                Step::Ptr(pen, Up, [scroll[0] + 3.0, scroll[1] + 2.0], ms(26)),
            ],
            expected_events: &[ScrollRowClicked],
            expected_menu_clicks: &[],
            expect_menu_open: false,
            expect_capture_after: false,
        },
        MatrixRow {
            name: "row 5b: pen drag beyond slop inside scroll area cancels child tap",
            modal: false,
            steps: vec![
                Step::Ptr(pen, Down, scroll, ms(10)),
                Step::Ptr(pen, Move, [scroll[0], scroll[1] + 24.0], ms(20)),
                Step::Ptr(pen, Up, [scroll[0], scroll[1] + 24.0], ms(30)),
            ],
            expected_events: &[],
            expected_menu_clicks: &[],
            expect_menu_open: false,
            expect_capture_after: false,
        },
        MatrixRow {
            name: "row 6a: single touch tap activates without pen",
            modal: false,
            steps: vec![
                Step::Ptr(touch1, Down, tile, ms(10)),
                Step::Ptr(touch1, Up, tile, ms(40)),
            ],
            expected_events: &[TileClicked],
            expected_menu_clicks: &[],
            expect_menu_open: false,
            expect_capture_after: false,
        },
        MatrixRow {
            name: "row 6b: single touch hold opens tooltip without pen",
            modal: false,
            steps: vec![
                Step::Ptr(touch1, Down, tile, ms(10)),
                Step::Tick(ms(10) + LONG_PRESS_NS),
                Step::Ptr(touch1, Up, tile, ms(10) + LONG_PRESS_NS + ms(20)),
            ],
            expected_events: &[TileTooltipHeld],
            expected_menu_clicks: &[],
            expect_menu_open: false,
            expect_capture_after: false,
        },
        MatrixRow {
            name: "row 9: touch resting on mounted tooltip tile then pen taps tab",
            modal: false,
            steps: vec![
                Step::Ptr(touch1, Down, tile, ms(10)),
                Step::Ptr(pen, Down, tab, ms(30)),
                Step::Ptr(pen, Move, [tab[0] + 3.0, tab[1] + 2.0], ms(40)),
                Step::Ptr(pen, Up, [tab[0] + 3.0, tab[1] + 2.0], ms(50)),
                Step::Ptr(touch1, Up, tile, ms(80)),
            ],
            expected_events: &[TabClicked],
            expected_menu_clicks: &[],
            expect_menu_open: false,
            expect_capture_after: false,
        },
        MatrixRow {
            name: "row 10: touch resting on slider then pen taps tab cancels slider",
            modal: false,
            steps: vec![
                Step::Ptr(touch1, Down, slider, ms(10)),
                Step::Ptr(pen, Down, tab, ms(30)),
                Step::Ptr(pen, Up, tab, ms(50)),
                Step::Ptr(touch1, Move, [slider[0] + 40.0, slider[1]], ms(60)),
                Step::Ptr(touch1, Up, [slider[0] + 40.0, slider[1]], ms(70)),
            ],
            expected_events: &[SliderMoved(50), SliderCancelled, TabClicked],
            expected_menu_clicks: &[],
            expect_menu_open: false,
            expect_capture_after: false,
        },
        MatrixRow {
            name: "row 10: touch dragging slider then pen taps tab drops slider",
            modal: false,
            steps: vec![
                Step::Ptr(touch1, Down, slider, ms(10)),
                Step::Ptr(touch1, Move, [slider[0] + 30.0, slider[1]], ms(20)),
                Step::Ptr(pen, Down, tab, ms(30)),
                Step::Ptr(pen, Up, tab, ms(50)),
                Step::Ptr(touch1, Move, [slider[0] - 30.0, slider[1]], ms(60)),
                Step::Ptr(touch1, Up, [slider[0] - 30.0, slider[1]], ms(70)),
            ],
            expected_events: &[SliderMoved(50), SliderMoved(67), SliderFinished, TabClicked],
            expected_menu_clicks: &[],
            expect_menu_open: false,
            expect_capture_after: false,
        },
        MatrixRow {
            name: "row 11: touch resting on scroll area then pen taps tab",
            modal: false,
            steps: vec![
                Step::Ptr(touch1, Down, scroll, ms(10)),
                Step::Ptr(pen, Down, tab, ms(30)),
                Step::Ptr(pen, Up, tab, ms(50)),
                Step::Ptr(touch1, Up, scroll, ms(80)),
            ],
            expected_events: &[TabClicked],
            expected_menu_clicks: &[],
            expect_menu_open: false,
            expect_capture_after: false,
        },
        MatrixRow {
            name: "row 12: touch resting on empty space then pen taps tab",
            modal: false,
            steps: vec![
                Step::Ptr(touch1, Down, EMPTY_POS, ms(10)),
                Step::Ptr(pen, Down, tab, ms(30)),
                Step::Ptr(pen, Up, tab, ms(50)),
                Step::Ptr(touch1, Up, EMPTY_POS, ms(80)),
            ],
            expected_events: &[TabClicked],
            expected_menu_clicks: &[],
            expect_menu_open: false,
            expect_capture_after: false,
        },
        MatrixRow {
            name: "row 14: pen down on tab then palm lands on tile and moves before pen lifts",
            modal: false,
            steps: vec![
                Step::Ptr(pen, Down, tab, ms(10)),
                Step::Ptr(touch1, Down, tile, ms(20)),
                Step::Ptr(touch1, Move, [tile[0] + 2.0, tile[1]], ms(25)),
                Step::Ptr(pen, Up, tab, ms(40)),
                Step::Ptr(touch1, Up, tile, ms(60)),
            ],
            expected_events: &[TabClicked],
            expected_menu_clicks: &[],
            expect_menu_open: false,
            expect_capture_after: false,
        },
        MatrixRow {
            name: "row 15: pen dragging slider then palm lands and moves does not interrupt drag",
            modal: false,
            steps: vec![
                Step::Ptr(pen, Down, slider, ms(10)),
                Step::Ptr(touch1, Down, tile, ms(20)),
                Step::Ptr(touch1, Move, [tile[0] + 4.0, tile[1]], ms(25)),
                Step::Ptr(pen, Move, [slider[0] + 45.0, slider[1]], ms(30)),
                Step::Ptr(pen, Up, [slider[0] + 45.0, slider[1]], ms(40)),
                Step::Ptr(touch1, Up, tile, ms(60)),
            ],
            expected_events: &[SliderMoved(50), SliderMoved(75), SliderFinished],
            expected_menu_clicks: &[],
            expect_menu_open: false,
            expect_capture_after: false,
        },
        MatrixRow {
            name: "row 16: pen hovering over open menu taps an item",
            modal: false,
            steps: vec![
                Step::OpenMenu(ms(5)),
                Step::Hover(pen, Some(tab), ms(10)),
                Step::MenuClick(pen, 1, ms(30)),
            ],
            expected_events: &[],
            expected_menu_clicks: &[2],
            expect_menu_open: false,
            expect_capture_after: false,
        },
        MatrixRow {
            name: "row 18: resting palm on tile lifted mid-pen-tap still activates pen tab",
            modal: false,
            steps: vec![
                Step::Ptr(touch1, Down, tile, ms(10)),
                Step::Ptr(pen, Down, tab, ms(30)),
                Step::Ptr(touch1, Up, tile, ms(40)),
                Step::Ptr(pen, Up, tab, ms(50)),
            ],
            expected_events: &[TabClicked],
            expected_menu_clicks: &[],
            expect_menu_open: false,
            expect_capture_after: false,
        },
        MatrixRow {
            name: "row 19: two touches resting then pen taps tab while both lift mid-tap",
            modal: false,
            steps: vec![
                Step::Ptr(touch1, Down, tile, ms(10)),
                Step::Ptr(touch2, Down, scroll, ms(15)),
                Step::Ptr(pen, Down, tab, ms(30)),
                Step::Ptr(touch1, Up, tile, ms(40)),
                Step::Ptr(touch2, Up, scroll, ms(45)),
                Step::Ptr(pen, Up, tab, ms(55)),
            ],
            expected_events: &[TabClicked],
            expected_menu_clicks: &[],
            expect_menu_open: false,
            expect_capture_after: false,
        },
        MatrixRow {
            name: "row 20: touch resting on mounted tile does not block mouse click on tab",
            modal: false,
            steps: vec![
                Step::Ptr(touch1, Down, tile, ms(10)),
                Step::Ptr(mouse, Down, tab, ms(25)),
                Step::Ptr(mouse, Up, tab, ms(40)),
                Step::Ptr(touch1, Up, tile, ms(60)),
            ],
            expected_events: &[TabClicked, TileClicked],
            expected_menu_clicks: &[],
            expect_menu_open: false,
            expect_capture_after: false,
        },
        MatrixRow {
            name: "row 21: touch arriving during mouse drag never cancels mouse capture",
            modal: false,
            steps: vec![
                Step::Ptr(mouse, Down, slider, ms(10)),
                Step::Ptr(touch1, Down, EMPTY_POS, ms(20)),
                Step::Ptr(touch1, Up, EMPTY_POS, ms(25)),
                Step::Ptr(mouse, Move, [slider[0] + 45.0, slider[1]], ms(30)),
                Step::Ptr(mouse, Up, [slider[0] + 45.0, slider[1]], ms(40)),
            ],
            expected_events: &[SliderMoved(50), SliderMoved(75), SliderFinished],
            expected_menu_clicks: &[],
            expect_menu_open: false,
            expect_capture_after: false,
        },
        MatrixRow {
            name: "row 24: touch outside open menu without pen engaged dismisses menu",
            modal: false,
            steps: vec![
                Step::OpenMenu(ms(5)),
                Step::Ptr(touch1, Down, EMPTY_POS, ms(20)),
                Step::Ptr(touch1, Up, EMPTY_POS, ms(40)),
            ],
            expected_events: &[],
            expected_menu_clicks: &[],
            expect_menu_open: false,
            expect_capture_after: false,
        },
        MatrixRow {
            name: "row 26: touch resting on modal backdrop does not block pen tapping modal button",
            modal: true,
            steps: vec![
                Step::Ptr(touch1, Down, EMPTY_POS, ms(10)),
                Step::Ptr(pen, Down, modal_btn, ms(25)),
                Step::Ptr(touch1, Up, EMPTY_POS, ms(35)),
                Step::Ptr(pen, Up, modal_btn, ms(45)),
            ],
            expected_events: &[ModalClicked],
            expected_menu_clicks: &[],
            expect_menu_open: false,
            expect_capture_after: false,
        },
        MatrixRow {
            name: "row 27: pen hover presented over the canvas after a stroke leaves a finger tap on tab working",
            modal: false,
            steps: vec![
                Step::Hover(pen, Some(EMPTY_POS), ms(10)),
                Step::Ptr(touch1, Down, tab, ms(20)),
                Step::Ptr(touch1, Up, tab, ms(30)),
            ],
            expected_events: &[TabClicked],
            expected_menu_clicks: &[],
            expect_menu_open: false,
            expect_capture_after: false,
        },
        MatrixRow {
            name: "row 28: pen hover over tab then out of range leaves a finger tap on tab working",
            modal: false,
            steps: vec![
                Step::Hover(pen, Some(tab), ms(10)),
                Step::Hover(pen, None, ms(20)),
                Step::Ptr(touch1, Down, tab, ms(30)),
                Step::Ptr(touch1, Up, tab, ms(40)),
            ],
            expected_events: &[TabClicked],
            expected_menu_clicks: &[],
            expect_menu_open: false,
            expect_capture_after: false,
        },
    ];

    for row in rows {
        let mut rig = MatrixRig::new(row.modal);
        for step in row.steps {
            match step {
                Step::Hover(src, pos, ns) => rig.hover(src, pos, ns),
                Step::Ptr(src, phase, pos, ns) => {
                    let _ = rig.pointer(src, phase, pos, ns);
                }
                Step::Tick(ns) => {
                    let _ = rig.tick(ns);
                }
                Step::OpenMenu(ns) => rig.open_menu(ns),
                Step::MenuClick(src, idx, ns) => rig.click_menu(src, idx, ns),
            }
        }
        assert_eq!(rig.events, row.expected_events, "{}", row.name);
        assert_eq!(rig.menu_clicks, row.expected_menu_clicks, "{}", row.name);
        assert_eq!(rig.shell.popups.top_menu().is_some(), row.expect_menu_open, "{}", row.name);
        assert_eq!(rig.components.has_capture(), row.expect_capture_after, "{}", row.name);
    }
}

#[test]
fn realistic_apple_pencil_tap_traces_always_activate_buttons() {
    use MatrixMsg::TabClicked;
    use PointerPhase::*;
    let pen = PointerSource::Pen { tool_id: 1 };
    let palm = PointerSource::Touch { id: 99 };
    let tab = center(TAB_RECT);
    let edge = [TAB_RECT.x + 2.0, TAB_RECT.y + 2.0];
    let tile = center(TILE_RECT);

    type TapTrace = (&'static str, [f32; 2], &'static [(f32, f32, u64)]);
    let traces: &[TapTrace] = &[
        ("crisp center tap with 1px jitter", tab, &[(0.0, 0.0, 0), (0.5, 0.5, 4), (1.0, 0.5, 8), (0.8, 0.2, 16)]),
        ("angled pencil tap with 5.5px jitter", tab, &[(0.0, 0.0, 0), (2.0, 1.5, 4), (4.5, 3.0, 8), (5.0, 2.0, 16), (4.0, 1.5, 24)]),
        ("edge tap drifting 5px outside rect within 8px slop", edge, &[(0.0, 0.0, 0), (-2.0, -2.0, 4), (-4.0, -3.0, 12), (-4.5, -2.5, 20)]),
        ("slower 280ms tap under 500ms hold window", tab, &[(0.0, 0.0, 0), (1.0, -1.0, 60), (2.0, 1.0, 180), (1.5, 0.5, 280)]),
    ];

    for (name, origin, samples) in traces {
        for palm_mode in ["none", "before", "during", "lifted_mid_tap"] {
            let mut rig = MatrixRig::new(false);
            let base_ns = 100_000_000u64;
            if palm_mode == "before" || palm_mode == "lifted_mid_tap" {
                let _ = rig.pointer(palm, Down, tile, base_ns - 20_000_000);
            }
            rig.hover(pen, Some([origin[0] - 12.0, origin[1] + 18.0]), base_ns - 12_000_000);
            rig.hover(pen, Some([origin[0] - 3.0, origin[1] + 4.0]), base_ns - 4_000_000);
            for (index, &(dx, dy, dt_ms)) in samples.iter().enumerate() {
                let phase = if index == 0 { Down } else if index + 1 == samples.len() { Up } else { Move };
                let ns = base_ns + dt_ms * 1_000_000;
                let _ = rig.pointer(pen, phase, [origin[0] + dx, origin[1] + dy], ns);
                if index == 0 && palm_mode == "during" {
                    let _ = rig.pointer(palm, Down, tile, ns + 1_000_000);
                }
                if index == 1 && palm_mode == "lifted_mid_tap" {
                    let _ = rig.pointer(palm, Up, tile, ns + 1_000_000);
                }
            }
            if palm_mode == "before" || palm_mode == "during" {
                let _ = rig.pointer(palm, Up, tile, base_ns + 400_000_000);
            }
            assert_eq!(rig.events, vec![TabClicked], "{name} / palm={palm_mode}");
            assert!(!rig.components.has_capture(), "{name} / palm={palm_mode}");
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ParentedTarget {
    OuterV,
    InnerH,
    InnerV,
    PlainChild,
    EagerChild,
    HorizSlider,
    VertSlider,
    HoldableChild,
    PullOutChild,
    FittingV,
    FittingEager,
    UnkeyedV,
    UnkeyedChild,
    NoViewV,
    NoViewChild,
    LostParentChild,
    SquareChild,
    SquareNeighbour,
    WideChild,
    HoldDragChild,
    ImmediateHandle,
    HoldingV,
    AdjustTrack,
    AdjustTrackWithMenu,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ParentedEvent {
    PlainTap,
    EagerDown,
    EagerTap,
    SliderDown(f32),
    SliderMove(f32),
    HoldFired,
    PullOut(PointerPhase, Option<contact_gestures::Intent>),
    SquareTap,
    SquareNeighbourTap,
    WideTap,
    HoldDragFired([f32; 2]),
    HoldDragLifted,
    HoldDragMoved,
    HandleMoved,
    HandleTap,
    ViewportHeld,
    TrackHeld,
    Track(PointerPhase, f32),
}

struct ParentedComponent {
    outer_v: ScrollView,
    inner_h: ScrollView,
    inner_v: ScrollView,
    fitting_v: ScrollView,
    holding_v: ScrollView,
    eager_downs: usize,
}

impl Default for ParentedComponent {
    fn default() -> Self {
        Self {
            outer_v: ScrollView::new(ScrollAreaKey(10)),
            inner_h: ScrollView::new(ScrollAreaKey(11)),
            inner_v: ScrollView::new(ScrollAreaKey(12)),
            fitting_v: ScrollView::new(ScrollAreaKey(13)),
            holding_v: ScrollView::new(ScrollAreaKey(14)),
            eager_downs: 0,
        }
    }
}

struct ParentedCtx {
    outer_v: ScrollBinding,
    inner_h: ScrollBinding,
    inner_v: ScrollBinding,
    fitting_v: ScrollBinding,
    no_view_v: ScrollBinding,
    holding_v: ScrollBinding,
}

impl ParentedCtx {
    fn new() -> Self {
        let mut tree = ScrollTree::new();
        let make = |tree: &mut ScrollTree, rect: Rect, max: f32, axis: contact_gestures::Axis| {
            let content = match axis {
                contact_gestures::Axis::Vertical => Size::new(rect.width, rect.height + max),
                contact_gestures::Axis::Horizontal => Size::new(rect.width + max, rect.height),
            };
            let scroll_id = tree.push(ScrollNode {
                offset: SyncedScrollOffset::new([0.0, 0.0]),
                content_size: content,
                viewport_size: Size::new(rect.width, rect.height),
                transform: TransformId::ROOT,
            });
            ScrollBinding {
                built_offset_y: 0.0,
                scroll_id,
                transform_id: TransformId::ROOT,
                viewport_rect: rect,
                max_scroll_y: max,
                axis,
            }
        };
        Self {
            outer_v: make(&mut tree, Rect::new(0.0, 0.0, 300.0, 300.0), 400.0, contact_gestures::Axis::Vertical),
            inner_h: make(&mut tree, Rect::new(10.0, 10.0, 260.0, 80.0), 300.0, contact_gestures::Axis::Horizontal),
            inner_v: make(&mut tree, Rect::new(10.0, 100.0, 260.0, 80.0), 300.0, contact_gestures::Axis::Vertical),
            fitting_v: make(&mut tree, Rect::new(320.0, 0.0, 120.0, 120.0), 0.0, contact_gestures::Axis::Vertical),
            no_view_v: make(&mut tree, Rect::new(320.0, 140.0, 120.0, 120.0), 300.0, contact_gestures::Axis::Vertical),
            holding_v: make(&mut tree, Rect::new(320.0, 270.0, 260.0, 120.0), 300.0, contact_gestures::Axis::Vertical),
        }
    }
}

impl Component for ParentedComponent {
    type Key = u8;
    type BuildCtx<'a> = ();
    type EventCtx<'a> = ParentedCtx;
    type Target = ParentedTarget;
    type Msg = ParentedEvent;

    fn key(&self) -> u8 { 0 }

    fn scroll_area(ctx: &Self::EventCtx<'_>, target: &Self::Target) -> Option<ScrollBinding> {
        match target {
            ParentedTarget::OuterV => Some(ctx.outer_v),
            ParentedTarget::InnerH => Some(ctx.inner_h),
            ParentedTarget::InnerV => Some(ctx.inner_v),
            ParentedTarget::FittingV => Some(ctx.fitting_v),
            ParentedTarget::NoViewV => Some(ctx.no_view_v),
            ParentedTarget::HoldingV => Some(ctx.holding_v),
            _ => None,
        }
    }

    fn holds_for_context(_ctx: &Self::EventCtx<'_>, target: &Self::Target) -> bool {
        matches!(target, ParentedTarget::HoldingV | ParentedTarget::AdjustTrackWithMenu)
    }

    fn scroll_view<'a, 'b>(&'a mut self, _ctx: &'a mut Self::EventCtx<'b>, target: &Self::Target) -> Option<&'a mut ScrollView> {
        match target {
            ParentedTarget::OuterV => Some(&mut self.outer_v),
            ParentedTarget::InnerH => Some(&mut self.inner_h),
            ParentedTarget::InnerV => Some(&mut self.inner_v),
            ParentedTarget::FittingV => Some(&mut self.fitting_v),
            ParentedTarget::HoldingV => Some(&mut self.holding_v),
            _ => None,
        }
    }

    fn gesture_offers(_ctx: &Self::EventCtx<'_>, target: &Self::Target, ev: &PointerEvent, _rect: Rect) -> crate::LeafOffers {
        match target {
            ParentedTarget::HorizSlider => GestureOffers::yielding_in_scroll(ev.source, GestureOffers::TAP | GestureOffers::drag(crate::DragClaim::Horizontal)).into(),
            ParentedTarget::VertSlider => GestureOffers::yielding_in_scroll(ev.source, GestureOffers::TAP | GestureOffers::drag(crate::DragClaim::Vertical)).into(),
            ParentedTarget::HoldableChild => GestureOffers::context_hold(ev.source).into(),
            ParentedTarget::PullOutChild => (GestureOffers::TAP | GestureOffers::drag(crate::DragClaim::ExitOrHold)).into(),
            ParentedTarget::HoldDragChild => Pickup::Hold.offers().into(),
            ParentedTarget::ImmediateHandle => Pickup::Immediate.offers().into(),
            ParentedTarget::HoldingV => GestureOffers::NONE.into(),
            ParentedTarget::AdjustTrack | ParentedTarget::AdjustTrackWithMenu =>
                GestureOffers::drag_control(ev.source, GestureOffers::TAP | GestureOffers::adjust(crate::DragClaim::Horizontal)).into(),
            _ => crate::LeafOffers::NONE,
        }
    }

    fn build(&mut self, _ctx: &mut BuildInputs<'_, '_, Self>, _out: &mut PaintCtx<'_, Self::Target, Self::Key>) {}

    fn handle(
        &mut self,
        _ctx: &mut Self::EventCtx<'_>,
        hit: Option<&RoutedHit<Self::Target, Self::Key>>,
        _hit_rect: Rect,
        input: ComponentInput<'_, Self::Target, Self::Key>,
    ) -> Update<Self::Msg> {
        let target = hit.map(|h| h.target);
        match (target, input) {
            (Some(ParentedTarget::PlainChild), ComponentInput::Pointer(ev, _)) => {
                button_pointer_update(ev, || Update::intent(ParentedEvent::PlainTap))
            }
            (Some(ParentedTarget::EagerChild | ParentedTarget::FittingEager | ParentedTarget::UnkeyedChild | ParentedTarget::NoViewChild | ParentedTarget::LostParentChild), ComponentInput::Pointer(ev, _)) => match ev.phase {
                PointerPhase::Down => {
                    self.eager_downs += 1;
                    Update::intent(ParentedEvent::EagerDown).with_capture()
                }
                PointerPhase::Move => Update::consumed(),
                PointerPhase::Up => {
                    let mut u = Update::consumed().with_release();
                    if ev.activation().is_some() {
                        u = u.with_intent(ParentedEvent::EagerTap);
                    }
                    u
                }
                PointerPhase::Cancel | PointerPhase::Leave => Update::consumed().with_release(),
            },
            (Some(ParentedTarget::HorizSlider | ParentedTarget::VertSlider), ComponentInput::Pointer(ev, _)) => match ev.phase {
                PointerPhase::Down => Update::intent(ParentedEvent::SliderDown(ev.pos[0])).with_capture(),
                PointerPhase::Move => Update::intent(ParentedEvent::SliderMove(ev.pos[0])),
                PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => Update::consumed().with_release(),
            },
            (Some(ParentedTarget::HoldableChild), ComponentInput::LongPress(_)) => Update::intent(ParentedEvent::HoldFired),
            (Some(ParentedTarget::HoldableChild), ComponentInput::Pointer(ev, _)) => {
                button_pointer_update(ev, || Update::intent(ParentedEvent::PlainTap))
            }
            (Some(ParentedTarget::PullOutChild), ComponentInput::Pointer(ev, _)) => match ev.phase {
                PointerPhase::Down => Update::intent(ParentedEvent::PullOut(ev.phase, ev.gesture)).with_capture(),
                PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => Update::intent(ParentedEvent::PullOut(ev.phase, ev.gesture)).with_release(),
                PointerPhase::Move => Update::intent(ParentedEvent::PullOut(ev.phase, ev.gesture)),
            },
            (Some(ParentedTarget::SquareChild), ComponentInput::Pointer(ev, _)) => {
                button_pointer_update(ev, || Update::intent(ParentedEvent::SquareTap))
            }
            (Some(ParentedTarget::SquareNeighbour), ComponentInput::Pointer(ev, _)) => {
                button_pointer_update(ev, || Update::intent(ParentedEvent::SquareNeighbourTap))
            }
            (Some(ParentedTarget::WideChild), ComponentInput::Pointer(ev, _)) => {
                button_pointer_update(ev, || Update::intent(ParentedEvent::WideTap))
            }
            (Some(ParentedTarget::HoldDragChild), ComponentInput::LongPress(ev)) => {
                Update::intent(ParentedEvent::HoldDragFired(ev.pos)).with_consumed(true)
            }
            (Some(ParentedTarget::HoldDragChild), ComponentInput::Pointer(ev, _)) => {
                if Pickup::Hold.lifts(ev) {
                    return Update::intent(ParentedEvent::HoldDragLifted).with_capture();
                }
                if ev.gesture == Some(contact_gestures::Intent::Hold) {
                    return match ev.phase {
                        PointerPhase::Move => Update::intent(ParentedEvent::HoldDragMoved),
                        PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => Update::consumed().with_release(),
                        PointerPhase::Down => Update::consumed(),
                    };
                }
                button_pointer_update(ev, || Update::intent(ParentedEvent::WideTap))
            }
            (Some(ParentedTarget::ImmediateHandle), ComponentInput::Pointer(ev, _)) => match ev.phase {
                PointerPhase::Down => Update::consumed().with_capture(),
                PointerPhase::Move => Update::intent(ParentedEvent::HandleMoved),
                PointerPhase::Up => {
                    let mut u = Update::consumed().with_release();
                    if ev.activation().is_some() { u = u.with_intent(ParentedEvent::HandleTap); }
                    u
                }
                PointerPhase::Cancel | PointerPhase::Leave => Update::consumed().with_release(),
            },
            (Some(ParentedTarget::HoldingV), ComponentInput::LongPress(_)) => Update::intent(ParentedEvent::ViewportHeld),
            (Some(ParentedTarget::AdjustTrackWithMenu), ComponentInput::LongPress(_)) => Update::intent(ParentedEvent::TrackHeld),
            (Some(ParentedTarget::AdjustTrack | ParentedTarget::AdjustTrackWithMenu), ComponentInput::Pointer(ev, _)) => {
                let update = Update::intent(ParentedEvent::Track(ev.phase, ev.pos[0]));
                match ev.phase {
                    PointerPhase::Down => update.with_capture(),
                    PointerPhase::Move => update,
                    PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => update.with_release(),
                }
            }
            _ => Update::ignored(),
        }
    }
}

fn entry(
    parent: Option<usize>,
    rect: Rect,
    scroll_id: Option<ctk_scene::ScrollId>,
    scroll_viewport: crate::hit::ScrollViewportMark,
    target: ParentedTarget,
) -> crate::hit::HitEntry<ParentedTarget> {
    crate::hit::HitEntry {
        parent,
        rect,
        radii: ctk_scene::Radii::ZERO,
        mask: None,
        window_part: None,
        pointer_filter: ctk_scene::HitPointerFilter::All,
        exclusive_touch: false,
        shape: ctk_scene::ShapeKind::Squircle,
        cursor: ctk_scene::CursorIcon::Default.into(),
        opaque: true,
        scroll_id,
        scroll_viewport,
        targeting: crate::hit::HitTargeting::Any,
        surface: None,
        steer: None,
        target,
    }
}

fn build_parented_hits(ctx: &ParentedCtx, include_plain: bool) -> OwnedHits<ParentedTarget, u8> {
    use crate::hit::ScrollViewportMark as M;
    use ParentedTarget as T;
    let mut entries = vec![
        entry(None, ctx.outer_v.viewport_rect, Some(ctx.outer_v.scroll_id), M::Overflowing, T::OuterV),
        entry(Some(0), ctx.inner_h.viewport_rect, Some(ctx.inner_h.scroll_id), M::Overflowing, T::InnerH),
        entry(Some(1), Rect::new(20.0, 20.0, 100.0, 60.0), Some(ctx.inner_h.scroll_id), M::None, T::EagerChild),
        entry(Some(1), Rect::new(130.0, 20.0, 120.0, 60.0), Some(ctx.inner_h.scroll_id), M::None, T::VertSlider),
        entry(Some(0), ctx.inner_v.viewport_rect, Some(ctx.inner_v.scroll_id), M::Overflowing, T::InnerV),
        entry(Some(4), Rect::new(20.0, 110.0, 100.0, 60.0), Some(ctx.inner_v.scroll_id), M::None, T::EagerChild),
        entry(Some(0), Rect::new(20.0, 190.0, 80.0, 36.0), Some(ctx.outer_v.scroll_id), M::None, T::HorizSlider),
        entry(Some(0), Rect::new(110.0, 190.0, 80.0, 36.0), Some(ctx.outer_v.scroll_id), M::None, T::HoldableChild),
        entry(Some(0), Rect::new(200.0, 190.0, 80.0, 36.0), Some(ctx.outer_v.scroll_id), M::None, T::PullOutChild),
        entry(None, ctx.fitting_v.viewport_rect, Some(ctx.fitting_v.scroll_id), M::Fitting, T::FittingV),
        entry(Some(9), Rect::new(330.0, 20.0, 100.0, 60.0), Some(ctx.fitting_v.scroll_id), M::None, T::FittingEager),
        entry(None, Rect::new(450.0, 20.0, 36.0, 36.0), None, M::None, T::SquareChild),
        entry(None, Rect::new(486.0, 20.0, 36.0, 36.0), None, M::None, T::SquareNeighbour),
        entry(None, Rect::new(450.0, 70.0, 264.0, 54.0), None, M::None, T::WideChild),
        entry(None, Rect::new(450.0, 140.0, 264.0, 54.0), None, M::None, T::HoldDragChild),
        entry(None, Rect::new(450.0, 210.0, 120.0, 36.0), None, M::None, T::ImmediateHandle),
    ];
    if include_plain {
        entries.push(entry(Some(0), Rect::new(20.0, 240.0, 100.0, 40.0), Some(ctx.outer_v.scroll_id), M::None, T::PlainChild));
        entries.push(entry(Some(0), Rect::new(140.0, 240.0, 100.0, 40.0), Some(ctx.outer_v.scroll_id), M::None, T::EagerChild));
    }
    let mut hits = OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    hits.splice_entries(&entries, &[], |p| p, [0.0, 0.0], ctk_scene::ScrollOffset::default(), |_| 0, |_| None);
    hits
}

#[test]
fn parented_scroll_default_matrix_covers_both_axes_nesting_slop_holds_and_recovery() {
    use ParentedEvent as E;
    use PointerPhase::*;

    let viewport = [600.0, 400.0];
    let devices = [
        ("finger", PointerSource::Touch { id: 1 }),
        ("pen", PointerSource::Pen { tool_id: 7 }),
    ];

    let collect = |upd: Update<ParentedEvent>, out: &mut Vec<ParentedEvent>| {
        for op in upd.ops {
            if let UpdateOp::Intent(ev) = op {
                out.push(ev);
            }
        }
    };
    let send = |c: &mut Components<ParentedComponent>, ctx: &mut ParentedCtx, hits: &OwnedHits<ParentedTarget, u8>, src: PointerSource, phase: PointerPhase, pos: [f32; 2], ns: u64, out: &mut Vec<ParentedEvent>| {
        let ev = PointerEvent::from_source(src, phase, pos, viewport, ns);
        let current = matches!(phase, PointerPhase::Down | PointerPhase::Move | PointerPhase::Up)
            .then(|| hits.hit_test_owned_for(pos, src).map(|(_, owner, target, rect)| (RoutedHit { owner, target: *target }, rect)))
            .flatten();
        let (upd, _) = c.route_mounted_pointer(ctx, hits, &[], ev, current);
        collect(upd, out);
    };
    let verify_next_tap = |label: &str, c: &mut Components<ParentedComponent>, ctx: &mut ParentedCtx, hits: &OwnedHits<ParentedTarget, u8>, src: PointerSource, t: u64| {
        let mut events = Vec::new();
        send(c, ctx, hits, src, Down, [70.0, 260.0], t, &mut events);
        send(c, ctx, hits, src, Up, [70.0, 260.0], t + 20_000_000, &mut events);
        assert_eq!(events, vec![E::PlainTap], "{label}: next tap must work");
        assert!(!c.has_capture(), "{label}: balanced capture after next tap");
    };

    for (dev_name, src) in devices {
        let mut ctx = ParentedCtx::new();
        let hits = build_parented_hits(&ctx, true);

        for (case, start, drag_to, want_outer, want_inner_h, want_inner_v, want_eager) in [
            ("plain child scrolls outer V", [70.0, 260.0], [70.0, 210.0], 50.0, 0.0, 0.0, 0usize),
            ("eager child scrolls outer V without Down", [190.0, 260.0], [190.0, 210.0], 50.0, 0.0, 0.0, 0),
            ("nested H-in-V horizontal scrolls inner H", [70.0, 50.0], [20.0, 50.0], 0.0, 50.0, 0.0, 0),
            ("nested H-in-V vertical scrolls outer V", [70.0, 50.0], [70.0, 10.0], 40.0, 0.0, 0.0, 0),
            ("nested V-in-V vertical scrolls inner V before outer V", [70.0, 140.0], [70.0, 90.0], 0.0, 0.0, 50.0, 0),
            ("horiz slider vertical drag scrolls outer V", [60.0, 208.0], [60.0, 158.0], 50.0, 0.0, 0.0, 0),
            ("vert slider horiz drag scrolls inner H", [180.0, 50.0], [130.0, 50.0], 0.0, 50.0, 0.0, 0),
            ("pull-out child vertical drag yields to outer V", [240.0, 208.0], [240.0, 158.0], 50.0, 0.0, 0.0, 0),
        ] {
            let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            c.push(ParentedComponent::default());
            let mut events = Vec::new();
            send(&mut c, &mut ctx, &hits, src, Down, start, 10_000_000, &mut events);
            send(&mut c, &mut ctx, &hits, src, Move, drag_to, 30_000_000, &mut events);
            {
                let comp = c.get(&0).unwrap();
                assert!((comp.outer_v.offset_y() - want_outer).abs() < 1.0, "{dev_name} {case}: outer_v={}", comp.outer_v.offset_y());
                assert!((comp.inner_h.offset_y() - want_inner_h).abs() < 1.0, "{dev_name} {case}: inner_h={}", comp.inner_h.offset_y());
                assert!((comp.inner_v.offset_y() - want_inner_v).abs() < 1.0, "{dev_name} {case}: inner_v={}", comp.inner_v.offset_y());
            }
            send(&mut c, &mut ctx, &hits, src, Up, drag_to, 50_000_000, &mut events);
            let comp = c.get(&0).unwrap();
            assert_eq!(comp.eager_downs, want_eager, "{dev_name} {case}: eager child received Down");
            assert!(events.is_empty(), "{dev_name} {case}: losing child emitted {events:?}");
            assert!(!c.has_capture(), "{dev_name} {case}: capture leaked");
            verify_next_tap(&format!("{dev_name} {case}"), &mut c, &mut ctx, &hits, src, 200_000_000);
        }

        {
            let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            c.push(ParentedComponent::default());
            let mut events = Vec::new();
            send(&mut c, &mut ctx, &hits, src, Down, [60.0, 208.0], 10_000_000, &mut events);
            assert!(events.is_empty(), "{dev_name}: slider Down deferred in overflowing scroll");
            send(&mut c, &mut ctx, &hits, src, Move, [80.0, 208.0], 30_000_000, &mut events);
            send(&mut c, &mut ctx, &hits, src, Up, [80.0, 208.0], 50_000_000, &mut events);
            let comp = c.get(&0).unwrap();
            assert_eq!(events, vec![E::SliderDown(60.0), E::SliderMove(80.0)], "{dev_name}: slider must get origin Down then Move");
            assert_eq!(comp.outer_v.offset_y(), 0.0);
            assert!(!c.has_capture());
        }

        {
            let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            c.push(ParentedComponent::default());
            let mut events = Vec::new();
            send(&mut c, &mut ctx, &hits, src, Down, [240.0, 208.0], 10_000_000, &mut events);
            send(&mut c, &mut ctx, &hits, src, Move, [270.0, 208.0], 30_000_000, &mut events);
            assert!(events.is_empty(), "{dev_name}: 30pt inside 80pt pull-out row must not pull on Move");
            send(&mut c, &mut ctx, &hits, src, Up, [270.0, 208.0], 50_000_000, &mut events);
            assert_eq!(
                events,
                vec![
                    E::PullOut(Down, Some(contact_gestures::Intent::Tap(1))),
                    E::PullOut(Up, Some(contact_gestures::Intent::Tap(1))),
                ],
                "{dev_name}: 30pt inside 80pt pull-out row stays a tap"
            );
            assert_eq!(c.get(&0).unwrap().outer_v.offset_y(), 0.0);

            events.clear();
            send(&mut c, &mut ctx, &hits, src, Down, [240.0, 208.0], 110_000_000, &mut events);
            send(&mut c, &mut ctx, &hits, src, Move, [289.0, 208.0], 130_000_000, &mut events);
            assert_eq!(
                events,
                vec![
                    E::PullOut(Down, Some(contact_gestures::Intent::Drag(contact_gestures::Axis::Horizontal))),
                    E::PullOut(Move, Some(contact_gestures::Intent::Drag(contact_gestures::Axis::Horizontal))),
                ],
                "{dev_name}: exiting pull-out expanded row claims horizontal drag"
            );
            send(&mut c, &mut ctx, &hits, src, Up, [289.0, 208.0], 150_000_000, &mut events);
            assert_eq!(c.get(&0).unwrap().outer_v.offset_y(), 0.0);
        }

        {
            let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            c.push(ParentedComponent::default());
            let mut events = Vec::new();
            send(&mut c, &mut ctx, &hits, src, Down, [380.0, 50.0], 10_000_000, &mut events);
            assert_eq!(c.get(&0).unwrap().eager_downs, 1, "{dev_name}: fitting viewport keeps immediate Down");
            send(&mut c, &mut ctx, &hits, src, Up, [380.0, 50.0], 30_000_000, &mut events);
            assert_eq!(c.get(&0).unwrap().fitting_v.offset_y(), 0.0);
            assert!(!c.has_capture());
        }

        {
            let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            c.push(ParentedComponent::default());
            let mut events = Vec::new();
            send(&mut c, &mut ctx, &hits, src, Down, [190.0, 260.0], 10_000_000, &mut events);
            assert_eq!(c.get(&0).unwrap().eager_downs, 0, "{dev_name}: eager Down deferred until tap");
            send(&mut c, &mut ctx, &hits, src, Up, [190.0, 260.0], 30_000_000, &mut events);
            assert_eq!(events, vec![E::EagerDown, E::EagerTap]);
            assert!(!c.has_capture());
        }

        {
            let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            c.push(ParentedComponent::default());
            let mut events = Vec::new();
            send(&mut c, &mut ctx, &hits, src, Down, [150.0, 208.0], 10_000_000, &mut events);
            let due = c.next_timer_ns().expect("hold deadline");
            for tick in c.tick_gesture(&mut ctx, due) {
                collect(tick.update, &mut events);
            }
            send(&mut c, &mut ctx, &hits, src, Up, [150.0, 208.0], due + 10_000_000, &mut events);
            assert_eq!(events, vec![E::HoldFired], "{dev_name}: hold fires without tap");
            assert_eq!(c.get(&0).unwrap().outer_v.offset_y(), 0.0);
            verify_next_tap(&format!("{dev_name} hold"), &mut c, &mut ctx, &hits, src, due + 100_000_000);
        }

        {
            let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            c.push(ParentedComponent::default());
            let mut events = Vec::new();
            send(&mut c, &mut ctx, &hits, src, Down, [190.0, 260.0], 10_000_000, &mut events);
            send(&mut c, &mut ctx, &hits, src, Move, [190.0, 220.0], 20_000_000, &mut events);
            send(&mut c, &mut ctx, &hits, src, Move, [190.0, 255.0], 30_000_000, &mut events);
            send(&mut c, &mut ctx, &hits, src, Up, [190.0, 260.0], 40_000_000, &mut events);
            assert_eq!(c.get(&0).unwrap().eager_downs, 0, "{dev_name}: reversal after slop never fires child Down");
            assert!(events.is_empty());
            verify_next_tap(&format!("{dev_name} reversal"), &mut c, &mut ctx, &hits, src, 200_000_000);
        }

        {
            let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            c.push(ParentedComponent::default());
            let mut events = Vec::new();
            send(&mut c, &mut ctx, &hits, src, Down, [190.0, 260.0], 10_000_000, &mut events);
            send(&mut c, &mut ctx, &hits, src, Up, [190.0, 220.0], 30_000_000, &mut events);
            assert_eq!(c.get(&0).unwrap().eager_downs, 0, "{dev_name}: terminal movement on Up suppresses tap");
            assert!(events.is_empty());
            verify_next_tap(&format!("{dev_name} terminal-up"), &mut c, &mut ctx, &hits, src, 200_000_000);
        }

        {
            let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            c.push(ParentedComponent::default());
            let mut events = Vec::new();
            send(&mut c, &mut ctx, &hits, src, Down, [70.0, 260.0], 10_000_000, &mut events);
            let reduced = build_parented_hits(&ctx, false);
            c.reconcile_long_press_target(&reduced);
            send(&mut c, &mut ctx, &reduced, src, Up, [70.0, 260.0], 30_000_000, &mut events);
            assert!(events.is_empty(), "{dev_name}: removed hit must not activate");
            verify_next_tap(&format!("{dev_name} removed"), &mut c, &mut ctx, &hits, src, 200_000_000);

            send(&mut c, &mut ctx, &hits, src, Down, [190.0, 260.0], 300_000_000, &mut events);
            send(&mut c, &mut ctx, &hits, src, Move, [190.0, 220.0], 310_000_000, &mut events);
            send(&mut c, &mut ctx, &hits, src, Cancel, [190.0, 220.0], 320_000_000, &mut events);
            assert_eq!(c.get(&0).unwrap().eager_downs, 0);
            assert!(!c.has_capture());
            verify_next_tap(&format!("{dev_name} cancel"), &mut c, &mut ctx, &hits, src, 400_000_000);
        }
    }

    {
        let mut ctx = ParentedCtx::new();
        let hits = build_parented_hits(&ctx, true);
        let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        c.push(ParentedComponent::default());
        let mouse = PointerSource::Mouse { button: MouseButton::Primary };
        let mut events = Vec::new();
        send(&mut c, &mut ctx, &hits, mouse, Down, [190.0, 260.0], 10_000_000, &mut events);
        assert_eq!(c.get(&0).unwrap().eager_downs, 1);
        send(&mut c, &mut ctx, &hits, mouse, Move, [190.0, 200.0], 30_000_000, &mut events);
        send(&mut c, &mut ctx, &hits, mouse, Up, [190.0, 200.0], 50_000_000, &mut events);
        assert_eq!(c.get(&0).unwrap().outer_v.offset_y(), 0.0);
        assert!(!c.has_capture());
    }
}

struct HeldTrackRig {
    components: Components<ParentedComponent>,
    ctx: ParentedCtx,
    hits: OwnedHits<ParentedTarget, u8>,
    source: PointerSource,
    events: Vec<ParentedEvent>,
}

impl HeldTrackRig {
    const TRACK: [f32; 2] = [350.0, 302.0];
    const TRACK_WITH_MENU: [f32; 2] = [350.0, 342.0];
    const EMPTY: [f32; 2] = [350.0, 375.0];

    fn new(source: PointerSource, hold_ms: u32, overflow: f32) -> Self {
        let mut components = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        components.push(ParentedComponent::default());
        components.set_gesture_policy(contact_gestures::Policy { hold_ms, ..contact_gestures::Policy::logical(1.0) });
        let mut ctx = ParentedCtx::new();
        ctx.holding_v.max_scroll_y = overflow;
        let hits = Self::hits(&ctx, true);
        Self { components, ctx, hits, source, events: Vec::new() }
    }

    fn hits(ctx: &ParentedCtx, with_track: bool) -> OwnedHits<ParentedTarget, u8> {
        use crate::hit::ScrollViewportMark as M;
        let viewport = if ctx.holding_v.max_scroll_y > 0.0 { M::Overflowing } else { M::Fitting };
        let scroll = Some(ctx.holding_v.scroll_id);
        let mut entries = vec![
            entry(None, ctx.holding_v.viewport_rect, scroll, viewport, ParentedTarget::HoldingV),
            entry(Some(0), Rect::new(330.0, 330.0, 180.0, 24.0), scroll, M::None, ParentedTarget::AdjustTrackWithMenu),
        ];
        if with_track { entries.push(entry(Some(0), Rect::new(330.0, 290.0, 180.0, 24.0), scroll, M::None, ParentedTarget::AdjustTrack)); }
        let mut hits = OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
        hits.splice_entries(&entries, &[], |p| p, [0.0, 0.0], ctk_scene::ScrollOffset::default(), |_| 0, |_| None);
        hits
    }

    fn collect(&mut self, update: Update<ParentedEvent>) {
        self.events.extend(update.ops.into_iter().filter_map(|op| match op { UpdateOp::Intent(event) => Some(event), _ => None }));
    }

    fn send(&mut self, phase: PointerPhase, pos: [f32; 2], ms: u64) {
        let event = PointerEvent::from_source(self.source, phase, pos, [600.0, 400.0], ms * 1_000_000);
        let current = self.hits.hit_test_owned_for(pos, self.source).map(|(_, owner, target, rect)| (RoutedHit { owner, target: *target }, rect));
        let (update, _) = self.components.route_mounted_pointer(&mut self.ctx, &self.hits, &[], event, current);
        self.collect(update);
    }

    fn tick(&mut self, ms: u64) {
        for tick in self.components.tick_gesture(&mut self.ctx, ms * 1_000_000) { self.collect(tick.update); }
    }

    fn scrolled(&self) -> f32 { self.components.get(&0).unwrap().holding_v.offset_y() }

    fn assert_one_adjustment(&mut self, from: f32, to: f32, case: &str) {
        let events = std::mem::take(&mut self.events);
        assert!(events.iter().all(|e| matches!(e, ParentedEvent::Track(..))), "{case}: only the track acts: {events:?}");
        assert_eq!(events.first(), Some(&ParentedEvent::Track(PointerPhase::Down, from)), "{case}: {events:?}");
        assert_eq!(events.last(), Some(&ParentedEvent::Track(PointerPhase::Up, to)), "{case}: {events:?}");
        assert!(from == to || events.contains(&ParentedEvent::Track(PointerPhase::Move, to)), "{case}: {events:?}");
        for phase in [PointerPhase::Down, PointerPhase::Up] {
            assert_eq!(events.iter().filter(|e| matches!(e, ParentedEvent::Track(p, _) if *p == phase)).count(), 1, "{case}: {events:?}");
        }
        assert!(!self.components.has_capture(), "{case}: capture leaked");
    }
}

#[test]
fn a_resting_contact_stays_with_the_control_it_can_adjust_inside_a_viewport_that_opens_a_menu() {
    use PointerPhase::*;

    let [x, y] = HeldTrackRig::TRACK;
    for (device, source) in [("finger", PointerSource::Touch { id: 1 }), ("pen", PointerSource::Pen { tool_id: 7 })] {
        for (hold_ms, overflow) in [(400, 300.0), (250, 300.0), (400, 0.0)] {
            let due = 10 + hold_ms as u64;
            for ticks in [true, false] {
                let case = |journey: &str| format!("{device}, hold {hold_ms} ms, overflow {overflow}, ticks {ticks}: {journey}");
                let rested = || {
                    let mut rig = HeldTrackRig::new(source, hold_ms, overflow);
                    rig.send(Down, [x, y], 10);
                    if ticks { rig.tick(due); } else { rig.send(Move, [x + 3.0, y], due + 2); }
                    rig
                };

                let mut rig = rested();
                rig.send(Move, [x + 12.0, y], due + 30);
                rig.send(Move, [x + 40.0, y], due + 60);
                rig.send(Up, [x + 40.0, y], due + 90);
                rig.assert_one_adjustment(x, x + 40.0, &case("drag"));
                assert_eq!(rig.scrolled(), 0.0, "{}", case("drag"));

                let mut rig = rested();
                rig.send(Up, [x, y], due + 90);
                rig.assert_one_adjustment(x, x, &case("stationary release"));

                if overflow == 0.0 { continue; }
                let mut rig = rested();
                rig.send(Move, [x, y - 20.0], due + 30);
                rig.send(Up, [x, y - 20.0], due + 60);
                assert!(rig.events.is_empty() && (rig.scrolled() - 20.0).abs() < 1.0, "{}: {:?}, scrolled {}", case("scroll"), rig.events, rig.scrolled());

                for removed in [false, true] {
                    let mut rig = rested();
                    if removed {
                        let all = std::mem::replace(&mut rig.hits, HeldTrackRig::hits(&rig.ctx, false));
                        rig.components.reconcile_long_press_target(&rig.hits);
                        rig.send(Move, [x + 40.0, y], due + 30);
                        rig.send(Up, [x + 40.0, y], due + 60);
                        rig.hits = all;
                    } else {
                        rig.send(Cancel, [x, y], due + 30);
                    }
                    assert!(rig.events.is_empty() && !rig.components.has_capture(), "{}: {:?}", case("cancel or removal"), rig.events);
                    rig.send(Down, [x, y], due + 500);
                    rig.send(Move, [x + 40.0, y], due + 520);
                    rig.send(Up, [x + 40.0, y], due + 540);
                    rig.assert_one_adjustment(x, x + 40.0, &case("next press"));
                }
            }

            let case = format!("{device}, hold {hold_ms} ms, overflow {overflow}");
            let mut rig = HeldTrackRig::new(source, hold_ms, overflow);
            rig.send(Down, [x, y], 10);
            rig.send(Up, [x, y], due + 50);
            rig.assert_one_adjustment(x, x, &format!("{case}: late release before any tick"));

            let mut rig = HeldTrackRig::new(source, hold_ms, overflow);
            rig.send(Down, HeldTrackRig::EMPTY, 10);
            rig.tick(due);
            rig.send(Up, HeldTrackRig::EMPTY, due + 50);
            assert_eq!(rig.events, [ParentedEvent::ViewportHeld], "{case}: the empty viewport keeps its hold");

            let [x, y] = HeldTrackRig::TRACK_WITH_MENU;
            let mut rig = HeldTrackRig::new(source, hold_ms, overflow);
            rig.send(Down, [x, y], 10);
            rig.tick(due);
            assert_eq!(rig.events, [ParentedEvent::TrackHeld], "{case}: a control's own hold still fires");
            rig.events.clear();
            rig.send(Move, [x + 12.0, y], due + 30);
            rig.send(Move, [x + 40.0, y], due + 60);
            rig.send(Up, [x + 40.0, y], due + 90);
            rig.assert_one_adjustment(x, x + 40.0, &format!("{case}: drag after the control's own hold"));
        }
    }
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "overflowing scroll viewport bypassed drag-scroll arbitration")]
fn debug_assert_catches_unkeyed_overflowing_viewport_bypass() {
    use crate::hit::ScrollViewportMark as M;
    let mut ctx = ParentedCtx::new();
    let entries = vec![
        entry(None, Rect::new(0.0, 0.0, 200.0, 200.0), Some(ctx.outer_v.scroll_id), M::Overflowing, ParentedTarget::UnkeyedV),
        entry(Some(0), Rect::new(10.0, 10.0, 100.0, 40.0), Some(ctx.outer_v.scroll_id), M::None, ParentedTarget::UnkeyedChild),
    ];
    let mut hits = OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    hits.splice_entries(&entries, &[], |p| p, [0.0, 0.0], ctk_scene::ScrollOffset::default(), |_| 0, |_| None);
    let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    c.push(ParentedComponent::default());
    let ev = PointerEvent::touch(1, PointerPhase::Down, [50.0, 30.0], [600.0, 400.0], 10_000_000);
    let current = hits.hit_test_owned_for(ev.pos, ev.source).map(|(_, o, t, r)| (RoutedHit { owner: o, target: *t }, r));
    let _ = c.route_mounted_pointer(&mut ctx, &hits, &[], ev, current);
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "lost its parent scroll viewport")]
fn debug_assert_catches_lost_parent_overflowing_viewport() {
    use crate::hit::ScrollViewportMark as M;
    let mut ctx = ParentedCtx::new();
    let entries = vec![
        entry(None, ctx.outer_v.viewport_rect, Some(ctx.outer_v.scroll_id), M::Overflowing, ParentedTarget::OuterV),
        entry(None, Rect::new(20.0, 20.0, 100.0, 40.0), Some(ctx.outer_v.scroll_id), M::None, ParentedTarget::LostParentChild),
    ];
    let mut hits = OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    hits.splice_entries(&entries, &[], |p| p, [0.0, 0.0], ctk_scene::ScrollOffset::default(), |_| 0, |_| None);
    let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    c.push(ParentedComponent::default());
    let ev = PointerEvent::touch(1, PointerPhase::Down, [50.0, 30.0], [600.0, 400.0], 10_000_000);
    let current = hits.hit_test_owned_for(ev.pos, ev.source).map(|(_, o, t, r)| (RoutedHit { owner: o, target: *t }, r));
    let _ = c.route_mounted_pointer(&mut ctx, &hits, &[], ev, current);
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "winning scroll gesture has no ScrollView")]
fn debug_assert_catches_winning_scroll_without_scroll_view() {
    use crate::hit::ScrollViewportMark as M;
    let mut ctx = ParentedCtx::new();
    let entries = vec![
        entry(None, ctx.no_view_v.viewport_rect, Some(ctx.no_view_v.scroll_id), M::Overflowing, ParentedTarget::NoViewV),
        entry(Some(0), Rect::new(330.0, 160.0, 100.0, 40.0), Some(ctx.no_view_v.scroll_id), M::None, ParentedTarget::NoViewChild),
    ];
    let mut hits = OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    hits.splice_entries(&entries, &[], |p| p, [0.0, 0.0], ctk_scene::ScrollOffset::default(), |_| 0, |_| None);
    let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    c.push(ParentedComponent::default());
    for (phase, pos, ns) in [
        (PointerPhase::Down, [360.0, 180.0], 10_000_000),
        (PointerPhase::Move, [360.0, 140.0], 30_000_000),
    ] {
        let ev = PointerEvent::touch(1, phase, pos, [600.0, 400.0], ns);
        let current = hits.hit_test_owned_for(ev.pos, ev.source).map(|(_, o, t, r)| (RoutedHit { owner: o, target: *t }, r));
        let _ = c.route_mounted_pointer(&mut ctx, &hits, &[], ev, current);
    }
}

#[test]
fn control_press_stays_eligible_inside_expanded_bounds_and_yields_to_axis_scroll() {
    use ParentedEvent as E;
    use ParentedTarget as T;
    use PointerPhase::*;

    let vp = [760.0, 400.0];
    let ms = |n: u64| n * 1_000_000;
    let ctx0 = ParentedCtx::new();
    let hits = build_parented_hits(&ctx0, true);
    let devices = [
        ("mouse", PointerSource::Mouse { button: MouseButton::Primary }),
        ("pen", PointerSource::Pen { tool_id: 7 }),
        ("touch", PointerSource::Touch { id: 1 }),
    ];

    let send = |c: &mut Components<ParentedComponent>, ctx: &mut ParentedCtx, h: &OwnedHits<T, u8>, src, phase, pos, t, out: &mut Vec<E>| {
        let ev = PointerEvent::from_source(src, phase, pos, vp, t).with_device_ns(t);
        let cur = matches!(phase, Down | Move | Up)
            .then(|| h.hit_test_owned_for(pos, src).map(|(_, o, target, r)| (RoutedHit { owner: o, target: *target }, r)))
            .flatten();
        let (upd, _) = c.route_mounted_pointer(ctx, h, &[], ev, cur);
        for op in upd.ops {
            if let UpdateOp::Intent(e) = op { out.push(e); }
        }
    };

    let square = Rect::new(450.0, 20.0, 36.0, 36.0);
    let wide = Rect::new(450.0, 70.0, 264.0, 54.0);
    let fit_child = Rect::new(330.0, 20.0, 100.0, 60.0);
    let plain_in_ov = Rect::new(20.0, 240.0, 100.0, 40.0);
    let hold_rect = Rect::new(450.0, 140.0, 264.0, 54.0);
    let handle_rect = Rect::new(450.0, 210.0, 120.0, 36.0);

    for (dev_name, src) in devices {
        for (name, target, rect, click_ev) in [
            ("square 36x36", T::SquareChild, square, E::SquareTap),
            ("wide 264x54", T::WideChild, wide, E::WideTap),
            ("fitting child", T::FittingEager, fit_child, E::EagerTap),
        ] {
            let (cx, cy) = (rect.x + rect.width * 0.5, rect.y + rect.height * 0.5);
            for (case, moves, up_pos, expect_click) in [
                ("drift 9h", vec![[cx + 9.0, cy]], [cx + 9.0, cy], true),
                ("drift 12h", vec![[cx + 12.0, cy]], [cx + 12.0, cy], true),
                ("drift 9v", vec![[cx, cy + 9.0]], [cx, cy + 9.0], true),
                ("drift 12v", vec![[cx, cy + 12.0]], [cx, cy + 12.0], true),
                ("out-and-back inside", vec![[rect.max_x() + 7.0, cy], [cx, cy]], [cx, cy], true),
                ("release 7 outside right", vec![[rect.max_x() + 7.0, cy]], [rect.max_x() + 7.0, cy], true),
                ("exit 9 then return", vec![[rect.max_x() + 9.0, cy], [cx, cy]], [cx, cy], false),
                ("terminal-only exit", vec![], [rect.max_x() + 9.0, cy], false),
            ] {
                let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
                c.push(ParentedComponent::default());
                let mut ctx = ParentedCtx::new();
                let mut evs = Vec::new();
                send(&mut c, &mut ctx, &hits, src, Down, [cx, cy], ms(10), &mut evs);
                assert_eq!(c.contact(), Some(&(0, target)), "{dev_name} {name} {case}: CONTACT on Down");
                let mut t = ms(20);
                for m in &moves {
                    send(&mut c, &mut ctx, &hits, src, Move, *m, t, &mut evs);
                    t += ms(10);
                }
                if !moves.is_empty() {
                    let expected_contact = (0, target);
                    assert_eq!(c.contact(), expect_click.then_some(&expected_contact), "{dev_name} {name} {case}: CONTACT after Move");
                }
                send(&mut c, &mut ctx, &hits, src, Up, up_pos, t, &mut evs);
                assert_eq!(evs.contains(&click_ev), expect_click, "{dev_name} {name} {case}: {evs:?}");
                assert!(!evs.contains(&E::SquareNeighbourTap), "{dev_name} {name} {case}: never retarget neighbour");
                assert_eq!(c.contact(), None);
                assert!(!c.has_capture());
                evs.clear();
                send(&mut c, &mut ctx, &hits, src, Down, [square.x + 18.0, square.y + 18.0], ms(200), &mut evs);
                send(&mut c, &mut ctx, &hits, src, Up, [square.x + 18.0, square.y + 18.0], ms(220), &mut evs);
                assert_eq!(evs, vec![E::SquareTap], "{dev_name} {name} {case}: next tap works");
            }

            let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            c.push(ParentedComponent::default());
            let mut ctx = ParentedCtx::new();
            let mut evs = Vec::new();
            send(&mut c, &mut ctx, &hits, src, Down, [cx, cy], ms(10), &mut evs);
            send(&mut c, &mut ctx, &hits, src, Up, [cx, cy], ms(710), &mut evs);
            assert!(evs.contains(&click_ev), "{dev_name} {name}: stationary 700ms no-handler clicks: {evs:?}");
        }

        {
            let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            c.push(ParentedComponent::default());
            let mut ctx = ParentedCtx::new();
            let mut evs = Vec::new();
            let p = [plain_in_ov.x + 50.0, plain_in_ov.y + 20.0];
            send(&mut c, &mut ctx, &hits, src, Down, p, ms(10), &mut evs);
            send(&mut c, &mut ctx, &hits, src, Move, [p[0] + 12.0, p[1]], ms(20), &mut evs);
            send(&mut c, &mut ctx, &hits, src, Up, [p[0] + 12.0, p[1]], ms(30), &mut evs);
            assert_eq!(evs, vec![E::PlainTap], "{dev_name}: sideways 12pt inside overflowing Y list keeps tap");
            assert_eq!(c.get(&0).unwrap().outer_v.offset_y(), 0.0);
        }

        if crate::allows_drag_scroll(src) {
            let p = [plain_in_ov.x + 50.0, plain_in_ov.y + 20.0];
            for (case, side_x) in [("sideways inside then vertical", p[0] + 12.0), ("sideways exit then vertical", plain_in_ov.max_x() + 12.0)] {
                let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
                c.push(ParentedComponent::default());
                let mut ctx = ParentedCtx::new();
                let mut evs = Vec::new();
                send(&mut c, &mut ctx, &hits, src, Down, p, ms(10), &mut evs);
                send(&mut c, &mut ctx, &hits, src, Move, [side_x, p[1]], ms(20), &mut evs);
                assert_eq!(c.get(&0).unwrap().outer_v.offset_y(), 0.0, "{dev_name} {case}: sideways alone does not scroll");
                send(&mut c, &mut ctx, &hits, src, Move, [side_x, p[1] - 24.0], ms(30), &mut evs);
                assert!(c.get(&0).unwrap().outer_v.offset_y() > 10.0, "{dev_name} {case}: later vertical scroll wins");
                send(&mut c, &mut ctx, &hits, src, Up, [side_x, p[1] - 24.0], ms(40), &mut evs);
                assert!(evs.is_empty(), "{dev_name} {case}: scrolled contact never clicks");
            }
        }

        if crate::allows_long_press(src) {
            let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            c.push(ParentedComponent::default());
            let mut ctx = ParentedCtx::new();
            let mut evs = Vec::new();
            let h = [hold_rect.x + 60.0, hold_rect.y + 27.0];
            let drifted = [h[0] + 12.0, h[1]];
            send(&mut c, &mut ctx, &hits, src, Down, h, ms(10), &mut evs);
            send(&mut c, &mut ctx, &hits, src, Move, drifted, ms(50), &mut evs);
            let due = c.next_timer_ns().expect("hold survives allowed drift");
            for tick in c.tick_gesture(&mut ctx, due) {
                for op in tick.update.ops { if let UpdateOp::Intent(e) = op { evs.push(e); } }
            }
            assert_eq!(evs, vec![E::HoldDragFired(drifted)], "{dev_name}: hold after allowed drift");
            send(&mut c, &mut ctx, &hits, src, Move, [drifted[0] + 3.0, drifted[1]], due + ms(10), &mut evs);
            assert_eq!(evs.len(), 1, "{dev_name}: 3pt jitter after arming does not instantly lift");
            send(&mut c, &mut ctx, &hits, src, Move, [drifted[0] + 12.0, drifted[1]], due + ms(20), &mut evs);
            assert!(evs.contains(&E::HoldDragLifted), "{dev_name}: deliberate move >= slop after arming lifts");
            send(&mut c, &mut ctx, &hits, src, Up, [drifted[0] + 12.0, drifted[1]], due + ms(30), &mut evs);
            assert!(!evs.contains(&E::WideTap));
        }

        {
            let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            c.push(ParentedComponent::default());
            let mut ctx = ParentedCtx::new();
            let mut evs = Vec::new();
            let h = [handle_rect.x + 40.0, handle_rect.y + 18.0];
            send(&mut c, &mut ctx, &hits, src, Down, h, ms(10), &mut evs);
            send(&mut c, &mut ctx, &hits, src, Move, [h[0] + 12.0, h[1]], ms(20), &mut evs);
            send(&mut c, &mut ctx, &hits, src, Up, [h[0] + 12.0, h[1]], ms(30), &mut evs);
            assert!(evs.contains(&E::HandleMoved) && !evs.contains(&E::HandleTap), "{dev_name}: immediate handle drags at slop");
        }
    }
}

#[test]
fn palm_zone_mirrors_drawing_hand_resolves_auto_tilt_and_caps_radius() {
    use crate::{
        ContactArbiter, DrawingHand, NOMINAL_PT_PER_MM, PALM_ZONE_RADIUS_MM,
        PALM_ZONE_SHORT_SIDE_FRACTION, PEN_TILT_HAND_THRESHOLD_RAD, PalmGeometry,
        TouchDecision, TouchRisk,
    };

    let pen_pos = [600.0, 450.0];
    let geom = PalmGeometry::new([1200.0, 900.0], None);
    let expected_r = (PALM_ZONE_RADIUS_MM * NOMINAL_PT_PER_MM).min(900.0 * PALM_ZONE_SHORT_SIDE_FRACTION);
    assert!((geom.radius_pt() - expected_r).abs() < 1e-3);
    assert!((PalmGeometry::new([2560.0, 1440.0], Some(3.78)).radius_pt() - 120.0 * 3.78).abs() < 1e-3);

    let at_angle = |deg: f32, dist: f32| -> [f32; 2] {
        let rad = deg.to_radians();
        [pen_pos[0] + dist * rad.cos(), pen_pos[1] - dist * rad.sin()]
    };

    let mut right = ContactArbiter::new(PalmPolicy { drawing_hand: DrawingHand::Right, ignore_fingers_on_controls: false });
    right.observe_pen_hover(None, pen_pos, Some([0.0, 0.0]), geom, &[]);
    for deg in [270.0, 275.0, 315.0, 0.0, 29.5] {
        assert!(right.in_palm_zone(at_angle(deg, 100.0), geom), "right hand {deg}° inside");
    }
    for deg in [265.0, 180.0, 90.0, 35.0] {
        assert!(!right.in_palm_zone(at_angle(deg, 100.0), geom), "right hand {deg}° outside");
    }
    assert!(!right.in_palm_zone(at_angle(315.0, expected_r + 1.0), geom), "beyond radius outside");

    let mut left = ContactArbiter::new(PalmPolicy { drawing_hand: DrawingHand::Left, ignore_fingers_on_controls: false });
    left.observe_pen_hover(None, pen_pos, Some([0.35, 0.0]), geom, &[]);
    for deg in [100.5, 180.0, 225.0, 270.0] {
        assert!(left.in_palm_zone(at_angle(deg, 100.0), geom), "left hand {deg}° inside");
    }
    for deg in [95.0, 0.0, 315.0, 275.0] {
        assert!(!left.in_palm_zone(at_angle(deg, 100.0), geom), "left hand {deg}° outside");
    }

    let mut auto = ContactArbiter::default();
    auto.observe_pen_hover(None, pen_pos, Some([PEN_TILT_HAND_THRESHOLD_RAD + 0.05, 0.0]), geom, &[]);
    assert!(auto.in_palm_zone(at_angle(315.0, 100.0), geom));
    assert!(auto.in_palm_zone(at_angle(0.0, 100.0), geom));
    assert!(!auto.in_palm_zone(at_angle(225.0, 100.0), geom));

    auto.on_pen_event(7, PointerPhase::Up, Some(pen_pos), Some([0.0, 0.0]), None);
    assert!(auto.in_palm_zone(at_angle(0.0, 100.0), geom), "auto keeps the side after a lift");

    auto.observe_pen_hover(None, pen_pos, Some([-(PEN_TILT_HAND_THRESHOLD_RAD + 0.05), 0.0]), geom, &[]);
    assert!(auto.in_palm_zone(at_angle(225.0, 100.0), geom));
    assert!(auto.in_palm_zone(at_angle(180.0, 100.0), geom));
    assert!(!auto.in_palm_zone(at_angle(315.0, 100.0), geom));

    auto.observe_pen_hover(None, pen_pos, Some([PEN_TILT_HAND_THRESHOLD_RAD * 0.5, 0.4]), geom, &[]);
    for deg in [210.5, 225.0, 270.0, 315.0, 329.5] {
        assert!(auto.in_palm_zone(at_angle(deg, 100.0), geom), "unknown hand inside at {deg}°");
    }
    for deg in [0.0, 90.0, 180.0, 205.0, 335.0] {
        assert!(!auto.in_palm_zone(at_angle(deg, 100.0), geom), "unknown hand outside at {deg}°");
    }

    auto.observe_pen_hover(None, pen_pos, Some([0.0, 0.0]), geom, &[]);
    assert!(auto.in_palm_zone(at_angle(270.0, 100.0), geom));
    assert!(!auto.in_palm_zone(at_angle(180.0, 100.0), geom), "left Size slider stays free when hand is unknown");

    let mut controls = ContactArbiter::new(PalmPolicy { drawing_hand: DrawingHand::Auto, ignore_fingers_on_controls: true });
    assert_eq!(controls.admit_touch(1, PointerPhase::Down, Some([50.0, 50.0]), geom, TouchRisk::Standard), TouchDecision::Allow);
    let _ = controls.admit_touch(1, PointerPhase::Up, Some([50.0, 50.0]), geom, TouchRisk::Standard);
    controls.set_pen_seen(true);
    assert_eq!(controls.admit_touch(2, PointerPhase::Down, Some([50.0, 50.0]), geom, TouchRisk::Standard), TouchDecision::Suppress);
    assert_eq!(controls.admit_touch(3, PointerPhase::Down, Some([50.0, 50.0]), geom, TouchRisk::AlwaysAllowFinger), TouchDecision::Allow);
    let _ = controls.admit_touch(2, PointerPhase::Up, Some([50.0, 50.0]), geom, TouchRisk::Standard);
    let _ = controls.admit_touch(3, PointerPhase::Up, Some([50.0, 50.0]), geom, TouchRisk::AlwaysAllowFinger);
}

#[test]
fn palm_zone_exact_ten_degree_tilt_and_contact_lift() {
    use crate::{ContactArbiter, PEN_TILT_HAND_THRESHOLD_RAD, PalmGeometry};

    let pen_pos = [600.0, 450.0];
    let geom = PalmGeometry::new([1200.0, 900.0], None);
    let at_angle = |deg: f32, dist: f32| -> [f32; 2] {
        let rad = deg.to_radians();
        [pen_pos[0] + dist * rad.cos(), pen_pos[1] - dist * rad.sin()]
    };

    let mut exact = ContactArbiter::default();
    exact.observe_pen_hover(None, pen_pos, Some([10.0_f32.to_radians(), 0.0]), geom, &[]);
    assert!(!exact.in_palm_zone(at_angle(0.0, 100.0), geom), "independent 10 deg tilt must remain unknown");
    assert!(exact.in_palm_zone(at_angle(225.0, 100.0), geom), "independent 10 deg tilt stays in unknown sector");

    let mut tilted = ContactArbiter::default();
    tilted.observe_pen_hover(None, pen_pos, Some([10.5_f32.to_radians(), 0.0]), geom, &[]);
    assert!(tilted.in_palm_zone(at_angle(0.0, 100.0), geom), "independent 10.5 deg tilt must resolve Right hand");
    assert!(!tilted.in_palm_zone(at_angle(225.0, 100.0), geom), "Right hand excludes 225 deg");
    assert!((PEN_TILT_HAND_THRESHOLD_RAD - 10.0_f32.to_radians()).abs() < 1e-6);

    let mut stroke = ContactArbiter::default();
    stroke.on_pen_event(7, PointerPhase::Down, Some(pen_pos), Some([PEN_TILT_HAND_THRESHOLD_RAD + 0.05, 0.0]), None);
    stroke.on_pen_event(7, PointerPhase::Move, Some(pen_pos), Some([PEN_TILT_HAND_THRESHOLD_RAD + 0.05, 0.0]), None);
    stroke.on_pen_event(7, PointerPhase::Up, Some(pen_pos), Some([0.0, 0.0]), None);
    assert!(stroke.in_palm_zone(at_angle(0.0, 100.0), geom), "Right hand from Down/Move survives a zero-tilt Up");
    assert!(!stroke.in_palm_zone(at_angle(225.0, 100.0), geom), "Left-down 225 deg stays outside the Right sector");
}

#[test]
fn palm_zone_keeps_auto_hand_across_unclear_moves_and_reverses_on_clear_tilt() {
    use crate::{ContactArbiter, DrawingHand, PEN_TILT_HAND_THRESHOLD_RAD, PalmGeometry, TouchDecision::*, TouchRisk};

    let geom = PalmGeometry::new([1400.0, 820.0], None);
    let offset = |origin: [f32; 2], deg: f32, dist: f32| -> [f32; 2] {
        let rad = deg.to_radians();
        [origin[0] + dist * rad.cos(), origin[1] - dist * rad.sin()]
    };
    let check_allow = |a: &mut ContactArbiter, id: u64, pos: [f32; 2]| {
        let d = a.admit_touch_with(id, PointerPhase::Down, Some(pos), geom, TouchRisk::Standard, true);
        let _ = a.admit_touch_with(id, PointerPhase::Up, Some(pos), geom, TouchRisk::Standard, true);
        d
    };

    for (clear_tilt, unclear_tilts, free_deg, blocked_deg) in [
        ([0.35, 0.40], [Some([0.10, 0.40]), Some([PEN_TILT_HAND_THRESHOLD_RAD, 0.40]), Some([0.0, 0.0]), None], 225.0, 0.0),
        ([-0.35, 0.40], [Some([-0.10, 0.40]), Some([-PEN_TILT_HAND_THRESHOLD_RAD, 0.40]), Some([0.0, 0.0]), None], 315.0, 180.0),
    ] {
        for unclear in unclear_tilts {
            let mut a = ContactArbiter::new(PalmPolicy { drawing_hand: DrawingHand::Auto, ignore_fingers_on_controls: false });
            let start = [183.0, 354.0];
            let moved = [195.0, 362.0];
            a.on_pen_event(7, PointerPhase::Down, Some(start), Some(clear_tilt), None);
            a.on_pen_event(7, PointerPhase::Move, Some(moved), unclear, None);
            assert_eq!(check_allow(&mut a, 1, offset(moved, free_deg, 212.0)), Allow, "clear={clear_tilt:?} unclear={unclear:?} free={free_deg}");
            assert_eq!(check_allow(&mut a, 2, offset(moved, blocked_deg, 100.0)), Suppress, "clear={clear_tilt:?} unclear={unclear:?} blocked={blocked_deg}");
        }
    }

    let mut late = ContactArbiter::new(PalmPolicy { drawing_hand: DrawingHand::Auto, ignore_fingers_on_controls: false });
    let p0 = [300.0, 350.0];
    let p1 = [320.0, 355.0];
    let p2 = [340.0, 360.0];
    late.on_pen_event(7, PointerPhase::Down, Some(p0), Some([0.0, 0.40]), None);
    assert_eq!(check_allow(&mut late, 10, offset(p0, 225.0, 212.0)), Suppress, "unclear Down starts unknown");
    late.on_pen_event(7, PointerPhase::Move, Some(p1), Some([0.35, 0.40]), None);
    late.on_pen_event(7, PointerPhase::Move, Some(p2), Some([0.05, 0.40]), None);
    assert_eq!(check_allow(&mut late, 11, offset(p2, 225.0, 212.0)), Allow, "first clear Move sets Right and survives unclear Move");
    assert_eq!(check_allow(&mut late, 12, offset(p2, 0.0, 100.0)), Suppress);

    let p3 = [360.0, 365.0];
    let p4 = [380.0, 370.0];
    late.on_pen_event(7, PointerPhase::Move, Some(p3), Some([-0.35, 0.40]), None);
    late.on_pen_event(7, PointerPhase::Move, Some(p4), Some([0.05, 0.40]), None);
    assert_eq!(check_allow(&mut late, 13, offset(p4, 315.0, 212.0)), Allow, "clear reversal switches to Left and survives unclear Move");
    assert_eq!(check_allow(&mut late, 14, offset(p4, 180.0, 100.0)), Suppress);
}

#[test]
fn palm_zone_starts_fresh_on_down_isolates_hover_and_tracks_hand_per_pen_id() {
    use crate::{ContactArbiter, DrawingHand, PalmGeometry, TouchDecision::*, TouchRisk};

    let geom = PalmGeometry::new([1400.0, 820.0], None);
    let pen = [500.0, 400.0];
    let offset = |origin: [f32; 2], deg: f32, dist: f32| -> [f32; 2] {
        let rad = deg.to_radians();
        [origin[0] + dist * rad.cos(), origin[1] - dist * rad.sin()]
    };
    let check_allow = |a: &mut ContactArbiter, id: u64, pos: [f32; 2]| {
        let d = a.admit_touch_with(id, PointerPhase::Down, Some(pos), geom, TouchRisk::Standard, true);
        let _ = a.admit_touch_with(id, PointerPhase::Up, Some(pos), geom, TouchRisk::Standard, true);
        d
    };
    let assert_unknown = |a: &mut ContactArbiter, origin: [f32; 2], label: &str| {
        assert!(a.in_palm_zone(offset(origin, 225.0, 212.0), geom), "{label}: 225 deg inside unknown");
        assert!(a.in_palm_zone(offset(origin, 315.0, 212.0), geom), "{label}: 315 deg inside unknown");
        assert!(!a.in_palm_zone(offset(origin, 0.0, 100.0), geom), "{label}: 0 deg outside unknown");
        assert!(!a.in_palm_zone(offset(origin, 180.0, 100.0), geom), "{label}: 180 deg outside unknown");
    };

    for unclear in [Some([0.0, 0.0]), Some([0.10, 0.40]), None] {
        let mut h = ContactArbiter::new(PalmPolicy { drawing_hand: DrawingHand::Auto, ignore_fingers_on_controls: false });
        h.observe_pen_hover(None, pen, Some([0.35, 0.40]), geom, &[]);
        h.observe_pen_hover(None, pen, unclear, geom, &[]);
        assert_unknown(&mut h, pen, "clear hover then unclear hover");

        let mut hd = ContactArbiter::new(PalmPolicy { drawing_hand: DrawingHand::Auto, ignore_fingers_on_controls: false });
        hd.observe_pen_hover(None, pen, Some([0.35, 0.40]), geom, &[]);
        hd.on_pen_event(7, PointerPhase::Down, Some(pen), unclear, None);
        assert_unknown(&mut hd, pen, "clear hover then unclear Down");
    }

    for end_kind in ["up", "cancel_pos", "cancel_none", "leave", "end_live_pens"] {
        for unclear in [Some([0.0, 0.0]), None] {
            let mut a = ContactArbiter::new(PalmPolicy { drawing_hand: DrawingHand::Auto, ignore_fingers_on_controls: false });
            a.on_pen_event(7, PointerPhase::Down, Some(pen), Some([0.35, 0.40]), None);
            match end_kind {
                "up" => { a.on_pen_event(7, PointerPhase::Up, Some(pen), Some([0.0, 0.0]), None); }
                "cancel_pos" => { a.on_pen_event(7, PointerPhase::Cancel, Some(pen), Some([0.0, 0.0]), None); }
                "cancel_none" => { a.on_pen_event(7, PointerPhase::Cancel, None, None, None); }
                "leave" => { a.on_pen_event(7, PointerPhase::Leave, None, None, None); }
                "end_live_pens" => { a.end_live_pens(); }
                _ => unreachable!(),
            }
            a.on_pen_event(7, PointerPhase::Down, Some(pen), unclear, None);
            assert_unknown(&mut a, pen, &format!("after {end_kind} fresh unclear Down {unclear:?}"));
        }
    }

    let mut multi = ContactArbiter::new(PalmPolicy { drawing_hand: DrawingHand::Auto, ignore_fingers_on_controls: false });
    let p7 = [500.0, 400.0];
    let p8 = [700.0, 400.0];
    let p7m = [510.0, 405.0];
    multi.on_pen_event(7, PointerPhase::Down, Some(p7), Some([0.35, 0.40]), None);
    multi.on_pen_event(8, PointerPhase::Down, Some(p8), Some([-0.35, 0.40]), None);
    multi.on_pen_event(7, PointerPhase::Move, Some(p7m), Some([0.05, 0.40]), None);
    assert_eq!(check_allow(&mut multi, 20, offset(p7m, 225.0, 212.0)), Allow, "ID 7 keeps Right after ID 8 Left Down");
    assert_eq!(check_allow(&mut multi, 21, offset(p7m, 0.0, 100.0)), Suppress, "ID 7 Right suppresses 0 deg");

    let mut hov = ContactArbiter::new(PalmPolicy { drawing_hand: DrawingHand::Auto, ignore_fingers_on_controls: false });
    hov.on_pen_event(7, PointerPhase::Down, Some(p7), Some([0.35, 0.40]), None);
    hov.observe_pen_hover(None, p8, Some([-0.35, 0.40]), geom, &[]);
    hov.on_pen_event(7, PointerPhase::Move, Some(p7m), Some([0.05, 0.40]), None);
    assert_eq!(check_allow(&mut hov, 30, offset(p7m, 225.0, 212.0)), Allow, "ID 7 keeps Right across intervening Left hover");
    assert_eq!(check_allow(&mut hov, 31, offset(p7m, 0.0, 100.0)), Suppress);
}

#[test]
fn continuous_hover_handoff_keeps_hand_on_same_time_match_and_discards_otherwise() {
    use crate::{ContactArbiter, DrawingHand, PalmGeometry, PenHandoffSource, TouchDecision::*, TouchRisk};

    let geom = PalmGeometry::new([960.0, 600.0], None);
    let b6_up = [900.0, 154.25];
    let b6_finger = [936.45, 172.4];
    let b9_up = [916.0, 148.25];
    let b9_finger = [936.45, 166.4];
    let clear_r = Some([0.349_f32, 0.0]);
    let clear_l = Some([-0.349_f32, 0.0]);
    let unclear = Some([0.0_f32, 0.349]);
    let src = PenHandoffSource { device_id: 541, contact: 1, tool_kind: 0 };
    let t_up = 30_000_000u64;
    let check_allow = |a: &mut ContactArbiter, id: u64, pos: [f32; 2]| {
        let d = a.admit_touch_with(id, PointerPhase::Down, Some(pos), geom, TouchRisk::Standard, true);
        let _ = a.admit_touch_with(id, PointerPhase::Up, Some(pos), geom, TouchRisk::Standard, true);
        d
    };
    let hover_for = |a: &mut ContactArbiter, s: PenHandoffSource, t: u64, pos: [f32; 2], tilt: Option<[f32; 2]>| {
        let _ = a.observe_pen_hover(Some((s, t)), pos, tilt, geom, &[]);
    };
    let make = || ContactArbiter::new(PalmPolicy { drawing_hand: DrawingHand::Auto, ignore_fingers_on_controls: false });

    let mut match_case = make();
    match_case.on_pen_event(1, PointerPhase::Down, Some([936.0, 175.75]), clear_r, None);
    match_case.on_pen_event(1, PointerPhase::Up, Some(b6_up), clear_r, Some((src, t_up)));
    assert!(!match_case.pen_active(), "Up retires contact immediately");
    assert_eq!(check_allow(&mut match_case, 1, b6_finger), Allow, "pending offer alone does not keep palm zone active");
    hover_for(&mut match_case, src, t_up, b6_up, unclear);
    hover_for(&mut match_case, src, t_up + 8_000_000, [b6_up[0] - 0.05, b6_up[1] + 0.05], unclear);
    assert_eq!(check_allow(&mut match_case, 2, b6_finger), Suppress, "B6 continuous hover keeps Right hand");
    match_case.end_pen_hover();
    assert_eq!(check_allow(&mut match_case, 3, b6_finger), Allow, "after Exit with no anchor, B6 slides again");

    let mut b9 = make();
    b9.on_pen_event(1, PointerPhase::Down, Some([936.0, 175.75]), clear_r, None);
    b9.on_pen_event(1, PointerPhase::Up, Some(b9_up), unclear, Some((src, t_up)));
    hover_for(&mut b9, src, t_up, b9_up, unclear);
    assert_eq!(check_allow(&mut b9, 4, b9_finger), Suppress, "saved Right side carries across unclear Up and unclear Hover");

    let mut clear_up_wins = make();
    clear_up_wins.on_pen_event(1, PointerPhase::Down, Some([936.0, 175.75]), clear_r, None);
    clear_up_wins.on_pen_event(1, PointerPhase::Up, Some(b6_up), clear_l, Some((src, t_up)));
    hover_for(&mut clear_up_wins, src, t_up, b6_up, unclear);
    assert_eq!(check_allow(&mut clear_up_wins, 5, b6_finger), Allow, "clear Left tilt on Up wins over saved Right");

    let mut rev = make();
    rev.on_pen_event(1, PointerPhase::Down, Some([936.0, 175.75]), clear_r, None);
    rev.on_pen_event(1, PointerPhase::Up, Some(b6_up), clear_r, Some((src, t_up)));
    hover_for(&mut rev, src, t_up, b6_up, unclear);
    hover_for(&mut rev, src, t_up + 5_000_000, b6_up, clear_l);
    hover_for(&mut rev, src, t_up + 10_000_000, b6_up, unclear);
    assert_eq!(check_allow(&mut rev, 6, b6_finger), Allow, "clear Left reversal remembered across later unclear move in same hover");

    let mut orphan = make();
    orphan.observe_pen_hover(None, b6_up, clear_r, geom, &[]);
    orphan.end_pen_hover();
    orphan.on_pen_event(1, PointerPhase::Up, Some(b6_up), unclear, Some((src, t_up)));
    hover_for(&mut orphan, src, t_up, b6_up, unclear);
    assert_eq!(check_allow(&mut orphan, 7, b6_finger), Allow, "orphan Up never seeds handoff from global last_pen");

    for (label, hov_src, hov_t) in [
        ("one tick late", src, t_up + 1),
        ("other device", PenHandoffSource { device_id: 542, ..src }, t_up),
        ("other contact", PenHandoffSource { contact: 2, ..src }, t_up),
        ("other tool end", PenHandoffSource { tool_kind: 1, ..src }, t_up),
    ] {
        let mut a = make();
        a.on_pen_event(1, PointerPhase::Down, Some([936.0, 175.75]), clear_r, None);
        a.on_pen_event(1, PointerPhase::Up, Some(b6_up), clear_r, Some((src, t_up)));
        hover_for(&mut a, hov_src, hov_t, b6_up, unclear);
        assert_eq!(check_allow(&mut a, 10, b6_finger), Allow, "{label}: mismatch discards handoff so B6 escapes unknown sector");
    }

    for kind in ["cancel_pos", "cancel_none", "leave", "end_live_pens", "fresh_down", "exit"] {
        let mut a = make();
        a.on_pen_event(1, PointerPhase::Down, Some([936.0, 175.75]), clear_r, None);
        match kind {
            "cancel_pos" => { a.on_pen_event(1, PointerPhase::Cancel, Some(b6_up), clear_r, None); }
            "cancel_none" => { a.on_pen_event(1, PointerPhase::Cancel, None, None, None); }
            "leave" => { a.on_pen_event(1, PointerPhase::Leave, None, None, None); }
            "end_live_pens" => {
                a.on_pen_event(1, PointerPhase::Up, Some(b6_up), clear_r, Some((src, t_up)));
                a.end_live_pens();
            }
            "fresh_down" => {
                a.on_pen_event(1, PointerPhase::Up, Some(b6_up), clear_r, Some((src, t_up)));
                a.on_pen_event(1, PointerPhase::Down, Some(b6_up), unclear, None);
                a.on_pen_event(1, PointerPhase::Up, Some(b6_up), unclear, Some((src, t_up + 5)));
            }
            "exit" => {
                a.on_pen_event(1, PointerPhase::Up, Some(b6_up), clear_r, Some((src, t_up)));
                hover_for(&mut a, src, t_up, b6_up, unclear);
                a.end_pen_hover();
            }
            _ => unreachable!(),
        }
        let check_t = if kind == "fresh_down" { t_up + 5 } else { t_up };
        hover_for(&mut a, src, check_t, b6_up, unclear);
        assert_eq!(check_allow(&mut a, 20, b6_finger), Allow, "{kind}: handoff discarded");
    }
}

#[test]
fn the_palm_zone_ends_with_the_pen_unless_a_palm_it_caught_still_rests() {
    use crate::{ContactArbiter, DrawingHand, PalmGeometry, TouchDecision::*, TouchRisk};

    let (pen, tilt) = ([600.0, 450.0], Some([0.35, 0.0]));
    let (in_zone, beside, outside) = ([680.0, 520.0], [720.0, 540.0], [200.0, 200.0]);
    let geom = PalmGeometry::new([1200.0, 900.0], None);
    let touch = |a: &mut ContactArbiter, id, phase, pos| {
        a.admit_touch(id, phase, Some(pos), geom, TouchRisk::Standard)
    };
    for (hovers, ignore_fingers_on_controls) in [(false, false), (true, false), (false, true)] {
        let policy = PalmPolicy { drawing_hand: DrawingHand::Right, ignore_fingers_on_controls };
        let stroke = |a: &mut ContactArbiter| {
            a.on_pen_event(7, PointerPhase::Down, Some(pen), tilt, None);
            a.on_pen_event(7, PointerPhase::Up, Some(pen), tilt, None);
            if hovers { a.observe_pen_hover(None, pen, tilt, geom, &[]); }
        };
        let after_lift = if ignore_fingers_on_controls { Suppress } else { Allow };

        let mut a = ContactArbiter::new(policy);
        stroke(&mut a);
        if hovers {
            assert_eq!(touch(&mut a, 1, PointerPhase::Down, in_zone), Suppress, "the zone holds while the pen hovers");
            touch(&mut a, 1, PointerPhase::Up, in_zone);
            a.end_pen_hover();
        }
        for (id, pos) in [(2, in_zone), (3, beside)] {
            assert_eq!(touch(&mut a, id, PointerPhase::Down, pos), after_lift, "a two-finger tap works as soon as the pen is away");
        }
        for (id, pos) in [(2, in_zone), (3, beside)] {
            assert_eq!(touch(&mut a, id, PointerPhase::Up, pos), after_lift);
        }

        let mut a = ContactArbiter::new(policy);
        a.observe_pen_hover(None, pen, tilt, geom, &[]);
        assert_eq!(touch(&mut a, 1, PointerPhase::Down, in_zone), Suppress);
        stroke(&mut a);
        a.end_pen_hover();
        for (id, phase) in [(2, PointerPhase::Down), (1, PointerPhase::Up), (3, PointerPhase::Down), (2, PointerPhase::Up), (3, PointerPhase::Up)] {
            assert_eq!(touch(&mut a, id, phase, beside), Suppress, "a resting palm that shifts stays rejected");
        }
        assert_eq!(touch(&mut a, 4, PointerPhase::Down, in_zone), after_lift, "the zone ends with the last of the palm");
    }

    let mut a = ContactArbiter::new(PalmPolicy { drawing_hand: DrawingHand::Right, ignore_fingers_on_controls: false });
    a.on_pen_event(7, PointerPhase::Down, Some(pen), tilt, None);
    assert_eq!(touch(&mut a, 1, PointerPhase::Down, outside), Suppress);
    a.on_pen_event(7, PointerPhase::Up, Some(pen), tilt, None);
    assert_eq!(touch(&mut a, 2, PointerPhase::Down, in_zone), Allow, "a finger outside the zone is not a palm");
}

#[test]
fn pen_arrival_classifier_anchors_in_zone_preserves_outside_on_hover_and_keeps_view_on_down() {
    use crate::{ContactArbiter, DrawingHand, PalmGeometry, PenTouchAction, TouchDecision, TouchRisk};

    let geom = PalmGeometry::new([1200.0, 900.0], None);

    let mut right = ContactArbiter::new(PalmPolicy { drawing_hand: DrawingHand::Right, ignore_fingers_on_controls: false });
    assert_eq!(right.admit_touch(1, PointerPhase::Down, Some([680.0, 500.0]), geom, TouchRisk::Standard), TouchDecision::Allow);
    assert_eq!(right.admit_touch(2, PointerPhase::Down, Some([350.0, 300.0]), geom, TouchRisk::Standard), TouchDecision::Allow);
    let hover = right.observe_pen_hover(None, [600.0, 450.0], Some([0.35, 0.0]), geom, &[(1, [680.0, 500.0]), (2, [350.0, 300.0])]);
    assert_eq!(hover, vec![(1, PenTouchAction::Cancel), (2, PenTouchAction::Continue)]);
    assert!(right.is_touch_suppressed(1) && !right.is_touch_suppressed(2));

    let hover_move = right.observe_pen_hover(None, [300.0, 260.0], Some([0.35, 0.0]), geom, &[(2, [350.0, 300.0])]);
    assert!(hover_move.is_empty());

    right.end_pen_hover();
    assert_eq!(right.admit_touch(3, PointerPhase::Down, Some([350.0, 300.0]), geom, TouchRisk::Standard), TouchDecision::Suppress, "a palm caught on arrival keeps the zone after hover exit");
    assert_eq!(right.admit_touch(3, PointerPhase::Up, Some([350.0, 300.0]), geom, TouchRisk::Standard), TouchDecision::Suppress);
    let reentry = right.observe_pen_hover(None, [280.0, 260.0], Some([0.35, 0.0]), geom, &[(2, [350.0, 300.0])]);
    assert_eq!(reentry, vec![(2, PenTouchAction::Cancel)], "hover re-entry beside a resting palm must re-evaluate at new pose");
    assert_eq!(right.admit_touch(1, PointerPhase::Up, Some([680.0, 500.0]), geom, TouchRisk::Standard), TouchDecision::Suppress);
    assert_eq!(right.admit_touch(2, PointerPhase::Up, Some([350.0, 300.0]), geom, TouchRisk::Standard), TouchDecision::Suppress);
    right.end_pen_hover();
    assert_eq!(right.admit_touch(4, PointerPhase::Down, Some([350.0, 300.0]), geom, TouchRisk::Standard), TouchDecision::Allow);

    let mut down = ContactArbiter::new(PalmPolicy { drawing_hand: DrawingHand::Right, ignore_fingers_on_controls: false });
    assert_eq!(down.admit_touch(10, PointerPhase::Down, Some([680.0, 500.0]), geom, TouchRisk::Standard), TouchDecision::Allow);
    assert_eq!(down.admit_touch(11, PointerPhase::Down, Some([200.0, 200.0]), geom, TouchRisk::Standard), TouchDecision::Allow);
    let actions = down.on_pen_down(7, [600.0, 450.0], Some([0.35, 0.0]), geom, &[(10, [680.0, 500.0]), (11, [200.0, 200.0])]);
    assert_eq!(actions, vec![(10, PenTouchAction::Cancel), (11, PenTouchAction::CancelKeepView)]);
    down.on_pen_event(7, PointerPhase::Up, Some([600.0, 450.0]), Some([0.35, 0.0]), None);
    assert_eq!(down.admit_touch(12, PointerPhase::Down, Some([690.0, 510.0]), geom, TouchRisk::Standard), TouchDecision::Suppress, "in-zone Down contact is anchored");
    assert_eq!(down.admit_touch(12, PointerPhase::Up, Some([690.0, 510.0]), geom, TouchRisk::Standard), TouchDecision::Suppress);
    assert_eq!(down.admit_touch(10, PointerPhase::Up, Some([680.0, 500.0]), geom, TouchRisk::Standard), TouchDecision::Suppress);
    assert_eq!(down.admit_touch(13, PointerPhase::Down, Some([680.0, 500.0]), geom, TouchRisk::Standard), TouchDecision::Allow, "outside CancelKeepView contact must not anchor");

    let mut left = ContactArbiter::new(PalmPolicy { drawing_hand: DrawingHand::Left, ignore_fingers_on_controls: false });
    let left_actions = left.on_pen_down(7, [600.0, 450.0], Some([-0.35, 0.0]), geom, &[(20, [520.0, 500.0]), (21, [680.0, 500.0])]);
    assert_eq!(left_actions, vec![(20, PenTouchAction::Cancel), (21, PenTouchAction::CancelKeepView)]);

    let mut unknown = ContactArbiter::new(PalmPolicy { drawing_hand: DrawingHand::Auto, ignore_fingers_on_controls: false });
    let unknown_actions = unknown.on_pen_down(7, [600.0, 450.0], Some([0.0, 0.0]), geom, &[(30, [600.0, 540.0]), (31, [600.0, 320.0])]);
    assert_eq!(unknown_actions, vec![(30, PenTouchAction::Cancel), (31, PenTouchAction::CancelKeepView)]);
}

#[test]
fn focus_loss_end_live_pens_preserves_anchor_across_regain() {
    use crate::{ContactArbiter, DrawingHand, PalmGeometry, PenTouchAction, TouchDecision, TouchRisk};

    let pen_pos = [600.0, 450.0];
    let in_zone = [680.0, 500.0];
    let geom = PalmGeometry::new([1200.0, 900.0], None);

    let mut anchor = ContactArbiter::new(PalmPolicy { drawing_hand: DrawingHand::Right, ignore_fingers_on_controls: false });
    assert_eq!(anchor.admit_touch(1, PointerPhase::Down, Some(in_zone), geom, TouchRisk::Standard), TouchDecision::Allow);
    assert_eq!(anchor.observe_pen_hover(None, pen_pos, Some([0.35, 0.0]), geom, &[(1, in_zone)]), vec![(1, PenTouchAction::Cancel)]);
    anchor.end_pen_hover();
    anchor.end_live_pens();
    assert_eq!(anchor.admit_touch(2, PointerPhase::Down, Some(in_zone), geom, TouchRisk::Standard), TouchDecision::Suppress,
        "after focus loss and regain while anchor A rests, in-zone B must stay blocked");
    assert_eq!(anchor.admit_touch(2, PointerPhase::Up, Some(in_zone), geom, TouchRisk::Standard), TouchDecision::Suppress);
    assert_eq!(anchor.admit_touch(1, PointerPhase::Up, Some(in_zone), geom, TouchRisk::Standard), TouchDecision::Suppress);
    assert_eq!(anchor.admit_touch(3, PointerPhase::Down, Some(in_zone), geom, TouchRisk::Standard), TouchDecision::Allow);
}

#[test]
fn coasting_nested_scroll_owns_down_immediately_for_inner_outer_and_both() {
    use crate::{CompositorMotionState, Effect, ScrollHitOffset};
    use ParentedEvent as E;
    use PointerPhase::*;

    let viewport = [600.0, 400.0];
    let ms = 1_000_000u64;
    let scroll_offsets = |ctx: &ParentedCtx, comp: &CompositorMotionState| -> Vec<ScrollHitOffset> {
        [
            (ScrollAreaKey(10), ctx.outer_v),
            (ScrollAreaKey(11), ctx.inner_h),
            (ScrollAreaKey(12), ctx.inner_v),
        ]
        .into_iter()
        .map(|(key, b)| ScrollHitOffset {
            scroll_id: b.scroll_id,
            viewport_rect: b.viewport_rect,
            delta_y: 0.0,
            offset_y: None,
            axis: b.axis,
            coasting: comp.is_scroll_coasting(key),
        })
        .collect()
    };
    let send = |c: &mut Components<ParentedComponent>, ctx: &mut ParentedCtx, hits: &OwnedHits<ParentedTarget, u8>, comp: &mut CompositorMotionState, src: PointerSource, phase: PointerPhase, pos: [f32; 2], ns: u64| {
        let scrolls = scroll_offsets(ctx, comp);
        let ev = PointerEvent::from_source(src, phase, pos, viewport, ns).with_device_ns(ns);
        let current = matches!(phase, PointerPhase::Down | PointerPhase::Move | PointerPhase::Up)
            .then(|| hits.hit_test_owned_for(pos, src).map(|(_, owner, target, rect)| (RoutedHit { owner, target: *target }, rect)))
            .flatten();
        let upd = c.route_mounted_pointer(ctx, hits, &scrolls, ev, current).0;
        let effects: Vec<_> = upd.effects_iter().cloned().collect();
        comp.apply_effects(&effects);
        upd
    };
    let fling = |c: &mut Components<ParentedComponent>, ctx: &mut ParentedCtx, hits: &OwnedHits<ParentedTarget, u8>, comp: &mut CompositorMotionState, src: PointerSource, start: [f32; 2], t: &mut u64| {
        let _ = send(c, ctx, hits, comp, src, Down, start, *t);
        for step in 1..=4 {
            *t += 8 * ms;
            let _ = send(c, ctx, hits, comp, src, Move, [start[0], start[1] - 20.0 * step as f32], *t);
        }
        *t += 8 * ms;
        let up = send(c, ctx, hits, comp, src, Up, [start[0], start[1] - 80.0], *t);
        assert!(up.effects_iter().any(|e| matches!(e, Effect::StartFling(_))), "fling must start on release");
    };

    for (dev_name, src) in [("finger", PointerSource::Touch { id: 1 }), ("pen", PointerSource::Pen { tool_id: 7 })] {
        let mut ctx = ParentedCtx::new();
        let hits = build_parented_hits(&ctx, true);
        let inner_child = [70.0, 140.0];
        let outer_child = [70.0, 260.0];

        let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        c.push(ParentedComponent::default());
        let mut comp = CompositorMotionState::new();
        let mut t = 100 * ms;
        fling(&mut c, &mut ctx, &hits, &mut comp, src, inner_child, &mut t);
        t += 80 * ms;
        let inner_before = c.get(&0).unwrap().inner_v.offset_y();
        let down = send(&mut c, &mut ctx, &hits, &mut comp, src, Down, inner_child, t);
        assert!(down.effects_iter().any(|e| *e == Effect::CancelFling(ScrollAreaKey(12))),
            "{dev_name} inner-only: Down must emit CancelFling for inner_v");
        assert_eq!(c.get(&0).unwrap().eager_downs, 0, "{dev_name} inner-only: EagerChild must not receive Down");
        assert!(c.pressed().is_none() && c.contact().is_none(), "{dev_name} inner-only: no press highlight");
        let _ = send(&mut c, &mut ctx, &hits, &mut comp, src, Move, [inner_child[0], inner_child[1] - 3.0], t + 16 * ms);
        assert!((c.get(&0).unwrap().inner_v.offset_y() - (inner_before + 3.0)).abs() < 0.5,
            "{dev_name} inner-only: 3 pt move below slop must drag inner_v immediately");
        assert_eq!(c.get(&0).unwrap().outer_v.offset_y(), 0.0, "{dev_name} inner-only: outer_v must stay still");
        let up = send(&mut c, &mut ctx, &hits, &mut comp, src, Up, [inner_child[0], inner_child[1] - 3.0], t + 32 * ms);
        assert!(up.intents_iter().next().is_none(), "{dev_name} inner-only: lift must emit no child intent");

        let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        c.push(ParentedComponent::default());
        let mut comp = CompositorMotionState::new();
        let mut t = 100 * ms;
        fling(&mut c, &mut ctx, &hits, &mut comp, src, outer_child, &mut t);
        t += 80 * ms;
        let outer_before = c.get(&0).unwrap().outer_v.offset_y();
        let down = send(&mut c, &mut ctx, &hits, &mut comp, src, Down, inner_child, t);
        assert!(down.effects_iter().any(|e| *e == Effect::CancelFling(ScrollAreaKey(10))),
            "{dev_name} outer-only: Down inside inner_v must stop coasting outer_v");
        assert_eq!(c.get(&0).unwrap().eager_downs, 0, "{dev_name} outer-only: EagerChild must not receive Down");
        let _ = send(&mut c, &mut ctx, &hits, &mut comp, src, Move, [inner_child[0], inner_child[1] - 3.0], t + 16 * ms);
        assert!((c.get(&0).unwrap().outer_v.offset_y() - (outer_before + 3.0)).abs() < 0.5,
            "{dev_name} outer-only: 3 pt move below slop must drag outer_v immediately");
        assert_eq!(c.get(&0).unwrap().inner_v.offset_y(), 0.0, "{dev_name} outer-only: resting inner_v must stay still");
        let up = send(&mut c, &mut ctx, &hits, &mut comp, src, Up, [inner_child[0], inner_child[1] - 3.0], t + 32 * ms);
        assert!(up.intents_iter().next().is_none());

        let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        c.push(ParentedComponent::default());
        let mut comp = CompositorMotionState::new();
        let mut t = 100 * ms;
        fling(&mut c, &mut ctx, &hits, &mut comp, src, inner_child, &mut t);
        t += 20 * ms;
        fling(&mut c, &mut ctx, &hits, &mut comp, src, outer_child, &mut t);
        t += 80 * ms;
        let inner_before = c.get(&0).unwrap().inner_v.offset_y();
        let outer_before = c.get(&0).unwrap().outer_v.offset_y();
        let down = send(&mut c, &mut ctx, &hits, &mut comp, src, Down, inner_child, t);
        assert!(down.effects_iter().any(|e| *e == Effect::CancelFling(ScrollAreaKey(12))),
            "{dev_name} both: Down must stop inner_v");
        assert!(down.effects_iter().any(|e| *e == Effect::CancelFling(ScrollAreaKey(10))),
            "{dev_name} both: Down must stop outer_v in the same frame");
        let up = send(&mut c, &mut ctx, &hits, &mut comp, src, Up, inner_child, t + 20 * ms);
        assert!(up.intents_iter().next().is_none() && !up.effects_iter().any(|e| matches!(e, Effect::StartFling(_))),
            "{dev_name} both: still lift must emit no intent and no fling");
        assert_eq!(c.get(&0).unwrap().inner_v.offset_y(), inner_before);
        assert_eq!(c.get(&0).unwrap().outer_v.offset_y(), outer_before);

        t += 60 * ms;
        fling(&mut c, &mut ctx, &hits, &mut comp, src, inner_child, &mut t);
        t += 20 * ms;
        fling(&mut c, &mut ctx, &hits, &mut comp, src, outer_child, &mut t);
        t += 80 * ms;
        let inner_before = c.get(&0).unwrap().inner_v.offset_y();
        let outer_before = c.get(&0).unwrap().outer_v.offset_y();
        let down = send(&mut c, &mut ctx, &hits, &mut comp, src, Down, inner_child, t);
        assert!(down.effects_iter().any(|e| *e == Effect::CancelFling(ScrollAreaKey(12)))
            && down.effects_iter().any(|e| *e == Effect::CancelFling(ScrollAreaKey(10))));
        let _ = send(&mut c, &mut ctx, &hits, &mut comp, src, Move, [inner_child[0], inner_child[1] - 3.0], t + 16 * ms);
        assert!((c.get(&0).unwrap().inner_v.offset_y() - (inner_before + 3.0)).abs() < 0.5,
            "{dev_name} both: innermost coasting scroll must own the drag");
        assert_eq!(c.get(&0).unwrap().outer_v.offset_y(), outer_before,
            "{dev_name} both: outer coasting scroll must stay stopped");
        let _ = send(&mut c, &mut ctx, &hits, &mut comp, src, Up, [inner_child[0], inner_child[1] - 3.0], t + 32 * ms);

        let _ = send(&mut c, &mut ctx, &hits, &mut comp, src, Down, outer_child, t + 60 * ms);
        let tap = send(&mut c, &mut ctx, &hits, &mut comp, src, Up, outer_child, t + 80 * ms);
        assert_eq!(tap.intents_iter().copied().collect::<Vec<_>>(), vec![E::PlainTap],
            "{dev_name}: next tap on resting list must still activate");
    }

    let mut ctx = ParentedCtx::new();
    let hits = build_parented_hits(&ctx, true);
    let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    c.push(ParentedComponent::default());
    let mut comp = CompositorMotionState::new();
    let mut t = 100 * ms;
    fling(&mut c, &mut ctx, &hits, &mut comp, PointerSource::Touch { id: 1 }, [70.0, 260.0], &mut t);
    t += 80 * ms;
    let mouse = PointerSource::Mouse { button: crate::MouseButton::Primary };
    let _ = send(&mut c, &mut ctx, &hits, &mut comp, mouse, Down, [70.0, 260.0], t);
    let up = send(&mut c, &mut ctx, &hits, &mut comp, mouse, Up, [70.0, 260.0], t + 20 * ms);
    assert_eq!(up.intents_iter().copied().collect::<Vec<_>>(), vec![E::PlainTap],
        "mouse click on coasting list remains unchanged");
}

#[test]
fn coasting_scroll_first_move_produces_same_drag_state_as_slop_won_drag() {
    use crate::{CompositorMotionState, ScrollHitOffset};
    use PointerPhase::*;

    let viewport = [600.0, 400.0];
    let ms = 1_000_000u64;
    let send = |c: &mut Components<ParentedComponent>, ctx: &mut ParentedCtx, hits: &OwnedHits<ParentedTarget, u8>, comp: &mut CompositorMotionState, src: PointerSource, phase: PointerPhase, pos: [f32; 2], ns: u64| {
        let scrolls = [ScrollHitOffset {
            scroll_id: ctx.outer_v.scroll_id,
            viewport_rect: ctx.outer_v.viewport_rect,
            delta_y: 0.0,
            offset_y: None,
            axis: ctx.outer_v.axis,
            coasting: comp.is_scroll_coasting(ScrollAreaKey(10)),
        }];
        let ev = PointerEvent::from_source(src, phase, pos, viewport, ns).with_device_ns(ns);
        let current = matches!(phase, PointerPhase::Down | PointerPhase::Move | PointerPhase::Up)
            .then(|| hits.hit_test_owned_for(pos, src).map(|(_, owner, target, rect)| (RoutedHit { owner, target: *target }, rect)))
            .flatten();
        let upd = c.route_mounted_pointer(ctx, hits, &scrolls, ev, current).0;
        let effects: Vec<_> = upd.effects_iter().cloned().collect();
        comp.apply_effects(&effects);
        upd
    };

    for (dev_name, src) in [("finger", PointerSource::Touch { id: 1 }), ("pen", PointerSource::Pen { tool_id: 7 })] {
        let mut ctx = ParentedCtx::new();
        let hits = build_parented_hits(&ctx, true);
        let lane = crate::ContactLane::of(src);
        let pos = [70.0, 260.0];

        let mut caught = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        caught.push(ParentedComponent::default());
        let mut caught_comp = CompositorMotionState::new();
        let mut t = 100 * ms;
        let _ = send(&mut caught, &mut ctx, &hits, &mut caught_comp, src, Down, pos, t);
        for step in 1..=4 {
            t += 8 * ms;
            let _ = send(&mut caught, &mut ctx, &hits, &mut caught_comp, src, Move, [pos[0], pos[1] - 20.0 * step as f32], t);
        }
        t += 8 * ms;
        let _ = send(&mut caught, &mut ctx, &hits, &mut caught_comp, src, Up, [pos[0], pos[1] - 80.0], t);
        assert!(caught_comp.is_scroll_coasting(ScrollAreaKey(10)));
        let down_t = t + 80 * ms;
        let offset = caught.get(&0).unwrap().outer_v.offset_y();

        let _ = send(&mut caught, &mut ctx, &hits, &mut caught_comp, src, Down, pos, down_t);
        assert!(!caught_comp.is_scroll_coasting(ScrollAreaKey(10)));
        assert!(!caught.get(&0).unwrap().outer_v.has_active_drag(),
            "{dev_name}: drag begins on first Move, not before");
        let _ = send(&mut caught, &mut ctx, &hits, &mut caught_comp, src, Move, [pos[0], pos[1] - 12.0], down_t + 16 * ms);

        let mut slop_won = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        let mut comp = ParentedComponent::default();
        comp.outer_v.on_binding(ctx.outer_v, crate::LayoutPhase::Stable);
        comp.outer_v.sync_offset(offset, Some(ctx.outer_v.max_scroll_y));
        slop_won.push(comp);
        let mut slop_comp = CompositorMotionState::new();
        let _ = send(&mut slop_won, &mut ctx, &hits, &mut slop_comp, src, Down, pos, down_t);
        let _ = send(&mut slop_won, &mut ctx, &hits, &mut slop_comp, src, Move, [pos[0], pos[1] - 12.0], down_t + 16 * ms);

        assert_eq!(caught.captured_owner_in(lane), slop_won.captured_owner_in(lane),
            "{dev_name}: captured owner must match slop-won drag");
        assert_eq!(caught.pressed(), slop_won.pressed(),
            "{dev_name}: pressed state must match slop-won drag");
        assert_eq!(caught.contact(), slop_won.contact(),
            "{dev_name}: contact state must match slop-won drag");
        let offsets = |c: &Components<ParentedComponent>| { let v = &c.get(&0).unwrap().outer_v; (v.offset_y(), v.shown_offset_y()) };
        assert_eq!(offsets(&caught), offsets(&slop_won), "{dev_name}: scroll offset must match slop-won drag");
        assert!(caught.get(&0).unwrap().outer_v.active_chain_state().is_some(),
            "{dev_name}: caught coasting scroll must enter ScrollChain on first Move");
        assert_eq!(
            caught.get(&0).unwrap().outer_v.active_chain_state(),
            slop_won.get(&0).unwrap().outer_v.active_chain_state(),
            "{dev_name}: ScrollChain state after first Move on coasting scroll must equal slop-won drag",
        );

        let up_c = send(&mut caught, &mut ctx, &hits, &mut caught_comp, src, Up, [pos[0], pos[1] - 12.0], down_t + 32 * ms);
        let up_s = send(&mut slop_won, &mut ctx, &hits, &mut slop_comp, src, Up, [pos[0], pos[1] - 12.0], down_t + 32 * ms);
        assert_eq!(
            up_c.effects_iter().collect::<Vec<_>>(),
            up_s.effects_iter().collect::<Vec<_>>(),
            "{dev_name}: release effects must match slop-won drag",
        );
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ChainTarget {
    Body,
    Viewport,
    Button,
    Slider,
    DirectSurface,
    TextField,
    Undeclared,
    PullOut,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum ChainEvent {
    ButtonTap,
    SliderMove,
    DirectDown,
    TextDown,
    UndeclaredDown,
    PullOutDrag,
    SheetDismiss,
}

#[derive(Clone)]
struct ChainCtx {
    decl: crate::ScrollParentDecl,
    spec: crate::SettleSpec,
    viewport: ScrollBinding,
    open_extent: f32,
    built_extent: f32,
}

struct ChainSheetAdapter<'a> {
    track: &'a mut crate::SheetTrack<u8>,
    spec: &'a crate::SettleSpec,
    open_extent: f32,
    built_extent: f32,
    revision: u64,
    active_rev: &'a mut Option<u64>,
}

impl crate::ScrollParent<ChainEvent> for ChainSheetAdapter<'_> {
    fn is_full(&self, now_ns: u64) -> bool { self.track.is_full(self.spec, now_ns) }
    fn unbuilt_extent_growth(&self, now_ns: u64) -> f32 {
        (self.track.sample(now_ns).max(self.open_extent) - self.built_extent.max(self.open_extent)).max(0.0)
    }
    fn begin_chain(&mut self, event: &PointerEvent, now_ns: u64) -> bool {
        if !self.track.begin_chain(1, event, now_ns) {
            return false;
        }
        *self.active_rev = Some(self.revision);
        true
    }
    fn pre_scroll(&mut self, source: PointerSource, delta: f32, device_ns: u64, now_ns: u64) -> crate::ScrollParentStep<ChainEvent> {
        crate::ScrollParentStep::from_used(self.track.pre_scroll(self.spec, source, delta, device_ns, now_ns, false))
    }
    fn post_scroll(&mut self, source: PointerSource, delta: f32, allow_overshoot: bool, device_ns: u64, now_ns: u64) -> crate::ScrollParentStep<ChainEvent> {
        crate::ScrollParentStep::from_used(self.track.post_scroll(self.spec, source, delta, allow_overshoot, device_ns, now_ns, false))
    }
    fn release(&mut self, source: PointerSource, handoff: crate::ReleaseHandoff, began_by_scrolling: bool, now_ns: u64) -> Update<ChainEvent> {
        let step = self.track.release_chain(self.spec, source, handoff, began_by_scrolling, now_ns, false);
        if step == crate::SheetTrackStep::Ignored {
            return Update::ignored();
        }
        *self.active_rev = None;
        match step {
            crate::SheetTrackStep::Released { stop: 0, .. } => Update::intent(ChainEvent::SheetDismiss).with_rebuild(),
            _ => Update::consumed().with_rebuild(),
        }
    }
    fn finish_at_full(&mut self, source: PointerSource, _now_ns: u64) -> Update<ChainEvent> {
        if !self.track.finish_chain_at_full(self.spec, source) {
            return Update::ignored();
        }
        *self.active_rev = None;
        Update::consumed().with_rebuild()
    }
    fn cancel(&mut self, source: PointerSource, now_ns: u64) -> Update<ChainEvent> {
        if *self.active_rev == Some(self.revision) && self.track.cancel_owned(self.spec, source, now_ns, false) {
            *self.active_rev = None;
        }
        Update::consumed().with_rebuild()
    }
}

struct ChainComponent {
    track: crate::SheetTrack<u8>,
    active_rev: Option<u64>,
    scroll: ScrollView,
}

impl ChainComponent {
    fn new(initial: f32, stop: usize) -> Self {
        Self {
            track: crate::SheetTrack::new(initial, stop),
            active_rev: None,
            scroll: ScrollView::new(ScrollAreaKey(101)),
        }
    }
}

impl Component for ChainComponent {
    type Key = u8;
    type BuildCtx<'a> = ();
    type EventCtx<'a> = ChainCtx;
    type Target = ChainTarget;
    type Msg = ChainEvent;

    fn key(&self) -> u8 { 0 }

    fn scroll_area(ctx: &Self::EventCtx<'_>, target: &Self::Target) -> Option<ScrollBinding> {
        (*target == ChainTarget::Viewport).then_some(ctx.viewport)
    }

    fn scroll_parent(ctx: &Self::EventCtx<'_>, target: &Self::Target) -> Option<crate::ScrollParentDecl> {
        (*target == ChainTarget::Body).then_some(ctx.decl)
    }

    fn admits_scroll_parent(
        ctx: &Self::EventCtx<'_>,
        _parent: &RoutedHit<Self::Target, Self::Key>,
        leaf: &RoutedHit<Self::Target, Self::Key>,
        _leaf_rect: Rect,
        leaf_offers: crate::LeafOffers,
        event: &PointerEvent,
        decl: crate::ScrollParentDecl,
    ) -> bool {
        if leaf.target == ChainTarget::Body { return true; }
        if !crate::allows_drag_scroll(event.source) { return false; }
        if leaf_offers.tap.is_some_and(|t| t.role == crate::TapRole::Text) { return false; }
        match leaf_offers.gestures {
            Some(o) => !o.is_direct() && (o.prefers_scroll() || !o.admits_axis_drag(decl.axis)),
            None => Self::scroll_area(ctx, &leaf.target).is_some(),
        }
    }

    fn with_scroll_parent<R>(
        &mut self,
        ctx: &mut Self::EventCtx<'_>,
        target: &Self::Target,
        f: impl FnOnce(&mut dyn crate::ScrollParent<Self::Msg>) -> R,
    ) -> Option<R> {
        if *target != ChainTarget::Body { return None; }
        let mut adapter = ChainSheetAdapter {
            track: &mut self.track,
            spec: &ctx.spec,
            open_extent: ctx.open_extent,
            built_extent: ctx.built_extent,
            revision: ctx.decl.revision,
            active_rev: &mut self.active_rev,
        };
        Some(f(&mut adapter))
    }

    fn scroll_view<'a, 'b>(&'a mut self, _ctx: &'a mut Self::EventCtx<'b>, target: &Self::Target) -> Option<&'a mut ScrollView> {
        (*target == ChainTarget::Viewport).then_some(&mut self.scroll)
    }

    fn gesture_offers(ctx: &Self::EventCtx<'_>, target: &Self::Target, _ev: &PointerEvent, _rect: Rect) -> crate::LeafOffers {
        match target {
            ChainTarget::Body | ChainTarget::Viewport => GestureOffers::NONE.into(),
            ChainTarget::Button => GestureOffers::TAP_YIELDING_DRAGS.into(),
            ChainTarget::Slider => (GestureOffers::TAP | GestureOffers::drag(match ctx.decl.axis {
                contact_gestures::Axis::Horizontal => crate::DragClaim::Horizontal,
                contact_gestures::Axis::Vertical => crate::DragClaim::Vertical,
            })).into(),
            ChainTarget::DirectSurface => GestureOffers::direct_surface().into(),
            ChainTarget::TextField => crate::LeafOffers { gestures: Some(GestureOffers::TAP_YIELDING_DRAGS), tap: Some(crate::TapBinding::TEXT), drag_keeps: None },
            ChainTarget::Undeclared => crate::LeafOffers::NONE,
            ChainTarget::PullOut => (GestureOffers::TAP | GestureOffers::drag(crate::DragClaim::ExitOrHold)).into(),
        }
    }

    fn build(&mut self, _ctx: &mut BuildInputs<'_, '_, Self>, _out: &mut PaintCtx<'_, Self::Target, Self::Key>) {}

    fn handle(
        &mut self,
        _ctx: &mut Self::EventCtx<'_>,
        hit: Option<&RoutedHit<Self::Target, Self::Key>>,
        _hit_rect: Rect,
        input: ComponentInput<'_, Self::Target, Self::Key>,
    ) -> Update<Self::Msg> {
        let Some(target) = hit.map(|h| h.target) else { return Update::ignored() };
        let ComponentInput::Pointer(ev, _) = input else { return Update::ignored() };
        match target {
            ChainTarget::Button => button_pointer_update(ev, || Update::intent(ChainEvent::ButtonTap)),
            ChainTarget::Slider => match ev.phase {
                PointerPhase::Down => Update::consumed().with_capture(),
                PointerPhase::Move => Update::intent(ChainEvent::SliderMove),
                PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => Update::consumed().with_release(),
            },
            ChainTarget::DirectSurface => match ev.phase {
                PointerPhase::Down => Update::intent(ChainEvent::DirectDown).with_capture(),
                PointerPhase::Move => Update::consumed(),
                PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => Update::consumed().with_release(),
            },
            ChainTarget::TextField => match ev.phase {
                PointerPhase::Down => Update::intent(ChainEvent::TextDown).with_capture(),
                PointerPhase::Move => Update::consumed(),
                PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => Update::consumed().with_release(),
            },
            ChainTarget::Undeclared => match ev.phase {
                PointerPhase::Down => Update::intent(ChainEvent::UndeclaredDown).with_capture(),
                PointerPhase::Move => Update::consumed(),
                PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => Update::consumed().with_release(),
            },
            ChainTarget::PullOut => match ev.phase {
                PointerPhase::Down => Update::consumed().with_capture(),
                PointerPhase::Move => Update::intent(ChainEvent::PullOutDrag),
                PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => Update::consumed().with_release(),
            },
            ChainTarget::Body | ChainTarget::Viewport => Update::consumed(),
        }
    }
}

fn build_chain_hits(ctx: &ChainCtx) -> OwnedHits<ChainTarget, u8> {
    use crate::hit::{HitEntry, ScrollViewportMark as M};
    let vp_mark = if ctx.viewport.max_scroll_y > 0.0 { M::Overflowing } else { M::Fitting };
    let sid = Some(ctx.viewport.scroll_id);
    let mk = |parent, rect, scroll_id, scroll_viewport, target| HitEntry {
        parent, rect, radii: ctk_scene::Radii::ZERO, mask: None, window_part: None,
        pointer_filter: ctk_scene::HitPointerFilter::All, exclusive_touch: false,
        shape: ctk_scene::ShapeKind::Squircle, cursor: ctk_scene::CursorIcon::Default.into(),
        opaque: true, scroll_id, scroll_viewport, targeting: crate::hit::HitTargeting::Any, surface: None, steer: None, target,
    };
    let entries = vec![
        mk(None, Rect::new(0.0, 0.0, 400.0, 400.0), None, M::None, ChainTarget::Body),
        mk(Some(0), ctx.viewport.viewport_rect, sid, vp_mark, ChainTarget::Viewport),
        mk(Some(1), Rect::new(20.0, 20.0, 80.0, 40.0), sid, M::None, ChainTarget::Button),
        mk(Some(1), Rect::new(110.0, 20.0, 80.0, 40.0), sid, M::None, ChainTarget::Slider),
        mk(Some(1), Rect::new(200.0, 20.0, 80.0, 40.0), sid, M::None, ChainTarget::DirectSurface),
        mk(Some(1), Rect::new(20.0, 80.0, 80.0, 40.0), sid, M::None, ChainTarget::TextField),
        mk(Some(1), Rect::new(110.0, 80.0, 80.0, 40.0), sid, M::None, ChainTarget::Undeclared),
        mk(Some(1), Rect::new(200.0, 80.0, 80.0, 40.0), sid, M::None, ChainTarget::PullOut),
    ];
    let mut hits = OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    hits.splice_entries(&entries, &[], |p| p, [0.0, 0.0], ctk_scene::ScrollOffset::default(), |_| 0, |_| None);
    hits
}

fn make_chain_ctx(axis: contact_gestures::Axis, sign: f32, stops: Vec<f32>, max_scroll_y: f32) -> ChainCtx {
    let mut tree = ctk_scene::ScrollTree::default();
    let vp_rect = Rect::new(10.0, 10.0, 300.0, 300.0);
    let content = match axis {
        contact_gestures::Axis::Vertical => ctk_scene::Size::new(vp_rect.width, vp_rect.height + max_scroll_y),
        contact_gestures::Axis::Horizontal => ctk_scene::Size::new(vp_rect.width + max_scroll_y, vp_rect.height),
    };
    let scroll_id = tree.push(ctk_scene::ScrollNode {
        offset: ctk_scene::SyncedScrollOffset::new([0.0, 0.0]),
        content_size: content,
        viewport_size: ctk_scene::Size::new(vp_rect.width, vp_rect.height),
        transform: ctk_scene::TransformId::ROOT,
    });
    let open_extent = stops.get(1).copied().unwrap_or(200.0);
    ChainCtx {
        decl: crate::ScrollParentDecl { axis, sign, revision: 1 },
        spec: crate::SettleSpec::stops(stops, crate::settle::CAROUSEL_SPRING, 800.0).overshooting_above(32.0),
        viewport: ScrollBinding {
            built_offset_y: 0.0, scroll_id, transform_id: ctk_scene::TransformId::ROOT,
            viewport_rect: vp_rect, max_scroll_y, axis,
        },
        open_extent,
        built_extent: open_extent,
    }
}

#[test]
fn scroll_chain_covers_both_axes_mirrored_signs_60_30_split_reversals_and_single_capture() {
    use contact_gestures::Axis;
    use PointerPhase::*;
    let ms = |n: u64| n * 1_000_000;
    let viewport = [400.0, 400.0];
    let step_pos = |axis: Axis, origin: [f32; 2], signed_delta: f32, sign: f32| -> [f32; 2] {
        let along = signed_delta * sign;
        match axis {
            Axis::Vertical => [origin[0], origin[1] + along],
            Axis::Horizontal => [origin[0] + along, origin[1]],
        }
    };
    let send = |c: &mut Components<ChainComponent>, ctx: &mut ChainCtx, hits: &OwnedHits<ChainTarget, u8>, src: PointerSource, phase: PointerPhase, pos: [f32; 2], t: u64| {
        let ev = PointerEvent::from_source(src, phase, pos, viewport, t).with_device_ns(t);
        let cur = matches!(phase, Down | Move | Up)
            .then(|| hits.hit_test_owned_for(pos, src).map(|(_, o, target, r)| (RoutedHit { owner: o, target: *target }, r)))
            .flatten();
        c.route_mounted_pointer(ctx, hits, &[], ev, cur)
    };

    for (axis, sign) in [
        (Axis::Vertical, -1.0),
        (Axis::Vertical, 1.0),
        (Axis::Horizontal, -1.0),
        (Axis::Horizontal, 1.0),
    ] {
        let mut ctx = make_chain_ctx(axis, sign, vec![0.0, 200.0, 242.0], 200.0);
        let hits = build_chain_hits(&ctx);
        let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        let mut comp = ChainComponent::new(200.0, 1);
        if sign > 0.0 {
            comp.scroll.sync_offset(158.0, Some(200.0));
        }
        c.push(comp);
        let src = PointerSource::Touch { id: 1 };
        let origin = [60.0, 40.0];
        let mut transitions = Vec::new();
        let mut intents = Vec::new();
        let record = |transitions: &mut Vec<crate::CaptureTransition>, intents: &mut Vec<ChainEvent>, (upd, tr): (Update<ChainEvent>, crate::CaptureTransition)| {
            if tr != crate::CaptureTransition::Unchanged { transitions.push(tr); }
            for op in upd.ops { if let UpdateOp::Intent(ev) = op { intents.push(ev); } }
        };

        record(&mut transitions, &mut intents, send(&mut c, &mut ctx, &hits, src, Down, origin, ms(0)));
        assert!(transitions.is_empty(), "{axis:?}/{sign}: no capture on Down");

        let p1 = step_pos(axis, origin, 60.0, sign);
        record(&mut transitions, &mut intents, send(&mut c, &mut ctx, &hits, src, Move, p1, ms(16)));
        assert_eq!(transitions.len(), 1, "{axis:?}/{sign}: exactly one capture Started");
        assert!(matches!(transitions[0], crate::CaptureTransition::Started(..)));
        let comp = c.get(&0).unwrap();
        assert!((comp.track.sample(ms(16)) - 242.0).abs() < 1e-3, "{axis:?}/{sign}: 42 pt left reaches full 242, got {}", comp.track.sample(ms(16)));
        let want_scroll_1 = if sign < 0.0 { 18.0 } else { 140.0 };
        assert!((comp.scroll.offset_y() - want_scroll_1).abs() < 1e-3, "{axis:?}/{sign}: 18 pt leftover scrolls list: got {} want {want_scroll_1}", comp.scroll.offset_y());

        let p2 = step_pos(axis, p1, -30.0, sign);
        record(&mut transitions, &mut intents, send(&mut c, &mut ctx, &hits, src, Move, p2, ms(32)));
        let comp = c.get(&0).unwrap();
        let return_edge = if sign < 0.0 { 0.0 } else { 158.0 };
        assert!((comp.scroll.offset_y() - return_edge).abs() < 1e-3, "{axis:?}/{sign}: 30 pt reversal returns list to {return_edge}: got {}", comp.scroll.offset_y());
        assert!((comp.track.sample(ms(32)) - 230.0).abs() < 1e-3, "{axis:?}/{sign}: leftover 12 pt shrinks drawer to 230: got {}", comp.track.sample(ms(32)));

        let p3 = step_pos(axis, p2, 22.0, sign);
        record(&mut transitions, &mut intents, send(&mut c, &mut ctx, &hits, src, Move, p3, ms(48)));
        let comp = c.get(&0).unwrap();
        assert!((comp.track.sample(ms(48)) - 242.0).abs() < 1e-3, "{axis:?}/{sign}: second reversal returns to full");
        let want_scroll_3 = if sign < 0.0 { 10.0 } else { 148.0 };
        assert!((comp.scroll.offset_y() - want_scroll_3).abs() < 1e-3, "{axis:?}/{sign}: second reversal scrolls 10: got {} want {want_scroll_3}", comp.scroll.offset_y());

        record(&mut transitions, &mut intents, send(&mut c, &mut ctx, &hits, src, Up, p3, ms(64)));
        assert_eq!(transitions.len(), 2, "{axis:?}/{sign}: one capture, one release: {transitions:?}");
        assert!(matches!(transitions[1], crate::CaptureTransition::Released(..)));
        assert!(intents.is_empty(), "{axis:?}/{sign}: no click emitted: {intents:?}");
        assert!(!c.has_capture());
    }
}

#[test]
fn scroll_chain_protects_controls_handles_fit_sole_stop_mouse_stale_and_batched_flings() {
    use contact_gestures::Axis;
    use PointerPhase::*;
    let ms = |n: u64| n * 1_000_000;
    let viewport = [400.0, 400.0];
    let send = |c: &mut Components<ChainComponent>, ctx: &mut ChainCtx, hits: &OwnedHits<ChainTarget, u8>, src: PointerSource, phase: PointerPhase, pos: [f32; 2], t: u64| {
        let ev = PointerEvent::from_source(src, phase, pos, viewport, t).with_device_ns(t);
        let cur = matches!(phase, Down | Move | Up)
            .then(|| hits.hit_test_owned_for(pos, src).map(|(_, o, target, r)| (RoutedHit { owner: o, target: *target }, r)))
            .flatten();
        c.route_mounted_pointer(ctx, hits, &[], ev, cur)
    };

    for (label, pos, src, expected) in [
        ("slider", [150.0, 40.0], PointerSource::Touch { id: 2 }, Some(ChainEvent::SliderMove)),
        ("direct surface", [240.0, 40.0], PointerSource::Touch { id: 2 }, Some(ChainEvent::DirectDown)),
        ("text field mouse", [60.0, 100.0], PointerSource::Mouse { button: crate::MouseButton::Primary }, Some(ChainEvent::TextDown)),
        ("text field touch", [60.0, 100.0], PointerSource::Touch { id: 2 }, None),
        ("undeclared", [150.0, 100.0], PointerSource::Touch { id: 2 }, None),
    ] {
        let mut ctx = make_chain_ctx(Axis::Vertical, -1.0, vec![0.0, 200.0, 320.0], 200.0);
        let hits = build_chain_hits(&ctx);
        let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        c.push(ChainComponent::new(200.0, 1));
        let mut intents = Vec::new();
        for (phase, p, t) in [(Down, pos, ms(0)), (Move, [pos[0], pos[1] - 60.0], ms(16)), (Up, [pos[0], pos[1] - 60.0], ms(32))] {
            let (upd, _) = send(&mut c, &mut ctx, &hits, src, phase, p, t);
            for op in upd.ops { if let UpdateOp::Intent(ev) = op { intents.push(ev); } }
        }
        if let Some(expected) = expected {
            assert!(intents.contains(&expected), "{label}: protected control kept drag: {intents:?}");
        }
        assert!((c.get(&0).unwrap().track.sample(ms(32)) - 200.0).abs() < 1e-3, "{label}: sheet stayed at 200");
    }

    for (label, pos, expected) in [
        ("text field touch fitting", [60.0, 100.0], ChainEvent::TextDown),
        ("undeclared touch fitting", [150.0, 100.0], ChainEvent::UndeclaredDown),
    ] {
        let mut ctx = make_chain_ctx(Axis::Vertical, -1.0, vec![0.0, 200.0, 320.0], 0.0);
        let hits = build_chain_hits(&ctx);
        let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        c.push(ChainComponent::new(200.0, 1));
        let src = PointerSource::Touch { id: 2 };
        let mut intents = Vec::new();
        for (phase, p, t) in [(Down, pos, ms(0)), (Move, [pos[0], pos[1] - 60.0], ms(16)), (Up, [pos[0], pos[1] - 60.0], ms(32))] {
            let (upd, _) = send(&mut c, &mut ctx, &hits, src, phase, p, t);
            for op in upd.ops { if let UpdateOp::Intent(ev) = op { intents.push(ev); } }
        }
        assert!(intents.contains(&expected), "{label}: protected control kept press: {intents:?}");
        assert!((c.get(&0).unwrap().track.sample(ms(32)) - 200.0).abs() < 1e-3, "{label}: sheet stayed at 200");
    }

    {
        let mut ctx = make_chain_ctx(Axis::Vertical, -1.0, vec![0.0, 200.0, 320.0], 0.0);
        let hits = build_chain_hits(&ctx);
        let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        c.push(ChainComponent::new(200.0, 1));
        let src = PointerSource::Touch { id: 3 };
        let pull = [240.0, 100.0];
        let _ = send(&mut c, &mut ctx, &hits, src, Down, pull, ms(0));
        let (upd, _) = send(&mut c, &mut ctx, &hits, src, Move, [pull[0], pull[1] - 40.0], ms(16));
        assert!(!upd.ops.iter().any(|op| matches!(op, UpdateOp::Intent(ChainEvent::PullOutDrag))), "PREFER_SCROLL yields before hold even when content fits");
        assert!((c.get(&0).unwrap().track.sample(ms(16)) - 240.0).abs() < 1e-3, "fitting sheet grows via PREFER_SCROLL yield");
        let _ = send(&mut c, &mut ctx, &hits, src, Up, [pull[0], pull[1] - 40.0], ms(32));
    }

    {
        let mut ctx = make_chain_ctx(Axis::Vertical, -1.0, vec![0.0, 200.0], 0.0);
        let hits = build_chain_hits(&ctx);
        let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        c.push(ChainComponent::new(200.0, 1));
        let src = PointerSource::Touch { id: 4 };
        let btn = [60.0, 40.0];
        let _ = send(&mut c, &mut ctx, &hits, src, Down, btn, ms(0));
        let _ = send(&mut c, &mut ctx, &hits, src, Move, [btn[0], btn[1] - 30.0], ms(16));
        assert!(c.get(&0).unwrap().track.sample(ms(16)) > 200.0, "sole open stop resists upward overdrag when content fits");
        let _ = send(&mut c, &mut ctx, &hits, src, Move, [btn[0], btn[1] + 50.0], ms(32));
        assert!((c.get(&0).unwrap().track.sample(ms(32)) - 150.0).abs() < 1e-3, "sole open stop counts as full and shrinks downward");
        let _ = send(&mut c, &mut ctx, &hits, src, Cancel, [btn[0], btn[1] + 50.0], ms(48));
        assert_eq!(c.get(&0).unwrap().track.target(), 200.0, "cancel restores pre-grab stop");
    }

    {
        let mut ctx = make_chain_ctx(Axis::Vertical, -1.0, vec![0.0, 200.0, 320.0], 200.0);
        let hits = build_chain_hits(&ctx);
        let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        c.push(ChainComponent::new(200.0, 1));
        let mouse = PointerSource::Mouse { button: crate::MouseButton::Primary };
        let blank = [350.0, 350.0];
        let _ = send(&mut c, &mut ctx, &hits, mouse, Down, blank, ms(0));
        let _ = send(&mut c, &mut ctx, &hits, mouse, Move, [blank[0], blank[1] - 50.0], ms(16));
        assert!((c.get(&0).unwrap().track.sample(ms(16)) - 250.0).abs() < 1e-3, "mouse on blank body resizes drawer");
        let _ = send(&mut c, &mut ctx, &hits, mouse, Up, [blank[0], blank[1] - 50.0], ms(32));

        let in_list = [60.0, 40.0];
        let _ = send(&mut c, &mut ctx, &hits, mouse, Down, in_list, ms(100));
        let _ = send(&mut c, &mut ctx, &hits, mouse, Move, [in_list[0], in_list[1] - 60.0], ms(116));
        let _ = send(&mut c, &mut ctx, &hits, mouse, Up, [in_list[0], in_list[1] - 60.0], ms(132));
        assert_eq!(c.get(&0).unwrap().scroll.offset_y(), 0.0, "mouse never pans list");
    }

    {
        let mut ctx = make_chain_ctx(Axis::Vertical, -1.0, vec![0.0, 200.0, 320.0], 200.0);
        let hits = build_chain_hits(&ctx);
        let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        c.push(ChainComponent::new(200.0, 1));
        let src = PointerSource::Touch { id: 5 };
        let btn = [60.0, 40.0];
        let _ = send(&mut c, &mut ctx, &hits, src, Down, btn, ms(0));
        let _ = send(&mut c, &mut ctx, &hits, src, Move, [btn[0], btn[1] - 40.0], ms(16));
        assert!((c.get(&0).unwrap().track.sample(ms(16)) - 240.0).abs() < 1e-3);
        ctx.decl.revision = 2;
        let (_, tr) = send(&mut c, &mut ctx, &hits, src, Move, [btn[0], btn[1] - 80.0], ms(32));
        assert!(matches!(tr, crate::CaptureTransition::Cancelled(..)), "stale revision cancels chain once");
        assert!(!c.has_capture());
    }

    {
        let run_fling = |batched: bool| -> (f32, f32) {
            let mut ctx = make_chain_ctx(Axis::Vertical, -1.0, vec![0.0, 200.0, 240.0], 400.0);
            let hits = build_chain_hits(&ctx);
            let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            c.push(ChainComponent::new(200.0, 1));
            let src = PointerSource::Touch { id: 6 };
            let btn = [60.0, 200.0];
            let _ = send(&mut c, &mut ctx, &hits, src, Down, btn, ms(0));
            let _ = send(&mut c, &mut ctx, &hits, src, Move, [btn[0], 170.0], ms(16));
            let _ = send(&mut c, &mut ctx, &hits, src, Move, [btn[0], 140.0], ms(32));
            if !batched {
                let _ = send(&mut c, &mut ctx, &hits, src, Move, [btn[0], 110.0], ms(48));
            }
            let (upd, _) = send(&mut c, &mut ctx, &hits, src, Up, [btn[0], 110.0], ms(48));
            upd.ops.iter().find_map(|op| match op {
                UpdateOp::Effect(crate::Effect::StartFling(anim)) => Some((anim.velocity_y, anim.settle.target())),
                _ => None,
            }).expect("full-list fling starts")
        };
        let (v_unbatched, t_unbatched) = run_fling(false);
        let (v_batched, t_batched) = run_fling(true);
        assert!((v_unbatched - v_batched).abs() < 1e-3 && (t_unbatched - t_batched).abs() < 1e-3,
            "batched vs unbatched fling endpoints must match: ({v_unbatched}, {t_unbatched}) vs ({v_batched}, {t_batched})");
    }
}

#[test]
fn scroll_chain_respects_palm_suppression_hover_and_edge_back_preemption() {
    use contact_gestures::Axis;
    use PointerPhase::*;
    let ms = |n: u64| n * 1_000_000;
    let viewport = [400.0, 400.0];
    let theme = DefaultTheme::dark();
    let tip_style = theme.tooltip_style(DefaultClass, SurfaceTone::Opaque);
    let make_shell = || -> WindowShell<u8, u8, ChainTarget, u8> {
        WindowShell::new(250, 251, [ChainTarget::Undeclared; 3], ctk_scene::CornerCurve::SQUIRCLE)
    };

    {
        let ctx = make_chain_ctx(Axis::Vertical, -1.0, vec![0.0, 200.0, 320.0], 200.0);
        let hits = build_chain_hits(&ctx);
        let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        c.push(ChainComponent::new(200.0, 1));
        let mut shell = make_shell();
        let pen = PointerSource::Pen { tool_id: 1 };
        let palm = PointerSource::Touch { id: 9 };
        let btn = [60.0, 40.0];
        let send = |c: &mut Components<ChainComponent>, shell: &mut WindowShell<u8, u8, ChainTarget, u8>, src, phase, pos, t| {
            let ev = PointerEvent::from_source(src, phase, pos, viewport, t).with_device_ns(t);
            dispatch_pointer_event(c, hits.resolve_press(ev.pos, &[], Some(ev.source)), shell, ev, |_, _| ctx.clone())
        };

        let _ = send(&mut c, &mut shell, pen, Down, btn, ms(0));
        let _ = send(&mut c, &mut shell, pen, Move, [btn[0], btn[1] - 40.0], ms(16));
        assert!((c.get(&0).unwrap().track.sample(ms(16)) - 240.0).abs() < 1e-3, "pen drives ScrollChain");
        assert!(c.has_capture());

        let palm_down = send(&mut c, &mut shell, palm, Down, [200.0, 200.0], ms(20));
        assert!(palm_down.suppressed, "PenAware suppresses palm touch while pen ScrollChain is active");
        let _ = send(&mut c, &mut shell, pen, Move, [btn[0], btn[1] - 60.0], ms(32));
        assert!((c.get(&0).unwrap().track.sample(ms(32)) - 260.0).abs() < 1e-3, "pen ScrollChain continues after palm");
        let _ = send(&mut c, &mut shell, pen, Up, [btn[0], btn[1] - 60.0], ms(48));
        assert!(!c.has_capture());
    }

    {
        let ctx = make_chain_ctx(Axis::Vertical, -1.0, vec![0.0, 200.0, 320.0], 200.0);
        let hits = build_chain_hits(&ctx);
        let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        c.push(ChainComponent::new(200.0, 1));
        let mut shell = make_shell();
        let touch = PointerSource::Touch { id: 10 };
        let pen = PointerSource::Pen { tool_id: 2 };
        let btn = [60.0, 40.0];
        let send = |c: &mut Components<ChainComponent>, shell: &mut WindowShell<u8, u8, ChainTarget, u8>, src, phase, pos, t| {
            let ev = PointerEvent::from_source(src, phase, pos, viewport, t).with_device_ns(t);
            dispatch_pointer_event(c, hits.resolve_press(ev.pos, &[], Some(ev.source)), shell, ev, |_, _| ctx.clone())
        };

        let _ = send(&mut c, &mut shell, touch, Down, btn, ms(0));
        let _ = send(&mut c, &mut shell, touch, Move, [btn[0], btn[1] - 40.0], ms(16));
        assert!((c.get(&0).unwrap().track.sample(ms(16)) - 240.0).abs() < 1e-3);
        let _ = shell.dispatch_hover::<ChainComponent, ChainEvent>(
            &mut c, &hits, false, Some([150.0, 40.0]), Some(pen), KeyModifiers::default(), &[], 0, ms(24), &tip_style, |_| None,
        );
        let _ = send(&mut c, &mut shell, touch, Move, [btn[0], btn[1] - 60.0], ms(32));
        assert!((c.get(&0).unwrap().track.sample(ms(32)) - 260.0).abs() < 1e-3, "hover does not disrupt active touch ScrollChain");
        let _ = send(&mut c, &mut shell, pen, Down, [240.0, 40.0], ms(40));
        assert_eq!(c.get(&0).unwrap().track.target(), 200.0, "pen Down cancels active touch ScrollChain cleanly");
        let _ = send(&mut c, &mut shell, pen, Up, [240.0, 40.0], ms(56));
        assert!(!c.has_capture());
    }

    {
        let ctx = make_chain_ctx(Axis::Horizontal, 1.0, vec![0.0, 200.0, 320.0], 200.0);
        let hits = build_chain_hits(&ctx);
        let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        c.push(ChainComponent::new(200.0, 1));
        let mut shell = make_shell();
        let mut edge_back = crate::EdgeBackTrack::default();
        let touch = PointerSource::Touch { id: 11 };
        let route = |c: &mut Components<ChainComponent>, shell: &mut WindowShell<u8, u8, ChainTarget, u8>, edge_back: &mut crate::EdgeBackTrack, phase, pos, t| {
            let ev = PointerEvent::from_source(touch, phase, pos, viewport, t).with_device_ns(t).with_policy(c.gesture_policy());
            let step = edge_back.pointer(&ev, true, false, 0.0);
            match step {
                crate::EdgeBackStep::Claimed => {
                    let mut win = WindowOutcome { consumed: true, ..Default::default() };
                    crate::cancel_active_capture(c, shell, t, &mut win, |_| ctx.clone());
                }
                crate::EdgeBackStep::Tracking | crate::EdgeBackStep::Ignored => {
                    let _ = dispatch_pointer_event(c, hits.resolve_press(ev.pos, &[], Some(ev.source)), shell, ev, |_, _| ctx.clone());
                }
                crate::EdgeBackStep::Dragging | crate::EdgeBackStep::Cancelled | crate::EdgeBackStep::Committed => {}
            }
            step
        };

        assert_eq!(route(&mut c, &mut shell, &mut edge_back, Down, [8.0, 40.0], ms(0)), crate::EdgeBackStep::Tracking);
        assert!(c.has_mounted_contact(), "pending ScrollParent armed before edge back claims");
        assert_eq!(route(&mut c, &mut shell, &mut edge_back, Move, [36.0, 40.0], ms(16)), crate::EdgeBackStep::Claimed);
        assert!(!c.has_capture() && !c.has_mounted_contact(), "EdgeBackTrack Claimed cancels ScrollParent contact");
        assert_eq!(route(&mut c, &mut shell, &mut edge_back, Move, [96.0, 40.0], ms(32)), crate::EdgeBackStep::Dragging);
        assert_eq!(route(&mut c, &mut shell, &mut edge_back, Up, [96.0, 40.0], ms(48)), crate::EdgeBackStep::Committed);
        assert!((c.get(&0).unwrap().track.sample(ms(48)) - 200.0).abs() < 1e-3, "sheet untouched when EdgeBackTrack wins");
        assert_eq!(c.get(&0).unwrap().scroll.offset_y(), 0.0, "scroll untouched when EdgeBackTrack wins");

        let ev_down = PointerEvent::from_source(touch, Down, [40.0, 40.0], viewport, ms(100)).with_device_ns(ms(100));
        let ev_move = PointerEvent::from_source(touch, Move, [80.0, 40.0], viewport, ms(116)).with_device_ns(ms(116));
        let _ = dispatch_pointer_event(&mut c, hits.resolve_press(ev_down.pos, &[], Some(ev_down.source)), &mut shell, ev_down, |_, _| ctx.clone());
        let _ = dispatch_pointer_event(&mut c, hits.resolve_press(ev_move.pos, &[], Some(ev_move.source)), &mut shell, ev_move, |_, _| ctx.clone());
        assert!((c.get(&0).unwrap().track.sample(ms(116)) - 240.0).abs() < 1e-3);
        let mut win = WindowOutcome::default();
        crate::cancel_active_capture(&mut c, &mut shell, ms(124), &mut win, |_| ctx.clone());
        assert_eq!(c.get(&0).unwrap().track.target(), 200.0, "cancel_active_capture cancels active ScrollChain back to pre-grab stop");
        assert!(!c.has_capture());
    }
}

#[test]
fn sheet_track_enforces_single_owning_source_across_grip_and_scroll_chain() {
    use contact_gestures::Axis;
    use PointerPhase::*;
    let ms = |n: u64| n * 1_000_000;
    let viewport = [400.0, 400.0];
    let ctx = make_chain_ctx(Axis::Vertical, -1.0, vec![0.0, 200.0, 320.0], 200.0);
    let hits = build_chain_hits(&ctx);
    let src_a = PointerSource::Touch { id: 1 };
    let src_b = PointerSource::Touch { id: 2 };

    {
        let mut track = crate::SheetTrack::<u8>::new(200.0, 1);
        let a_down = PointerEvent::from_source(src_a, Down, [60.0, 200.0], viewport, ms(0)).with_device_ns(ms(0));
        assert!(track.begin_grip(1, &a_down, 1, -1.0), "A claims grip");
        assert!(track.is_owned_by(src_a));
        let mut held = [None; crate::dispatch::MAX_CAPTURED_PRESSES];
        held[0] = track.press_id().map(|p| p.serial);
        let b_down = PointerEvent::from_source(src_b, Down, [60.0, 200.0], viewport, ms(8)).with_device_ns(ms(8)).with_presses(held);
        assert!(!track.begin_chain(1, &b_down, ms(8)), "B chain rejected while A holds grip");
        assert!(!track.begin_grip(1, &b_down, 1, -1.0));
        assert_eq!(track.pre_scroll(&ctx.spec, src_b, 40.0, ms(16), ms(16), false), 0.0, "non-owner pre_scroll ignored");
        assert_eq!(track.post_scroll(&ctx.spec, src_b, -40.0, true, ms(16), ms(16), false), 0.0, "non-owner post_scroll ignored");
        assert_eq!(track.release_chain(&ctx.spec, src_b, crate::ReleaseHandoff { from: [0.0; 2], velocity: [0.0; 2], start_ns: ms(16) }, false, ms(16), false), crate::SheetTrackStep::Ignored);
        assert!(!track.finish_chain_at_full(&ctx.spec, src_b));
        assert!(!track.cancel_owned(&ctx.spec, src_b, ms(16), false));
        assert_eq!(track.grip_pointer(&ctx.spec, &PointerEvent::from_source(src_b, Up, [60.0, 200.0], viewport, ms(16)).with_device_ns(ms(16)), false), crate::SheetTrackStep::Ignored);
        assert!(track.is_owned_by(src_a), "A remains owner after all B attempts");

        let a_move = PointerEvent::from_source(src_a, Move, [60.0, 140.0], viewport, ms(24)).with_device_ns(ms(24));
        assert_eq!(track.grip_pointer(&ctx.spec, &a_move, false), crate::SheetTrackStep::Moved);
        assert!((track.sample(ms(24)) - 260.0).abs() < 1e-3);
        let a_up = PointerEvent::from_source(src_a, Up, [60.0, 140.0], viewport, ms(40)).with_device_ns(ms(40));
        assert!(matches!(track.grip_pointer(&ctx.spec, &a_up, false), crate::SheetTrackStep::Released { .. }));
        assert!(!track.is_held());
    }

    {
        let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        c.push(ChainComponent::new(200.0, 1));
        let mut shell = WindowShell::<u8, u8, ChainTarget, u8>::new(250, 251, [ChainTarget::Undeclared; 3], ctk_scene::CornerCurve::SQUIRCLE);
        let btn = [60.0, 40.0];
        let _ = { let __ev = PointerEvent::from_source(src_b, Down, btn, viewport, ms(0)).with_device_ns(ms(0)); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); dispatch_pointer_event(&mut c, __press, &mut shell, __ev, |_, _| ctx.clone()) };
        let _ = { let __ev = PointerEvent::from_source(src_b, Move, [btn[0], btn[1] - 40.0], viewport, ms(16)).with_device_ns(ms(16)); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); dispatch_pointer_event(&mut c, __press, &mut shell, __ev, |_, _| ctx.clone()) };
        assert!((c.get(&0).unwrap().track.sample(ms(16)) - 240.0).abs() < 1e-3);
        assert!(c.get(&0).unwrap().track.is_owned_by(src_b));
        let mut a_track = c.get(&0).unwrap().track;
        let holder = a_track.press_id().expect("chain held by B");
        let a_press = crate::PressId::alloc(src_a);
        assert!(!a_track.begin_grip(1, &PointerEvent::from_source(src_a, Down, [60.0, 200.0], viewport, ms(20)).with_device_ns(ms(20)).with_press_id(Some(a_press)).with_held(holder), 1, -1.0));
        assert_eq!(a_track.grip_pointer(&ctx.spec, &PointerEvent::from_source(src_a, Up, [60.0, 200.0], viewport, ms(24)).with_device_ns(ms(24)).with_press_id(Some(a_press)).with_held(holder), false), crate::SheetTrackStep::Ignored);
        assert!(a_track.is_owned_by(src_b), "A grip Up cannot cancel B chain as a tap");
        let _ = { let __ev = PointerEvent::from_source(src_b, Up, [btn[0], btn[1] - 40.0], viewport, ms(32)).with_device_ns(ms(32)); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); dispatch_pointer_event(&mut c, __press, &mut shell, __ev, |_, _| ctx.clone()) };
        assert!(!c.get(&0).unwrap().track.is_held());
    }
}

#[test]
fn scroll_chain_samples_live_opening_extent_when_drag_wins() {
    use contact_gestures::Axis;
    use PointerPhase::*;
    let ms = |n: u64| n * 1_000_000;
    let viewport = [400.0, 844.0];
    let ctx = make_chain_ctx(Axis::Vertical, -1.0, vec![0.0, 390.0, 700.0], 200.0);
    let hits = build_chain_hits(&ctx);
    let mut comp = ChainComponent::new(0.0, 0);
    let spring = crate::SpringParams::new(0.9, 1.0, 360.0);
    comp.track.animate_to(1, 390.0, spring, ms(0), false);
    let t_down = (1..400u64).find(|&t| comp.track.sample(ms(t)) >= 190.0).expect("reaches 190");
    let t_win = (t_down..400u64).find(|&t| comp.track.sample(ms(t)) >= 355.0).expect("reaches 355");
    let live_at_win = comp.track.sample(ms(t_win));

    let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    c.push(comp);
    let mut shell = WindowShell::<u8, u8, ChainTarget, u8>::new(252, 253, [ChainTarget::Undeclared; 3], ctk_scene::CornerCurve::SQUIRCLE);
    let touch = PointerSource::Touch { id: 1 };
    let start = [60.0, 120.0];
    let _ = { let __ev = PointerEvent::from_source(touch, Down, start, viewport, ms(t_down)).with_device_ns(ms(t_down)); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); dispatch_pointer_event(&mut c, __press, &mut shell, __ev, |_, _| ctx.clone()) };
    let _ = { let __ev = PointerEvent::from_source(touch, Move, [start[0], start[1] - 20.0], viewport, ms(t_win)).with_device_ns(ms(t_win)); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); dispatch_pointer_event(&mut c, __press, &mut shell, __ev, |_, _| ctx.clone()) };
    let after = c.get(&0).unwrap().track.sample(ms(t_win));
    assert!(
        (after - (live_at_win + 20.0)).abs() < 2.0,
        "drag winning at live height {live_at_win} pulling up 20 pt must reach ~{}, not rewind to {after}",
        live_at_win + 20.0,
    );
}

#[test]
fn scroll_chain_clears_viewport_active_drag_when_parent_absorbs_whole_pull() {
    use contact_gestures::Axis;
    use PointerPhase::*;
    let ms = |n: u64| n * 1_000_000;
    let viewport = [400.0, 844.0];
    let ctx = make_chain_ctx(Axis::Vertical, -1.0, vec![0.0, 200.0, 320.0], 200.0);
    let hits = build_chain_hits(&ctx);
    let touch = PointerSource::Touch { id: 1 };
    let start = [60.0, 120.0];

    for (case, initial_ext, initial_stop, dy) in [
        ("pull down 40 pt on full at offset zero", 320.0, 2, 40.0),
        ("pull up 20 pt absorbed by drawer", 200.0, 1, -20.0),
    ] {
        let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        c.push(ChainComponent::new(initial_ext, initial_stop));
        let mut shell = WindowShell::<u8, u8, ChainTarget, u8>::new(254, 255, [ChainTarget::Undeclared; 3], ctk_scene::CornerCurve::SQUIRCLE);
        let _ = { let __ev = PointerEvent::from_source(touch, Down, start, viewport, ms(0)).with_device_ns(ms(0)); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); dispatch_pointer_event(&mut c, __press, &mut shell, __ev, |_, _| ctx.clone()) };
        let _ = { let __ev = PointerEvent::from_source(touch, Move, [start[0], start[1] + dy], viewport, ms(16)).with_device_ns(ms(16)); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); dispatch_pointer_event(&mut c, __press, &mut shell, __ev, |_, _| ctx.clone()) };
        let _ = { let __ev = PointerEvent::from_source(touch, Up, [start[0], start[1] + dy], viewport, ms(32)).with_device_ns(ms(32)); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); dispatch_pointer_event(&mut c, __press, &mut shell, __ev, |_, _| ctx.clone()) };
        assert!(
            !c.get(&0).unwrap().scroll.has_active_drag(),
            "{case}: released list must not remain active after lift",
        );
    }
}

#[test]
fn coasting_scroll_inside_scroll_parent_keeps_parent_on_catch_and_retract() {
    use crate::{CompositorMotionState, Effect, ScrollHitOffset};
    use contact_gestures::Axis;
    use PointerPhase::*;

    let ms = |n: u64| n * 1_000_000;
    let viewport = [400.0, 844.0];
    let mut ctx = make_chain_ctx(Axis::Vertical, -1.0, vec![0.0, 390.0, 700.0], 600.0);
    ctx.built_extent = 700.0;
    let hits = build_chain_hits(&ctx);
    let start = [60.0, 140.0];

    for (dev_name, src) in [("finger", PointerSource::Touch { id: 1 }), ("pen", PointerSource::Pen { tool_id: 7 })] {
        let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        c.push(ChainComponent::new(700.0, 2));
        let mut comp = CompositorMotionState::new();
        let mut shell = WindowShell::<u8, u8, ChainTarget, u8>::new(201, 202, [ChainTarget::Undeclared; 3], ctk_scene::CornerCurve::SQUIRCLE);

        let send = |c: &mut Components<ChainComponent>, comp: &mut CompositorMotionState, shell: &mut WindowShell<u8, u8, ChainTarget, u8>, phase: PointerPhase, pos: [f32; 2], t: u64| {
            let scrolls = [ScrollHitOffset {
                scroll_id: ctx.viewport.scroll_id,
                viewport_rect: ctx.viewport.viewport_rect,
                delta_y: 0.0,
                offset_y: None,
                axis: ctx.viewport.axis,
                coasting: comp.is_scroll_coasting(ScrollAreaKey(101)),
            }];
            let ev = PointerEvent::from_source(src, phase, pos, viewport, t).with_device_ns(t);
            let out = dispatch_pointer_event(c, hits.resolve_press(ev.pos, &scrolls, Some(ev.source)), shell, ev, |_, _| ctx.clone());
            let effects: Vec<_> = out.effects_iter().cloned().collect();
            comp.apply_effects(&effects);
            out
        };

        let _ = send(&mut c, &mut comp, &mut shell, Down, start, ms(0));
        let _ = send(&mut c, &mut comp, &mut shell, Move, [start[0], start[1] - 20.0], ms(16));
        let _ = send(&mut c, &mut comp, &mut shell, Move, [start[0], start[1] - 40.0], ms(32));
        let up = send(&mut c, &mut comp, &mut shell, Up, [start[0], start[1] - 50.0], ms(40));
        assert!(up.effects_iter().any(|e| matches!(e, Effect::StartFling(_))), "{dev_name}: must start fling");
        assert!(comp.is_scroll_coasting(ScrollAreaKey(101)), "{dev_name}: list must be coasting");

        let down = send(&mut c, &mut comp, &mut shell, Down, start, ms(48));
        assert!(down.effects_iter().any(|e| *e == Effect::CancelFling(ScrollAreaKey(101))), "{dev_name}: Down must cancel fling");
        assert!(down.intents_vec().is_empty(), "{dev_name}: Down must suppress child tap");
        assert!((c.get(&0).unwrap().track.sample(ms(48)) - 700.0).abs() < 0.01, "{dev_name}: Down must not move sheet");
        assert!(!c.get(&0).unwrap().scroll.has_active_drag(), "{dev_name}: drag begins on first Move");

        let caught_offset = c.get(&0).unwrap().scroll.offset_y();
        assert!(caught_offset > 10.0, "{dev_name}: list must be scrolled before catch: {caught_offset}");
        let _ = send(&mut c, &mut comp, &mut shell, Move, [start[0], start[1] + caught_offset], ms(64));
        assert!(c.get(&0).unwrap().scroll.offset_y().abs() < 0.5, "{dev_name}: pull by offset returns list to 0");
        assert!((c.get(&0).unwrap().track.sample(ms(64)) - 700.0).abs() < 0.5, "{dev_name}: sheet stays full while list returns to 0");

        let _ = send(&mut c, &mut comp, &mut shell, Move, [start[0], start[1] + caught_offset + 60.0], ms(80));
        assert!(
            c.get(&0).unwrap().scroll.offset_y() >= -0.01,
            "{dev_name}: list must lock at 0 instead of rubber-banding negative: {}",
            c.get(&0).unwrap().scroll.offset_y(),
        );
        let sheet_ext = c.get(&0).unwrap().track.sample(ms(80));
        assert!(
            (sheet_ext - 640.0).abs() < 1.5,
            "{dev_name}: pulling 60 pt past top after catching fling must retract sheet to ~640, got {sheet_ext}",
        );
        let _ = send(&mut c, &mut comp, &mut shell, Up, [start[0], start[1] + caught_offset + 60.0], ms(96));

        let mut still_c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        still_c.push(ChainComponent::new(700.0, 2));
        let mut still_comp = CompositorMotionState::new();
        let mut still_shell = WindowShell::<u8, u8, ChainTarget, u8>::new(203, 204, [ChainTarget::Undeclared; 3], ctk_scene::CornerCurve::SQUIRCLE);
        let _ = send(&mut still_c, &mut still_comp, &mut still_shell, Down, start, ms(0));
        let _ = send(&mut still_c, &mut still_comp, &mut still_shell, Move, [start[0], start[1] - 40.0], ms(16));
        let _ = send(&mut still_c, &mut still_comp, &mut still_shell, Up, [start[0], start[1] - 60.0], ms(24));
        assert!(still_comp.is_scroll_coasting(ScrollAreaKey(101)));
        let _ = send(&mut still_c, &mut still_comp, &mut still_shell, Down, start, ms(32));
        let still_up = send(&mut still_c, &mut still_comp, &mut still_shell, Up, start, ms(48));
        assert!(still_up.intents_vec().is_empty(), "{dev_name}: still lift after catch emits no tap");
        assert!(!still_up.effects_iter().any(|e| matches!(e, Effect::StartFling(_))), "{dev_name}: still lift emits no fling");
        assert!((still_c.get(&0).unwrap().track.sample(ms(48)) - 700.0).abs() < 0.01, "{dev_name}: still lift does not move sheet");
    }

    let mut ov_c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    ov_c.push(ChainComponent::new(700.0, 2));
    let mut ov_shell = WindowShell::<u8, u8, ChainTarget, u8>::new(205, 206, [ChainTarget::Undeclared; 3], ctk_scene::CornerCurve::SQUIRCLE);
    let _ = ov_c.get_mut(&0).unwrap().scroll.sync_offset(-28.0, Some(ctx.viewport.max_scroll_y));
    let presented_overshoot = -14.0f32;
    let ov_scrolls = [ScrollHitOffset {
        scroll_id: ctx.viewport.scroll_id,
        viewport_rect: ctx.viewport.viewport_rect,
        delta_y: 0.0,
        offset_y: Some(presented_overshoot),
        axis: ctx.viewport.axis,
        coasting: true,
    }];
    let mouse_down = PointerEvent::from_source(PointerSource::Mouse { button: crate::MouseButton::Primary }, Down, start, viewport, ms(10)).with_device_ns(ms(10));
    let mouse_out = dispatch_pointer_event(&mut ov_c, hits.resolve_press(mouse_down.pos, &ov_scrolls, Some(mouse_down.source)), &mut ov_shell, mouse_down, |_, _| ctx.clone());
    assert!(mouse_out.effects_iter().any(|e| *e == Effect::ScrollTo(ScrollAreaKey(101), presented_overshoot)), "mouse catch freezes presented overshoot");
    let settle_from = mouse_out.effects_iter().find_map(|e| match e {
        Effect::StartFling(f) if f.key == ScrollAreaKey(101) => Some(f.settle.sample(ms(10))),
        _ => None,
    }).expect("mouse catch in overshoot settles from presented overshoot");
    assert!((settle_from - presented_overshoot).abs() < 0.01, "expected settle from {presented_overshoot}, got {settle_from}");

    let mut touch_c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    touch_c.push(ChainComponent::new(700.0, 2));
    let mut touch_shell = WindowShell::<u8, u8, ChainTarget, u8>::new(207, 208, [ChainTarget::Undeclared; 3], ctk_scene::CornerCurve::SQUIRCLE);
    let _ = touch_c.get_mut(&0).unwrap().scroll.sync_offset(80.0, Some(ctx.viewport.max_scroll_y));
    let touch_scrolls = [ScrollHitOffset {
        scroll_id: ctx.viewport.scroll_id,
        viewport_rect: ctx.viewport.viewport_rect,
        delta_y: 0.0,
        offset_y: Some(50.0),
        axis: ctx.viewport.axis,
        coasting: true,
    }];
    let touch_src = PointerSource::Touch { id: 9 };
    let t_down = PointerEvent::from_source(touch_src, Down, start, viewport, ms(10)).with_device_ns(ms(10));
    let t_out = dispatch_pointer_event(&mut touch_c, hits.resolve_press(t_down.pos, &touch_scrolls, Some(t_down.source)), &mut touch_shell, t_down, |_, _| ctx.clone());
    assert!(t_out.effects_iter().any(|e| *e == Effect::ScrollTo(ScrollAreaKey(101), 50.0)), "touch catch freezes presented 50.0");
    let _ = touch_c.get_mut(&0).unwrap().scroll.sync_offset(95.0, Some(ctx.viewport.max_scroll_y));
    let t_move = PointerEvent::from_source(touch_src, Move, [start[0], start[1] + 50.0], viewport, ms(26)).with_device_ns(ms(26));
    let _ = dispatch_pointer_event(&mut touch_c, hits.resolve_press(t_move.pos, &touch_scrolls, Some(t_move.source)), &mut touch_shell, t_move, |_, _| ctx.clone());
    assert!(touch_c.get(&0).unwrap().scroll.offset_y().abs() < 0.5, "chain starts from caught presented 50.0 even after unseen sync 95.0");
}

#[test]
fn a_parent_drag_keeps_the_list_request_presents_it_in_each_range_and_commits_only_on_a_stable_layout() {
    use crate::LayoutPhase::{Stable, Transient};
    use contact_gestures::Axis;
    use PointerPhase::*;

    let ms = |n: u64| n * 1_000_000;
    let viewport = [400.0, 844.0];
    for (max, request, grown_max, settling, stable) in [
        (600.0, 580.0, 540.0, vec![548.0, 570.0, 590.0], vec![(600.0, 580.0), (560.0, 560.0)]),
        (40.0, 40.0, 0.0, vec![0.0, 20.0], vec![(40.0, 40.0), (10.0, 10.0)]),
    ] {
        let mut ctx = make_chain_ctx(Axis::Vertical, -1.0, vec![0.0, 390.0, 700.0], max);
        ctx.built_extent = 390.0;
        let hits = build_chain_hits(&ctx);
        let start = [60.0, 200.0];
        let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        let mut sheet = ChainComponent::new(390.0, 1);
        sheet.scroll.on_binding(ctx.viewport, Stable);
        sheet.scroll.sync_offset(request, Some(max));
        c.push(sheet);
        let mut shell = WindowShell::<u8, u8, ChainTarget, u8>::new(201, 202, [ChainTarget::Undeclared; 3], ctk_scene::CornerCurve::SQUIRCLE);
        let mut send = |c: &mut Components<ChainComponent>, ctx: &ChainCtx, phase: PointerPhase, dy: f32, t: u64| {
            let ev = PointerEvent::from_source(PointerSource::Touch { id: 1 }, phase, [start[0], start[1] + dy], viewport, t).with_device_ns(t);
            let _ = dispatch_pointer_event(c, hits.resolve_press(ev.pos, &[], Some(ev.source)), &mut shell, ev, |_, _| ctx.clone());
        };

        send(&mut c, &ctx, Down, 0.0, ms(0));
        for i in 1..=12 {
            send(&mut c, &ctx, Move, -5.0 * i as f32, ms(32 * i));
        }
        let grown = c.get(&0).unwrap().track.sample(ms(384));
        assert!((grown - 450.0).abs() < 0.5, "a slow drag up grows the sheet first: {grown}");
        ctx.built_extent = grown;
        ctx.viewport.max_scroll_y = grown_max;
        c.get_mut(&0).unwrap().scroll.on_binding(ctx.viewport, Transient);
        send(&mut c, &ctx, Up, -60.0, ms(600));
        let sheet = c.get_mut(&0).unwrap();
        assert!((sheet.track.sample(ms(5_000)) - 390.0).abs() < 0.5, "the sheet springs back to its stop");
        assert_eq!((sheet.scroll.offset_y(), sheet.scroll.shown_offset_y()), (request, request.min(grown_max)), "release keeps the request and shows it in the grown range");
        for max_scroll_y in settling {
            sheet.scroll.on_binding(ScrollBinding { max_scroll_y, ..ctx.viewport }, Transient);
            assert_eq!((sheet.scroll.offset_y(), sheet.scroll.shown_offset_y()), (request, request.min(max_scroll_y)), "a settling layout of range {max_scroll_y}");
        }
        for (max_scroll_y, committed) in stable {
            sheet.scroll.on_binding(ScrollBinding { max_scroll_y, ..ctx.viewport }, Stable);
            assert_eq!((sheet.scroll.offset_y(), sheet.scroll.shown_offset_y()), (committed, committed), "a stable layout of range {max_scroll_y}");
        }
    }
}

#[test]
fn below_full_a_collapsing_drag_scrolls_the_list_first_and_a_list_last_release_flings_the_list() {
    use crate::Effect;
    use contact_gestures::Axis;
    use PointerPhase::*;

    let ms = |n: u64| n * 1_000_000;
    let viewport = [400.0, 844.0];
    for (axis, sign) in [(Axis::Vertical, -1.0f32), (Axis::Horizontal, 1.0)] {
        let mut ctx = make_chain_ctx(axis, sign, vec![0.0, 390.0, 700.0], 600.0);
        ctx.built_extent = 390.0;
        let hits = build_chain_hits(&ctx);
        let to_end = |offset: f32| if sign < 0.0 { offset } else { 600.0 - offset };
        let from_end = |left: f32| if sign < 0.0 { left } else { 600.0 - left };
        let run = |caught_opening: Option<u64>, left: f32, legs: &[f32], steps: u64, step_ms: u64| {
            let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            let t0 = caught_opening.map_or(0, ms);
            let mut sheet = ChainComponent::new(if caught_opening.is_some() { 0.0 } else { 390.0 }, 1);
            if caught_opening.is_some() {
                sheet.track.animate_to(1, 390.0, crate::settle::CAROUSEL_SPRING, 0, false);
            }
            sheet.scroll.on_binding(ctx.viewport, crate::LayoutPhase::Stable);
            sheet.scroll.sync_offset(from_end(left), Some(600.0));
            c.push(sheet);
            let mut shell = WindowShell::<u8, u8, ChainTarget, u8>::new(231, 232, [ChainTarget::Undeclared; 3], ctk_scene::CornerCurve::SQUIRCLE);
            let start = [160.0, 160.0];
            let at = |along: f32| { let v = axis.vector(-sign * along); [start[0] + v[0], start[1] + v[1]] };
            let path: Vec<f32> = legs.iter().scan(0.0f32, |end, &leg| {
                let from = *end;
                *end += leg;
                Some((1..=steps).map(move |i| from + leg * i as f32 / steps as f32))
            }).flatten().collect();
            let src = PointerSource::Touch { id: 31 };
            let mut send = |c: &mut Components<ChainComponent>, phase, pos, t| {
                { let __ev = PointerEvent::from_source(src, phase, pos, viewport, t).with_device_ns(t); let __press = hits.resolve_press(__ev.pos, &[], Some(__ev.source)); dispatch_pointer_event(c, __press, &mut shell, __ev, |_, _| ctx.clone()) }
            };
            let _ = send(&mut c, Down, at(0.0), t0 + ms(1));
            for (i, &along) in (1..).zip(&path) { let _ = send(&mut c, Move, at(along), t0 + ms(1 + step_ms * i)); }
            let lift = t0 + ms(2 + step_ms * path.len() as u64);
            let held = (c.get(&0).unwrap().track.sample(lift), to_end(c.get(&0).unwrap().scroll.offset_y()));
            let up = send(&mut c, Up, at(path.last().copied().unwrap_or(0.0)), lift);
            let dismissed = up.intents_iter().any(|m| matches!(m, ChainEvent::SheetDismiss));
            let coast = up.effects_iter().find_map(|e| match e { Effect::StartFling(f) if f.key == ScrollAreaKey(101) => Some(to_end(f.settle.target())), _ => None });
            (held, dismissed, coast, c.get(&0).unwrap().track.sample(lift + ms(5_000)))
        };

        let ((sheet, left), dismissed, _, rest) = run(None, 300.0, &[60.0], 12, 32);
        assert!((sheet - 390.0).abs() < 0.5 && (left - 240.0).abs() < 0.5, "{axis:?}: a slow collapsing drag below full scrolls the list and leaves the sheet: sheet {sheet} list {left} from its end");
        assert!(!dismissed && (rest - 390.0).abs() < 0.5, "{axis:?}: its release keeps the sheet at its stop: {rest}");

        let ((sheet, left), dismissed, coast, rest) = run(None, 300.0, &[150.0], 12, 1);
        assert!((sheet - 390.0).abs() < 0.5 && (left - 150.0).abs() < 0.5, "{axis:?}: a fast collapsing swipe below full scrolls the list: sheet {sheet} list {left}");
        assert!(coast.is_some_and(|target| target < left - 20.0), "{axis:?}: the list moved last, so the release flings it on: {coast:?} from {left}");
        assert!(!dismissed && (rest - 390.0).abs() < 0.5, "{axis:?}: a list fling never closes or moves the sheet: {rest}");

        let ((sheet, left), _, _, _) = run(None, 30.0, &[100.0], 20, 32);
        assert!(left.abs() < 0.5 && (sheet - 320.0).abs() < 0.5, "{axis:?}: past the list's end the drag moves the sheet: sheet {sheet} list {left}");

        let ((sheet, left), _, _, _) = run(None, 300.0, &[-60.0], 12, 32);
        assert!((sheet - 450.0).abs() < 0.5 && (left - 300.0).abs() < 0.5, "{axis:?}: an expanding drag below full still grows the sheet first: sheet {sheet} list {left}");

        for catch_ms in [20, 30, 40, 50] {
            let ((sheet, left), dismissed, _, rest) = run(Some(catch_ms), 300.0, &[48.0], 4, 2);
            assert!(sheet > 20.0 && sheet < 195.0 && (left - 252.0).abs() < 0.5, "{axis:?}: a quick swipe on the list of a sheet caught below half while opening scrolls the list: sheet {sheet} list {left}");
            assert!(!dismissed && (rest - 390.0).abs() < 0.5, "{axis:?}: the sheet the swipe never moved finishes opening to its stop from {sheet}: dismissed {dismissed}, rests at {rest}");
        }

        let ((sheet, left), dismissed, _, rest) = run(None, 300.0, &[10.0, -250.0, 4.0], 10, 16);
        assert!((sheet - 640.0).abs() < 0.5 && (left - 286.0).abs() < 0.5, "{axis:?}: scrolling the list, pulling the sheet up and slipping back scrolls, grows, then scrolls: sheet {sheet} list {left}");
        assert!(!dismissed && (rest - 700.0).abs() < 0.5, "{axis:?}: a sheet the drag moved settles at its nearest stop even when the list moved first and last: rests at {rest}");
    }
}

#[test]
fn catching_coasting_bounce_past_end_starts_from_presented_overshoot() {
    use crate::{Effect, ScrollHitOffset};
    use contact_gestures::Axis;
    use PointerPhase::*;

    let ms = |n: u64| n * 1_000_000;
    let viewport = [400.0, 844.0];
    let mut ctx = make_chain_ctx(Axis::Vertical, -1.0, vec![0.0, 390.0, 700.0], 600.0);
    ctx.built_extent = 700.0;
    let max = ctx.viewport.max_scroll_y;
    let presented = max + 28.0;
    let unseen_before = max + 44.0;
    let unseen_after = max + 12.0;
    let hits = build_chain_hits(&ctx);
    let start = [60.0, 140.0];
    let scrolls = [ScrollHitOffset {
        scroll_id: ctx.viewport.scroll_id,
        viewport_rect: ctx.viewport.viewport_rect,
        delta_y: 0.0,
        offset_y: Some(presented),
        axis: ctx.viewport.axis,
        coasting: true,
    }];

    {
        let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        c.push(ChainComponent::new(700.0, 2));
        let mut shell = WindowShell::<u8, u8, ChainTarget, u8>::new(211, 212, [ChainTarget::Undeclared; 3], ctk_scene::CornerCurve::SQUIRCLE);
        let _ = c.get_mut(&0).unwrap().scroll.sync_offset(unseen_before, Some(max));
        let src = PointerSource::Touch { id: 21 };
        let down = { let __ev = PointerEvent::from_source(src, Down, start, viewport, ms(10)).with_device_ns(ms(10)); let __press = hits.resolve_press(__ev.pos, &scrolls, Some(__ev.source)); dispatch_pointer_event(&mut c, __press, &mut shell, __ev, |_, _| ctx.clone()) };
        assert!(down.effects_iter().any(|e| *e == Effect::CancelFling(ScrollAreaKey(101))));
        assert!(down.effects_iter().any(|e| *e == Effect::ScrollTo(ScrollAreaKey(101), presented)));
        let sv = &c.get(&0).unwrap().scroll;
        assert!((sv.offset_y() - max).abs() < 1e-4, "clamped offset must equal max {max}, got {}", sv.offset_y());
        assert!((sv.overshoot() - (presented - max)).abs() < 1e-4, "overshoot must equal presented - max ({}), got {}", presented - max, sv.overshoot());

        let _ = c.get_mut(&0).unwrap().scroll.sync_offset(unseen_after, Some(max));
        let up = { let __ev = PointerEvent::from_source(src, Up, start, viewport, ms(26)).with_device_ns(ms(26)); let __press = hits.resolve_press(__ev.pos, &scrolls, Some(__ev.source)); dispatch_pointer_event(&mut c, __press, &mut shell, __ev, |_, _| ctx.clone()) };
        let (from, target) = up.effects_iter().find_map(|e| match e {
            Effect::StartFling(f) if f.key == ScrollAreaKey(101) => Some((f.settle.sample(ms(26)), f.settle.target())),
            _ => None,
        }).expect("touch lift after bounce catch must settle back to max");
        assert!((from - presented).abs() < 0.01, "touch settle must start at presented {presented}, got {from}");
        assert!((target - max).abs() < 0.01, "touch settle target must be max {max}, got {target}");
    }

    {
        let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        c.push(ChainComponent::new(700.0, 2));
        let mut shell = WindowShell::<u8, u8, ChainTarget, u8>::new(213, 214, [ChainTarget::Undeclared; 3], ctk_scene::CornerCurve::SQUIRCLE);
        let _ = c.get_mut(&0).unwrap().scroll.sync_offset(unseen_before, Some(max));
        let src = PointerSource::Touch { id: 22 };
        let down = { let __ev = PointerEvent::from_source(src, Down, start, viewport, ms(10)).with_device_ns(ms(10)); let __press = hits.resolve_press(__ev.pos, &scrolls, Some(__ev.source)); dispatch_pointer_event(&mut c, __press, &mut shell, __ev, |_, _| ctx.clone()) };
        assert!(down.effects_iter().any(|e| *e == Effect::ScrollTo(ScrollAreaKey(101), presented)));
        assert!((c.get(&0).unwrap().scroll.overshoot() - (presented - max)).abs() < 1e-4);

        let _ = c.get_mut(&0).unwrap().scroll.sync_offset(unseen_after, Some(max));
        let mv = { let __ev = PointerEvent::from_source(src, Move, [start[0], start[1] + 20.0], viewport, ms(26)).with_device_ns(ms(26)); let __press = hits.resolve_press(__ev.pos, &scrolls, Some(__ev.source)); dispatch_pointer_event(&mut c, __press, &mut shell, __ev, |_, _| ctx.clone()) };
        let edge = crate::settle::Zone::Resist { max_travel: ctx.viewport.length().max(1.0), stiffness: crate::settle::RUBBER_BAND };
        let spec = crate::component::scroll_settle_spec(max, edge);
        let expected_after_pull = spec.present(spec.raw(presented) - 20.0);
        let shown_after_pull = mv.effects_iter().filter_map(|e| match e {
            Effect::ScrollTo(k, y) if *k == ScrollAreaKey(101) => Some(*y),
            _ => None,
        }).last().expect("touch chain move must emit ScrollTo");
        assert!(
            (shown_after_pull - expected_after_pull).abs() < 0.1,
            "touch chain must pull from presented {presented} (expected {expected_after_pull}), got {shown_after_pull}",
        );
    }

    {
        let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        c.push(ChainComponent::new(700.0, 2));
        let mut shell = WindowShell::<u8, u8, ChainTarget, u8>::new(215, 216, [ChainTarget::Undeclared; 3], ctk_scene::CornerCurve::SQUIRCLE);
        let _ = c.get_mut(&0).unwrap().scroll.sync_offset(unseen_before, Some(max));
        let down = { let __ev = PointerEvent::from_source(PointerSource::Mouse { button: crate::MouseButton::Primary }, Down, start, viewport, ms(10)).with_device_ns(ms(10)); let __press = hits.resolve_press(__ev.pos, &scrolls, Some(__ev.source)); dispatch_pointer_event(&mut c, __press, &mut shell, __ev, |_, _| ctx.clone()) };
        assert!(down.effects_iter().any(|e| *e == Effect::CancelFling(ScrollAreaKey(101))));
        assert!(down.effects_iter().any(|e| *e == Effect::ScrollTo(ScrollAreaKey(101), presented)));
        let (from, target) = down.effects_iter().find_map(|e| match e {
            Effect::StartFling(f) if f.key == ScrollAreaKey(101) => Some((f.settle.sample(ms(10)), f.settle.target())),
            _ => None,
        }).expect("mouse catch in bounce past end must settle back to max");
        assert!((from - presented).abs() < 0.01, "mouse settle must start at presented {presented}, got {from}");
        assert!((target - max).abs() < 0.01, "mouse settle target must be max {max}, got {target}");
    }
}

#[test]
fn pending_directional_claim_retires_tap_on_axis_travel_and_preserves_off_axis_tap() {
    use crate::{ClaimProgress, Component, ComponentInput, Components, DirectionalClaim, GestureOffers, OwnedHits, PointerEvent, PointerPhase, PointerSource, RoutedHit, Update, UpdateOp};
    use PointerPhase::{Down, Move, Up};
    use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    enum Target {
        Button,
        DragOwner,
        SwipeRow,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Event {
        Tap(Target),
        Hold(Target),
        DragDown,
        DragMove,
        DragUp,
        ButtonDown,
        ButtonCancel,
    }

    struct Ctx {
        claim_mode: &'static str,
        track_calls: Arc<AtomicUsize>,
    }

    #[derive(Default)]
    struct DirComp;

    impl Component for DirComp {
        type Key = u8;
        type Target = Target;
        type Msg = Event;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = Ctx;

        fn key(&self) -> u8 { 0 }
        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, _: &mut crate::PaintCtx<'_, Target, u8>) {}

        fn gesture_offers(_: &Ctx, target: &Target, ev: &PointerEvent, _: Rect) -> crate::LeafOffers {
            match target {
                Target::Button => GestureOffers::TAP_YIELDING_DRAGS.into(),
                Target::DragOwner => GestureOffers::NONE.into(),
                Target::SwipeRow => GestureOffers::list_row(ev.source, true).unwrap_or(GestureOffers::TAP).into(),
            }
        }

        fn holds_for_context(_: &Ctx, target: &Target) -> bool {
            *target == Target::Button
        }

        fn directional_claim(ctx: &Ctx, leaf: &RoutedHit<Target, u8>, _: Rect, down: &PointerEvent) -> Option<DirectionalClaim<Self>> {
            if leaf.target != Target::Button {
                return None;
            }
            let origin = down.pos;
            let mode = ctx.claim_mode;
            let calls = Arc::clone(&ctx.track_calls);
            Some(DirectionalClaim {
                axes: [false, true],
                track: Box::new(move |_, ev, axis| {
                    calls.fetch_add(1, Ordering::Relaxed);
                    let dx = (ev.pos[0] - origin[0]).abs();
                    let dy = (ev.pos[1] - origin[1]).abs();
                    if axis != contact_gestures::Axis::Vertical {
                        return ClaimProgress::Declined;
                    }
                    match mode {
                        "pending_then_accept_14" => {
                            if dy >= 14.0 && dy >= dx * 2.0 {
                                ClaimProgress::Accepted((RoutedHit { owner: 0, target: Target::DragOwner }, Rect::new(0.0, 0.0, 200.0, 200.0)))
                            } else if dy >= 12.0 && dy < dx * 2.0 {
                                ClaimProgress::Declined
                            } else {
                                ClaimProgress::Pending
                            }
                        }
                        "always_decline" => ClaimProgress::Declined,
                        _ => ClaimProgress::Pending,
                    }
                }),
            })
        }

        fn handle(&mut self, _: &mut Ctx, hit: Option<&RoutedHit<Target, u8>>, _: Rect, input: ComponentInput<'_, Target, u8>) -> Update<Event> {
            match input {
                ComponentInput::LongPress(_) => {
                    let target = hit.map_or(Target::Button, |h| h.target);
                    Update::intent(Event::Hold(target))
                }
                ComponentInput::Pointer(ev, _) => match (hit.map(|h| h.target), ev.phase) {
                    (Some(Target::DragOwner), Down) => Update::intent(Event::DragDown).with_capture(),
                    (Some(Target::DragOwner), Move) => Update::intent(Event::DragMove),
                    (Some(Target::DragOwner), Up) => Update::intent(Event::DragUp).with_release(),
                    (Some(Target::Button), Down) => Update::intent(Event::ButtonDown).with_capture(),
                    (Some(Target::Button), PointerPhase::Cancel) => Update::intent(Event::ButtonCancel).with_release(),
                    (Some(t), Up) if ev.activation().is_some() => Update::intent(Event::Tap(t)).with_release(),
                    (Some(_), Down) => Update::consumed().with_capture(),
                    (Some(_), Up | PointerPhase::Cancel) => Update::consumed().with_release(),
                    _ => Update::consumed(),
                },
                _ => Update::ignored(),
            }
        }
    }

    let vp = [400.0, 400.0];
    let btn = Rect::new(50.0, 50.0, 120.0, 44.0);
    let row = Rect::new(50.0, 150.0, 200.0, 44.0);
    let center = [btn.x + btn.width * 0.5, btn.y + btn.height * 0.5];
    let row_center = [row.x + row.width * 0.5, row.y + row.height * 0.5];
    let mut hits = OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    hits.push(btn, true, None, 0, Target::Button);
    hits.push(row, true, None, 0, Target::SwipeRow);
    let ms = |n: u64| n * 1_000_000;

    let route = |c: &mut Components<DirComp>, ctx: &mut Ctx, src: PointerSource, phase: PointerPhase, pos: [f32; 2], t: u64, out: &mut Vec<Event>| {
        let ev = PointerEvent::from_source(src, phase, pos, vp, t).with_device_ns(t);
        let cur = hits.hit_test_owned_for(pos, src).map(|(_, o, target, r)| (RoutedHit { owner: o, target: *target }, r));
        let (upd, _) = c.route_mounted_pointer(ctx, &hits, &[], ev, cur);
        for op in upd.ops {
            if let UpdateOp::Intent(e) = op {
                out.push(e);
            }
        }
    };

    for (dev_name, src) in [
        ("touch", PointerSource::Touch { id: 1 }),
        ("pen", PointerSource::Pen { tool_id: 2 }),
        ("mouse", PointerSource::Mouse { button: crate::MouseButton::Primary }),
    ] {
        let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        c.push(DirComp);
        let calls = Arc::new(AtomicUsize::new(0));
        let mut ctx = Ctx { claim_mode: "pending_then_accept_14", track_calls: Arc::clone(&calls) };
        let mut evs = Vec::new();
        route(&mut c, &mut ctx, src, Down, center, ms(10), &mut evs);
        assert_eq!(c.contact(), Some(&(0, Target::Button)), "{dev_name}: contact on Down");
        assert_eq!(c.pressed(), Some(&(0, Target::Button)), "{dev_name}: pressed on Down");
        route(&mut c, &mut ctx, src, Move, [center[0], center[1] - 12.0], ms(20), &mut evs);
        assert_eq!(c.contact(), None, "{dev_name}: 12 pt vertical move clears contact feedback");
        assert_eq!(c.pressed(), None, "{dev_name}: 12 pt vertical move clears pressed feedback");
        let fired = c.tick_gesture(&mut ctx, ms(20) + crate::LONG_PRESS_NS);
        assert!(fired.iter().all(|t| t.update.ops.is_empty()), "{dev_name}: hold cancelled after vertical excursion");
        route(&mut c, &mut ctx, src, Move, center, ms(30), &mut evs);
        route(&mut c, &mut ctx, src, Up, center, ms(40), &mut evs);
        assert!(evs.is_empty(), "{dev_name}: 12 pt vertical return must not activate or deliver Down: {evs:?}");
        route(&mut c, &mut ctx, src, Down, center, ms(100), &mut evs);
        route(&mut c, &mut ctx, src, Up, center, ms(120), &mut evs);
        assert_eq!(evs, vec![Event::ButtonDown, Event::Tap(Target::Button)], "{dev_name}: follow-up still tap clicks once");

        let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        c.push(DirComp);
        let mut ctx = Ctx { claim_mode: "pending_then_accept_14", track_calls: Arc::new(AtomicUsize::new(0)) };
        let mut evs = Vec::new();
        route(&mut c, &mut ctx, src, Down, center, ms(10), &mut evs);
        route(&mut c, &mut ctx, src, Move, [center[0], center[1] - 10.0], ms(20), &mut evs);
        assert_eq!(c.contact(), None, "{dev_name}: 10 pt pending move clears contact");
        assert_eq!(c.pressed(), None, "{dev_name}: 10 pt pending move clears pressed");
        route(&mut c, &mut ctx, src, Move, [center[0], center[1] - 14.0], ms(30), &mut evs);
        route(&mut c, &mut ctx, src, Up, [center[0], center[1] - 14.0], ms(40), &mut evs);
        assert_eq!(evs, vec![Event::DragDown, Event::DragMove, Event::DragUp], "{dev_name}: late accept at 14 pt still wins drag cleanly");

        let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        c.push(DirComp);
        let mut ctx = Ctx { claim_mode: "pending_then_accept_14", track_calls: Arc::new(AtomicUsize::new(0)) };
        let mut evs = Vec::new();
        route(&mut c, &mut ctx, src, Down, center, ms(10), &mut evs);
        route(&mut c, &mut ctx, src, Move, [center[0] + 8.0, center[1] - 14.0], ms(20), &mut evs);
        route(&mut c, &mut ctx, src, Move, center, ms(30), &mut evs);
        route(&mut c, &mut ctx, src, Up, center, ms(40), &mut evs);
        assert!(evs.is_empty(), "{dev_name}: diagonal decline with vertical >= slop retires tap: {evs:?}");

        let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        c.push(DirComp);
        let mut ctx = Ctx { claim_mode: "always_decline", track_calls: Arc::new(AtomicUsize::new(0)) };
        let mut evs = Vec::new();
        route(&mut c, &mut ctx, src, Down, center, ms(10), &mut evs);
        route(&mut c, &mut ctx, src, Move, [center[0] + 12.0, center[1]], ms(20), &mut evs);
        assert_eq!(c.contact(), Some(&(0, Target::Button)), "{dev_name}: off-axis 12 pt wobble keeps contact");
        route(&mut c, &mut ctx, src, Up, [center[0] + 12.0, center[1]], ms(30), &mut evs);
        assert_eq!(evs, vec![Event::ButtonDown, Event::Tap(Target::Button)], "{dev_name}: off-axis 12 pt wobble inside bounds+8 still taps once");

        let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        c.push(DirComp);
        let mut ctx = Ctx { claim_mode: "always_decline", track_calls: Arc::new(AtomicUsize::new(0)) };
        let mut evs = Vec::new();
        route(&mut c, &mut ctx, src, Down, center, ms(10), &mut evs);
        route(&mut c, &mut ctx, src, Move, [center[0] + 12.0, center[1]], ms(20), &mut evs);
        route(&mut c, &mut ctx, src, Move, [center[0] + 12.0, center[1] - 14.0], ms(30), &mut evs);
        assert_eq!(c.contact(), None, "{dev_name}: vertical turn after earlier off-axis decline clears contact");
        route(&mut c, &mut ctx, src, Move, center, ms(40), &mut evs);
        route(&mut c, &mut ctx, src, Up, center, ms(50), &mut evs);
        assert!(evs.is_empty(), "{dev_name}: vertical turn after off-axis decline retires tap: {evs:?}");

        for (case, move_pos) in [("M4 U16", Some([center[0], center[1] - 4.0])), ("D0 U16", None)] {
            let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            c.push(DirComp);
            let calls = Arc::new(AtomicUsize::new(0));
            let mut ctx = Ctx { claim_mode: "pending_then_accept_14", track_calls: Arc::clone(&calls) };
            let mut evs = Vec::new();
            route(&mut c, &mut ctx, src, Down, center, ms(10), &mut evs);
            if let Some(mp) = move_pos {
                route(&mut c, &mut ctx, src, Move, mp, ms(20), &mut evs);
            }
            let before_up = calls.load(Ordering::Relaxed);
            route(&mut c, &mut ctx, src, Up, [center[0], center[1] - 16.0], ms(30), &mut evs);
            assert!(evs.is_empty(), "{dev_name} {case}: terminal vertical crossing must not tap: {evs:?}");
            assert_eq!(calls.load(Ordering::Relaxed), before_up, "{dev_name} {case}: Up must not call directional tracker");
        }

        let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        c.push(DirComp);
        let mut ctx = Ctx { claim_mode: "pending_then_accept_14", track_calls: Arc::new(AtomicUsize::new(0)) };
        let mut evs = Vec::new();
        route(&mut c, &mut ctx, src, Down, center, ms(10), &mut evs);
        route(&mut c, &mut ctx, src, Move, [center[0], center[1] - 12.0], ms(10), &mut evs);
        route(&mut c, &mut ctx, src, Move, center, ms(10), &mut evs);
        route(&mut c, &mut ctx, src, Up, center, ms(10), &mut evs);
        assert!(evs.is_empty(), "{dev_name}: equal-timestamp vertical return retires tap: {evs:?}");
    }

    for src in [PointerSource::Touch { id: 9 }, PointerSource::Pen { tool_id: 9 }] {
        let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        c.push(DirComp);
        let mut ctx = Ctx { claim_mode: "always_decline", track_calls: Arc::new(AtomicUsize::new(0)) };
        let mut evs = Vec::new();
        route(&mut c, &mut ctx, src, Down, row_center, ms(10), &mut evs);
        route(&mut c, &mut ctx, src, Move, [row_center[0] + 3.0, row_center[1]], ms(20), &mut evs);
        route(&mut c, &mut ctx, src, Up, [row_center[0] + 14.0, row_center[1]], ms(30), &mut evs);
        assert!(evs.is_empty(), "{src:?}: H3 -> U14 on swipeable row must not tap: {evs:?}");

        route(&mut c, &mut ctx, src, Down, row_center, ms(100), &mut evs);
        route(&mut c, &mut ctx, src, Up, row_center, ms(120), &mut evs);
        assert_eq!(evs, vec![Event::Tap(Target::SwipeRow)], "{src:?}: still tap on swipeable row clicks once");
    }
}

#[test]
fn pen_double_tap_survives_drifting_touch_palm_between_taps() {
    use crate::{
        ClaimProgress, Component, ComponentInput, Components, DirectionalClaim, GestureOffers, LeafOffers, OwnedHits,
        PalmTouch, PointerEvent, PointerPhase, PointerSource, RoutedHit, TapBinding, Update, WindowShell,
        dispatch_pointer_event,
    };
    use PointerPhase::{Cancel, Down, Move, Up};

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    enum Target {
        Dial,
        SwipeButton,
        SwipeRow,
        DragOwner,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Msg {
        Dial(PointerPhase, u8),
        ButtonTap,
        RowTap,
        DragDown,
    }

    #[derive(Default)]
    struct PalmDoubleTapComp;

    impl Component for PalmDoubleTapComp {
        type Key = u8;
        type Target = Target;
        type Msg = Msg;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();

        fn key(&self) -> u8 { 0 }
        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, _: &mut crate::PaintCtx<'_, Target, u8>) {}

        fn gesture_offers(_: &(), target: &Target, ev: &PointerEvent, _: Rect) -> LeafOffers {
            match target {
                Target::Dial => LeafOffers::tap(TapBinding::CONTROL),
                Target::SwipeButton => GestureOffers::TAP_YIELDING_DRAGS.into(),
                Target::SwipeRow => GestureOffers::list_row(ev.source, true).unwrap_or(GestureOffers::TAP).into(),
                Target::DragOwner => LeafOffers::NONE,
            }
        }

        fn directional_claim(_: &(), leaf: &RoutedHit<Target, u8>, _: Rect, down: &PointerEvent) -> Option<DirectionalClaim<Self>> {
            if leaf.target != Target::SwipeButton {
                return None;
            }
            let origin = down.pos;
            Some(DirectionalClaim {
                axes: [false, true],
                track: Box::new(move |_, ev, axis| {
                    let dy = (ev.pos[1] - origin[1]).abs();
                    if axis != contact_gestures::Axis::Vertical {
                        ClaimProgress::Declined
                    } else if dy >= 24.0 {
                        ClaimProgress::Accepted((RoutedHit { owner: 0, target: Target::DragOwner }, Rect::new(0.0, 0.0, 200.0, 200.0)))
                    } else {
                        ClaimProgress::Pending
                    }
                }),
            })
        }

        fn handle(&mut self, _: &mut (), hit: Option<&RoutedHit<Target, u8>>, _: Rect, input: ComponentInput<'_, Target, u8>) -> Update<Msg> {
            let ComponentInput::Pointer(ev, _) = input else { return Update::ignored() };
            match (hit.map(|h| h.target), ev.phase) {
                (Some(Target::Dial), Down) => {
                    let mut upd = Update::consumed();
                    if ev.is_double_click() {
                        upd.push_intent(Msg::Dial(Down, ev.click_count()));
                    } else {
                        upd = upd.with_capture();
                    }
                    upd
                }
                (Some(Target::Dial), Up) => {
                    let mut upd = Update::consumed().with_release();
                    if ev.activation().is_some() {
                        upd.push_intent(Msg::Dial(Up, ev.click_count()));
                    }
                    upd
                }
                (Some(Target::DragOwner), Down) => Update::intent(Msg::DragDown).with_capture(),
                (Some(Target::SwipeButton), Up) if ev.activation().is_some() => Update::intent(Msg::ButtonTap).with_release(),
                (Some(Target::SwipeRow), Up) if ev.activation().is_some() => Update::intent(Msg::RowTap).with_release(),
                (Some(_), Down) => Update::consumed().with_capture(),
                (Some(_), Up | Cancel | PointerPhase::Leave) => Update::consumed().with_release(),
                _ => Update::consumed(),
            }
        }
    }

    let vp = [400.0, 400.0];
    let dial = Rect::new(20.0, 20.0, 80.0, 44.0);
    let btn = Rect::new(20.0, 140.0, 120.0, 44.0);
    let row = Rect::new(20.0, 220.0, 160.0, 44.0);
    let dial_c = center(dial);
    let btn_c = center(btn);
    let row_c = center(row);
    let mut hits = OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    hits.push(dial, true, None, 0, Target::Dial);
    hits.push(btn, true, None, 0, Target::SwipeButton);
    hits.push(row, true, None, 0, Target::SwipeRow);
    let ms = |n: u64| n * 1_000_000;
    let pen = PointerSource::Pen { tool_id: 7 };
    let palm = PointerSource::Touch { id: 99 };

    let run = |mode: &'static str, palm_target: [f32; 2], drift: [f32; 2]| {
        let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        c.push(PalmDoubleTapComp);
        let mut shell = WindowShell::<u8, u8, Target, u8>::new(0, 0, [Target::DragOwner; 3], ctk_scene::CornerCurve::SQUIRCLE);
        let mut msgs = Vec::new();
        let mut send = |src, phase, pos, t, palm_flags| {
            let ev = PointerEvent::from_source(src, phase, pos, vp, t).with_device_ns(t).with_palm(palm_flags);
            let out = dispatch_pointer_event(&mut c, hits.resolve_press(ev.pos, &[], Some(ev.source)), &mut shell, ev, |_, _| ());
            msgs.extend(out.intents_vec());
            out.suppressed
        };

        let ignored = PalmTouch { controls_ignored: true, ..PalmTouch::NONE };
        let moved = [palm_target[0] + drift[0], palm_target[1] + drift[1]];

        send(pen, Down, dial_c, ms(100), PalmTouch::NONE);
        if mode == "during_tap1_up" || mode == "during_tap1_cancel" {
            assert!(send(palm, Down, palm_target, ms(110), PalmTouch::NONE), "{mode}: palm Down while pen is down must suppress");
        }
        send(pen, Up, dial_c, ms(120), PalmTouch::NONE);

        match mode {
            "during_tap1_up" => {
                assert!(send(palm, Move, moved, ms(150), PalmTouch::NONE), "{mode}: suppressed palm Move must stay suppressed");
                assert!(send(palm, Up, palm_target, ms(170), PalmTouch::NONE), "{mode}: suppressed palm Up must stay suppressed");
            }
            "during_tap1_cancel" => {
                assert!(send(palm, Move, moved, ms(150), PalmTouch::NONE), "{mode}: suppressed palm Move must stay suppressed");
                assert!(send(palm, Cancel, palm_target, ms(170), PalmTouch::NONE), "{mode}: suppressed palm Cancel must stay suppressed");
            }
            "controls_ignored_up" => {
                assert!(send(palm, Down, palm_target, ms(140), ignored));
                assert!(send(palm, Move, moved, ms(160), ignored));
                assert!(send(palm, Up, palm_target, ms(180), ignored));
            }
            "controls_ignored_cancel" => {
                assert!(send(palm, Down, palm_target, ms(140), ignored));
                assert!(send(palm, Move, moved, ms(160), ignored));
                assert!(send(palm, Cancel, palm_target, ms(180), ignored));
            }
            "palm_up" => {
                send(palm, Down, palm_target, ms(140), PalmTouch::NONE);
                send(palm, Move, moved, ms(160), PalmTouch::NONE);
                send(palm, Move, palm_target, ms(170), PalmTouch::NONE);
                send(palm, Up, palm_target, ms(180), PalmTouch::NONE);
            }
            "palm_cancel" => {
                send(palm, Down, palm_target, ms(140), PalmTouch::NONE);
                send(palm, Move, moved, ms(160), PalmTouch::NONE);
                send(palm, Cancel, palm_target, ms(180), PalmTouch::NONE);
            }
            "palm_resting_on_tap2" => {
                send(palm, Down, palm_target, ms(140), PalmTouch::NONE);
                send(palm, Move, moved, ms(160), PalmTouch::NONE);
            }
            "same_pen_retires" => {
                send(pen, Down, palm_target, ms(140), PalmTouch::NONE);
                send(pen, Move, moved, ms(160), PalmTouch::NONE);
                send(pen, Move, palm_target, ms(170), PalmTouch::NONE);
                send(pen, Up, palm_target, ms(180), PalmTouch::NONE);
            }
            _ => unreachable!(),
        }

        send(pen, Down, dial_c, ms(220), PalmTouch::NONE);
        send(pen, Up, dial_c, ms(240), PalmTouch::NONE);
        if mode == "palm_resting_on_tap2" {
            send(palm, Up, moved, ms(260), PalmTouch::NONE);
        }
        msgs
    };

    for (target_name, pos, drift) in [
        ("swipe_button", btn_c, [0.0, -16.0]),
        ("swipe_row", row_c, [16.0, 0.0]),
    ] {
        for mode in [
            "during_tap1_up",
            "during_tap1_cancel",
            "controls_ignored_up",
            "controls_ignored_cancel",
            "palm_up",
            "palm_cancel",
            "palm_resting_on_tap2",
        ] {
            let msgs = run(mode, pos, drift);
            assert_eq!(
                msgs,
                vec![Msg::Dial(Up, 1), Msg::Dial(Down, 2)],
                "{target_name} / {mode}: pen double-tap must survive drifting palm without activating palm target",
            );
        }
        let pen_retired = run("same_pen_retires", pos, drift);
        assert_eq!(
            pen_retired,
            vec![Msg::Dial(Up, 1), Msg::Dial(Up, 1)],
            "{target_name}: pen's own retired swipe between taps must still clear pen double-tap seed",
        );
    }
}

#[test]
fn a_mouse_press_on_another_control_clears_the_pens_double_tap_and_a_finger_never_does() {
    use crate::{
        Component, ComponentInput, Components, GestureOffers, LeafOffers, MouseButton, OwnedHits, PalmTouch,
        PointerEvent, PointerPhase, PointerSource, RoutedHit, TapBinding, Update, WindowShell,
        dispatch_pointer_event,
    };
    use PointerPhase::{Down, Move, Up};

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    enum Target {
        DialA,
        DialB,
        PlainButton,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Msg {
        Tap(Target, PointerPhase, u8),
    }

    #[derive(Default)]
    struct CrossLaneComp;

    impl Component for CrossLaneComp {
        type Key = u8;
        type Target = Target;
        type Msg = Msg;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();

        fn key(&self) -> u8 { 0 }
        fn build(&mut self, _: &mut crate::BuildInputs<'_, '_, Self>, _: &mut crate::PaintCtx<'_, Target, u8>) {}

        fn gesture_offers(_: &(), target: &Target, _: &PointerEvent, _: Rect) -> LeafOffers {
            match target {
                Target::DialA | Target::DialB => LeafOffers::tap(TapBinding::CONTROL),
                Target::PlainButton => GestureOffers::TAP.into(),
            }
        }

        fn handle(&mut self, _: &mut (), hit: Option<&RoutedHit<Target, u8>>, _: Rect, input: ComponentInput<'_, Target, u8>) -> Update<Msg> {
            let ComponentInput::Pointer(ev, _) = input else { return Update::ignored() };
            match (hit.map(|h| h.target), ev.phase) {
                (Some(t @ (Target::DialA | Target::DialB)), Down) => {
                    let mut upd = Update::consumed();
                    if ev.is_double_click() {
                        upd.push_intent(Msg::Tap(t, Down, ev.click_count()));
                    } else {
                        upd = upd.with_capture();
                    }
                    upd
                }
                (Some(t), Up) => {
                    let mut upd = Update::consumed().with_release();
                    if ev.activation().is_some() {
                        upd.push_intent(Msg::Tap(t, Up, ev.click_count()));
                    }
                    upd
                }
                (Some(_), Down) => Update::consumed().with_capture(),
                (Some(_), PointerPhase::Cancel | PointerPhase::Leave) => Update::consumed().with_release(),
                _ => Update::consumed(),
            }
        }
    }

    let vp = [400.0, 400.0];
    let dial_a = Rect::new(20.0, 20.0, 80.0, 44.0);
    let dial_b = Rect::new(140.0, 20.0, 80.0, 44.0);
    let plain = Rect::new(20.0, 120.0, 80.0, 44.0);
    let mut hits = OwnedHits::new(ctk_scene::CornerCurve::SQUIRCLE);
    hits.push(dial_a, true, None, 0, Target::DialA);
    hits.push(dial_b, true, None, 0, Target::DialB);
    hits.push(plain, true, None, 0, Target::PlainButton);
    let ms = |n: u64| n * 1_000_000;
    let pen = PointerSource::Pen { tool_id: 7 };
    let finger = PointerSource::Touch { id: 11 };
    let mouse = PointerSource::Mouse { button: MouseButton::Primary };

    let run = |intervening: PointerSource, pos: [f32; 2], palm: PalmTouch, expect_double: bool, label: &str| {
        let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        c.push(CrossLaneComp);
        let mut shell = WindowShell::<u8, u8, Target, u8>::new(0, 0, [Target::PlainButton; 3], ctk_scene::CornerCurve::SQUIRCLE);
        let mut msgs = Vec::new();
        let mut send = |src, phase, p, t, flags| {
            let ev = PointerEvent::from_source(src, phase, p, vp, t).with_device_ns(t).with_palm(flags);
            let out = dispatch_pointer_event(&mut c, hits.resolve_press(ev.pos, &[], Some(ev.source)), &mut shell, ev, |_, _| ());
            msgs.extend(out.intents_vec());
            out.suppressed
        };

        send(pen, Down, center(dial_a), ms(100), PalmTouch::NONE);
        send(pen, Up, center(dial_a), ms(120), PalmTouch::NONE);

        send(intervening, Down, pos, ms(150), palm);
        send(intervening, Up, pos, ms(170), palm);

        send(pen, Down, center(dial_a), ms(220), PalmTouch::NONE);
        send(pen, Up, center(dial_a), ms(240), PalmTouch::NONE);

        let saw_double = msgs.contains(&Msg::Tap(Target::DialA, Down, 2));
        assert_eq!(saw_double, expect_double, "{label}: msgs={msgs:?}");
    };

    run(finger, center(dial_b), PalmTouch::NONE, true, "a finger on another tap-bound control leaves the pen seed");
    run(mouse, center(dial_b), PalmTouch::NONE, false, "mouse on other tap-bound control clears pen seed");
    run(finger, center(dial_b), PalmTouch { controls_ignored: true, ..PalmTouch::NONE }, true, "suppressed controls_ignored finger must not clear pen seed");
    run(finger, center(plain), PalmTouch::NONE, true, "a finger on a control without a tap binding leaves the pen seed");

    let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
    c.push(CrossLaneComp);
    let mut shell = WindowShell::<u8, u8, Target, u8>::new(0, 0, [Target::PlainButton; 3], ctk_scene::CornerCurve::SQUIRCLE);
    let send = |c: &mut Components<CrossLaneComp>, shell: &mut WindowShell<u8, u8, Target, u8>, src, phase, p, t, flags| {
        let ev = PointerEvent::from_source(src, phase, p, vp, t).with_device_ns(t).with_palm(flags);
        dispatch_pointer_event(c, hits.resolve_press(ev.pos, &[], Some(ev.source)), shell, ev, |_, _| ())
    };
    let reused = PointerSource::Touch { id: 42 };
    let ignored = PalmTouch { controls_ignored: true, ..PalmTouch::NONE };
    assert!(send(&mut c, &mut shell, reused, Down, center(dial_b), ms(10), ignored).suppressed);
    assert!(send(&mut c, &mut shell, reused, Move, [center(dial_b)[0] + 12.0, center(dial_b)[1]], ms(20), ignored).suppressed);
    let _ = send(&mut c, &mut shell, pen, Down, center(dial_a), ms(100), PalmTouch::NONE);
    let _ = send(&mut c, &mut shell, pen, Up, center(dial_a), ms(120), PalmTouch::NONE);
    let fresh_down = send(&mut c, &mut shell, reused, Down, center(dial_b), ms(150), PalmTouch::NONE);
    assert!(!fresh_down.suppressed, "fresh Down must reset a previously suppressed reused touch id");
    let fresh_up = send(&mut c, &mut shell, reused, Up, center(dial_b), ms(170), PalmTouch::NONE);
    assert_eq!(fresh_up.intents_vec(), vec![Msg::Tap(Target::DialB, Up, 1)]);
    let pen_d2 = send(&mut c, &mut shell, pen, Down, center(dial_a), ms(220), PalmTouch::NONE);
    assert_eq!(pen_d2.intents_vec(), vec![Msg::Tap(Target::DialA, Down, 2)]);
}

#[test]
fn dismiss_contact_on_click_handles_mouse_pen_and_finger_across_gestures() {
    use crate::dispatch::PointerPhase::{Cancel, Down, Move, Up};
    use crate::DragClaim;

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    enum Target {
        Direct,
        Draggable,
        ScrollViewport,
        ScrollItem,
        HoldDrag,
        Chord,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Msg {
        Down(Target),
        Click(Target),
        Cancel(Target),
        DragUp(Target),
        LongPress(Target),
        HoldDragUp(Target),
        Chord(contact_gestures::Intent),
    }

    struct DismissComp {
        scroll: ScrollView,
        pool: crate::StableTransformPool<u8>,
        binding: Option<ScrollBinding>,
        direct_origin: Option<[f32; 2]>,
        direct_dragged: bool,
        hold_lifted: bool,
    }

    impl Component for DismissComp {
        type Key = u8;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ScrollBinding;
        type Target = Target;
        type Msg = Msg;

        fn key(&self) -> u8 { 0 }

        fn scroll_area(ctx: &Self::EventCtx<'_>, target: &Self::Target) -> Option<ScrollBinding> {
            matches!(target, Target::ScrollViewport).then_some(*ctx)
        }

        fn scroll_view<'a, 'b>(&'a mut self, _: &'a mut ScrollBinding, target: &Self::Target) -> Option<&'a mut ScrollView> {
            matches!(target, Target::ScrollViewport).then_some(&mut self.scroll)
        }

        fn gesture_offers(_: &ScrollBinding, target: &Self::Target, _: &PointerEvent, _: Rect) -> crate::LeafOffers {
            const DROP_KEY: ctk_scene::SteerKey = ctk_scene::SteerKey::hashed(7, b"matrix-drag-target");
            match target {
                Target::Direct => crate::LeafOffers::NONE.drag_keeps(DROP_KEY),
                Target::Draggable => crate::LeafOffers::gestures(GestureOffers::TAP | GestureOffers::drag(DragClaim::Both)).drag_keeps(DROP_KEY),
                Target::ScrollViewport => GestureOffers::NONE.into(),
                Target::ScrollItem => crate::LeafOffers::gestures(GestureOffers::TAP_YIELDING_DRAGS).drag_keeps(DROP_KEY),
                Target::HoldDrag => crate::LeafOffers::gestures(GestureOffers::TAP | GestureOffers::HOLD_DRAG).drag_keeps(DROP_KEY),
                Target::Chord => crate::LeafOffers::gestures(GestureOffers::TAP | GestureOffers::TRANSFORM | GestureOffers::MULTI_TAP).drag_keeps(DROP_KEY),
            }
        }

        fn holds_from_mouse(_: &ScrollBinding, target: &Self::Target) -> bool {
            *target == Target::HoldDrag
        }

        fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, Self::Target, Self::Key>) {
            out.hit(Rect::new(20.0, 20.0, 120.0, 44.0), Target::Direct);
            out.hit(Rect::new(20.0, 80.0, 120.0, 44.0), Target::Draggable);
            let scroll_vp = Rect::new(200.0, 20.0, 120.0, 120.0);
            let spec = crate::ScrollSpec {
                key: 1u8,
                viewport: scroll_vp,
                content_height: 400.0,
                offset_y: self.scroll.offset_y(),
                axis: contact_gestures::Axis::Vertical,
            };
            self.binding = Some(out.with_scroll(&self.pool, spec, |_, _| Target::ScrollViewport, |out, scope| {
                out.hit(Rect::new(210.0, 40.0, 100.0, 40.0), Target::ScrollItem);
                ScrollBinding {
                    built_offset_y: scope.offset_y,
                    scroll_id: scope.scroll_id,
                    transform_id: scope.transform,
                    viewport_rect: scroll_vp,
                    max_scroll_y: scope.max_scroll_y,
                    axis: contact_gestures::Axis::Vertical,
                }
            }));
            out.hit(Rect::new(20.0, 160.0, 120.0, 44.0), Target::HoldDrag);
            out.hit(Rect::new(200.0, 180.0, 140.0, 120.0), Target::Chord);
        }

        fn handle(
            &mut self,
            _: &mut ScrollBinding,
            hit: Option<&RoutedHit<Self::Target, Self::Key>>,
            _: Rect,
            input: ComponentInput<'_, Self::Target, Self::Key>,
        ) -> Update<Self::Msg> {
            let Some(target) = hit.map(|h| h.target) else { return Update::ignored() };
            match input {
                ComponentInput::LongPress(_) => {
                    self.hold_lifted = true;
                    Update::intent(Msg::LongPress(target))
                }
                ComponentInput::ContactGesture(g) => Update::intent(Msg::Chord(g.intent)),
                ComponentInput::Pointer(ev, _) => match ev.phase {
                    Down => {
                        if target == Target::Direct {
                            self.direct_origin = Some(ev.pos);
                            self.direct_dragged = false;
                        }
                        Update::intent(Msg::Down(target)).with_capture()
                    }
                    Move => {
                        if target == Target::Direct && self.direct_origin.is_some_and(|o| ev.moved_past(o)) {
                            self.direct_dragged = true;
                        }
                        Update::consumed()
                    }
                    Up => {
                        let msg = if ev.activation().is_some() && !(target == Target::Direct && self.direct_dragged) {
                            Msg::Click(target)
                        } else if target == Target::HoldDrag && self.hold_lifted {
                            self.hold_lifted = false;
                            Msg::HoldDragUp(target)
                        } else {
                            Msg::DragUp(target)
                        };
                        self.direct_origin = None;
                        self.direct_dragged = false;
                        Update::intent(msg).with_release()
                    }
                    Cancel | PointerPhase::Leave => {
                        self.direct_origin = None;
                        self.direct_dragged = false;
                        self.hold_lifted = false;
                        Update::intent(Msg::Cancel(target)).with_release()
                    }
                },
                _ => Update::ignored(),
            }
        }
    }

    let vp = [400.0, 400.0];
    let direct_r = Rect::new(20.0, 20.0, 120.0, 44.0);
    let drag_r = Rect::new(20.0, 80.0, 120.0, 44.0);
    let scroll_item = Rect::new(210.0, 40.0, 100.0, 40.0);
    let hold_r = Rect::new(20.0, 160.0, 120.0, 44.0);
    let chord_r = Rect::new(200.0, 180.0, 140.0, 120.0);

    let ms = |n: u64| n * 1_000_000;
    let center = |r: Rect| [r.x + r.width * 0.5, r.y + r.height * 0.5];
    struct DismissState {
        binding: ScrollBinding,
        shell: WindowShell<u8, u8, Target, u8>,
    }

    impl AsMut<WindowShell<u8, u8, Target, u8>> for DismissState {
        fn as_mut(&mut self) -> &mut WindowShell<u8, u8, Target, u8> { &mut self.shell }
    }

    let make = || {
        let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        c.push(DismissComp {
            scroll: ScrollView::new(ScrollAreaKey(1)),
            pool: crate::StableTransformPool::new(),
            binding: None,
            direct_origin: None,
            direct_dragged: false,
            hold_lifted: false,
        });
        let mut assembly = crate::SceneAssembly::new(ctk_scene::TransformTree::new(), vp, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        let mut target = assembly.splice_target();
        c.build_scene(&(), vp, 1.0, &mut target);
        let binding = c.get(&0).unwrap().binding.expect("scroll binding");
        let state = DismissState {
            binding,
            shell: WindowShell::new(0, 0, [Target::Direct; 3], ctk_scene::CornerCurve::SQUIRCLE),
        };
        (c, state, assembly.hits)
    };
    const DROP_KEY: ctk_scene::SteerKey = ctk_scene::SteerKey::hashed(7, b"matrix-drag-target");
    let qm_id = ctk_scene::SurfaceId::session(1);
    let dismissed = vec![qm_id];
    let surfaces = [ctk_scene::SurfaceEntry {
        id: qm_id,
        parent: None,
        preset: ctk_scene::SurfacePreset::PenAtPress,
        steered_by: ctk_scene::SteerKeys::one(DROP_KEY),
    }];
    let send = |c: &mut Components<DismissComp>, state: &mut DismissState, hits: &OwnedHits<Target, u8>, src, phase, pos, t, arm: bool| {
        let ev = PointerEvent::from_source(src, phase, pos, vp, t).with_device_ns(t);
        let active: &[ctk_scene::SurfaceEntry] = if arm { &surfaces } else { &[] };
        let press = hits.resolve_press(ev.pos, &[], Some(ev.source)).with_surfaces(active, true);
        dispatch_pointer_event(c, press, state, ev, |s, _| s.binding)
    };
    let devices = [
        ("mouse", PointerSource::Mouse { button: MouseButton::Primary }),
        ("pen", PointerSource::Pen { tool_id: 7 }),
        ("finger", PointerSource::Touch { id: 1 }),
    ];

    for (name, src) in devices {
        let (mut c, mut shell, hits) = make();
        let p = center(direct_r);
        let d = send(&mut c, &mut shell, &hits, src, Down, p, ms(10), true);
        assert!(d.surfaces_dismissed.is_empty(), "{name} direct down");
        let u = send(&mut c, &mut shell, &hits, src, Up, p, ms(30), false);
        assert_eq!(u.surfaces_dismissed, dismissed, "{name} direct click dismisses");
        assert_eq!(u.intents_vec(), vec![Msg::Cancel(Target::Direct)], "{name} direct click cancels pressed part");

        let p2 = center(drag_r);
        let _ = send(&mut c, &mut shell, &hits, src, Down, p2, ms(100), true);
        let u2 = send(&mut c, &mut shell, &hits, src, Up, p2, ms(120), false);
        assert_eq!(u2.surfaces_dismissed, dismissed, "{name} gesture click dismisses");
        assert!(u2.intents_vec().is_empty(), "{name} gesture click never activates target");

        let (mut c, mut shell, hits) = make();
        let p = [direct_r.x + 12.0, direct_r.y + 22.0];
        let far = [direct_r.x + 60.0, direct_r.y + 22.0];
        let _ = send(&mut c, &mut shell, &hits, src, Down, p, ms(10), true);
        let _ = send(&mut c, &mut shell, &hits, src, Move, far, ms(20), false);
        let _ = send(&mut c, &mut shell, &hits, src, Move, p, ms(30), false);
        let u = send(&mut c, &mut shell, &hits, src, Up, p, ms(40), false);
        assert!(u.surfaces_dismissed.is_empty(), "{name} direct drag past slop and back never dismisses");
        assert_eq!(u.intents_vec(), vec![Msg::DragUp(Target::Direct)]);

        let p = [drag_r.x + 12.0, drag_r.y + 22.0];
        let far = [drag_r.x + 60.0, drag_r.y + 22.0];
        let _ = send(&mut c, &mut shell, &hits, src, Down, p, ms(100), true);
        let _ = send(&mut c, &mut shell, &hits, src, Move, far, ms(110), false);
        let _ = send(&mut c, &mut shell, &hits, src, Move, p, ms(120), false);
        let u = send(&mut c, &mut shell, &hits, src, Up, p, ms(130), false);
        assert!(u.surfaces_dismissed.is_empty(), "{name} gesture drag past slop and back never dismisses");
        assert_eq!(u.intents_vec(), vec![Msg::DragUp(Target::Draggable)]);

        let (mut c, mut shell, hits) = make();
        let p = center(hold_r);
        let _ = send(&mut c, &mut shell, &hits, src, Down, p, ms(10), true);
        let theme = DefaultTheme::dark();
        let tip_style = theme.tooltip_style(DefaultClass, SurfaceTone::Opaque);
        let tick = dispatch_timers(&mut c, &mut shell, ms(10) + LONG_PRESS_NS, &tip_style, |s| s.binding);
        assert!(tick.general.surfaces_dismissed.is_empty());
        assert_eq!(tick.gestures.len(), 1);
        assert_eq!(tick.gestures[0].0, src);
        assert!(tick.gestures[0].1.surfaces_dismissed.is_empty());
        assert_eq!(tick.gestures[0].1.intents_vec(), vec![Msg::LongPress(Target::HoldDrag)], "{name} hold lifts");
        let _ = send(&mut c, &mut shell, &hits, src, Move, [p[0] + 30.0, p[1]], ms(20) + LONG_PRESS_NS, false);
        let u = send(&mut c, &mut shell, &hits, src, Up, [p[0] + 30.0, p[1]], ms(30) + LONG_PRESS_NS, false);
        assert!(u.surfaces_dismissed.is_empty(), "{name} hold then drag never dismisses");
        assert_eq!(u.intents_vec(), vec![Msg::HoldDragUp(Target::HoldDrag)]);

        let (mut c, mut shell, hits) = make();
        let p = center(direct_r);
        let _ = send(&mut c, &mut shell, &hits, src, Down, p, ms(10), true);
        let can = send(&mut c, &mut shell, &hits, src, Cancel, p, ms(20), false);
        assert!(can.surfaces_dismissed.is_empty(), "{name} cancelled contact never dismisses");
        let _ = send(&mut c, &mut shell, &hits, src, Down, p, ms(50), false);
        let ok = send(&mut c, &mut shell, &hits, src, Up, p, ms(70), false);
        assert!(ok.surfaces_dismissed.is_empty() && ok.intents_vec() == vec![Msg::Click(Target::Direct)], "{name} next click works after cancel");
    }

    for (name, src) in [("pen", PointerSource::Pen { tool_id: 7 }), ("finger", PointerSource::Touch { id: 1 })] {
        let (mut c, mut shell, hits) = make();
        let p = center(scroll_item);
        let _ = send(&mut c, &mut shell, &hits, src, Down, p, ms(10), true);
        let _ = send(&mut c, &mut shell, &hits, src, Move, [p[0], p[1] - 40.0], ms(20), false);
        let u = send(&mut c, &mut shell, &hits, src, Up, [p[0], p[1] - 40.0], ms(40), false);
        assert!(u.surfaces_dismissed.is_empty(), "{name} scroll never dismisses");
        assert!(c.get(&0).unwrap().scroll.offset_y() > 0.0, "{name} scroll moved");
    }

    {
        let (mut c, mut shell, hits) = make();
        let mouse = PointerSource::Mouse { button: MouseButton::Primary };
        let p = center(scroll_item);
        let _ = send(&mut c, &mut shell, &hits, mouse, Down, p, ms(10), true);
        let wheel = crate::dispatch::ScrollInput::new(p, [0.0, 40.0], ms(20));
        let w = crate::host::dispatch_wheel(&mut c, &mut shell, &hits, &wheel, &[], |s, _| s.binding);
        assert!(w.surfaces_dismissed.is_empty());
        let offset_y = c.get(&0).unwrap().scroll.offset_y();
        assert!(offset_y > 0.0, "mouse wheel scroll moved");
        let scrolls = [crate::ScrollHitOffset {
            scroll_id: shell.binding.scroll_id,
            viewport_rect: shell.binding.viewport_rect,
            delta_y: -(offset_y - shell.binding.built_offset_y),
            offset_y: Some(offset_y),
            axis: shell.binding.axis,
            coasting: false,
        }];
        let ev = PointerEvent::from_source(mouse, Up, p, vp, ms(30)).with_device_ns(ms(30));
        let u = dispatch_pointer_event(
            &mut c,
            hits.resolve_press(ev.pos, &scrolls, Some(ev.source)),
            &mut shell,
            ev,
            |s, _| s.binding,
        );
        assert!(u.surfaces_dismissed.is_empty(), "scrolled-away item is no longer an activating click");
        assert!(!u.intents_vec().contains(&Msg::Click(Target::ScrollItem)), "mouse wheel scroll must not run scrolled-away control");
    }

    {
        let (mut c, mut shell, hits) = make();
        let mouse = PointerSource::Mouse { button: MouseButton::Primary };
        let pen = PointerSource::Pen { tool_id: 7 };
        let p_mouse = center(direct_r);
        let p_pen = center(drag_r);
        let _ = send(&mut c, &mut shell, &hits, mouse, Down, p_mouse, ms(10), true);
        let _ = send(&mut c, &mut shell, &hits, pen, Down, p_pen, ms(20), true);
        let u_pen = send(&mut c, &mut shell, &hits, pen, Up, p_pen, ms(30), false);
        assert_eq!(u_pen.surfaces_dismissed, dismissed, "pen tap elsewhere dismisses");
        let u_mouse = send(&mut c, &mut shell, &hits, mouse, Up, p_mouse, ms(40), false);
        assert_eq!(u_mouse.surfaces_dismissed, dismissed, "held mouse click still dismisses after pen press elsewhere");
        assert_eq!(u_mouse.intents_vec(), vec![Msg::Cancel(Target::Direct)], "held mouse must not emit Click");
    }

    {
        let (mut c, mut shell, hits) = make();
        let pen = PointerSource::Pen { tool_id: 7 };
        let p_pen = center(drag_r);
        let p_scroll = center(scroll_item);
        let _ = send(&mut c, &mut shell, &hits, pen, Down, p_pen, ms(10), true);
        let wheel = crate::dispatch::ScrollInput::new(p_scroll, [0.0, 40.0], ms(20));
        let w = crate::host::dispatch_wheel(&mut c, &mut shell, &hits, &wheel, &[], |s, _| s.binding);
        assert!(w.surfaces_dismissed.is_empty());
        assert!(c.get(&0).unwrap().scroll.offset_y() > 0.0, "mouse wheel scrolled list");
        let u_pen = send(&mut c, &mut shell, &hits, pen, Up, p_pen, ms(30), false);
        assert_eq!(u_pen.surfaces_dismissed, dismissed, "pen tap still dismisses after mouse wheel scroll elsewhere");
        assert!(u_pen.intents_vec().is_empty(), "pen tap must not run control after wheel scroll elsewhere");
    }

    {
        let (mut c, mut shell, hits) = make();
        let mouse = PointerSource::Mouse { button: MouseButton::Primary };
        let key = crate::KeyPress {
            keysym: b'y' as u32,
            utf8: "y".into(),
            modifiers: crate::KeyModifiers::default(),
        };
        let p = center(direct_r);
        let _ = send(&mut c, &mut shell, &hits, mouse, Down, p, ms(10), true);
        let _ = c.route_input(&0, &mut shell.binding, None, Rect::ZERO, ComponentInput::Key(&key, crate::KeyPhase::Down(None)));
        let u = send(&mut c, &mut shell, &hits, mouse, Up, p, ms(30), false);
        assert_eq!(u.surfaces_dismissed, dismissed, "key routed between down and up preserves click dismiss");
        assert_eq!(u.intents_vec(), vec![Msg::Cancel(Target::Direct)], "key between down and up must not let control run");
    }

    let (mut c, mut shell, hits) = make();
    let f1 = PointerSource::Touch { id: 1 };
    let f2 = PointerSource::Touch { id: 2 };
    let p1 = [chord_r.x + 30.0, chord_r.y + 40.0];
    let p2 = [chord_r.x + 90.0, chord_r.y + 40.0];
    let _ = send(&mut c, &mut shell, &hits, f1, Down, p1, ms(10), true);
    let _ = send(&mut c, &mut shell, &hits, f2, Down, p2, ms(20), true);
    let u2 = send(&mut c, &mut shell, &hits, f2, Up, p2, ms(40), false);
    let u1 = send(&mut c, &mut shell, &hits, f1, Up, p1, ms(50), false);
    assert!(u2.surfaces_dismissed.is_empty() && u1.surfaces_dismissed.is_empty(), "second finger joining a gesture never dismisses");

    let (mut c, mut shell, hits) = make();
    let p = center(direct_r);
    let _ = send(&mut c, &mut shell, &hits, f1, Down, p, ms(10), true);
    let _ = send(&mut c, &mut shell, &hits, f2, Down, center(drag_r), ms(20), false);
    let u2 = send(&mut c, &mut shell, &hits, f2, Up, center(drag_r), ms(30), false);
    let u1 = send(&mut c, &mut shell, &hits, f1, Up, p, ms(40), false);
    assert!(u2.surfaces_dismissed.is_empty() && u1.surfaces_dismissed == dismissed, "ignored second finger leaves direct click dismiss armed");
    assert_eq!(u1.intents_vec(), vec![Msg::Cancel(Target::Direct)], "ignored second finger must not let direct control run");

    let (mut c, mut shell, hits) = make();
    let p = center(direct_r);
    let _ = send(&mut c, &mut shell, &hits, f1, Down, p, ms(10), false);
    let _ = send(&mut c, &mut shell, &hits, f2, Down, center(drag_r), ms(20), true);
    let u2 = send(&mut c, &mut shell, &hits, f2, Up, center(drag_r), ms(30), false);
    let u1 = send(&mut c, &mut shell, &hits, f1, Up, p, ms(40), false);
    assert!(u2.surfaces_dismissed.is_empty() && u1.surfaces_dismissed.is_empty(), "second finger while another touch holds capture never hijacks it");
    assert_eq!(u1.intents_vec(), vec![Msg::Click(Target::Direct)]);
}

#[test]
fn paired_control_flag_allows_pen_and_finger_without_cancelling_pending_or_unpaired_veto() {
    use crate::{DragClaim, PalmTouch};
    use PointerPhase::{Cancel, Down, Move, Up};
    let vp = [400.0, 240.0];
    let adj_a = Rect::new(10.0, 10.0, 120.0, 44.0);
    let adj_b = Rect::new(150.0, 10.0, 120.0, 44.0);
    let adj_c = Rect::new(10.0, 70.0, 120.0, 44.0);
    let ms = |v: u64| v * 1_000_000;

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    enum Target { DirectA, ScrubB, DirectC }
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Msg { Down(Target), Up(Target), Cancel(Target) }

    struct PairComp;
    impl Component for PairComp {
        type Key = u8;
        type Target = Target;
        type Msg = Msg;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        fn key(&self) -> u8 { 0 }
        fn gesture_offers(_: &(), target: &Target, _: &PointerEvent, _: Rect) -> crate::LeafOffers {
            match target {
                Target::ScrubB => crate::LeafOffers::gestures(GestureOffers::TAP | GestureOffers::drag(DragClaim::Horizontal)),
                Target::DirectA | Target::DirectC => crate::LeafOffers::NONE,
            }
        }
        fn build(&mut self, _: &mut BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, Self::Target, Self::Key>) {
            out.hit(Rect::new(10.0, 10.0, 120.0, 44.0), Target::DirectA);
            out.hit(Rect::new(150.0, 10.0, 120.0, 44.0), Target::ScrubB);
            out.hit(Rect::new(10.0, 70.0, 120.0, 44.0), Target::DirectC);
        }
        fn handle(&mut self, _: &mut (), hit: Option<&RoutedHit<Target, u8>>, _: Rect, input: ComponentInput<'_, Target, u8>) -> Update<Msg> {
            let Some(target) = hit.map(|h| h.target) else { return Update::ignored() };
            match input {
                ComponentInput::Pointer(ev, _) => match ev.phase {
                    Down => Update::intent(Msg::Down(target)).with_capture(),
                    Move => Update::consumed(),
                    Up => Update::intent(Msg::Up(target)).with_release(),
                    Cancel | PointerPhase::Leave => Update::intent(Msg::Cancel(target)).with_release(),
                },
                _ => Update::ignored(),
            }
        }
    }

    let make = || {
        let mut c = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        c.push(PairComp);
        let mut assembly = crate::SceneAssembly::new(ctk_scene::TransformTree::new(), vp, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        let mut target = assembly.splice_target();
        c.build_scene(&(), vp, 1.0, &mut target);
        let shell = WindowShell::<u8, u8, Target, u8>::new(0, 0, [Target::DirectA; 3], ctk_scene::CornerCurve::SQUIRCLE);
        (c, shell, assembly.hits)
    };
    let send = |c: &mut Components<PairComp>, shell: &mut WindowShell<u8, u8, Target, u8>, hits: &OwnedHits<Target, u8>, src, phase, pos, t, palm| {
        let ev = PointerEvent::from_source(src, phase, pos, vp, t).with_device_ns(t).with_palm(palm);
        let press = hits.resolve_press(ev.pos, &[], Some(ev.source)).with_live_adjustment(true);
        dispatch_pointer_event(c, press, shell, ev, |_, _| ())
    };

    let pen = PointerSource::Pen { tool_id: 7 };
    let t1 = PointerSource::Touch { id: 1 };
    let t2 = PointerSource::Touch { id: 2 };
    let pa = center(adj_a);
    let pb = center(adj_b);
    let pc = center(adj_c);

    {
        let (mut c, mut shell, hits) = make();
        let d_touch = send(&mut c, &mut shell, &hits, t1, Down, pb, ms(10), PalmTouch::NONE);
        assert!(d_touch.intents_vec().is_empty(), "scrub starts pending before slop");
        let d_pen = send(&mut c, &mut shell, &hits, pen, Down, pa, ms(20), PalmTouch::PAIRED_CONTROL);
        assert_eq!(d_pen.intents_vec(), vec![Msg::Down(Target::DirectA)], "paired pen Down starts without cancelling pending scrub");
        let raw_t2 = send(&mut c, &mut shell, &hits, t2, Down, pc, ms(25), PalmTouch::NONE);
        assert!(raw_t2.suppressed, "pen was still registered so unpaired touch is suppressed");
        let m_touch = send(&mut c, &mut shell, &hits, t1, Move, [pb[0] + 24.0, pb[1]], ms(30), PalmTouch::NONE);
        assert!(m_touch.intents_vec().contains(&Msg::Down(Target::ScrubB)), "pending scrub survives and claims on its own press");
        let u_pen = send(&mut c, &mut shell, &hits, pen, Up, pa, ms(40), PalmTouch::NONE);
        assert_eq!(u_pen.intents_vec(), vec![Msg::Up(Target::DirectA)]);
        let u_touch = send(&mut c, &mut shell, &hits, t1, Up, [pb[0] + 24.0, pb[1]], ms(50), PalmTouch::NONE);
        assert_eq!(u_touch.intents_vec(), vec![Msg::Up(Target::ScrubB)]);
    }

    {
        let (mut c, mut shell, hits) = make();
        let d_pen = send(&mut c, &mut shell, &hits, pen, Down, pa, ms(10), PalmTouch::NONE);
        assert_eq!(d_pen.intents_vec(), vec![Msg::Down(Target::DirectA)]);
        let raw_t = send(&mut c, &mut shell, &hits, t1, Down, pc, ms(15), PalmTouch::NONE);
        assert!(raw_t.suppressed, "raw touch without paired_control stays suppressed during pen Down");
        let ignored_pair = send(&mut c, &mut shell, &hits, t2, Down, pc, ms(18), PalmTouch { controls_ignored: true, paired_control: true, ..PalmTouch::NONE });
        assert!(ignored_pair.suppressed, "controls_ignored still vetoes even with paired_control");
        let paired_t = send(&mut c, &mut shell, &hits, PointerSource::Touch { id: 3 }, Down, pc, ms(20), PalmTouch::PAIRED_CONTROL);
        assert_eq!(paired_t.intents_vec(), vec![Msg::Down(Target::DirectC)]);
        let u_t = send(&mut c, &mut shell, &hits, PointerSource::Touch { id: 3 }, Up, pc, ms(30), PalmTouch::NONE);
        let u_p = send(&mut c, &mut shell, &hits, pen, Up, pa, ms(40), PalmTouch::NONE);
        assert_eq!(u_t.intents_vec(), vec![Msg::Up(Target::DirectC)]);
        assert_eq!(u_p.intents_vec(), vec![Msg::Up(Target::DirectA)]);
    }

    {
        let (mut c, mut shell, hits) = make();
        let _ = send(&mut c, &mut shell, &hits, t1, Down, pa, ms(10), PalmTouch::NONE);
        let d_pen = send(&mut c, &mut shell, &hits, pen, Down, pc, ms(20), PalmTouch::NONE);
        assert!(d_pen.intents_vec().contains(&Msg::Cancel(Target::DirectA)), "unpaired pen Down still cancels active touch");
        assert!(d_pen.intents_vec().contains(&Msg::Down(Target::DirectC)));
    }
}

struct PairedRig {
    components: Components<ParentedComponent>,
    shell: WindowShell<u8, u8, ParentedTarget, u8>,
    hits: OwnedHits<ParentedTarget, u8>,
}

impl PairedRig {
    const PEN: PointerSource = PointerSource::Pen { tool_id: 7 };
    const FINGER: PointerSource = PointerSource::Touch { id: 1 };

    fn new() -> Self {
        let mut components = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        components.push(ParentedComponent::default());
        Self {
            components,
            shell: WindowShell::new(250, 251, [ParentedTarget::NoViewChild; 3], ctk_scene::CornerCurve::SQUIRCLE),
            hits: build_parented_hits(&ParentedCtx::new(), true),
        }
    }

    fn send(&mut self, source: PointerSource, phase: PointerPhase, pos: [f32; 2], ms: u64, palm: crate::PalmTouch) -> WindowOutcome<ParentedEvent> {
        let ns = ms * 1_000_000;
        let ev = PointerEvent::from_source(source, phase, pos, [600.0, 400.0], ns).with_device_ns(ns).with_palm(palm);
        let press = self.hits.resolve_press(ev.pos, &[], Some(ev.source)).with_live_adjustment(true);
        dispatch_pointer_event(&mut self.components, press, &mut self.shell, ev, |_, _| ParentedCtx::new())
    }

    fn pen_sets_horizontal_slider(&mut self, [from, to]: [f32; 2], ms: u64) -> Vec<ParentedEvent> {
        let _ = self.send(Self::PEN, PointerPhase::Down, [from, 208.0], ms, crate::PalmTouch::PAIRED_CONTROL);
        let moved = self.send(Self::PEN, PointerPhase::Move, [to, 208.0], ms + 10, crate::PalmTouch::NONE);
        let _ = self.send(Self::PEN, PointerPhase::Up, [to, 208.0], ms + 20, crate::PalmTouch::NONE);
        moved.intents_vec()
    }

    fn list_offset(&self) -> f32 { self.components.get(&0).unwrap().outer_v.offset_y() }
}

#[test]
fn paired_pen_ends_a_resting_finger_on_its_own_field_and_keeps_one_on_another_field() {
    use crate::PalmTouch;
    use ParentedEvent as E;
    use PointerPhase::*;

    for (landing, slides) in [(PalmTouch::NONE, false), (PalmTouch::NONE, true), (PalmTouch::WAIT_FOR_SLOP, true)] {
        for (same_field, rest, slid) in [(true, [25.0, 208.0], [55.0, 208.0]), (false, [190.0, 30.0], [190.0, 60.0])] {
            let case = format!("landing={landing:?} slides={slides} same_field={same_field}");
            let mut rig = PairedRig::new();
            let down = rig.send(PairedRig::FINGER, Down, rest, 10, landing);
            assert!(down.intents_vec().is_empty(), "{case}: the finger rests before its first edit");
            assert!(rig.pen_sets_horizontal_slider([60.0, 90.0], 20).contains(&E::SliderMove(90.0)), "{case}: the pen sets its slider");

            let hovered = rig.components.hovered().cloned();
            let mut edits = Vec::new();
            if slides {
                edits.extend(rig.send(PairedRig::FINGER, Move, slid, 50, PalmTouch::NONE).intents_vec());
            }
            edits.extend(rig.send(PairedRig::FINGER, Up, if slides { slid } else { rest }, 60, PalmTouch::NONE).intents_vec());
            assert_eq!(edits.first(), (!same_field).then_some(&E::SliderDown(rest[0])), "{case}: {edits:?}");
            assert!(!rig.components.has_capture() && !rig.components.has_mounted_contact(), "{case}: nothing stays pressed");
            assert!(!same_field || rig.components.hovered() == hovered.as_ref(), "{case}: an ended finger hovers nothing");
            assert_eq!(rig.list_offset(), 0.0, "{case}: the list stays");
        }
    }
}

#[test]
fn paired_pen_keeps_fingers_that_are_dragging_a_slider() {
    use crate::PalmTouch;
    use ParentedEvent as E;
    use PointerPhase::*;

    for (rest, dragged, further) in [([190.0, 30.0], [190.0, 55.0], [191.0, 60.0]), ([25.0, 208.0], [55.0, 208.0], [57.0, 208.0])] {
        let mut rig = PairedRig::new();
        let _ = rig.send(PairedRig::FINGER, Down, rest, 10, PalmTouch::NONE);
        assert!(rig.send(PairedRig::FINGER, Move, dragged, 20, PalmTouch::NONE).intents_vec().contains(&E::SliderMove(dragged[0])));
        let _ = rig.send(PairedRig::PEN, Down, [80.0, 208.0], 30, PalmTouch::PAIRED_CONTROL);
        assert_eq!(rig.send(PairedRig::FINGER, Move, further, 40, PalmTouch::NONE).intents_vec(), vec![E::SliderMove(further[0])],
            "the finger from {rest:?} drags on beside the pen");
    }
}

#[test]
fn paired_pen_stops_a_list_scroll_that_began_on_a_slider() {
    use crate::{Effect, PalmTouch};
    use PointerPhase::*;

    let mut rig = PairedRig::new();
    let _ = rig.send(PairedRig::FINGER, Down, [60.0, 208.0], 10, PalmTouch::NONE);
    let _ = rig.send(PairedRig::FINGER, Move, [60.0, 178.0], 20, PalmTouch::NONE);
    let scrolled = rig.list_offset();
    assert!((scrolled - 30.0).abs() < 0.5, "the finger scrolls the list: {scrolled}");
    let _ = rig.send(PairedRig::PEN, Down, [190.0, 50.0], 30, PalmTouch::PAIRED_CONTROL);
    let _ = rig.send(PairedRig::FINGER, Move, [60.0, 120.0], 40, PalmTouch::NONE);
    assert_eq!(rig.list_offset(), scrolled, "the list stays under the pen");
    let lifted = rig.send(PairedRig::FINGER, Up, [60.0, 90.0], 50, PalmTouch::NONE);
    assert!(!lifted.ops.iter().any(|op| matches!(op, UpdateOp::Effect(Effect::StartFling(_)))), "lifting the finger starts no fling");
    assert_eq!(rig.list_offset(), scrolled);
}

#[test]
fn unpaired_pen_ends_every_finger() {
    use crate::{PalmTouch, dispatch::ContactLane};
    use PointerPhase::*;

    let mut rig = PairedRig::new();
    let fingers = [(1, [60.0, 208.0]), (2, [190.0, 50.0]), (3, [240.0, 208.0])].map(|(id, pos)| (PointerSource::Touch { id }, pos));
    let _ = rig.send(fingers[0].0, Down, fingers[0].1, 10, PalmTouch::NONE);
    let _ = rig.send(fingers[0].0, Move, [60.0, 178.0], 20, PalmTouch::NONE);
    let _ = rig.send(fingers[1].0, Down, fingers[1].1, 30, PalmTouch::NONE);
    let _ = rig.send(fingers[2].0, Down, fingers[2].1, 40, PalmTouch::WAIT_FOR_SLOP);
    let scrolled = rig.list_offset();
    assert!((scrolled - 30.0).abs() < 0.5, "the first finger scrolls the list: {scrolled}");
    assert!(fingers.iter().all(|&(finger, _)| rig.components.active_press(finger).is_some()), "three fingers are down");

    let _ = rig.send(PairedRig::PEN, Down, [70.0, 260.0], 50, PalmTouch::NONE);
    assert!(!rig.components.has_lane_contact(ContactLane::Touch), "an unpaired pen ends every finger");
    for (finger, pos) in fingers {
        let moved = rig.send(finger, Move, [pos[0] + 30.0, pos[1] - 30.0], 60, PalmTouch::NONE);
        let lifted = rig.send(finger, Up, [pos[0] + 30.0, pos[1] - 30.0], 70, PalmTouch::NONE);
        assert!(moved.intents_vec().is_empty() && lifted.intents_vec().is_empty());
    }
    assert_eq!(rig.list_offset(), scrolled);
}

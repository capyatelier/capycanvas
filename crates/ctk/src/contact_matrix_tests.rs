use ctk_scene::{Rect, ScrollNode, ScrollTree, Size, SyncedScrollOffset, TransformId};

use crate::component::{Component, ComponentInput, Components, GestureOffers};
use crate::dispatch::{
    MouseButton, PalmPolicy, PointerEvent, PointerPhase, PointerSource, button_pointer_update,
};
use crate::hit::{OwnedHits, RoutedHit};
use crate::host::{
    WindowOutcome, WindowShell, dispatch_pointer_event, dispatch_timers, open_menu_popup,
    popup_pointer_click,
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
        _event: &PointerEvent,
        _rect: Rect,
    ) -> Option<GestureOffers> {
        match target {
            MatrixTarget::Tile => Some(GestureOffers::TAP),
            MatrixTarget::ScrollRow => Some(GestureOffers::TAP_YIELDING_DRAGS),
            MatrixTarget::ImmediateDrag => Some(Pickup::Immediate.offers()),
            _ => None,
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
                    let v = self.slider.begin_drag(1, hit_rect, false, 0.5, ev.pos, |f| f);
                    Update::intent(MatrixMsg::SliderMoved((v * 100.0).round() as i32)).with_capture()
                }
                PointerPhase::Move => {
                    if let Some((_, v)) = self.slider.move_drag(ev.pos, |_, _, f| f) {
                        Update::intent(MatrixMsg::SliderMoved((v * 100.0).round() as i32))
                    } else {
                        Update::consumed()
                    }
                }
                PointerPhase::Up => {
                    let _ = self.slider.end_drag(ev.pos, 0, |_, _, f| f);
                    Update::intent(MatrixMsg::SliderFinished)
                }
                PointerPhase::Cancel | PointerPhase::Leave => {
                    self.slider.cancel_drag();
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
    shell: WindowShell<u8, u8, u8, MatrixTarget, MatrixOwner>,
    hits: OwnedHits<MatrixTarget, MatrixOwner>,
    viewport: [f32; 2],
    theme: DefaultTheme,
    events: Vec<MatrixMsg>,
    menu_clicks: Vec<u8>,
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
        let mut components = Components::new();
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
        let mut hits = OwnedHits::new();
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
            [MatrixTarget::WinMin, MatrixTarget::WinMax, MatrixTarget::WinClose],
        );
        shell.popups.set_viewport(Rect::new(0.0, 0.0, 600.0, 400.0));
        Self {
            components,
            shell,
            hits,
            viewport: [600.0, 400.0],
            theme: DefaultTheme::light(),
            events: Vec::new(),
            menu_clicks: Vec::new(),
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
        let out = dispatch_pointer_event(
            &mut self.components,
            &self.hits,
            &mut self.shell,
            &[],
            ev,
            |_, _, _, _, _| false,
            |_, _| MatrixCtx::default(),
        );
        for op in &out.ops {
            if let UpdateOp::Intent(msg) = op {
                self.events.push(*msg);
            }
        }
        out
    }

    fn tick(&mut self, now_ns: u64) -> WindowOutcome<MatrixMsg> {
        let tip_style = self.theme.tooltip_style(DefaultClass, SurfaceTone::Opaque);
        let out = dispatch_timers(&mut self.components, &mut self.shell, now_ns, &tip_style, |_| MatrixCtx::default());
        for op in &out.ops {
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
        let bounds = self.shell.popups.menu_bounds().expect("menu bounds");
        let menu = self.shell.popups.top_menu().expect("menu open");
        let placed = menu.placed_rect(viewport);
        let rect = menu.items[item_index].rect;
        let local = [
            placed.x + rect.x + rect.width * 0.5 - bounds.x,
            placed.y + rect.y + rect.height * 0.5 - bounds.y,
        ];
        let out = popup_pointer_click(
            &mut self.components,
            &mut self.shell,
            local,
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
    policy: PalmPolicy,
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
            policy: PalmPolicy::PenAware,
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
            name: "row 2: pen motion beyond 8px slop suppresses tap",
            modal: false,
            policy: PalmPolicy::PenAware,
            steps: vec![
                Step::Ptr(pen, Down, tab, ms(10)),
                Step::Ptr(pen, Move, [tab[0] + 12.0, tab[1]], ms(20)),
                Step::Ptr(pen, Up, [tab[0] + 12.0, tab[1]], ms(30)),
            ],
            expected_events: &[],
            expected_menu_clicks: &[],
            expect_menu_open: false,
            expect_capture_after: false,
        },
        MatrixRow {
            name: "row 3: pen long press opens context and suppresses release click",
            modal: false,
            policy: PalmPolicy::PenAware,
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
            policy: PalmPolicy::PenAware,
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
            policy: PalmPolicy::PenAware,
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
            policy: PalmPolicy::PenAware,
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
            policy: PalmPolicy::PenAware,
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
            policy: PalmPolicy::PenAware,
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
            policy: PalmPolicy::PenAware,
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
            policy: PalmPolicy::PenAware,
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
            name: "row 11: touch resting on scroll area then pen taps tab",
            modal: false,
            policy: PalmPolicy::PenAware,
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
            policy: PalmPolicy::PenAware,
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
            policy: PalmPolicy::PenAware,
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
            policy: PalmPolicy::PenAware,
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
            policy: PalmPolicy::PenAware,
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
            policy: PalmPolicy::PenAware,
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
            policy: PalmPolicy::PenAware,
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
            policy: PalmPolicy::PenAware,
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
            policy: PalmPolicy::PenAware,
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
            policy: PalmPolicy::PenAware,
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
            policy: PalmPolicy::PenAware,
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
            policy: PalmPolicy::PenAware,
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
            policy: PalmPolicy::PenAware,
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
        MatrixRow {
            name: "policy disabled: touch and pen lanes remain independent without cancelling touch",
            modal: false,
            policy: PalmPolicy::Disabled,
            steps: vec![
                Step::Ptr(touch1, Down, tile, ms(10)),
                Step::Ptr(pen, Down, tab, ms(25)),
                Step::Ptr(pen, Up, tab, ms(40)),
                Step::Ptr(touch1, Up, tile, ms(60)),
            ],
            expected_events: &[TabClicked, TileClicked],
            expected_menu_clicks: &[],
            expect_menu_open: false,
            expect_capture_after: false,
        },
    ];

    for row in rows {
        let mut rig = MatrixRig::new(row.modal);
        rig.components.set_contact_policy(row.policy);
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

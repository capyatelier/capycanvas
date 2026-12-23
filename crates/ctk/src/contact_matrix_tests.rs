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
    ) -> crate::LeafOffers {
        match target {
            MatrixTarget::Tile => GestureOffers::TAP.into(),
            MatrixTarget::ScrollRow => GestureOffers::TAP_YIELDING_DRAGS.into(),
            MatrixTarget::ImmediateDrag => Pickup::Immediate.offers().into(),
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
    shell: WindowShell<u8, u8, MatrixTarget, MatrixOwner>,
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
}

struct ParentedComponent {
    outer_v: ScrollView,
    inner_h: ScrollView,
    inner_v: ScrollView,
    fitting_v: ScrollView,
    eager_downs: usize,
}

impl Default for ParentedComponent {
    fn default() -> Self {
        Self {
            outer_v: ScrollView::new(ScrollAreaKey(10)),
            inner_h: ScrollView::new(ScrollAreaKey(11)),
            inner_v: ScrollView::new(ScrollAreaKey(12)),
            fitting_v: ScrollView::new(ScrollAreaKey(13)),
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
            _ => None,
        }
    }

    fn scroll_view<'a, 'b>(&'a mut self, _ctx: &'a mut Self::EventCtx<'b>, target: &Self::Target) -> Option<&'a mut ScrollView> {
        match target {
            ParentedTarget::OuterV => Some(&mut self.outer_v),
            ParentedTarget::InnerH => Some(&mut self.inner_h),
            ParentedTarget::InnerV => Some(&mut self.inner_v),
            ParentedTarget::FittingV => Some(&mut self.fitting_v),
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
    hits.splice_entries(&entries, &[], |p| p, [0.0, 0.0], ctk_scene::ScrollOffset::default(), |_| 0);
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
            let (tick_upd, _) = c.tick_gesture(&mut ctx, due);
            collect(tick_upd, &mut events);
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
    hits.splice_entries(&entries, &[], |p| p, [0.0, 0.0], ctk_scene::ScrollOffset::default(), |_| 0);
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
    hits.splice_entries(&entries, &[], |p| p, [0.0, 0.0], ctk_scene::ScrollOffset::default(), |_| 0);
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
    hits.splice_entries(&entries, &[], |p| p, [0.0, 0.0], ctk_scene::ScrollOffset::default(), |_| 0);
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
            let (upd, _) = c.tick_gesture(&mut ctx, due);
            for op in upd.ops { if let UpdateOp::Intent(e) = op { evs.push(e); } }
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
        PALM_ZONE_SHORT_SIDE_FRACTION, PEN_RECENT_NS, PEN_TILT_HAND_THRESHOLD_RAD, PalmGeometry,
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
    right.observe_pen_hover(pen_pos, Some([0.0, 0.0]), 10);
    for deg in [270.0, 275.0, 315.0, 0.0, 29.5] {
        assert!(right.in_palm_zone(at_angle(deg, 100.0), geom), "right hand {deg}° inside");
    }
    for deg in [265.0, 180.0, 90.0, 35.0] {
        assert!(!right.in_palm_zone(at_angle(deg, 100.0), geom), "right hand {deg}° outside");
    }
    assert!(!right.in_palm_zone(at_angle(315.0, expected_r + 1.0), geom), "beyond radius outside");

    let mut left = ContactArbiter::new(PalmPolicy { drawing_hand: DrawingHand::Left, ignore_fingers_on_controls: false });
    left.observe_pen_hover(pen_pos, Some([0.35, 0.0]), 10);
    for deg in [100.5, 180.0, 225.0, 270.0] {
        assert!(left.in_palm_zone(at_angle(deg, 100.0), geom), "left hand {deg}° inside");
    }
    for deg in [95.0, 0.0, 315.0, 275.0] {
        assert!(!left.in_palm_zone(at_angle(deg, 100.0), geom), "left hand {deg}° outside");
    }

    let mut auto = ContactArbiter::default();
    auto.observe_pen_hover(pen_pos, Some([PEN_TILT_HAND_THRESHOLD_RAD + 0.05, 0.0]), 10);
    assert!(auto.in_palm_zone(at_angle(315.0, 100.0), geom));
    assert!(auto.in_palm_zone(at_angle(0.0, 100.0), geom));
    assert!(!auto.in_palm_zone(at_angle(225.0, 100.0), geom));

    auto.on_pen_event(7, PointerPhase::Up, Some(pen_pos), Some([0.0, 0.0]), 15);
    assert!(auto.in_palm_zone(at_angle(0.0, 100.0), geom), "auto keeps side through grace");

    auto.observe_pen_hover(pen_pos, Some([-(PEN_TILT_HAND_THRESHOLD_RAD + 0.05), 0.0]), 20);
    assert!(auto.in_palm_zone(at_angle(225.0, 100.0), geom));
    assert!(auto.in_palm_zone(at_angle(180.0, 100.0), geom));
    assert!(!auto.in_palm_zone(at_angle(315.0, 100.0), geom));

    auto.observe_pen_hover(pen_pos, Some([PEN_TILT_HAND_THRESHOLD_RAD * 0.5, 0.4]), 30);
    for deg in [210.5, 225.0, 270.0, 315.0, 329.5] {
        assert!(auto.in_palm_zone(at_angle(deg, 100.0), geom), "unknown hand inside at {deg}°");
    }
    for deg in [0.0, 90.0, 180.0, 205.0, 335.0] {
        assert!(!auto.in_palm_zone(at_angle(deg, 100.0), geom), "unknown hand outside at {deg}°");
    }

    auto.observe_pen_hover(pen_pos, Some([0.0, 0.0]), 40);
    assert!(auto.in_palm_zone(at_angle(270.0, 100.0), geom));
    assert!(!auto.in_palm_zone(at_angle(180.0, 100.0), geom), "left Size slider stays free when hand is unknown");

    let mut controls = ContactArbiter::new(PalmPolicy { drawing_hand: DrawingHand::Auto, ignore_fingers_on_controls: true });
    assert_eq!(controls.admit_touch(1, PointerPhase::Down, Some([50.0, 50.0]), 10, geom, TouchRisk::Standard), TouchDecision::Allow);
    let _ = controls.admit_touch(1, PointerPhase::Up, Some([50.0, 50.0]), 20, geom, TouchRisk::Standard);
    controls.set_pen_seen(true);
    assert_eq!(controls.admit_touch(2, PointerPhase::Down, Some([50.0, 50.0]), 30, geom, TouchRisk::Standard), TouchDecision::Suppress);
    assert_eq!(controls.admit_touch(3, PointerPhase::Down, Some([50.0, 50.0]), 30, geom, TouchRisk::AlwaysAllowFinger), TouchDecision::Allow);
    let _ = controls.admit_touch(2, PointerPhase::Up, Some([50.0, 50.0]), 40, geom, TouchRisk::Standard);
    let _ = controls.admit_touch(3, PointerPhase::Up, Some([50.0, 50.0]), 40, geom, TouchRisk::AlwaysAllowFinger);
    assert!(!controls.pen_recent(40 + PEN_RECENT_NS));
}

#[test]
fn palm_zone_exact_ten_degree_tilt_and_contact_lift_grace() {
    use crate::{ContactArbiter, PEN_RECENT_NS, PEN_TILT_HAND_THRESHOLD_RAD, PalmGeometry};

    let pen_pos = [600.0, 450.0];
    let geom = PalmGeometry::new([1200.0, 900.0], None);
    let at_angle = |deg: f32, dist: f32| -> [f32; 2] {
        let rad = deg.to_radians();
        [pen_pos[0] + dist * rad.cos(), pen_pos[1] - dist * rad.sin()]
    };
    let ms = 1_000_000u64;

    let mut exact = ContactArbiter::default();
    exact.observe_pen_hover(pen_pos, Some([10.0_f32.to_radians(), 0.0]), 10 * ms);
    assert!(!exact.in_palm_zone(at_angle(0.0, 100.0), geom), "independent 10 deg tilt must remain unknown");
    assert!(exact.in_palm_zone(at_angle(225.0, 100.0), geom), "independent 10 deg tilt stays in unknown sector");

    let mut tilted = ContactArbiter::default();
    tilted.observe_pen_hover(pen_pos, Some([10.5_f32.to_radians(), 0.0]), 20 * ms);
    assert!(tilted.in_palm_zone(at_angle(0.0, 100.0), geom), "independent 10.5 deg tilt must resolve Right hand");
    assert!(!tilted.in_palm_zone(at_angle(225.0, 100.0), geom), "Right hand excludes 225 deg");
    assert!((PEN_TILT_HAND_THRESHOLD_RAD - 10.0_f32.to_radians()).abs() < 1e-6);

    let mut stroke = ContactArbiter::default();
    stroke.on_pen_event(7, PointerPhase::Down, Some(pen_pos), Some([PEN_TILT_HAND_THRESHOLD_RAD + 0.05, 0.0]), 100 * ms);
    stroke.on_pen_event(7, PointerPhase::Move, Some(pen_pos), Some([PEN_TILT_HAND_THRESHOLD_RAD + 0.05, 0.0]), 120 * ms);
    stroke.on_pen_event(7, PointerPhase::Up, Some(pen_pos), Some([0.0, 0.0]), 150 * ms);
    assert!(stroke.pen_recent(150 * ms + 500 * ms));
    assert!(stroke.in_palm_zone(at_angle(0.0, 100.0), geom), "Right hand from Down/Move survives zero-tilt Up through grace");
    assert!(!stroke.in_palm_zone(at_angle(225.0, 100.0), geom), "Left-down 225 deg stays outside Right sector during grace");
    assert!(!stroke.pen_recent(150 * ms + PEN_RECENT_NS));
}

#[test]
fn mid_gesture_hover_during_move_does_not_guard_later_release() {
    use crate::{PalmTouch, TouchRisk};

    let ms = 1_000_000u64;
    let vp = [1200.0, 900.0];
    let mut comps = crate::Components::<ParentedComponent>::new(ctk_scene::CornerCurve::SQUIRCLE);
    let f = PointerSource::Touch { id: 1 };
    let ev = |phase, pos, t, recent| PointerEvent::from_source(f, phase, pos, vp, t).with_palm(PalmTouch { pen_recent: recent, controls_ignored: false });
    let _ = comps.admit_pointer(&ev(PointerPhase::Down, [100.0, 100.0], 10 * ms, false), TouchRisk::Standard);
    let mv = ev(PointerPhase::Move, [140.0, 100.0], 60 * ms, true);
    let _ = comps.admit_pointer(&mv, TouchRisk::Standard);
    let up = ev(PointerPhase::Up, [180.0, 100.0], 1_300 * ms, false);
    assert!(!comps.touch_is_palm_guarded(&up), "mid-gesture hover during Move must not poison release after grace");
}

#[test]
fn resting_palm_during_grace_keeps_protection_across_overlapping_ids_without_renewing_grace() {
    use crate::{ContactArbiter, DrawingHand, PEN_RECENT_NS, PalmGeometry, TouchDecision, TouchRisk};

    let ms = 1_000_000u64;
    let pen_pos = [600.0, 450.0];
    let in_zone = [680.0, 520.0];
    let outside = [200.0, 200.0];
    let geom = PalmGeometry::new([1200.0, 900.0], None);

    let mut a = ContactArbiter::new(PalmPolicy { drawing_hand: DrawingHand::Right, ignore_fingers_on_controls: false });
    a.on_pen_event(7, PointerPhase::Down, Some(pen_pos), Some([0.35, 0.0]), 100 * ms);
    a.on_pen_event(7, PointerPhase::Up, Some(pen_pos), Some([0.35, 0.0]), 200 * ms);
    assert_eq!(a.pen_recent_until_ns(), 200 * ms + PEN_RECENT_NS);

    assert_eq!(a.admit_touch(1, PointerPhase::Down, Some(in_zone), 700 * ms, geom, TouchRisk::Standard), TouchDecision::Suppress);
    assert_eq!(a.pen_recent_until_ns(), u64::MAX, "in-zone palm landing during grace must hold recency while resting");

    assert_eq!(a.admit_touch(2, PointerPhase::Down, Some(in_zone), 1_700 * ms, geom, TouchRisk::Standard), TouchDecision::Suppress,
        "palm shifting to new overlapping ID at 1.5 s after pen lift must stay suppressed while first contact rests");
    assert_eq!(a.admit_touch(1, PointerPhase::Up, Some(in_zone), 1_800 * ms, geom, TouchRisk::Standard), TouchDecision::Suppress);
    assert_eq!(a.pen_recent_until_ns(), u64::MAX, "second overlapping resting contact must keep holding recency");
    assert_eq!(a.admit_touch(3, PointerPhase::Down, Some(in_zone), 2_100 * ms, geom, TouchRisk::Standard), TouchDecision::Suppress);

    assert_eq!(a.admit_touch(2, PointerPhase::Up, Some(in_zone), 2_200 * ms, geom, TouchRisk::Standard), TouchDecision::Suppress);
    assert_eq!(a.admit_touch(3, PointerPhase::Cancel, Some(in_zone), 2_250 * ms, geom, TouchRisk::Standard), TouchDecision::Suppress);
    assert_eq!(a.pen_recent_until_ns(), 200 * ms + PEN_RECENT_NS,
        "lifting grace-resting contacts must never advance last_pen_ns");
    assert!(!a.pen_recent(2_300 * ms));
    assert_eq!(a.admit_touch(4, PointerPhase::Down, Some(in_zone), 2_300 * ms, geom, TouchRisk::Standard), TouchDecision::Allow);
    let _ = a.admit_touch(4, PointerPhase::Up, Some(in_zone), 2_320 * ms, geom, TouchRisk::Standard);

    a.on_pen_event(7, PointerPhase::Down, Some(pen_pos), Some([0.35, 0.0]), 10_000 * ms);
    a.on_pen_event(7, PointerPhase::Up, Some(pen_pos), Some([0.35, 0.0]), 10_100 * ms);
    for (idx, t) in [(10, 10_400), (11, 10_700), (12, 11_000)] {
        assert_eq!(a.admit_touch(idx, PointerPhase::Down, Some(in_zone), t * ms, geom, TouchRisk::Standard), TouchDecision::Suppress);
        assert_eq!(a.admit_touch(idx, PointerPhase::Up, Some(in_zone), (t + 40) * ms, geom, TouchRisk::Standard), TouchDecision::Suppress);
    }
    assert_eq!(a.pen_recent_until_ns(), 10_100 * ms + PEN_RECENT_NS);
    assert_eq!(a.admit_touch(13, PointerPhase::Down, Some(in_zone), 11_150 * ms, geom, TouchRisk::Standard), TouchDecision::Allow,
        "rejected tap stream during grace must not renew grace or lock painter out");
    let _ = a.admit_touch(13, PointerPhase::Up, Some(in_zone), 11_170 * ms, geom, TouchRisk::Standard);

    a.on_pen_event(7, PointerPhase::Down, Some(pen_pos), Some([0.35, 0.0]), 20_000 * ms);
    assert_eq!(a.admit_touch(20, PointerPhase::Down, Some(outside), 20_050 * ms, geom, TouchRisk::Standard), TouchDecision::Suppress);
    a.on_pen_event(7, PointerPhase::Up, Some(pen_pos), Some([0.35, 0.0]), 20_100 * ms);
    assert_eq!(a.pen_recent_until_ns(), 20_100 * ms + PEN_RECENT_NS,
        "outside-zone contact suppressed only because pen was down must not anchor or hold recency");
    assert_eq!(a.admit_touch(21, PointerPhase::Down, Some(in_zone), 21_200 * ms, geom, TouchRisk::Standard), TouchDecision::Allow);
    let _ = a.admit_touch(20, PointerPhase::Up, Some(outside), 21_250 * ms, geom, TouchRisk::Standard);
    let _ = a.admit_touch(21, PointerPhase::Up, Some(in_zone), 21_260 * ms, geom, TouchRisk::Standard);

    let mut controls = ContactArbiter::new(PalmPolicy { drawing_hand: DrawingHand::Right, ignore_fingers_on_controls: true });
    controls.on_pen_event(7, PointerPhase::Down, Some(pen_pos), Some([0.35, 0.0]), 30_000 * ms);
    controls.on_pen_event(7, PointerPhase::Up, Some(pen_pos), Some([0.35, 0.0]), 30_100 * ms);
    assert_eq!(controls.admit_touch(30, PointerPhase::Down, Some(outside), 30_500 * ms, geom, TouchRisk::Standard), TouchDecision::Suppress);
    assert_eq!(controls.pen_recent_until_ns(), 30_100 * ms + PEN_RECENT_NS,
        "contact suppressed solely by controls_ignored must not anchor or hold recency");
    assert!(!controls.pen_recent(31_200 * ms));

    a.observe_pen_hover(pen_pos, Some([0.35, 0.0]), 40_000 * ms);
    assert_eq!(a.admit_touch(40, PointerPhase::Down, Some(in_zone), 40_050 * ms, geom, TouchRisk::Standard), TouchDecision::Suppress);
    a.end_pen_hover(40_100 * ms);
    assert_eq!(a.pen_recent_until_ns(), u64::MAX);
    assert_eq!(a.admit_touch(40, PointerPhase::Up, Some(in_zone), 42_000 * ms, geom, TouchRisk::Standard), TouchDecision::Suppress);
    assert_eq!(a.pen_recent_until_ns(), 42_000 * ms + PEN_RECENT_NS,
        "anchor detected during live hover must start 1 s grace on release");
    assert!(a.pen_recent(42_900 * ms));
    assert!(!a.pen_recent(43_050 * ms));
}

#[test]
fn pen_arrival_classifier_anchors_in_zone_preserves_outside_on_hover_and_keeps_view_on_down() {
    use crate::{ContactArbiter, DrawingHand, PEN_RECENT_NS, PalmGeometry, PenTouchAction, TouchDecision, TouchRisk};

    let ms = 1_000_000u64;
    let geom = PalmGeometry::new([1200.0, 900.0], None);

    let mut right = ContactArbiter::new(PalmPolicy { drawing_hand: DrawingHand::Right, ignore_fingers_on_controls: false });
    assert_eq!(right.admit_touch(1, PointerPhase::Down, Some([680.0, 500.0]), 10 * ms, geom, TouchRisk::Standard), TouchDecision::Allow);
    assert_eq!(right.admit_touch(2, PointerPhase::Down, Some([350.0, 300.0]), 12 * ms, geom, TouchRisk::Standard), TouchDecision::Allow);
    let hover = right.observe_pen_hover_with_touches([600.0, 450.0], Some([0.35, 0.0]), 20 * ms, geom, &[(1, [680.0, 500.0]), (2, [350.0, 300.0])]);
    assert_eq!(hover, vec![(1, PenTouchAction::Cancel), (2, PenTouchAction::Continue)]);
    assert!(right.is_touch_suppressed(1) && !right.is_touch_suppressed(2));

    let hover_move = right.observe_pen_hover_with_touches([300.0, 260.0], Some([0.35, 0.0]), 30 * ms, geom, &[(2, [350.0, 300.0])]);
    assert!(hover_move.is_empty());

    right.end_pen_hover(40 * ms);
    assert_eq!(right.pen_recent_until_ns(), u64::MAX, "retrospectively anchored palm must hold recency after hover exit");
    let reentry = right.observe_pen_hover_with_touches([280.0, 260.0], Some([0.35, 0.0]), 100 * ms, geom, &[(2, [350.0, 300.0])]);
    assert_eq!(reentry, vec![(2, PenTouchAction::Cancel)], "hover re-entry during grace/anchor must re-evaluate at new pose");
    assert_eq!(right.admit_touch(1, PointerPhase::Up, Some([680.0, 500.0]), 200 * ms, geom, TouchRisk::Standard), TouchDecision::Suppress);
    assert_eq!(right.admit_touch(2, PointerPhase::Up, Some([350.0, 300.0]), 250 * ms, geom, TouchRisk::Standard), TouchDecision::Suppress);
    right.end_pen_hover(260 * ms);
    assert_eq!(right.pen_recent_until_ns(), 260 * ms + PEN_RECENT_NS);

    let mut down = ContactArbiter::new(PalmPolicy { drawing_hand: DrawingHand::Right, ignore_fingers_on_controls: false });
    assert_eq!(down.admit_touch(10, PointerPhase::Down, Some([680.0, 500.0]), 10 * ms, geom, TouchRisk::Standard), TouchDecision::Allow);
    assert_eq!(down.admit_touch(11, PointerPhase::Down, Some([200.0, 200.0]), 12 * ms, geom, TouchRisk::Standard), TouchDecision::Allow);
    let actions = down.on_pen_down(7, [600.0, 450.0], Some([0.35, 0.0]), 20 * ms, geom, &[(10, [680.0, 500.0]), (11, [200.0, 200.0])]);
    assert_eq!(actions, vec![(10, PenTouchAction::Cancel), (11, PenTouchAction::CancelKeepView)]);
    down.on_pen_event(7, PointerPhase::Up, Some([600.0, 450.0]), Some([0.35, 0.0]), 40 * ms);
    assert_eq!(down.pen_recent_until_ns(), u64::MAX, "in-zone Down contact is anchored");
    assert_eq!(down.admit_touch(10, PointerPhase::Up, Some([680.0, 500.0]), 50 * ms, geom, TouchRisk::Standard), TouchDecision::Suppress);
    assert_eq!(down.pen_recent_until_ns(), 50 * ms + PEN_RECENT_NS, "outside CancelKeepView contact must not anchor");

    let mut left = ContactArbiter::new(PalmPolicy { drawing_hand: DrawingHand::Left, ignore_fingers_on_controls: false });
    let left_actions = left.on_pen_down(7, [600.0, 450.0], Some([-0.35, 0.0]), 20 * ms, geom, &[(20, [520.0, 500.0]), (21, [680.0, 500.0])]);
    assert_eq!(left_actions, vec![(20, PenTouchAction::Cancel), (21, PenTouchAction::CancelKeepView)]);

    let mut unknown = ContactArbiter::new(PalmPolicy { drawing_hand: DrawingHand::Auto, ignore_fingers_on_controls: false });
    let unknown_actions = unknown.on_pen_down(7, [600.0, 450.0], Some([0.0, 0.0]), 20 * ms, geom, &[(30, [600.0, 540.0]), (31, [600.0, 320.0])]);
    assert_eq!(unknown_actions, vec![(30, PenTouchAction::Cancel), (31, PenTouchAction::CancelKeepView)]);
}

#[test]
fn focus_loss_end_live_pens_preserves_anchor_and_grace_rester_across_regain() {
    use crate::{ContactArbiter, DrawingHand, PEN_RECENT_NS, PalmGeometry, PenTouchAction, TouchDecision, TouchRisk};

    let ms = 1_000_000u64;
    let pen_pos = [600.0, 450.0];
    let in_zone = [680.0, 500.0];
    let geom = PalmGeometry::new([1200.0, 900.0], None);

    let mut anchor = ContactArbiter::new(PalmPolicy { drawing_hand: DrawingHand::Right, ignore_fingers_on_controls: false });
    assert_eq!(anchor.admit_touch(1, PointerPhase::Down, Some(in_zone), 10 * ms, geom, TouchRisk::Standard), TouchDecision::Allow);
    assert_eq!(anchor.observe_pen_hover_with_touches(pen_pos, Some([0.35, 0.0]), 20 * ms, geom, &[(1, in_zone)]), vec![(1, PenTouchAction::Cancel)]);
    anchor.end_pen_hover(30 * ms);
    anchor.end_live_pens(100 * ms);
    assert_eq!(anchor.pen_recent_until_ns(), u64::MAX, "focus loss must keep held anchor protection and pose");
    assert_eq!(anchor.admit_touch(2, PointerPhase::Down, Some(in_zone), 1_500 * ms, geom, TouchRisk::Standard), TouchDecision::Suppress,
        "after focus loss and regain while anchor A rests past 1 s, in-zone B must stay blocked");
    assert_eq!(anchor.admit_touch(2, PointerPhase::Up, Some(in_zone), 1_550 * ms, geom, TouchRisk::Standard), TouchDecision::Suppress);
    assert_eq!(anchor.admit_touch(1, PointerPhase::Up, Some(in_zone), 1_600 * ms, geom, TouchRisk::Standard), TouchDecision::Suppress);
    assert_eq!(anchor.pen_recent_until_ns(), 1_600 * ms + PEN_RECENT_NS, "anchor A release must start a fresh 1 s grace");
    assert_eq!(anchor.admit_touch(3, PointerPhase::Down, Some(in_zone), 2_100 * ms, geom, TouchRisk::Standard), TouchDecision::Suppress);
    let _ = anchor.admit_touch(3, PointerPhase::Up, Some(in_zone), 2_120 * ms, geom, TouchRisk::Standard);
    assert_eq!(anchor.admit_touch(4, PointerPhase::Down, Some(in_zone), 2_700 * ms, geom, TouchRisk::Standard), TouchDecision::Allow);

    let mut rester = ContactArbiter::new(PalmPolicy { drawing_hand: DrawingHand::Right, ignore_fingers_on_controls: false });
    rester.on_pen_event(7, PointerPhase::Down, Some(pen_pos), Some([0.35, 0.0]), 100 * ms);
    rester.on_pen_event(7, PointerPhase::Up, Some(pen_pos), Some([0.35, 0.0]), 200 * ms);
    assert_eq!(rester.admit_touch(10, PointerPhase::Down, Some(in_zone), 500 * ms, geom, TouchRisk::Standard), TouchDecision::Suppress);
    rester.end_live_pens(700 * ms);
    assert_eq!(rester.pen_recent_until_ns(), u64::MAX, "focus loss must keep held grace-rester protection and pose");
    assert_eq!(rester.admit_touch(11, PointerPhase::Down, Some(in_zone), 1_500 * ms, geom, TouchRisk::Standard), TouchDecision::Suppress,
        "after focus loss and regain while grace rester A rests past original grace, in-zone B must stay blocked");
    assert_eq!(rester.admit_touch(11, PointerPhase::Up, Some(in_zone), 1_550 * ms, geom, TouchRisk::Standard), TouchDecision::Suppress);
    assert_eq!(rester.admit_touch(10, PointerPhase::Up, Some(in_zone), 1_600 * ms, geom, TouchRisk::Standard), TouchDecision::Suppress);
    assert_eq!(rester.pen_recent_until_ns(), 200 * ms + PEN_RECENT_NS, "grace-rester release must not start a new 1 s grace");
    assert_eq!(rester.admit_touch(12, PointerPhase::Down, Some(in_zone), 1_650 * ms, geom, TouchRisk::Standard), TouchDecision::Allow);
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
        comp.outer_v.on_binding(ctx.outer_v);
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
        assert_eq!(caught.get(&0).unwrap().outer_v.offset_y(), slop_won.get(&0).unwrap().outer_v.offset_y(),
            "{dev_name}: scroll offset must match slop-won drag");
        assert!(caught.get(&0).unwrap().outer_v.active_drag_state().is_some(),
            "{dev_name}: caught coasting scroll must enter ScrollDragState on first Move");
        assert_eq!(
            caught.get(&0).unwrap().outer_v.active_drag_state(),
            slop_won.get(&0).unwrap().outer_v.active_drag_state(),
            "{dev_name}: ScrollDragState after first Move on coasting scroll must equal slop-won drag",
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

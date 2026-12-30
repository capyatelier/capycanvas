use ctk::{DragClaim, GestureAxis, GestureOffers, PointerSource};

const fn slider_offers(vertical: bool) -> GestureOffers {
    let claim = if vertical { DragClaim::Vertical } else { DragClaim::Horizontal };
    GestureOffers::TAP.with(GestureOffers::adjust(claim))
}

pub const fn slider(source: PointerSource, vertical: bool) -> Option<GestureOffers> {
    GestureOffers::drag_control(source, slider_offers(vertical))
}

pub const fn scrub_slider(source: PointerSource, vertical: bool) -> Option<GestureOffers> {
    GestureOffers::yielding_in_scroll(source, slider_offers(vertical))
}

pub const fn bar_slider(source: PointerSource) -> Option<GestureOffers> {
    GestureOffers::drag_control(source, GestureOffers::TAP.with(GestureOffers::adjust(DragClaim::Both)))
}

pub const fn readout(source: PointerSource, bar: bool) -> Option<GestureOffers> {
    let claim = if bar { DragClaim::Horizontal } else { DragClaim::Vertical };
    GestureOffers::drag_control(source, GestureOffers::TAP.with(GestureOffers::adjust(claim)))
}

pub const fn plot_x(source: PointerSource) -> Option<GestureOffers> {
    GestureOffers::yielding_in_scroll(source, slider_offers(false))
}

pub const fn text_selection(source: PointerSource) -> Option<GestureOffers> {
    GestureOffers::yielding_in_scroll(source, GestureOffers::TAP.with(GestureOffers::drag(DragClaim::Horizontal)))
}

pub const fn button_in_scroll(source: PointerSource) -> Option<GestureOffers> {
    GestureOffers::yielding_in_scroll(source, GestureOffers::TAP)
}

pub const fn sweep_toggle(source: PointerSource) -> Option<GestureOffers> {
    if ctk::allows_hover(source) { Some(GestureOffers::TAP_YIELDING_DRAGS.with(GestureOffers::drag(DragClaim::Vertical))) }
    else { button_in_scroll(source) }
}

pub const fn hold_reorder_row(source: PointerSource, movable: bool, swipe_horizontal: bool) -> GestureOffers {
    if !ctk::allows_drag_scroll(source) {
        return if movable { GestureOffers::TAP.with(GestureOffers::drag(DragClaim::Both)) } else { GestureOffers::TAP };
    }
    let base = if swipe_horizontal {
        GestureOffers::TAP.with(GestureOffers::drag(DragClaim::Horizontal))
    } else {
        GestureOffers::TAP
    };
    if movable { base.with(GestureOffers::HOLD_DRAG) } else { base }
}

pub const fn hold_pickup(source: PointerSource) -> GestureOffers {
    if ctk::allows_drag_scroll(source) {
        GestureOffers::TAP.with(GestureOffers::HOLD_PICKUP)
    } else {
        sheet_grip()
    }
}

pub const fn grab_handle(source: PointerSource) -> GestureOffers {
    if ctk::allows_long_press(source) { sheet_grip().with(GestureOffers::HOLD_DRAG) } else { sheet_grip() }
}

pub const fn sheet_grip() -> GestureOffers {
    GestureOffers::TAP.with(GestureOffers::drag(DragClaim::Both))
}

pub const fn direct_press() -> GestureOffers {
    GestureOffers::drag(DragClaim::Direct)
}

pub const fn phone_sheet_grip() -> GestureOffers {
    direct_press()
}

pub const fn swipe_handle(axis: GestureAxis) -> GestureOffers {
    match axis {
        GestureAxis::Horizontal => GestureOffers::drag(DragClaim::Horizontal),
        GestureAxis::Vertical => GestureOffers::drag(DragClaim::Vertical),
    }
}

pub const fn pull_out() -> GestureOffers {
    GestureOffers::TAP.with(GestureOffers::drag(DragClaim::ExitOrHold))
}

pub const fn caption_axes(horizontal_only: bool) -> GestureOffers {
    GestureOffers::drag(if horizontal_only { DragClaim::Horizontal } else { DragClaim::Both })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ctk::{
        BuildInputs, Component, ComponentInput, Components, PaintCtx, PointerEvent, PointerPhase,
        RoutedHit, SceneAssembly, ScrollAreaKey, ScrollBinding, ScrollSpec, ScrollView,
        StableTransformPool, Update, UpdateOp, WindowShell, dispatch_pointer_event,
    };
    use ctk_scene::{Rect, TransformTree};

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    enum Target {
        Scroll,
        BarTrack,
        BarNumber,
    }

    struct BarInScroll {
        scroll: ScrollView,
        pool: StableTransformPool<u8>,
        binding: Option<ScrollBinding>,
    }

    impl Component for BarInScroll {
        type Key = u8;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ScrollBinding;
        type Target = Target;
        type Msg = (Target, PointerPhase);

        fn key(&self) -> u8 { 0 }

        fn scroll_area(ctx: &Self::EventCtx<'_>, target: &Self::Target) -> Option<ScrollBinding> {
            (*target == Target::Scroll).then_some(*ctx)
        }

        fn scroll_view<'a, 'b>(&'a mut self, _ctx: &'a mut Self::EventCtx<'b>, target: &Self::Target) -> Option<&'a mut ScrollView> {
            (*target == Target::Scroll).then_some(&mut self.scroll)
        }

        fn gesture_offers(_ctx: &Self::EventCtx<'_>, target: &Self::Target, ev: &PointerEvent, _rect: Rect) -> ctk::LeafOffers {
            match target {
                Target::BarTrack => slider(ev.source, false).into(),
                Target::BarNumber => readout(ev.source, true).into(),
                Target::Scroll => ctk::LeafOffers::NONE,
            }
        }

        fn build(&mut self, _ctx: &mut BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, Self::Target, Self::Key>) {
            let vp = Rect::new(0.0, 0.0, 260.0, 120.0);
            let spec = ScrollSpec {
                key: 1u8,
                viewport: vp,
                content_height: 420.0,
                offset_y: self.scroll.offset_y(),
                axis: GestureAxis::Vertical,
            };
            let binding = out.with_scroll(&self.pool, spec, |_, _| Target::Scroll, |out, scope| {
                out.hit(Rect::new(10.0, 20.0, 200.0, 26.0), Target::BarTrack);
                out.hit(Rect::new(160.0, 20.0, 50.0, 26.0), Target::BarNumber);
                ScrollBinding {
                    scroll_id: scope.scroll_id,
                    transform_id: scope.transform,
                    viewport_rect: vp,
                    built_offset_y: scope.offset_y,
                    max_scroll_y: scope.max_scroll_y,
                    axis: GestureAxis::Vertical,
                }
            });
            self.binding = Some(binding);
        }

        fn handle(
            &mut self,
            _ctx: &mut Self::EventCtx<'_>,
            hit: Option<&RoutedHit<Self::Target, Self::Key>>,
            _rect: Rect,
            input: ComponentInput<'_, Self::Target, Self::Key>,
        ) -> Update<Self::Msg> {
            match (hit.map(|h| h.target), input) {
                (Some(t @ (Target::BarTrack | Target::BarNumber)), ComponentInput::Pointer(ev, _)) => match ev.phase {
                    PointerPhase::Down => Update::intent((t, PointerPhase::Down)).with_capture(),
                    PointerPhase::Move => Update::intent((t, PointerPhase::Move)),
                    PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => Update::intent((t, ev.phase)).with_release(),
                },
                _ => Update::ignored(),
            }
        }
    }

    struct TestState {
        binding: ScrollBinding,
        shell: WindowShell<(), (), Target, u8>,
    }

    impl AsMut<WindowShell<(), (), Target, u8>> for TestState {
        fn as_mut(&mut self) -> &mut WindowShell<(), (), Target, u8> { &mut self.shell }
    }

    #[test]
    fn bar_slider_and_number_inside_scrolling_panel_scroll_on_vertical_finger_and_pen_drags() {
        let vp = [260.0, 120.0];
        let drag = |source: PointerSource, start: [f32; 2], delta: [f32; 2]| {
            let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            comps.push(BarInScroll {
                scroll: ScrollView::new(ScrollAreaKey(1)),
                pool: StableTransformPool::new(),
                binding: None,
            });
            let mut assembly = SceneAssembly::new(TransformTree::new(), vp, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
            let mut target = assembly.splice_target();
            comps.build_scene(&(), vp, 1.0, &mut target);
            let binding = comps.iter().next().unwrap().binding.expect("scroll binding");
            let mut state = TestState { binding, shell: WindowShell::new(0, 0, [Target::Scroll; 3], ctk_scene::CornerCurve::SQUIRCLE) };
            let mut msgs = Vec::new();
            let mut send = |phase, pos, t| {
                let ev = PointerEvent::from_source(source, phase, pos, vp, t);
                let press = assembly.hits.resolve_press(ev.pos, &[], Some(ev.source));
                let out = dispatch_pointer_event(
                    &mut comps,
                    press,
                    &mut state,
                    ev,
                    |s, _| s.binding,
                );
                for op in out.ops {
                    if let UpdateOp::Intent(m) = op { msgs.push(m); }
                }
            };
            send(PointerPhase::Down, start, 1_000_000);
            for step in 1..=6 {
                let f = step as f32 / 6.0;
                let p = [start[0] + delta[0] * f, start[1] + delta[1] * f];
                send(PointerPhase::Move, p, 1_000_000 + step * 10_000_000);
            }
            send(PointerPhase::Up, [start[0] + delta[0], start[1] + delta[1]], 90_000_000);
            (comps.iter().next().unwrap().scroll.offset_y(), msgs)
        };

        for (dev, src) in [("finger", PointerSource::Touch { id: 1 }), ("pen", PointerSource::Pen { tool_id: 2 })] {
            for (name, pt) in [("bar track", [60.0, 33.0]), ("bar number", [185.0, 33.0])] {
                let (scrolled, msgs) = drag(src, pt, [0.0, -64.0]);
                assert!(scrolled > 20.0, "{dev} {name}: vertical drag must scroll panel, offset={scrolled}, msgs={msgs:?}");
                assert!(msgs.is_empty(), "{dev} {name}: vertical scroll must not move slider: {msgs:?}");

                let (h_scrolled, h_msgs) = drag(src, pt, [-64.0, 0.0]);
                assert_eq!(h_scrolled, 0.0, "{dev} {name}: horizontal drag must not scroll panel");
                assert!(!h_msgs.is_empty(), "{dev} {name}: horizontal drag must move slider");
            }
        }
    }
}

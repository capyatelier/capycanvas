use ctk::{DragClaim, GestureAxis, GestureOffers, PointerSource};

const fn slider_offers(vertical: bool, paged: bool) -> GestureOffers {
    let claim = if paged {
        DragClaim::Both
    } else if vertical {
        DragClaim::Vertical
    } else {
        DragClaim::Horizontal
    };
    GestureOffers::TAP.with(GestureOffers::drag(claim))
}

pub const fn slider(source: PointerSource, vertical: bool, paged: bool) -> Option<GestureOffers> {
    GestureOffers::drag_control(source, slider_offers(vertical, paged))
}

pub const fn scrub_slider(source: PointerSource, vertical: bool, paged: bool) -> Option<GestureOffers> {
    GestureOffers::yielding_in_scroll(source, slider_offers(vertical, paged))
}

pub const fn readout(source: PointerSource, bar: bool) -> Option<GestureOffers> {
    let claim = if bar { DragClaim::Both } else { DragClaim::Vertical };
    GestureOffers::drag_control(source, GestureOffers::TAP.with(GestureOffers::drag(claim)))
}

pub const fn plot_x(source: PointerSource) -> Option<GestureOffers> {
    GestureOffers::yielding_in_scroll(source, GestureOffers::TAP.with(GestureOffers::drag(DragClaim::Horizontal)))
}

pub const fn text_selection(source: PointerSource) -> Option<GestureOffers> {
    GestureOffers::yielding_in_scroll(source, GestureOffers::TAP.with(GestureOffers::drag(DragClaim::Horizontal)))
}

pub const fn button_in_scroll(source: PointerSource) -> Option<GestureOffers> {
    GestureOffers::yielding_in_scroll(source, GestureOffers::TAP)
}

pub const fn sweep_toggle(source: PointerSource) -> Option<GestureOffers> {
    if ctk::allows_hover(source) { scrub_slider(source, true, false) } else { button_in_scroll(source) }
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

pub const fn sheet_grip() -> GestureOffers {
    GestureOffers::TAP.with(GestureOffers::drag(DragClaim::Both))
}

pub const fn swipe_handle(axis: GestureAxis) -> GestureOffers {
    match axis {
        GestureAxis::Horizontal => GestureOffers::drag(DragClaim::Horizontal),
        GestureAxis::Vertical => GestureOffers::drag(DragClaim::Vertical),
    }
}

pub const fn pull_out() -> GestureOffers {
    GestureOffers::TAP.with(GestureOffers::drag(DragClaim::YieldingScroll))
}

pub const fn caption_axes(horizontal_only: bool) -> GestureOffers {
    GestureOffers::drag(if horizontal_only { DragClaim::Horizontal } else { DragClaim::Both })
}

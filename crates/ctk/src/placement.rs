use ctk_scene::{Rect, Size};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PlacementSide {
    Top,
    #[default]
    Bottom,
    Left,
    Right,
}

impl PlacementSide {
    pub const fn opposite(self) -> Self {
        match self {
            Self::Top => Self::Bottom,
            Self::Bottom => Self::Top,
            Self::Left => Self::Right,
            Self::Right => Self::Left,
        }
    }

    pub const fn is_vertical(self) -> bool {
        matches!(self, Self::Top | Self::Bottom)
    }

    pub const fn is_horizontal(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PlacementAlign {
    #[default]
    Start,
    Center,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlacementRequest {
    pub anchor: Rect,
    pub size: Size,
    pub viewport: Rect,
    pub preferred_side: PlacementSide,
    pub align: PlacementAlign,
    pub gap: f32,
    pub flip: bool,
    pub clamp: bool,
}

impl PlacementRequest {
    pub const fn new(anchor: Rect, size: Size, viewport: Rect) -> Self {
        Self {
            anchor,
            size,
            viewport,
            preferred_side: PlacementSide::Bottom,
            align: PlacementAlign::Start,
            gap: 0.0,
            flip: true,
            clamp: true,
        }
    }

    pub const fn with_side(mut self, side: PlacementSide) -> Self {
        self.preferred_side = side;
        self
    }

    pub const fn with_align(mut self, align: PlacementAlign) -> Self {
        self.align = align;
        self
    }

    pub const fn with_gap(mut self, gap: f32) -> Self {
        self.gap = gap;
        self
    }

    pub const fn with_flip(mut self, flip: bool) -> Self {
        self.flip = flip;
        self
    }

    pub const fn with_clamp(mut self, clamp: bool) -> Self {
        self.clamp = clamp;
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub rect: Rect,
    pub side: PlacementSide,
    pub flipped: bool,
}

pub fn normalize_anchor(anchor: Rect) -> Rect {
    Rect::new(
        anchor.x,
        anchor.y,
        anchor.width.max(1.0),
        anchor.height.max(1.0),
    )
}

pub fn clamp_to_viewport(rect: Rect, viewport: Rect) -> Rect {
    if ![
        rect.x,
        rect.y,
        rect.width,
        rect.height,
        viewport.x,
        viewport.y,
        viewport.width,
        viewport.height,
    ]
    .into_iter()
    .all(f32::is_finite)
    {
        return rect;
    }
    let max_x = (viewport.max_x() - rect.width).max(viewport.x);
    let max_y = (viewport.max_y() - rect.height).max(viewport.y);
    Rect::new(
        rect.x.clamp(viewport.x, max_x),
        rect.y.clamp(viewport.y, max_y),
        rect.width,
        rect.height,
    )
}

fn align_axis(anchor_start: f32, anchor_extent: f32, extent: f32, align: PlacementAlign) -> f32 {
    match align {
        PlacementAlign::Start => anchor_start,
        PlacementAlign::Center => anchor_start + (anchor_extent - extent) * 0.5,
        PlacementAlign::End => anchor_start + anchor_extent - extent,
    }
}

pub fn place_anchored(req: PlacementRequest) -> Placement {
    let w = req.size.width.max(1.0);
    let h = req.size.height.max(1.0);
    let gap = req.gap.max(0.0);
    let anchor = req.anchor;
    let vp = req.viewport;

    let overflows = |side: PlacementSide| match side {
        PlacementSide::Bottom => anchor.max_y() + gap + h > vp.max_y(),
        PlacementSide::Top => anchor.y - gap - h < vp.y,
        PlacementSide::Right => anchor.max_x() + gap + w > vp.max_x(),
        PlacementSide::Left => anchor.x - gap - w < vp.x,
    };
    let fits = |side: PlacementSide| match side {
        PlacementSide::Bottom => anchor.max_y() + gap + h <= vp.max_y(),
        PlacementSide::Top => anchor.y - gap - h >= vp.y,
        PlacementSide::Right => anchor.max_x() + gap + w <= vp.max_x(),
        PlacementSide::Left => anchor.x - gap - w >= vp.x,
    };

    let (side, flipped) =
        if req.flip && overflows(req.preferred_side) && fits(req.preferred_side.opposite()) {
            (req.preferred_side.opposite(), true)
        } else {
            (req.preferred_side, false)
        };

    let (x, y) = match side {
        PlacementSide::Bottom => (
            align_axis(anchor.x, anchor.width, w, req.align),
            anchor.max_y() + gap,
        ),
        PlacementSide::Top => (
            align_axis(anchor.x, anchor.width, w, req.align),
            anchor.y - gap - h,
        ),
        PlacementSide::Right => (
            anchor.max_x() + gap,
            align_axis(anchor.y, anchor.height, h, req.align),
        ),
        PlacementSide::Left => (
            anchor.x - gap - w,
            align_axis(anchor.y, anchor.height, h, req.align),
        ),
    };

    let raw = Rect::new(x, y, w, h);
    let rect = if req.clamp {
        clamp_to_viewport(raw, vp)
    } else {
        raw
    };
    Placement {
        rect,
        side,
        flipped,
    }
}

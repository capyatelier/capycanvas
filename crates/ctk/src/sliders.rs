use ctk_scene::{
    ClipId, ClipNode, ClipTree, Color, DisplayList, DrawCmd, EffectId, Radii, Rect, ScrollId,
    ShapeKind, TextAlign, TextRun, TransformId,
};

use crate::palette::{ResolvedColors, SliderStyle, WidgetStyle};

pub const VIRTUAL_OVERSCAN_ROWS: usize = 3;
pub const MAX_POOLED_VISIBLE_ROWS: usize = 41;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SliderId {
    ToolbarSize(u32),
    ToolbarStrength(u32),
    ToolSetting(&'static str),
    LayerOpacity(u64),
    LayerProperty { layer: u64, key: String },
    ProofNumber(&'static str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ScrollKey(pub u64);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollBinding {
    pub scroll_id: ScrollId,
    pub transform_id: TransformId,
    pub viewport_rect: Rect,
    pub max_scroll_y: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NavigatorOverviewSpec {
    pub overview_rect: Rect,
    pub clip_rect: Rect,
    pub opacity: f32,
    pub outline_linear: [f32; 3],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LabeledSliderLayout {
    pub label_rect: Rect,
    pub readout_rect: Rect,
    pub track_rect: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MenuButtonLayout {
    pub icon_rect: Option<Rect>,
    pub text_rect: Rect,
    pub chevron_rect: Rect,
}

pub fn slider_thumb_offset(track: Rect, vertical: bool, fill: f32) -> [f32; 2] {
    let clamped = fill.clamp(0.0, 1.0);
    if vertical {
        [0.0, -track.height * clamped]
    } else {
        [track.width * clamped, 0.0]
    }
}

pub fn visible_row_range(
    total_rows: usize,
    scroll_y: f32,
    viewport_height: f32,
    row_stride: f32,
    overscan: usize,
) -> (usize, usize) {
    if total_rows == 0 || row_stride <= 0.0 || viewport_height <= 0.0 {
        return (0, 0);
    }
    let first = (scroll_y.max(0.0) / row_stride).floor() as usize;
    let start = first.saturating_sub(overscan).min(total_rows);
    let visible = (viewport_height / row_stride).ceil() as usize + 1;
    let count = (visible + overscan * 2).min(MAX_POOLED_VISIBLE_ROWS);
    let end = (start + count).min(total_rows);
    (start, end)
}

#[allow(clippy::too_many_arguments)]
pub fn paint_labeled_slider(
    list: &mut DisplayList,
    colors: &ResolvedColors,
    style: &SliderStyle,
    label: &str,
    readout: &str,
    fill: f32,
    rect: Rect,
    tx: TransformId,
    thumb_tx: TransformId,
    clip: Option<ClipId>,
    effect: EffectId,
) -> LabeledSliderLayout {
    let fill = fill.clamp(0.0, 1.0);
    let label_h = style.label_height.min(rect.height * 0.48);
    let readout_w = (rect.width * 0.42).clamp(style.readout_min_width, style.readout_max_width);
    let label_w = (rect.width - readout_w - 6.0).max(12.0);
    let label_rect = Rect::new(rect.x, rect.y, label_w, label_h);
    let readout_rect = Rect::new(rect.max_x() - readout_w, rect.y, readout_w, label_h);
    list.push(DrawCmd::TextRun(
        TextRun::new(
            label,
            label_rect,
            style.label_font_size,
            colors.text,
            tx,
            clip,
            effect,
        )
        .with_max_lines(Some(1)),
    ));
    list.push(DrawCmd::TextRun(
        TextRun::new(
            readout,
            readout_rect,
            style.readout_font_size,
            colors.secondary_text,
            tx,
            clip,
            effect,
        )
        .with_align(TextAlign::End)
        .with_max_lines(Some(1)),
    ));

    let track_h = style.track_height;
    let thumb_d = style.thumb_diameter;
    let track_y = rect.y + label_h + ((rect.height - label_h - track_h) * 0.5).max(3.0);
    let track_x = rect.x + thumb_d * 0.5;
    let track_w = (rect.width - thumb_d).max(8.0);
    let track_rect = Rect::new(track_x, track_y, track_w, track_h);

    list.push(DrawCmd::QuadSdf {
        rect: track_rect,
        radii: Radii::uniform(track_h * 0.5),
        shape: ShapeKind::Squircle,
        fill: colors.control_fill,
        border_color: colors.border,
        border_width: style.border_thin,
        transform: tx,
        clip,
        effect,
    });

    let filled_w = (track_w * fill).clamp(0.0, track_w);
    if filled_w >= 1.5 {
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(track_x, track_y, filled_w, track_h),
            radii: Radii::uniform(track_h * 0.5),
            shape: ShapeKind::Squircle,
            fill: colors.accent,
            border_color: [0.0, 0.0, 0.0, 0.0],
            border_width: 0.0,
            transform: tx,
            clip,
            effect,
        });
    }

    let thumb_cy = track_y + track_h * 0.5;
    list.push(DrawCmd::QuadSdf {
        rect: Rect::new(
            track_x - thumb_d * 0.5,
            thumb_cy - thumb_d * 0.5,
            thumb_d,
            thumb_d,
        ),
        radii: Radii::uniform(thumb_d * 0.5),
        shape: ShapeKind::Circle,
        fill: colors.accent_fg,
        border_color: colors.accent,
        border_width: style.thumb_border_width,
        transform: thumb_tx,
        clip,
        effect,
    });

    LabeledSliderLayout {
        label_rect,
        readout_rect,
        track_rect,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn paint_compact_slider(
    list: &mut DisplayList,
    clips: &mut ClipTree,
    colors: &ResolvedColors,
    style: &SliderStyle,
    readout_text: &str,
    fill: f32,
    enabled: bool,
    rect: Rect,
    tx: TransformId,
    thumb_tx: TransformId,
    clip: Option<ClipId>,
    effect: EffectId,
) -> Rect {
    let fill = fill.clamp(0.0, 1.0);
    let radii = Radii::uniform(style.control_radius.min(rect.height * 0.5));
    let fill_color = if enabled {
        colors.control_fill
    } else {
        Color(colors.control_fill).with_alpha(0.35).to_array()
    };
    list.push(DrawCmd::QuadSdf {
        rect,
        radii,
        shape: ShapeKind::Squircle,
        fill: fill_color,
        border_color: colors.border,
        border_width: style.border_width,
        transform: tx,
        clip,
        effect,
    });

    let pill_clip = clips.push(ClipNode {
        parent: clip,
        rect,
        radii,
        transform: tx,
    });
    if rect.width * fill >= 2.0 || enabled {
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(rect.x - rect.width, rect.y, rect.width, rect.height),
            radii,
            shape: ShapeKind::Squircle,
            fill: Color(colors.accent)
                .with_alpha(if enabled { 0.35 } else { 0.15 })
                .to_array(),
            border_color: [0.0, 0.0, 0.0, 0.0],
            border_width: 0.0,
            transform: thumb_tx,
            clip: Some(pill_clip),
            effect,
        });
    }

    let text_rect = Rect::new(
        rect.x + style.text_inset_x,
        rect.y + (rect.height - style.compact_text_height) * 0.5,
        (rect.width - style.text_inset_x * 2.0).max(8.0),
        style.compact_text_height,
    );
    list.push(DrawCmd::TextRun(
        TextRun::new(
            readout_text,
            text_rect,
            style.compact_font_size,
            if enabled {
                colors.text
            } else {
                colors.secondary_text
            },
            tx,
            clip,
            effect,
        )
        .with_align(TextAlign::Center)
        .with_max_lines(Some(1)),
    ));
    text_rect
}

#[allow(clippy::too_many_arguments)]
pub fn paint_axis_slider(
    list: &mut DisplayList,
    colors: &ResolvedColors,
    style: &SliderStyle,
    compact_text: &str,
    fill: f32,
    vertical: bool,
    rect: Rect,
    radius: f32,
    tx: TransformId,
    thumb_tx: TransformId,
    clip: Option<ClipId>,
    effect: EffectId,
) -> Rect {
    let fill = fill.clamp(0.0, 1.0);
    let tile_radii = Radii::uniform(radius.min(rect.width.min(rect.height) * 0.5));
    list.push(DrawCmd::QuadSdf {
        rect,
        radii: tile_radii,
        shape: ShapeKind::Squircle,
        fill: colors.control_fill,
        border_color: colors.border,
        border_width: style.border_width,
        transform: tx,
        clip,
        effect,
    });

    let thumb_d = style.toolbar_thumb_diameter;
    if vertical {
        let readout_h = 18.0_f32.min(rect.height * 0.25);
        list.push(DrawCmd::TextRun(
            TextRun::new(
                compact_text,
                Rect::new(
                    rect.x + 2.0,
                    rect.y + 3.0,
                    (rect.width - 4.0).max(8.0),
                    readout_h,
                ),
                style.toolbar_vertical_font_size,
                colors.text,
                tx,
                clip,
                effect,
            )
            .with_align(TextAlign::Center)
            .with_max_lines(Some(1)),
        ));
        let track_w = style.track_height;
        let track_top = rect.y + readout_h + 6.0;
        let track_h = (rect.max_y() - track_top - 8.0).max(12.0);
        let tr = Rect::new(
            rect.x + (rect.width - track_w) * 0.5,
            track_top,
            track_w,
            track_h,
        );
        list.push(DrawCmd::QuadSdf {
            rect: tr,
            radii: Radii::uniform(track_w * 0.5),
            shape: ShapeKind::Squircle,
            fill: Color(colors.border).with_alpha(0.55).to_array(),
            border_color: [0.0, 0.0, 0.0, 0.0],
            border_width: 0.0,
            transform: tx,
            clip,
            effect,
        });
        let filled_h = (tr.height * fill).clamp(0.0, tr.height);
        if filled_h >= 1.5 {
            list.push(DrawCmd::QuadSdf {
                rect: Rect::new(tr.x, tr.max_y() - filled_h, tr.width, filled_h),
                radii: Radii::uniform(track_w * 0.5),
                shape: ShapeKind::Squircle,
                fill: colors.accent,
                border_color: [0.0, 0.0, 0.0, 0.0],
                border_width: 0.0,
                transform: tx,
                clip,
                effect,
            });
        }
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(
                tr.x + tr.width * 0.5 - thumb_d * 0.5,
                tr.max_y() - thumb_d * 0.5,
                thumb_d,
                thumb_d,
            ),
            radii: Radii::uniform(thumb_d * 0.5),
            shape: ShapeKind::Circle,
            fill: colors.accent_fg,
            border_color: colors.accent,
            border_width: style.thumb_border_width,
            transform: thumb_tx,
            clip,
            effect,
        });
        tr
    } else {
        let readout_w = (rect.width * 0.32).clamp(32.0, 56.0);
        list.push(DrawCmd::TextRun(
            TextRun::new(
                compact_text,
                Rect::new(
                    rect.x + style.text_inset_x,
                    rect.y + (rect.height - style.compact_text_height) * 0.5,
                    readout_w,
                    style.compact_text_height,
                ),
                style.toolbar_horizontal_font_size,
                colors.text,
                tx,
                clip,
                effect,
            )
            .with_max_lines(Some(1)),
        ));
        let track_h = style.track_height;
        let track_x = rect.x + readout_w + 10.0;
        let track_w = (rect.max_x() - track_x - 10.0).max(16.0);
        let tr = Rect::new(
            track_x,
            rect.y + (rect.height - track_h) * 0.5,
            track_w,
            track_h,
        );
        list.push(DrawCmd::QuadSdf {
            rect: tr,
            radii: Radii::uniform(track_h * 0.5),
            shape: ShapeKind::Squircle,
            fill: Color(colors.border).with_alpha(0.55).to_array(),
            border_color: [0.0, 0.0, 0.0, 0.0],
            border_width: 0.0,
            transform: tx,
            clip,
            effect,
        });
        let filled_w = (tr.width * fill).clamp(0.0, tr.width);
        if filled_w >= 1.5 {
            list.push(DrawCmd::QuadSdf {
                rect: Rect::new(tr.x, tr.y, filled_w, tr.height),
                radii: Radii::uniform(track_h * 0.5),
                shape: ShapeKind::Squircle,
                fill: colors.accent,
                border_color: [0.0, 0.0, 0.0, 0.0],
                border_width: 0.0,
                transform: tx,
                clip,
                effect,
            });
        }
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(
                tr.x - thumb_d * 0.5,
                tr.y + tr.height * 0.5 - thumb_d * 0.5,
                thumb_d,
                thumb_d,
            ),
            radii: Radii::uniform(thumb_d * 0.5),
            shape: ShapeKind::Circle,
            fill: colors.accent_fg,
            border_color: colors.accent,
            border_width: style.thumb_border_width,
            transform: thumb_tx,
            clip,
            effect,
        });
        tr
    }
}

pub fn paint_separator(
    list: &mut DisplayList,
    colors: &ResolvedColors,
    rect: Rect,
    tx: TransformId,
    clip: Option<ClipId>,
    effect: EffectId,
) {
    list.push(DrawCmd::QuadSdf {
        rect,
        radii: Radii::ZERO,
        shape: ShapeKind::Squircle,
        fill: colors.border,
        border_color: [0.0, 0.0, 0.0, 0.0],
        border_width: 0.0,
        transform: tx,
        clip,
        effect,
    });
}

#[allow(clippy::too_many_arguments)]
pub fn paint_menu_button(
    list: &mut DisplayList,
    colors: &ResolvedColors,
    style: &WidgetStyle,
    rect: Rect,
    icon: Option<&'static str>,
    label: &str,
    tx: TransformId,
    clip: Option<ClipId>,
    effect: EffectId,
) -> MenuButtonLayout {
    list.push(DrawCmd::QuadSdf {
        rect,
        radii: Radii::uniform(style.control_radius),
        shape: ShapeKind::Squircle,
        fill: colors.control_fill,
        border_color: colors.border,
        border_width: style.border_thin,
        transform: tx,
        clip,
        effect,
    });
    let mut text_x = rect.x + 8.0;
    let icon_rect = icon.map(|icon_name| {
        let ir = Rect::new(
            rect.x + 6.0,
            rect.y + (rect.height - style.icon_size_sm) * 0.5,
            style.icon_size_sm,
            style.icon_size_sm,
        );
        list.push(DrawCmd::Icon {
            rect: ir,
            name: icon_name,
            tint: colors.text,
            transform: tx,
            clip,
            effect,
        });
        text_x = ir.max_x() + 5.0;
        ir
    });
    let chevron_rect = Rect::new(
        rect.max_x() - 18.0,
        rect.y + (rect.height - style.icon_size_chevron) * 0.5,
        style.icon_size_chevron,
        style.icon_size_chevron,
    );
    let text_rect = Rect::new(
        text_x,
        rect.y + (rect.height - style.line_height_lg) * 0.5,
        (chevron_rect.x - text_x - 4.0).max(8.0),
        style.line_height_lg,
    );
    list.push(DrawCmd::TextRun(
        TextRun::new(
            label,
            text_rect,
            style.font_body,
            colors.text,
            tx,
            clip,
            effect,
        )
        .with_max_lines(Some(1)),
    ));
    list.push(DrawCmd::Icon {
        rect: chevron_rect,
        name: "pan-down-symbolic",
        tint: colors.secondary_text,
        transform: tx,
        clip,
        effect,
    });
    MenuButtonLayout {
        icon_rect,
        text_rect,
        chevron_rect,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn paint_toggle_switch(
    list: &mut DisplayList,
    colors: &ResolvedColors,
    style: &WidgetStyle,
    rect: Rect,
    on: bool,
    tx: TransformId,
    clip: Option<ClipId>,
    effect: EffectId,
) {
    let radius = rect.height * 0.5;
    list.push(DrawCmd::QuadSdf {
        rect,
        radii: Radii::uniform(radius),
        shape: ShapeKind::Circle,
        fill: if on {
            colors.accent
        } else {
            colors.control_fill
        },
        border_color: colors.border,
        border_width: style.border_width,
        transform: tx,
        clip,
        effect,
    });
    let knob = style.toggle_knob_diameter.min(rect.height - 4.0).max(6.0);
    let inset = (rect.height - knob) * 0.5;
    let knob_x = if on {
        rect.max_x() - knob - inset
    } else {
        rect.x + inset
    };
    list.push(DrawCmd::QuadSdf {
        rect: Rect::new(knob_x, rect.y + inset, knob, knob),
        radii: Radii::uniform(knob * 0.5),
        shape: ShapeKind::Circle,
        fill: colors.accent_fg,
        border_color: [0.0, 0.0, 0.0, 0.0],
        border_width: 0.0,
        transform: tx,
        clip,
        effect,
    });
}

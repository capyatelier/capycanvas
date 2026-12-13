use std::sync::{Arc, OnceLock};

use layer_ui::{Settings, Theme, ThemePalette};
use ctk_scene::{
    ClipNode, ClipTree, Color, DisplayList, DrawCmd, EffectId, EffectTree, GlassMode,
    HitRegionBuilder, IconId, Radii, Rect, SceneTransaction, ScrollTree, ShapeKind, Size,
    TextAlign, TextRun, TransformId, TransformTree,
};

use layer_ui_kit::color_shaders::{ColorControlKind, color_control_cmd};
use layer_ui_kit::theme::{CAPY_METRICS, color_from_glass, color_from_hex, default_platform};

pub struct BenchmarkScene {
    pub scene: SceneTransaction,
    pub moving_panel_transform: TransformId,
}

fn cached_palette(dark: bool) -> &'static ThemePalette {
    static PALETTES: OnceLock<[ThemePalette; 2]> = OnceLock::new();
    let palettes = PALETTES.get_or_init(|| {
        let settings = Settings::default();
        let platform = default_platform();
        [
            settings.palette(Theme::Light, platform, None),
            settings.palette(Theme::Dark, platform, None),
        ]
    });
    &palettes[usize::from(dark)]
}

pub fn g0_benchmark_scene(
    viewport: [f32; 2],
    scale: f32,
    dark: bool,
    moving_panel_offset: [f32; 2],
) -> BenchmarkScene {
    let palette = cached_palette(dark);
    let metrics = CAPY_METRICS;
    let surface_radius = metrics.radius.surface;

    let vp = Size::new(viewport[0], viewport[1]);
    let mut transforms = TransformTree::new();
    let moving_tx = transforms.push(Some(TransformId::ROOT), moving_panel_offset, [1.0, 1.0]);
    transforms.resolve();

    let mut clips = ClipTree::new();
    let effects = EffectTree::new();
    let scrolls = ScrollTree::new();
    let mut list = DisplayList::new(vp, scale);
    let mut hit_regions = HitRegionBuilder::new();

    let margin = 8.0_f32;
    let header_h = 44.0_f32;
    let strip_w = 48.0_f32;
    let right_w = 244.0_f32.min((viewport[0] * 0.34).max(180.0));

    let panel_glass = color_from_glass(palette.glass.panel).to_array();
    let strip_glass = color_from_glass(palette.glass.strip).to_array();
    let chip_glass = color_from_glass(palette.glass.chip).to_array();
    let text_color = color_from_hex(palette.text, 1.0).to_array();
    let secondary_text = color_from_hex(palette.settings_secondary, 1.0).to_array();
    let accent_color = color_from_hex(palette.accent, 1.0).to_array();
    let accent_fg = color_from_hex(palette.accent_foreground, 1.0).to_array();
    let control_fill = color_from_glass(palette.control_fill).to_array();
    let border_color = if dark {
        [1.0, 1.0, 1.0, 0.10]
    } else {
        [0.0, 0.0, 0.0, 0.10]
    };
    let shadow_color = [0.0, 0.0, 0.0, metrics.elevation.panel_opacity];

    let header_rect = Rect::new(margin, margin, (viewport[0] - margin * 2.0).max(120.0), header_h);
    let header_radii = Radii::uniform(surface_radius);
    list.push(DrawCmd::ShadowSdf {
        rect: header_rect,
        radii: header_radii,
        shape: ShapeKind::Squircle,
        color: shadow_color,
        offset: [0.0, metrics.elevation.panel_offset],
        blur_radius: metrics.elevation.panel_blur,
        spread: 0.0,
        cutout: None,
        transform: TransformId::ROOT,
        clip: None,
        effect: EffectId::ROOT,
    });
    list.push(DrawCmd::GlassPanel {
        rect: header_rect,
        radii: header_radii,
        shape: ShapeKind::Squircle,
        tint: chip_glass,
        border_color,
        border_width: 1.0,
        mode: GlassMode::StillContentBlur,
        transform: TransformId::ROOT,
        clip: None,
        effect: EffectId::ROOT,
        contrast: None,
    });
    hit_regions.push(header_rect, true, None);

    let header_icons = ["menu", "undo", "redo"];
    for (i, icon) in header_icons.iter().enumerate() {
        let bx = header_rect.x + 8.0 + i as f32 * 36.0;
        let by = header_rect.y + 6.0;
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(bx, by, 32.0, 32.0),
            radii: Radii::uniform(16.0),
            shape: ShapeKind::Squircle,
            fill: control_fill,
            border_color: Color::TRANSPARENT.to_array(),
            border_width: 0.0,
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
        });
        list.push(DrawCmd::Icon {
            rotation: ctk_scene::Rotation::IDENTITY,
            rect: Rect::new(bx + 8.0, by + 8.0, 16.0, 16.0),
            icon: IconId::from_static(icon),
            tint: text_color,
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
        });
    }

    let doc_pill_w = 210.0_f32.min((header_rect.width - 260.0).max(120.0));
    let doc_pill = Rect::new(
        header_rect.x + (header_rect.width - doc_pill_w) * 0.5,
        header_rect.y + 6.0,
        doc_pill_w,
        32.0,
    );
    list.push(DrawCmd::QuadSdf {
        rect: doc_pill,
        radii: Radii::uniform(16.0),
        shape: ShapeKind::Squircle,
        fill: color_from_glass(palette.glass.document_tab).to_array(),
        border_color,
        border_width: 1.0,
        transform: TransformId::ROOT,
        clip: None,
        effect: EffectId::ROOT,
    });
    list.push(DrawCmd::TextRun(
        TextRun::new(
            "Untitled Illustration.capy",
            Rect::new(doc_pill.x + 12.0, doc_pill.y + 7.0, doc_pill.width - 24.0, 20.0),
            13.0,
            text_color,
            TransformId::ROOT,
            None,
            EffectId::ROOT,
        )
        .with_weight(500.0)
        .with_align(TextAlign::Center)
        .with_max_lines(Some(1)),
    ));

    let right_header_icons = ["zoom-out", "zoom-in", "settings"];
    for (i, icon) in right_header_icons.iter().enumerate() {
        let bx = header_rect.max_x() - 8.0 - (right_header_icons.len() - i) as f32 * 36.0 + 4.0;
        let by = header_rect.y + 6.0;
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(bx, by, 32.0, 32.0),
            radii: Radii::uniform(16.0),
            shape: ShapeKind::Squircle,
            fill: control_fill,
            border_color: Color::TRANSPARENT.to_array(),
            border_width: 0.0,
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
        });
        list.push(DrawCmd::Icon {
            rotation: ctk_scene::Rotation::IDENTITY,
            rect: Rect::new(bx + 8.0, by + 8.0, 16.0, 16.0),
            icon: IconId::from_static(icon),
            tint: text_color,
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
        });
    }

    let tool_icons = [
        "brush",
        "eraser",
        "fill",
        "eyedropper",
        "selection-brush",
        "move",
        "crop",
        "hand",
    ];
    let strip_h = 12.0 + tool_icons.len() as f32 * 40.0;
    let strip_rect = Rect::new(
        margin,
        header_rect.max_y() + margin,
        strip_w,
        strip_h.min((viewport[1] - header_rect.max_y() - margin * 2.0).max(80.0)),
    );
    let strip_radii = Radii::uniform(surface_radius);
    list.push(DrawCmd::ShadowSdf {
        rect: strip_rect,
        radii: strip_radii,
        shape: ShapeKind::Squircle,
        color: shadow_color,
        offset: [0.0, metrics.elevation.panel_offset],
        blur_radius: metrics.elevation.panel_blur,
        spread: 0.0,
        cutout: None,
        transform: TransformId::ROOT,
        clip: None,
        effect: EffectId::ROOT,
    });
    list.push(DrawCmd::GlassPanel {
        rect: strip_rect,
        radii: strip_radii,
        shape: ShapeKind::Squircle,
        tint: panel_glass,
        border_color,
        border_width: 1.0,
        mode: GlassMode::StillContentBlur,
        transform: TransformId::ROOT,
        clip: None,
        effect: EffectId::ROOT,
        contrast: None,
    });
    hit_regions.push(strip_rect, true, None);

    for (i, icon) in tool_icons.iter().enumerate() {
        let ty = strip_rect.y + 6.0 + i as f32 * 40.0;
        if ty + 36.0 > strip_rect.max_y() {
            break;
        }
        let tile = Rect::new(strip_rect.x + 6.0, ty, 36.0, 36.0);
        let selected = i == 0;
        list.push(DrawCmd::QuadSdf {
            rect: tile,
            radii: Radii::uniform(18.0),
            shape: ShapeKind::Squircle,
            fill: if selected { accent_color } else { control_fill },
            border_color: Color::TRANSPARENT.to_array(),
            border_width: 0.0,
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
        });
        list.push(DrawCmd::Icon {
            rotation: ctk_scene::Rotation::IDENTITY,
            rect: Rect::new(tile.x + 10.0, tile.y + 10.0, 16.0, 16.0),
            icon: IconId::from_static(icon),
            tint: if selected { accent_fg } else { text_color },
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
        });
    }

    let right_x = (viewport[0] - right_w - margin).max(strip_rect.max_x() + 16.0);
    let avail_h = (viewport[1] - header_rect.max_y() - margin * 3.0).max(200.0);
    let layers_h = (avail_h * 0.48).clamp(220.0, 360.0);
    let layers_rect = Rect::new(right_x, header_rect.max_y() + margin, right_w, layers_h);
    let layers_clip = clips.push(ClipNode {
        parent: None,
        rect: layers_rect,
        radii: Radii::uniform(surface_radius),
        transform: moving_tx,
    });

    list.push(DrawCmd::ShadowSdf {
        rect: layers_rect,
        radii: Radii::uniform(surface_radius),
        shape: ShapeKind::Squircle,
        color: shadow_color,
        offset: [0.0, metrics.elevation.panel_offset],
        blur_radius: metrics.elevation.panel_blur,
        spread: 0.0,
        cutout: None,
        transform: moving_tx,
        clip: None,
        effect: EffectId::ROOT,
    });
    list.push(DrawCmd::GlassPanel {
        rect: layers_rect,
        radii: Radii::uniform(surface_radius),
        shape: ShapeKind::Squircle,
        tint: panel_glass,
        border_color,
        border_width: 1.0,
        mode: GlassMode::MovingOwnsBlur,
        transform: moving_tx,
        clip: None,
        effect: EffectId::ROOT,
        contrast: None,
    });
    hit_regions.push(transforms.transform_rect(moving_tx, layers_rect), true, None);

    let tab_bar = Rect::new(layers_rect.x, layers_rect.y, layers_rect.width, 32.0);
    list.push(DrawCmd::QuadSdf {
        rect: tab_bar,
        radii: Radii::new(surface_radius, surface_radius, 0.0, 0.0),
        shape: ShapeKind::Squircle,
        fill: strip_glass,
        border_color: Color::TRANSPARENT.to_array(),
        border_width: 0.0,
        transform: moving_tx,
        clip: Some(layers_clip),
        effect: EffectId::ROOT,
    });
    list.push(DrawCmd::TextRun(
        TextRun::new(
            "Layers",
            Rect::new(tab_bar.x + 14.0, tab_bar.y + 7.0, 120.0, 20.0),
            13.0,
            text_color,
            moving_tx,
            Some(layers_clip),
            EffectId::ROOT,
        )
        .with_weight(600.0)
        .with_max_lines(Some(1)),
    ));
    list.push(DrawCmd::Icon {
        rotation: ctk_scene::Rotation::IDENTITY,
        rect: Rect::new(tab_bar.max_x() - 28.0, tab_bar.y + 8.0, 16.0, 16.0),
        icon: IconId::from_static("add-layer"),
        tint: text_color,
        transform: moving_tx,
        clip: Some(layers_clip),
        effect: EffectId::ROOT,
    });

    let layer_rows = [
        ("Ink Lineart", "100%", [0.16, 0.22, 0.34, 1.0], true),
        ("Shading", "72%", [0.32, 0.26, 0.48, 1.0], false),
        ("Flat Colors", "100%", [0.82, 0.45, 0.34, 1.0], false),
        ("Rough Sketch", "45%", [0.55, 0.62, 0.52, 1.0], false),
        ("Paper Base", "100%", [0.94, 0.91, 0.85, 1.0], false),
    ];
    for (i, (label, opacity_text, swatch, active)) in layer_rows.iter().enumerate() {
        let ry = tab_bar.max_y() + 8.0 + i as f32 * 44.0;
        if ry + 38.0 > layers_rect.max_y() - 6.0 {
            break;
        }
        let row_rect = Rect::new(layers_rect.x + 8.0, ry, layers_rect.width - 16.0, 38.0);
        list.push(DrawCmd::QuadSdf {
            rect: row_rect,
            radii: Radii::uniform(metrics.radius.control),
            shape: ShapeKind::Squircle,
            fill: if *active {
                color_from_glass(palette.glass.selection).to_array()
            } else {
                control_fill
            },
            border_color: if *active { accent_color } else { Color::TRANSPARENT.to_array() },
            border_width: if *active { 1.5 } else { 0.0 },
            transform: moving_tx,
            clip: Some(layers_clip),
            effect: EffectId::ROOT,
        });
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(row_rect.x + 6.0, row_rect.y + 4.0, 30.0, 30.0),
            radii: Radii::uniform(15.0),
            shape: ShapeKind::Squircle,
            fill: *swatch,
            border_color: if *active { accent_color } else { border_color },
            border_width: if *active { 2.0 } else { 1.0 },
            transform: moving_tx,
            clip: Some(layers_clip),
            effect: EffectId::ROOT,
        });
        list.push(DrawCmd::TextRun(
            TextRun::new(
                *label,
                Rect::new(row_rect.x + 44.0, row_rect.y + 4.0, row_rect.width - 82.0, 16.0),
                12.5,
                text_color,
                moving_tx,
                Some(layers_clip),
                EffectId::ROOT,
            )
            .with_max_lines(Some(1)),
        ));
        list.push(DrawCmd::TextRun(
            TextRun::new(
                *opacity_text,
                Rect::new(row_rect.x + 44.0, row_rect.y + 20.0, 80.0, 14.0),
                10.5,
                secondary_text,
                moving_tx,
                Some(layers_clip),
                EffectId::ROOT,
            )
            .with_max_lines(Some(1)),
        ));
        list.push(DrawCmd::Icon {
            rotation: ctk_scene::Rotation::IDENTITY,
            rect: Rect::new(row_rect.max_x() - 26.0, row_rect.y + 11.0, 16.0, 16.0),
            icon: IconId::from_static("eye"),
            tint: text_color,
            transform: moving_tx,
            clip: Some(layers_clip),
            effect: EffectId::ROOT,
        });
    }

    let props_y = layers_rect.max_y() + margin;
    let props_h = (viewport[1] - props_y - margin).clamp(180.0, 360.0);
    let props_rect = Rect::new(right_x, props_y, right_w, props_h);
    let props_clip = clips.push(ClipNode {
        parent: None,
        rect: props_rect,
        radii: Radii::uniform(surface_radius),
        transform: TransformId::ROOT,
    });

    list.push(DrawCmd::ShadowSdf {
        rect: props_rect,
        radii: Radii::uniform(surface_radius),
        shape: ShapeKind::Squircle,
        color: shadow_color,
        offset: [0.0, metrics.elevation.panel_offset],
        blur_radius: metrics.elevation.panel_blur,
        spread: 0.0,
        cutout: None,
        transform: TransformId::ROOT,
        clip: None,
        effect: EffectId::ROOT,
    });
    list.push(DrawCmd::GlassPanel {
        rect: props_rect,
        radii: Radii::uniform(surface_radius),
        shape: ShapeKind::Squircle,
        tint: panel_glass,
        border_color,
        border_width: 1.0,
        mode: GlassMode::StillContentBlur,
        transform: TransformId::ROOT,
        clip: None,
        effect: EffectId::ROOT,
        contrast: None,
    });
    hit_regions.push(props_rect, true, None);

    list.push(DrawCmd::TextRun(
        TextRun::new(
            "Color & Brush",
            Rect::new(props_rect.x + 14.0, props_rect.y + 10.0, props_rect.width - 28.0, 20.0),
            13.0,
            text_color,
            TransformId::ROOT,
            Some(props_clip),
            EffectId::ROOT,
        )
        .with_weight(600.0)
        .with_max_lines(Some(1)),
    ));

    let wheel_size = (props_rect.width - 48.0).min(props_rect.height - 110.0).max(96.0);
    let wheel_rect = Rect::new(
        props_rect.x + (props_rect.width - wheel_size) * 0.5,
        props_rect.y + 38.0,
        wheel_size,
        wheel_size,
    );
    let ok = layer_ui::okhsv_hue_parameters(layer_core::color::RgbSpace::Srgb, 210.0);
    list.push(color_control_cmd(
        wheel_rect,
        ColorControlKind::Wheel,
        [210.0, 0.0, 1.0, 0.0, ok[0], ok[1], ok[2], ok[3], 0.0, 2.3, scale, 0.0],
        TransformId::ROOT,
        Some(props_clip),
        EffectId::ROOT,
    ));

    let ev_y = wheel_rect.max_y() + 12.0;
    if ev_y + 20.0 < props_rect.max_y() {
        list.push(color_control_cmd(
            Rect::new(props_rect.x + 12.0, ev_y, props_rect.width - 24.0, 16.0),
            ColorControlKind::EvRamp,
            [0.35, 0.58, 0.92, -2.0, 6.0, 1.0, 8.0, 0.0, 0.0, 2.3, 0.0, 0.0],
            TransformId::ROOT,
            Some(props_clip),
            EffectId::ROOT,
        ));
    }

    let slider_y = ev_y + 28.0;
    if slider_y + 26.0 < props_rect.max_y() {
        let track = Rect::new(props_rect.x + 12.0, slider_y, props_rect.width - 24.0, 24.0);
        list.push(DrawCmd::QuadSdf {
            rect: track,
            radii: Radii::uniform(12.0),
            shape: ShapeKind::Squircle,
            fill: control_fill,
            border_color,
            border_width: 1.0,
            transform: TransformId::ROOT,
            clip: Some(props_clip),
            effect: EffectId::ROOT,
        });
        list.push(DrawCmd::QuadSdf {
            rect: Rect::new(track.x, track.y, track.width * 0.62, track.height),
            radii: Radii::uniform(12.0),
            shape: ShapeKind::Squircle,
            fill: Color(accent_color).with_alpha(0.35).to_array(),
            border_color: Color::TRANSPARENT.to_array(),
            border_width: 0.0,
            transform: TransformId::ROOT,
            clip: Some(props_clip),
            effect: EffectId::ROOT,
        });
        list.push(DrawCmd::TextRun(
            TextRun::new(
                "Size 24 px",
                Rect::new(track.x + 10.0, track.y + 4.0, track.width - 20.0, 16.0),
                11.5,
                text_color,
                TransformId::ROOT,
                Some(props_clip),
                EffectId::ROOT,
            )
            .with_max_lines(Some(1)),
        ));
    }

    let shadow_pad = (metrics.elevation.panel_blur * 2.5).ceil() + metrics.elevation.panel_offset + 4.0;
    let moving_dirty = transforms
        .transform_rect(moving_tx, layers_rect)
        .expand(shadow_pad);

    let scene = SceneTransaction {
        display_list: Arc::new(list),
        transforms,
        clips,
        effects,
        scrolls,
        hit_regions: hit_regions.build(),
        dirty_rects: vec![moving_dirty],
        full_redraw: true,
    };
    BenchmarkScene {
        scene,
        moving_panel_transform: moving_tx,
    }
}

pub fn l1_benchmark_scene(
    viewport: [f32; 2],
    scale: f32,
    dark: bool,
    moving_panel_offset: [f32; 2],
) -> BenchmarkScene {
    let mut built = g0_benchmark_scene(viewport, scale, dark, moving_panel_offset);
    let list = Arc::make_mut(&mut built.scene.display_list);
    let palette = cached_palette(dark);
    let metrics = CAPY_METRICS;
    let text_color = color_from_hex(palette.text, 1.0).to_array();
    let accent_color = color_from_hex(palette.accent, 1.0).to_array();
    let border_color = if dark {
        [1.0, 1.0, 1.0, 0.10]
    } else {
        [0.0, 0.0, 0.0, 0.10]
    };

    let bubble_centers = [
        [viewport[0] * 0.22 + moving_panel_offset[0] * 0.5, viewport[1] * 0.72 + moving_panel_offset[1] * 0.5],
        [viewport[0] * 0.34, viewport[1] * 0.78],
    ];
    for (idx, center) in bubble_centers.into_iter().enumerate() {
        let diam = 56.0_f32;
        let rect = Rect::new(center[0] - diam * 0.5, center[1] - diam * 0.5, diam, diam);
        let radii = Radii::uniform(diam * 0.5);
        list.push(DrawCmd::ShadowSdf {
            rect,
            radii,
            shape: ShapeKind::Circle,
            color: [0.0, 0.0, 0.0, metrics.elevation.expanded_opacity],
            offset: [0.0, metrics.elevation.expanded_offset],
            blur_radius: metrics.elevation.expanded_blur,
            spread: 0.0,
            cutout: None,
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
        });
        list.push(DrawCmd::GlassPanel {
            rect,
            radii,
            shape: ShapeKind::Circle,
            tint: color_from_glass(palette.glass.panel).to_array(),
            border_color: if idx == 0 { accent_color } else { border_color },
            border_width: 1.5,
            mode: if idx == 0 {
                GlassMode::MovingOwnsBlur
            } else {
                GlassMode::StillContentBlur
            },
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
            contrast: None,
        });
        list.push(DrawCmd::Icon {
            rotation: ctk_scene::Rotation::IDENTITY,
            rect: Rect::new(center[0] - 11.0, center[1] - 11.0, 22.0, 22.0),
            icon: IconId::from_static(if idx == 0 { "brush" } else { "colors" }),
            tint: text_color,
            transform: TransformId::ROOT,
            clip: None,
            effect: EffectId::ROOT,
        });
    }

    let drop_hint = Rect::new(
        viewport[0] - 252.0,
        64.0,
        244.0,
        (viewport[1] * 0.35).max(120.0),
    );
    list.push(DrawCmd::QuadSdf {
        rect: drop_hint,
        radii: Radii::uniform(12.0),
        shape: ShapeKind::Squircle,
        fill: [accent_color[0], accent_color[1], accent_color[2], metrics.drop_hint_body_alpha],
        border_color: [accent_color[0], accent_color[1], accent_color[2], metrics.drop_hint_alpha],
        border_width: metrics.drop_hint_border,
        transform: TransformId::ROOT,
        clip: None,
        effect: EffectId::ROOT,
    });

    built
}

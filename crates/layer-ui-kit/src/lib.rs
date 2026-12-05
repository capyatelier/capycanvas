#![forbid(unsafe_code)]

pub mod color_shaders;
pub mod components;
pub mod icons;
pub mod metrics;
pub mod theme;

pub use color_shaders::{
    ColorControlKind, GradientBarDraw, GradientBarStop, GradientInterpolation, color_control_cmd,
    color_control_node_id, gradient_bar_cmd, gradient_bar_node_id, is_color_control_cmd,
    register_capy_render_nodes,
};
pub use icons::capy_icons;
pub use theme::{
    BUBBLE_SPRING, CAPY_ICONS, CAPY_METRICS, CapyActionBar, CapyButton, CapyCheckbox, CapyClass,
    CapyDialog, CapyMenuButton, CapyMetrics, CapyPalette, CapySeparator, CapySlider, CapySurface,
    CapyTabBar, CapyTheme, CapyToast, CapyWindowControl, DRAWER_ANIM_DURATION_NS, UI_FONT_PX,
    bounds_to_rect, color_from_glass, color_from_hex, default_platform, metric_style_tag,
    platform_tag, rect_to_bounds, selected_if,
};

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use ctk::{
        ActionBarCatalog, ButtonCatalog, CheckboxCatalog, ColorTokens, DefaultTheme, DialogCatalog,
        Interaction, MenuButtonCatalog, MenuCatalog, ScrollbarCatalog, SegmentedCatalog,
        SeparatorCatalog, SliderCatalog, SurfaceCatalog, SurfaceTone, TabBarCatalog,
        TextInputCatalog, ToastCatalog, ToggleCatalog, Tokens, TooltipCatalog,
        WindowControlsCatalog,
    };
    use ctk_scene::Color;
    use layer_ui::{Platform, Settings, Theme};

    use super::*;

    fn relative_luminance(c: Color) -> f32 {
        let ch = |v: f32| {
            let v = v.clamp(0.0, 1.0);
            if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * ch(c.0[0]) + 0.7152 * ch(c.0[1]) + 0.0722 * ch(c.0[2])
    }

    fn contrast_ratio(fg: Color, bg: Color) -> f32 {
        let l1 = relative_luminance(fg);
        let l2 = relative_luminance(bg);
        let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
        (hi + 0.05) / (lo + 0.05)
    }

    #[test]
    fn layer_ui_kit_has_no_app_or_session_dependencies() {
        let manifest = include_str!("../Cargo.toml");
        for forbidden in ["layer-ui-app", "layer-workspace", "layer-engine", "layer-host", "layer-ui-owner"] {
            assert!(
                !manifest.contains(forbidden),
                "layer-ui-kit must not depend on {forbidden}"
            );
        }
    }

    #[test]
    fn layer_ui_kit_single_source_and_state_boundary_scan() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let theme_src = fs::read_to_string(root.join("theme.rs")).expect("read theme.rs");
        assert!(
            !theme_src.contains("Color(["),
            "theme.rs must derive every color from ThemePalette, never hardcoded Color([...]) arrays"
        );
        for file in [
            "surface.rs", "controls.rs", "layer_row.rs", "bubble.rs",
            "header.rs", "number_row.rs", "brush_slider.rs",
        ] {
            let src = fs::read_to_string(root.join("components").join(file)).expect("read component");
            assert!(
                !src.contains("Interaction::NONE"),
                "components/{file} must accept live Interaction state instead of hardcoding Interaction::NONE"
            );
        }
    }

    #[test]
    fn capy_theme_preserves_metrics_and_palette_across_platforms() {
        let m = CAPY_METRICS;
        let expected = [
            (m.radius.surface, 18.0),
            (m.spacing.panel_inset, 8.0),
            (m.tab_bar_height, 36.0),
            (m.tile_size, 36.0),
            (m.tile_gap, 2.0),
            (m.control_height, 26.0),
            (m.radius.control, 13.0),
            (m.tab_grip_width, 20.0),
            (m.elevation.panel_offset, 2.0),
            (m.elevation.panel_blur, 8.0),
            (m.elevation.panel_opacity, 0.16),
            (m.elevation.expanded_offset, 8.0),
            (m.elevation.expanded_blur, 24.0),
            (m.elevation.expanded_opacity, 0.4),
            (m.prop_toggle_width, 40.0),
            (m.prop_toggle_height, 20.0),
            (m.prop_toggle_knob_diameter, 16.0),
            (m.dirty_expand_pad, 4.0),
            (m.layer_row_height, 36.0),
            (m.layer_row_stride(), 40.0),
            (m.brush_row_height, 54.0),
            (metrics::layers::SWIPE_ACTION_WIDTH, 72.0),
        ];
        for (i, &(actual, want)) in expected.iter().enumerate() {
            assert_eq!(actual.to_bits(), f32::to_bits(want), "metric {i}");
        }
        assert!((m.typography.body.size - 14.666667).abs() < 1e-4);
        assert_eq!(m.typography.label.weight, 500.0);
        assert_eq!(m.typography.header.weight, 700.0);

        for platform in [
            Platform::Gtk,
            Platform::Web,
            Platform::Windows,
            Platform::Mac,
            Platform::Ios,
            Platform::Android,
        ] {
            for mode in [Theme::Dark, Theme::Light] {
                let settings = Settings::default();
                let p = settings.palette(mode, platform, None);
                let theme = CapyTheme::for_theme(&settings, mode, platform);
                let c = theme.palette;
                assert_eq!(c.dark, mode == Theme::Dark);
                assert_eq!(c.surround, color_from_hex(p.bg, 1.0));
                assert_eq!(c.popup_surface, color_from_hex(p.panel, 1.0));
                assert_eq!(c.text_input_fill, color_from_hex(p.input, 1.0));
                assert_eq!(c.surface, color_from_glass(p.glass.panel));
                assert_eq!(c.surface_strip, color_from_glass(p.glass.strip));
                assert_eq!(c.surface_subtle, color_from_glass(p.glass.chip));
                assert_eq!(c.source_glass, color_from_glass(p.glass.source));
                assert_eq!(c.switcher_glass, color_from_glass(p.glass.switcher));
                assert_eq!(c.document_tab_glass, color_from_glass(p.glass.document_tab));
                assert_eq!(c.text, color_from_hex(p.text, 1.0));
                assert_eq!(c.accent, color_from_hex(p.accent, 1.0));
                assert_eq!(c.accent_fg, color_from_hex(p.accent_foreground, 1.0));
                assert_eq!(c.checker_light, color_from_hex(p.checker_light, 1.0));
                assert_eq!(c.checker_dark, color_from_hex(p.checker_dark, 1.0));
                assert_eq!(c.destructive.0[3], 1.0);
            }
        }
    }

    #[test]
    fn capy_theme_surfaces_sliders_and_high_contrast_match_gtk_rules() {
        let dark = CapyTheme::dark_default();
        let light = CapyTheme::light_default();
        for theme in [dark, light] {
            let panel = theme.surface_style(CapySurface::Panel, SurfaceTone::Glass);
            assert_eq!(panel.border.width, 0.0);
            let hc_panel = theme.with_high_contrast(true).surface_style(CapySurface::Panel, SurfaceTone::Glass);
            assert!(hc_panel.border.width > 0.0);

            let header = theme.surface_style(CapySurface::HeaderBar, SurfaceTone::Glass);
            assert_eq!(header.tint, theme.palette.surface_subtle);
            assert_eq!(header.border.width, 0.0);

            let slider = theme.slider_style(CapySlider::Labeled, SurfaceTone::Opaque, Interaction::NONE);
            assert_eq!(slider.track_height, 4.0);
            assert_eq!(slider.thumb_diameter, 0.0);

            let wc_idle = theme.window_controls_style(CapyWindowControl::Standard, SurfaceTone::Opaque, Interaction::NONE);
            let wc_hov = theme.window_controls_style(CapyWindowControl::Standard, SurfaceTone::Opaque, Interaction::HOVER);
            let wc_pre = theme.window_controls_style(CapyWindowControl::Standard, SurfaceTone::Opaque, Interaction::PRESSED);
            let wc_foc = theme.window_controls_style(CapyWindowControl::Standard, SurfaceTone::Opaque, Interaction::FOCUS_VISIBLE);
            let wc_dis = theme.window_controls_style(CapyWindowControl::Standard, SurfaceTone::Opaque, Interaction::DISABLED);
            assert_eq!(wc_idle.disc_fill, theme.palette.surface_subtle);
            assert_ne!(wc_hov.disc_fill, wc_idle.disc_fill);
            assert_ne!(wc_pre.disc_fill, wc_hov.disc_fill);
            assert_eq!(wc_dis.disc_fill.0[3], 0.0);
            assert!(wc_foc.focus_ring.is_some());
        }

        let pale_settings = Settings {
            accent: Some(layer_ui::HexColor([0xf6, 0xe0, 0x7a])),
            ..Settings::default()
        };
        let pale_light = CapyTheme::for_theme(&pale_settings, Theme::Light, Platform::Gtk);
        let pale_tip = pale_light.tooltip_style(CapyClass, SurfaceTone::Opaque);
        assert_eq!(pale_tip.text_color, Color::WHITE);
        assert!(contrast_ratio(pale_tip.text_color, pale_tip.surface_fill) >= 7.0);
        let solid_doc = light.tab_bar_style(CapyTabBar::Document, SurfaceTone::Opaque, Interaction::SELECTED);
        let glass_doc = light.tab_bar_style(CapyTabBar::Document, SurfaceTone::Glass, Interaction::SELECTED);
        assert_eq!(solid_doc.tab_fill, light.palette.panel_opaque);
        assert_eq!(glass_doc.tab_fill, light.palette.document_tab_glass);
    }

    #[test]
    fn capy_theme_contrast_and_default_theme_swap_cover_all_tones() {
        let dark = CapyTheme::dark_default();
        let light = CapyTheme::light_default();
        for theme in [dark, light] {
            for tone in [SurfaceTone::Opaque, SurfaceTone::Glass] {
                let surface = theme.surface_style(CapySurface::Panel, tone);
                let btn = theme.button_style(CapyButton::Standard, tone, Interaction::NONE);
                let accent_btn = theme.button_style(CapyButton::Accent, tone, Interaction::NONE);
                let menu = theme.menu_style(CapyClass, tone, Interaction::NONE);
                let tip = theme.tooltip_style(CapyClass, tone);
                assert!(contrast_ratio(btn.text_color, surface.tint) >= 4.5);
                assert!(contrast_ratio(accent_btn.text_color, accent_btn.fill) >= 3.0);
                assert!(contrast_ratio(menu.text_color, menu.surface_fill) >= 4.5);
                assert!(contrast_ratio(tip.text_color, tip.surface_fill) >= 4.5);
            }
        }

        let sentinel_tokens = Tokens::new(ColorTokens {
            dark: true,
            surface: Color([0.11, 0.22, 0.33, 0.91]),
            surface_strip: Color([0.12, 0.23, 0.34, 0.92]),
            surface_subtle: Color([0.13, 0.24, 0.35, 0.93]),
            selection: Color([0.81, 0.12, 0.73, 0.44]),
            text: Color([0.91, 0.82, 0.13, 1.0]),
            secondary_text: Color([0.71, 0.62, 0.23, 1.0]),
            accent: Color([0.92, 0.14, 0.64, 1.0]),
            accent_fg: Color([0.07, 0.93, 0.27, 1.0]),
            scrim: Color([0.21, 0.04, 0.31, 0.61]),
            destructive: Color([0.87, 0.41, 0.09, 1.0]),
            destructive_fill: Color([0.87, 0.41, 0.09, 0.25]),
            error: Color([0.93, 0.37, 0.11, 1.0]),
            control_fill: Color([0.31, 0.42, 0.53, 0.33]),
            control_hover: Color([0.41, 0.52, 0.63, 0.44]),
            border: Color([0.51, 0.62, 0.73, 0.55]),
            divider: Color([0.61, 0.72, 0.83, 0.66]),
            shadow: Color([0.05, 0.15, 0.25, 0.35]),
            expanded_shadow: Color([0.06, 0.16, 0.26, 0.45]),
        });
        let swapped = CapyTheme::from_ctk_default(&DefaultTheme::from_tokens(sentinel_tokens));
        assert_eq!(swapped.palette.surface, sentinel_tokens.color.surface);
        assert_eq!(swapped.palette.text, sentinel_tokens.color.text);
        assert_eq!(swapped.palette.accent, sentinel_tokens.color.accent);
        assert_eq!(swapped.palette.popup_surface, sentinel_tokens.color.surface);
        assert_eq!(swapped.palette.text_input_fill, sentinel_tokens.color.surface_strip);
        assert_ne!(swapped.button_style(CapyButton::Accent, SurfaceTone::Opaque, Interaction::NONE).fill, dark.palette.accent);
        assert_ne!(swapped.slider_style(CapySlider::Labeled, SurfaceTone::Opaque, Interaction::NONE).track_filled, dark.palette.accent);
        assert_ne!(swapped.toggle_style(CapyClass, SurfaceTone::Opaque, Interaction::SELECTED).track_fill, dark.palette.accent);
        assert_ne!(swapped.checkbox_style(CapyCheckbox::Standard, SurfaceTone::Opaque, Interaction::SELECTED).box_fill, dark.palette.accent);
        assert_ne!(swapped.segmented_style(CapyClass, SurfaceTone::Opaque, Interaction::SELECTED).item_fill, dark.palette.accent);
        assert_ne!(swapped.menu_button_style(CapyMenuButton::Standard, SurfaceTone::Opaque, Interaction::NONE).text_color, dark.palette.text);
        assert_ne!(swapped.text_input_style(CapyClass, SurfaceTone::Opaque, Interaction::FOCUSED).fill, dark.palette.text_input_fill);
        assert_ne!(swapped.tab_bar_style(CapyTabBar::Dock, SurfaceTone::Opaque, Interaction::SELECTED).tab_fill, dark.palette.surface);
        assert_ne!(swapped.scrollbar_style(CapyClass, SurfaceTone::Opaque, Interaction::NONE).thumb_fill, dark.palette.secondary_text);
        assert_ne!(swapped.separator_style(CapySeparator::Border, SurfaceTone::Opaque).color, dark.palette.border);
        assert_ne!(swapped.menu_style(CapyClass, SurfaceTone::Opaque, Interaction::NONE).surface_fill, dark.palette.popup_surface);
        assert_ne!(swapped.tooltip_style(CapyClass, SurfaceTone::Opaque).surface_fill, dark.palette.popup_surface);
        assert_ne!(swapped.dialog_style(CapyDialog::Modal, SurfaceTone::Opaque, Interaction::NONE).surface_fill, dark.palette.surface);
        assert_ne!(swapped.toast_style(CapyToast::Info, SurfaceTone::Opaque).fill, dark.palette.surface);
        assert_ne!(swapped.action_bar_style(CapyActionBar::Accent, SurfaceTone::Opaque, Interaction::NONE).button_fill, dark.palette.accent);
        assert_ne!(swapped.window_controls_style(CapyWindowControl::Standard, SurfaceTone::Opaque, Interaction::NONE).icon_color, dark.palette.text);
        assert_ne!(swapped.surface_style(CapySurface::Panel, SurfaceTone::Glass).tint, dark.palette.surface);
    }

    #[test]
    fn ctk_render_gamut_matrices_match_layer_core() {
        let expected_p3 = layer_core::color::RgbSpace::Srgb
            .linear_transform(layer_core::color::RgbSpace::DisplayP3);
        let expected_bt2020 = layer_core::color::hdr::srgb_to_bt2020();
        for (name, actual, expected) in [
            ("srgb_to_display_p3", ctk_render::SRGB_TO_DISPLAY_P3, expected_p3),
            ("srgb_to_bt2020", ctk_render::SRGB_TO_BT2020, expected_bt2020),
        ] {
            for r in 0..3 {
                for c in 0..3 {
                    let diff = (actual[r][c] - expected[r][c]).abs();
                    assert!(
                        diff < 1e-12,
                        "{name}[{r}][{c}] mismatch: actual={}, expected={}, diff={diff}",
                        actual[r][c],
                        expected[r][c]
                    );
                }
            }
        }
    }
}

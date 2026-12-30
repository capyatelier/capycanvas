#![forbid(unsafe_code)]

pub mod color_shaders;
pub mod components;
pub mod drag_roles;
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
    CAPY_ICONS, CAPY_METRICS, CapyButton, CapyCheckbox, CapyClass, CapyTextInput,
    CapyDialog, CapyMenu, CapyMenuButton, CapyMetrics, CapyPalette, DrawerMetrics, FormMetrics, CapySegmented, CapyToggle, CapySeparator, CapySlider, CapySurface,
    CapyTabBar, CapyTheme, CapyToast, CapyWindowControl, GalleryTokens, PhoneMotionTokens,
    ProgressStyle, UI_FONT,
    bounds_to_rect, color_from_glass, color_from_hex, contrast_ratio, contrast_ratio_luminance, hex_from_color, default_platform, linear_luminance, metric_style_tag,
    platform_tag, rect_to_bounds, relative_luminance, selected_if,
};

pub fn pointer_kind(source: ctk::PointerSource) -> Option<layer_ui::PointerKind> {
    Some(match source.contact_device()? {
        ctk::ContactDevice::Touch => layer_ui::PointerKind::Touch,
        ctk::ContactDevice::Pen => layer_ui::PointerKind::Pen,
        ctk::ContactDevice::Mouse => layer_ui::PointerKind::Mouse,
    })
}

#[cfg(test)]
#[path = "../../../tools/validation/ui_boundary.rs"]
mod ui_boundary;

#[cfg(test)]
mod style_parity;
#[cfg(test)]
mod motion_parity;

#[cfg(test)]
mod tests {

    use ctk::{
        ButtonCatalog, CheckboxCatalog, ColorTokens, DefaultTheme, DialogCatalog,
        Interaction, MenuButtonCatalog, MenuCatalog, ScrollbarCatalog, SegmentedCatalog,
        SeparatorCatalog, SliderCatalog, SurfaceCatalog, SurfaceTone, TabBarCatalog,
        TextInputCatalog, ToastCatalog, ToggleCatalog, Tokens, TooltipCatalog,
        WindowControlsCatalog,
    };
    use ctk_scene::Color;
    use layer_ui::{Platform, Settings, Theme};

    use super::*;

    #[test]
    fn bundled_ui_family_contains_the_upstream_upright_and_italic_variable_faces() {
        let store = ctk::style::text_measure::ResidentFontStore::from_packages(vec![]);
        UI_FONT.install_as_sans(&store);
        let (mut context, _, _) = store.snapshot_font_context();
        let family = context.collection.family_by_name(UI_FONT.name).unwrap();
        let faces: Vec<_> = family.fonts().iter().map(|face| {
            assert!(face.axes().iter().any(|axis| axis.tag.to_be_bytes() == *b"wght"));
            context.source_cache.get(face.source()).unwrap()
        }).collect();
        assert_eq!(faces.len(), 2);
        assert_ne!(family.fonts()[0].style(), family.fonts()[1].style());
        for expected in UI_FONT.faces {
            assert!(faces.iter().any(|blob| blob.as_ref() == *expected));
        }
    }

    #[test]
    fn every_shipped_language_shapes_from_the_bundled_fonts_in_its_own_glyph_forms() {
        use layer_ui::localization::SHIPPED_LANGUAGES;
        use parley::{FontFamily, FontFamilyName, GenericFamily, Language, Layout, LayoutContext, StyleProperty};
        let store = ctk::style::text_measure::ResidentFontStore::from_packages(vec![]);
        UI_FONT.install_as_sans(&store);
        let (mut fonts, _, _) = store.snapshot_font_context();
        let mut layout_cx = LayoutContext::<()>::new();
        let mut glyphs = |text: &str, tag: &str| {
            let mut builder = layout_cx.ranged_builder(&mut fonts, text, 1.0, true);
            builder.push_default(StyleProperty::Locale(Language::parse(tag).ok()));
            builder.push_default(StyleProperty::FontFamily(FontFamily::List([FontFamilyName::Generic(GenericFamily::SansSerif)][..].into())));
            let mut layout: Layout<()> = builder.build(text);
            layout.break_all_lines(None);
            layout.lines().flat_map(|line| line.runs().flat_map(|run| run.clusters().flat_map(|cluster| cluster.glyphs().map(|glyph| glyph.id)).collect::<Vec<_>>()).collect::<Vec<_>>()).collect::<Vec<_>>()
        };
        let catalogs = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/locales");
        for language in SHIPPED_LANGUAGES {
            let tag = language.tag();
            let mut chars: Vec<char> = std::fs::read_dir(catalogs.join(tag)).unwrap()
                .flat_map(|entry| std::fs::read_to_string(entry.unwrap().path()).unwrap().chars().collect::<Vec<_>>())
                .chain(SHIPPED_LANGUAGES.iter().flat_map(|named| named.native_name().chars().chain(named.app_name().chars())))
                .filter(|ch| !ch.is_whitespace() && !ch.is_control())
                .collect();
            chars.sort_unstable();
            chars.dedup();
            let missing: String = chars.into_iter().filter(|ch| glyphs(&ch.to_string(), tag).contains(&0)).collect();
            assert!(missing.is_empty(), "{tag} has no bundled glyph for {missing}");
            for named in SHIPPED_LANGUAGES {
                assert!(!glyphs(named.native_name(), tag).contains(&0), "{tag}: {}", named.native_name());
            }
        }
        let [japanese, simplified, traditional] = ["ja", "zh-Hans", "zh-Hant"].map(|tag| glyphs("骨", tag));
        assert!(japanese != simplified && simplified != traditional && japanese != traditional);
    }

    #[test]
    fn switcher_pills_hover_like_gtk_choice_wells_and_header_tools_like_chrome_controls() {
        let theme = CapyTheme::light_default();
        let hover_alpha = |class| theme.button_style(class, SurfaceTone::Opaque, Interaction::HOVER).fill.0[3];
        assert!((hover_alpha(CapyButton::Pill) - 0.08).abs() < 1e-6);
        assert!((hover_alpha(CapyButton::Header) - 0.10).abs() < 1e-6);
    }

    #[test]
    fn button_fills_use_the_window_foreground_like_gtk() {
        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            let c = theme.palette;
            assert_eq!([c.native_control_fill, c.control_hover, c.control_active], [0.10, 0.15, 0.30].map(|alpha| c.text.with_alpha(alpha)));
        }
    }

    #[test]
    fn focus_rings_follow_libadwaita_half_accent_inside_outline() {
        let mut contrast = CapyTheme::light_default();
        contrast.high_contrast = true;
        for (theme, alpha) in [(CapyTheme::light_default(), 0.5), (contrast, 0.8)] {
            let ring = theme.button_style(CapyButton::Standard, SurfaceTone::Opaque, Interaction::FOCUS_VISIBLE).focus_ring.unwrap();
            assert_eq!((ring.color, ring.width, ring.offset), (theme.palette.accent.with_alpha(alpha), 2., -2.));
        }
    }

    #[test]
    fn tooltip_text_sits_inside_the_border_and_gtk_padding() {
        let style = CapyTheme::light_default().tooltip_style(CapyClass, SurfaceTone::Opaque);
        assert_eq!((style.surface_border.width, style.pad_x, style.pad_y), (1., 11., 7.));
    }

    #[test]
    fn flat_readouts_hover_and_press_with_gtk_flat_button_tints() {
        let theme = CapyTheme::light_default();
        let over = |alpha: f32| theme.palette.text.with_alpha(theme.palette.text.0[3] * alpha);
        assert_eq!(theme.flat_tint(Interaction::HOVER), theme.state_tint(Color::TRANSPARENT, Interaction::HOVER, 0.07, 0.16), "button.flat:hover is currentColor 7 %");
        assert_eq!(theme.flat_tint(Interaction::PRESSED).0[3], over(0.16).0[3], "button.flat:active is currentColor 16 %");
    }

    #[test]
    fn image_choices_are_gtk_image_selector_buttons_with_a_faint_fill_and_an_accent_ring_when_chosen() {
        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            let c = &theme.palette;
            let rest = theme.button_style(CapyButton::ImageChoice, SurfaceTone::Opaque, Interaction::default());
            let chosen = theme.button_style(CapyButton::ImageChoice, SurfaceTone::Opaque, Interaction::SELECTED);
            assert_eq!(rest.fill, c.text.with_alpha(c.text.0[3] * 0.04), "alpha(window-fg, .04)");
            assert_eq!((chosen.fill, chosen.border.color, chosen.border.width), (c.selection, c.accent, 2.0), "selection fill and a 2 px accent ring");
        }
    }

    #[test]
    fn choice_field_text_sits_as_far_from_the_side_as_its_caps_from_the_top() {
        use ctk::style::MenuButtonCatalog;
        let base = CapyTheme::dark_default();
        for scale in [None, Some(layer_ui::DrawerScale::dialog()), Some(layer_ui::DrawerScale::from_tile_height(layer_ui::TileStyle::Large.size()[1]))] {
            let theme = base.for_drawer(scale);
            for class in [CapyMenuButton::ChoiceField, CapyMenuButton::ChoiceMenu] {
                let style = theme.menu_button_style(class, SurfaceTone::Opaque, Interaction::default());
                for height in [theme.metrics.control_height, theme.metrics.form.field_height] {
                    let rect = ctk_scene::Rect::new(10.0, 20.0, 200.0, height);
                    let text = ctk::MenuButton::<CapyMenuButton>::layout(rect, false, &style).text_rect;
                    let side = text.x - rect.x + style.text.size * theme::UI_FONT_SIDE_BEARING_EM;
                    let top = (height - style.text.size * theme::UI_FONT_CAP_HEIGHT_EM) * 0.5;
                    assert!((side - top).abs() <= 0.5, "{class:?} at {height} px: ink {side} from the side, caps {top} from the top");
                }
            }
        }
    }

    #[test]
    fn dropdown_ink_constants_match_the_bundled_font_at_the_dropdown_weight() {
        use skrifa::{MetadataProvider, instance::{LocationRef, Size}};
        let font = skrifa::FontRef::new(include_bytes!("../fonts/adwaita-sans/AdwaitaSans-Regular.ttf")).unwrap();
        let weight = CapyTheme::dark_default().metrics.typography.header.weight;
        let location = font.axes().location([("wght", weight)]);
        let location = LocationRef::from(&location);
        let em = font.metrics(Size::unscaled(), location).units_per_em as f32;
        let cap = font.metrics(Size::unscaled(), location).cap_height.unwrap() / em;
        let h = font.charmap().map('H').unwrap();
        let side = font.glyph_metrics(Size::unscaled(), location).left_side_bearing(h).unwrap() / em;
        assert!((cap - theme::UI_FONT_CAP_HEIGHT_EM).abs() <= 0.002, "cap height {cap} em");
        assert!((side - theme::UI_FONT_SIDE_BEARING_EM).abs() <= 0.002, "H side bearing {side} em");
    }

    #[test]
    fn controls_resolve_the_theme_squircle_corner() {
        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            let corner = ctk_scene::ShapeKind::Squircle;
            for class in [CapyButton::Header, CapyButton::Standard, CapyButton::Tile, CapyButton::Pill, CapyButton::Response, CapyButton::ResponseSuggested, CapyButton::WindowClose] {
                assert_eq!(theme.button_style(class, SurfaceTone::Opaque, Interaction::default()).shape, corner);
            }
            for class in [CapyButton::CircleIcon, CapyButton::Chip] {
                assert_eq!(theme.button_style(class, SurfaceTone::Opaque, Interaction::default()).shape, ctk_scene::ShapeKind::Circle);
            }
            for class in [CapyDialog::Modal, CapyDialog::Manager, CapyDialog::Alert, CapyDialog::Sheet, CapyDialog::Floating, CapyDialog::FloatingSheet, CapyDialog::Search] {
                assert_eq!(theme.dialog_style(class, SurfaceTone::Opaque, Interaction::default()).shape, corner);
            }
            for class in [CapyToggle::Panel, CapyToggle::Row] {
                assert_eq!(theme.toggle_style(class, SurfaceTone::Opaque, Interaction::default()).shape, corner);
            }
        }
    }

    #[test]
    fn text_buttons_are_capsules_while_icon_buttons_keep_their_class_radius() {
        use ctk_scene::{Radii, Rect};
        let theme = CapyTheme::light_default();
        let (text, icon) = (Rect::new(10.0, 10.0, 120.0, 34.0), Rect::new(10.0, 10.0, 34.0, 34.0));
        for class in [CapyButton::Standard, CapyButton::Accent, CapyButton::Destructive, CapyButton::Ghost, CapyButton::GhostDestructive,
            CapyButton::Raised, CapyButton::Secondary, CapyButton::SecondaryDestructive, CapyButton::AlertControl, CapyButton::Suggested,
            CapyButton::Response, CapyButton::ResponseSuggested, CapyButton::PanelAction, CapyButton::CompactAction] {
            let (labelled, _) = components::capture([200.0, 60.0], |ctx| ctk::Button::new(class, text).label("Cancel").paint_declared(ctx, &theme));
            assert_eq!(labelled.radii, Radii::uniform(17.0), "{class:?} text button");
            let (iconic, _) = components::capture([200.0, 60.0], |ctx| ctk::Button::new(class, icon).icon("list-add-symbolic").paint_declared(ctx, &theme));
            let radius = theme.button_style(class, SurfaceTone::Opaque, Interaction::NONE).radius.min(17.0);
            assert_eq!(iconic.radii, Radii::uniform(radius), "{class:?} icon button");
        }
        let dropdown = theme.menu_button_style(CapyMenuButton::Secondary, SurfaceTone::Opaque, Interaction::NONE);
        assert!(dropdown.radius >= text.height * 0.5, "the gallery file dropdown matches its pill neighbours");
    }

    #[test]
    fn panel_dropdowns_share_the_add_filter_fill_in_every_state() {
        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            for state in [Interaction::NONE, Interaction::HOVER, Interaction::PRESSED, Interaction::SELECTED, Interaction::DISABLED] {
                let fill = |class| theme.menu_button_style(class, SurfaceTone::Opaque, state).fill;
                for class in [CapyMenuButton::ChoiceField, CapyMenuButton::ChoiceMenu] {
                    assert_eq!(fill(class), fill(CapyMenuButton::Standard), "{class:?} {state:?} dark={}", theme.palette.dark);
                }
            }
        }
    }

    #[test]
    fn dropdowns_and_submenus_share_one_gap_from_their_opener_while_pointer_menus_keep_room_for_the_arrow() {
        let theme = CapyTheme::light_default();
        let gap = theme.popup_menu_style(CapyMenu::ChoiceList, None).anchor_gap;
        for class in [CapyMenu::Context, CapyMenu::Visibility, CapyMenu::ChoiceList, CapyMenu::Dropdown, CapyMenu::Phone] {
            let style = theme.popup_menu_style(class, None);
            assert_eq!((style.anchor_gap, style.submenu_gap, style.has_pointer), (gap, gap, false), "{class:?}");
        }
        let (dropdown, button) = (theme.popup_menu_style(CapyMenu::Dropdown, None), theme.popup_menu_style(CapyMenu::Button, None));
        assert_eq!(dropdown.anchor_align, theme.popup_menu_style(CapyMenu::ChoiceList, None).anchor_align);
        assert_eq!((dropdown.row_height, dropdown.label_list, dropdown.check_row.is_some(), dropdown.min_width), (button.row_height, button.label_list, button.check_row.is_some(), button.min_width));
        let pointer = theme.popup_menu_style(CapyMenu::Button, None);
        assert!(pointer.has_pointer && pointer.anchor_gap > gap && pointer.submenu_gap == gap);
    }

    #[test]
    fn popup_menu_uses_native_rows_foreground_and_anchored_outline_in_both_themes() {
        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            let style = theme.popup_menu_style(CapyMenu::Context, Some(layer_ui::MenuTarget::Button.presentation()));
            assert_eq!((style.row_height, style.pad_x, style.item_pad_x, style.shortcut_gap), (32., 7., 12., 12.));
            assert_eq!(style.surface_shape, ctk_scene::ShapeKind::Squircle);
            assert_eq!(style.text_color, theme.palette.view_foreground);
            assert_eq!(style.separator_color, theme.palette.border);
            assert_eq!(style.submenu_color.0[3], style.text_color.0[3] * 0.30);
            assert_eq!(style.icon_size, 16.);
            assert_eq!(style.shortcut_color.0[3], style.text_color.0[3] * theme.metrics.form.dim_opacity);
            let disabled = theme.menu_style(CapyMenu::Context, SurfaceTone::Opaque, Interaction::DISABLED);
            assert_eq!(disabled.text_color.0[3], style.text_color.0[3] * 0.5);
            assert_eq!(disabled.shortcut_color.0[3], style.shortcut_color.0[3] * 0.5);
            assert!(!theme.popup_menu_style(CapyMenu::Context, Some(layer_ui::MenuTarget::LayerRow.presentation())).has_pointer);
            assert!(style.has_pointer);
            assert_eq!(style.surface.border, theme.surface_style(CapySurface::Sheet, SurfaceTone::Opaque).border);
        }
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn the_window_outline_follows_each_rounded_window_corner_as_fully_as_its_edges() {
        use ctk::{Component, Components, SceneAssembly, WindowControlShape};
        use ctk_scene::{Rect, SceneTransaction, Size, TransformTree};
        const VIEWPORT: [f32; 2] = [96., 64.];
        struct Window(f32, WindowControlShape);
        impl Component for Window {
            type Key = u8;
            type BuildCtx<'a> = CapyTheme;
            type EventCtx<'a> = ();
            type Target = ();
            type Msg = ();
            fn key(&self) -> u8 { 0 }
            fn build(&mut self, inputs: &mut ctk::BuildInputs<'_, '_, Self>, ctx: &mut ctk::PaintCtx<'_, (), u8>) {
                let theme = inputs.current_frame();
                ctx.declare(Rect::new(0., 0., VIEWPORT[0], VIEWPORT[1])).fill(Color([0., 0., 0., 1.])).finish();
                theme.paint_window_outline(ctx, VIEWPORT, self.0, self.1);
            }
        }
        let cases = [(ctk::FLOATING_WINDOW_CORNER_RADIUS, WindowControlShape::Disc), (ctk::BREEZE_WINDOW_CORNER_RADIUS, WindowControlShape::Breeze)];
        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            for (radius, shape) in cases {
                for scale in [1., 2.] {
                    let mut components = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
                    components.push(Window(radius, shape));
                    let mut assembly = SceneAssembly::new(TransformTree::new(), VIEWPORT, scale, radius, ctk_scene::CornerCurve::SQUIRCLE);
                    components.build_scene(&theme, VIEWPORT, scale, &mut assembly.splice_target());
                    let mut tx = SceneTransaction::empty(Size::new(VIEWPORT[0], VIEWPORT[1]), scale);
                    *std::sync::Arc::make_mut(&mut tx.display_list) = assembly.list;
                    let extent = VIEWPORT.map(|side| (side * scale) as u32);
                    let pixels = crate::color_shaders::gpu_tests::render_scene(extent, &tx, None);
                    let ink = |x: u32, y: u32| -> f32 {
                        let i = ((y * extent[0] + x) * 4) as usize;
                        pixels[i..i + 3].iter().map(|&c| f32::from(c)).sum()
                    };
                    let (r, width) = (radius * scale, scale);
                    let edge: f32 = (0..(4. * scale) as u32).map(|y| ink(extent[0] / 2, y)).sum();
                    let arc = edge * std::f32::consts::FRAC_PI_2 * (r - width / 2.);
                    let side = r.ceil() as u32;
                    for (flip_x, flip_y) in [(false, false), (true, false), (false, true), (true, true)] {
                        let corner: f32 = (0..side).flat_map(|y| (0..side).map(move |x| (x, y)))
                            .map(|(x, y)| ink(if flip_x { extent[0] - 1 - x } else { x }, if flip_y { extent[1] - 1 - y } else { y }))
                            .sum();
                        let case = format!("dark={} {shape:?} r={radius} at {scale}x, corner flipped {flip_x},{flip_y}", theme.palette.dark);
                        assert!(edge > 0., "{case}: the straight edge shows the outline");
                        assert!((0.6..1.2).contains(&(corner / arc)), "{case}: the corner shows {:.2} of the outline the edges show along the same length", corner / arc);
                    }
                }
            }
        }
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn popup_body_and_both_pointer_slopes_share_one_stroked_outline() {
        use ctk::{PopupItemSpec, PopupStack};
        use ctk_scene::{DrawCmd, Rect};
        let opaque_theme = |kind: layer_ui::Theme| {
            let pal = layer_ui::Settings { transparency: layer_ui::Transparency::Off, ..layer_ui::Settings::default() }
                .palette(kind, layer_ui::Platform::Gtk, None);
            CapyTheme::from_palette(&pal, kind == layer_ui::Theme::Dark)
        };
        for (theme, class) in [opaque_theme(layer_ui::Theme::Light), opaque_theme(layer_ui::Theme::Dark)].into_iter()
            .flat_map(|theme| [CapyMenu::Button, CapyMenu::ChoiceList].map(|class| (theme, class))) {
            let mut style = theme.popup_menu_style(class, None);
            style.surface.border = ctk::Border::new(theme.palette.popover_border, 1.0);
            let anchor = Rect::new(53., 11., 61., 26.);
            let mut menus = PopupStack::new(ctk_scene::CornerCurve::SQUIRCLE);
            menus.set_viewport(Rect::new(0., 0., 300., 200.));
            menus.open_menu((), String::new(), vec![vec![PopupItemSpec::command("Open", Some(()))]], anchor, &style, 1);
            let cx = (anchor.x + anchor.width/2.).floor();
            let base = anchor.max_y() + style.anchor_gap;
            let monitor = ctk_render::ChromeOutput { primaries: ctk_render::OutputPrimaries::Srgb, transfer: ctk_render::OutputTransfer::Gamma22 };
            for (scale, output) in [(1., Some(monitor)), (1., None), (1.25, None), (2., None)] {
                let tx = menus.menu_scene(class, scale, &theme).unwrap();
                let extent = [300.0, 200.0].map(|v| (v*scale).ceil() as u32);
                let pixels = crate::color_shaders::gpu_tests::render_scene(extent, &tx, output);
                let at = |x: f32, y: f32| {
                    let i = (((y*scale) as usize)*extent[0] as usize+(x*scale) as usize)*4;
                    std::array::from_fn::<_, 4, _>(|k| f32::from(pixels[i+k]))
                };
                let fill = at(cx, base+3.);
                let over_fill = |p: [f32; 4]| std::array::from_fn::<_, 3, _>(|k| p[k]+fill[k]*(1.-p[3]/255.));
                let raw = at(cx+28., base);
                assert!(raw[3] > 0. && raw[3] < 225., "transparent border over its exterior at {scale}×: {raw:?}");
                let border = over_fill(raw);
                let contrast = |p: [f32; 3]| (0..3).map(|k| (p[k]-fill[k])*(border[k]-fill[k])).sum::<f32>();
                assert!(contrast(border) > 30., "body stroke {border:?}, fill {fill:?}");
                if !style.has_pointer {
                    assert_eq!(at(cx, base), raw, "the plain popup uses the same translucent border");
                    continue;
                }
                assert_eq!(at(cx, base), fill, "a stroke crossed the pointer base at {scale}×");
                if scale == 1. {
                    let (backdrop, inner) = if fill[0] > 128. { (182., 236.) } else { (54., 67.) };
                    let on_backdrop = |x, y| { let p = at(x, y); p[0] + backdrop * (1. - p[3]/255.) };
                    let left = [6.5, 5.5, 4.5, 3.5].map(|dx| on_backdrop(cx - dx, base - 5.5));
                    let right = [6.5, 5.5, 4.5, 3.5].map(|dx| on_backdrop(cx + dx, base - 5.5));
                    for (side, actual) in [(-1., left), (1., right)] {
                        assert!(actual.windows(2).all(|w| w[0] < w[1]), "tip slope {side} on {output:?} must ramp monotonically: {actual:?}");
                        assert!((actual[3] - inner).abs() <= 4., "tip slope {side} interior on {output:?}: {actual:?}, expected ~{inner}");
                    }
                    assert!(left.iter().zip(right).all(|(l, r)| (l - r).abs() <= 1.5), "both pointer slopes match symmetrically on {output:?}: {left:?} vs {right:?}");
                    let apex = [cx-0.5, cx+0.5].map(|x| on_backdrop(x, base-style.anchor_gap+0.5));
                    assert!((apex[0] - apex[1]).abs() <= 1.5 && apex[0] < inner, "tip apex is symmetric on {output:?}: {apex:?}");
                }
                for sign in [-1., 1.] {
                    for rise in [4., 7., 9.] {
                        let edge = cx+sign*(style.anchor_gap-rise);
                        let strongest = [-1., 0., 1., 2.].map(|i| at(edge-sign*i/scale, base-rise))
                            .into_iter().map(over_fill).map(contrast).fold(0., f32::max);
                        assert!(strongest >= 0.4*contrast(border), "missing slope at {edge}, {} on {scale}×", base-rise);
                    }
                }
                let face_count = tx.display_list.commands.iter().filter(|cmd| {
                    let box_ = cmd.world_bounds(&tx.transforms);
                    !matches!(cmd, DrawCmd::ShadowSdf { .. }) && box_.contains([cx, base-style.anchor_gap+1.])
                        && box_.contains([cx, base+style.anchor_gap+1.])
                }).count();
                assert_eq!(face_count, 1, "one closed contour must cross the join");
            }
        }
    }

    #[test]
    fn popup_rows_match_native_hover_pressed_and_checked_states() {
        for theme in [CapyTheme::dark_default(), CapyTheme::light_default()] {
            for class in [CapyMenu::Button, CapyMenu::ChoiceList] {
                let fill = |state| theme.menu_style(class, SurfaceTone::Opaque, state).item_fill;
                let fg = theme.palette.view_foreground;
                for (state, alpha) in [(Interaction::SELECTED, 0.), (Interaction::HOVER, 0.10), (Interaction::PRESSED, 0.19)] {
                    assert_eq!(fill(state), fg.with_alpha(fg.0[3] * alpha));
                }
            }
        }
    }

    #[test]
    fn layer_ui_kit_single_source_and_state_boundary_scan() {
        ui_boundary::scan();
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
            (m.prop_toggle_width, 44.0),
            (m.prop_toggle_height, 26.0),
            (m.prop_toggle_knob_diameter, 20.0),
            (m.dirty_expand_pad, 4.0),
            (m.layer_row_height, 40.0),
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
            assert!(header.contrast.is_some_and(|contrast| contrast.fallback == theme.palette.surround && contrast.rule.step.is_none()));
            assert!(panel.contrast.is_some_and(|contrast| contrast.rule.step.is_some_and(|step| step.mode == ctk_scene::StepMode::Fixed) && !contrast.rule.probes()),
                "panel bodies step in one fixed direction without probing");
            assert_eq!(theme.surface_style(CapySurface::Overlay, SurfaceTone::Glass).contrast, None);
            assert_eq!(header.border.width, 0.0);

            let slider = theme.slider_style(CapySlider::Labeled, SurfaceTone::Opaque, Interaction::NONE);
            assert_eq!(slider.track_height, 4.0);
            assert_eq!(slider.thumb_diameter, 0.0);

            let wc_idle = theme.window_controls_style(CapyWindowControl::Standard, ctk::WindowControlButton::Minimize, ctk::WindowControlShape::Disc, SurfaceTone::Opaque, Interaction::NONE);
            let wc_hov = theme.window_controls_style(CapyWindowControl::Standard, ctk::WindowControlButton::Minimize, ctk::WindowControlShape::Disc, SurfaceTone::Opaque, Interaction::HOVER);
            let wc_pre = theme.window_controls_style(CapyWindowControl::Standard, ctk::WindowControlButton::Minimize, ctk::WindowControlShape::Disc, SurfaceTone::Opaque, Interaction::PRESSED);
            let wc_foc = theme.window_controls_style(CapyWindowControl::Standard, ctk::WindowControlButton::Minimize, ctk::WindowControlShape::Disc, SurfaceTone::Opaque, Interaction::FOCUS_VISIBLE);
            let wc_dis = theme.window_controls_style(CapyWindowControl::Standard, ctk::WindowControlButton::Minimize, ctk::WindowControlShape::Disc, SurfaceTone::Opaque, Interaction::DISABLED);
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
        let header_glass = light.palette.header_glass.unwrap();
        assert_eq!(header_glass.switcher.headroom, 0.0);
        assert!(header_glass.switcher.step.is_some_and(|step| step.mode == ctk_scene::StepMode::SurroundOnly && step.prefer == ctk_scene::StepDirection::AwayFromInk));
        assert!(!header_glass.switcher.probes());
        assert!(header_glass.hover.probes());
        let dark_glass = dark.palette.header_glass.unwrap();
        assert_eq!((dark_glass.switcher.headroom, dark_glass.switcher.chroma_cut, dark_glass.switcher.floor),
            (dark_glass.panel.headroom, dark_glass.panel.chroma_cut, dark_glass.pill.floor));
        assert!(dark_glass.switcher.step.is_some_and(|step| step.mode == ctk_scene::StepMode::SurroundOnly
            && dark_glass.panel.step.is_some_and(|panel| (step.magnitude, step.prefer) == (panel.magnitude, panel.prefer))));
        assert_eq!((glass_doc.tab_fill, glass_doc.selected_contrast.map(|fill| fill.rule)), (Color::TRANSPARENT, Some(header_glass.panel)));
        assert_eq!(glass_doc.text.weight, 600.0, "the selected drawing tab is told apart by its semibold title too");
        let strip = |theme: &CapyTheme| theme.tab_bar_style(CapyTabBar::Dock, SurfaceTone::Opaque, Interaction::NONE).strip_contrast;
        assert!(strip(&light).is_some());
        assert_eq!(strip(&light.with_opaque_panels()), None, "opaque panels keep a plain tab strip");
    }

    #[test]
    fn dark_switcher_glass_matches_panel_over_background_while_light_and_dock_strip_stay_unchanged() {
        use layer_ui::{HexColor, Transparency};
        let close3 = |a: [f32; 3], b: [f32; 3], tol: f32| (0..3).all(|i| (a[i] - b[i]).abs() <= tol);
        let dark_bases = [
            Theme::Dark.base_choices()[0],
            Theme::Dark.base_choices()[1],
            Theme::Dark.base_choices()[2],
            Theme::Dark.base_choices()[3],
            HexColor([0; 3]),
            HexColor([0x20, 0x30, 0x48]),
        ];
        for (theme, bases) in [(Theme::Dark, dark_bases.as_slice()), (Theme::Light, Theme::Light.base_choices().as_slice())] {
            for &base in bases {
                for transparency in [Transparency::Off, Transparency::Low, Transparency::Medium, Transparency::High] {
                    let mut settings = Settings { transparency, ..Settings::default() };
                    if theme == Theme::Dark { settings.dark_base = base } else { settings.light_base = base }
                    let pal = settings.palette(theme, Platform::Gtk, None);
                    for hc in [false, true] {
                        let t = CapyTheme::from_palette(&pal, theme == Theme::Dark).with_high_contrast(hc);
                        let c = t.palette;
                        let case = format!("{theme:?} {base} {transparency:?} hc={hc}");
                        let panel = t.surface_style(CapySurface::Panel, SurfaceTone::Glass);
                        let switcher = t.surface_style(CapySurface::HeaderWorkspaces, SurfaceTone::Glass);
                        let menu = t.surface_style(CapySurface::MenuWorkspaces, SurfaceTone::Glass);
                        let strip = t.tab_bar_style(CapyTabBar::Dock, SurfaceTone::Glass, Interaction::NONE).strip_contrast;
                        for related in [CapySurface::BubbleFace, CapySurface::BubbleHalo, CapySurface::BubbleReadout] {
                            let style = t.surface_style(related, SurfaceTone::Glass);
                            assert_eq!((style.tint, style.contrast), (switcher.tint, switcher.contrast), "{case}: {related:?} shares switcher glass");
                        }
                        if theme == Theme::Dark {
                            assert_eq!(switcher.tint, panel.tint, "{case}: dark switcher tint matches panel");
                            assert_eq!(menu.tint, panel.tint, "{case}: dark menu switcher tint matches panel");
                            let sw_comp = c.surround.alpha_over(switcher.tint, switcher.tint.0[3]);
                            let panel_comp = c.surround.alpha_over(panel.tint, panel.tint.0[3]);
                            assert_eq!(sw_comp, panel_comp, "{case}: dark switcher glass composite matches panel");
                            match (switcher.contrast, panel.contrast, strip) {
                                (Some(sw_fill), Some(panel_fill), Some(strip_fill)) => {
                                    assert_eq!(sw_fill.fallback, panel_fill.fallback, "{case}: dark switcher fallback matches panel");
                                    assert_eq!(sw_fill.rule.floor, c.header_glass.unwrap().pill.floor, "{case}: dark switcher keeps the pill floor");
                                    assert_eq!(sw_fill.rule.step.unwrap().mode, ctk_scene::StepMode::SurroundOnly, "{case}");
                                    assert_eq!(panel_fill.rule.step.unwrap().mode, ctk_scene::StepMode::Fixed, "{case}");
                                    let expected = ctk_scene::GlassContrast {
                                        floor: sw_fill.rule.floor,
                                        step: panel_fill.rule.step.map(|step| ctk_scene::ContrastStep { mode: ctk_scene::StepMode::SurroundOnly, ..step }),
                                        ..panel_fill.rule
                                    };
                                    assert_eq!(sw_fill.rule, expected, "{case}: dark switcher rule matches panel except mode and floor");
                                    let contrast = pal.glass.contrast.unwrap();
                                    let resting = (contrast.ink - pal.bg.oklab()[0] as f32).max(contrast.gap);
                                    let panel_depth = resting - contrast.panel_toward;
                                    assert!(panel_depth >= sw_fill.rule.floor && panel_depth >= panel_fill.rule.floor,
                                        "{case}: panel resting depth {panel_depth} must sit at or above both floors ({}, {})", sw_fill.rule.floor, panel_fill.rule.floor);
                                    let strip_step = strip_fill.rule.step.expect("strip stepped");
                                    assert_eq!((strip_step.prefer, strip_fill.fallback), (ctk_scene::StepDirection::AwayFromInk, c.tabbar_opaque), "{case}: dock strip keeps tab bar side");
                                }
                                (None, None, None) => {
                                    assert_eq!(switcher.tint, c.panel_opaque, "{case}: dark Off switcher is opaque panel");
                                }
                                other => panic!("{case}: mismatched contrast presence: {other:?}"),
                            }
                        } else {
                            let bg = pal.bg.0.map(|v| f32::from(v) / 255.0);
                            let tabbar = pal.tabbar.0.map(|v| f32::from(v) / 255.0);
                            let want_mix = if transparency.enabled() {
                                [0, 1, 2].map(|i| tabbar[i] * 0.75 + bg[i] * 0.25)
                            } else {
                                tabbar
                            };
                            let sw_comp = c.surround.alpha_over(switcher.tint, switcher.tint.0[3]);
                            assert!(close3([sw_comp.0[0], sw_comp.0[1], sw_comp.0[2]], want_mix, 1.0 / 255.0),
                                "{case}: light switcher composite {sw_comp:?} != {want_mix:?}");
                            match (switcher.contrast, strip) {
                                (Some(sw_fill), Some(strip_fill)) => {
                                    let sw_step = sw_fill.rule.step.expect("light switcher stepped");
                                    let strip_step = strip_fill.rule.step.expect("light strip stepped");
                                    assert_eq!(sw_step, ctk_scene::ContrastStep {
                                        magnitude: pal.glass.contrast.unwrap().switcher,
                                        prefer: ctk_scene::StepDirection::AwayFromInk,
                                        mode: ctk_scene::StepMode::SurroundOnly,
                                    }, "{case}: light switcher keeps tab bar step");
                                    assert_eq!((sw_fill.rule.headroom, sw_fill.rule.chroma_cut, sw_fill.fallback), (0.0, 0.0, c.tabbar_opaque), "{case}: light switcher unchanged");
                                    assert_eq!((strip_step.prefer, strip_step.magnitude, strip_fill.fallback),
                                        (ctk_scene::StepDirection::AwayFromInk, sw_step.magnitude, c.tabbar_opaque), "{case}: light dock strip unchanged");
                                }
                                (None, None) => {
                                    assert_eq!(switcher.tint, c.tabbar_opaque, "{case}: light Off switcher is opaque tab bar");
                                }
                                other => panic!("{case}: mismatched light contrast presence: {other:?}"),
                            }
                        }
                    }
                }
            }
        }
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
                let tip = theme.tooltip_style(CapyClass, tone);
                assert!(contrast_ratio(btn.text_color, surface.tint) >= 4.5);
                assert!(contrast_ratio(accent_btn.text_color, accent_btn.fill) >= 3.0);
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
        assert_ne!(swapped.toggle_style(CapyToggle::Panel, SurfaceTone::Opaque, Interaction::SELECTED).track_fill, dark.palette.accent);
        assert_ne!(swapped.checkbox_style(CapyCheckbox::Standard, SurfaceTone::Opaque, Interaction::SELECTED).box_fill, dark.palette.accent);
        assert_ne!(swapped.segmented_style(CapySegmented::Linked, SurfaceTone::Opaque, Interaction::SELECTED).item_fill, dark.palette.accent);
        assert_ne!(swapped.menu_button_style(CapyMenuButton::Standard, SurfaceTone::Opaque, Interaction::NONE).text_color, dark.palette.text);
        assert_ne!(swapped.text_input_style(CapyTextInput::Field, ctk::TextFieldKind::Text, SurfaceTone::Opaque, Interaction::FOCUSED).fill, dark.palette.text_input_fill);
        assert_ne!(swapped.tab_bar_style(CapyTabBar::Dock, SurfaceTone::Opaque, Interaction::SELECTED).tab_fill, dark.palette.surface);
        assert_ne!(swapped.scrollbar_style(CapyClass, SurfaceTone::Opaque, Interaction::NONE).thumb_fill, dark.palette.secondary_text);
        assert_ne!(swapped.separator_style(CapySeparator::Border, SurfaceTone::Opaque).color, dark.palette.border);
        assert_ne!(swapped.menu_style(CapyMenu::Context, SurfaceTone::Opaque, Interaction::NONE).surface.tint, dark.palette.surface);
        assert_ne!(swapped.tooltip_style(CapyClass, SurfaceTone::Opaque).surface_fill, dark.palette.popup_surface);
        assert_ne!(swapped.dialog_style(CapyDialog::Modal, SurfaceTone::Opaque, Interaction::NONE).surface_fill, dark.palette.surface);
        assert_ne!(swapped.toast_style(CapyToast::Info, SurfaceTone::Opaque).fill, dark.palette.surface);
        assert_ne!(swapped.window_controls_style(CapyWindowControl::Standard, ctk::WindowControlButton::Minimize, ctk::WindowControlShape::Disc, SurfaceTone::Opaque, Interaction::NONE).icon_color, dark.palette.text);
        assert_ne!(swapped.surface_style(CapySurface::Panel, SurfaceTone::Glass).tint, dark.palette.surface);
    }

    #[test]
    fn sidebar_pane_header_icons_use_the_sidebar_ink() {
        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            let icon = |class| theme.button_style(class, SurfaceTone::Opaque, Interaction::NONE).icon_color;
            assert_eq!(icon(CapyButton::PaneHeader), theme.palette.view_foreground);
            assert_eq!(icon(CapyButton::Header), theme.palette.text);
        }
    }

    #[test]
    fn dialog_checks_are_adwaita_checks_and_panel_checks_stay_compact() {
        use layer_ui::squircle_radius as squircle;
        let theme = CapyTheme::light_default();
        let [dialog, panel, compact] = [CapyCheckbox::Dialog, CapyCheckbox::Standard, CapyCheckbox::Compact]
            .map(|class| theme.checkbox_style(class, SurfaceTone::Opaque, Interaction::NONE));
        assert_eq!((dialog.box_size, dialog.box_radius, dialog.check_size), (20.0, squircle(6.0), 14.0));
        assert_eq!((panel.box_size, panel.box_radius), (16.0, squircle(4.0)));
        assert_eq!((compact.box_size, compact.box_radius, compact.label_text), (16.0, squircle(4.0), theme.metrics.typography.caption));

        let mut dark = CapyTheme::dark_default();
        for theme in [theme, dark] {
            let [rest, hover, press] = [Interaction::NONE, Interaction::HOVER, Interaction::PRESSED]
                .map(|state| theme.checkbox_style(CapyCheckbox::Strip, SurfaceTone::Opaque, state));
            assert_eq!((rest.box_size, rest.box_radius, rest.label_text), (16.0, panel.box_radius, theme.metrics.typography.caption));
            assert!((rest.box_border.color.0[3] - 0.32).abs() < 0.01);
            assert!(hover.box_border.color.0[3] > rest.box_border.color.0[3]);
            assert!(press.box_fill.0[3] > hover.box_border.color.0[3]);
        }
        assert!((compact.box_border.color.0[3] - 0.15).abs() < 0.01);
        dark.high_contrast = true;
        assert!(dark.checkbox_style(CapyCheckbox::Strip, SurfaceTone::Opaque, Interaction::NONE).box_border.color.0[3] >= 0.99);
    }

    #[test]
    fn disabled_buttons_fade_as_a_whole_like_gtk() {
        let theme = CapyTheme::light_default();
        for class in [CapyButton::ResponseSuggested, CapyButton::Response, CapyButton::Raised, CapyButton::Standard] {
            let [on, off] = [Interaction::NONE, Interaction::DISABLED].map(|state| theme.button_style(class, SurfaceTone::Opaque, state));
            let half = |color: ctk_scene::Color| color.with_alpha(color.0[3] * 0.5);
            assert_eq!((off.text_color, off.icon_color, off.fill), (half(on.text_color), half(on.icon_color), half(on.fill)), "{class:?}");
        }
    }

    #[test]
    fn canvas_panel_sheets_are_alerts_without_a_scrim() {
        let theme = CapyTheme::light_default();
        let [alert, sheet] = [CapyDialog::Alert, CapyDialog::Sheet].map(|class| theme.dialog_style(class, SurfaceTone::Opaque, Interaction::NONE));
        assert_eq!((sheet.radius, sheet.response_height, sheet.heading, sheet.body, sheet.heading_color, sheet.body_color),
            (alert.radius, alert.response_height, alert.heading, alert.body, alert.heading_color, alert.body_color));
        assert_eq!(sheet.scrim, ctk_scene::Color::TRANSPARENT);
    }

    #[test]
    fn dialog_entries_are_borderless_and_read_the_shared_field_tokens() {
        let f = layer_ui::FIELD_METRICS;
        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            let entry = |class| theme.text_input_style(class, ctk::TextFieldKind::Text, SurfaceTone::Opaque, Interaction::NONE);
            let page_button = theme.button_style(CapyButton::Raised, SurfaceTone::Opaque, Interaction::NONE).fill;
            let alert_pad = theme.metrics.form.alert_entry_pad;
            for (input, fill, radius, pad) in [
                (CapyTextInput::Page, page_button, layer_ui::squircle_radius(f.dialog_radius), 9.0),
                (CapyTextInput::Alert, theme.dialog_field_fill(), theme.metrics.radius.control, alert_pad),
            ] {
                let style = entry(input);
                assert_eq!((style.fill, style.border, style.radius, style.pad_x, style.height), (fill, ctk::Border::NONE, radius, pad, f.dialog_height));
            }
            let text = theme.palette.text;
            assert_eq!(theme.dialog_field_fill(), text.with_alpha(text.0[3] * f.fill_opacity));
        }
    }

    #[test]
    fn a_disabled_slider_or_switch_fades_as_a_whole_in_the_brush_editor_only() {
        use ctk::{SliderCatalog, ToggleCatalog};
        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            let fade = theme.metrics.form.disabled_opacity;
            let slider = |class, state| { let s = theme.slider_style(class, SurfaceTone::Glass, state); [s.track_fill.0, s.track_filled.0] };
            let faded = |color: [f32; 4]| [color[0], color[1], color[2], color[3] * fade];
            assert_eq!(slider(CapySlider::Editor, Interaction::NONE), slider(CapySlider::BrushSettings, Interaction::NONE));
            assert_eq!(slider(CapySlider::Editor, Interaction::DISABLED), slider(CapySlider::Editor, Interaction::NONE).map(faded));
            assert_eq!(slider(CapySlider::BrushSettings, Interaction::DISABLED), slider(CapySlider::BrushSettings, Interaction::NONE));
            for on in [Interaction::NONE, Interaction::SELECTED] {
                let toggle = |class, state| theme.toggle_style(class, SurfaceTone::Glass, state);
                assert_eq!(toggle(CapyToggle::Editor, on), toggle(CapyToggle::Panel, on));
                let colors = |style: ctk::ToggleStyle| [style.track_fill.0, style.knob_fill.0, style.knob_shadow.color.0];
                assert_eq!(colors(toggle(CapyToggle::Editor, on | Interaction::DISABLED)), colors(toggle(CapyToggle::Editor, on)).map(faded));
                assert_ne!(toggle(CapyToggle::Panel, on | Interaction::DISABLED), toggle(CapyToggle::Editor, on | Interaction::DISABLED));
            }
        }
    }

    #[test]
    fn focused_entries_ring_at_half_accent_without_an_accent_border() {
        let f = layer_ui::FIELD_METRICS;
        let theme = CapyTheme::light_default();
        for class in [CapyTextInput::Field, CapyTextInput::Page, CapyTextInput::Alert] {
            let rest = theme.text_input_style(class, ctk::TextFieldKind::Text, SurfaceTone::Opaque, Interaction::NONE);
            let hover = theme.text_input_style(class, ctk::TextFieldKind::Text, SurfaceTone::Opaque, Interaction::HOVER);
            let focused = theme.text_input_style(class, ctk::TextFieldKind::Text, SurfaceTone::Opaque, Interaction::FOCUSED);
            let disabled = theme.text_input_style(class, ctk::TextFieldKind::Text, SurfaceTone::Opaque, Interaction::DISABLED);
            assert_eq!((rest.focus_ring, hover.fill, focused.border), (None, rest.fill, ctk::Border::NONE));
            let ring = focused.focus_ring.unwrap();
            assert_eq!((ring.color, ring.width, ring.offset), (theme.palette.standalone_accent.with_alpha(f.focus_ring_opacity), f.focus_ring_width, -f.focus_ring_width));
            assert_eq!((focused.caret_width, focused.selection_fill), (f.caret_width, theme.palette.accent.with_alpha(f.selection_opacity)));
            assert_eq!(disabled.fill.0[3], rest.fill.0[3] * f.disabled_opacity);
            assert_eq!((rest.error_border.width, rest.error_border.color), (f.error_width, ctk_scene::Color::rgba(0xee as f32 / 255.0, 0x55 as f32 / 255.0, 0x55 as f32 / 255.0, 1.0)));
        }
        let field = theme.text_input_style(CapyTextInput::Field, ctk::TextFieldKind::Text, SurfaceTone::Opaque, Interaction::NONE);
        assert_eq!((field.radius, field.height), (theme.metrics.radius.control, layer_ui::PANEL_CONTROL_METRICS.control_height));
        let search = theme.text_input_style(CapyTextInput::Field, ctk::TextFieldKind::Search, SurfaceTone::Opaque, Interaction::FOCUSED);
        assert_eq!((search.height, search.icon.map(|icon| icon.1)), (f.dialog_height, Some(f.icon_size)));
    }

    #[test]
    fn page_dialog_buttons_use_the_control_fill_and_alert_buttons_the_native_fill() {
        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            let fill = |class| theme.button_style(class, SurfaceTone::Opaque, Interaction::NONE).fill;
            let page = fill(CapyButton::Raised);
            assert_eq!(page.0[3], 1.0, "page-dialog buttons are the control fill composited over the dialog");
            let bytes = [0, 1, 2].map(|i| (page.0[i] * 255.0).round() as u8);
            let gtk: [u8; 3] = if theme.palette.dark { [63, 63, 63] } else { [217, 217, 220] };
            assert!(bytes.iter().zip(gtk).all(|(a, b)| a.abs_diff(b) <= 1), "{bytes:?} is GTK's {gtk:?}");
            assert_eq!(fill(CapyButton::AlertControl), theme.palette.alert_controls[0]);
            let ink = |class| theme.button_style(class, SurfaceTone::Opaque, Interaction::NONE).text_color;
            assert_eq!((ink(CapyButton::Response), ink(CapyButton::AlertControl)), (theme.palette.view_foreground, theme.palette.view_foreground), "alert buttons use the dialog ink");
            assert_eq!(ink(CapyButton::Raised), theme.palette.text, "page-dialog buttons keep the window ink");
            assert_eq!(fill(CapyButton::Response), theme.palette.alert_controls[0]);
            let choice = theme.menu_button_style(CapyMenuButton::AlertChoice, SurfaceTone::Opaque, Interaction::NONE).fill;
            assert_eq!(choice, theme.dialog_field_fill(), "alert dropdowns share the dialog field fill");
            assert_ne!(theme.palette.alert_controls[0], theme.palette.native_control_fill, "alerts keep Adwaita's dialog ink, panels the window ink");
        }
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

    #[test]
    fn panel_scrollbars_grow_from_3_px_to_the_margin_less_2_centred_on_the_slider_motion_and_fade_out() {
        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            let margin = theme.metrics.spacing.panel_inset;
            for (state, thickness) in [(Interaction::NONE, 3.0), (Interaction::HOVER, margin - 2.0), (Interaction::PRESSED, margin - 2.0)] {
                let style = theme.panel_scrollbar_style(CapyClass, SurfaceTone::Glass, state);
                assert_eq!((style.thickness, style.edge_inset), (thickness, (margin - thickness) * 0.5), "{state:?}");
                assert_eq!((style.transition, style.fade), (Some(theme::SCROLLBAR_SLIDER), Some(theme::SCROLLBAR_FADE)));
            }
        }
    }

    #[test]
    fn drawer_scale_one_keeps_default_tokens_and_layers_metrics() {
        for base in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            let scaled = base.for_drawer(Some(layer_ui::DrawerScale::ONE));
            assert_eq!(scaled.metrics.spacing, base.metrics.spacing);
            assert_eq!(scaled.metrics.radius, ctk::style::RadiusTokens { surface: 26.0, ..base.metrics.radius });
            assert_eq!(scaled.metrics.drawer.row_radius, 18.0);
            assert_eq!(scaled.metrics.drawer.padding, 8.0);
            assert_eq!(scaled.metrics.radius.surface, scaled.metrics.drawer.row_radius + scaled.metrics.drawer.padding);
            assert_eq!(scaled.metrics.icon, base.metrics.icon);
            assert_eq!(scaled.metrics.control_height, base.metrics.control_height);
            assert_eq!(scaled.metrics.drawer.title, base.metrics.drawer.title);
            assert_eq!(scaled.metrics.drawer.title.size, 15.0);
            assert_eq!(scaled.metrics.drawer.title.weight, base.metrics.display.brush_name.weight);
            assert_eq!(
                base.for_drawer(Some(layer_ui::DrawerScale::from_tile_height(48.0))).metrics.drawer.title.size,
                20.0,
            );
            assert_eq!(
                base.for_drawer(Some(layer_ui::DrawerScale::from_tile_height(72.0))).metrics.drawer.title.size,
                30.0,
            );
            assert_eq!(scaled.metrics.layer_row_height, base.metrics.layer_row_height);
            assert_eq!(scaled.metrics.drawer.layer_thumb_size, base.metrics.drawer.layer_thumb_size);
            assert_eq!(scaled.metrics.drawer.layer_edge_inset, base.metrics.drawer.layer_edge_inset);
            assert_eq!(scaled.metrics.drawer.layer_depth_step, base.metrics.drawer.layer_depth_step);
            assert_eq!(scaled.metrics.drawer.layer_depth_max, base.metrics.drawer.layer_depth_max);
            assert_eq!(scaled.metrics.drawer.layer_mask_link_width, base.metrics.drawer.layer_mask_link_width);
            assert_eq!(scaled.metrics.drawer.layer_type_badge_size, base.metrics.drawer.layer_type_badge_size);
            assert_eq!(scaled.metrics.drawer.layer_type_badge_icon, base.metrics.drawer.layer_type_badge_icon);
            assert_eq!(scaled.metrics.drawer.layer_import_note_badge_size, base.metrics.drawer.layer_import_note_badge_size);
            assert_eq!(scaled.metrics.drawer.layer_disclosure_footer_height, base.metrics.drawer.layer_disclosure_footer_height);
            assert_eq!(scaled.metrics.drawer.palette_tile, base.metrics.drawer.palette_tile);
            assert_eq!(scaled.metrics.drawer.palette_gap, base.metrics.drawer.palette_gap);
            assert_eq!(scaled.metrics.drawer.palette_tile_inset, base.metrics.drawer.palette_tile_inset);
            assert_eq!(components::charts::palette_choice_rows(1, &base.metrics).height(), 26.0);
            assert_eq!(components::charts::palette_choice_rows(1, &scaled.metrics).height(), 36.0);
            assert_eq!(
                components::charts::palette_choice_rows(
                    1,
                    &base.for_drawer(Some(layer_ui::DrawerScale::from_factor(2.0))).metrics,
                )
                .height(),
                72.0,
            );
            assert_eq!(scaled.metrics.field, base.metrics.field);
            assert_eq!(
                scaled.menu_button_style(CapyMenuButton::Standard, SurfaceTone::Glass, Interaction::NONE).metrics,
                base.menu_button_style(CapyMenuButton::Standard, SurfaceTone::Glass, Interaction::NONE).metrics,
            );
            assert_eq!(
                scaled.menu_button_style(CapyMenuButton::Standard, SurfaceTone::Glass, Interaction::NONE).radius,
                base.menu_button_style(CapyMenuButton::Standard, SurfaceTone::Glass, Interaction::NONE).radius,
            );
            assert_eq!(
                scaled.text_input_style(CapyTextInput::Field, ctk::TextFieldKind::Text, SurfaceTone::Glass, Interaction::FOCUSED).radius,
                base.text_input_style(CapyTextInput::Field, ctk::TextFieldKind::Text, SurfaceTone::Glass, Interaction::FOCUSED).radius,
            );
            assert_eq!(
                scaled.text_input_style(CapyTextInput::Field, ctk::TextFieldKind::Search, SurfaceTone::Glass, Interaction::FOCUSED).radius,
                base.text_input_style(CapyTextInput::Field, ctk::TextFieldKind::Search, SurfaceTone::Glass, Interaction::FOCUSED).radius,
            );
            assert!(
                (scaled.text_input_style(CapyTextInput::Field, ctk::TextFieldKind::Search, SurfaceTone::Glass, Interaction::FOCUSED).radius
                    - layer_ui::squircle_radius(layer_ui::FIELD_METRICS.dialog_radius))
                    .abs()
                    < 0.01
            );
            assert_eq!(
                base.for_drawer(Some(layer_ui::DrawerScale::from_factor(2.0)))
                    .text_input_style(CapyTextInput::Field, ctk::TextFieldKind::Search, SurfaceTone::Glass, Interaction::FOCUSED)
                    .radius,
                layer_ui::squircle_radius((layer_ui::FIELD_METRICS.dialog_radius * 2.0).round()),
            );
            assert_eq!(
                base.for_drawer(Some(layer_ui::DrawerScale::from_factor(2.0)))
                    .text_input_style(CapyTextInput::Field, ctk::TextFieldKind::Text, SurfaceTone::Glass, Interaction::FOCUSED)
                    .radius,
                26.0,
            );
        }
    }

    #[test]
    fn drawer_surface_with_style_preserves_supplied_tint_with_and_without_tabs() {
        let theme = CapyTheme::dark_default();
        let tint = Color::rgba(0.85, 0.2, 0.35, 0.72);
        let custom = ctk::GlassSurfaceStyle { tint, ..theme.surface_style(CapySurface::PanelElevated, SurfaceTone::Opaque) };
        let geom = components::surface::DrawerSurfaceGeometry {
            rect: ctk_scene::Rect::new(10.0, 20.0, 200.0, 180.0),
            connection: None,
            radii: ctk_scene::Radii::uniform(12.0),
            content: ctk_scene::Rect::new(10.0, 20.0, 200.0, 180.0),
        };
        for tabs in [false, true] {
            let scene = ctk::SceneAssembly::standalone([400.0, 400.0], 1.0, ctk_scene::CornerCurve::SQUIRCLE, |ctx| {
                let _ = components::surface::drawer_surface_with_style(
                    ctx, &theme, &geom, custom, Some(ctk_scene::GlassMode::ElevatedBlur), false, tabs, ctk_scene::TransformId::ROOT,
                    ctk::SurfaceSlot(0), components::surface::DrawerShellHit::None,
                );
            });
            let panel_tint = scene.display_list.commands.iter().find_map(|cmd| match cmd {
                ctk_scene::DrawCmd::GlassPanel { tint, mode: ctk_scene::GlassMode::ElevatedBlur, .. } => Some(*tint),
                _ => None,
            });
            assert_eq!(panel_tint, Some(tint.0), "tabs={tabs}: supplied style tint must not be overwritten");
        }
    }

    #[test]
    fn menu_style_matches_drawer_sheet_surface_and_resolves_contrast_identically() {
        for kind in [layer_ui::Theme::Light, layer_ui::Theme::Dark] {
            for (transparency, _) in layer_ui::Transparency::CHOICES {
                let settings = layer_ui::Settings { transparency, ..layer_ui::Settings::default() };
                for hc in [false, true] {
                    let theme = CapyTheme::for_theme(&settings, kind, layer_ui::Platform::Gtk).with_high_contrast(hc);
                    for theme in [theme, theme.with_opaque_panels()] {
                        let sheet = theme.surface_style(CapySurface::Sheet, SurfaceTone::Opaque);
                        let menu = theme.menu_style(CapyMenu::Context, SurfaceTone::Opaque, Interaction::NONE);
                        assert_eq!(menu.surface.tint, sheet.tint);
                        assert_eq!(menu.surface.border, sheet.border);
                        assert_eq!(menu.surface.shadow, sheet.shadow);
                        assert_eq!(menu.surface.contrast, sheet.contrast);
                        assert_eq!(menu.surface_glass, Some(ctk_scene::GlassMode::ElevatedBlur));
                        assert_eq!(menu.text_color, theme.palette.view_foreground);
                        assert_eq!(
                            menu.shortcut_color,
                            theme.palette.view_foreground.with_alpha(
                                theme.palette.view_foreground.0[3] * theme.metrics.form.dim_opacity
                            ),
                        );
                    }
                }
            }
        }

        let theme = CapyTheme::dark_default();
        let panel_style = theme.surface_style(CapySurface::Panel, SurfaceTone::Glass);
        assert!(panel_style.contrast.is_some());
        let rect = ctk_scene::Rect::new(20.0, 20.0, 160.0, 120.0);
        let glass_scene = ctk::SceneAssembly::standalone([300.0, 300.0], 1.0, ctk_scene::CornerCurve::SQUIRCLE, |ctx| {
            ctx.glass_surface(rect, ctk_scene::Radii::uniform(panel_style.radius), ctk_scene::ShapeKind::Squircle, panel_style, ctk_scene::GlassMode::CanvasBlur);
        });
        let popover_scene = ctk::SceneAssembly::standalone([300.0, 300.0], 1.0, ctk_scene::CornerCurve::SQUIRCLE, |ctx| {
            ctx.popover_glass(
                ctk_scene::PopupOutline { rect, radius: panel_style.radius, shape: ctk_scene::ShapeKind::Squircle, pointer: None },
                ctk_scene::BackgroundClip::PaddingBox,
                panel_style,
                Some(ctk_scene::GlassMode::CanvasBlur),
            );
        });
        let panel_cmd = glass_scene.display_list.commands.iter().find_map(|c| match c {
            ctk_scene::DrawCmd::GlassPanel { tint, contrast, border_color, border_width, mode, .. } => {
                Some((*tint, *contrast, *border_color, *border_width, *mode))
            }
            _ => None,
        });
        let pop_cmd = popover_scene.display_list.commands.iter().find_map(|c| match c {
            ctk_scene::DrawCmd::Popover { fill, contrast, border_color, border_width, glass, .. } => {
                Some((*fill, *contrast, *border_color, *border_width, glass.unwrap()))
            }
            _ => None,
        });
        assert_eq!(pop_cmd, panel_cmd);
    }
}

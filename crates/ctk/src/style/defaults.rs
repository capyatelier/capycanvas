use ctk_scene::{Color, ShapeKind};

use crate::anim::Transition;
use crate::interaction::Interaction;
use crate::style::{
    Border, ButtonCatalog, ButtonStyle, CheckboxCatalog,
    CheckboxStyle, ColorTokens, DialogCatalog, DialogStyle, FocusRing, GlassSurfaceStyle,
    IconRole, MenuButtonCatalog, MenuButtonMetrics, MenuButtonStyle, MenuCatalog, MenuStyle, ScrollbarCatalog,
    ScrollbarStyle, SegmentedCatalog, SegmentedStyle, SeparatorCatalog, SeparatorStyle, Shadow, BoxShadow,
    SliderCatalog, SliderStyle, SurfaceCatalog, SurfaceTone, TabBarCatalog, TabBarStyle,
    TextInputCatalog, TextInputStyle, ToastCatalog, ToastStyle, ToggleCatalog, ToggleStyle,
    Tokens, TooltipCatalog, TooltipStyle, TypeStyle, WindowControlsCatalog, WindowControlsStyle,
    ReorderCatalog, ReorderStyle,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct DefaultClass;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DefaultButtonClass { #[default] Standard, Accent, Pill, Ghost, Destructive }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DefaultSliderClass { #[default] Labeled, Compact, AxisVertical, AxisHorizontal }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DefaultTabBarClass { #[default] Dock, Equal, Document }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DefaultToastClass { #[default] Info, Error }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DefaultDialogClass { #[default] Modal, Search }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DefaultWindowControlClass { #[default] Standard, Close }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DefaultSurfaceClass { #[default] Panel, Sheet }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DefaultTheme { pub tokens: Tokens }

impl Default for DefaultTheme {
    fn default() -> Self { Self::dark() }
}

impl DefaultTheme {
    pub const fn dark() -> Self { Self { tokens: Tokens::dark() } }
    pub const fn light() -> Self { Self { tokens: Tokens::light() } }
    pub const fn from_tokens(tokens: Tokens) -> Self { Self { tokens } }
    pub const fn colors(&self) -> &ColorTokens { &self.tokens.color }

    const fn std_border(&self, color: Color) -> Border {
        Border::new(color, self.tokens.border.standard)
    }

    const fn press_border(&self, state: Interaction) -> Border {
        let c = &self.tokens.color;
        self.std_border(if state.is_pressed() && !state.is_disabled() { c.accent } else { c.border })
    }

    const fn fg(&self, muted: bool) -> Color {
        if muted { self.tokens.color.secondary_text } else { self.tokens.color.text }
    }

    const fn regular(style: TypeStyle) -> TypeStyle {
        TypeStyle { weight: 400.0, ..style }
    }

    const fn regular_sized(size: f32, line_height: f32) -> TypeStyle {
        TypeStyle { size, line_height, weight: 400.0 }
    }

    const fn control_transition(&self) -> Option<Transition> { Some(self.tokens.motion.control_state()) }

    fn focus_ring(&self, state: Interaction) -> Option<FocusRing> {
        state.is_focus_visible().then_some(FocusRing {
            color: self.tokens.color.accent, width: self.tokens.border.thumb, offset: 2.0,
        })
    }

    const fn popup_surface(&self) -> Color {
        if self.tokens.color.dark { Color([0.14, 0.15, 0.17, 0.96]) }
        else { Color([0.97, 0.97, 0.98, 0.97]) }
    }

    fn toggle_fill(&self, state: Interaction) -> Color {
        let c = &self.tokens.color;
        let mut fill = if state.is_selected() { c.accent }
            else if state.is_hovered() && !state.is_disabled() { c.control_hover }
            else { c.control_fill };
        if state.is_disabled() {
            fill = fill.with_alpha(fill.0[3] * 0.45);
        } else if state.is_pressed() {
            fill = c.accent.with_alpha(0.75);
        }
        fill
    }
}

impl ButtonCatalog for DefaultTheme {
    type Class = DefaultButtonClass;

    fn button_style(&self, class: Self::Class, tone: SurfaceTone, state: Interaction) -> ButtonStyle {
        let (t, c) = (&self.tokens, &self.tokens.color);
        let boost = if tone == SurfaceTone::Glass { 0.04 } else { 0.0 };
        let (mut fill, mut border, mut text_color) = match class {
            DefaultButtonClass::Accent => (c.accent, self.std_border(c.accent), c.accent_fg),
            DefaultButtonClass::Destructive => {
                (c.destructive_fill, self.std_border(c.destructive), c.destructive)
            }
            DefaultButtonClass::Pill => (
                if state.is_selected() { c.accent.with_alpha(0.22) } else { Color::TRANSPARENT },
                Border::NONE, c.text,
            ),
            DefaultButtonClass::Ghost => (
                Color::TRANSPARENT, Border::NONE,
                if state.is_selected() { c.accent } else { c.text },
            ),
            DefaultButtonClass::Standard if state.is_selected() => {
                (c.selection, self.std_border(c.accent), c.text)
            }
            DefaultButtonClass::Standard => (
                c.control_fill.with_alpha((c.control_fill.0[3] + boost).min(1.0)),
                self.std_border(c.border), c.text,
            ),
        };
        if state.is_disabled() {
            fill = fill.with_alpha(fill.0[3] * 0.45);
            text_color = c.secondary_text.with_alpha(0.5);
        } else if state.is_pressed() {
            fill = c.accent.with_alpha(0.32);
            border = self.std_border(c.accent);
        } else if state.is_hovered() && class != DefaultButtonClass::Accent {
            fill = c.control_hover.with_alpha((c.control_hover.0[3] + boost).min(1.0));
        }
        ButtonStyle {
            fill, border, focus_ring: self.focus_ring(state),
            radius: t.radius.control, pill: false, shape: ShapeKind::Squircle,
            text_color, icon_color: text_color, text: t.typography.label,
            icon_size: t.icon.md, pad_x: t.spacing.lg, gap: t.spacing.md,
            transition: self.control_transition(),
        }
    }
}

impl SliderCatalog for DefaultTheme {
    type Class = DefaultSliderClass;

    fn slider_style(&self, class: Self::Class, _: SurfaceTone, state: Interaction) -> SliderStyle {
        let (t, c) = (&self.tokens, &self.tokens.color);
        let is_axis =
            matches!(class, DefaultSliderClass::AxisVertical | DefaultSliderClass::AxisHorizontal);
        let is_compact = class == DefaultSliderClass::Compact;
        let bg_fill = if is_compact && state.is_disabled() { c.control_fill.with_alpha(0.35) }
            else if state.is_hovered() && !state.is_disabled() { c.control_hover }
            else if state.is_pressed() && !state.is_disabled() { c.control_fill.with_alpha(0.16) }
            else { c.control_fill };
        let readout_text = match class {
            DefaultSliderClass::Labeled => Self::regular(t.typography.caption),
            DefaultSliderClass::Compact => {
                Self::regular_sized(t.typography.body.size, t.typography.sm.line_height)
            }
            DefaultSliderClass::AxisVertical => Self::regular(t.typography.xs),
            DefaultSliderClass::AxisHorizontal => Self::regular(t.typography.sm),
        };
        let thumb_border_color = if state.is_disabled() { c.secondary_text } else { c.accent };
        SliderStyle {
            bg_fill, bg_border: self.press_border(state), control_radius: t.radius.control,
            track_fill: if is_axis { c.border.with_alpha(0.55) } else { c.control_fill },
            track_border: Border::new(c.border, if is_axis { 0.0 } else { t.border.thin }),
            track_filled: if is_compact {
                c.accent.with_alpha(if state.is_disabled() { 0.15 } else { 0.35 })
            } else {
                c.accent
            },
            track_height: 6.0, thumb_fill: c.accent_fg,
            thumb_border: Border::new(thumb_border_color, t.border.thumb),
            thumb_diameter: if is_axis { 12.0 } else { 14.0 },
            label_color: self.fg(state.is_disabled()),
            readout_color: self.fg(class == DefaultSliderClass::Labeled || state.is_disabled()),
            label_text: Self::regular(t.typography.body), readout_text,
            text_inset_x: t.spacing.md,
            focus_ring: self.focus_ring(state), transition: self.control_transition(),
        }
    }
}

impl ToggleCatalog for DefaultTheme {
    type Class = DefaultClass;

    fn toggle_style(&self, _: Self::Class, _: SurfaceTone, state: Interaction) -> ToggleStyle {
        let c = &self.tokens.color;
        ToggleStyle {
            shape: ShapeKind::Squircle, track_fill: self.toggle_fill(state), track_border: self.press_border(state),
            knob_fill: if state.is_disabled() { c.secondary_text } else { c.accent_fg },
            knob_diameter: 16.0, knob_shadow: BoxShadow::NONE, width: 40.0, height: 20.0,
            focus_ring: self.focus_ring(state), transition: self.control_transition(),
            slide: Some(self.tokens.motion.toggle()),
        }
    }
}

impl CheckboxCatalog for DefaultTheme {
    type Class = DefaultClass;

    fn checkbox_style(&self, _: Self::Class, _: SurfaceTone, state: Interaction) -> CheckboxStyle {
        let (t, c) = (&self.tokens, &self.tokens.color);
        CheckboxStyle {
            box_fill: self.toggle_fill(state), box_border: self.press_border(state),
            box_radius: t.radius.sm, box_size: 16.0,
            check_icon: t.icons.name(IconRole::Check),
            check_color: c.accent_fg, check_size: t.icon.chevron, radio_dot: None,
            label_color: self.fg(state.is_disabled()),
            label_text: Self::regular(t.typography.body), gap: t.spacing.md,
            focus_ring: self.focus_ring(state), transition: self.control_transition(),
        }
    }
}

impl SegmentedCatalog for DefaultTheme {
    type Class = DefaultClass;

    fn segmented_style(&self, _: Self::Class, _: SurfaceTone, state: Interaction) -> SegmentedStyle {
        let (t, c) = (&self.tokens, &self.tokens.color);
        let item_fill = if state.is_disabled() { Color::TRANSPARENT }
            else if state.is_pressed() { c.accent.with_alpha(0.35) }
            else if state.is_selected() { c.accent }
            else if state.is_hovered() { c.control_hover }
            else { Color::TRANSPARENT };
        let fg = if state.is_selected() { c.accent_fg } else { self.fg(state.is_disabled()) };
        SegmentedStyle {
            container_fill: c.control_fill, container_border: self.std_border(c.border),
            container_radius: t.radius.control, pad: t.spacing.xs, gap: t.spacing.xs,
            item_fill, item_border: Border::NONE, item_radius: t.radius.md,
            text_color: fg, icon_color: fg,
            text: Self::regular(t.typography.caption), icon_size: t.icon.sm,
            focus_ring: self.focus_ring(state), transition: self.control_transition(),
        }
    }
}

impl MenuButtonCatalog for DefaultTheme {
    type Class = DefaultClass;

    fn menu_button_style(
        &self, _: Self::Class, _: SurfaceTone, state: Interaction,
    ) -> MenuButtonStyle {
        let (t, c) = (&self.tokens, &self.tokens.color);
        let fill = if state.is_pressed() && !state.is_disabled() { c.accent.with_alpha(0.28) }
            else if state.is_selected() { c.selection }
            else if state.is_hovered() && !state.is_disabled() { c.control_hover }
            else { c.control_fill };
        let tc = self.fg(state.is_disabled());
        let border_color =
            if state.is_pressed() || state.is_selected() { c.accent } else { c.border };
        MenuButtonStyle {
            fill, border: Border::new(border_color, t.border.thin), radius: t.radius.control,
            text_color: tc, icon_color: tc, chevron_color: c.secondary_text,
            text: Self::regular_sized(t.typography.body.size, t.typography.label.line_height),
            metrics: MenuButtonMetrics { pad_x: 8.0, icon_pad_x: 6.0, icon_size: t.icon.sm, icon_gap: 5.0,
                chevron_size: t.icon.chevron, text_gap: 4.0, label_ink: None },
            dropdown_icon: t.icons.name(IconRole::DropdownArrow),
            focus_ring: self.focus_ring(state), transition: self.control_transition(),
        }
    }
}

impl TextInputCatalog for DefaultTheme {
    type Class = DefaultClass;

    fn text_input_style(
        &self, _: Self::Class, _: crate::widget::TextFieldKind, _: SurfaceTone, state: Interaction,
    ) -> TextInputStyle {
        let (t, c) = (&self.tokens, &self.tokens.color);
        let foc = state.is_focused() || state.is_selected();
        let active = foc || state.is_pressed();
        let bg = if c.dark { Color([0.09, 0.10, 0.12, 0.96]) } else { Color([1.0, 1.0, 1.0, 0.98]) };
        let fill = if state.is_disabled() { bg.with_alpha(0.35) }
            else if state.is_hovered() && !foc { c.control_hover }
            else { bg };
        TextInputStyle {
            fill,
            border: Border::new(
                if active { c.accent } else { c.border },
                if active { t.border.emphasis } else { t.border.standard },
            ),
            error_border: Border::new(c.error, t.border.emphasis), icon: None, clear: None,
            radius: t.radius.input, text_color: self.fg(state.is_disabled()),
            placeholder_color: c.secondary_text, selection_fill: c.accent.with_alpha(0.32),
            preedit_color: c.accent, caret_color: c.text, caret_width: t.border.emphasis,
            text: Self::regular(t.typography.label), pad_x: t.spacing.sm, height: 32.0,
            focus_ring: self.focus_ring(state), transition: self.control_transition(),
        }
    }
}

impl TabBarCatalog for DefaultTheme {
    type Class = DefaultTabBarClass;

    fn tab_bar_style(&self, class: Self::Class, _: SurfaceTone, state: Interaction) -> TabBarStyle {
        let (t, c) = (&self.tokens, &self.tokens.color);
        let tab_fill = if state.is_selected() { c.surface }
            else if state.is_pressed() && !state.is_disabled() { c.control_hover }
            else if state.is_hovered() && !state.is_disabled() { c.control_fill }
            else { Color::TRANSPARENT };
        let tc = if state.is_disabled() { c.secondary_text.with_alpha(0.5) }
            else { self.fg(!state.is_selected()) };
        let line_height = match class {
            DefaultTabBarClass::Equal => t.typography.header.line_height,
            DefaultTabBarClass::Document => t.typography.label.line_height,
            DefaultTabBarClass::Dock => t.typography.body.line_height,
        };
        let size = if class == DefaultTabBarClass::Document { t.typography.header.size }
            else { t.typography.label.size };
        let weight =
            if state.is_selected() { t.typography.title.weight } else { t.typography.body.weight };
        TabBarStyle {
            strip_fill: c.surface_strip, tab_fill, tab_border: Border::NONE,
            tab_radius: t.radius.tab, text_color: tc, icon_color: tc,
            text: TypeStyle { size, line_height, weight },
            icon_size: t.icon.sm, pad_x: t.spacing.lg, icon_gap: t.spacing.md,
            grip_dot_color: c.secondary_text.with_alpha(0.45),
            grip_dot_radius: 1.5, grip_dot_spacing: 5.0, grip_min_width: 24.0,
            min_tab_width: 28.0, min_text_width: 56.0,
            focus_ring: self.focus_ring(state), transition: self.control_transition(),
            strip_contrast: None, tab_contrast: None, selected_contrast: None,
        }
    }
}

impl ScrollbarCatalog for DefaultTheme {
    type Class = DefaultClass;

    fn scrollbar_style(&self, _: Self::Class, _: SurfaceTone, state: Interaction) -> ScrollbarStyle {
        let alpha = if state.is_disabled() { 0.12 }
            else if state.is_pressed() { 0.65 }
            else if state.is_hovered() || state.is_selected() { 0.48 }
            else { 0.28 };
        ScrollbarStyle {
            track_fill: Color::TRANSPARENT,
            thumb_fill: self.tokens.color.secondary_text.with_alpha(alpha),
            end_inset: 2., edge_inset: 2., min_length: 20.,
            thickness: if state.is_hovered() || state.is_pressed() { 6.0 } else { 4.0 },
            transition: self.control_transition(), fade: None,
        }
    }
}

impl SeparatorCatalog for DefaultTheme {
    type Class = DefaultClass;

    fn separator_style(&self, _: Self::Class, _: SurfaceTone) -> SeparatorStyle {
        SeparatorStyle {
            color: self.tokens.color.border, thickness: self.tokens.spacing.separator, radius: 0.0,
        }
    }
}

impl MenuCatalog for DefaultTheme {
    type Class = DefaultClass;

    fn menu_style(&self, _: Self::Class, _: SurfaceTone, state: Interaction) -> MenuStyle {
        let (t, c) = (&self.tokens, &self.tokens.color);
        let item_fill = if state.is_disabled() { Color::TRANSPARENT }
            else if state.is_pressed() { c.accent.with_alpha(0.32) }
            else if state.is_hovered() { c.selection }
            else if state.is_selected() { c.control_fill }
            else { Color::TRANSPARENT };
        MenuStyle {
            surface: GlassSurfaceStyle {
                tint: self.popup_surface(),
                border: self.std_border(c.border),
                shadow: Shadow { color: c.shadow, offset: [0.0, t.elevation.panel_offset], blur_radius: t.elevation.panel_blur },
                radius: t.radius.control + 4.0,
                contrast: None,
            },
            surface_shape: ShapeKind::Squircle, surface_glass: None,
            pad_x: 6.0, pad_y: 6.0, row_height: 28.0,
            separator_height: 9.0, separator_color: c.border,
            anchor_align: crate::PlacementAlign::Start, anchor_gap: 0.0, submenu_gap: 0.0, has_pointer: false, background_clip: ctk_scene::BackgroundClip::BorderBox,
            label_list: false, item_pad_x: 10., shortcut_gap: 16., arrow_outset: 0., gutter_gap: 6.,
            min_width: 196.0, max_width: 280.0, item_radius: t.radius.control, item_fill, chosen_fill: c.selection,
            text_color: if state.is_disabled() { c.secondary_text.with_alpha(0.45) } else { c.text },
            shortcut_color: if state.is_disabled() { c.secondary_text.with_alpha(0.45) } else { c.secondary_text }, icon_color: c.secondary_text, submenu_color: c.secondary_text, check_color: c.accent,
            text: Self::regular_sized(t.typography.label.size, 15.0),
            shortcut_text: Self::regular_sized(t.typography.caption.size, 14.0),
            icon_size: t.icon.chevron, radio_diameter: t.spacing.xs, radio_ring_diameter: t.icon.chevron, radio_ring: Border::NONE, radio_as_check: false, item_focus_ring: true,
            check_icon: t.icons.name(IconRole::Check),
            back_icon: t.icons.name(IconRole::SubmenuBack),
            submenu_icon: t.icons.name(IconRole::SubmenuArrow),
            transition: None,
            motion: t.motion.popup(), check_row: None,
        }
    }
}

impl TooltipCatalog for DefaultTheme {
    type Class = DefaultClass;

    fn tooltip_style(&self, _: Self::Class, _: SurfaceTone) -> TooltipStyle {
        let t = &self.tokens;
        TooltipStyle {
            surface_fill: Color([0.11, 0.12, 0.14, 0.94]),
            surface_border: Border::new(Color([1.0, 1.0, 1.0, 0.12]), t.border.thin),
            radius: 9.0,
            text_color: Color([0.96, 0.96, 0.98, 1.0]),
            text: Self::regular_sized(t.typography.body.size, t.typography.body.line_height),
            pad_x: 10.0,
            pad_y: 6.0,
            max_width: 280.0,
            key_color: Color([0.96, 0.96, 0.98, 0.75]),
            figure: TypeStyle { weight: 500.0, ..Self::regular_sized(t.typography.body.size, t.typography.body.line_height) },
            row_gap: 4.0,
            column_gap: 16.0,
            section_gap: 6.0,
            motion: t.motion.popup(),
        }
    }
}

impl DialogCatalog for DefaultTheme {
    type Class = DefaultDialogClass;

    fn dialog_style(&self, class: Self::Class, _: SurfaceTone, state: Interaction) -> DialogStyle {
        let (t, c) = (&self.tokens, &self.tokens.color);
        let b_std = self.std_border(c.border);
        let row_tint = if state.is_disabled() { 0.0 } else if state.is_pressed() { 0.16 } else if state.is_hovered() { 0.10 } else { 0.0 };
        let close_fill = if state.is_disabled() {
            c.control_fill.with_alpha(c.control_fill.0[3] * 0.45)
        } else if state.is_pressed() {
            c.control_fill.alpha_over(c.text, 0.16)
        } else if state.is_hovered() {
            c.control_fill.alpha_over(c.text, 0.10)
        } else {
            c.control_fill
        };
        DialogStyle {
            motion: t.motion, scrim: if class == DefaultDialogClass::Search { Color::TRANSPARENT } else { c.scrim },
            surface_fill: c.surface.with_alpha(1.0), glass: None, surface_border: b_std, radius: 16.0, shape: ShapeKind::Squircle, shadows: [BoxShadow::NONE; 3],
            page_shadow: BoxShadow { color: c.shadow.with_alpha(if c.dark { 0.28 } else { 0.14 }), offset: [0.0, 0.0], blur: 16.0, spread: 0.0 },
            highlight: Color::TRANSPARENT,
            heading_color: c.text, heading: TypeStyle { size: 15.0, line_height: 24.0, weight: 600.0 },
            body_color: c.secondary_text, body: Self::regular_sized(12.5, 16.0),
            gap: 12.0, response_height: 34.0,
            close_icon: t.icons.name(IconRole::WindowClose),
            close_fill, close_border: b_std, close_icon_color: self.fg(state.is_disabled()),
            row_radius: 8.0, row_fill: c.text.with_alpha(c.text.0[3] * row_tint), row_selected_fill: c.selection, row_selected_border: self.std_border(c.accent),
            row_text: Self::regular_sized(13.0, 18.0),
            row_text_color: c.text, row_disabled_color: c.secondary_text, check_icon: t.icons.name(IconRole::Check),
        }
    }
}

impl ReorderCatalog for DefaultTheme {
    fn reorder_style(&self, _: SurfaceTone) -> ReorderStyle {
        let c = &self.tokens.color;
        let shadow = self.tokens.shadow(true);
        ReorderStyle {
            ghost_fill: c.surface.with_alpha(1.0), ghost_shadow: shadow, ghost_border: 2.0, corner_fit: 1.0,
            shape: ShapeKind::Squircle,
            accent: c.accent, remove: c.destructive,
            indicator: c.accent.with_alpha(0.95), indicator_fill: c.accent.with_alpha(0.25), indicator_border: 2.0, indicator_radius: 6.0,
            copy_badge_size: 18.0, copy_badge_icon_size: 12.0, copy_badge_border: 1.5,
            copy_badge_offset: [14.0, -14.0], copy_badge_fill: c.accent, copy_badge_fg: c.accent_fg,
            copy_badge_icon: "plus",
            bin_fill: c.surface, bin_border: self.std_border(c.border), bin_shadow: shadow, bin_icon_color: c.text,
            bin_hover_fill: c.destructive, bin_hover_border: Border::new(c.destructive, 1.0), bin_hover_icon_color: c.accent_fg,
            bin_icon: "user-trash-symbolic", bin_icon_size: 20.0,
        }
    }
}

impl ToastCatalog for DefaultTheme {
    type Class = DefaultToastClass;

    fn toast_style(&self, class: Self::Class, _: SurfaceTone) -> ToastStyle {
        let c = &self.tokens.color;
        let err = class == DefaultToastClass::Error;
        ToastStyle {
            fill: c.surface, border: self.std_border(if err { c.error } else { c.border }),
            radius: 12.0, text_color: if err { c.error } else { c.text },
            text: Self::regular_sized(12.5, 16.0),
        }
    }
}

impl WindowControlsCatalog for DefaultTheme {
    type Class = DefaultWindowControlClass;

    fn window_controls_style(
        &self, class: Self::Class, _: crate::WindowControlButton, _: crate::WindowControlShape, _: SurfaceTone, state: Interaction,
    ) -> WindowControlsStyle {
        let (t, c) = (&self.tokens, &self.tokens.color);
        let disc_fill = if state.is_disabled() { c.surface_subtle }
            else if state.is_pressed() { c.surface_subtle.alpha_over(c.text, 0.16) }
            else if state.is_hovered() && class == DefaultWindowControlClass::Close {
                c.destructive_fill
            }
            else if state.is_hovered() { c.surface_subtle.alpha_over(c.text, 0.10) }
            else { c.surface_subtle };
        WindowControlsStyle {
            disc_fill, disc_border: Border::NONE, focus_ring: self.focus_ring(state),
            icon_color: self.fg(state.is_disabled()), icon_size: t.icon.md, disc_padding: t.spacing.sm,
            minimize_icon: t.icons.name(IconRole::WindowMinimize),
            maximize_icon: t.icons.name(IconRole::WindowMaximize),
            restore_icon: t.icons.name(IconRole::WindowRestore),
            close_icon: t.icons.name(IconRole::WindowClose),
            transition: self.control_transition(),
        }
    }
}

impl SurfaceCatalog for DefaultTheme {
    type Class = DefaultSurfaceClass;

    fn surface_style(&self, class: Self::Class, _: SurfaceTone) -> GlassSurfaceStyle {
        let (t, c) = (&self.tokens, &self.tokens.color);
        GlassSurfaceStyle {
            tint: c.surface, border: Border::NONE,
            shadow: t.shadow(class == DefaultSurfaceClass::Sheet), radius: t.radius.surface, contrast: None,
        }
    }
}

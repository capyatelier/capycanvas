use std::time::Duration;

use ctk_scene::{Color, Rect};

use crate::anim::Curve;
use crate::interaction::Interaction;

mod widgets;

pub use widgets::{PopupStyle, SliderStyle, WidgetStyle};

/// Semantic colour tokens of the resolved UI palette.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColorTokens {
    pub dark: bool,
    pub surface: Color,
    pub surface_strip: Color,
    pub surface_subtle: Color,
    pub selection: Color,
    pub text: Color,
    pub secondary_text: Color,
    pub accent: Color,
    pub accent_fg: Color,
    pub scrim: Color,
    pub destructive: Color,
    pub destructive_fill: Color,
    pub error: Color,
    pub control_fill: Color,
    pub control_hover: Color,
    pub border: Color,
    pub divider: Color,
    pub shadow: Color,
    pub expanded_shadow: Color,
}

impl ColorTokens {
    pub const fn dark_default() -> Self {
        Self {
            dark: true,
            surface: Color([0.15, 0.16, 0.18, 0.88]),
            surface_strip: Color([0.13, 0.14, 0.16, 0.88]),
            surface_subtle: Color([0.18, 0.19, 0.22, 0.85]),
            selection: Color([0.26, 0.56, 0.96, 0.28]),
            text: Color([0.95, 0.96, 0.98, 1.0]),
            secondary_text: Color([0.70, 0.72, 0.76, 1.0]),
            accent: Color([0.26, 0.56, 0.96, 1.0]),
            accent_fg: Color([1.0, 1.0, 1.0, 1.0]),
            scrim: Color([0.0, 0.0, 0.0, 0.45]),
            destructive: Color([0.90, 0.29, 0.29, 1.0]),
            destructive_fill: Color([0.90, 0.29, 0.29, 0.15]),
            error: Color([0.90, 0.29, 0.29, 1.0]),
            control_fill: Color([1.0, 1.0, 1.0, 0.08]),
            control_hover: Color([1.0, 1.0, 1.0, 0.14]),
            border: Color([1.0, 1.0, 1.0, 0.10]),
            divider: Color([1.0, 1.0, 1.0, 0.14]),
            shadow: Color([0.0, 0.0, 0.0, 0.24]),
            expanded_shadow: Color([0.0, 0.0, 0.0, 0.34]),
        }
    }

    pub const fn light_default() -> Self {
        Self {
            dark: false,
            surface: Color([0.97, 0.97, 0.98, 0.88]),
            surface_strip: Color([0.94, 0.95, 0.96, 0.88]),
            surface_subtle: Color([0.91, 0.92, 0.94, 0.85]),
            selection: Color([0.16, 0.46, 0.88, 0.22]),
            text: Color([0.11, 0.12, 0.14, 1.0]),
            secondary_text: Color([0.38, 0.40, 0.44, 1.0]),
            accent: Color([0.16, 0.46, 0.88, 1.0]),
            accent_fg: Color([1.0, 1.0, 1.0, 1.0]),
            scrim: Color([0.0, 0.0, 0.0, 0.30]),
            destructive: Color([0.82, 0.20, 0.22, 1.0]),
            destructive_fill: Color([0.82, 0.20, 0.22, 0.15]),
            error: Color([0.82, 0.20, 0.22, 1.0]),
            control_fill: Color([0.0, 0.0, 0.0, 0.06]),
            control_hover: Color([0.0, 0.0, 0.0, 0.11]),
            border: Color([0.0, 0.0, 0.0, 0.10]),
            divider: Color([0.0, 0.0, 0.0, 0.14]),
            shadow: Color([0.0, 0.0, 0.0, 0.24]),
            expanded_shadow: Color([0.0, 0.0, 0.0, 0.34]),
        }
    }
}

/// Font size, line height and weight of one text role, matching `TextRun`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TypeStyle {
    pub size: f32,
    pub line_height: f32,
    pub weight: f32,
}

/// Text roles from extra small to title.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TypographyTokens {
    pub xs: TypeStyle,
    pub sm: TypeStyle,
    pub caption: TypeStyle,
    pub body: TypeStyle,
    pub label: TypeStyle,
    pub header: TypeStyle,
    pub title: TypeStyle,
}

/// Gaps, paddings and panel insets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpacingTokens {
    pub xs: f32,
    pub sm: f32,
    pub md: f32,
    pub lg: f32,
    pub xl: f32,
    pub pad_compact: f32,
    pub panel_inset: f32,
    pub separator: f32,
}

/// Corner radii from hairline to surface.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RadiusTokens {
    pub hairline: f32,
    pub tiny: f32,
    pub xs: f32,
    pub sm: f32,
    pub input: f32,
    pub md: f32,
    pub control: f32,
    pub tab: f32,
    pub surface: f32,
}

/// Stroke widths.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BorderTokens {
    pub thin: f32,
    pub standard: f32,
    pub selected: f32,
    pub emphasis: f32,
    pub thumb: f32,
}

/// Icon edge lengths.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IconTokens {
    pub xs: f32,
    pub chevron: f32,
    pub sm: f32,
    pub md: f32,
    pub lg: f32,
    pub xl: f32,
}

/// Shadow parameters for docked panels and expanded surfaces.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ElevationTokens {
    pub panel_offset: f32,
    pub panel_blur: f32,
    pub panel_opacity: f32,
    pub expanded_offset: f32,
    pub expanded_blur: f32,
    pub expanded_opacity: f32,
}

impl ElevationTokens {
    pub fn shadow_bounds(&self, rect: Rect, elevated: bool) -> Rect {
        if rect.is_empty() { return Rect::ZERO; }
        let (offset, blur) = if elevated {
            (self.expanded_offset, self.expanded_blur)
        } else {
            (self.panel_offset, self.panel_blur)
        };
        let spread = (blur.max(0.0) * 2.5).ceil() + 2.0;
        rect.union(rect.translate(0.0, offset).expand(spread)).expand(2.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IconRole {
    Check,
    SubmenuArrow,
    DropdownArrow,
    Menu,
    WindowMinimize,
    WindowMaximize,
    WindowRestore,
    WindowClose,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IconNames {
    pub check: &'static str,
    pub submenu_arrow: &'static str,
    pub dropdown_arrow: &'static str,
    pub menu: &'static str,
    pub window_minimize: &'static str,
    pub window_maximize: &'static str,
    pub window_restore: &'static str,
    pub window_close: &'static str,
}

impl IconNames {
    pub const GENERIC: Self = Self {
        check: "check",
        submenu_arrow: "submenu-arrow",
        dropdown_arrow: "dropdown-arrow",
        menu: "menu",
        window_minimize: "minimize",
        window_maximize: "maximize",
        window_restore: "restore",
        window_close: "close",
    };

    pub const fn name(self, role: IconRole) -> &'static str {
        match role {
            IconRole::Check => self.check,
            IconRole::SubmenuArrow => self.submenu_arrow,
            IconRole::DropdownArrow => self.dropdown_arrow,
            IconRole::Menu => self.menu,
            IconRole::WindowMinimize => self.window_minimize,
            IconRole::WindowMaximize => self.window_maximize,
            IconRole::WindowRestore => self.window_restore,
            IconRole::WindowClose => self.window_close,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MotionTokens {
    pub transition: Duration,
    pub ease_out: Curve,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tokens {
    pub color: ColorTokens,
    pub typography: TypographyTokens,
    pub spacing: SpacingTokens,
    pub radius: RadiusTokens,
    pub border: BorderTokens,
    pub icon: IconTokens,
    pub icons: IconNames,
    pub elevation: ElevationTokens,
    pub motion: MotionTokens,
}

impl Tokens {
    pub const fn new(color: ColorTokens) -> Self {
        const fn text(size: f32, line_height: f32, weight: f32) -> TypeStyle { TypeStyle { size, line_height, weight } }
        Self {
            color,
            typography: TypographyTokens {
                xs: text(10.0, 13.0, 400.0),
                sm: text(10.5, 14.0, 400.0),
                caption: text(11.0, 14.0, 400.0),
                body: text(11.5, 15.0, 400.0),
                label: text(12.0, 16.0, 500.0),
                header: text(12.5, 18.0, 600.0),
                title: text(13.0, 20.0, 600.0),
            },
            spacing: SpacingTokens { xs: 2.0, sm: 4.0, md: 6.0, lg: 8.0, xl: 10.0, pad_compact: 5.0, panel_inset: 6.0, separator: 1.0 },
            radius: RadiusTokens {
                hairline: 0.5, tiny: 1.0, xs: 2.0, sm: 3.0, input: 5.0, md: 6.0, control: 8.0, tab: 8.0, surface: 14.0,
            },
            border: BorderTokens { thin: 0.75, standard: 1.0, selected: 1.25, emphasis: 1.5, thumb: 2.0 },
            icon: IconTokens { xs: 10.0, chevron: 12.0, sm: 14.0, md: 16.0, lg: 18.0, xl: 20.0 },
            icons: IconNames::GENERIC,
            elevation: ElevationTokens {
                panel_offset: 2.0, panel_blur: 6.0, panel_opacity: 0.24,
                expanded_offset: 6.0, expanded_blur: 14.0, expanded_opacity: 0.34,
            },
            motion: MotionTokens {
                transition: Duration::from_millis(200),
                ease_out: Curve::EASE_OUT_CUBIC,
            },
        }
    }

    pub const fn with_icons(mut self, icons: IconNames) -> Self {
        self.icons = icons;
        self
    }

    pub const fn dark() -> Self { Self::new(ColorTokens::dark_default()) }

    pub const fn shadow(&self, elevated: bool) -> (Color, f32, f32) {
        let e = self.elevation;
        if elevated {
            (self.color.expanded_shadow, e.expanded_offset, e.expanded_blur)
        } else {
            (self.color.shadow, e.panel_offset, e.panel_blur)
        }
    }

    pub const fn light() -> Self { Self::new(ColorTokens::light_default()) }
}

impl Default for Tokens {
    fn default() -> Self { Self::dark() }
}

/// State-dependent style property resolved by typed field reads from [`Interaction`].
#[derive(Clone, Debug, PartialEq)]
pub struct StateStyle<T> {
    pub base: T,
    pub hover: Option<T>,
    pub pressed: Option<T>,
    pub focused: Option<T>,
    pub selected: Option<T>,
    pub disabled: Option<T>,
}

impl<T> StateStyle<T> {
    pub const fn uniform(base: T) -> Self {
        Self { base, hover: None, pressed: None, focused: None, selected: None, disabled: None }
    }

    pub fn resolve(&self, interaction: Interaction) -> &T {
        if interaction.contains(Interaction::DISABLED) && let Some(v) = &self.disabled { return v; }
        if interaction.contains(Interaction::PRESSED) && let Some(v) = &self.pressed { return v; }
        if interaction.contains(Interaction::SELECTED) && let Some(v) = &self.selected { return v; }
        if interaction.contains(Interaction::HOVER) && let Some(v) = &self.hover { return v; }
        if interaction.contains(Interaction::FOCUSED) && let Some(v) = &self.focused { return v; }
        &self.base
    }
}

/// Maps a typed visual variant to resolved style data from [`Tokens`].
pub trait Variant: Copy + Eq {
    type Style;
    fn resolve(self, tokens: &Tokens) -> Self::Style;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum ControlVariant { Standard }

    impl Variant for ControlVariant {
        type Style = StateStyle<Color>;
        fn resolve(self, tokens: &Tokens) -> Self::Style {
            StateStyle {
                base: tokens.color.control_fill,
                hover: Some(tokens.color.control_hover),
                selected: Some(tokens.color.accent),
                ..StateStyle::uniform(tokens.color.control_fill)
            }
        }
    }

    #[test]
    fn tokens_match_theme_metrics_and_resolve_variants() {
        let dark = Tokens::dark();
        assert_eq!((dark.radius.surface, dark.elevation.panel_blur, dark.typography.body.size), (14.0, 6.0, 11.5));
        assert_ne!(dark.color.surface, Tokens::light().color.surface);
        let style = ControlVariant::Standard.resolve(&dark);
        assert_eq!(*style.resolve(Interaction::NONE), dark.color.control_fill);
        assert_eq!(*style.resolve(Interaction::HOVER), dark.color.control_hover);
        assert_eq!(*style.resolve(Interaction::HOVER | Interaction::SELECTED), dark.color.accent);
    }
}

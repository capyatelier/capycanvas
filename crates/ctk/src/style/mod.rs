use std::time::Duration;

use ctk_scene::{Color, Rect, ShapeKind};

use crate::anim::{AnimProp, Curve, SpringParams, Transition};
use crate::interaction::Interaction;

pub mod defaults;
pub mod motion;
pub mod text_measure;

pub use defaults::{
    DefaultButtonClass, DefaultClass, DefaultDialogClass,
    DefaultSliderClass, DefaultSurfaceClass, DefaultTabBarClass, DefaultTheme, DefaultToastClass,
    DefaultWindowControlClass,
};
pub use motion::{ControlTransitions, Lerp, PageLayerMotion, PageShow, PageSlide, PageSwipeHandoff, RetainedTweens, StyleTweens, SurfaceFrame};
pub use text_measure::{
    BuildMeasureCtx, CachedTextMeasurer, ParleyTextMeasurer, TextMeasureCache, estimate_text_width,
    with_shared_measurer,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SurfaceTone { #[default] Opaque, Glass }

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Border { pub color: Color, pub width: f32 }

impl Border {
    pub const NONE: Self = Self { color: Color::TRANSPARENT, width: 0.0 };
    pub const fn new(color: Color, width: f32) -> Self { Self { color, width } }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FocusRing { pub color: Color, pub width: f32, pub offset: f32 }

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Shadow { pub color: Color, pub offset: [f32; 2], pub blur_radius: f32 }

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BoxShadow { pub color: Color, pub offset: [f32; 2], pub blur: f32, pub spread: f32 }

impl BoxShadow {
    pub const NONE: Self = Self { color: Color::TRANSPARENT, offset: [0.0; 2], blur: 0.0, spread: 0.0 };
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColorTokens {
    pub dark: bool,
    pub surface: Color, pub surface_strip: Color, pub surface_subtle: Color, pub selection: Color,
    pub text: Color, pub secondary_text: Color, pub accent: Color, pub accent_fg: Color,
    pub scrim: Color, pub destructive: Color, pub destructive_fill: Color, pub error: Color,
    pub control_fill: Color, pub control_hover: Color, pub border: Color, pub divider: Color,
    pub shadow: Color, pub expanded_shadow: Color,
}

impl ColorTokens {
    pub const fn dark_default() -> Self {
        Self {
            dark: true,
            surface: Color([0.15, 0.16, 0.18, 0.88]), surface_strip: Color([0.13, 0.14, 0.16, 0.88]),
            surface_subtle: Color([0.18, 0.19, 0.22, 0.85]), selection: Color([0.26, 0.56, 0.96, 0.28]),
            text: Color([0.95, 0.96, 0.98, 1.0]), secondary_text: Color([0.70, 0.72, 0.76, 1.0]),
            accent: Color([0.26, 0.56, 0.96, 1.0]), accent_fg: Color([1.0, 1.0, 1.0, 1.0]),
            scrim: Color([0.0, 0.0, 0.0, 0.45]), destructive: Color([0.90, 0.29, 0.29, 1.0]),
            destructive_fill: Color([0.90, 0.29, 0.29, 0.15]), error: Color([0.90, 0.29, 0.29, 1.0]),
            control_fill: Color([1.0, 1.0, 1.0, 0.08]), control_hover: Color([1.0, 1.0, 1.0, 0.14]),
            border: Color([1.0, 1.0, 1.0, 0.10]), divider: Color([1.0, 1.0, 1.0, 0.14]),
            shadow: Color([0.0, 0.0, 0.0, 0.24]), expanded_shadow: Color([0.0, 0.0, 0.0, 0.34]),
        }
    }

    pub const fn light_default() -> Self {
        Self {
            dark: false,
            surface: Color([0.97, 0.97, 0.98, 0.88]), surface_strip: Color([0.94, 0.95, 0.96, 0.88]),
            surface_subtle: Color([0.91, 0.92, 0.94, 0.85]), selection: Color([0.16, 0.46, 0.88, 0.22]),
            text: Color([0.11, 0.12, 0.14, 1.0]), secondary_text: Color([0.38, 0.40, 0.44, 1.0]),
            accent: Color([0.16, 0.46, 0.88, 1.0]), accent_fg: Color([1.0, 1.0, 1.0, 1.0]),
            scrim: Color([0.0, 0.0, 0.0, 0.30]), destructive: Color([0.82, 0.20, 0.22, 1.0]),
            destructive_fill: Color([0.82, 0.20, 0.22, 0.15]), error: Color([0.82, 0.20, 0.22, 1.0]),
            control_fill: Color([0.0, 0.0, 0.0, 0.06]), control_hover: Color([0.0, 0.0, 0.0, 0.11]),
            border: Color([0.0, 0.0, 0.0, 0.10]), divider: Color([0.0, 0.0, 0.0, 0.14]),
            shadow: Color([0.0, 0.0, 0.0, 0.24]), expanded_shadow: Color([0.0, 0.0, 0.0, 0.34]),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TypeStyle { pub size: f32, pub line_height: f32, pub weight: f32 }

impl From<TypeStyle> for ctk_scene::TextStyle {
    fn from(style: TypeStyle) -> Self {
        Self::new(style.size).with_weight(style.weight)
            .with_line_height(Some(style.line_height / style.size.max(1.0)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TypographyTokens {
    pub xs: TypeStyle, pub sm: TypeStyle, pub caption: TypeStyle,
    pub body: TypeStyle, pub label: TypeStyle, pub header: TypeStyle, pub title: TypeStyle,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpacingTokens {
    pub xs: f32, pub sm: f32, pub md: f32, pub lg: f32, pub xl: f32,
    pub pad_compact: f32, pub panel_inset: f32, pub separator: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RadiusTokens {
    pub hairline: f32, pub tiny: f32, pub xs: f32, pub sm: f32, pub input: f32,
    pub md: f32, pub control: f32, pub tab: f32, pub surface: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BorderTokens { pub thin: f32, pub standard: f32, pub selected: f32, pub emphasis: f32, pub thumb: f32 }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct IconTokens { pub xs: f32, pub chevron: f32, pub sm: f32, pub md: f32, pub lg: f32, pub xl: f32 }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ElevationTokens {
    pub panel_offset: f32, pub panel_blur: f32, pub panel_opacity: f32,
    pub expanded_offset: f32, pub expanded_blur: f32, pub expanded_opacity: f32,
}

impl ElevationTokens {
    pub fn shadow_bounds(&self, rect: Rect, elevated: bool) -> Rect {
        if rect.is_empty() { return Rect::ZERO; }
        let (offset, blur) = if elevated { (self.expanded_offset, self.expanded_blur) } else { (self.panel_offset, self.panel_blur) };
        rect.shadow_bounds([0., offset], blur, 0.).expand(2.)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum IconRole { Check, SubmenuBack, SubmenuArrow, DropdownArrow, Menu, WindowMinimize, WindowMaximize, WindowRestore, WindowClose }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IconNames {
    pub check: &'static str, pub submenu_back: &'static str, pub submenu_arrow: &'static str, pub dropdown_arrow: &'static str, pub menu: &'static str,
    pub window_minimize: &'static str, pub window_maximize: &'static str, pub window_restore: &'static str, pub window_close: &'static str,
}

impl IconNames {
    pub const GENERIC: Self = Self {
        check: "check", submenu_back: "submenu-back", submenu_arrow: "submenu-arrow", dropdown_arrow: "dropdown-arrow", menu: "menu",
        window_minimize: "minimize", window_maximize: "maximize", window_restore: "restore", window_close: "close",
    };

    pub const fn name(self, role: IconRole) -> &'static str {
        match role {
            IconRole::Check => self.check, IconRole::SubmenuBack => self.submenu_back, IconRole::SubmenuArrow => self.submenu_arrow,
            IconRole::DropdownArrow => self.dropdown_arrow, IconRole::Menu => self.menu,
            IconRole::WindowMinimize => self.window_minimize, IconRole::WindowMaximize => self.window_maximize,
            IconRole::WindowRestore => self.window_restore, IconRole::WindowClose => self.window_close,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MotionTokens {
    pub fast: Duration, pub standard: Duration, pub emphasized: Duration, pub slide_sheet: Duration, pub row_shift: Duration, pub tab_slide: Duration, pub reveal: Duration,
    pub ease_out: Curve, pub ease_out_quad: Curve, pub fast_out_slow_in: Curve, pub css_ease_out: Curve, pub css_ease_in_out: Curve,
    pub floating_sheet: SpringParams, pub floating_sheet_scale: f32, pub bottom_sheet: SpringParams, pub menu_switch: SpringParams, pub navigation: SpringParams,
    pub enter_scale: f32, pub enter_offset: f32, pub shared_element_radius: f32,
}

const fn millis(ms: u64) -> Duration { Duration::from_millis(ms) }

impl MotionTokens {
    pub const DEFAULT: Self = Self {
        fast: millis(100), standard: millis(150), emphasized: millis(200), slide_sheet: millis(250),
        row_shift: millis(140), tab_slide: millis(120), reveal: millis(250),
        ease_out: Curve::EASE_OUT_CUBIC, ease_out_quad: Curve::EASE_OUT_QUAD, fast_out_slow_in: Curve::FAST_OUT_SLOW_IN,
        css_ease_out: Curve::CSS_EASE_OUT, css_ease_in_out: Curve::CSS_EASE_IN_OUT,
        floating_sheet: SpringParams::new(0.62, 1.0, 500.0), floating_sheet_scale: 0.8, bottom_sheet: SpringParams::new(0.8, 1.0, 400.0),
        menu_switch: SpringParams::new(1.0, 1.0, 2000.0), navigation: SpringParams::new(1.0, 1.0, 1000.0),
        enter_scale: 0.96, enter_offset: 4.0, shared_element_radius: 8.0,
    };

    pub const fn popup(self) -> PopupMotion {
        PopupMotion {
            open: self.standard, close: self.fast, switch: self.menu_switch, hint: self.fast,
            curve: self.ease_out, scale: self.enter_scale, offset: self.enter_offset,
        }
    }

    pub const fn control_state(self) -> Transition { Transition::new(AnimProp::Opacity, self.ease_out_quad, self.emphasized) }

    pub const fn rotation(self) -> Transition { Transition::new(AnimProp::Scale, self.ease_out_quad, self.emphasized) }

    pub const fn tint(self) -> Transition { Transition::new(AnimProp::Opacity, self.css_ease_out, self.emphasized) }

    pub const fn tab_state(self) -> Transition { Transition::new(AnimProp::Opacity, self.css_ease_in_out, self.standard) }

    pub const fn tab_slide(self) -> Transition { Transition::new(AnimProp::Translation, self.ease_out, self.tab_slide) }

    pub const fn toggle(self) -> Transition { Transition::new(AnimProp::Translation, self.ease_out, self.fast) }

    pub const fn shared_element(self) -> SharedElementMotion {
        SharedElementMotion {
            open: millis(520),
            close: millis(520),
            retarget_glide: millis(160),
            reduced_fade: millis(250),
            curve: self.ease_out,
            reduced_curve: self.css_ease_in_out,
            spring: SpringParams::new(1.0, 1.0, 324.0),
            grid_scale: 0.96,
            chrome_scale: 0.98,
            corner_radius: self.shared_element_radius,
        }
    }

    pub const fn reveal(self) -> Transition { Transition::new(AnimProp::Scale, self.ease_out, self.reveal) }

    pub const fn list(self) -> ListMotion {
        ListMotion {
            shift: Transition::new(AnimProp::Translation, self.ease_out, self.row_shift),
            fade: Transition::new(AnimProp::Opacity, self.ease_out, self.fast),
        }
    }

    fn surface(self, scale: f32, [x, y]: [f32; 2], duration: Duration, slides_out: bool) -> SurfaceMotion {
        let offset = [x * self.enter_offset, y * self.enter_offset];
        let hidden = SurfaceFrame { opacity: 0.0, ..SurfaceFrame::SETTLED };
        SurfaceMotion {
            from: SurfaceFrame { scale, offset, ..hidden }, enter: Transition::new(AnimProp::Opacity, self.ease_out, duration),
            to: if slides_out { SurfaceFrame { offset, ..hidden } } else { hidden }, exit: Transition::new(AnimProp::Opacity, self.ease_out, self.fast),
        }
    }

    pub fn dialog(self, reduced: bool) -> SurfaceMotion {
        let (scale, damping_ratio) = if reduced { (1.0, 1.0) } else { (self.floating_sheet_scale, self.floating_sheet.damping_ratio) };
        let hidden = SurfaceFrame { opacity: 0.0, scale, ..SurfaceFrame::SETTLED };
        let spring = Transition::spring(AnimProp::Opacity, SpringParams { damping_ratio, ..self.floating_sheet }.curve());
        let spring = if reduced { spring.for_reduced_motion() } else { spring };
        SurfaceMotion { from: hidden, enter: spring, to: hidden, exit: spring }
    }
    pub fn menu(self) -> SurfaceMotion { self.surface(self.enter_scale, [0.0, 0.0], self.standard, false) }
    pub fn sheet(self, edge: [f32; 2]) -> SurfaceMotion { self.surface(1.0, edge, self.emphasized, true) }
    pub fn bottom_sheet(self, travel: f32, reduced: bool) -> SurfaceMotion {
        let away = SurfaceFrame { offset: [0.0, travel], ..SurfaceFrame::SETTLED };
        let spring = if reduced {
            Transition::spring(AnimProp::Translation, SpringParams { damping_ratio: 1.0, ..self.bottom_sheet }.curve()).for_reduced_motion()
        } else {
            Transition::spring(AnimProp::Translation, self.bottom_sheet.curve())
        };
        SurfaceMotion { from: away, enter: spring, to: away, exit: spring }
    }
    pub fn page_slide(self, travel: f32) -> SurfaceMotion {
        let away = SurfaceFrame { offset: [0.0, -travel], ..SurfaceFrame::SETTLED };
        let slide = Transition::new(AnimProp::Translation, self.ease_out, self.emphasized);
        SurfaceMotion { from: away, enter: slide, to: away, exit: slide }
    }
    pub fn page(self, direction: std::cmp::Ordering) -> SurfaceMotion {
        let mut motion = self.surface(1.0, [direction as i8 as f32, 0.0], self.emphasized, false);
        motion.exit = Transition::new(AnimProp::Opacity, self.ease_out, Duration::ZERO);
        motion
    }
    pub fn toast(self, edge: [f32; 2]) -> SurfaceMotion { self.surface(1.0, edge, self.standard, false) }

    pub const fn cross_fade(self) -> Transition {
        Transition::new(AnimProp::Opacity, self.ease_out, self.fast)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SharedElementMotion {
    pub open: Duration,
    pub close: Duration,
    pub retarget_glide: Duration,
    pub reduced_fade: Duration,
    pub curve: Curve,
    pub reduced_curve: Curve,
    pub spring: SpringParams,
    pub grid_scale: f32,
    pub chrome_scale: f32,
    pub corner_radius: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ListMotion { pub shift: Transition, pub fade: Transition }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PressStyle {
    pub depth: f32,
    pub max_inset: f32,
    pub press: Curve,
    pub release: Curve,
}

impl PressStyle {
    pub fn scale_for(self, rect: Rect) -> f32 {
        let max_dim = rect.width.max(rect.height);
        if max_dim <= 0.0 || self.depth >= 1.0 {
            return 1.0;
        }
        let capped = 1.0 - 2.0 * self.max_inset.max(0.0) / max_dim;
        self.depth.max(capped).clamp(0.0, 1.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurfaceMotion { pub from: SurfaceFrame, pub enter: Transition, pub to: SurfaceFrame, pub exit: Transition }

impl SurfaceMotion {
    pub const STILL: Self = Self {
        from: SurfaceFrame::SETTLED, enter: Transition::new(AnimProp::Opacity, Curve::EASE_OUT_CUBIC, Duration::ZERO),
        to: SurfaceFrame::SETTLED, exit: Transition::new(AnimProp::Opacity, Curve::EASE_OUT_CUBIC, Duration::ZERO),
    };

    pub fn faded(self) -> Self {
        let hidden = SurfaceFrame { opacity: 0.0, ..SurfaceFrame::SETTLED };
        Self { from: hidden, to: hidden, ..self }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PopupMotion {
    pub open: Duration, pub close: Duration, pub switch: SpringParams, pub hint: Duration,
    pub curve: Curve, pub scale: f32, pub offset: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tokens {
    pub color: ColorTokens, pub typography: TypographyTokens, pub spacing: SpacingTokens,
    pub radius: RadiusTokens, pub border: BorderTokens, pub icon: IconTokens,
    pub icons: IconNames, pub elevation: ElevationTokens, pub motion: MotionTokens,
}

impl Tokens {
    pub const fn new(color: ColorTokens) -> Self {
        const fn ts(size: f32, line_height: f32, weight: f32) -> TypeStyle { TypeStyle { size, line_height, weight } }
        Self {
            color,
            typography: TypographyTokens {
                xs: ts(10.0, 13.0, 400.0), sm: ts(10.5, 14.0, 400.0), caption: ts(11.0, 14.0, 400.0),
                body: ts(11.5, 15.0, 400.0), label: ts(12.0, 16.0, 500.0), header: ts(12.5, 18.0, 600.0),
                title: ts(13.0, 20.0, 600.0),
            },
            spacing: SpacingTokens { xs: 2.0, sm: 4.0, md: 6.0, lg: 8.0, xl: 10.0, pad_compact: 5.0, panel_inset: 6.0, separator: 1.0 },
            radius: RadiusTokens { hairline: 0.5, tiny: 1.0, xs: 2.0, sm: 3.0, input: 5.0, md: 6.0, control: 8.0, tab: 8.0, surface: 14.0 },
            border: BorderTokens { thin: 0.75, standard: 1.0, selected: 1.25, emphasis: 1.5, thumb: 2.0 },
            icon: IconTokens { xs: 10.0, chevron: 12.0, sm: 14.0, md: 16.0, lg: 18.0, xl: 20.0 },
            icons: IconNames::GENERIC,
            elevation: ElevationTokens { panel_offset: 2.0, panel_blur: 6.0, panel_opacity: 0.24, expanded_offset: 6.0, expanded_blur: 14.0, expanded_opacity: 0.34 },
            motion: MotionTokens::DEFAULT,
        }
    }

    pub const fn dark() -> Self { Self::new(ColorTokens::dark_default()) }
    pub const fn light() -> Self { Self::new(ColorTokens::light_default()) }

    pub const fn shadow(&self, elevated: bool) -> Shadow {
        let e = self.elevation;
        if elevated { Shadow { color: self.color.expanded_shadow, offset: [0.0, e.expanded_offset], blur_radius: e.expanded_blur } }
        else { Shadow { color: self.color.shadow, offset: [0.0, e.panel_offset], blur_radius: e.panel_blur } }
    }
}

impl Default for Tokens { fn default() -> Self { Self::dark() } }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ButtonStyle {
    pub fill: Color, pub border: Border, pub focus_ring: Option<FocusRing>,
    pub radius: f32, pub pill: bool, pub shape: ShapeKind, pub text_color: Color, pub icon_color: Color,
    pub text: TypeStyle, pub icon_size: f32, pub pad_x: f32, pub gap: f32,
    pub transition: Option<Transition>,
}

pub trait ButtonCatalog {
    type Class: Copy + Default;
    fn button_style(&self, class: Self::Class, tone: SurfaceTone, state: Interaction) -> ButtonStyle;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SliderStyle {
    pub bg_fill: Color, pub bg_border: Border, pub control_radius: f32,
    pub track_fill: Color, pub track_border: Border, pub track_filled: Color, pub track_height: f32,
    pub thumb_fill: Color, pub thumb_border: Border, pub thumb_diameter: f32,
    pub label_color: Color, pub readout_color: Color, pub label_text: TypeStyle, pub readout_text: TypeStyle,
    pub text_inset_x: f32, pub focus_ring: Option<FocusRing>, pub transition: Option<Transition>,
}

pub trait SliderCatalog {
    type Class: Copy + Default;
    fn slider_style(&self, class: Self::Class, tone: SurfaceTone, state: Interaction) -> SliderStyle;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToggleStyle {
    pub shape: ShapeKind, pub track_fill: Color, pub track_border: Border, pub knob_fill: Color,
    pub knob_diameter: f32, pub knob_shadow: BoxShadow, pub width: f32, pub height: f32,
    pub focus_ring: Option<FocusRing>, pub transition: Option<Transition>, pub slide: Option<Transition>,
}

pub trait ToggleCatalog {
    type Class: Copy + Default;
    fn toggle_style(&self, class: Self::Class, tone: SurfaceTone, state: Interaction) -> ToggleStyle;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CheckboxStyle {
    pub box_fill: Color, pub box_border: Border, pub box_radius: f32, pub box_size: f32,
    pub check_icon: &'static str, pub check_color: Color, pub check_size: f32, pub radio_dot: Option<f32>,
    pub label_color: Color, pub label_text: TypeStyle, pub gap: f32,
    pub focus_ring: Option<FocusRing>, pub transition: Option<Transition>,
}

pub trait CheckboxCatalog {
    type Class: Copy + Default;
    fn checkbox_style(&self, class: Self::Class, tone: SurfaceTone, state: Interaction) -> CheckboxStyle;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SegmentedStyle {
    pub container_fill: Color, pub container_border: Border, pub container_radius: f32,
    pub pad: f32, pub gap: f32, pub item_fill: Color, pub item_border: Border, pub item_radius: f32,
    pub text_color: Color, pub icon_color: Color, pub text: TypeStyle, pub icon_size: f32,
    pub focus_ring: Option<FocusRing>, pub transition: Option<Transition>,
}

pub trait SegmentedCatalog {
    type Class: Copy + Default;
    fn segmented_style(&self, class: Self::Class, tone: SurfaceTone, state: Interaction) -> SegmentedStyle;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MenuButtonMetrics {
    pub pad_x: f32, pub icon_pad_x: f32, pub icon_size: f32, pub icon_gap: f32,
    pub chevron_size: f32, pub text_gap: f32, pub label_ink: Option<f32>,
}

impl MenuButtonMetrics {
    pub fn label_start(self, has_icon: bool, height: f32) -> f32 {
        match (has_icon, self.label_ink) {
            (true, _) => self.icon_pad_x + self.icon_size + self.icon_gap,
            (false, Some(ink)) => ((height - ink) * 0.5).round(),
            (false, None) => self.pad_x,
        }
    }

    pub fn natural_width(self, has_icon: bool, label_width: f32, height: f32) -> f32 {
        self.label_start(has_icon, height) + label_width + self.text_gap + self.chevron_size + self.pad_x
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MenuButtonStyle {
    pub fill: Color, pub border: Border, pub radius: f32,
    pub text_color: Color, pub icon_color: Color, pub chevron_color: Color,
    pub text: TypeStyle, pub metrics: MenuButtonMetrics, pub dropdown_icon: &'static str,
    pub focus_ring: Option<FocusRing>, pub transition: Option<Transition>,
}

pub trait MenuButtonCatalog {
    type Class: Copy + Default;
    fn menu_button_style(&self, class: Self::Class, tone: SurfaceTone, state: Interaction) -> MenuButtonStyle;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextInputStyle {
    pub fill: Color, pub border: Border, pub error_border: Border, pub radius: f32, pub icon: Option<(&'static str, f32)>,
    pub clear: Option<(&'static str, f32)>, pub text_color: Color, pub placeholder_color: Color, pub selection_fill: Color,
    pub preedit_color: Color, pub caret_color: Color, pub caret_width: f32,
    pub text: TypeStyle, pub pad_x: f32, pub height: f32,
    pub focus_ring: Option<FocusRing>, pub transition: Option<Transition>,
}

pub trait TextInputCatalog {
    type Class: Copy + Default;
    fn text_input_style(&self, class: Self::Class, kind: crate::widget::TextFieldKind, tone: SurfaceTone, state: Interaction) -> TextInputStyle;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TabBarStyle {
    pub strip_fill: Color, pub tab_fill: Color, pub tab_border: Border, pub tab_radius: f32,
    pub text_color: Color, pub icon_color: Color, pub text: TypeStyle, pub icon_size: f32,
    pub pad_x: f32, pub icon_gap: f32, pub grip_dot_color: Color, pub grip_dot_radius: f32,
    pub grip_dot_spacing: f32, pub grip_min_width: f32, pub min_tab_width: f32, pub min_text_width: f32,
    pub focus_ring: Option<FocusRing>, pub transition: Option<Transition>,
    pub strip_contrast: Option<ContrastFill>, pub tab_contrast: Option<ContrastFill>, pub selected_contrast: Option<ContrastFill>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ContrastFill { pub rule: ctk_scene::GlassContrast, pub fallback: Color }

impl ContrastFill {
    pub fn over_canvas(contrast: Option<Self>, mode: ctk_scene::GlassMode) -> Option<Self> {
        contrast.filter(|_| mode == ctk_scene::GlassMode::CanvasBlur)
    }
}

pub trait TabBarCatalog {
    type Class: Copy + Default;
    fn tab_bar_style(&self, class: Self::Class, tone: SurfaceTone, state: Interaction) -> TabBarStyle;
    fn tab_bar_measure_style(&self, class: Self::Class, tone: SurfaceTone) -> TabBarStyle {
        self.tab_bar_style(class, tone, Interaction::NONE)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollbarStyle {
    pub track_fill: Color, pub thumb_fill: Color, pub thickness: f32,
    pub end_inset: f32, pub edge_inset: f32, pub min_length: f32, pub transition: Option<Transition>, pub fade: Option<Transition>,
}

pub trait ScrollbarCatalog {
    type Class: Copy + Default;
    fn scrollbar_style(&self, class: Self::Class, tone: SurfaceTone, state: Interaction) -> ScrollbarStyle;
    fn panel_scrollbar_style(&self, class: Self::Class, tone: SurfaceTone, state: Interaction) -> ScrollbarStyle {
        self.scrollbar_style(class, tone, state)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SeparatorStyle { pub color: Color, pub thickness: f32, pub radius: f32 }

pub trait SeparatorCatalog {
    type Class: Copy + Default;
    fn separator_style(&self, class: Self::Class, tone: SurfaceTone) -> SeparatorStyle;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MenuStyle {
    pub surface: GlassSurfaceStyle, pub surface_shape: ShapeKind, pub surface_glass: Option<ctk_scene::GlassMode>,
    pub pad_x: f32, pub pad_y: f32, pub row_height: f32, pub separator_height: f32, pub separator_color: Color,
    pub anchor_align: crate::PlacementAlign, pub anchor_gap: f32, pub submenu_gap: f32, pub has_pointer: bool, pub background_clip: ctk_scene::BackgroundClip,
    pub label_list: bool, pub item_pad_x: f32, pub shortcut_gap: f32, pub arrow_outset: f32, pub gutter_gap: f32,
    pub min_width: f32, pub max_width: f32, pub item_radius: f32, pub item_fill: Color, pub chosen_fill: Color,
    pub text_color: Color, pub shortcut_color: Color, pub icon_color: Color, pub submenu_color: Color, pub check_color: Color,
    pub text: TypeStyle, pub shortcut_text: TypeStyle, pub icon_size: f32, pub radio_diameter: f32, pub radio_ring_diameter: f32, pub radio_ring: Border, pub radio_as_check: bool, pub item_focus_ring: bool,
    pub check_icon: &'static str, pub back_icon: &'static str, pub submenu_icon: &'static str, pub transition: Option<Transition>,
    pub motion: PopupMotion, pub check_row: Option<MenuCheckRow>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MenuCheckRow {
    pub height: f32, pub pad_x: f32, pub radius: f32, pub fill: Color, pub check: CheckboxStyle, pub label_indent: f32,
}

impl MenuStyle {
    pub(crate) fn label_offset(self, gutter_slots: u8) -> f32 {
        self.item_pad_x + f32::from(gutter_slots) * (self.icon_size + self.gutter_gap)
    }
}

pub trait MenuCatalog {
    type Class: Copy + Default;
    fn menu_style(&self, class: Self::Class, tone: SurfaceTone, state: Interaction) -> MenuStyle;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TooltipStyle {
    pub surface_fill: Color, pub surface_border: Border, pub radius: f32,
    pub text_color: Color, pub text: TypeStyle, pub pad_x: f32, pub pad_y: f32, pub max_width: f32,
    pub key_color: Color, pub figure: TypeStyle, pub row_gap: f32, pub column_gap: f32, pub section_gap: f32,
    pub motion: PopupMotion,
}

pub trait TooltipCatalog {
    type Class: Copy + Default;
    fn tooltip_style(&self, class: Self::Class, tone: SurfaceTone) -> TooltipStyle;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DialogStyle {
    pub motion: MotionTokens, pub scrim: Color, pub surface_fill: Color, pub glass: Option<ctk_scene::GlassMode>, pub surface_border: Border, pub radius: f32,
    pub shape: ShapeKind, pub shadows: [BoxShadow; 3], pub page_shadow: BoxShadow, pub highlight: Color,
    pub heading_color: Color, pub heading: TypeStyle, pub body_color: Color, pub body: TypeStyle,
    pub gap: f32, pub response_height: f32, pub close_icon: &'static str, pub close_fill: Color,
    pub close_border: Border, pub close_icon_color: Color, pub row_radius: f32, pub row_fill: Color, pub row_selected_fill: Color,
    pub row_selected_border: Border, pub row_text: TypeStyle, pub row_text_color: Color,
    pub row_disabled_color: Color, pub check_icon: &'static str,
}

pub trait DialogCatalog {
    type Class: Copy + Default;
    fn dialog_style(&self, class: Self::Class, tone: SurfaceTone, state: Interaction) -> DialogStyle;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReorderStyle {
    pub ghost_fill: Color, pub ghost_shadow: Shadow, pub ghost_border: f32, pub corner_fit: f32, pub shape: ShapeKind,
    pub accent: Color, pub remove: Color,
    pub indicator: Color, pub indicator_fill: Color, pub indicator_border: f32, pub indicator_radius: f32,
    pub copy_badge_size: f32, pub copy_badge_icon_size: f32, pub copy_badge_border: f32,
    pub copy_badge_offset: [f32; 2], pub copy_badge_fill: Color, pub copy_badge_fg: Color,
    pub copy_badge_icon: &'static str,
    pub bin_fill: Color, pub bin_border: Border, pub bin_shadow: Shadow, pub bin_icon_color: Color,
    pub bin_hover_fill: Color, pub bin_hover_border: Border, pub bin_hover_icon_color: Color,
    pub bin_icon: &'static str, pub bin_icon_size: f32,
}

pub trait ReorderCatalog {
    fn reorder_style(&self, tone: SurfaceTone) -> ReorderStyle;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ToastStyle { pub fill: Color, pub border: Border, pub radius: f32, pub text_color: Color, pub text: TypeStyle }

pub trait ToastCatalog {
    type Class: Copy + Default;
    fn toast_style(&self, class: Self::Class, tone: SurfaceTone) -> ToastStyle;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowControlsStyle {
    pub disc_fill: Color, pub disc_border: Border, pub focus_ring: Option<FocusRing>,
    pub icon_color: Color, pub icon_size: f32, pub disc_padding: f32,
    pub minimize_icon: &'static str, pub maximize_icon: &'static str,
    pub restore_icon: &'static str, pub close_icon: &'static str, pub transition: Option<Transition>,
}

impl WindowControlsStyle {
    pub fn disc(&self, tile: Rect) -> Rect {
        let d = (self.icon_size + 2.0 * self.disc_padding).min(tile.width).min(tile.height);
        Rect::new(tile.x + (tile.width - d) * 0.5, tile.y + (tile.height - d) * 0.5, d, d)
    }
}

pub trait WindowControlsCatalog {
    type Class: Copy + Default;
    fn window_controls_style(
        &self, class: Self::Class, button: crate::WindowControlButton, shape: crate::WindowControlShape, tone: SurfaceTone, state: Interaction,
    ) -> WindowControlsStyle;
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassSurfaceStyle { pub tint: Color, pub border: Border, pub shadow: Shadow, pub radius: f32, pub contrast: Option<ContrastFill> }

pub trait SurfaceCatalog {
    type Class: Copy + Default;
    fn surface_style(&self, class: Self::Class, tone: SurfaceTone) -> GlassSurfaceStyle;
}

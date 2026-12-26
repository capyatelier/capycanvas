use crate::HexColor;
use layer_core::color::RgbSpace;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Transparency {
    Off,
    Low,
    #[default]
    Medium,
    High,
}

impl Transparency {
    pub const CHOICES: [(Self, &'static str); 4] = [
        (Self::Off, "Off"),
        (Self::Low, "Low"),
        (Self::Medium, "Medium"),
        (Self::High, "High"),
    ];
    pub const fn enabled(self) -> bool {
        !matches!(self, Self::Off)
    }
    pub const fn uses_glass(self, high_contrast: bool) -> bool {
        !high_contrast && self.enabled()
    }
    const fn alphas(self, dark: bool) -> [f32; 4] {
        match (self, dark) {
            (Self::Off, _) => [1.; 4],
            (Self::Low, false) => [0.94, 0.78, 0.78, 0.71],
            (Self::Medium, false) => [0.76, 0.54, 0.59, 0.51],
            (Self::High, false) => [0.56, 0.34, 0.4, 0.43],
            (Self::Low, true) => [0.96, 0.86, 0.86, 0.884],
            (Self::Medium, true) => [0.845, 0.705, 0.735, 0.77],
            (Self::High, true) => [0.72, 0.5, 0.55, 0.646],
        }
    }
    pub const fn surface_alpha(self, dark: bool) -> f32 {
        self.alphas(dark)[0]
    }
    pub const fn blur(self) -> BlurStyle {
        match self {
            Self::Off => BlurStyle { levels: 0, offset: 0. },
            Self::Low | Self::Medium | Self::High => BlurStyle { levels: 3, offset: 3.4 },
        }
    }
    const fn shading(self) -> Shading {
        match self {
            Self::Off | Self::Low => Shading { panel_reach: 0.02, strip_reach: 0.08, panel_chroma_cut: 0.84, strip_chroma_cut: 0.6 },
            Self::Medium => Shading { panel_reach: 0.06, strip_reach: 0.14, panel_chroma_cut: 0.65, strip_chroma_cut: 0.35 },
            Self::High => Shading { panel_reach: 0.1, strip_reach: 0.2, panel_chroma_cut: 0.5, strip_chroma_cut: 0.2 },
        }
    }
    const fn contrast_gap(self, dark: bool) -> Option<f32> {
        match (self, dark) {
            (Self::Off, _) => None,
            (Self::Low, false) => Some(0.44),
            (Self::Low, true) => Some(0.40),
            (Self::Medium, _) => Some(0.32),
            (Self::High, false) => Some(0.21),
            (Self::High, true) => Some(0.26),
        }
    }
}

const CONTRAST_FLOOR: f32 = 0.32;
const CHROMA_FALLOFF: f32 = 0.6;
const HOVER_STEP: [f32; 2] = [0.0438, 0.0765];
const SWITCHER_STEP: [f32; 2] = [0.0812, 0.0199];
const END_MARGIN: f32 = 0.04;
const LIGHT_CHROMA_SHARE: f32 = 1.5;

struct Shading {
    panel_reach: f32,
    strip_reach: f32,
    panel_chroma_cut: f32,
    strip_chroma_cut: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct GlassContrast {
    pub ink: f32,
    pub lighter: bool,
    pub gap: f32,
    pub floor: f32,
    pub chroma_falloff: f32,
    pub hover: f32,
    pub switcher: f32,
    pub panel_toward: f32,
    pub strip_floor: f32,
    pub panel_floor: f32,
    pub strip_headroom: f32,
    pub panel_headroom: f32,
    pub strip_chroma_cut: f32,
    pub panel_chroma_cut: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct BlurStyle {
    pub levels: u32,
    pub offset: f32,
}

pub use layer_color::GlassColor;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct GlassPalette {
    pub transparency: Transparency,
    pub blur: BlurStyle,
    pub panel: GlassColor,
    pub strip: GlassColor,
    pub source: GlassColor,
    pub open_tile: GlassColor,
    pub chip: GlassColor,
    pub switcher: GlassColor,
    pub selection: GlassColor,
    pub header_selection: GlassColor,
    pub switcher_selection: GlassColor,
    pub document_tab: GlassColor,
    pub contrast: Option<GlassContrast>,
}

fn rgb(color: HexColor) -> [f32; 3] {
    color.0.map(|v| f32::from(v) / 255.)
}

fn mix(a: [f32; 3], b: [f32; 3], amount: f32) -> [f32; 3] {
    std::array::from_fn(|i| a[i] * (1. - amount) + b[i] * amount)
}

const DARK_GREY: [f32; 3] = [0.2; 3];
const SELECTED_CONTRAST: f32 = 0.6;

fn lab(c: [f32; 3]) -> [f64; 3] {
    layer_core::color::oklab::to_lab(c.map(|v| RgbSpace::Srgb.decode(f64::from(v))))
}

fn difference(a: [f32; 3], b: [f32; 3]) -> f32 {
    let [a, b] = [lab(a), lab(b)];
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt() as f32
}

fn distinct(target: [f32; 3], opaque_parent: [f32; 3], parent: GlassColor, base: [f32; 3], alpha: f32) -> GlassColor {
    let opaque = difference(target, opaque_parent);
    let under = parent.composite(base);
    let contrast = |glass: GlassColor| {
        [[1.; 3], DARK_GREY]
            .into_iter()
            .map(|backdrop| {
                let below = parent.composite(backdrop);
                difference(glass.composite(below), below)
            })
            .fold(f32::INFINITY, f32::min)
    };
    let mut best = GlassColor::over(target, under, alpha);
    if alpha >= 1. || opaque <= 0. {
        return best;
    }
    for step in 0..=100 {
        let candidate = GlassColor::over(target, under, alpha + (1. - alpha) * step as f32 / 100.);
        if contrast(candidate) >= SELECTED_CONTRAST * opaque {
            return candidate;
        }
        if contrast(candidate) > contrast(best) {
            best = candidate;
        }
    }
    best
}

impl GlassPalette {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        transparency: Transparency,
        dark: bool,
        bg: HexColor,
        panel: HexColor,
        tabbar: HexColor,
        selection: HexColor,
        header_selection: HexColor,
        text: HexColor,
    ) -> Self {
        let [surface, strip, inner, floating] = transparency.alphas(dark);
        let joined = if strip < 1. { 1. - (1. - surface) / (1. - strip) } else { 1. };
        let [bg, panel, tabbar] = [bg, panel, tabbar].map(rgb);
        let source = mix(panel, [0.; 3], 0.08);
        let glass_panel = GlassColor::over(panel, bg, surface);
        let glass_strip = GlassColor::over(tabbar, bg, strip);
        let chip = GlassColor::over(bg, bg, floating);
        let (switcher, glass_switcher) = if dark {
            (panel, glass_panel)
        } else {
            let switcher = if transparency.enabled() { mix(tabbar, bg, 0.25) } else { tabbar };
            (switcher, GlassColor::over(switcher, bg, floating))
        };
        let [selection, header_selection] = [selection, header_selection].map(rgb);
        Self {
            transparency,
            blur: transparency.blur(),
            panel: glass_panel,
            strip: glass_strip,
            source: GlassColor::over(source, bg, strip),
            open_tile: GlassColor::over(panel, source, joined),
            chip,
            switcher: glass_switcher,
            selection: distinct(selection, panel, glass_panel, bg, inner),
            header_selection: distinct(header_selection, bg, chip, bg, inner),
            switcher_selection: distinct(header_selection, switcher, glass_switcher, bg, inner),
            document_tab: glass_panel,
            contrast: transparency.contrast_gap(dark).map(|gap| {
                let ink = text.oklab()[0] as f32;
                let depth = |color: [f32; 3]| (lab(color)[0] as f32 - ink) * if dark { -1. } else { 1. };
                let limit = if dark { ink } else { 1. - ink };
                let [switcher, hover] = [SWITCHER_STEP, HOVER_STEP].map(|steps| steps[usize::from(dark)]);
                let resting = depth(bg).max(gap);
                let panel_toward = resting - depth(glass_panel.composite(bg)).clamp(CONTRAST_FLOOR, limit);
                let separation = (panel_toward + switcher).abs();
                let [panel, strip] = [resting - panel_toward, resting + switcher];
                let Shading { panel_reach, strip_reach, panel_chroma_cut, strip_chroma_cut } = transparency.shading();
                let [panel_chroma_cut, strip_chroma_cut] = [panel_chroma_cut, strip_chroma_cut].map(|cut| if dark { cut } else { (1. - (1. - cut) * LIGHT_CHROMA_SHARE).max(0.) });
                let (strip_floor, panel_floor, strip_cap, panel_cap) = if panel < strip {
                    let panel_floor = (panel - panel_reach).max(CONTRAST_FLOOR);
                    let panel_cap = (panel + panel_reach).min(limit - separation.max(END_MARGIN));
                    ((panel_floor + separation).max(CONTRAST_FLOOR + hover), panel_floor, (strip + strip_reach).min(limit), panel_cap)
                } else {
                    let strip_floor = (strip - strip_reach).max(CONTRAST_FLOOR + hover);
                    let panel_cap = (panel + panel_reach).min(limit - END_MARGIN);
                    (strip_floor, (panel - panel_reach).max(strip_floor + separation), panel_cap - separation, panel_cap)
                };
                let [strip_headroom, panel_headroom] = [limit - strip_cap, limit - panel_cap];
                GlassContrast {
                    ink,
                    lighter: !dark,
                    gap,
                    floor: CONTRAST_FLOOR,
                    chroma_falloff: CHROMA_FALLOFF,
                    hover,
                    switcher,
                    panel_toward,
                    strip_floor,
                    panel_floor,
                    strip_headroom,
                    panel_headroom,
                    strip_chroma_cut,
                    panel_chroma_cut,
                }
            }),
        }
    }
    pub fn surfaces(&self) -> [GlassColor; 5] {
        [self.panel, self.strip, self.source, self.chip, self.switcher]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Platform, Settings, Theme};

    fn close(a: [f32; 3], b: [f32; 3], tolerance: f32) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() <= tolerance)
    }

    #[test]
    fn glass_over_the_base_reproduces_the_opaque_theme() {
        for (transparency, theme) in [Transparency::Low, Transparency::Medium, Transparency::High]
            .into_iter()
            .flat_map(|t| [(t, Theme::Dark), (t, Theme::Light)])
        {
            let settings = Settings { transparency, ..Settings::default() };
            let p = settings.palette(theme, Platform::Gtk, None);
            if theme == Theme::Light {
                assert!(p.glass.strip.0[3] < p.glass.panel.0[3]);
                continue;
            }
            let g = p.glass;
            let bg = rgb(p.bg);
            assert!(close(g.panel.composite(bg), rgb(p.panel), 1. / 255.));
            assert!(close(g.strip.composite(bg), rgb(p.tabbar), 1. / 255.));
            assert!(close(g.selection.composite(g.panel.composite(bg)), rgb(p.selection), 1. / 255.));
            assert!(g.strip.0[3] < g.panel.0[3], "inactive tab strips show more of the canvas");
        }
    }

    #[test]
    fn open_tiles_match_the_panel_body_over_any_backdrop() {
        for transparency in [Transparency::Low, Transparency::Medium, Transparency::High] {
            let g = Settings { transparency, ..Settings::default() }
                .palette(Theme::Dark, Platform::Gtk, None)
                .glass;
            for backdrop in [[0.; 3], [1.; 3], [0.9, 0.2, 0.1], [0.1, 0.4, 0.8]] {
                let body = g.panel.composite(backdrop);
                let tile = g.open_tile.composite(g.source.composite(backdrop));
                assert!(close(body, tile, 1. / 255.), "{transparency:?} {backdrop:?}");
            }
        }
    }

    fn lightness(rgb: [f32; 3]) -> f32 {
        let [r, g, b] = rgb.map(layer_core::color::srgb_decode);
        (0.2126 * r + 0.7152 * g + 0.0722 * b).max(0.).cbrt()
    }

    fn visibility(glass: GlassColor) -> f32 {
        let veil = |backdrop: [f32; 3]| (lightness(glass.composite(backdrop)) - lightness(backdrop)).abs();
        let artwork = (0..64).map(|i| veil([i as f32 / 63.; 3])).sum::<f32>() / 64.;
        veil([1.; 3]) / 3. + artwork * 2. / 3.
    }

    fn best_alpha(cost: impl Fn(f32) -> f32) -> f32 {
        (5..=100)
            .map(|i| i as f32 / 100.)
            .min_by(|a, b| cost(*a).total_cmp(&cost(*b)))
            .unwrap()
    }

    #[test]
    fn floating_chrome_alphas_are_calibrated_and_invisible_over_the_base() {
        let glass = |transparency, theme| {
            Settings { transparency, ..Settings::default() }.palette(theme, Platform::Gtk, None)
        };
        for transparency in [Transparency::Low, Transparency::Medium, Transparency::High] {
            for theme in [Theme::Dark, Theme::Light] {
                let p = glass(transparency, theme);
                let (g, base) = (p.glass, rgb(p.bg));
                assert!(close(g.chip.composite(base), base, 1. / 255.), "invisible over the surround");
                assert!(g.chip.0[3] < g.panel.0[3]);
                let optimum = if theme == Theme::Dark {
                    best_alpha(|a| (visibility(GlassColor::over(base, base, a)) - visibility(g.panel)).abs())
                } else {
                    let paper = if transparency == Transparency::High { 1. } else { 2. };
                    best_alpha(|a| {
                        let chip = GlassColor::over(base, base, a);
                        paper * difference(chip.composite([1.; 3]), g.panel.composite([1.; 3])).powi(2)
                            + difference(chip.composite(DARK_GREY), g.strip.composite(DARK_GREY)).powi(2)
                    })
                };
                assert!((g.chip.0[3] - optimum).abs() <= 0.011, "{theme:?} {transparency:?}: {} vs {optimum}", g.chip.0[3]);
            }
        }
    }

    #[test]
    fn selected_states_keep_most_of_their_opaque_contrast() {
        for theme in [Theme::Dark, Theme::Light] {
            let opaque = Settings { transparency: Transparency::Off, ..Settings::default() }
                .palette(theme, Platform::Gtk, None);
            for transparency in [Transparency::Low, Transparency::Medium, Transparency::High] {
                let p = Settings { transparency, ..Settings::default() }.palette(theme, Platform::Gtk, None);
                let g = p.glass;
                assert_eq!(g.document_tab, g.panel, "the selected drawing tab is panel glass");
                let [target, under] = [rgb(opaque.selection), rgb(opaque.panel)];
                let full = difference(target, under);
                let seen = |glass: GlassColor| {
                    [[1.; 3], DARK_GREY]
                        .into_iter()
                        .map(|backdrop| {
                            let below = g.panel.composite(backdrop);
                            difference(glass.composite(below), below)
                        })
                        .fold(f32::INFINITY, f32::min)
                };
                let best = (0..=100)
                    .map(|i| seen(GlassColor::over(target, under, i as f32 / 100.)))
                    .fold(0., f32::max);
                assert!(
                    seen(g.selection) >= (SELECTED_CONTRAST * full).min(best) - 1e-3,
                    "{theme:?} {transparency:?}: {} of {full}",
                    seen(g.selection)
                );
            }
        }
    }

    #[test]
    fn every_enabled_level_blurs_alike_and_steps_match_todays_default_colors() {
        let oklab_l = |c: [f32; 3]| layer_core::color::oklab::to_lab(c.map(|v| RgbSpace::Srgb.decode(f64::from(v))))[0];
        for theme in [Theme::Light, Theme::Dark] {
            let p = Settings::default().palette(theme, Platform::Gtk, None);
            let [bg, text, tabbar] = [p.bg, p.text, p.tabbar].map(rgb);
            let contrast = p.glass.contrast.unwrap();
            let step = |target: [f32; 3]| ((oklab_l(target) - oklab_l(bg)).abs() * 1e4).round() as f32 / 1e4;
            assert_eq!(contrast.hover, step(mix(bg, text, 0.10)), "{theme:?} hover");
            assert_eq!(contrast.switcher, step(tabbar), "{theme:?} switcher matches the panel tab strip over the surround");
            assert_eq!(contrast.ink, p.text.oklab()[0] as f32);
            assert_eq!(contrast.lighter, theme == Theme::Light);
            let side = if contrast.lighter { 1. } else { -1. };
            for transparency in [Transparency::Low, Transparency::Medium, Transparency::High] {
                let g = Settings { transparency, ..Settings::default() }.palette(theme, Platform::Gtk, None).glass;
                assert_eq!(g.blur, Transparency::Medium.blur());
                let c = g.contrast.unwrap();
                assert!(c.gap > 0.2 && c.floor == 0.32);
                let own = side * (oklab_l(bg) as f32 - c.ink);
                let limit = if c.lighter { 1. - c.ink } else { c.ink };
                let strip = |depth: f32| (depth + c.switcher).clamp(c.strip_floor, limit - c.strip_headroom);
                let panel = |depth: f32| (depth - c.panel_toward).clamp(c.panel_floor, limit - c.panel_headroom);
                let hover = |depth: f32| (depth - c.hover).clamp(c.floor, limit - c.strip_headroom - c.hover);
                assert!(own >= c.gap && (c.strip_floor..=limit - c.strip_headroom).contains(&(own + c.switcher))
                    && (c.panel_floor..=limit - c.panel_headroom).contains(&(own - c.panel_toward))
                    && (c.floor..=limit - c.strip_headroom - c.hover).contains(&(own - c.hover)),
                    "{theme:?} {transparency:?}: the surround rests outside the gap and both steps stay inside their floors and limit");
                assert!((c.ink + side * panel(own) - oklab_l(g.panel.composite(bg)) as f32).abs() < 1e-5,
                    "{theme:?} {transparency:?}: the panel rule over the surround lands on today's panel");
                assert!(c.panel_chroma_cut > c.strip_chroma_cut && limit - c.panel_headroom - c.panel_floor < limit - c.strip_headroom - c.strip_floor,
                    "{theme:?} {transparency:?}: panels show less of the painting than their strips");
                assert!(c.panel_headroom >= END_MARGIN, "{theme:?} {transparency:?}: panels stop short of white and black, so bright colour behind them stays tinted");
                let cuts = match (c.lighter, transparency) {
                    (false, Transparency::Low) => [0.84, 0.6],
                    (false, Transparency::Medium) => [0.65, 0.35],
                    (false, _) => [0.5, 0.2],
                    (true, Transparency::Low) => [0.76, 0.4],
                    (true, Transparency::Medium) => [0.475, 0.025],
                    (true, _) => [0.25, 0.],
                };
                assert!([c.panel_chroma_cut, c.strip_chroma_cut].iter().zip(cuts).all(|(got, want)| (got - want).abs() < 1e-5),
                    "{theme:?} {transparency:?}: light glass keeps one and a half times dark glass's share of the colour: {:?}", [c.panel_chroma_cut, c.strip_chroma_cut]);
                let separation = (strip(own) - panel(own)).abs();
                for depth in (0..=100).map(|i| c.gap + (limit - c.gap) * i as f32 / 100.) {
                    assert!((strip(depth) - panel(depth)).abs() >= separation - 1e-5,
                        "{theme:?} {transparency:?}: at depth {depth} the selected tab stays as far from its strip as over the surround");
                    assert!((hover(depth) - strip(depth)).abs() >= c.hover - 1e-5,
                        "{theme:?} {transparency:?}: at depth {depth} a hovered tab stands out from its strip");
                }
            }
            let off = Settings { transparency: Transparency::Off, ..Settings::default() }.palette(theme, Platform::Gtk, None);
            assert_eq!(off.glass.contrast, None);
        }
    }

    #[test]
    fn off_is_opaque() {
        assert_eq!(Settings::default().transparency, Transparency::Medium);
        let p = Settings { transparency: Transparency::Off, ..Settings::default() }
            .palette(Theme::Light, Platform::Gtk, None);
        assert!(!p.glass.transparency.enabled());
        assert_eq!(p.glass.panel.0[3], 1.);
        assert!(close(p.glass.panel.composite([0.5; 3]), rgb(p.panel), 1e-6));
        for theme in [Theme::Dark, Theme::Light] {
            let p = Settings { transparency: Transparency::Off, ..Settings::default() }.palette(theme, Platform::Web, None);
            let g = p.glass;
            for (glass, opaque) in [
                (g.panel, p.panel),
                (g.strip, p.tabbar),
                (g.switcher, if theme == Theme::Dark { p.panel } else { p.tabbar }),
                (g.open_tile, p.panel),
                (g.chip, p.bg),
                (g.selection, p.selection),
                (g.header_selection, p.header_selection),
                (g.switcher_selection, p.header_selection),
                (g.document_tab, p.panel),
            ] {
                let [r, g, b] = rgb(opaque);
                assert_eq!(glass.0, [r, g, b, 1.], "{theme:?}: hosts may apply glass colors in every mode");
            }
        }
    }
}


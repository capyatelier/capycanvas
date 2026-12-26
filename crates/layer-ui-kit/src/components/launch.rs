use ctk::{MotionTokens, PaintCtx};
use ctk_scene::{Color, CursorIcon, Radii, Rect};
use layer_ui::{LAUNCH_BAR_HEIGHT, LAUNCH_BAR_WIDTH_RATIO, LAUNCH_CAPTION_GAP, LAUNCH_REVEAL_MS, LaunchMark, LaunchView, launch_mark_size};
#[cfg(test)]
use layer_ui::{LAUNCH_FILL_ALPHA, LAUNCH_TRACK_ALPHA};

use crate::CapyTheme;

pub struct LaunchCover<T> {
    pub mark: Option<LaunchMark>,
    pub progress: f32,
    pub input: Option<T>,
    pub background: Color,
}

pub struct LaunchCoverLayout {
    pub mark: Rect,
    pub bar: Rect,
}

impl<T: Clone> LaunchCover<T> {
    pub fn layout(&self, [width, height]: [f32; 2]) -> LaunchCoverLayout {
        let size = launch_mark_size([width, height]);
        let mark = Rect::new(((width - size) * 0.5).round(), ((height - size) * 0.5).round(), size, size);
        let ink_bottom = self.mark.map_or(0.5, |mark| mark.ink_bottom);
        let top = (height * 0.5 + size * (ink_bottom - 0.5) + LAUNCH_CAPTION_GAP).round();
        let bar_width = (size * LAUNCH_BAR_WIDTH_RATIO).round();
        LaunchCoverLayout { mark, bar: Rect::new(((width - bar_width) * 0.5).round(), top, bar_width, LAUNCH_BAR_HEIGHT) }
    }

    pub fn paint<O>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, viewport: [f32; 2]) -> LaunchCoverLayout {
        let layout = self.layout(viewport);
        ctx.declare(Rect::from_size(viewport)).fill(self.background).finish();
        if let Some(input) = self.input.clone() {
            ctx.hit_unconditional_cursor(Rect::from_size(viewport), CursorIcon::Default, input);
        }
        if let Some(mark) = self.mark {
            ctx.declare(layout.mark).icon(mark.icon, theme.palette.text, Some(layout.mark.width)).finish();
        }
        let trough = theme.launch_trough();
        let radii = Radii::capsule(layout.bar);
        ctx.declare(layout.bar).radii(radii).fill(trough.track_fill).finish();
        let filled = Rect::new(layout.bar.x, layout.bar.y, (layout.bar.width * self.progress.clamp(0.0, 1.0)).round(), layout.bar.height);
        if filled.width > 0.0 {
            ctx.declare(filled).radii(radii).fill(trough.track_filled).finish();
        }
        layout
    }
}

const MS: u64 = 1_000_000;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LaunchTimeline {
    reveal_ns: Option<u64>,
    done: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LaunchFrame {
    pub opacity: f32,
    pub takes_input: bool,
}

impl LaunchTimeline {
    pub fn sync(&mut self, view: LaunchView, now_ns: u64, reduced: bool) {
        if view.visible {
            (self.reveal_ns, self.done) = (None, false);
        } else if !view.finished || !view.revealing || reduced {
            self.done = true;
        } else if !self.done {
            self.reveal_ns.get_or_insert(now_ns);
        }
    }

    pub fn covers(&self) -> bool { !self.done }

    pub fn animating(&self) -> bool { self.covers() && self.reveal_ns.is_some() }

    pub fn frame(&mut self, motion: &MotionTokens, now_ns: u64, reduced: bool) -> Option<LaunchFrame> {
        let reveal = self.reveal_ns.map(|start| {
            if reduced { 1.0 } else { (now_ns.saturating_sub(start) as f32 / (LAUNCH_REVEAL_MS * MS) as f32).min(1.0) }
        });
        self.done |= reveal == Some(1.0);
        self.covers().then(|| LaunchFrame {
            opacity: reveal.map_or(1.0, |t| 1.0 - motion.ease_out.sample(t)),
            takes_input: reveal.is_none(),
        })
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::sync::Arc;

    use ctk::{Component, Components, SceneAssembly};
    use ctk_scene::{SceneTransaction, Size, TransformTree};
    use resvg::{tiny_skia, usvg};

    use super::*;
    use crate::color_shaders::gpu_tests::render_scene;

    const VIEWPORT: [f32; 2] = [800.0, 640.0];

    struct Cover(LaunchMark, f32, layer_ui::gallery::ScreenMode);

    impl Component for Cover {
        type Key = u8;
        type BuildCtx<'a> = CapyTheme;
        type EventCtx<'a> = ();
        type Target = ();
        type Msg = ();
        fn key(&self) -> u8 { 0 }

        fn build(&mut self, inputs: &mut ctk::BuildInputs<'_, '_, Self>, ctx: &mut PaintCtx<'_, (), u8>) {
            let theme = inputs.current_frame();
            let cover = LaunchCover::<()> { mark: Some(self.0), progress: self.1, input: None, background: theme.launch_background(self.2) };
            cover.paint(ctx, theme, VIEWPORT);
        }
    }

    fn render_cover_at(theme: &CapyTheme, mark: LaunchMark, scale: f32, progress: f32) -> (Vec<u8>, [u32; 2], LaunchCoverLayout) {
        render_cover_revealing(theme, mark, scale, progress, layer_ui::gallery::ScreenMode::Canvas)
    }

    fn render_cover_revealing(theme: &CapyTheme, mark: LaunchMark, scale: f32, progress: f32, screen: layer_ui::gallery::ScreenMode) -> (Vec<u8>, [u32; 2], LaunchCoverLayout) {
        let mut components = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        components.push(Cover(mark, progress, screen));
        let mut assembly = SceneAssembly::new(TransformTree::new(), VIEWPORT, scale, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        components.build_scene(theme, VIEWPORT, scale, &mut assembly.splice_target());
        let extent = VIEWPORT.map(|side| (side * scale) as u32);
        let mut tx = SceneTransaction::empty(Size::new(VIEWPORT[0], VIEWPORT[1]), scale);
        *Arc::make_mut(&mut tx.display_list) = assembly.list;
        let layout = LaunchCover::<()> { mark: Some(mark), progress, input: None, background: theme.palette.surround }.layout(VIEWPORT);
        (render_scene(extent, &tx, None), extent, layout)
    }

    fn reference_coverage(icon: &str, size_px: u32) -> tiny_skia::Pixmap {
        let svg = crate::capy_icons().svg(icon).unwrap().replace("currentColor", "#ffffff");
        let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).unwrap();
        let scale = size_px as f32 / tree.size().width().max(tree.size().height());
        let mut pixmap = tiny_skia::Pixmap::new(size_px, size_px).unwrap();
        resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
        pixmap
    }

    #[test]
    fn launch_mark_is_rasterized_at_the_device_size() {
        let theme = CapyTheme::dark_default();
        let (ink, ground) = (theme.palette.text.0, theme.palette.surround.0);
        let axis = [0, 1, 2].map(|k| (ink[k] - ground[k]) * 255.0);
        let axis_len = axis.iter().map(|v| v * v).sum::<f32>();
        for scale in [1.0_f32, 2.0, 3.0] {
            let icon = layer_ui::ZenIcon::LookingUp.launch_mark();
            let (pixels, extent, layout) = render_cover_at(&theme, icon, scale, 0.0);
            let rect = layout.mark;
            let size_px = (rect.width * scale).round() as u32;
            assert_eq!(size_px, (252.0 * scale) as u32);
            let reference = reference_coverage(icon.icon, size_px);
            let (left, top) = ((rect.x * scale) as u32, (rect.y * scale) as u32);
            let ground_px: [f32; 3] = std::array::from_fn(|k| ground[k] * 255.0);
            let mut worst = 0.0_f32;
            for y in (0..size_px).take_while(|y| ((top + y) as f32) < layout.bar.y * scale) {
                for x in 0..size_px {
                    let at = (((top + y) * extent[0] + left + x) * 4) as usize;
                    let along = (0..3).map(|k| (f32::from(pixels[at + k]) - ground_px[k]) * axis[k]).sum::<f32>() / axis_len;
                    let expected = f32::from(reference.pixel(x, y).unwrap().alpha()) / 255.0;
                    worst = worst.max((along - expected).abs());
                }
            }
            assert!(worst < 0.02, "the mark drifts {worst:.3} from a {size_px} px raster at {scale}x");
        }
    }

    #[test]
    fn launch_bar_fills_its_trough_in_proportion_to_progress_below_the_mark() {
        let settings = layer_ui::Settings::default();
        let theme = CapyTheme::for_theme(&settings, layer_ui::Theme::Dark, layer_ui::Platform::Web);
        let colors = layer_ui::LaunchColors::of(&settings.palette(layer_ui::Theme::Dark, layer_ui::Platform::Web, None));
        let rgb = |color: layer_ui::HexColor| color.0.map(|channel| f32::from(channel) / 255.0);
        let mark = layer_ui::ZenIcon::LookingUp.launch_mark();
        let mut previous = 0;
        for progress in [0.0_f32, 0.25, 0.5, 1.0] {
            let (pixels, extent, layout) = render_cover_at(&theme, mark, 1.0, progress);
            assert_eq!(layout.bar.width, (layout_width() * LAUNCH_BAR_WIDTH_RATIO).round());
            assert_eq!(layout.bar.height, LAUNCH_BAR_HEIGHT);
            assert!(layout.bar.y > layout.mark.y + layout.mark.height * mark.ink_bottom, "the bar sits below the capy's ink");
            let row = (layout.bar.y + layout.bar.height * 0.5) as u32;
            let at = |x: u32| -> [f32; 3] { std::array::from_fn(|k| f32::from(pixels[((row * extent[0] + x) * 4) as usize + k]) / 255.0) };
            let near = |pixel: [f32; 3], color: [f32; 3]| (0..3).all(|k| (pixel[k] - color[k]).abs() <= 2.0 / 255.0);
            let first = layout.bar.x as u32;
            let filled = (first..first + layout.bar.width as u32).filter(|&x| near(at(x), rgb(colors.fill))).count() as u32;
            let empty = (first..first + layout.bar.width as u32).filter(|&x| near(at(x), rgb(colors.track))).count() as u32;
            assert!(near(at(first - 4), rgb(colors.background)), "nothing is drawn beside the bar");
            assert!(filled >= previous, "the fill never shrinks");
            assert!(filled.abs_diff((layout.bar.width * progress) as u32) <= 3, "{progress}: {filled} of {} px filled", layout.bar.width);
            assert!(filled + empty >= layout.bar.width as u32 - 6, "the trough and fill cover the bar");
            previous = filled;
        }
    }

    fn layout_width() -> f32 { layer_ui::launch_mark_size(VIEWPORT) }

    #[test]
    fn launch_cover_fills_with_the_background_of_the_view_it_reveals() {
        use layer_ui::gallery::ScreenMode;
        let settings = layer_ui::Settings::default();
        for theme in [layer_ui::Theme::Dark, layer_ui::Theme::Light] {
            let palette = settings.palette(theme, layer_ui::Platform::Web, None);
            let cover = CapyTheme::for_theme(&settings, theme, layer_ui::Platform::Web);
            assert_eq!(cover.launch_background(ScreenMode::Canvas), cover.palette.surround, "{theme:?} canvas");
            assert_eq!(cover.launch_background(ScreenMode::Gallery), cover.gallery_tokens().background, "{theme:?} gallery");
            for screen in [ScreenMode::Canvas, ScreenMode::Gallery] {
                let colors = layer_ui::LaunchColors::over(&palette, crate::hex_from_color(cover.launch_background(screen)));
                let (pixels, _, _) = render_cover_revealing(&cover, layer_ui::ZenIcon::LookingUp.launch_mark(), 1.0, 0.0, screen);
                assert!((0..3).all(|k| pixels[k].abs_diff(colors.background.0[k]) <= 1), "{theme:?} {screen:?} first pixel {:?} is not {}", &pixels[..3], colors.background);
            }
        }
    }

    #[test]
    fn launch_colors_are_what_the_cover_paints() {
        let settings = layer_ui::Settings::default();
        for theme in [layer_ui::Theme::Dark, layer_ui::Theme::Light] {
            let colors = layer_ui::LaunchColors::of(&settings.palette(theme, layer_ui::Platform::Web, None));
            let cover = CapyTheme::for_theme(&settings, theme, layer_ui::Platform::Web);
            assert_eq!(cover.palette.surround, crate::color_from_hex(colors.background, 1.0), "{theme:?} background");
            assert_eq!(cover.palette.text, crate::color_from_hex(colors.mark, 1.0), "{theme:?} mark");
            assert_eq!(cover.palette.secondary_text, crate::color_from_hex(colors.notice, 1.0), "{theme:?} notice");
            let trough = cover.launch_trough();
            assert_eq!(trough.track_fill, cover.palette.text.with_alpha(LAUNCH_TRACK_ALPHA), "{theme:?} track");
            assert_eq!(trough.track_filled, cover.palette.text.with_alpha(LAUNCH_FILL_ALPHA), "{theme:?} fill");
            assert_eq!(trough.track_height, LAUNCH_BAR_HEIGHT, "{theme:?} bar height");
            let (pixels, _, _) = render_cover_at(&cover, layer_ui::ZenIcon::LookingUp.launch_mark(), 1.0, 0.0);
            assert_eq!(pixels[..3], colors.background.0, "{theme:?} first pixel");
        }
    }

    #[test]
    fn android_starting_window_has_the_gallery_launch_cover_background_of_the_system_or_the_painters_theme() {
        let main = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/layer-android/gpu/src/main");
        let read = |path: &str| std::fs::read_to_string(main.join(path)).unwrap();
        let settings = layer_ui::Settings::default();
        let colors = read("res/values/colors.xml");
        let themes = read("res/values/themes.xml");
        let between = |text: &str, start: &str, end: &str| text.split(start).nth(1).and_then(|rest| rest.split(end).next()).map(str::to_owned);
        for (theme, folder, color, splash) in [
            (layer_ui::Theme::Light, "values", "capy_launch_light", "CapyLaunch.Light"),
            (layer_ui::Theme::Dark, "values-night", "capy_launch_dark", "CapyLaunch.Dark"),
        ] {
            let cover = CapyTheme::for_theme(&settings, theme, layer_ui::Platform::Android).launch_background(layer_ui::gallery::ScreenMode::Gallery);
            assert_eq!(between(&colors, &format!(r#"<color name="{color}">"#), "<"), Some(crate::hex_from_color(cover).to_string()), "{color}");
            let system = read(&format!("res/{folder}/colors.xml"));
            assert!(system.contains(&format!(r#"<color name="capy_launch_background">@color/{color}</color>"#)), "{folder}");
            let style = between(&themes, &format!(r#"<style name="{splash}">"#), "</style>").unwrap_or_default();
            assert!(style.contains(&format!(r#"<item name="android:windowSplashScreenBackground">@color/{color}</item>"#)), "{splash}");
        }
        let launch = between(&themes, r#"<style name="CapyLaunch" "#, "</style>").unwrap_or_default();
        for item in ["android:windowBackground", "android:windowSplashScreenBackground"] {
            assert!(launch.contains(&format!(r#"<item name="{item}">@color/capy_launch_background</item>"#)), "{item}");
        }
        assert!(read("AndroidManifest.xml").contains(r#"android:theme="@style/CapyLaunch""#));
    }

    #[test]
    fn web_page_declares_the_launch_cover_of_each_theme_and_view_before_its_scripts_load() {
        use layer_ui::gallery::ScreenMode;
        use layer_ui::{BROWSER_SETTINGS_KEY, LAUNCH_DOWNLOAD_END, LAUNCH_WASM_END, THEME_HINT_KEY, Theme};
        let settings = layer_ui::Settings::default();
        let variables = |theme: Theme, screen: ScreenMode| {
            let background = CapyTheme::for_theme(&settings, theme, layer_ui::Platform::Web).launch_background(screen);
            let colors = layer_ui::LaunchColors::over(&settings.palette(theme, layer_ui::Platform::Web, None), crate::hex_from_color(background));
            format!(
                "--launch-background: {}; --launch-mark: {}; --launch-notice: {}; --launch-track: {}; --launch-fill: {};",
                colors.background, colors.mark, colors.notice, colors.track, colors.fill
            )
        };
        let geometry = format!("--launch-bar-ratio: {LAUNCH_BAR_WIDTH_RATIO}; --launch-bar-height: {LAUNCH_BAR_HEIGHT}px; --launch-gap: {LAUNCH_CAPTION_GAP}px; --launch-download-end: {LAUNCH_DOWNLOAD_END}; --launch-wasm-end: {LAUNCH_WASM_END};");
        let expected = format!(
            r#"<script>
try {{
  const hint = localStorage.getItem("{THEME_HINT_KEY}");
  if (hint === "light" || hint === "dark") document.documentElement.dataset.theme = hint;
  if ((JSON.parse(localStorage.getItem("{BROWSER_SETTINGS_KEY}") ?? "{{}}").last_view?.screen ?? "gallery") === "gallery")
    document.documentElement.dataset.launchView = "gallery";
}} catch {{}}
</script>
<style>
:root {{ color-scheme: dark light; {geometry} {dark} }}
:root[data-launch-view="gallery"] {{ {dark_gallery} }}
@media (prefers-color-scheme: light) {{ :root:not([data-theme]) {{ {light} }} :root:not([data-theme])[data-launch-view="gallery"] {{ {light_gallery} }} }}
:root[data-theme="dark"] {{ color-scheme: dark; {dark} }}
:root[data-theme="dark"][data-launch-view="gallery"] {{ {dark_gallery} }}
:root[data-theme="light"] {{ color-scheme: light; {light} }}
:root[data-theme="light"][data-launch-view="gallery"] {{ {light_gallery} }}
</style>"#,
            dark = variables(Theme::Dark, ScreenMode::Canvas),
            light = variables(Theme::Light, ScreenMode::Canvas),
            dark_gallery = variables(Theme::Dark, ScreenMode::Gallery),
            light_gallery = variables(Theme::Light, ScreenMode::Gallery),
        );
        let page = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/layer-web-gpu/index.html")).unwrap();
        assert!(page.contains(&expected), "apps/layer-web-gpu/index.html must declare\n{expected}");
    }
}

use ctk::{MotionTokens, PaintCtx, TypeStyle, with_shared_measurer};
use ctk_scene::{CursorIcon, Rect, TextAlign, TextMeasureRequest, TextStyle};
use layer_ui::{
    LAUNCH_CAPTION_DELAY_MS, LAUNCH_CAPTION_GAP, LAUNCH_CAPTION_SIZE, LAUNCH_REVEAL_MS, LaunchMark, LaunchView, launch_mark_size,
};

use crate::CapyTheme;

pub struct LaunchCover<'a, T> {
    pub mark: Option<LaunchMark>,
    pub caption: &'a str,
    pub caption_opacity: f32,
    pub input: Option<T>,
}

pub struct LaunchCoverLayout {
    pub mark: Rect,
    pub caption: Rect,
}

impl<T: Clone> LaunchCover<'_, T> {
    pub fn layout(&self, theme: &CapyTheme, [width, height]: [f32; 2]) -> LaunchCoverLayout {
        let size = launch_mark_size([width, height]);
        let mark = Rect::new(((width - size) * 0.5).round(), ((height - size) * 0.5).round(), size, size);
        let ink_bottom = self.mark.map_or(0.5, |mark| mark.ink_bottom);
        let top = (height * 0.5 + size * (ink_bottom - 0.5) + LAUNCH_CAPTION_GAP).round();
        let room = (width - LAUNCH_CAPTION_GAP * 2.0).max(1.0);
        let text = with_shared_measurer(|cached| cached.measure(
            TextMeasureRequest::new(self.caption, TextStyle::from(Self::caption_style(theme))).with_max_width(Some(room))));
        LaunchCoverLayout { mark, caption: Rect::new(LAUNCH_CAPTION_GAP, top, room, text.height.min((height - top).max(0.0))) }
    }

    fn caption_style(theme: &CapyTheme) -> TypeStyle {
        let body = theme.metrics.typography.body;
        TypeStyle { size: LAUNCH_CAPTION_SIZE, line_height: body.line_height * LAUNCH_CAPTION_SIZE / body.size, ..body }
    }

    pub fn paint<O>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, viewport: [f32; 2]) -> LaunchCoverLayout {
        let layout = self.layout(theme, viewport);
        ctx.declare(Rect::from_size(viewport)).fill(theme.palette.surround).finish();
        if let Some(input) = self.input.clone() {
            ctx.hit_unconditional_cursor(Rect::from_size(viewport), CursorIcon::Default, input);
        }
        if let Some(mark) = self.mark {
            ctx.declare(layout.mark).icon(mark.icon, theme.palette.text, Some(layout.mark.width)).finish();
        }
        if self.caption_opacity > 0.0 && !layout.caption.is_empty() {
            let color = theme.palette.secondary_text.with_alpha(theme.palette.secondary_text.0[3] * self.caption_opacity);
            ctx.declare(layout.caption).text(self.caption, Self::caption_style(theme), color, TextAlign::Center).finish();
        }
        layout
    }
}

const MS: u64 = 1_000_000;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LaunchTimeline {
    started_ns: Option<u64>,
    caption_ns: Option<u64>,
    reveal_ns: Option<u64>,
    fading: bool,
    done: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LaunchFrame {
    pub opacity: f32,
    pub caption_opacity: f32,
    pub takes_input: bool,
}

fn progress(start: Option<u64>, duration_ns: u64, now_ns: u64, reduced: bool) -> Option<f32> {
    let start = start?;
    Some(if reduced || duration_ns == 0 { 1.0 } else { (now_ns.saturating_sub(start) as f32 / duration_ns as f32).min(1.0) })
}

impl LaunchTimeline {
    pub fn sync(&mut self, view: LaunchView, now_ns: u64) {
        if view.visible {
            (self.reveal_ns, self.done) = (None, false);
        } else if !view.finished || !view.revealing {
            self.done = true;
        } else if !self.done {
            self.reveal_ns.get_or_insert(now_ns);
        }
    }

    pub fn covers(&self) -> bool { !self.done }

    pub fn animating(&self) -> bool { self.covers() && self.fading }

    pub fn caption_due(&self) -> Option<u64> {
        self.started_ns.filter(|_| self.caption_ns.is_none() && self.covers()).map(|start| start + LAUNCH_CAPTION_DELAY_MS * MS)
    }

    pub fn tick(&mut self, now_ns: u64) -> bool {
        let due = self.caption_due().is_some_and(|due| now_ns >= due);
        if due { self.caption_ns = Some(now_ns); }
        due
    }

    pub fn frame(&mut self, motion: &MotionTokens, now_ns: u64, reduced: bool) -> Option<LaunchFrame> {
        self.started_ns.get_or_insert(now_ns);
        let reveal = progress(self.reveal_ns, LAUNCH_REVEAL_MS * MS, now_ns, reduced);
        let caption = progress(self.caption_ns, motion.standard.as_nanos() as u64, now_ns, reduced);
        self.done |= reveal == Some(1.0);
        self.fading = reveal.is_some() || caption.is_some_and(|t| t < 1.0);
        self.covers().then(|| LaunchFrame {
            opacity: reveal.map_or(1.0, |t| 1.0 - motion.ease_out.sample(t)),
            caption_opacity: caption.map_or(0.0, |t| motion.ease_out.sample(t)),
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

    struct Cover(LaunchMark);

    impl Component for Cover {
        type Key = u8;
        type BuildCtx<'a> = CapyTheme;
        type EventCtx<'a> = ();
        type Target = ();
        type Msg = ();
        fn key(&self) -> u8 { 0 }

        fn build(&mut self, inputs: &mut ctk::BuildInputs<'_, '_, Self>, ctx: &mut PaintCtx<'_, (), u8>) {
            let cover = LaunchCover::<()> { mark: Some(self.0), caption: "", caption_opacity: 0.0, input: None };
            cover.paint(ctx, inputs.current_frame(), VIEWPORT);
        }
    }

    fn render_cover(theme: &CapyTheme, mark: LaunchMark, scale: f32) -> (Vec<u8>, [u32; 2], Rect) {
        let mut components = Components::new();
        components.push(Cover(mark));
        let mut assembly = SceneAssembly::new(TransformTree::new(), VIEWPORT, scale, 0.0);
        components.build_scene(theme, VIEWPORT, scale, &mut assembly.splice_target());
        let extent = VIEWPORT.map(|side| (side * scale) as u32);
        let mut tx = SceneTransaction::empty(Size::new(VIEWPORT[0], VIEWPORT[1]), scale);
        *Arc::make_mut(&mut tx.display_list) = assembly.list;
        let layout = LaunchCover::<()> { mark: Some(mark), caption: "", caption_opacity: 0.0, input: None }.layout(theme, VIEWPORT);
        (render_scene(extent, &tx, None), extent, layout.mark)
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
            let (pixels, extent, rect) = render_cover(&theme, icon, scale);
            let size_px = (rect.width * scale).round() as u32;
            assert_eq!(size_px, (252.0 * scale) as u32);
            let reference = reference_coverage(icon.icon, size_px);
            let (left, top) = ((rect.x * scale) as u32, (rect.y * scale) as u32);
            let ground_px: [f32; 3] = std::array::from_fn(|k| ground[k] * 255.0);
            let mut worst = 0.0_f32;
            for y in 0..size_px {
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
    fn launch_colors_are_what_the_cover_paints() {
        let settings = layer_ui::Settings::default();
        for theme in [layer_ui::Theme::Dark, layer_ui::Theme::Light] {
            let colors = layer_ui::LaunchColors::of(&settings.palette(theme, layer_ui::Platform::Web, None));
            let cover = CapyTheme::for_theme(&settings, theme, layer_ui::Platform::Web);
            assert_eq!(cover.palette.surround, crate::color_from_hex(colors.background, 1.0), "{theme:?} background");
            assert_eq!(cover.palette.text, crate::color_from_hex(colors.mark, 1.0), "{theme:?} mark");
            assert_eq!(cover.palette.secondary_text, crate::color_from_hex(colors.notice, 1.0), "{theme:?} notice");
            let (pixels, _, _) = render_cover(&cover, layer_ui::ZenIcon::LookingUp.launch_mark(), 1.0);
            assert_eq!(pixels[..3], colors.background.0, "{theme:?} first pixel");
        }
    }
}

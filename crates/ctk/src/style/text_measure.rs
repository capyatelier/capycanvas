use std::cell::RefCell;
use std::sync::LazyLock;

pub use ctk_scene::TextMeasureCache;
use ctk_scene::{FontFamilyKind, Size, TextMeasureRequest, TextMeasurer, TextStyle};
use parley::{
    Alignment, AlignmentOptions, FontContext, FontFamily, FontFamilyName, FontFeature,
    FontFeatures, FontWeight, GenericFamily, Layout, LayoutContext, LineHeight, StyleProperty,
};

static TABULAR_NUMS_FEATURE: LazyLock<[FontFeature; 1]> = LazyLock::new(|| {
    [FontFeature::parse_css_list("'tnum' 1").next().unwrap().unwrap()]
});

pub struct ParleyTextMeasurer {
    font_cx: FontContext,
    layout_cx: LayoutContext<()>,
}

impl Default for ParleyTextMeasurer {
    fn default() -> Self {
        Self::new()
    }
}

impl ParleyTextMeasurer {
    pub fn new() -> Self {
        Self { font_cx: FontContext::new(), layout_cx: LayoutContext::new() }
    }
}

impl TextMeasurer for ParleyTextMeasurer {
    fn measure(
        &mut self,
        text: &str,
        font_size: f32,
        font_weight: f32,
        max_width: Option<f32>,
    ) -> Size {
        let style = TextStyle::new(font_size).with_weight(font_weight);
        self.measure_styled(TextMeasureRequest::new(text, style).with_max_width(max_width))
    }

    fn measure_styled(&mut self, req: TextMeasureRequest<'_>) -> Size {
        let size = req.style.font_size.max(1.0);
        let fallback_h = req.style.line_height.map_or(size * 1.25, |lh| size * lh.max(0.5));
        if req.text.is_empty() {
            return Size::new(0.0, fallback_h);
        }
        let generic = match req.style.family {
            FontFamilyKind::SansSerif => GenericFamily::SansSerif,
            FontFamilyKind::Monospace => GenericFamily::Monospace,
            FontFamilyKind::Serif => GenericFamily::Serif,
        };
        let families = [FontFamilyName::Generic(generic), FontFamilyName::Generic(GenericFamily::Emoji)];
        let mut builder = self.layout_cx.ranged_builder(&mut self.font_cx, req.text, 1.0, true);
        builder.push_default(StyleProperty::FontSize(size));
        builder.push_default(StyleProperty::FontWeight(FontWeight::new(req.style.font_weight)));
        builder.push_default(StyleProperty::FontFamily(FontFamily::List(families[..].into())));
        if req.style.tabular_nums {
            builder.push_default(StyleProperty::FontFeatures(FontFeatures::List(
                TABULAR_NUMS_FEATURE[..].into(),
            )));
        }
        if let Some(lh) = req.style.line_height && lh > 0.0 && lh.is_finite() {
            builder.push_default(StyleProperty::LineHeight(LineHeight::FontSizeRelative(lh)));
        }
        let mut layout: Layout<()> = builder.build(req.text);
        layout.set_alignment(Alignment::Start, AlignmentOptions::default());
        layout.break_all_lines(req.max_width);
        let Some(max_lines) = req.max_lines else {
            return Size::new(layout.width().max(0.0), layout.height().max(fallback_h));
        };
        if max_lines == 0 {
            return Size::new(0.0, 0.0);
        }
        let limit = max_lines as usize;
        if layout.len() <= limit {
            return Size::new(layout.width().max(0.0), layout.height().max(fallback_h));
        }
        let (w, h) = layout.lines().take(limit).fold((0.0_f32, 0.0_f32), |(w, h), line| {
            let m = line.metrics();
            (w.max(m.advance), h.max(m.block_max_coord))
        });
        Size::new(w.max(0.0), h.max(fallback_h))
    }
}

pub struct CachedTextMeasurer {
    measurer: ParleyTextMeasurer,
    cache: TextMeasureCache,
}

impl Default for CachedTextMeasurer {
    fn default() -> Self {
        Self::new()
    }
}

impl CachedTextMeasurer {
    pub fn new() -> Self {
        Self { measurer: ParleyTextMeasurer::new(), cache: TextMeasureCache::new() }
    }

    pub fn measure(&mut self, req: TextMeasureRequest<'_>) -> Size {
        self.cache.measure(&mut self.measurer, req)
    }

    pub fn measure_simple(
        &mut self,
        text: &str,
        font_size: f32,
        font_weight: f32,
        max_width: Option<f32>,
    ) -> Size {
        let style = TextStyle::new(font_size).with_weight(font_weight);
        self.measure(TextMeasureRequest::new(text, style).with_max_width(max_width))
    }

    pub fn as_ctx(&mut self) -> BuildMeasureCtx<'_> {
        BuildMeasureCtx::new(&mut self.measurer, &mut self.cache)
    }

    pub fn clear_cache(&mut self) {
        self.cache.clear();
    }

    pub fn cache_len(&self) -> usize {
        self.cache.len()
    }
}

pub fn with_shared_measurer<R>(f: impl FnOnce(&mut CachedTextMeasurer) -> R) -> R {
    thread_local! {
        static MEASURER: RefCell<CachedTextMeasurer> = RefCell::new(CachedTextMeasurer::new());
    }
    MEASURER.with(|cell| f(&mut cell.borrow_mut()))
}

pub struct BuildMeasureCtx<'a> {
    measurer: &'a mut dyn TextMeasurer,
    cache: &'a mut TextMeasureCache,
}

impl<'a> BuildMeasureCtx<'a> {
    pub fn new(measurer: &'a mut dyn TextMeasurer, cache: &'a mut TextMeasureCache) -> Self {
        Self { measurer, cache }
    }

    pub fn measure(
        &mut self,
        text: &str,
        font_size: f32,
        font_weight: f32,
        max_width: Option<f32>,
    ) -> Size {
        let style = TextStyle::new(font_size).with_weight(font_weight);
        let req = TextMeasureRequest::new(text, style).with_max_width(max_width);
        self.cache.measure(self.measurer, req)
    }

    pub fn measure_styled(&mut self, req: TextMeasureRequest<'_>) -> Size {
        self.cache.measure(self.measurer, req)
    }
}

pub fn estimate_text_width(text: &str, char_width: f32) -> f32 {
    text.chars().count() as f32 * char_width
}

#[cfg(test)]
mod tests {
    use super::*;

    struct CountingMeasurer { calls: usize, advance_px: f32 }

    impl TextMeasurer for CountingMeasurer {
        fn measure(
            &mut self,
            text: &str,
            font_size: f32,
            _font_weight: f32,
            max_width: Option<f32>,
        ) -> Size {
            self.calls += 1;
            let raw = text.chars().count() as f32 * self.advance_px;
            Size::new(max_width.map_or(raw, |m| raw.min(m)), font_size * 1.25)
        }
    }

    #[test]
    fn text_measure_cache_reuses_identical_measurements() {
        let mut measurer = CountingMeasurer { calls: 0, advance_px: 8.0 };
        let mut cache = TextMeasureCache::new();
        let mut ctx = BuildMeasureCtx::new(&mut measurer, &mut cache);
        let s1 = ctx.measure("Export", 12.0, 500.0, None);
        let s2 = ctx.measure("Export", 12.0, 500.0, None);
        let s3 = ctx.measure("Export", 12.0, 500.0, Some(30.0));
        assert_eq!(s1, Size::new(48.0, 15.0));
        assert_eq!(s2, s1);
        assert_eq!(s3, Size::new(30.0, 15.0));
        assert_eq!(measurer.calls, 2);
        assert_eq!(cache.len(), 2);
    }

    #[test]
    fn parley_measurer_shapes_and_caches_real_text() {
        let mut cached = CachedTextMeasurer::new();
        let narrow = cached.measure_simple("i", 14.67, 400.0, None);
        let wide = cached.measure_simple("MMMMMMMM", 14.67, 400.0, None);
        assert!(wide.width > narrow.width);
        assert!(wide.height >= 14.0);
        assert_eq!(cached.cache_len(), 2);
        let wide_again = cached.measure_simple("MMMMMMMM", 14.67, 400.0, None);
        assert_eq!(wide, wide_again);
        assert_eq!(cached.cache_len(), 2);
    }
}

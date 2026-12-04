pub use ctk_scene::TextMeasureCache;
use ctk_scene::{Size, TextMeasureRequest, TextMeasurer, TextStyle};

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
}

pub fn estimate_text_width(text: &str, char_width: f32) -> f32 {
    text.chars().count() as f32 * char_width
}

#[cfg(test)]
mod tests {
    use super::*;

    struct CountingMeasurer { calls: usize, advance_px: f32 }

    impl TextMeasurer for CountingMeasurer {
        fn measure(&mut self, text: &str, font_size: f32, _font_weight: f32, max_width: Option<f32>) -> Size {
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
}

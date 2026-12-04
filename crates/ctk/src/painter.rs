use std::hash::Hash;
use std::sync::Arc;

use ctk_scene::{
    ClipId, ClipNode, DrawCmd, EffectId, Radii, Rect, ScrollId, ScrollNode, ShapeKind, Size,
    SyncedScrollOffset, TextAlign, TextRun, TransformId,
};

use crate::hit::in_scroll_hit_range;
use crate::layout::ScrollExtent;
use crate::retained::{SubtreeBuilder, SubtreeTransform};
use crate::sliders::{
    AxisSlider, CompactSlider, LabeledSlider, LabeledSliderLayout, MenuButton, MenuButtonLayout,
    Separator, slider_thumb_offset,
};
use crate::style::{ColorTokens, SliderStyle, Tokens, WidgetStyle};
use crate::tree::{StableTransformPool, Widget, paint_widget};

#[derive(Clone, Copy, Debug)]
pub struct PaintTarget {
    pub tx: TransformId,
    pub clip: ClipId,
    pub scroll_id: Option<ScrollId>,
    pub scroll_y: f32,
}

impl PaintTarget {
    pub fn static_in<T, O>(painter: &SubtreePainter<'_, T, O>) -> Self {
        Self { tx: painter.tx, clip: painter.clip, scroll_id: None, scroll_y: 0.0 }
    }

    pub fn scrolled(tx: TransformId, clip: ClipId, scroll_id: ScrollId, scroll_y: f32) -> Self {
        Self { tx, clip, scroll_id: Some(scroll_id), scroll_y }
    }
}

pub struct SubtreePainter<'a, T, O> {
    pub tokens: &'a Tokens,
    pub colors: &'a ColorTokens,
    pub tx: TransformId,
    pub clip: ClipId,
    pub effect: EffectId,
    pub interactive: bool,
    pub out: &'a mut SubtreeBuilder<T, O>,
}

pub trait SubtreePaint<'a>: 'a {
    type Hit;
    type Owner;

    fn painter(&self) -> &SubtreePainter<'a, Self::Hit, Self::Owner>;
    fn painter_mut(&mut self) -> &mut SubtreePainter<'a, Self::Hit, Self::Owner>;

    fn alloc_transform<K: Eq + Hash>(
        &mut self, pool: &StableTransformPool<K>, key: K, parent: Option<TransformId>, translation: [f32; 2], scale: [f32; 2],
    ) -> TransformId {
        let id = pool.id_for(key);
        self.painter_mut().out.transforms.push(SubtreeTransform { id, parent, translation, scale });
        id
    }

    fn slider_thumb<K: Eq + Hash>(
        &mut self, pool: &StableTransformPool<K>, key: K, parent: TransformId, track: Rect, vertical: bool, fill: f32,
    ) -> TransformId {
        self.alloc_transform(pool, key, Some(parent), slider_thumb_offset(track, vertical, fill), [1.0, 1.0])
    }

    fn push_clip(&mut self, parent: Option<ClipId>, rect: Rect, radii: Radii, tx: TransformId) -> ClipId {
        self.painter_mut().out.clips.push(ClipNode { parent, rect, radii, transform: tx })
    }

    fn push_cmd(&mut self, cmd: DrawCmd) { self.painter_mut().out.list.push(cmd); }

    fn paint_widget(&mut self, widget: &mut dyn Widget, tx: TransformId, clip: ClipId) {
        let p = self.painter_mut();
        paint_widget(widget, crate::Interaction::NONE, &mut p.out.list, &mut p.out.clips, tx, Some(clip), p.effect);
    }

    fn quad(&mut self, rect: Rect, radius: f32, fill: [f32; 4], tx: TransformId, clip: ClipId) {
        self.bordered_quad(rect, radius, fill, [0.0; 4], 0.0, tx, clip);
    }

    #[allow(clippy::too_many_arguments)]
    fn bordered_quad(
        &mut self, rect: Rect, radius: f32, fill: [f32; 4], border_color: [f32; 4], border_width: f32, tx: TransformId, clip: ClipId,
    ) {
        let p = self.painter_mut();
        p.out.list.push(DrawCmd::QuadSdf {
            rect, radii: Radii::uniform(radius), shape: ShapeKind::Squircle, fill, border_color, border_width,
            transform: tx, clip: Some(clip), effect: p.effect,
        });
    }

    fn selectable_quad(&mut self, rect: Rect, radius: f32, selected: bool, border_width: f32, tx: TransformId, clip: ClipId) {
        let c = self.painter().colors;
        let fill = if selected { c.selection.0 } else { c.control_fill.0 };
        let border = if selected { c.accent.0 } else { [0.0; 4] };
        self.bordered_quad(rect, radius, fill, border, if selected { border_width } else { 0.0 }, tx, clip);
    }

    fn circle(&mut self, rect: Rect, fill: [f32; 4], border_color: [f32; 4], border_width: f32, tx: TransformId, clip: ClipId) {
        let p = self.painter_mut();
        p.out.list.push(DrawCmd::QuadSdf {
            rect, radii: Radii::uniform(rect.width.min(rect.height) * 0.5), shape: ShapeKind::Circle,
            fill, border_color, border_width, transform: tx, clip: Some(clip), effect: p.effect,
        });
    }

    fn icon(&mut self, rect: Rect, name: &'static str, tint: [f32; 4], tx: TransformId, clip: ClipId) {
        let p = self.painter_mut();
        p.out.list.push(DrawCmd::Icon { rect, name, tint, transform: tx, clip: Some(clip), effect: p.effect });
    }

    #[allow(clippy::too_many_arguments)]
    fn image(&mut self, rect: Rect, texture_id: u64, uv: [f32; 4], tint: [f32; 4], radii: Radii, tx: TransformId, clip: ClipId) {
        let p = self.painter_mut();
        p.out.list.push(DrawCmd::Image { rect, texture_id, uv, tint, radii, transform: tx, clip: Some(clip), effect: p.effect });
    }

    fn punch_hole(&mut self, rect: Rect, tx: TransformId, clip: ClipId) {
        let p = self.painter_mut();
        p.out.list.push(DrawCmd::PunchHole { rect, transform: tx, clip: Some(clip), effect: p.effect });
    }

    #[allow(clippy::too_many_arguments)]
    fn text(
        &mut self, text: impl Into<Arc<str>>, rect: Rect, font_size: f32, color: [f32; 4], weight: f32,
        align: TextAlign, max_lines: Option<u32>, tx: TransformId, clip: ClipId,
    ) {
        let p = self.painter_mut();
        p.out.list.push(DrawCmd::TextRun(
            TextRun::new(text, rect, font_size, color, tx, Some(clip), p.effect)
                .with_weight(weight).with_align(align).with_max_lines(max_lines),
        ));
    }

    fn label(&mut self, text: impl Into<Arc<str>>, rect: Rect, font_size: f32, color: [f32; 4], tx: TransformId, clip: ClipId) {
        let weight = self.painter().tokens.typography.body.weight;
        self.text(text, rect, font_size, color, weight, TextAlign::Start, Some(1), tx, clip);
    }

    fn separator(&mut self, rect: Rect, tx: TransformId, clip: ClipId) {
        let p = self.painter_mut();
        paint_widget(&mut Separator { colors: p.colors, rect }, crate::Interaction::NONE, &mut p.out.list, &mut p.out.clips, tx, Some(clip), p.effect);
    }

    fn push_hit(&mut self, rect: Rect, scroll_id: Option<ScrollId>, target: Self::Hit) -> Option<Rect> {
        let p = self.painter_mut();
        if !p.interactive { return None; }
        p.out.hits.push(rect, true, scroll_id, target);
        Some(rect)
    }

    fn push_circle_hit(&mut self, rect: Rect, scroll_id: Option<ScrollId>, target: Self::Hit) -> Option<Rect> {
        let p = self.painter_mut();
        if !p.interactive { return None; }
        p.out.hits.push_circle(rect, true, scroll_id, target);
        Some(rect)
    }

    fn push_scrolled_hit(
        &mut self, rect: Rect, viewport: Rect, scroll_id: ScrollId, scroll_y: f32, target: Self::Hit,
    ) -> Option<Rect> {
        let sy = rect.y - scroll_y;
        let p = self.painter_mut();
        if !p.interactive || !in_scroll_hit_range(sy, rect.height, viewport) { return None; }
        let world = Rect::new(rect.x, sy, rect.width, rect.height);
        p.out.hits.push(world, true, Some(scroll_id), target);
        Some(world)
    }

    fn menu_button(
        &mut self, rect: Rect, icon: Option<&'static str>, label: &str, target: PaintTarget, viewport: Rect, hit_target: Option<Self::Hit>,
    ) -> MenuButtonLayout {
        let p = self.painter_mut();
        let style = WidgetStyle::new(p.tokens);
        let mut button = MenuButton { colors: p.colors, style: &style, rect, icon, label };
        let layout = button.geometry();
        paint_widget(&mut button, crate::Interaction::NONE, &mut p.out.list, &mut p.out.clips, target.tx, Some(target.clip), p.effect);
        if p.interactive && let Some(hit) = hit_target {
            let sy = rect.y - target.scroll_y;
            if in_scroll_hit_range(sy, rect.height, viewport) {
                p.out.hits.push(Rect::new(rect.x, sy, rect.width, rect.height), true, target.scroll_id, hit);
            }
        }
        layout
    }

    #[allow(clippy::too_many_arguments)]
    fn labeled_slider<K: Eq + Hash>(
        &mut self, pool: &StableTransformPool<K>, thumb_key: K, label: &str, readout: &str, fill: f32, rect: Rect, target: PaintTarget,
    ) -> (LabeledSliderLayout, TransformId) {
        let style = SliderStyle::new(self.painter().tokens);
        let layout = LabeledSlider::layout(rect, &style);
        let thumb_tx = self.slider_thumb(pool, thumb_key, target.tx, layout.track_rect, false, fill);
        let p = self.painter_mut();
        let mut slider = LabeledSlider { colors: p.colors, style: &style, label, readout, fill, rect, thumb_transform: thumb_tx };
        paint_widget(&mut slider, crate::Interaction::NONE, &mut p.out.list, &mut p.out.clips, target.tx, Some(target.clip), p.effect);
        (layout, thumb_tx)
    }

    #[allow(clippy::too_many_arguments)]
    fn compact_slider<K: Eq + Hash>(
        &mut self, pool: &StableTransformPool<K>, thumb_key: K, readout: &str, fill: f32, enabled: bool, rect: Rect,
    ) -> (Rect, TransformId) {
        let (tx, clip, tokens) = { let p = self.painter(); (p.tx, p.clip, p.tokens) };
        let style = SliderStyle::new(tokens);
        let thumb_tx = self.slider_thumb(pool, thumb_key, tx, rect, false, fill);
        let p = self.painter_mut();
        let mut slider = CompactSlider { colors: p.colors, style: &style, readout, fill, enabled, rect, thumb_transform: thumb_tx };
        let text_rect = slider.text_rect();
        paint_widget(&mut slider, crate::Interaction::NONE, &mut p.out.list, &mut p.out.clips, tx, Some(clip), p.effect);
        (text_rect, thumb_tx)
    }

    #[allow(clippy::too_many_arguments)]
    fn axis_slider<K: Eq + Hash>(
        &mut self, pool: &StableTransformPool<K>, thumb_key: K, readout: &str, fill: f32, vertical: bool, rect: Rect, radius: f32,
    ) -> (Rect, TransformId) {
        let (tx, clip, tokens) = { let p = self.painter(); (p.tx, p.clip, p.tokens) };
        let style = SliderStyle::new(tokens);
        let track_rect = AxisSlider::layout_track(rect, vertical, &style);
        let thumb_tx = self.slider_thumb(pool, thumb_key, tx, track_rect, vertical, fill);
        let p = self.painter_mut();
        let mut slider = AxisSlider { colors: p.colors, style: &style, readout, fill, vertical, rect, radius, thumb_transform: thumb_tx };
        paint_widget(&mut slider, crate::Interaction::NONE, &mut p.out.list, &mut p.out.clips, tx, Some(clip), p.effect);
        (track_rect, thumb_tx)
    }

    #[allow(clippy::too_many_arguments)]
    fn begin_vertical_scroll<K: Eq + Hash>(
        &mut self, pool: &StableTransformPool<K>, scroll_key: K, viewport_rect: Rect, content_height: f32,
        scroll_offset: f32, viewport_target: impl FnOnce(TransformId, f32) -> Self::Hit,
    ) -> (ScrollId, TransformId, ClipId, f32) {
        let extent = ScrollExtent::new(Size::new(viewport_rect.width, viewport_rect.height), Size::new(viewport_rect.width, content_height), [0.0, scroll_offset.max(0.0)]);
        let (max_scroll_y, offset_y) = (extent.max_offset[1], extent.offset[1]);
        let (tx, clip) = { let p = self.painter(); (p.tx, p.clip) };
        let scroll_tx = self.alloc_transform(pool, scroll_key, Some(tx), [0.0, -offset_y], [1.0, 1.0]);
        let scroll_clip = self.push_clip(Some(clip), viewport_rect, Radii::ZERO, tx);
        let p = self.painter_mut();
        let scroll_id = p.out.scrolls.push(ScrollNode {
            offset: SyncedScrollOffset::new([0.0, offset_y]),
            content_size: extent.content,
            viewport_size: extent.viewport,
            transform: scroll_tx,
        });
        if p.interactive {
            p.out.hits.push_scroll_viewport(viewport_rect, scroll_id, viewport_target(scroll_tx, max_scroll_y));
        }
        (scroll_id, scroll_tx, scroll_clip, offset_y)
    }
}

impl<'a, T, O> SubtreePaint<'a> for SubtreePainter<'a, T, O> {
    type Hit = T;
    type Owner = O;
    fn painter(&self) -> &SubtreePainter<'a, T, O> { self }
    fn painter_mut(&mut self) -> &mut SubtreePainter<'a, T, O> { self }
}

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::geometry::{Radii, Rect, Size};
use crate::property::{
    ClipId, ClipTree, EffectId, EffectTree, NodeId, ScrollId, ScrollTree, TransformId,
    TransformTree,
};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Color(pub [f32; 4]);

impl Color {
    pub const TRANSPARENT: Self = Self([0.0, 0.0, 0.0, 0.0]);
    pub const WHITE: Self = Self([1.0, 1.0, 1.0, 1.0]);

    pub const fn rgba(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self([r, g, b, a])
    }

    pub fn from_rgb_u8(rgb: [u8; 3], alpha: f32) -> Self {
        Self([f32::from(rgb[0]) / 255.0, f32::from(rgb[1]) / 255.0, f32::from(rgb[2]) / 255.0, alpha])
    }

    pub const fn with_alpha(self, alpha: f32) -> Self {
        Self([self.0[0], self.0[1], self.0[2], alpha])
    }

    pub const fn to_array(self) -> [f32; 4] {
        self.0
    }

    pub fn to_hex_rgb(self) -> String {
        let [r, g, b] = [0, 1, 2].map(|i| (self.0[i].clamp(0.0, 1.0) * 255.0).round() as u8);
        format!("#{r:02X}{g:02X}{b:02X}")
    }

    pub fn alpha_over(self, overlay: Self, overlay_alpha: f32) -> Self {
        let oa = overlay_alpha.clamp(0.0, 1.0);
        let ba = self.0[3].clamp(0.0, 1.0);
        let out_a = oa + ba * (1.0 - oa);
        if out_a <= 1e-6 { return Self::TRANSPARENT; }
        let inv = 1.0 / out_a;
        Self([
            (overlay.0[0] * oa + self.0[0] * ba * (1.0 - oa)) * inv,
            (overlay.0[1] * oa + self.0[1] * ba * (1.0 - oa)) * inv,
            (overlay.0[2] * oa + self.0[2] * ba * (1.0 - oa)) * inv,
            out_a,
        ])
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ShapeKind {
    #[default]
    Squircle,
    Circle,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GlassMode {
    #[default]
    StillContentBlur,
    MovingOwnsBlur,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CustomNodeId(u32);

impl CustomNodeId {
    pub fn allocate() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CustomDraw {
    pub node: CustomNodeId,
    pub rect: Rect,
    pub cache_key: Option<u64>,
    pub cache_group: u32,
    pub params: [f32; 12],
    pub extra: Option<Arc<[u8]>>,
    pub transform: TransformId,
    pub clip: Option<ClipId>,
    pub effect: EffectId,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextAlign {
    #[default]
    Start,
    Center,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PositionedGlyph {
    pub glyph_id: u16,
    pub font_index: u32,
    pub size_px: f32,
    pub x: f32,
    pub y: f32,
    pub is_color: bool,
}

pub fn f32_key(v: f32) -> u32 {
    if v == 0.0 { 0 } else { v.to_bits() }
}

fn text_hash(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextRun {
    pub text_key: u64,
    pub text: Arc<str>,
    pub rect: Rect,
    pub font_size: f32,
    pub font_weight: f32,
    pub color: [f32; 4],
    pub align: TextAlign,
    pub max_lines: Option<u32>,
    pub transform: TransformId,
    pub clip: Option<ClipId>,
    pub effect: EffectId,
}

impl TextRun {
    pub fn new(
        text: impl Into<Arc<str>>,
        rect: Rect,
        font_size: f32,
        color: [f32; 4],
        transform: TransformId,
        clip: Option<ClipId>,
        effect: EffectId,
    ) -> Self {
        let text: Arc<str> = text.into();
        let text_key = text_hash(&text);
        Self {
            text_key,
            text,
            rect,
            font_size,
            font_weight: 400.0,
            color,
            align: TextAlign::Start,
            max_lines: None,
            transform,
            clip,
            effect,
        }
    }

    pub fn with_weight(mut self, weight: f32) -> Self {
        self.font_weight = weight;
        self
    }

    pub fn with_align(mut self, align: TextAlign) -> Self {
        self.align = align;
        self
    }

    pub fn with_max_lines(mut self, max_lines: Option<u32>) -> Self {
        self.max_lines = max_lines;
        self
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum DrawCmd {
    QuadSdf {
        rect: Rect,
        radii: Radii,
        shape: ShapeKind,
        fill: [f32; 4],
        border_color: [f32; 4],
        border_width: f32,
        transform: TransformId,
        clip: Option<ClipId>,
        effect: EffectId,
    },
    ShadowSdf {
        rect: Rect,
        radii: Radii,
        shape: ShapeKind,
        color: [f32; 4],
        offset: [f32; 2],
        blur_radius: f32,
        transform: TransformId,
        clip: Option<ClipId>,
        effect: EffectId,
    },
    GlassPanel {
        rect: Rect,
        radii: Radii,
        tint: [f32; 4],
        border_color: [f32; 4],
        border_width: f32,
        mode: GlassMode,
        transform: TransformId,
        clip: Option<ClipId>,
        effect: EffectId,
    },
    GlyphRun {
        glyphs: Vec<PositionedGlyph>,
        color: [f32; 4],
        transform: TransformId,
        clip: Option<ClipId>,
        effect: EffectId,
    },
    TextRun(TextRun),
    Image {
        rect: Rect,
        uv: [f32; 4],
        texture_id: u64,
        tint: [f32; 4],
        radii: Radii,
        transform: TransformId,
        clip: Option<ClipId>,
        effect: EffectId,
    },
    Icon {
        rect: Rect,
        name: &'static str,
        tint: [f32; 4],
        transform: TransformId,
        clip: Option<ClipId>,
        effect: EffectId,
    },
    Custom(CustomDraw),
    PunchHole {
        rect: Rect,
        transform: TransformId,
        clip: Option<ClipId>,
        effect: EffectId,
    },
}

impl DrawCmd {
    pub fn world_bounds(&self, transforms: &TransformTree) -> Rect {
        match self {
            Self::QuadSdf {
                rect, transform, ..
            }
            | Self::GlassPanel {
                rect, transform, ..
            }
            | Self::Image {
                rect, transform, ..
            }
            | Self::Icon {
                rect, transform, ..
            }
            | Self::PunchHole {
                rect, transform, ..
            } => transforms.transform_rect(*transform, *rect),
            Self::Custom(draw) => transforms.transform_rect(draw.transform, draw.rect),
            Self::ShadowSdf {
                rect,
                offset,
                blur_radius,
                transform,
                ..
            } => {
                let spread = (blur_radius.max(0.0) * 2.5).ceil() + 2.0;
                let shadow_rect = rect.translate(offset[0], offset[1]).expand(spread);
                transforms.transform_rect(*transform, rect.union(shadow_rect))
            }
            Self::TextRun(run) => transforms.transform_rect(run.transform, run.rect),
            Self::GlyphRun {
                glyphs, transform, ..
            } => {
                let mut bounds = Rect::ZERO;
                for glyph in glyphs {
                    let g = Rect::new(
                        glyph.x,
                        glyph.y - glyph.size_px,
                        glyph.size_px,
                        glyph.size_px * 1.4,
                    );
                    bounds = bounds.union(g);
                }
                transforms.transform_rect(*transform, bounds)
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DisplayList {
    pub commands: Vec<DrawCmd>,
    pub viewport: Size,
    pub scale: f32,
    pub corner_radius: f32,
}

impl DisplayList {
    pub fn new(viewport: Size, scale: f32) -> Self {
        Self {
            commands: Vec::new(),
            viewport,
            scale,
            corner_radius: 0.0,
        }
    }

    pub fn with_corner_radius(mut self, corner_radius: f32) -> Self {
        self.corner_radius = corner_radius.max(0.0);
        self
    }

    pub fn push(&mut self, cmd: DrawCmd) {
        self.commands.push(cmd);
    }

    pub fn clear(&mut self) {
        self.commands.clear();
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HitRegion {
    pub id: NodeId,
    pub rect: Rect,
    pub opaque: bool,
    pub scroll_id: Option<ScrollId>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct HitRegionBuilder {
    regions: Vec<HitRegion>,
}

impl HitRegionBuilder {
    pub fn new() -> Self { Self::default() }
    pub fn clear(&mut self) { self.regions.clear(); }
    pub fn push(&mut self, rect: Rect, opaque: bool, scroll_id: Option<ScrollId>) -> NodeId {
        let id = NodeId::from_raw((self.regions.len() + 1) as u32);
        self.regions.push(HitRegion { id, rect, opaque, scroll_id });
        id
    }
    pub fn index_of(&self, id: NodeId) -> Option<usize> {
        let idx = id.raw().checked_sub(1)? as usize;
        (idx < self.regions.len()).then_some(idx)
    }
    pub fn iter(&self) -> std::slice::Iter<'_, HitRegion> { self.regions.iter() }
    pub fn drain(&mut self) -> Vec<HitRegion> { std::mem::take(&mut self.regions) }
    pub fn build(self) -> HitTestRegions { HitTestRegions::from_vec(self.regions) }
}

#[derive(Clone, Debug, PartialEq)]
pub struct HitTestRegions(pub Arc<[HitRegion]>);

impl Default for HitTestRegions {
    fn default() -> Self {
        Self(Arc::from([]))
    }
}

impl HitTestRegions {
    pub fn from_vec(regions: Vec<HitRegion>) -> Self {
        Self(Arc::from(regions))
    }

    pub fn hit_test(&self, point: [f32; 2]) -> Option<&HitRegion> {
        self.0.iter().rev().find(|r| r.rect.contains(point))
    }

    pub fn opaque_at(&self, point: [f32; 2]) -> bool {
        self.0
            .iter()
            .rev()
            .any(|r| r.opaque && r.rect.contains(point))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SceneTransaction {
    pub display_list: Arc<DisplayList>,
    pub transforms: TransformTree,
    pub clips: ClipTree,
    pub effects: EffectTree,
    pub scrolls: ScrollTree,
    pub hit_regions: HitTestRegions,
    pub dirty_rects: Vec<Rect>,
    pub full_redraw: bool,
}

impl SceneTransaction {
    pub fn empty(viewport: Size, scale: f32) -> Self {
        Self {
            display_list: Arc::new(DisplayList::new(viewport, scale)),
            transforms: TransformTree::new(),
            clips: ClipTree::new(),
            effects: EffectTree::new(),
            scrolls: ScrollTree::new(),
            hit_regions: HitTestRegions::default(),
            dirty_rects: Vec::new(),
            full_redraw: true,
        }
    }

    pub fn copy_from(&mut self, src: &Self) {
        self.display_list = src.display_list.clone();
        self.transforms.copy_from(&src.transforms);
        self.clips = src.clips.clone();
        self.effects.copy_from(&src.effects);
        self.scrolls.copy_from(&src.scrolls);
        self.hit_regions = src.hit_regions.clone();
        self.dirty_rects.clear();
        self.dirty_rects.extend_from_slice(&src.dirty_rects);
        self.full_redraw = src.full_redraw;
    }
}

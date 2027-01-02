#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextureNamespace {
    BrushStamp,
    LayerThumb,
    ProofDial,
    BrushSwatch,
    Waveform,
    FilterPreview,
    Comparison,
    TileImage,
    StrokePad,
    GalleryThumb,
    GalleryLive,
    TransitionHero,
    FontPicture,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontPictureShown { ReadyMade, Own }

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FontPictureDemand {
    pub sample: u64,
    pub width: u32,
    pub rows: Vec<(layer_ui::fonts::FontPreview, Option<FontPictureShown>)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FontPictureTexture { pub sample: u64, pub texture: u64, pub size: [f32; 2] }

pub fn gallery_thumb_stamp(version: layer_ui::gallery::PictureVersion) -> u64 {
    match version {
        layer_ui::gallery::PictureVersion::File { modified_ms, bytes } => ctk::hash_key((modified_ms, bytes)),
        layer_ui::gallery::PictureVersion::Tab { drawing, revision } => ctk::hash_key(("tab", drawing, revision)),
    }
}

pub fn gallery_thumb_key(reference: &layer_ui::gallery::GalleryRef) -> u64 {
    ctk::hash_key(("gallery-thumb", reference.folder.0.as_str(), reference.entry.0.as_str()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TileImage {
    Paper,
    BrushTip,
    BrushTexture,
    BrushModes,
}

impl TileImage {
    pub fn key(self, id: &str) -> u64 { ctk::hash_key((self, id)) }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TileImageRequest {
    pub kind: TileImage,
    pub id: std::sync::Arc<str>,
    pub side: u32,
}

impl TileImageRequest {
    pub fn key(&self) -> u64 { self.kind.key(&self.id) }
}

impl TextureNamespace {
    const ALL: [Self; 13] = [Self::BrushStamp, Self::LayerThumb, Self::ProofDial, Self::BrushSwatch, Self::Waveform,
        Self::FilterPreview, Self::Comparison, Self::TileImage, Self::StrokePad, Self::GalleryThumb, Self::GalleryLive, Self::TransitionHero, Self::FontPicture];

    pub const fn id(self) -> u32 { self as u32 + 1 }

    pub fn of(id: u32) -> Option<Self> { Self::ALL.into_iter().find(|namespace| namespace.id() == id) }

    pub const fn texture_base(self) -> u64 { 0x5000_0000 + ((self as u64) << 24) }

    pub const fn texture(self, index: u64) -> u64 { self.texture_base() + index }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tile_images_of_different_kinds_never_share_a_key() {
        let kinds = [TileImage::Paper, TileImage::BrushTip, TileImage::BrushTexture, TileImage::BrushModes];
        for (index, kind) in kinds.into_iter().enumerate() {
            assert!(kinds[index + 1..].iter().all(|other| other.key("paper:cold-press") != kind.key("paper:cold-press")));
        }
    }

    #[test]
    fn namespaces_and_texture_ranges_are_distinct() {
        for (index, namespace) in TextureNamespace::ALL.into_iter().enumerate() {
            assert_eq!(TextureNamespace::of(namespace.id()), Some(namespace));
            for other in &TextureNamespace::ALL[index + 1..] {
                assert!(namespace.id() != other.id() && namespace.texture_base().abs_diff(other.texture_base()) >= 1 << 24);
            }
        }
    }
}

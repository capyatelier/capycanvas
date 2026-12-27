use super::{Original, Picture, PictureColor, Recipe};
use std::{collections::{BTreeMap, HashMap}, sync::LazyLock};

const NAMES: &str = include_str!("../../../../assets/brushes/picture-names.txt");

fn rows() -> impl Iterator<Item = (&'static str, &'static str)> { NAMES.lines().filter_map(|row| row.split_once(' ')) }

static BY_NAME: LazyLock<HashMap<&str, &str>> = LazyLock::new(|| rows().collect());
static BY_ASSET: LazyLock<HashMap<&str, &str>> = LazyLock::new(|| rows().map(|(name, asset)| (asset, name)).collect());

pub fn built_in_picture(name: &str) -> Option<&'static str> { BY_NAME.get(name).copied() }

pub fn built_in_picture_name(asset: &str) -> Option<&'static str> { BY_ASSET.get(asset).copied() }

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum PictureUse {
    Tip,
    ColoredTip(PictureColor),
    Texture,
    ColoredTexture(PictureColor),
    Original,
    Opaque,
}

impl PictureUse {
    pub const fn tip(color: Option<PictureColor>) -> Self {
        match color {
            Some(color) => Self::ColoredTip(color),
            None => Self::Tip,
        }
    }

    pub const fn texture(color: Option<PictureColor>) -> Self {
        match color {
            Some(color) => Self::ColoredTexture(color),
            None => Self::Texture,
        }
    }

    pub const fn is_tip(self) -> bool {
        matches!(self, Self::Tip | Self::ColoredTip(_))
    }

    pub const fn is_texture(self) -> bool {
        matches!(self, Self::Texture | Self::ColoredTexture(_))
    }

    pub const fn color(self) -> Option<PictureColor> {
        match self {
            Self::ColoredTip(color) | Self::ColoredTexture(color) => Some(color),
            Self::Tip | Self::Texture | Self::Original | Self::Opaque => None,
        }
    }
}

impl Recipe {
    pub fn pictures(&self) -> impl Iterator<Item = (PictureUse, &str)> {
        let parts = std::iter::once(&self.main).chain(self.second.as_ref().map(|second| &second.part));
        let painted = parts.flat_map(|part| {
            let tips = part.tip.images.iter().map(|image| (PictureUse::tip(image.color), image.image.as_str()))
                .chain(part.tip.second_color.as_ref().map(|color| (PictureUse::Tip, color.image.as_str())));
            let texture = part.texture.iter().filter_map(|texture| {
                if let Picture::Image(name) = &texture.picture {
                    Some((PictureUse::texture(texture.color), name.as_str()))
                } else {
                    None
                }
            });
            tips.chain(texture)
        });
        let originals = self.source.iter().flat_map(|source| std::iter::once(&source.original).chain(&source.second)).flat_map(|Original { images, .. }| images);
        painted.chain(originals.map(|[_, name]| (PictureUse::Original, name.as_str())))
    }

    pub fn rename_pictures(&mut self, names: &BTreeMap<String, String>) {
        let renamed = |name: &mut String| if let Some(new) = names.get(name) { name.clone_from(new) };
        for part in std::iter::once(&mut self.main).chain(self.second.as_mut().map(|second| &mut second.part)) {
            part.tip.images.iter_mut().map(|image| &mut image.image).chain(part.tip.second_color.as_mut().map(|color| &mut color.image)).for_each(renamed);
            if let Some(Picture::Image(name)) = part.texture.as_mut().map(|texture| &mut texture.picture) { renamed(name); }
        }
        let originals = self.source.iter_mut().flat_map(|source| std::iter::once(&mut source.original).chain(&mut source.second));
        originals.flat_map(|original| &mut original.images).for_each(|[_, name]| renamed(name));
    }
}

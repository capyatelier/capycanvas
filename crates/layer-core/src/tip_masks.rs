use crate::color::SampleDepth;
use crate::color::source::{SourceChannels, SourceImage};
use crate::{
    BRISTLE_LINES_TIP_ASSET, LEAF_TIP_ASSET, NARROW_ELLIPSE_TIP_ASSET, ROUGH_BLOB_TIP_ASSET,
    SCATTERED_DOTS_TIP_ASSET, SPLATTER_TIP_ASSET, WATERCOLOR_TIP_TEXTURE_ASSET,
};
use sha2::{Digest, Sha256};

pub const TIP_MASK_SIZE: u32 = 256;
pub const TIP_PREVIEW_SIZE: u32 = 64;
pub const MAX_TIP_SIDE: u32 = 512;
pub const MAX_STORED_TIP_SIDE: u32 = 1024;
pub const MAX_COLOR_STRIP_TEXELS: u64 = 16 * 512 * 512;
pub const TIP_ASSET_PREFIX: &str = "tip://";

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum PictureKind {
    Gray = 0,
    GrayAlpha = 1,
    Rgba = 2,
}

impl PictureKind {
    pub const fn channels(self) -> usize {
        match self {
            Self::Gray => 1,
            Self::GrayAlpha => 2,
            Self::Rgba => 4,
        }
    }

    pub const fn png_color_type(self) -> png::ColorType {
        match self {
            Self::Gray => png::ColorType::Grayscale,
            Self::GrayAlpha => png::ColorType::GrayscaleAlpha,
            Self::Rgba => png::ColorType::Rgba,
        }
    }

    pub const fn matches_color(self, color: Option<crate::PictureColor>) -> bool {
        matches!(
            (self, color),
            (Self::Gray, None)
                | (Self::GrayAlpha, Some(crate::PictureColor::SecondColor | crate::PictureColor::Main))
                | (Self::Rgba, Some(crate::PictureColor::Picture | crate::PictureColor::Main))
        )
    }

    pub const fn default_color(self) -> Option<crate::PictureColor> {
        match self {
            Self::Gray => None,
            Self::GrayAlpha => Some(crate::PictureColor::SecondColor),
            Self::Rgba => Some(crate::PictureColor::Picture),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TipPicture {
    pub kind: PictureKind,
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl TipPicture {
    pub fn identity(&self) -> String {
        picture_identity(self.kind, self.width, self.height, &self.pixels)
    }

    pub fn alpha_mask(&self) -> Vec<u8> {
        match self.kind {
            PictureKind::Gray => self.pixels.clone(),
            PictureKind::GrayAlpha => self.pixels.as_chunks::<2>().0.iter().map(|px| px[1]).collect(),
            PictureKind::Rgba => self.pixels.as_chunks::<4>().0.iter().map(|px| px[3]).collect(),
        }
    }

    pub fn preview_pixels(&self) -> Vec<u8> {
        match self.kind {
            PictureKind::Gray => tip_preview_pixels(self.width, self.height, &self.pixels),
            PictureKind::GrayAlpha | PictureKind::Rgba => {
                resample_picture(self.kind, self.width, self.height, &self.pixels, TIP_PREVIEW_SIZE, TIP_PREVIEW_SIZE)
            }
        }
    }
}

pub const fn preview_kind(len: usize) -> Option<PictureKind> {
    let pixels = (TIP_PREVIEW_SIZE * TIP_PREVIEW_SIZE) as usize;
    if len == pixels {
        Some(PictureKind::Gray)
    } else if len == pixels * 2 {
        Some(PictureKind::GrayAlpha)
    } else if len == pixels * 4 {
        Some(PictureKind::Rgba)
    } else {
        None
    }
}

type Picture = (&'static str, Option<&'static [u8]>);

#[cfg(not(target_arch = "wasm32"))]
macro_rules! picture {
    ($folder:literal, $name:literal) => { Some(include_bytes!(concat!("../../../assets/brushes/", $folder, "/", $name, ".png")) as &[u8]) };
}
#[cfg(target_arch = "wasm32")]
macro_rules! picture {
    ($folder:literal, $name:literal) => { None };
}

macro_rules! image_tips {
    ($($asset:ident = $name:literal;)+) => {
        $(pub const $asset: &str = concat!("builtin:brush-tip/", $name, "-v1");)+
        static IMAGE_TIPS: &[Picture] = &[$(($asset, picture!("tips", $name))),+];
        pub const BUILTIN_TIPS: &[&str] = &[
            ROUGH_BLOB_TIP_ASSET,
            SPLATTER_TIP_ASSET,
            BRISTLE_LINES_TIP_ASSET,
            NARROW_ELLIPSE_TIP_ASSET,
            LEAF_TIP_ASSET,
            SCATTERED_DOTS_TIP_ASSET,
            WATERCOLOR_TIP_TEXTURE_ASSET,
            $($asset),+
        ];
    };
}

image_tips! {
    SPLIT_LEAD_TIP_ASSET = "split-lead";
    CHISEL_FELT_TIP_ASSET = "chisel-felt";
    BULLET_FELT_TIP_ASSET = "bullet-felt";
    INK_HAIRS_TIP_ASSET = "ink-hairs";
    PAINT_FELT_TIP_ASSET = "paint-felt";
    SOOT_TIP_ASSET = "soot";
    POWDER_CAKE_TIP_ASSET = "powder-cake";
    WAX_STICK_TIP_ASSET = "wax-stick";
    SCUMBLE_RAG_TIP_ASSET = "scumble-rag";
    SPRAY_MIST_TIP_ASSET = "spray-mist";
    PAINT_DROPS_TIP_ASSET = "paint-drops";
    BRIGHT_BRISTLES_TIP_ASSET = "bright-bristles";
    GOUACHE_FLAT_TIP_ASSET = "gouache-flat";
    HOG_BRISTLES_TIP_ASSET = "hog-bristles";
    SOFT_FLAT_TIP_ASSET = "soft-flat";
    ROUND_BRISTLES_TIP_ASSET = "round-bristles";
    KNIFE_EDGE_TIP_ASSET = "knife-edge";
    SMALL_DAB_TIP_ASSET = "small-dab";
    CLOTH_PAD_TIP_ASSET = "cloth-pad";
    DRY_BRISTLES_TIP_ASSET = "dry-bristles";
    LOADED_BRISTLES_TIP_ASSET = "loaded-bristles";
    SMEAR_COMB_TIP_ASSET = "smear-comb";
    SPLIT_LEAD_NATURAL_TIP_ASSET = "split-lead-natural";
    INK_SPLASH_NATURAL_01_TIP_ASSET = "ink-splash-natural-01";
    INK_SPLASH_NATURAL_02_TIP_ASSET = "ink-splash-natural-02";
    INK_SPLASH_NATURAL_03_TIP_ASSET = "ink-splash-natural-03";
    INK_SPLASH_NATURAL_04_TIP_ASSET = "ink-splash-natural-04";
    INK_SPLASH_NATURAL_05_TIP_ASSET = "ink-splash-natural-05";
    INK_SPLASH_NATURAL_06_TIP_ASSET = "ink-splash-natural-06";
    CHISEL_FELT_NATURAL_TIP_ASSET = "chisel-felt-natural";
    BULLET_FELT_NATURAL_TIP_ASSET = "bullet-felt-natural";
    PAINT_FELT_NATURAL_TIP_ASSET = "paint-felt-natural";
    SOOT_NATURAL_TIP_ASSET = "soot-natural";
    WAX_STICK_NATURAL_TIP_ASSET = "wax-stick-natural";
    GOUACHE_FLAT_NATURAL_TIP_ASSET = "gouache-flat-natural";
    SMALL_DAB_NATURAL_TIP_ASSET = "small-dab-natural";
    GOUACHE_FILBERT_FULL_01_TIP_ASSET = "gouache-filbert-full-01";
    GOUACHE_FILBERT_FULL_02_TIP_ASSET = "gouache-filbert-full-02";
    GOUACHE_FILBERT_FULL_03_TIP_ASSET = "gouache-filbert-full-03";
    GOUACHE_FILBERT_FULL_04_TIP_ASSET = "gouache-filbert-full-04";
    GOUACHE_SOFT_ORGANIC_01_TIP_ASSET = "gouache-soft-organic-01";
    GOUACHE_SOFT_ORGANIC_02_TIP_ASSET = "gouache-soft-organic-02";
    GOUACHE_SOFT_ORGANIC_03_TIP_ASSET = "gouache-soft-organic-03";
    GOUACHE_SOFT_ORGANIC_04_TIP_ASSET = "gouache-soft-organic-04";
    ACRYLIC_R2_PRESSED_FLAT_01_TIP_ASSET = "acrylic-r2-pressed-flat-01";
    ACRYLIC_R2_PRESSED_FLAT_02_TIP_ASSET = "acrylic-r2-pressed-flat-02";
    ACRYLIC_R2_PRESSED_FLAT_03_TIP_ASSET = "acrylic-r2-pressed-flat-03";
    ACRYLIC_R2_PRESSED_FLAT_04_TIP_ASSET = "acrylic-r2-pressed-flat-04";
    ACRYLIC_R2_TWO_COLOR_SOFT_THREADS_01_TIP_ASSET = "acrylic-r2-two-color-soft-threads-01";
    GOUACHE_R3_UNEQUAL_TUFT_1_01_TIP_ASSET = "gouache-r3-unequal-tuft-1-01";
    GOUACHE_R3_UNEQUAL_TUFT_2_01_TIP_ASSET = "gouache-r3-unequal-tuft-2-01";
    GOUACHE_R3_UNEQUAL_TUFT_3_01_TIP_ASSET = "gouache-r3-unequal-tuft-3-01";
    GOUACHE_R3_UNEQUAL_TUFT_4_01_TIP_ASSET = "gouache-r3-unequal-tuft-4-01";
    ACRYLIC_FAN_NATURAL_01_TIP_ASSET = "acrylic-fan-natural-01";
    ACRYLIC_FAN_NATURAL_02_TIP_ASSET = "acrylic-fan-natural-02";
    FAN_PHYSICAL_R2_01_TIP_ASSET = "fan-physical-r2-01";
    FAN_PHYSICAL_R2_02_TIP_ASSET = "fan-physical-r2-02";
    SOFT_FLAT_NATURAL_TIP_ASSET = "soft-flat-natural";
    LOADED_BRISTLES_NATURAL_TIP_ASSET = "loaded-bristles-natural";
    OIL_R3_ROSETTE_RADIAL_IMPRESSIONS_01_TIP_ASSET = "oil-r3-rosette-radial-impressions-01";
    OIL_R3_ROSETTE_RADIAL_IMPRESSIONS_02_TIP_ASSET = "oil-r3-rosette-radial-impressions-02";
    OIL_R3_ROSETTE_RADIAL_IMPRESSIONS_03_TIP_ASSET = "oil-r3-rosette-radial-impressions-03";
    OIL_R3_ROSETTE_RADIAL_IMPRESSIONS_04_TIP_ASSET = "oil-r3-rosette-radial-impressions-04";
    OIL_FINE_ROUND_NATURAL_01_TIP_ASSET = "oil-fine-round-natural-01";
    OIL_FINE_ROUND_NATURAL_02_TIP_ASSET = "oil-fine-round-natural-02";
    OIL_GLAZE_NATURAL_01_TIP_ASSET = "oil-glaze-natural-01";
    OIL_GLAZE_NATURAL_02_TIP_ASSET = "oil-glaze-natural-02";
    SPRAY_CLOUD_01_TIP_ASSET = "spray-cloud-01";
    SPRAY_CLOUD_02_TIP_ASSET = "spray-cloud-02";
    SPRAY_CLOUD_03_TIP_ASSET = "spray-cloud-03";
    SPRAY_CLOUD_04_TIP_ASSET = "spray-cloud-04";
    SPRAY_CLOUD_05_TIP_ASSET = "spray-cloud-05";
    SPRAY_CLOUD_06_TIP_ASSET = "spray-cloud-06";
    SPRAY_CLOUD_07_TIP_ASSET = "spray-cloud-07";
    SPRAY_CLOUD_08_TIP_ASSET = "spray-cloud-08";
    HEAVY_SPLASH_NATURAL_01_TIP_ASSET = "heavy-splash-natural-01";
    HEAVY_SPLASH_NATURAL_02_TIP_ASSET = "heavy-splash-natural-02";
    HEAVY_SPLASH_NATURAL_03_TIP_ASSET = "heavy-splash-natural-03";
    HEAVY_SPLASH_NATURAL_04_TIP_ASSET = "heavy-splash-natural-04";
    HEAVY_SPLASH_NATURAL_05_TIP_ASSET = "heavy-splash-natural-05";
    HEAVY_SPLASH_NATURAL_06_TIP_ASSET = "heavy-splash-natural-06";
    HEAVY_SPLASH_NATURAL_07_TIP_ASSET = "heavy-splash-natural-07";
    FLICKS_FLECKS_NATURAL_01_TIP_ASSET = "flicks-flecks-natural-01";
    FLICKS_FLECKS_NATURAL_02_TIP_ASSET = "flicks-flecks-natural-02";
    FLICKS_FLECKS_NATURAL_03_TIP_ASSET = "flicks-flecks-natural-03";
    FLICKS_FLECKS_NATURAL_04_TIP_ASSET = "flicks-flecks-natural-04";
    FLICKS_FLECKS_NATURAL_05_TIP_ASSET = "flicks-flecks-natural-05";
    FLICKS_FLECKS_NATURAL_06_TIP_ASSET = "flicks-flecks-natural-06";
    FLICKS_FLECKS_NATURAL_07_TIP_ASSET = "flicks-flecks-natural-07";
    FLICKS_FLECKS_NATURAL_08_TIP_ASSET = "flicks-flecks-natural-08";
    SEA_SPONGE_NATURAL_01_TIP_ASSET = "sea-sponge-natural-01";
    SEA_SPONGE_NATURAL_02_TIP_ASSET = "sea-sponge-natural-02";
    SEA_SPONGE_NATURAL_03_TIP_ASSET = "sea-sponge-natural-03";
    SEA_SPONGE_NATURAL_04_TIP_ASSET = "sea-sponge-natural-04";
    SEA_SPONGE_NATURAL_05_TIP_ASSET = "sea-sponge-natural-05";
    SEA_SPONGE_NATURAL_06_TIP_ASSET = "sea-sponge-natural-06";
    SEA_SPONGE_NATURAL_07_TIP_ASSET = "sea-sponge-natural-07";
    SEA_SPONGE_NATURAL_08_TIP_ASSET = "sea-sponge-natural-08";
    TOOTHBRUSH_NATURAL_01_TIP_ASSET = "toothbrush-natural-01";
    TOOTHBRUSH_NATURAL_02_TIP_ASSET = "toothbrush-natural-02";
    TOOTHBRUSH_NATURAL_03_TIP_ASSET = "toothbrush-natural-03";
    TOOTHBRUSH_NATURAL_04_TIP_ASSET = "toothbrush-natural-04";
    TOOTHBRUSH_NATURAL_05_TIP_ASSET = "toothbrush-natural-05";
    TOOTHBRUSH_NATURAL_06_TIP_ASSET = "toothbrush-natural-06";
    TOOTHBRUSH_NATURAL_07_TIP_ASSET = "toothbrush-natural-07";
    TOOTHBRUSH_NATURAL_08_TIP_ASSET = "toothbrush-natural-08";
    AIRBRUSH_MISTY_GRAIN_01_TIP_ASSET = "airbrush-misty-grain-01";
    AIRBRUSH_MISTY_GRAIN_02_TIP_ASSET = "airbrush-misty-grain-02";
    AIRBRUSH_MISTY_GRAIN_03_TIP_ASSET = "airbrush-misty-grain-03";
    AIRBRUSH_MISTY_GRAIN_04_TIP_ASSET = "airbrush-misty-grain-04";
    CLOTH_PAD_NATURAL_TIP_ASSET = "cloth-pad-natural";
    SMEAR_COMB_NATURAL_TIP_ASSET = "smear-comb-natural";
    MIX_SPLIT_NATURAL_01_TIP_ASSET = "mix-split-natural-01";
    C5_NATURAL_GRAIN_01_TIP_ASSET = "c5-natural-grain-01";
    C5_NATURAL_GRAIN_02_TIP_ASSET = "c5-natural-grain-02";
    C5_NATURAL_GRAIN_03_TIP_ASSET = "c5-natural-grain-03";
    C5_NATURAL_GRAIN_04_TIP_ASSET = "c5-natural-grain-04";
    C5_NATURAL_GRAIN_05_TIP_ASSET = "c5-natural-grain-05";
    PA5_NATURAL_GRAIN_01_TIP_ASSET = "pa5-natural-grain-01";
    PA5_NATURAL_GRAIN_02_TIP_ASSET = "pa5-natural-grain-02";
    PA5_NATURAL_GRAIN_03_TIP_ASSET = "pa5-natural-grain-03";
    PA5_NATURAL_GRAIN_04_TIP_ASSET = "pa5-natural-grain-04";
    PA5_NATURAL_GRAIN_05_TIP_ASSET = "pa5-natural-grain-05";
    PA5_NATURAL_GRAIN_06_TIP_ASSET = "pa5-natural-grain-06";
    PA5_NATURAL_GRAIN_07_TIP_ASSET = "pa5-natural-grain-07";
    SMARDEN_CRUMB_01_TIP_ASSET = "smarden-crumb-01";
    SMARDEN_CRUMB_02_TIP_ASSET = "smarden-crumb-02";
    SMARDEN_CRUMB_03_TIP_ASSET = "smarden-crumb-03";
    SMARDEN_CRUMB_04_TIP_ASSET = "smarden-crumb-04";
    GOUACHE_R3V2_01_TIP_ASSET = "gouache-r3v2-01";
    GOUACHE_R3V2_02_TIP_ASSET = "gouache-r3v2-02";
    GOUACHE_R3V2_03_TIP_ASSET = "gouache-r3v2-03";
    GOUACHE_R3V2_04_TIP_ASSET = "gouache-r3v2-04";
    ACRYLIC_ROUND_R3V1_01_TIP_ASSET = "acrylic-round-r3v1-01";
    ACRYLIC_ROUND_R3V1_02_TIP_ASSET = "acrylic-round-r3v1-02";
    ACRYLIC_ROUND_R3V1_03_TIP_ASSET = "acrylic-round-r3v1-03";
    ACRYLIC_ROUND_R3V1_04_TIP_ASSET = "acrylic-round-r3v1-04";
    THICK_OIL_PAINT_R3V2_01_TIP_ASSET = "thick-oil-paint-r3v2-01";
    THICK_OIL_PAINT_R3V2_02_TIP_ASSET = "thick-oil-paint-r3v2-02";
    THICK_OIL_PAINT_R3V2_03_TIP_ASSET = "thick-oil-paint-r3v2-03";
    THICK_OIL_PAINT_R3V2_04_TIP_ASSET = "thick-oil-paint-r3v2-04";
    OIL_PAINT_R3V1_01_TIP_ASSET = "oil-paint-r3v1-01";
    OIL_PAINT_R3V1_02_TIP_ASSET = "oil-paint-r3v1-02";
    OIL_PAINT_R3V1_03_TIP_ASSET = "oil-paint-r3v1-03";
    OIL_PAINT_R3V1_04_TIP_ASSET = "oil-paint-r3v1-04";
    MUNGRISDALE_R3V1_01_TIP_ASSET = "mungrisdale-r3v1-01";
    MUNGRISDALE_R3V1_02_TIP_ASSET = "mungrisdale-r3v1-02";
    MUNGRISDALE_R3V1_03_TIP_ASSET = "mungrisdale-r3v1-03";
    MUNGRISDALE_R3V1_04_TIP_ASSET = "mungrisdale-r3v1-04";
    PAINTING_KNIFE_R3V2_01_TIP_ASSET = "painting-knife-r3v2-01";
    PAINTING_KNIFE_R3V2_02_TIP_ASSET = "painting-knife-r3v2-02";
    PAINTING_KNIFE_R3V2_03_TIP_ASSET = "painting-knife-r3v2-03";
    PAINTING_KNIFE_R3V2_04_TIP_ASSET = "painting-knife-r3v2-04";
    SOFT_LAYERED_GOUACHE_R3V2_01_TIP_ASSET = "soft-layered-gouache-r3v2-01";
    SOFT_LAYERED_GOUACHE_R3V2_02_TIP_ASSET = "soft-layered-gouache-r3v2-02";
    SOFT_LAYERED_GOUACHE_R3V2_03_TIP_ASSET = "soft-layered-gouache-r3v2-03";
    SOFT_LAYERED_GOUACHE_R3V2_04_TIP_ASSET = "soft-layered-gouache-r3v2-04";
    DOUBLE_LOADED_ACRYLIC_FLAT_R3V2_01_TIP_ASSET = "double-loaded-acrylic-flat-r3v2-01";
    DOUBLE_LOADED_ACRYLIC_FLAT_R3V2_02_TIP_ASSET = "double-loaded-acrylic-flat-r3v2-02";
    DOUBLE_LOADED_ACRYLIC_FLAT_R3V2_03_TIP_ASSET = "double-loaded-acrylic-flat-r3v2-03";
    DOUBLE_LOADED_ACRYLIC_FLAT_R3V2_04_TIP_ASSET = "double-loaded-acrylic-flat-r3v2-04";
    DOUBLE_LOADED_ACRYLIC_FLAT_R3V2_COLOR_01_TIP_ASSET = "double-loaded-acrylic-flat-r3v2-color-01";
    THRUMPTON_R2_01_TIP_ASSET = "thrumpton-r2-01";
    THRUMPTON_R2_02_TIP_ASSET = "thrumpton-r2-02";
    THRUMPTON_R2_03_TIP_ASSET = "thrumpton-r2-03";
    THRUMPTON_R2_04_TIP_ASSET = "thrumpton-r2-04";
    BRIGHTLING_R3V1_01_TIP_ASSET = "brightling-r3v1-01";
    BRIGHTLING_R3V1_02_TIP_ASSET = "brightling-r3v1-02";
    BRIGHTLING_R3V1_03_TIP_ASSET = "brightling-r3v1-03";
    BRIGHTLING_R3V1_04_TIP_ASSET = "brightling-r3v1-04";
    SPOTT_BLOT_01_TIP_ASSET = "spott-blot-01";
    SPOTT_BLOT_02_TIP_ASSET = "spott-blot-02";
    SPOTT_BLOT_03_TIP_ASSET = "spott-blot-03";
    SPOTT_BLOT_04_TIP_ASSET = "spott-blot-04";
    KNEADED_ERASER_TIP_ASSET = "kneaded-eraser";
    CHAMOIS_TIP_ASSET = "chamois";
    SCRAPE_TIP_ASSET = "scrape";
    TORN_PAPER_TIP_ASSET = "torn-paper";
    PAPER_TOWEL_TIP_ASSET = "paper-towel";
    SUMI_01_TIP_ASSET = "sumi-01";
    SUMI_02_TIP_ASSET = "sumi-02";
    SUMI_03_TIP_ASSET = "sumi-03";
    SUMI_04_TIP_ASSET = "sumi-04";
    SUMI_05_TIP_ASSET = "sumi-05";
    SUMI_06_TIP_ASSET = "sumi-06";
    SUMI_07_TIP_ASSET = "sumi-07";
    SUMI_08_TIP_ASSET = "sumi-08";
    SUMI_09_TIP_ASSET = "sumi-09";
    SUMI_10_TIP_ASSET = "sumi-10";
    SUMI_11_TIP_ASSET = "sumi-11";
    SUMI_12_TIP_ASSET = "sumi-12";
    SUMI_13_TIP_ASSET = "sumi-13";
    SUMI_14_TIP_ASSET = "sumi-14";
    SUMI_15_TIP_ASSET = "sumi-15";
    SUMI_16_TIP_ASSET = "sumi-16";
    DRY_INK_TUFTS_TIP_ASSET = "dry-ink-tufts";
    DRY_INK_SWEEP_TIP_ASSET = "dry-ink-sweep";
    WET_SUMI_TIP_ASSET = "wet-sumi";
    SPLIT_EDGE_SUMI_TIP_ASSET = "split-edge-sumi";
    GRAINY_SUMI_TIP_ASSET = "grainy-sumi";
    SPLINTER_SUMI_TOUCH_TIP_ASSET = "splinter-sumi-touch";
    SPLINTER_SUMI_TIP_ASSET = "splinter-sumi";
    SPLAYED_SUMI_TIP_ASSET = "splayed-sumi";
    FADING_WASH_TIP_ASSET = "fading-wash";
    SPLIT_LINER_TIP_ASSET = "split-liner";
    BANDED_INK_TOUCH_TIP_ASSET = "banded-ink-touch";
    BANDED_INK_TIP_ASSET = "banded-ink";
    SPATTER_01_TIP_ASSET = "spatter-01";
    SPATTER_02_TIP_ASSET = "spatter-02";
    SPATTER_03_TIP_ASSET = "spatter-03";
    SPATTER_04_TIP_ASSET = "spatter-04";
    SPATTER_05_TIP_ASSET = "spatter-05";
    SPATTER_06_TIP_ASSET = "spatter-06";
    TOOTHBRUSH_01_TIP_ASSET = "toothbrush-01";
    TOOTHBRUSH_02_TIP_ASSET = "toothbrush-02";
    TOOTHBRUSH_03_TIP_ASSET = "toothbrush-03";
    TOOTHBRUSH_04_TIP_ASSET = "toothbrush-04";
    TOOTHBRUSH_05_TIP_ASSET = "toothbrush-05";
    TOOTHBRUSH_06_TIP_ASSET = "toothbrush-06";
    SPRAY_DROP_01_TIP_ASSET = "spray-drop-01";
    SPRAY_DROP_02_TIP_ASSET = "spray-drop-02";
    SPRAY_DROP_03_TIP_ASSET = "spray-drop-03";
    SPRAY_DROP_04_TIP_ASSET = "spray-drop-04";
    CHISEL_BRISTLES_TIP_ASSET = "chisel-bristles";
    ROUNDED_MARKER_TIP_ASSET = "rounded-marker";
    CHARCOAL_FLAKES_TIP_ASSET = "charcoal-flakes";
    FLAT_CHARCOAL_TIP_ASSET = "flat-charcoal";
    FLAT_WEAVE_TIP_ASSET = "flat-weave";
    PASTEL_CRUMBS_TIP_ASSET = "pastel-crumbs";
    STREAKED_INK_TIP_ASSET = "streaked-ink";
    TORN_PIGMENT_TIP_ASSET = "torn-pigment";
    INK_CRUMBS_TIP_ASSET = "ink-crumbs";
    DUSTY_CORE_TIP_ASSET = "dusty-core";
    FLYING_INK_TIP_ASSET = "flying-ink";
    SPLIT_SUMI_TIP_ASSET = "split-sumi";
    FRAYED_FLAT_TIP_ASSET = "frayed-flat";
    TORN_BLOOM_TIP_ASSET = "torn-bloom";
    SPLIT_FELT_TIP_ASSET = "split-felt";
    CHALK_RIM_TIP_ASSET = "chalk-rim";
    DRY_SPECKS_TIP_ASSET = "dry-specks";
    CHALK_DUST_TIP_ASSET = "chalk-dust";
    POROUS_GOUACHE_TIP_ASSET = "porous-gouache";
    CRUMBLED_DISC_TIP_ASSET = "crumbled-disc";
    UNEVEN_TUFTS_TIP_ASSET = "uneven-tufts";
    SOFT_CHARCOAL_TIP_ASSET = "soft-charcoal";
    CHALK_END_01_TIP_ASSET = "chalk-end-01";
    CHALK_END_02_TIP_ASSET = "chalk-end-02";
    INK_SPIT_01_TIP_ASSET = "ink-spit-01";
    INK_SPIT_02_TIP_ASSET = "ink-spit-02";
    INK_SPIT_03_TIP_ASSET = "ink-spit-03";
    PEN_STROKE_01_TIP_ASSET = "pen-stroke-01";
    PEN_STROKE_02_TIP_ASSET = "pen-stroke-02";
    ROLLER_PRINT_01_TIP_ASSET = "roller-print-01";
    ROLLER_PRINT_02_TIP_ASSET = "roller-print-02";
    LEAF_01_TIP_ASSET = "leaf-01";
    LEAF_02_TIP_ASSET = "leaf-02";
    LEAF_03_TIP_ASSET = "leaf-03";
    RAKE_LOCK_TIP_ASSET = "rake-lock";
    RAKE_MARKS_TIP_ASSET = "rake-marks";
    GOUACHE_DAB_TIP_ASSET = "gouache-dab";
    SMOKE_CURL_01_TIP_ASSET = "smoke-curl-01";
    SMOKE_CURL_02_TIP_ASSET = "smoke-curl-02";
    SMOKE_CURL_03_TIP_ASSET = "smoke-curl-03";
    CHARCOAL_SIDE_TIP_ASSET = "charcoal-side";
    WORN_NIB_TIP_ASSET = "worn-nib";
    LONG_SLAB_TIP_ASSET = "long-slab";
    RAGGED_DAB_TIP_ASSET = "ragged-dab";
    SOFT_SLAB_TIP_ASSET = "soft-slab";
    SPLAYED_TUFTS_TIP_ASSET = "splayed-tufts";
    SLAB_TIP_ASSET = "slab";
    VINE_STICK_TIP_ASSET = "vine-stick";
    SEA_SPONGE_HEIGHT_01_TIP_ASSET = "sea-sponge-height-01";
    SEA_SPONGE_HEIGHT_02_TIP_ASSET = "sea-sponge-height-02";
    SEA_SPONGE_HEIGHT_03_TIP_ASSET = "sea-sponge-height-03";
    SEA_SPONGE_HEIGHT_04_TIP_ASSET = "sea-sponge-height-04";
    SEA_SPONGE_HEIGHT_05_TIP_ASSET = "sea-sponge-height-05";
    SEA_SPONGE_HEIGHT_06_TIP_ASSET = "sea-sponge-height-06";
    SEA_SPONGE_HEIGHT_07_TIP_ASSET = "sea-sponge-height-07";
    SEA_SPONGE_HEIGHT_08B_TIP_ASSET = "sea-sponge-height-08b";
    TOOTHBRUSH_MIST_01_TIP_ASSET = "toothbrush-mist-01";
    TOOTHBRUSH_MIST_02_TIP_ASSET = "toothbrush-mist-02";
    TOOTHBRUSH_MIST_03_TIP_ASSET = "toothbrush-mist-03";
    TOOTHBRUSH_MIST_04_TIP_ASSET = "toothbrush-mist-04";
    TOOTHBRUSH_MIST_05_TIP_ASSET = "toothbrush-mist-05";
    TOOTHBRUSH_MIST_06_TIP_ASSET = "toothbrush-mist-06";
    TOOTHBRUSH_MIST_DROPS_01_TIP_ASSET = "toothbrush-mist-drops-01";
    TOOTHBRUSH_MIST_DROPS_02_TIP_ASSET = "toothbrush-mist-drops-02";
    TOOTHBRUSH_MIST_DROPS_03_TIP_ASSET = "toothbrush-mist-drops-03";
    TOOTHBRUSH_MIST_DROPS_04_TIP_ASSET = "toothbrush-mist-drops-04";
    TOOTHBRUSH_MIST_DROPS_05_TIP_ASSET = "toothbrush-mist-drops-05";
    WORN_STICK_2_TIP_ASSET = "worn-stick-2";
    WASH_PUDDLE_2_TIP_ASSET = "wash-puddle-2";
    POROUS_FELT_TIP_ASSET = "porous-felt";
}

macro_rules! stroke_textures {
    ($($asset:ident = $name:literal;)+) => {
        $(pub const $asset: &str = concat!("builtin:stroke-texture/", $name, "-v1");)+
        static STROKE_TEXTURES: &[Picture] = &[$(($asset, picture!("textures", $name))),+];
    };
}

stroke_textures! {
    GOUACHE_STROKE_TEXTURE = "gouache";
    ACRYLIC_ROUND_STROKE_TEXTURE = "acrylic-round";
    THICK_OIL_PAINT_STROKE_TEXTURE = "thick-oil-paint";
    OIL_PAINT_STROKE_TEXTURE = "oil-paint";
    MUNGRISDALE_STROKE_TEXTURE = "mungrisdale";
    PAINTING_KNIFE_STROKE_TEXTURE = "painting-knife";
    SOFT_LAYERED_GOUACHE_STROKE_TEXTURE = "soft-layered-gouache";
    DOUBLE_LOADED_ACRYLIC_FLAT_STROKE_TEXTURE = "double-loaded-acrylic-flat";
    THRUMPTON_STROKE_TEXTURE = "thrumpton";
    BRIGHTLING_STROKE_TEXTURE = "brightling";
    SPOTT_STROKE_TEXTURE = "spott";
    KNEADED_ERASER_STROKE_TEXTURE = "kneaded-eraser";
    SCRAPE_STROKE_TEXTURE = "scrape";
    TORN_PAPER_STROKE_TEXTURE = "torn-paper";
    PAPER_TOWEL_STROKE_TEXTURE = "paper-towel";
    SUMI_STROKE_TEXTURE = "sumi";
    DRY_INK_STROKE_TEXTURE = "dry-ink";
    WET_SUMI_STROKE_TEXTURE = "wet-sumi";
    SPLIT_EDGE_SUMI_STROKE_TEXTURE = "split-edge-sumi";
    GRAINY_SUMI_STROKE_TEXTURE = "grainy-sumi";
    SPLAYED_SUMI_STROKE_TEXTURE = "splayed-sumi";
    FADING_WASH_STROKE_TEXTURE = "fading-wash";
    BANDED_INK_STROKE_TEXTURE = "banded-ink";
    DOT_SCREEN_STROKE_TEXTURE = "dot-screen";
    CHARCOAL_HATCHING_STROKE_TEXTURE = "charcoal-hatching";
    WORN_LINEN_STROKE_TEXTURE = "worn-linen";
    DIAGONAL_WEAVE_STROKE_TEXTURE = "diagonal-weave";
    FINE_DRAG_STROKE_TEXTURE = "fine-drag";
    GRANULAR_WASH_STROKE_TEXTURE = "granular-wash";
    BROKEN_SCREEN_STROKE_TEXTURE = "broken-screen";
    WORN_PATCHES_STROKE_TEXTURE = "worn-patches";
    SALT_WASH_STROKE_TEXTURE = "salt-wash";
    SLATE_GRAIN_STROKE_TEXTURE = "slate-grain";
    PASTEL_GRIT_STROKE_TEXTURE = "pastel-grit";
    RULED_LINES_STROKE_TEXTURE = "ruled-lines";
    WORN_NAP_STROKE_TEXTURE = "worn-nap";
    WORN_THREADS_STROKE_TEXTURE = "worn-threads";
    HAIR_RUN_STROKE_TEXTURE = "hair-run";
    CHARCOAL_DRAG_STROKE_TEXTURE = "charcoal-drag";
    CHARCOAL_TOOTH_STROKE_TEXTURE = "charcoal-tooth";
    PIGMENT_POOLS_STROKE_TEXTURE = "pigment-pools";
    INK_FILM_STROKE_TEXTURE = "ink-film";
    INK_POOLS_STROKE_TEXTURE = "ink-pools";
    VINE_TOOTH_STROKE_TEXTURE = "vine-tooth";
    SPLIT_HAIRS_STROKE_TEXTURE = "split-hairs";
    WORN_DOTS_STROKE_TEXTURE = "worn-dots";
    SCUFFS_STROKE_TEXTURE = "scuffs";
    DRY_TUFTS_STROKE_TEXTURE = "dry-tufts";
    VEIL_TOOTH_STROKE_TEXTURE = "veil-tooth";
    THICK_OIL_BODY_2_STROKE_TEXTURE = "thick-oil-body-2";
    BRIGHTLING_LOOSE_FRINGE_2_STROKE_TEXTURE = "brightling-loose-fringe-2";
    DRAG_LANES_2_STROKE_TEXTURE = "drag-lanes-2";
    DRAG_PAPER_STROKE_TEXTURE = "drag-paper";
    GRIT_IN_POOLS_STROKE_TEXTURE = "grit-in-pools";
}

pub fn builtin_stroke_textures() -> impl Iterator<Item = &'static str> {
    STROKE_TEXTURES.iter().map(|(id, _)| *id)
}

pub fn is_builtin_stroke_texture(asset: &str) -> bool {
    STROKE_TEXTURES.iter().any(|(id, _)| *id == asset)
}

pub fn builtin_stroke_texture_pixels(asset: &str) -> Option<(u32, u32, Vec<u8>)> {
    embedded_pixels(STROKE_TEXTURES, asset)
}

#[cfg(not(target_arch = "wasm32"))]
static ALWAYS_HERE: &[Picture] = &[];
#[cfg(target_arch = "wasm32")]
static ALWAYS_HERE: &[Picture] = &[(WORN_LINEN_STROKE_TEXTURE, Some(include_bytes!("../../../assets/brushes/textures/worn-linen.png")))];

fn embedded_png(images: &[Picture], asset: &str) -> Option<&'static [u8]> {
    images.iter().chain(ALWAYS_HERE).find(|(id, png)| *id == asset && png.is_some())?.1
}

fn embedded_pixels(images: &[Picture], asset: &str) -> Option<(u32, u32, Vec<u8>)> {
    Some(decode_builtin_picture(embedded_png(images, asset)?).expect("built-in image"))
}

pub fn decode_builtin_picture(png: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let pic = decode_picture_png(png, PngLimits {
        allow_gray: true, allow_color: false, max_gray_side: u32::MAX, max_color_side: 0, max_texels: u64::MAX,
        bad_msg: "Not a stored tip image",
    })?;
    Ok((pic.width, pic.height, pic.pixels))
}

pub fn picture_files() -> impl Iterator<Item = &'static str> {
    IMAGE_TIPS.iter().chain(STROKE_TEXTURES).map(|(id, _)| *id)
}

pub fn picture_file(asset: &str) -> Option<String> {
    let (folder, name) = asset.strip_prefix("builtin:brush-tip/").map(|name| ("tips", name))
        .or_else(|| Some(("textures", asset.strip_prefix("builtin:stroke-texture/")?)))?;
    Some(format!("brushes/{folder}/{}.png", name.strip_suffix("-v1")?))
}

pub(crate) fn comes_later(asset: &str) -> bool {
    embedded_png(IMAGE_TIPS, asset).or_else(|| embedded_png(STROKE_TEXTURES, asset)).is_none() && picture_files().any(|id| id == asset)
}

static BUILTIN_TIP_PREVIEWS: &[u8] = include_bytes!("../../../assets/brushes/tip_previews.gray");
static STROKE_TEXTURE_PREVIEWS: &[u8] = include_bytes!("../../../assets/brushes/texture_previews.gray");

pub fn is_builtin_tip(asset: &str) -> bool {
    BUILTIN_TIPS.contains(&asset)
}

pub fn tip_asset_id(id: &str) -> String {
    format!("{TIP_ASSET_PREFIX}{id}")
}

pub fn tip_id_from_asset(asset: &str) -> Option<&str> {
    asset.strip_prefix(TIP_ASSET_PREFIX)
}

pub fn tip_identity(width: u32, height: u32, pixels: &[u8]) -> String {
    picture_identity(PictureKind::Gray, width, height, pixels)
}

pub fn picture_identity(kind: PictureKind, width: u32, height: u32, pixels: &[u8]) -> String {
    let mut hash = Sha256::new();
    let tag: &[u8] = match kind {
        PictureKind::Gray => b"capy-tip-v1",
        PictureKind::GrayAlpha => b"capy-tip-gray-alpha-v1",
        PictureKind::Rgba => b"capy-tip-rgba-v1",
    };
    hash.update(tag);
    hash.update(width.to_le_bytes());
    hash.update(height.to_le_bytes());
    hash.update(pixels);
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

pub fn builtin_tip_pixels(asset: &str) -> Option<(u32, u32, Vec<u8>)> {
    let pixels = match asset {
        ROUGH_BLOB_TIP_ASSET => procedural_rough_blob(),
        SPLATTER_TIP_ASSET => procedural_splatter(),
        BRISTLE_LINES_TIP_ASSET => procedural_bristle_lines(),
        NARROW_ELLIPSE_TIP_ASSET => procedural_narrow_ellipse(),
        LEAF_TIP_ASSET => procedural_leaf(),
        SCATTERED_DOTS_TIP_ASSET => procedural_scattered_dots(),
        WATERCOLOR_TIP_TEXTURE_ASSET => procedural_watercolor_tip(),
        _ => return embedded_pixels(IMAGE_TIPS, asset),
    };
    Some((TIP_MASK_SIZE, TIP_MASK_SIZE, pixels))
}

pub fn builtin_picture_png(asset: &str) -> Option<std::borrow::Cow<'static, [u8]>> {
    if let Some(png) = embedded_png(IMAGE_TIPS, asset).or_else(|| embedded_png(STROKE_TEXTURES, asset)) { return Some(png.into()); }
    let (width, height, pixels) = builtin_tip_pixels(asset)?;
    encode_tip_png(width, height, &pixels).ok().map(Into::into)
}

pub fn builtin_tip_preview(asset: &str) -> Option<&'static [u8]> {
    atlas_preview(BUILTIN_TIP_PREVIEWS, BUILTIN_TIPS.iter().position(|&id| id == asset)?)
}

pub fn builtin_stroke_texture_preview(asset: &str) -> Option<&'static [u8]> {
    atlas_preview(STROKE_TEXTURE_PREVIEWS, STROKE_TEXTURES.iter().position(|(id, _)| *id == asset)?)
}

fn atlas_preview(atlas: &'static [u8], index: usize) -> Option<&'static [u8]> {
    let stride = (TIP_PREVIEW_SIZE * TIP_PREVIEW_SIZE) as usize;
    atlas.get(index * stride..(index + 1) * stride)
}

pub fn tip_preview_pixels(width: u32, height: u32, pixels: &[u8]) -> Vec<u8> {
    let out_size = TIP_PREVIEW_SIZE as usize;
    if width == 0 || height == 0 || pixels.len() < (width as usize).saturating_mul(height as usize) {
        return vec![0; out_size * out_size];
    }
    let w = width as usize;
    let h = height as usize;
    let strongest = u32::from(pixels[..w * h].iter().copied().max().unwrap_or(0));
    let full = if (1..128).contains(&strongest) { strongest } else { 255 };
    let mut out = vec![0u8; out_size * out_size];
    for py in 0..out_size {
        let y0 = (py * h) / out_size;
        let y1 = (((py + 1) * h) / out_size).max(y0 + 1).min(h);
        for px in 0..out_size {
            let x0 = (px * w) / out_size;
            let x1 = (((px + 1) * w) / out_size).max(x0 + 1).min(w);
            let mut sum = 0u32;
            let mut count = 0u32;
            for sy in y0..y1 {
                let row = sy * w;
                for sx in x0..x1 {
                    sum += u32::from(pixels[row + sx]);
                    count += 1;
                }
            }
            out[py * out_size + px] = ((sum + count / 2) / count.max(1) * 255 / full).min(255) as u8;
        }
    }
    out
}

pub fn tip_mask_from_source(
    source: &SourceImage,
    cancelled: &dyn Fn() -> bool,
) -> Result<(u32, u32, Vec<u8>), String> {
    let interpretation = &source.interpretation;
    if interpretation.channels == SourceChannels::Cmyk {
        return Err(crate::paper::CMYK.into());
    }
    let src_w = source.extent[0];
    let src_h = source.extent[1];
    if src_w == 0 || src_h == 0 {
        return Err("Tip image has no pixels".into());
    }
    let channels = interpretation.channels.count();
    let has_alpha = matches!(interpretation.channels, SourceChannels::GrayAlpha | SourceChannels::Rgba);
    let depth = interpretation.depth;
    let max_dim = src_w.max(src_h);
    let side = max_dim.clamp(1, MAX_TIP_SIDE);
    let scale = f64::from(side) / f64::from(max_dim);
    let scaled_w = (f64::from(src_w) * scale).round().clamp(1.0, f64::from(side)) as usize;
    let scaled_h = (f64::from(src_h) * scale).round().clamp(1.0, f64::from(side)) as usize;
    let offset_x = (side as usize - scaled_w) / 2;
    let offset_y = (side as usize - scaled_h) / 2;

    let mut alpha_accum = vec![0.0_f64; (side as usize) * (side as usize)];
    let mut luma_accum = vec![0.0_f64; (side as usize) * (side as usize)];
    let mut counts = vec![0u32; (side as usize) * (side as usize)];
    let mut any_transparent = false;

    let mut rows = source.rows();
    let mut bytes = vec![0u8; source.row_bytes()];

    let sample_at = |bytes: &[u8], index: usize| -> f32 {
        match depth {
            SampleDepth::U8 => f32::from(bytes[index]) / 255.0,
            SampleDepth::U16 => {
                f32::from(u16::from_le_bytes([bytes[2 * index], bytes[2 * index + 1]])) / 65535.0
            }
            SampleDepth::F16 => crate::color::srgb_encode(
                half::f16::from_bits(u16::from_le_bytes([bytes[2 * index], bytes[2 * index + 1]]))
                    .to_f32()
                    .clamp(0.0, 1.0),
            ),
            SampleDepth::F32 => crate::color::srgb_encode(
                f32::from_le_bytes(bytes[4 * index..4 * index + 4].try_into().unwrap())
                    .clamp(0.0, 1.0),
            ),
        }
    };

    if src_w >= scaled_w as u32 && src_h >= scaled_h as u32 {
        for sy in 0..src_h {
            if sy % 32 == 0 && cancelled() {
                return Err("Tip import cancelled".into());
            }
            rows.read(sy, &mut bytes)?;
            let dy = offset_y + ((u64::from(sy) * scaled_h as u64) / u64::from(src_h)) as usize;
            let row_base = dy.min(side as usize - 1) * side as usize;
            for sx in 0..src_w {
                let at = sx as usize * channels;
                let (luma, alpha) = match channels {
                    1 => (sample_at(&bytes, at), 1.0),
                    2 => (sample_at(&bytes, at), sample_at(&bytes, at + 1)),
                    3 => (
                        0.2126 * sample_at(&bytes, at)
                            + 0.7152 * sample_at(&bytes, at + 1)
                            + 0.0722 * sample_at(&bytes, at + 2),
                        1.0,
                    ),
                    _ => (
                        0.2126 * sample_at(&bytes, at)
                            + 0.7152 * sample_at(&bytes, at + 1)
                            + 0.0722 * sample_at(&bytes, at + 2),
                        sample_at(&bytes, at + 3),
                    ),
                };
                if has_alpha && alpha < 0.995 {
                    any_transparent = true;
                }
                let dx = offset_x + ((u64::from(sx) * scaled_w as u64) / u64::from(src_w)) as usize;
                let dst = row_base + dx.min(side as usize - 1);
                alpha_accum[dst] += f64::from(alpha.clamp(0.0, 1.0));
                luma_accum[dst] += f64::from((1.0 - luma).clamp(0.0, 1.0));
                counts[dst] += 1;
            }
        }
    } else {
        let mut src_alpha = vec![1.0_f32; (src_w as usize) * (src_h as usize)];
        let mut src_ink = vec![0.0_f32; (src_w as usize) * (src_h as usize)];
        for sy in 0..src_h {
            if sy % 32 == 0 && cancelled() {
                return Err("Tip import cancelled".into());
            }
            rows.read(sy, &mut bytes)?;
            let row_base = sy as usize * src_w as usize;
            for sx in 0..src_w {
                let at = sx as usize * channels;
                let (luma, alpha) = match channels {
                    1 => (sample_at(&bytes, at), 1.0),
                    2 => (sample_at(&bytes, at), sample_at(&bytes, at + 1)),
                    3 => (
                        0.2126 * sample_at(&bytes, at)
                            + 0.7152 * sample_at(&bytes, at + 1)
                            + 0.0722 * sample_at(&bytes, at + 2),
                        1.0,
                    ),
                    _ => (
                        0.2126 * sample_at(&bytes, at)
                            + 0.7152 * sample_at(&bytes, at + 1)
                            + 0.0722 * sample_at(&bytes, at + 2),
                        sample_at(&bytes, at + 3),
                    ),
                };
                if has_alpha && alpha < 0.995 {
                    any_transparent = true;
                }
                src_alpha[row_base + sx as usize] = alpha.clamp(0.0, 1.0);
                src_ink[row_base + sx as usize] = (1.0 - luma).clamp(0.0, 1.0);
            }
        }
        for dy in 0..scaled_h {
            let fy = ((dy as f64 + 0.5) / scaled_h as f64 * f64::from(src_h) - 0.5)
                .clamp(0.0, f64::from(src_h - 1));
            let y0 = fy.floor() as usize;
            let y1 = (y0 + 1).min(src_h as usize - 1);
            let wy = fy - y0 as f64;
            let dst_row = (offset_y + dy) * side as usize;
            for dx in 0..scaled_w {
                let fx = ((dx as f64 + 0.5) / scaled_w as f64 * f64::from(src_w) - 0.5)
                    .clamp(0.0, f64::from(src_w - 1));
                let x0 = fx.floor() as usize;
                let x1 = (x0 + 1).min(src_w as usize - 1);
                let wx = fx - x0 as f64;
                let bilerp = |buf: &[f32]| -> f64 {
                    let v00 = f64::from(buf[y0 * src_w as usize + x0]);
                    let v10 = f64::from(buf[y0 * src_w as usize + x1]);
                    let v01 = f64::from(buf[y1 * src_w as usize + x0]);
                    let v11 = f64::from(buf[y1 * src_w as usize + x1]);
                    (v00 * (1.0 - wx) + v10 * wx) * (1.0 - wy)
                        + (v01 * (1.0 - wx) + v11 * wx) * wy
                };
                let dst = dst_row + offset_x + dx;
                alpha_accum[dst] = bilerp(&src_alpha);
                luma_accum[dst] = bilerp(&src_ink);
                counts[dst] = 1;
            }
        }
    }

    let use_alpha = has_alpha && any_transparent;
    let pixels = counts
        .into_iter()
        .enumerate()
        .map(|(i, count)| {
            if count == 0 {
                0
            } else {
                let sum = if use_alpha { alpha_accum[i] } else { luma_accum[i] };
                ((sum / f64::from(count)).clamp(0.0, 1.0) * 255.0).round() as u8
            }
        })
        .collect();
    Ok((side, side, pixels))
}

pub fn encode_tip_png(width: u32, height: u32, pixels: &[u8]) -> Result<Vec<u8>, String> {
    encode_tip_picture_png(PictureKind::Gray, width, height, pixels)
}

pub fn encode_tip_picture_png(kind: PictureKind, width: u32, height: u32, pixels: &[u8]) -> Result<Vec<u8>, String> {
    let max_side = if kind == PictureKind::Gray { MAX_STORED_TIP_SIDE } else { MAX_TIP_SIDE };
    encode_picture_png(kind, width, height, max_side, u64::from(max_side) * u64::from(max_side), pixels)
}

pub fn encode_strip_picture_png(kind: PictureKind, width: u32, height: u32, pixels: &[u8]) -> Result<Vec<u8>, String> {
    if kind == PictureKind::Gray {
        return Err("Colored strips must be gray-alpha or RGBA".into());
    }
    encode_picture_png(kind, width, height, crate::MAX_PAPER_IMAGE_EXTENT, MAX_COLOR_STRIP_TEXELS, pixels)
}

fn encode_picture_png(
    kind: PictureKind,
    width: u32,
    height: u32,
    max_side: u32,
    max_texels: u64,
    pixels: &[u8],
) -> Result<Vec<u8>, String> {
    let texels = u64::from(width).saturating_mul(u64::from(height));
    if width == 0 || height == 0 || width > max_side || height > max_side || texels > max_texels {
        return Err("Invalid tip mask dimensions".into());
    }
    let expected = (width as usize).saturating_mul(height as usize).saturating_mul(kind.channels());
    if pixels.len() != expected {
        return Err("Tip mask size mismatch".into());
    }
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, width, height);
        encoder.set_color(kind.png_color_type());
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
        writer.write_image_data(pixels).map_err(|e| e.to_string())?;
    }
    Ok(bytes)
}

pub(crate) struct PngLimits {
    pub allow_gray: bool,
    pub allow_color: bool,
    pub max_gray_side: u32,
    pub max_color_side: u32,
    pub max_texels: u64,
    pub bad_msg: &'static str,
}

pub fn decode_tip_png(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let pic = decode_picture_png(bytes, PngLimits {
        allow_gray: true, allow_color: false, max_gray_side: MAX_STORED_TIP_SIDE, max_color_side: 0,
        max_texels: u64::MAX, bad_msg: "Not a stored tip image",
    })?;
    Ok((pic.width, pic.height, pic.pixels))
}

pub fn decode_tip_picture_png(bytes: &[u8]) -> Result<TipPicture, String> {
    decode_picture_png(bytes, PngLimits {
        allow_gray: true, allow_color: true, max_gray_side: MAX_STORED_TIP_SIDE, max_color_side: MAX_TIP_SIDE,
        max_texels: u64::MAX, bad_msg: "Not a stored tip image",
    })
}

pub fn decode_strip_picture_png(bytes: &[u8]) -> Result<TipPicture, String> {
    decode_picture_png(bytes, PngLimits {
        allow_gray: false, allow_color: true, max_gray_side: 0, max_color_side: crate::MAX_PAPER_IMAGE_EXTENT,
        max_texels: MAX_COLOR_STRIP_TEXELS, bad_msg: "Not a stored tip image",
    })
}

pub(crate) fn decode_png_rows(
    bytes: &[u8],
    limits: PngLimits,
    mut on_row: impl FnMut(PictureKind, u32, u32, &[u8]) -> Result<(), String>,
) -> Result<(PictureKind, u32, u32, Option<png::PixelDimensions>), String> {
    let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let info = reader.info();
    let kind = match info.color_type {
        png::ColorType::Grayscale if limits.allow_gray => PictureKind::Gray,
        png::ColorType::GrayscaleAlpha if limits.allow_color => PictureKind::GrayAlpha,
        png::ColorType::Rgba if limits.allow_color => PictureKind::Rgba,
        _ => return Err(limits.bad_msg.into()),
    };
    let max_side = if kind == PictureKind::Gray { limits.max_gray_side } else { limits.max_color_side };
    let texels = u64::from(info.width).saturating_mul(u64::from(info.height));
    if info.bit_depth != png::BitDepth::Eight
        || info.width == 0
        || info.height == 0
        || info.width > max_side
        || info.height > max_side
        || texels > limits.max_texels
    {
        return Err(limits.bad_msg.into());
    }
    let (width, height, pixel_dims) = (info.width, info.height, info.pixel_dims);
    let row_bytes = (width as usize).saturating_mul(kind.channels());
    let mut rows = 0u32;
    while let Some(row) = reader.next_row().map_err(|e| e.to_string())? {
        if row.data().len() != row_bytes {
            return Err("Stored tip image is truncated".into());
        }
        on_row(kind, width, height, row.data())?;
        rows += 1;
    }
    if rows != height {
        return Err("Stored tip image is truncated".into());
    }
    Ok((kind, width, height, pixel_dims))
}

fn decode_picture_png(bytes: &[u8], limits: PngLimits) -> Result<TipPicture, String> {
    let mut pixels = Vec::new();
    let (kind, width, height, _) = decode_png_rows(
        bytes, limits,
        |kind, width, height, row| {
            if pixels.is_empty() {
                pixels.reserve((width as usize).saturating_mul(height as usize).saturating_mul(kind.channels()));
            }
            pixels.extend_from_slice(row);
            Ok(())
        },
    )?;
    Ok(TipPicture { kind, width, height, pixels })
}

pub fn alpha_plane(kind: PictureKind, width: u32, height: u32, pixels: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    let count = (width as usize).saturating_mul(height as usize);
    match kind {
        PictureKind::Gray => std::borrow::Cow::Borrowed(&pixels[..count.min(pixels.len())]),
        PictureKind::GrayAlpha => std::borrow::Cow::Owned(pixels.as_chunks::<2>().0.iter().take(count).map(|px| px[1]).collect()),
        PictureKind::Rgba => std::borrow::Cow::Owned(pixels.as_chunks::<4>().0.iter().take(count).map(|px| px[3]).collect()),
    }
}

pub fn tip_alpha_weighted_mean(kind: PictureKind, pixels: &[u8]) -> [f32; 3] {
    match kind {
        PictureKind::Gray => [0.0; 3],
        PictureKind::GrayAlpha => {
            let (mut sum_a, mut sum_g) = (0.0_f64, 0.0_f64);
            for px in pixels.as_chunks::<2>().0 {
                let a = f64::from(px[1]);
                if a > 0.0 {
                    sum_a += a;
                    sum_g += a * f64::from(px[0]) / 255.0;
                }
            }
            if sum_a > 0.0 { [(sum_g / sum_a) as f32, 0.0, 0.0] } else { [0.0; 3] }
        }
        PictureKind::Rgba => {
            let (mut sum_a, mut sum_rgb) = (0.0_f64, [0.0_f64; 3]);
            for px in pixels.as_chunks::<4>().0 {
                let a = f64::from(px[3]);
                if a > 0.0 {
                    sum_a += a;
                    for c in 0..3 {
                        sum_rgb[c] += a * f64::from(px[c]) / 255.0;
                    }
                }
            }
            if sum_a > 0.0 { sum_rgb.map(|v| (v / sum_a) as f32) } else { [0.0; 3] }
        }
    }
}

fn premul_u8(channel: u8, alpha: u8) -> u8 {
    let t = u32::from(channel) * u32::from(alpha) + 128;
    ((t + (t >> 8)) >> 8) as u8
}

fn halve_even_u8<const CH: usize>(src: &[u8], w: u32, h: u32) -> (u32, u32, Vec<u8>) {
    let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
    let mut down = vec![0u8; (nw * nh) as usize * CH];
    let (w_us, h_us, nw_us, nh_us) = (w as usize, h as usize, nw as usize, nh as usize);
    for y in 0..nh_us {
        let sy0 = (y * 2).min(h_us - 1);
        let sy1 = (sy0 + 1).min(h_us - 1);
        let r0 = &src[sy0 * w_us * CH..(sy0 + 1) * w_us * CH];
        let r1 = &src[sy1 * w_us * CH..(sy1 + 1) * w_us * CH];
        let dst_row = &mut down[y * nw_us * CH..(y + 1) * nw_us * CH];
        for x in 0..nw_us {
            let sx0 = (x * 2).min(w_us - 1) * CH;
            let sx1 = (x * 2 + 1).min(w_us - 1) * CH;
            let d = x * CH;
            for c in 0..CH {
                let sum = u32::from(r0[sx0 + c]) + u32::from(r0[sx1 + c])
                    + u32::from(r1[sx0 + c]) + u32::from(r1[sx1 + c]);
                dst_row[d + c] = ((sum + 2) >> 2) as u8;
            }
        }
    }
    (nw, nh, down)
}

fn resample_axis_weights_f32(src_len: usize, dst_len: usize) -> Vec<(usize, Vec<f32>)> {
    if src_len > dst_len {
        let scale = src_len as f32 / dst_len as f32;
        (0..dst_len).map(|d| {
            let (a, b) = (d as f32 * scale, (d + 1) as f32 * scale);
            let i0 = (a.floor() as usize).min(src_len - 1);
            let i1 = (b.ceil() as usize).clamp(i0 + 1, src_len);
            let inv = 1.0 / (b - a);
            let w = (i0..i1).map(|i| ((i as f32 + 1.0).min(b) - (i as f32).max(a)).max(0.0) * inv).collect();
            (i0, w)
        }).collect()
    } else {
        (0..dst_len).map(|d| {
            let f = ((d as f32 + 0.5) / dst_len as f32 * src_len as f32 - 0.5).clamp(0.0, (src_len - 1) as f32);
            let i0 = f.floor() as usize;
            let i1 = (i0 + 1).min(src_len - 1);
            let w1 = f - i0 as f32;
            if i0 == i1 { (i0, vec![1.0]) } else { (i0, vec![1.0 - w1, w1]) }
        }).collect()
    }
}

fn resample_u8<const CH: usize>(
    src: &[u8],
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
    area_down: bool,
) -> Vec<u8> {
    let dst_len = (dst_w as usize).saturating_mul(dst_h as usize).saturating_mul(CH);
    let src_len = (src_w as usize).saturating_mul(src_h as usize).saturating_mul(CH);
    if src_w == 0 || src_h == 0 || src.len() < src_len {
        return vec![0u8; dst_len];
    }
    if src_w == dst_w && src_h == dst_h && src.len() == dst_len {
        return src.to_vec();
    }
    if src_w == dst_w * 2 && src_h == dst_h * 2 {
        return halve_even_u8::<CH>(src, src_w, src_h).2;
    }
    let (sw, sh, dw, dh) = (src_w as usize, src_h as usize, dst_w as usize, dst_h as usize);
    if !area_down || (sw <= dw && sh <= dh) {
        let mut out = vec![0u8; dst_len];
        for y in 0..dh {
            let fy = ((y as f32 + 0.5) / dh as f32 * sh as f32 - 0.5).clamp(0.0, (sh - 1) as f32);
            let y0 = fy.floor() as usize;
            let y1 = (y0 + 1).min(sh - 1);
            let wy = fy - y0 as f32;
            for x in 0..dw {
                let fx = ((x as f32 + 0.5) / dw as f32 * sw as f32 - 0.5).clamp(0.0, (sw - 1) as f32);
                let x0 = fx.floor() as usize;
                let x1 = (x0 + 1).min(sw - 1);
                let wx = fx - x0 as f32;
                let d = (y * dw + x) * CH;
                let i00 = (y0 * sw + x0) * CH;
                let i10 = (y0 * sw + x1) * CH;
                let i01 = (y1 * sw + x0) * CH;
                let i11 = (y1 * sw + x1) * CH;
                for c in 0..CH {
                    let v00 = f32::from(src[i00 + c]);
                    let v10 = f32::from(src[i10 + c]);
                    let v01 = f32::from(src[i01 + c]);
                    let v11 = f32::from(src[i11 + c]);
                    let v = (v00 * (1.0 - wx) + v10 * wx) * (1.0 - wy)
                        + (v01 * (1.0 - wx) + v11 * wx) * wy;
                    out[d + c] = v.round().clamp(0.0, 255.0) as u8;
                }
            }
        }
        return out;
    }
    let wx = resample_axis_weights_f32(sw, dw);
    let wy = resample_axis_weights_f32(sh, dh);
    let mut mid = vec![0.0_f32; sh * dw * CH];
    for y in 0..sh {
        let srow = y * sw * CH;
        let mrow = y * dw * CH;
        for (dx, (x0, weights)) in wx.iter().enumerate() {
            let dst = mrow + dx * CH;
            for (k, &w) in weights.iter().enumerate() {
                let s = srow + (x0 + k) * CH;
                for c in 0..CH { mid[dst + c] += f32::from(src[s + c]) * w; }
            }
        }
    }
    let mut out = vec![0u8; dst_len];
    let mut row_acc = vec![0.0_f32; dw * CH];
    for (dy, (y0, weights)) in wy.iter().enumerate() {
        row_acc.fill(0.0);
        for (k, &w) in weights.iter().enumerate() {
            let mrow = (y0 + k) * dw * CH;
            for i in 0..dw * CH { row_acc[i] += mid[mrow + i] * w; }
        }
        let orow = dy * dw * CH;
        for i in 0..dw * CH {
            out[orow + i] = row_acc[i].round().clamp(0.0, 255.0) as u8;
        }
    }
    out
}

fn build_u8_mip_chain<const CH: usize>(
    base: std::borrow::Cow<'_, [u8]>,
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
    area_odd: bool,
) -> Vec<(u32, u32, Vec<u8>)> {
    let levels = 32 - dst_w.max(dst_h).max(1).leading_zeros();
    let expected = (dst_w as usize).saturating_mul(dst_h as usize).saturating_mul(CH);
    let mut cur = if src_w == dst_w && src_h == dst_h && base.len() == expected {
        base.into_owned()
    } else {
        resample_u8::<CH>(&base, src_w, src_h, dst_w, dst_h, area_odd)
    };
    let (mut cur_w, mut cur_h) = (dst_w, dst_h);
    let mut out = Vec::with_capacity(levels as usize);
    for mip in 0..levels {
        let next = if mip + 1 < levels {
            let (nw, nh) = ((cur_w / 2).max(1), (cur_h / 2).max(1));
            let down = if area_odd && ((cur_w > 1 && cur_w % 2 == 1) || (cur_h > 1 && cur_h % 2 == 1)) {
                resample_u8::<CH>(&cur, cur_w, cur_h, nw, nh, true)
            } else {
                halve_even_u8::<CH>(&cur, cur_w, cur_h).2
            };
            Some((nw, nh, down))
        } else {
            None
        };
        out.push((cur_w, cur_h, cur));
        let Some((nw, nh, down)) = next else { break };
        cur = down;
        cur_w = nw;
        cur_h = nh;
    }
    out
}

fn widen_mip_chain<const SRC: usize, const DST: usize>(
    mips: Vec<(u32, u32, Vec<u8>)>,
) -> Vec<(u32, u32, Vec<u8>)> {
    mips.into_iter()
        .map(|(w, h, bytes)| {
            let mut dst = vec![0u8; (w as usize) * (h as usize) * DST];
            for (d, s) in dst.as_chunks_mut::<DST>().0.iter_mut().zip(bytes.as_chunks::<SRC>().0) {
                d[..SRC].copy_from_slice(s);
            }
            (w, h, dst)
        })
        .collect()
}

fn premultiplied(kind: PictureKind, pixels: &[u8]) -> Vec<u8> {
    let mut out = vec![0u8; pixels.len()];
    match kind {
        PictureKind::Gray => out.copy_from_slice(pixels),
        PictureKind::GrayAlpha => for (dst, &[g, a]) in out.as_chunks_mut::<2>().0.iter_mut().zip(pixels.as_chunks::<2>().0) {
            if a > 0 { *dst = [a, premul_u8(g, a)]; }
        },
        PictureKind::Rgba => for (dst, &[r, g, b, a]) in out.as_chunks_mut::<4>().0.iter_mut().zip(pixels.as_chunks::<4>().0) {
            if a > 0 { *dst = [a, premul_u8(r, a), premul_u8(g, a), premul_u8(b, a)]; }
        },
    }
    out
}

fn unpremul_u8(channel: u8, alpha: u8) -> u8 {
    if alpha == 0 { 0 } else { ((u32::from(channel) * 255 + u32::from(alpha) / 2) / u32::from(alpha)).min(255) as u8 }
}

pub fn resample_picture(
    kind: PictureKind,
    src_w: u32,
    src_h: u32,
    src: &[u8],
    dst_w: u32,
    dst_h: u32,
) -> Vec<u8> {
    let ch = kind.channels();
    let src_len = (src_w as usize).saturating_mul(src_h as usize).saturating_mul(ch);
    let dst_len = (dst_w as usize).saturating_mul(dst_h as usize).saturating_mul(ch);
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 || src.len() < src_len {
        return vec![0u8; dst_len];
    }
    if src_w == dst_w && src_h == dst_h {
        return src[..dst_len].to_vec();
    }
    match kind {
        PictureKind::Gray => resample_u8::<1>(&src[..src_len], src_w, src_h, dst_w, dst_h, true),
        PictureKind::GrayAlpha => {
            let down = resample_u8::<2>(&premultiplied(kind, &src[..src_len]), src_w, src_h, dst_w, dst_h, true);
            let mut out = vec![0u8; dst_len];
            for (dst, &[a, pg]) in out.as_chunks_mut::<2>().0.iter_mut().zip(down.as_chunks::<2>().0) {
                if a > 0 { *dst = [unpremul_u8(pg, a), a]; }
            }
            out
        }
        PictureKind::Rgba => {
            let down = resample_u8::<4>(&premultiplied(kind, &src[..src_len]), src_w, src_h, dst_w, dst_h, true);
            let mut out = vec![0u8; dst_len];
            for (dst, &[a, pr, pg, pb]) in out.as_chunks_mut::<4>().0.iter_mut().zip(down.as_chunks::<4>().0) {
                if a > 0 { *dst = [unpremul_u8(pr, a), unpremul_u8(pg, a), unpremul_u8(pb, a), a]; }
            }
            out
        }
    }
}

pub fn build_tip_mip_chain(
    src_kind: PictureKind,
    src_w: u32,
    src_h: u32,
    src: &[u8],
    dst_kind: PictureKind,
    dst_w: u32,
    dst_h: u32,
) -> Vec<(u32, u32, Vec<u8>)> {
    let count = (src_w as usize).saturating_mul(src_h as usize);
    if dst_kind == PictureKind::Gray {
        let base = alpha_plane(src_kind, src_w, src_h, src);
        return build_u8_mip_chain::<1>(base, src_w, src_h, dst_w, dst_h, false);
    }
    match (src_kind, dst_kind) {
        (PictureKind::Gray, PictureKind::GrayAlpha) => {
            let base = alpha_plane(src_kind, src_w, src_h, src);
            widen_mip_chain::<1, 2>(build_u8_mip_chain::<1>(base, src_w, src_h, dst_w, dst_h, true))
        }
        (PictureKind::Gray, PictureKind::Rgba) => {
            let base = alpha_plane(src_kind, src_w, src_h, src);
            widen_mip_chain::<1, 4>(build_u8_mip_chain::<1>(base, src_w, src_h, dst_w, dst_h, true))
        }
        (PictureKind::GrayAlpha, PictureKind::GrayAlpha | PictureKind::Rgba) => {
            let mut base = premultiplied(PictureKind::GrayAlpha, &src[..src.len().min(count * 2)]);
            base.resize(count * 2, 0);
            let mips = build_u8_mip_chain::<2>(std::borrow::Cow::Owned(base), src_w, src_h, dst_w, dst_h, true);
            if dst_kind == PictureKind::Rgba { widen_mip_chain::<2, 4>(mips) } else { mips }
        }
        (PictureKind::Rgba, PictureKind::Rgba) => {
            let mut base = premultiplied(PictureKind::Rgba, &src[..src.len().min(count * 4)]);
            base.resize(count * 4, 0);
            build_u8_mip_chain::<4>(std::borrow::Cow::Owned(base), src_w, src_h, dst_w, dst_h, true)
        }
        (PictureKind::Rgba, PictureKind::GrayAlpha) => {
            let base = alpha_plane(src_kind, src_w, src_h, src);
            widen_mip_chain::<1, 2>(build_u8_mip_chain::<1>(base, src_w, src_h, dst_w, dst_h, true))
        }
        (_, PictureKind::Gray) => unreachable!(),
    }
}

fn procedural_mask(mut sample: impl FnMut(f32, f32) -> f32) -> Vec<u8> {
    let size = TIP_MASK_SIZE as usize;
    let mut pixels = Vec::with_capacity(size * size);
    for y in 0..size {
        for x in 0..size {
            let nx = (x as f32 + 0.5) / TIP_MASK_SIZE as f32;
            let ny = (y as f32 + 0.5) / TIP_MASK_SIZE as f32;
            pixels.push((sample(nx, ny).clamp(0.0, 1.0) * 255.0).round() as u8);
        }
    }
    pixels
}

fn lattice_noise(x: u32, y: u32, seed: u32) -> f32 {
    let mut value = x
        .wrapping_mul(0x9e37_79b9)
        .wrapping_add(y.wrapping_mul(0x85eb_ca6b))
        ^ seed;
    value ^= value >> 16;
    value = value.wrapping_mul(0x7feb_352d);
    value ^= value >> 15;
    value = value.wrapping_mul(0x846c_a68b);
    value ^= value >> 16;
    (value & 0x00ff_ffff) as f32 / 0x00ff_ffff_u32 as f32
}

fn periodic_value_noise(nx: f32, ny: f32, cells_x: u32, cells_y: u32, seed: u32) -> f32 {
    let grid_x = nx * cells_x as f32;
    let grid_y = ny * cells_y as f32;
    let x0 = grid_x.floor() as u32 % cells_x;
    let y0 = grid_y.floor() as u32 % cells_y;
    let x1 = (x0 + 1) % cells_x;
    let y1 = (y0 + 1) % cells_y;
    let fx = grid_x.fract();
    let fy = grid_y.fract();
    let sx = fx * fx * (3.0 - 2.0 * fx);
    let sy = fy * fy * (3.0 - 2.0 * fy);
    let top = lattice_noise(x0, y0, seed)
        + (lattice_noise(x1, y0, seed) - lattice_noise(x0, y0, seed)) * sx;
    let bottom = lattice_noise(x0, y1, seed)
        + (lattice_noise(x1, y1, seed) - lattice_noise(x0, y1, seed)) * sx;
    top + (bottom - top) * sy
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub fn procedural_watercolor_tip() -> Vec<u8> {
    procedural_mask(|x, y| {
        let cx = x * 2.0 - 1.0;
        let cy = y * 2.0 - 1.0;
        let radius = cx.hypot(cy);
        let angle = cy.atan2(cx);
        let boundary = 0.91
            + 0.032 * (angle * 5.0 + 0.7).sin()
            + 0.021 * (angle * 9.0 - 1.2).sin()
            + 0.013 * (angle * 17.0 + 2.1).sin();
        let silhouette = ((boundary - radius) / 0.045 + 0.5).clamp(0.0, 1.0);
        let coarse = periodic_value_noise(x, y, 5, 5, 0x63ab_7241);
        let broad = periodic_value_noise(x, y, 11, 9, 0xa714_2fd3);
        silhouette * (0.68 + 0.22 * coarse + 0.10 * broad)
    })
}

fn procedural_rough_blob() -> Vec<u8> {
    procedural_mask(|x, y| {
        let cx = x * 2.0 - 1.0;
        let cy = y * 2.0 - 1.0;
        let r = cx.hypot(cy);
        let a = cy.atan2(cx);
        let n1 = periodic_value_noise(x, y, 6, 6, 0x19a3_5b21);
        let n2 = periodic_value_noise(x, y, 16, 16, 0x73c9_2e41);
        let n3 = periodic_value_noise(x, y, 32, 32, 0xb14f_89a7);
        let boundary = 0.80
            + 0.075 * (a * 3.0 + 0.4).sin()
            + 0.048 * (a * 7.0 - 1.1).cos()
            + 0.028 * (a * 13.0 + 2.3).sin()
            + (n1 - 0.5) * 0.14
            + (n2 - 0.5) * 0.08;
        let edge = smoothstep(boundary + 0.04, boundary - 0.06, r);
        let interior = 0.72 + 0.20 * n2 + 0.08 * n3;
        edge * interior
    })
}

fn procedural_splatter() -> Vec<u8> {
    const DROPS: [(f32, f32, f32, f32, f32); 19] = [
        (0.00, 0.00, 0.34, 0.28, 0.30),
        (-0.14, 0.12, 0.22, 0.18, -0.50),
        (0.18, -0.10, 0.19, 0.15, 0.80),
        (-0.34, -0.22, 0.14, 0.10, 0.45),
        (0.42, 0.26, 0.13, 0.09, -0.60),
        (0.32, -0.44, 0.11, 0.08, 1.10),
        (-0.46, 0.34, 0.11, 0.08, -0.20),
        (0.08, 0.54, 0.10, 0.08, 0.15),
        (-0.18, -0.56, 0.09, 0.07, 0.90),
        (0.60, -0.06, 0.09, 0.06, -0.40),
        (-0.62, -0.04, 0.08, 0.06, 0.25),
        (0.50, 0.52, 0.07, 0.06, -0.90),
        (-0.54, -0.48, 0.07, 0.05, 0.70),
        (0.24, 0.72, 0.06, 0.05, 0.10),
        (-0.32, 0.68, 0.06, 0.04, -0.80),
        (0.74, -0.34, 0.06, 0.04, 0.35),
        (-0.72, 0.28, 0.05, 0.04, -0.55),
        (0.02, -0.78, 0.05, 0.04, 0.00),
        (0.76, 0.20, 0.05, 0.04, 0.60),
    ];
    procedural_mask(|x, y| {
        let cx = x * 2.0 - 1.0;
        let cy = y * 2.0 - 1.0;
        let grain = periodic_value_noise(x, y, 20, 20, 0x4e71_a3b5);
        let mut cov = 0.0_f32;
        for (dx, dy, rx, ry, rot) in DROPS {
            let (s, c) = rot.sin_cos();
            let px = cx - dx;
            let py = cy - dy;
            let lx = (px * c + py * s) / rx;
            let ly = (-px * s + py * c) / ry;
            let d = lx.hypot(ly) + (grain - 0.5) * 0.14;
            cov = cov.max(smoothstep(1.06, 0.84, d));
        }
        cov * smoothstep(0.99, 0.92, cx.hypot(cy))
    })
}

fn procedural_bristle_lines() -> Vec<u8> {
    const TUFTS: [(f32, f32, f32, f32); 9] = [
        (-0.66, 0.05, 0.58, 0.065),
        (-0.50, -0.04, 0.76, 0.072),
        (-0.34, 0.03, 0.86, 0.078),
        (-0.17, -0.02, 0.92, 0.080),
        (0.00, 0.01, 0.94, 0.082),
        (0.17, -0.03, 0.91, 0.078),
        (0.34, 0.02, 0.85, 0.076),
        (0.51, -0.02, 0.74, 0.070),
        (0.67, 0.04, 0.56, 0.062),
    ];
    procedural_mask(|x, y| {
        let cx = x * 2.0 - 1.0;
        let cy = y * 2.0 - 1.0;
        let wobble = (periodic_value_noise(x, y, 10, 14, 0x2c89_541d) - 0.5) * 0.05;
        let fine = periodic_value_noise(x, y, 28, 28, 0x91f2_63c7);
        let mut cov = 0.0_f32;
        for (ty, ox, half_len, half_thick) in TUFTS {
            let lx = (cx - ox) / half_len;
            let ly = (cy - ty + wobble) / half_thick;
            let d = (lx * lx + ly * ly).sqrt();
            let tip_taper = smoothstep(1.02, 0.72, d);
            cov = cov.max(tip_taper * (0.76 + 0.24 * fine));
        }
        cov * smoothstep(0.99, 0.91, cx.hypot(cy))
    })
}

fn procedural_narrow_ellipse() -> Vec<u8> {
    procedural_mask(|x, y| {
        let cx = x * 2.0 - 1.0;
        let cy = y * 2.0 - 1.0;
        let d = (cx / 0.94).hypot(cy / 0.28);
        smoothstep(1.02, 0.90, d)
    })
}

fn procedural_leaf() -> Vec<u8> {
    procedural_mask(|x, y| {
        let cx = x * 2.0 - 1.0;
        let cy = y * 2.0 - 1.0;
        let u = cx / 0.92;
        if u.abs() >= 1.02 {
            return 0.0;
        }
        let bend = 0.05 * (1.0 - u * u);
        let vy = cy - bend;
        let profile = (1.0 - u * u).max(0.0).powf(0.85) * 0.50 * (1.0 - 0.18 * u);
        let tooth = 1.0 + 0.045 * ((u * 14.0).sin());
        let width = (profile * tooth).max(0.001);
        let dist = vy.abs() / width;
        let body = smoothstep(1.03, 0.88, dist) * smoothstep(1.01, 0.92, u.abs());
        let vein = 1.0 - 0.14 * smoothstep(0.06, 0.0, vy.abs());
        let grain = 0.90 + 0.10 * periodic_value_noise(x, y, 16, 16, 0x55a1_9c33);
        body * vein * grain
    })
}

fn procedural_scattered_dots() -> Vec<u8> {
    const DOTS: [(f32, f32, f32, f32); 18] = [
        (0.00, 0.04, 0.14, 1.00),
        (-0.34, -0.20, 0.13, 0.95),
        (0.32, -0.26, 0.12, 0.92),
        (0.28, 0.30, 0.13, 0.96),
        (-0.30, 0.34, 0.11, 0.90),
        (0.02, -0.48, 0.11, 0.88),
        (-0.58, 0.06, 0.11, 0.86),
        (0.58, 0.02, 0.10, 0.88),
        (-0.04, 0.58, 0.10, 0.85),
        (-0.52, -0.46, 0.09, 0.80),
        (0.52, -0.48, 0.09, 0.82),
        (0.54, 0.48, 0.09, 0.80),
        (-0.50, 0.52, 0.08, 0.78),
        (0.16, -0.18, 0.08, 0.92),
        (-0.18, 0.12, 0.08, 0.90),
        (0.08, 0.34, 0.07, 0.84),
        (-0.74, -0.18, 0.07, 0.74),
        (0.74, 0.22, 0.07, 0.74),
    ];
    procedural_mask(|x, y| {
        let cx = x * 2.0 - 1.0;
        let cy = y * 2.0 - 1.0;
        let mut cov = 0.0_f32;
        for (dx, dy, r, weight) in DOTS {
            let d = (cx - dx).hypot(cy - dy) / r;
            cov = cov.max(smoothstep(1.06, 0.78, d) * weight);
        }
        cov * smoothstep(0.99, 0.92, cx.hypot(cy))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::source::{SourceBuilder, SourceInterpretation};

    #[test]
    fn builtin_tips_are_distinct_non_empty_and_previewable() {
        let mut hashes = std::collections::BTreeSet::new();
        for asset in BUILTIN_TIPS {
            let (w, h, pixels) = builtin_tip_pixels(asset).expect("built-in tip pixels");
            assert!(w == h && (TIP_MASK_SIZE..=MAX_TIP_SIDE).contains(&w), "{asset} is {w} by {h}");
            assert_eq!(pixels.len(), (w * h) as usize);
            let strongest = if [SUMI_04_TIP_ASSET, SUMI_05_TIP_ASSET].contains(asset) { 48 } else { 200 };
            assert!(pixels.iter().copied().max().unwrap_or(0) >= strongest, "{asset} has strong coverage");
            assert!(pixels.iter().copied().min().unwrap_or(255) == 0, "{asset} has transparent margin");
            let preview = builtin_tip_preview(asset).expect("built-in preview");
            assert_eq!(preview.len(), (TIP_PREVIEW_SIZE * TIP_PREVIEW_SIZE) as usize);
            assert!(preview.iter().copied().max().unwrap_or(0) >= 96, "{asset} is visible in the image picker");
            assert_eq!(preview, tip_preview_pixels(w, h, &pixels).as_slice(), "{asset} preview matches assets/brushes/tip_previews.gray");
            assert!(hashes.insert(tip_identity(w, h, &pixels)), "{asset} is distinct");
        }
        assert_eq!(BUILTIN_TIP_PREVIEWS.len(), BUILTIN_TIPS.len() * (TIP_PREVIEW_SIZE * TIP_PREVIEW_SIZE) as usize);
    }

    #[test]
    fn acrylic_round_tips_are_round_without_a_long_point() {
        for asset in [ACRYLIC_ROUND_R3V1_01_TIP_ASSET, ACRYLIC_ROUND_R3V1_02_TIP_ASSET, ACRYLIC_ROUND_R3V1_03_TIP_ASSET, ACRYLIC_ROUND_R3V1_04_TIP_ASSET] {
            let (w, h, pixels) = builtin_tip_pixels(asset).expect("built-in tip pixels");
            let span = |side: u32, painted: &dyn Fn(u32) -> bool| {
                let marks = (0..side).filter(|&i| painted(i)).collect::<Vec<_>>();
                (marks[marks.len() - 1] - marks[0] + 1) as f32
            };
            let at = |x: u32, y: u32| pixels[(y * w + x) as usize] > 0;
            let width = span(w, &|x| (0..h).any(|y| at(x, y)));
            let length = span(h, &|y| (0..w).any(|x| at(x, y)));
            assert!(length < 1.3 * width, "{asset} is {width} by {length}");
        }
    }

    #[test]
    fn builtin_stroke_textures_decode_as_distinct_gray_masks() {
        let mut hashes = std::collections::BTreeSet::new();
        for asset in builtin_stroke_textures() {
            assert!(is_builtin_stroke_texture(asset) && !is_builtin_tip(asset), "{asset}");
            let (w, h, pixels) = builtin_stroke_texture_pixels(asset).expect("stroke texture pixels");
            assert_eq!(pixels.len(), (w * h) as usize, "{asset}");
            assert!(hashes.insert(tip_identity(w, h, &pixels)), "{asset} is distinct");
            assert_eq!(builtin_stroke_texture_preview(asset), Some(&*middle_square_preview(w, h, &pixels)), "{asset} preview matches assets/brushes/texture_previews.gray");
        }
        assert_eq!(STROKE_TEXTURE_PREVIEWS.len(), STROKE_TEXTURES.len() * (TIP_PREVIEW_SIZE * TIP_PREVIEW_SIZE) as usize);
    }

    fn middle_square_preview(width: u32, height: u32, pixels: &[u8]) -> Vec<u8> {
        let [w, h, side] = [width, height, width.min(height)].map(|length| length as usize);
        let [left, top] = [(w - side) / 2, (h - side) / 2];
        let square: Vec<u8> = (top..top + side).flat_map(|y| &pixels[y * w + left..y * w + left + side]).copied().collect();
        tip_preview_pixels(side as u32, side as u32, &square)
    }

    #[test]
    fn source_conversion_uses_alpha_when_transparent_and_inverted_luma_when_opaque() {
        let rgba_interp = SourceInterpretation {
            channels: SourceChannels::Rgba,
            depth: SampleDepth::U8,
            profile: Default::default(),
            profile_assumed: false,
        };
        let mut rgba = SourceBuilder::new([16, 8], rgba_interp, 1 << 20).unwrap();
        for y in 0..8 {
            let row: Vec<u8> = (0..16)
                .flat_map(|x| if (4..12).contains(&x) && (2..6).contains(&y) { [255, 255, 255, 255] } else { [0, 0, 0, 0] })
                .collect();
            rgba.push_row(&row).unwrap();
        }
        let rgba_img = rgba.finish().unwrap();
        let (w, h, pixels) = tip_mask_from_source(&rgba_img, &|| false).unwrap();
        assert_eq!((w, h), (16, 16));
        assert_eq!(pixels[8 * 16 + 8], 255);
        assert_eq!(pixels[0], 0);

        let rgb_interp = SourceInterpretation {
            channels: SourceChannels::Rgb,
            depth: SampleDepth::U8,
            profile: Default::default(),
            profile_assumed: false,
        };
        let mut rgb = SourceBuilder::new([16, 16], rgb_interp, 1 << 20).unwrap();
        for y in 0..16 {
            let row: Vec<u8> = (0..16)
                .flat_map(|x| if (4..12).contains(&x) && (4..12).contains(&y) { [0, 0, 0] } else { [255, 255, 255] })
                .collect();
            rgb.push_row(&row).unwrap();
        }
        let rgb_img = rgb.finish().unwrap();
        let (w2, h2, pixels2) = tip_mask_from_source(&rgb_img, &|| false).unwrap();
        assert_eq!((w2, h2), (16, 16));
        assert_eq!(pixels2[8 * 16 + 8], 255);
        assert_eq!(pixels2[0], 0);

        let png = encode_tip_png(w2, h2, &pixels2).unwrap();
        let (dw, dh, decoded) = decode_tip_png(&png).unwrap();
        assert_eq!((dw, dh, decoded), (w2, h2, pixels2));
    }

    #[test]
    fn every_picture_has_its_file_and_an_installed_app_carries_them_all() {
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
        for asset in picture_files() {
            assert_eq!(std::fs::read(folder.join(picture_file(asset).unwrap())).unwrap(), *builtin_picture_png(asset).unwrap());
            assert!(!comes_later(asset));
        }
        assert!(picture_files().count() > 100);
    }

    #[test]
    fn embedded_pictures_are_statics_so_every_crate_shares_one_copy() {
        let copied = include_str!("tip_masks.rs").lines().map(str::trim_start).filter(|line| line.starts_with("const ") && line.contains("[u8]"));
        assert_eq!(copied.collect::<Vec<_>>(), Vec::<&str>::new());
    }

    #[test]
    fn colored_tip_and_strip_codecs_enforce_formats_sizes_identities_and_silhouettes() {
        let gray = vec![0u8, 64, 191, 255];
        let ga = vec![12u8, 0, 80, 64, 180, 191, 240, 255];
        let rgba = vec![
            10u8, 20, 30, 0,
            40, 50, 60, 64,
            70, 80, 90, 191,
            200, 150, 100, 255,
        ];
        let gray_pic = TipPicture { kind: PictureKind::Gray, width: 2, height: 2, pixels: gray.clone() };
        let ga_pic = TipPicture { kind: PictureKind::GrayAlpha, width: 2, height: 2, pixels: ga.clone() };
        let rgba_pic = TipPicture { kind: PictureKind::Rgba, width: 2, height: 2, pixels: rgba.clone() };

        assert_eq!(gray_pic.identity(), tip_identity(2, 2, &gray));
        assert_ne!(ga_pic.identity(), gray_pic.identity());
        assert_ne!(rgba_pic.identity(), gray_pic.identity());
        assert_ne!(rgba_pic.identity(), ga_pic.identity());

        let expected_preview = tip_preview_pixels(2, 2, &gray);
        assert_eq!(gray_pic.preview_pixels(), expected_preview);
        for pic in [&gray_pic, &ga_pic, &rgba_pic] {
            assert_eq!(pic.alpha_mask(), gray);
            assert_eq!(preview_kind(pic.preview_pixels().len()), Some(pic.kind));
            let png = encode_tip_picture_png(pic.kind, pic.width, pic.height, &pic.pixels).unwrap();
            assert_eq!(decode_tip_picture_png(&png).unwrap(), *pic);
        }

        let ga_png = encode_tip_picture_png(PictureKind::GrayAlpha, 2, 2, &ga).unwrap();
        let rgba_png = encode_tip_picture_png(PictureKind::Rgba, 2, 2, &rgba).unwrap();
        assert!(decode_tip_png(&ga_png).is_err());
        assert!(decode_tip_png(&rgba_png).is_err());

        let wide_gray = vec![200u8; 1024];
        let wide_gray_png = encode_tip_picture_png(PictureKind::Gray, 1024, 1, &wide_gray).unwrap();
        assert_eq!(decode_tip_picture_png(&wide_gray_png).unwrap().width, 1024);
        assert!(encode_tip_picture_png(PictureKind::Gray, 1025, 1, &[200u8; 1025]).is_err());
        assert!(encode_tip_picture_png(PictureKind::GrayAlpha, 513, 1, &vec![200u8; 513 * 2]).is_err());
        assert!(encode_tip_picture_png(PictureKind::Rgba, 513, 1, &vec![200u8; 513 * 4]).is_err());
        let max_ga = encode_tip_picture_png(PictureKind::GrayAlpha, 512, 1, &vec![128u8; 512 * 2]).unwrap();
        assert_eq!(decode_tip_picture_png(&max_ga).unwrap().width, 512);

        let strip_ga = encode_strip_picture_png(PictureKind::GrayAlpha, 4096, 2, &vec![180u8; 4096 * 2 * 2]).unwrap();
        assert_eq!(decode_strip_picture_png(&strip_ga).unwrap().width, 4096);
        assert!(decode_tip_picture_png(&strip_ga).is_err());
        let strip_rgba = encode_strip_picture_png(PictureKind::Rgba, 2048, 2, &vec![90u8; 2048 * 2 * 4]).unwrap();
        assert_eq!(decode_strip_picture_png(&strip_rgba).unwrap().kind, PictureKind::Rgba);
        assert!(encode_strip_picture_png(PictureKind::Gray, 8, 8, &[255u8; 64]).is_err());
        assert!(decode_strip_picture_png(&wide_gray_png).is_err());
        assert!(encode_strip_picture_png(PictureKind::GrayAlpha, 4097, 1, &vec![0u8; 4097 * 2]).is_err());
        assert!(encode_strip_picture_png(PictureKind::GrayAlpha, 4096, 1025, &vec![0u8; 4096 * 1025 * 2]).is_err());

        for kind in [PictureKind::Gray, PictureKind::GrayAlpha, PictureKind::Rgba] {
            for color in [None, Some(crate::PictureColor::SecondColor), Some(crate::PictureColor::Picture), Some(crate::PictureColor::Main)] {
                let expected = matches!(
                    (kind, color),
                    (PictureKind::Gray, None)
                        | (PictureKind::GrayAlpha, Some(crate::PictureColor::SecondColor | crate::PictureColor::Main))
                        | (PictureKind::Rgba, Some(crate::PictureColor::Picture | crate::PictureColor::Main))
                );
                assert_eq!(kind.matches_color(color), expected, "{kind:?} {color:?}");
            }
        }
    }

    #[test]
    fn premultiplied_tip_mips_avoid_dark_fringes_zero_unused_lanes_and_preserve_gray_bits() {
        let mut rgba = vec![0u8; 16 * 16 * 4];
        for y in 4..12 {
            for x in 4..12 {
                let i = (y * 16 + x) * 4;
                rgba[i..i + 4].copy_from_slice(&[255, 0, 0, 255]);
            }
        }
        let mips = build_tip_mip_chain(PictureKind::Rgba, 16, 16, &rgba, PictureKind::Rgba, 16, 16);
        assert_eq!(mips.len(), 5);
        for (level, (_, _, bytes)) in mips.iter().enumerate() {
            for &[a, r, g, b] in bytes.as_chunks::<4>().0 {
                if a == 0 {
                    assert_eq!([r, g, b], [0, 0, 0], "level {level} transparent pixel must be zero");
                } else {
                    assert_eq!(r, a, "level {level} saturated red beside transparent black lost purity");
                    assert_eq!([g, b], [0, 0], "level {level} leaked non-red channel");
                }
            }
        }
        let shrunk = build_tip_mip_chain(PictureKind::Rgba, 16, 16, &rgba, PictureKind::Rgba, 6, 6);
        for px in shrunk[0].2.as_chunks::<4>().0 {
            if px[0] > 0 {
                assert_eq!(px[1], px[0]);
                assert_eq!([px[2], px[3]], [0, 0]);
            }
        }
        assert_eq!(tip_alpha_weighted_mean(PictureKind::Rgba, &rgba), [1.0, 0.0, 0.0]);

        let ga = vec![200u8, 12, 255, 0, 100, 200, 50, 255];
        let ga_in_rgba = build_tip_mip_chain(PictureKind::GrayAlpha, 2, 2, &ga, PictureKind::Rgba, 2, 2);
        for px in ga_in_rgba[0].2.as_chunks::<4>().0 {
            assert_eq!([px[2], px[3]], [0, 0]);
            assert!(px[1] <= px[0]);
        }
        assert_eq!(&ga_in_rgba[0].2[4..8], &[0, 0, 0, 0]);

        let gray = vec![0u8, 63, 128, 255, 17, 99, 201, 240, 1, 2, 3, 4, 250, 251, 252, 253];
        let gray_mips = build_tip_mip_chain(PictureKind::Gray, 4, 4, &gray, PictureKind::Gray, 4, 4);
        assert_eq!(gray_mips[0].2, gray);
        let expected_mip1 = [
            ((63u32 + 17 + 99 + 2) >> 2) as u8,
            ((128u32 + 255 + 201 + 240 + 2) >> 2) as u8,
            ((1u32 + 2 + 250 + 251 + 2) >> 2) as u8,
            ((3u32 + 4 + 252 + 253 + 2) >> 2) as u8,
        ];
        assert_eq!(gray_mips[1].2, expected_mip1);
        let gray_in_rgba = build_tip_mip_chain(PictureKind::Gray, 4, 4, &gray, PictureKind::Rgba, 4, 4);
        for (i, &px) in gray_in_rgba[0].2.as_chunks::<4>().0.iter().enumerate() {
            assert_eq!(px, [gray[i], 0, 0, 0]);
        }
    }

    #[test]
    fn odd_sized_color_mips_preserve_last_row_and_column_down_to_one_by_one() {
        let mut right_col = vec![0u8; 9 * 9 * 4];
        for y in 0..9 {
            let i = (y * 9 + 8) * 4;
            right_col[i..i + 4].copy_from_slice(&[255, 0, 0, 255]);
        }
        let mips = build_tip_mip_chain(PictureKind::Rgba, 9, 9, &right_col, PictureKind::Rgba, 9, 9);
        assert_eq!(mips.len(), 4);
        assert_eq!((mips[1].0, mips[1].1), (4, 4));
        for y in 0..4 {
            let px = &mips[1].2[(y * 4 + 3) * 4..(y * 4 + 4) * 4];
            assert_eq!(px, &[113, 113, 0, 0], "4x4 right column row {y}");
        }
        assert_eq!((mips[3].0, mips[3].1), (1, 1));
        assert!(mips[3].2[0] > 0 && mips[3].2[1] == mips[3].2[0], "1x1 mip lost right edge: {:?}", mips[3].2);

        let mut bottom_row = vec![0u8; 9 * 9 * 4];
        for x in 0..9 {
            let i = (8 * 9 + x) * 4;
            bottom_row[i..i + 4].copy_from_slice(&[255, 0, 0, 255]);
        }
        let row_mips = build_tip_mip_chain(PictureKind::Rgba, 9, 9, &bottom_row, PictureKind::Rgba, 9, 9);
        assert_eq!((row_mips[1].0, row_mips[1].1), (4, 4));
        for x in 0..4 {
            let px = &row_mips[1].2[(3 * 4 + x) * 4..(3 * 4 + x + 1) * 4];
            assert_eq!(px, &[113, 113, 0, 0], "4x4 bottom row col {x}");
        }
        assert!(row_mips[3].2[0] > 0 && row_mips[3].2[1] == row_mips[3].2[0], "1x1 mip lost bottom edge: {:?}", row_mips[3].2);

        let mut ga_edge = vec![0u8; 9 * 9 * 2];
        for y in 0..9 {
            let i = (y * 9 + 8) * 2;
            ga_edge[i..i + 2].copy_from_slice(&[255, 255]);
        }
        let ga_mips = build_tip_mip_chain(PictureKind::GrayAlpha, 9, 9, &ga_edge, PictureKind::GrayAlpha, 9, 9);
        for y in 0..4 {
            let px = &ga_mips[1].2[(y * 4 + 3) * 2..(y * 4 + 4) * 2];
            assert_eq!(px, &[113, 113], "4x4 GrayAlpha right col row {y}");
        }
        assert!(ga_mips[3].2[0] > 0 && ga_mips[3].2[1] == ga_mips[3].2[0]);

        let mut gray_edge = vec![0u8; 9 * 9];
        for y in 0..9 {
            gray_edge[y * 9 + 8] = 255;
        }
        let gray_mips = build_tip_mip_chain(PictureKind::Gray, 9, 9, &gray_edge, PictureKind::Gray, 9, 9);
        assert_eq!(gray_mips[1].2, vec![0u8; 16]);
    }

    #[test]
    fn u8_color_mip_chain_matches_f64_reference_within_two_codes_on_every_level() {
        fn f64_axis(src_len: usize, dst_len: usize) -> Vec<(usize, Vec<f64>)> {
            if src_len > dst_len {
                let scale = src_len as f64 / dst_len as f64;
                (0..dst_len).map(|d| {
                    let (a, b) = (d as f64 * scale, (d + 1) as f64 * scale);
                    let i0 = (a.floor() as usize).min(src_len - 1);
                    let i1 = (b.ceil() as usize).clamp(i0 + 1, src_len);
                    let inv = 1.0 / (b - a);
                    (i0, (i0..i1).map(|i| ((i as f64 + 1.0).min(b) - (i as f64).max(a)).max(0.0) * inv).collect())
                }).collect()
            } else {
                (0..dst_len).map(|d| {
                    let f = ((d as f64 + 0.5) / dst_len as f64 * src_len as f64 - 0.5).clamp(0.0, (src_len - 1) as f64);
                    let i0 = f.floor() as usize;
                    let i1 = (i0 + 1).min(src_len - 1);
                    let w1 = f - i0 as f64;
                    if i0 == i1 { (i0, vec![1.0]) } else { (i0, vec![1.0 - w1, w1]) }
                }).collect()
            }
        }
        fn f64_resample(src: &[f64], sw: usize, sh: usize, dw: usize, dh: usize, ch: usize) -> Vec<f64> {
            if sw == dw && sh == dh { return src.to_vec(); }
            let (wx, wy) = (f64_axis(sw, dw), f64_axis(sh, dh));
            let mut mid = vec![0.0_f64; sh * dw * ch];
            for y in 0..sh {
                for (dx, (x0, ws)) in wx.iter().enumerate() {
                    for (k, &w) in ws.iter().enumerate() {
                        for c in 0..ch { mid[(y * dw + dx) * ch + c] += src[(y * sw + x0 + k) * ch + c] * w; }
                    }
                }
            }
            let mut out = vec![0.0_f64; dh * dw * ch];
            for (dy, (y0, ws)) in wy.iter().enumerate() {
                for (k, &w) in ws.iter().enumerate() {
                    for i in 0..dw * ch { out[dy * dw * ch + i] += mid[(y0 + k) * dw * ch + i] * w; }
                }
            }
            out
        }
        fn f64_ref_chain(kind: PictureKind, w: u32, h: u32, src: &[u8]) -> Vec<(u32, u32, Vec<u8>)> {
            let ch = kind.channels();
            let count = (w * h) as usize;
            let mut cur = vec![0.0_f64; count * ch];
            match kind {
                PictureKind::GrayAlpha => {
                    for (i, &[g, a]) in src.as_chunks::<2>().0.iter().enumerate() {
                        if a > 0 {
                            let af = f64::from(a) / 255.0;
                            cur[i * 2] = af;
                            cur[i * 2 + 1] = af * (f64::from(g) / 255.0);
                        }
                    }
                }
                PictureKind::Rgba => {
                    for (i, &[r, g, b, a]) in src.as_chunks::<4>().0.iter().enumerate() {
                        if a > 0 {
                            let af = f64::from(a) / 255.0;
                            cur[i * 4] = af;
                            cur[i * 4 + 1] = af * (f64::from(r) / 255.0);
                            cur[i * 4 + 2] = af * (f64::from(g) / 255.0);
                            cur[i * 4 + 3] = af * (f64::from(b) / 255.0);
                        }
                    }
                }
                PictureKind::Gray => unreachable!(),
            }
            let levels = 32 - w.max(h).max(1).leading_zeros();
            let (mut cw, mut ch_dim) = (w, h);
            let mut out = Vec::with_capacity(levels as usize);
            for mip in 0..levels {
                let mut bytes = Vec::with_capacity((cw * ch_dim) as usize * ch);
                for px in cur.chunks_exact(ch) {
                    let a = (px[0].clamp(0.0, 1.0) * 255.0).round() as u8;
                    bytes.push(a);
                    if a == 0 {
                        bytes.extend(std::iter::repeat_n(0u8, ch - 1));
                    } else {
                        for &v in &px[1..] {
                            bytes.push(((v.clamp(0.0, px[0]) * 255.0).round() as u8).min(a));
                        }
                    }
                }
                out.push((cw, ch_dim, bytes));
                if mip + 1 < levels {
                    let (nw, nh) = ((cw / 2).max(1), (ch_dim / 2).max(1));
                    cur = f64_resample(&cur, cw as usize, ch_dim as usize, nw as usize, nh as usize, ch);
                    cw = nw;
                    ch_dim = nh;
                }
            }
            out
        }

        let make_cases = |w: u32, h: u32| -> Vec<(&'static str, Vec<u8>, Vec<u8>)> {
            let mut soft_rgba = Vec::with_capacity((w * h * 4) as usize);
            let mut soft_ga = Vec::with_capacity((w * h * 2) as usize);
            let mut hard_rgba = Vec::with_capacity((w * h * 4) as usize);
            let mut hard_ga = Vec::with_capacity((w * h * 2) as usize);
            let mut low_rgba = Vec::with_capacity((w * h * 4) as usize);
            let mut low_ga = Vec::with_capacity((w * h * 2) as usize);
            for y in 0..h {
                for x in 0..w {
                    let dx = (x as f32 + 0.5) / w as f32 * 2.0 - 1.0;
                    let dy = (y as f32 + 0.5) / h as f32 * 2.0 - 1.0;
                    let d = dx.hypot(dy);
                    let a_soft = ((1.0 - d).clamp(0.0, 1.0) * 255.0).round() as u8;
                    let r = ((x * 255) / w.max(1)) as u8;
                    let g = ((y * 255) / h.max(1)) as u8;
                    let b = (((x + y) * 127) / (w + h).max(1)) as u8;
                    soft_rgba.extend_from_slice(&[r, g, b, a_soft]);
                    soft_ga.extend_from_slice(&[r, a_soft]);

                    let a_hard = if d < 0.72 { 255 } else { 0 };
                    hard_rgba.extend_from_slice(&[240, 40, 180, a_hard]);
                    hard_ga.extend_from_slice(&[210, a_hard]);

                    let a_low = (((x * 13 + y * 7) % 19) + 1) as u8;
                    low_rgba.extend_from_slice(&[255, 128, 32, a_low]);
                    low_ga.extend_from_slice(&[190, a_low]);
                }
            }
            vec![
                ("soft", soft_rgba, soft_ga),
                ("hard", hard_rgba, hard_ga),
                ("low_alpha", low_rgba, low_ga),
            ]
        };

        for (w, h) in [(64, 64), (27, 19)] {
            for (name, rgba, ga) in make_cases(w, h) {
                for (kind, src) in [(PictureKind::Rgba, &rgba), (PictureKind::GrayAlpha, &ga)] {
                    let actual = build_tip_mip_chain(kind, w, h, src, kind, w, h);
                    let expected = f64_ref_chain(kind, w, h, src);
                    assert_eq!(actual.len(), expected.len());
                    let ch = kind.channels();
                    for (lvl, ((aw, ah, ab), (ew, eh, eb))) in actual.iter().zip(expected.iter()).enumerate() {
                        assert_eq!((aw, ah), (ew, eh));
                        for px in ab.chunks_exact(ch) {
                            for &c in &px[1..] {
                                assert!(c <= px[0], "{name} {kind:?} {w}x{h} L{lvl}: color {c} > alpha {}", px[0]);
                            }
                        }
                        let max_diff = ab.iter().zip(eb.iter()).map(|(&a, &b)| a.abs_diff(b)).max().unwrap_or(0);
                        assert!(max_diff <= 2, "{name} {kind:?} {w}x{h} L{lvl}: max_diff {max_diff} > 2");
                    }
                }
            }
        }
    }

    #[test]
    fn resample_picture_keeps_premultiplied_edges_clean_for_color_and_gray_alpha() {
        let rgba = [
            255u8, 0, 0, 255, 0, 0, 0, 0,
            255, 0, 0, 255, 0, 0, 0, 0,
        ];
        let down_rgba = resample_picture(PictureKind::Rgba, 2, 2, &rgba, 1, 1);
        assert_eq!(down_rgba, [255, 0, 0, 128]);
        assert_eq!(resample_picture(PictureKind::Rgba, 2, 2, &rgba, 2, 2), rgba);

        let ga = [
            200u8, 255, 0, 0,
            200, 255, 0, 0,
        ];
        let down_ga = resample_picture(PictureKind::GrayAlpha, 2, 2, &ga, 1, 1);
        assert_eq!(down_ga[1], 128);
        assert!(down_ga[0].abs_diff(200) <= 1, "got {down_ga:?}");
        assert_eq!(resample_picture(PictureKind::GrayAlpha, 2, 2, &ga, 2, 2), ga);
    }

    #[test]
    fn typed_tip_preview_pixels_keep_gray_mask_and_resample_color_kinds() {
        let gray = TipPicture { kind: PictureKind::Gray, width: 16, height: 16, pixels: vec![64u8; 256] };
        let gp = gray.preview_pixels();
        assert_eq!(preview_kind(gp.len()), Some(PictureKind::Gray));
        assert_eq!(gp, tip_preview_pixels(16, 16, &gray.pixels));

        let ga = TipPicture { kind: PictureKind::GrayAlpha, width: 16, height: 16, pixels: [180u8, 220].repeat(256) };
        let gap = ga.preview_pixels();
        assert_eq!(preview_kind(gap.len()), Some(PictureKind::GrayAlpha));
        assert!(gap.as_chunks::<2>().0.iter().all(|px| *px == [180, 220]));

        let rgba = TipPicture {
            kind: PictureKind::Rgba,
            width: 128,
            height: 128,
            pixels: (0..128 * 128).flat_map(|i| if (i % 128) < 64 { [255u8, 0, 0, 255] } else { [0, 0, 0, 0] }).collect(),
        };
        let rp = rgba.preview_pixels();
        assert_eq!(preview_kind(rp.len()), Some(PictureKind::Rgba));
        assert!(rp.as_chunks::<4>().0.iter().filter(|px| px[3] > 0).all(|px| px[..3] == [255, 0, 0]));
        assert_eq!(preview_kind(123), None);
    }

    #[test]
    #[ignore = "writes assets/brushes/tip_previews.gray and texture_previews.gray"]
    fn write_builtin_previews() {
        let tips = BUILTIN_TIPS.iter().flat_map(|asset| {
            let (w, h, pixels) = builtin_tip_pixels(asset).expect("built-in pixels");
            tip_preview_pixels(w, h, &pixels)
        }).collect::<Vec<_>>();
        let textures = builtin_stroke_textures().flat_map(|asset| {
            let (w, h, pixels) = builtin_stroke_texture_pixels(asset).expect("stroke texture pixels");
            middle_square_preview(w, h, &pixels)
        }).collect::<Vec<_>>();
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/brushes");
        std::fs::write(folder.join("tip_previews.gray"), tips).unwrap();
        std::fs::write(folder.join("texture_previews.gray"), textures).unwrap();
    }
}

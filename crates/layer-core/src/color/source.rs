//! Lossless tiled source samples. A decoded full photograph need not coexist
//! with its GPU paint, save snapshot and export. Integer16 bytes are little endian.
use super::{AlphaAssociation, ColorProfile, SampleDepth, PixelDescriptor, TransferEncoding};
use crate::raster::{TILE_SIZE, TileBlob};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::Arc};

pub const MAX_PROFILE_BYTES: usize = 16 * 1024 * 1024;

/// Count actual shared ownership, including sources held only by undo. Equal
/// digests in independently allocated sources still occupy separate memory.
#[derive(Default)]
pub(crate) struct SourceAccounting {
    images:std::collections::HashSet<usize>,
    sources: std::collections::HashSet<usize>,
    tiles: std::collections::HashSet<u64>,
    profiles: std::collections::HashSet<usize>,
    resident:bool,
    buffers:std::collections::HashSet<usize>,
}
impl SourceAccounting {
    pub(crate) fn charge_image(&mut self,image:&crate::Image)->usize {
        self.charge(image.storage()).saturating_add(if self.images.insert(image.owner_identity()) {image.owner_metadata_bytes()}else {0})
    }
    pub(crate) fn charge(&mut self, source: &Arc<SourceImage>) -> usize { self.charge_ref(source) }
    fn charge_ref(&mut self, source: &SourceImage) -> usize {
        if !self.sources.insert(std::ptr::from_ref(source) as usize) {
            return 0;
        }
        let mut bytes = source_index_bytes(source.tiles.len());
        for tile in source.tiles.values() {
            if self.tiles.insert(tile.owner_identity()) {
                let size=if self.resident {let (owner,size)=tile.compressed.resident_owner();if self.buffers.insert(owner) {size}else {0}}else {tile.compressed_len()};
                bytes = bytes.saturating_add(size);
            }
        }
        bytes = bytes.saturating_add(self.charge_profile(&source.interpretation.profile));
        bytes
    }
    pub(crate) fn charge_profile(&mut self,profile:&ColorProfile)->usize {
        match profile {ColorProfile::Icc(bytes) if self.profiles.insert(bytes.as_ptr() as usize)=>bytes.len(),_=>0}
    }
}

pub fn source_index_bytes(tile_count: usize) -> usize {
    std::mem::size_of::<SourceImage>().saturating_add(tile_count.saturating_mul(96))
}
pub fn retained_source_bytes<'a>(sources: impl IntoIterator<Item=&'a SourceImage>) -> usize {
    let mut accounting=SourceAccounting::default();
    sources.into_iter().fold(0usize,|bytes,source|bytes.saturating_add(accounting.charge_ref(source)))
}
pub fn resident_source_bytes<'a>(sources:impl IntoIterator<Item=&'a SourceImage>)->usize {
    let mut accounting=SourceAccounting {resident:true,..Default::default()};
    sources.into_iter().fold(0usize,|bytes,source|bytes.saturating_add(accounting.charge_ref(source)))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SourceChannels {
    Gray,
    GrayAlpha,
    Rgb,
    Rgba,
    Cmyk,
}
impl SourceChannels {
    pub fn count(self) -> usize {
        match self {
            Self::Gray => 1,
            Self::GrayAlpha => 2,
            Self::Rgb => 3,
            Self::Rgba | Self::Cmyk => 4,
        }
    }
    pub fn has_alpha(self) -> bool {
        matches!(self, Self::GrayAlpha | Self::Rgba)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceInterpretation<P = ColorProfile> {
    pub channels: SourceChannels,
    pub depth: SampleDepth,
    pub profile: P,
    pub profile_assumed: bool,
}
impl<P> SourceInterpretation<P> {
    pub fn with_profile<Q>(self, profile: Q) -> SourceInterpretation<Q> {
        SourceInterpretation { channels: self.channels, depth: self.depth,
            profile, profile_assumed: self.profile_assumed }
    }
}
impl SourceInterpretation {
    pub fn descriptor(&self) -> PixelDescriptor {
        PixelDescriptor {
            channels: self.channels.count() as u8,
            bits_per_channel: self.depth.bits(),
            sample: if self.depth.is_float() { super::SampleType::Float } else { super::SampleType::Unsigned },
            encoding: if self.depth.is_float() { TransferEncoding::Linear } else { TransferEncoding::Profile },
            alpha: if self.channels.has_alpha() {
                AlphaAssociation::Straight
            } else {
                AlphaAssociation::None
            },
        }
    }
    pub fn pixel_bytes(&self) -> usize {
        self.channels.count() * self.depth.bytes()
    }
}

#[derive(Clone, Debug)]
pub struct SourceImage {
    pub extent: [u32; 2],
    pub resolution: Option<crate::ImageResolution>,
    pub interpretation: SourceInterpretation,
    pub tiles: BTreeMap<[u32; 2], Arc<TileBlob>>,
}
impl PartialEq for SourceImage {
    fn eq(&self, other: &Self) -> bool {
        self.extent == other.extent
            && self.resolution == other.resolution
            && self.interpretation.channels == other.interpretation.channels
            && self.interpretation.depth == other.interpretation.depth
            && self.interpretation.profile_assumed == other.interpretation.profile_assumed
            && match (&self.interpretation.profile, &other.interpretation.profile) {
                (ColorProfile::Builtin(a), ColorProfile::Builtin(b)) => a == b,
                (ColorProfile::Icc(a), ColorProfile::Icc(b)) => a.id() == b.id(),
                _ => false,
            }
            && self.tiles.len() == other.tiles.len()
            && self.tiles.iter().zip(&other.tiles).all(|((a, x), (b, y))| {
                a == b && x.descriptor == y.descriptor && x.resource_id() == y.resource_id()
            })
    }
}
impl Eq for SourceImage {}
impl SourceImage {
    pub fn resident_bytes(&self) -> usize {
        self.tiles.values().map(|t| t.resident_bytes()).sum()
    }
    pub fn row_bytes(&self) -> usize {
        self.extent[0] as usize * self.interpretation.pixel_bytes()
    }
    pub fn rows(&self) -> SourceRows<'_> {
        SourceRows {
            source: self,
            band: u32::MAX,
            tiles: Vec::new(),
        }
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.interpretation.depth.is_float() && (!matches!(self.interpretation.profile, ColorProfile::Builtin(_)) || !matches!(self.interpretation.channels, SourceChannels::Rgb | SourceChannels::Rgba)) {
            return Err("HDR sources require explicit linear RGB primaries".into());
        }
        if let Some(resolution) = self.resolution { resolution.validate()?; }
        let [w, h] = self.extent;
        if w == 0 || h == 0 || w > crate::MAX_EXTENT || h > crate::MAX_EXTENT {
            return Err("Unsupported source dimensions".into());
        }
        if let ColorProfile::Icc(bytes) = &self.interpretation.profile
            && (bytes.is_empty() || bytes.len() > MAX_PROFILE_BYTES)
        {
            return Err("Invalid source profile size".into());
        }
        let columns = w.div_ceil(TILE_SIZE);
        let rows = h.div_ceil(TILE_SIZE);
        if self.tiles.len() != columns as usize * rows as usize {
            return Err("Incomplete source tiles".into());
        }
        for (&[x, y], tile) in &self.tiles {
            if x >= columns || y >= rows || tile.descriptor != self.interpretation.descriptor() {
                return Err("Invalid source tile layout".into());
            }
        }
        Ok(())
    }
}

/// At most one 256-row band is decoded. Color conversions and encoders consume
/// sequential rows through this cache, without decoding each tile 256 times.
pub struct SourceRows<'a> {
    source: &'a SourceImage,
    band: u32,
    tiles: Vec<Vec<u8>>,
}
pub type TileRead=for<'a> fn(&'a TileBlob)->crate::package::store_io::FileFuture<'a,Vec<u8>>;
impl SourceRows<'_> {
    pub fn read(&mut self,y:u32,output:&mut [u8])->Result<(),String> {crate::package::archive::ready(self.read_using(y,output,TileBlob::decode_ready_on_worker))}
    pub async fn read_async(&mut self,y:u32,output:&mut [u8])->Result<(),String> {self.read_using(y,output,TileBlob::decode_async_on_worker).await}
    pub async fn read_using(&mut self, y: u32, output: &mut [u8],decode:TileRead) -> Result<(), String> {
        if y >= self.source.extent[1] || output.len() != self.source.row_bytes() {
            return Err("Invalid source row".into());
        }
        let band = y / TILE_SIZE;
        let bpp = self.source.interpretation.pixel_bytes();
        if self.band != band {
            self.band = u32::MAX;
            self.tiles.clear();
            for x in 0..self.source.extent[0].div_ceil(TILE_SIZE) {
                let tile = self
                    .source
                    .tiles
                    .get(&[x, band])
                    .ok_or("Missing source tile")?;
                if tile.descriptor != self.source.interpretation.descriptor() {
                    return Err("Invalid source tile format".into());
                }
                let decoded=decode(tile).await?;
                self.tiles.push(decoded);
            }
            self.band = band;
        }
        let tile_row = (y % TILE_SIZE) as usize * TILE_SIZE as usize * bpp;
        for (pixels, tile) in output.chunks_mut(TILE_SIZE as usize * bpp).zip(&self.tiles) {
            pixels.copy_from_slice(&tile[tile_row..tile_row + pixels.len()]);
        }
        Ok(())
    }
}

/// Straight 8-bit RGBA codes in the default profile, one `pixel(x, y)` per sample.
#[cfg(any(test, feature = "test-support"))]
pub fn rgba8_source(extent: [u32; 2], pixel: impl Fn(u32, u32) -> [u8; 4]) -> Arc<SourceImage> {
    let mut builder = SourceBuilder::new(
        extent,
        SourceInterpretation {
            channels: SourceChannels::Rgba,
            depth: SampleDepth::U8,
            profile: Default::default(),
            profile_assumed: false,
        },
        crate::ProjectLimits::default().asset_bytes as usize,
    )
    .unwrap();
    for y in 0..extent[1] {
        let row: Vec<u8> = (0..extent[0]).flat_map(|x| pixel(x, y)).collect();
        builder.push_row(&row).unwrap();
    }
    Arc::new(builder.finish().unwrap())
}

/// Source decoding accumulates one row band and compresses it before continuing.
/// `max_bytes` limits final compressed ownership; packing is one 256-row band
/// plus one tile (256.5 MiB at the 131072×RGBA16 limit).
pub struct SourceBuilder {
    image: SourceImage,
    next_y: u32,
    band: Vec<u8>,
    retained_bytes: usize,
    max_bytes: usize,
}
impl SourceBuilder {
    pub fn new(
        extent: [u32; 2],
        interpretation: SourceInterpretation,
        max_bytes: usize,
    ) -> Result<Self, String> {
        if extent.contains(&0) || extent.iter().any(|v| *v > crate::MAX_EXTENT) {
            return Err("Unsupported source dimensions".into());
        }
        let row = extent[0] as usize * interpretation.pixel_bytes();
        let mut band = Vec::new();
        band.try_reserve_exact(row * TILE_SIZE as usize)
            .map_err(|_| "Source row-band allocation failed")?;
        Ok(Self {
            image: SourceImage {
                resolution: None,
                extent,
                interpretation,
                tiles: BTreeMap::new(),
            },
            next_y: 0,
            band,
            retained_bytes: 0,
            max_bytes,
        })
    }
    pub fn push_row(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.push_row_with(bytes, |_| Ok(()))
    }
    pub fn push_row_with(
        &mut self,
        bytes: &[u8],
        mut reserve_retained: impl FnMut(usize) -> Result<(), String>,
    ) -> Result<(), String> {
        if self.next_y >= self.image.extent[1] || bytes.len() != self.image.row_bytes() {
            return Err("Invalid decoded source row".into());
        }
        self.band.extend_from_slice(bytes);
        self.next_y += 1;
        if self.next_y.is_multiple_of(TILE_SIZE) || self.next_y == self.image.extent[1] {
            self.flush_with(&mut reserve_retained)?;
        }
        Ok(())
    }
    fn flush_with(
        &mut self,
        reserve_retained: &mut impl FnMut(usize) -> Result<(), String>,
    ) -> Result<(), String> {
        let bpp = self.image.interpretation.pixel_bytes();
        let descriptor = self.image.interpretation.descriptor();
        let max_tile = TileBlob::max_compressed_len(descriptor).ok_or("Unsupported raster pixels")?;
        let mut tile = vec![0; TILE_SIZE as usize * TILE_SIZE as usize * bpp];
        for x in 0..self.image.extent[0].div_ceil(TILE_SIZE) {
            reserve_retained(self.retained_bytes.saturating_add(max_tile))?;
            tile.fill(0);
            let offset = x as usize * TILE_SIZE as usize * bpp;
            let width = (self.image.row_bytes() - offset).min(TILE_SIZE as usize * bpp);
            for (row, source) in self.band.chunks_exact(self.image.row_bytes()).enumerate() {
                let start = row * TILE_SIZE as usize * bpp;
                tile[start..start + width].copy_from_slice(&source[offset..offset + width]);
            }
            let blob = TileBlob::encode(descriptor, &tile)?;
            self.retained_bytes += blob.resident_bytes();
            if self.retained_bytes > self.max_bytes {
                return Err("Decoded source exceeds the memory budget".into());
            }
            reserve_retained(self.retained_bytes)?;
            self.image
                .tiles
                .insert([x, (self.next_y - 1) / TILE_SIZE], Arc::new(blob));
        }
        self.band.clear();
        Ok(())
    }
    pub fn finish(self) -> Result<SourceImage, String> {
        if self.next_y != self.image.extent[1] {
            return Err("Source decoding is incomplete".into());
        }
        self.image.validate()?;
        Ok(self.image)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn source_accounting_tracks_allocations_instead_of_equal_samples() {
        let interpretation = SourceInterpretation {
            channels: SourceChannels::Rgba,
            depth: SampleDepth::U16,
            profile: ColorProfile::Icc(vec![17; 512].into()),
            profile_assumed: false,
        };
        let mut builder = SourceBuilder::new([1, 1], interpretation, 1024 * 1024).unwrap();
        builder.push_row(&[0; 8]).unwrap();
        let source = Arc::new(builder.finish().unwrap());
        let mut accounting = SourceAccounting::default();
        let total = accounting.charge(&source);
        assert!(total > source.resident_bytes() + 512);
        assert_eq!(accounting.charge(&source.clone()), 0);
        let shared_tiles = Arc::new((*source).clone());
        let index_bytes = accounting.charge(&shared_tiles);
        assert!(index_bytes > 0 && index_bytes < total);
        let mut aliases=(*source).clone();
        for tile in aliases.tiles.values_mut() {*tile=Arc::new(tile.alias(crate::PortableId::random()));}
        let aliases=Arc::new(aliases);assert_eq!(accounting.charge(&aliases),index_bytes);
        let mut separate = (*source).clone();
        for tile in separate.tiles.values_mut() {
            *tile = Arc::new(
                TileBlob::encode(tile.descriptor, &tile.decode_on_worker().unwrap()).unwrap(),
            );
        }
        assert_ne!(separate, *source, "independent resources have distinct identity");
        for (coordinate, original) in &source.tiles {
            assert_eq!(separate.tiles[coordinate].decode_on_worker().unwrap(), original.decode_on_worker().unwrap());
        }
        assert_eq!(
            accounting.charge(&Arc::new(separate)),
            index_bytes + source.resident_bytes()
        );
    }
    #[test]
    fn source_identity_equality_does_not_read_parked_samples() {
        use crate::raster_storage::{RetainedTiles, tests::Store};
        let source = rgba8_source([1, 1], |_, _| [13, 29, 71, 255]);
        let mut restored = (*source).clone();
        for blob in restored.tiles.values_mut() {
            *blob = Arc::new(TileBlob::from_package(blob.resource_id(), blob.descriptor, blob.compressed_on_worker().map(|range| range.into_arc()).unwrap()).unwrap());
        }
        let retained = RetainedTiles { sources: source.tiles.values().cloned().collect(), ..Default::default() };
        let store = Store::new(&retained);
        std::fs::OpenOptions::new().write(true).open(store.pack()).unwrap().set_len(0).unwrap();
        assert_eq!(*source, restored);
        source.validate().unwrap();
        assert_eq!(source.resident_bytes(), 0);
        assert!(source.tiles.values().next().unwrap().decode_on_worker().is_err());
    }

    #[test]
    fn source_bands_preserve_integer16_hidden_rgb_and_partial_tiles() {
        let interpretation = SourceInterpretation {
            channels: SourceChannels::Rgba,
            depth: SampleDepth::U16,
            profile: ColorProfile::default(),
            profile_assumed: false,
        };
        let mut builder = SourceBuilder::new([513, 259], interpretation, 16 * 1024 * 1024).unwrap();
        let row = |y: u32| {
            (0..513)
                .flat_map(|x: u32| {
                    [x.wrapping_mul(617) as u16, y as u16, (x ^ y) as u16, 0]
                        .into_iter()
                        .flat_map(u16::to_le_bytes)
                })
                .collect::<Vec<_>>()
        };
        for y in 0..259 {
            builder.push_row(&row(y)).unwrap();
        }
        let image = builder.finish().unwrap();
        let clone = image.clone();
        assert!(Arc::ptr_eq(
            image.tiles.values().next().unwrap(),
            clone.tiles.values().next().unwrap()
        ));
        let mut rows = image.rows();
        let mut decoded = vec![0; image.row_bytes()];
        for y in (0..259).rev() {
            rows.read(y, &mut decoded).unwrap();
            assert_eq!(decoded, row(y));
        }
    }
}

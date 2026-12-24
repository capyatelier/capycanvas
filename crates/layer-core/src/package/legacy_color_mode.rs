use super::{
    resources::{ResourceReader, reference_id},
    values::{self, DecodeError, DecodeResult},
};
use crate::{
    PortableId,
    color::{ColorReduction, DocumentColor, PixelDescriptor, TwoTone},
    raster::{RasterTile, TileBlob},
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::Arc;

pub(super) fn reduction(paint: &Value) -> DecodeResult<Option<ColorReduction>> {
    let Some(mode) = paint["data"].get("color_mode") else { return Ok(None) };
    Ok(match values::string(mode)? {
        "full_color" => None,
        "grayscale" => Some(ColorReduction::Grayscale),
        "two_tone" => Some(ColorReduction::TwoTone(TwoTone::default())),
        name => return Err(DecodeError::Unsupported(format!("Unknown paint color mode {name}"))),
    })
}

pub(super) fn has_gray_tiles<'a>(objects: impl IntoIterator<Item = &'a Value>) -> bool {
    objects.into_iter().any(|object| object["type"] == "capy.paint-source/2" && matches!(reduction(object), Ok(Some(_))))
}
pub(super) fn is_gray_tile(resource: &Value) -> bool {
    resource["type"] == "capy.raster-tile/1" && resource["data"]["channels"] == "gray_alpha"
}

impl ResourceReader<'_> {
    pub(super) fn expanded_gray_tile(&mut self, reference: &Value, color: DocumentColor) -> DecodeResult<RasterTile> {
        let source = reference_id(reference)?;
        let digest = Sha256::digest(format!("capy.expanded-gray-tile/{source}"));
        let id = PortableId::from_bytes(std::array::from_fn(|index| digest[index]));
        if let Some(tile) = self.rasters.get(&id) { return Ok(tile.clone()); }
        let gray = self.tile(reference)?;
        let descriptor = color.paint_descriptor();
        if gray.descriptor != (PixelDescriptor { channels: 2, ..descriptor }) {
            return Err("Raster plane has the wrong pixel representation".into());
        }
        let samples = gray.decode_bytes_on_worker(&self.stored_tile(source, gray.descriptor)?)?;
        let step = color.depth.bytes();
        let mut expanded = Vec::with_capacity(samples.len() * 2);
        for pixel in samples.chunks_exact(2 * step) {
            let (gray, alpha) = pixel.split_at(step);
            for channel in [gray, gray, gray, alpha] { expanded.extend_from_slice(channel); }
        }
        let blob = TileBlob::encode(descriptor, &expanded)?.alias(id);
        self.charge(blob.compressed_len() as u64)?;
        self.decoded += blob.compressed_len() as u64;
        let tile = RasterTile::backed_shared(Arc::new(blob));
        self.rasters.insert(id, tile.clone());
        Ok(tile)
    }
}

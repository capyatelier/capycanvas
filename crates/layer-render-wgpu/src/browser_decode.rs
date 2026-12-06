use crate::PreparedImagePixels;
use layer_core::color::source::{SourceImage, SourceInterpretation};
use layer_core::color::{PixelDescriptor, ProfileReference, RgbSpace};
use layer_core::raster::{DecodedTileCache, TILE_SIZE, TileBlob};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const MAX_METADATA_BYTES: usize = 16 * 1024;

#[derive(Serialize, Deserialize)]
pub enum DecodeRequest {
    Image { interpretation: SourceInterpretation<ProfileReference>, destination: RgbSpace, extent: [u32; 2], coordinate: [u32; 2], profiles: Vec<usize> },
    Raster { descriptor: PixelDescriptor, space: RgbSpace, native_channels: bool },
    Nearest { inverse: [f64; 6], size: [u32; 2], first: u32, count: u32 },
}

pub fn decode(request: DecodeRequest, buffers: &[Vec<u8>]) -> Result<Vec<u8>, String> {
    let cache = DecodedTileCache::new(4 * 1024 * 1024);
    let oversized = |bytes: &[u8]| bytes.len() > layer_core::package::MAX_RANGE_BYTES;
    let pixels = match request {
        DecodeRequest::Raster { descriptor, space, native_channels } => {
            let [compressed] = buffers else { return Err("Invalid image preparation payloads".into()) };
            if oversized(compressed) { return Err("Oversized image tile payload".into()); }
            let tile = Arc::new(TileBlob::from_verified_resource(layer_core::PortableId::random(), descriptor, compressed.clone().into())?);
            if native_channels {
                let memory = tile.memory_compressed()?.ok_or("Missing raster input")?;
                PreparedImagePixels::NativeSamples(cache.decode_bytes_on_worker(&tile, &memory)?)
            } else {
                crate::prepare_raster_tile(&tile, space, &cache)?
            }
        }
        DecodeRequest::Image { interpretation, destination, extent, coordinate, profiles } => {
            let Some((compressed, blocks)) = buffers.split_first() else { return Err("Invalid image preparation payloads".into()) };
            if profiles.len() > 1 || profiles.iter().sum::<usize>() != blocks.len() { return Err("Incomplete image preparation payloads".into()); }
            let mut resolved = Vec::<Arc<[u8]>>::new();
            let mut at = 0;
            for count in profiles {
                let mut bytes = Vec::new();
                for block in &blocks[at..at + count] {
                    if oversized(block) || bytes.len() + block.len() > layer_core::color::source::MAX_PROFILE_BYTES {
                        return Err("Oversized image profile payload".into());
                    }
                    bytes.extend_from_slice(block);
                }
                at += count;
                resolved.push(bytes.into());
            }
            let profile = interpretation.profile.resolve(&resolved)?;
            let interpretation = interpretation.with_profile(profile);
            if oversized(compressed) { return Err("Oversized image tile payload".into()); }
            let tile = Arc::new(TileBlob::from_verified_resource(layer_core::PortableId::random(), interpretation.descriptor(), compressed.clone().into())?);
            let source = SourceImage { extent, resolution: None, interpretation, tiles: [(coordinate, tile)].into() };
            crate::prepare_image_tile(&source, coordinate, destination, &cache, None)?
        }
        DecodeRequest::Nearest { inverse, size, first, count } => {
            if count > 65536 { return Err("Oversized Nearest coordinate request".into()); }
            return crate::prepare_nearest_coordinates(inverse, size, first, count).map(|bytes| bytes.as_ref().clone());
        }
    };
    match pixels {
        PreparedImagePixels::NativeSamples(bytes) | PreparedImagePixels::PremultipliedWorkingPixels(bytes) => Ok(bytes.as_ref().clone()),
    }
}

pub fn pack(request: &DecodeRequest, buffers: &[Vec<u8>]) -> Result<Vec<u8>, String> {
    let metadata = serde_json::to_vec(request).map_err(|error| error.to_string())?;
    let mut packed = Vec::with_capacity(buffers.iter().map(|buffer| buffer.len() + 4).sum::<usize>() + metadata.len() + 8);
    for buffer in buffers {
        packed.extend_from_slice(&(buffer.len() as u32).to_le_bytes());
        packed.extend_from_slice(buffer);
    }
    packed.extend_from_slice(&metadata);
    packed.extend_from_slice(&(metadata.len() as u32).to_le_bytes());
    packed.extend_from_slice(&(buffers.len() as u32).to_le_bytes());
    Ok(packed)
}

fn unpack(packed: &[u8]) -> Result<(DecodeRequest, Vec<Vec<u8>>), String> {
    let incomplete = || "Incomplete image preparation request".to_string();
    let word = |at: usize| packed.get(at..at + 4).and_then(|bytes| bytes.try_into().ok()).map(|bytes| u32::from_le_bytes(bytes) as usize).ok_or_else(incomplete);
    let end = packed.len().checked_sub(8).ok_or_else(incomplete)?;
    let (metadata_len, count) = (word(end)?, word(end + 4)?);
    if metadata_len > MAX_METADATA_BYTES { return Err("Oversized image preparation metadata".into()); }
    let metadata_start = end.checked_sub(metadata_len).ok_or_else(incomplete)?;
    let request = serde_json::from_slice(&packed[metadata_start..end]).map_err(|error| error.to_string())?;
    let mut buffers = Vec::new();
    let mut at = 0;
    for _ in 0..count {
        let len = word(at)?;
        let bytes = packed.get(at + 4..at + 4 + len).filter(|_| at + 4 + len <= metadata_start).ok_or_else(incomplete)?;
        buffers.push(bytes.to_vec());
        at += 4 + len;
    }
    if at != metadata_start { return Err(incomplete()); }
    Ok((request, buffers))
}

pub fn job(packed: Vec<u8>) -> Result<Vec<u8>, String> {
    let (request, buffers) = unpack(&packed)?;
    decode(request, &buffers)
}

pub fn raster_pixels(bytes: Vec<u8>, descriptor: PixelDescriptor, native_channels: bool) -> Result<PreparedImagePixels, String> {
    let channels = if native_channels { usize::from(descriptor.channels) } else { 4 };
    if bytes.len() != (TILE_SIZE * TILE_SIZE) as usize * channels * descriptor.depth().bytes() {
        return Err("Invalid prepared source tile extent".into());
    }
    Ok(PreparedImagePixels::NativeSamples(Arc::new(bytes)))
}

pub fn image_pixels(bytes: Vec<u8>, source: &SourceImage) -> Result<PreparedImagePixels, String> {
    if matches!(source.interpretation.profile, layer_core::color::ColorProfile::Builtin(_)) {
        if bytes.len() != (TILE_SIZE * TILE_SIZE) as usize * 4 * source.interpretation.depth.bytes() { return Err("Invalid prepared source tile extent".into()); }
        Ok(PreparedImagePixels::NativeSamples(Arc::new(bytes)))
    } else {
        if bytes.len() != (TILE_SIZE * TILE_SIZE) as usize * 16 { return Err("Invalid prepared working tile extent".into()); }
        Ok(PreparedImagePixels::PremultipliedWorkingPixels(Arc::new(bytes)))
    }
}

pub fn nearest_coordinates(bytes: Vec<u8>, count: u32) -> Result<Arc<Vec<u8>>, String> {
    if bytes.len() != count as usize * 8 { return Err("Invalid prepared Nearest coordinate extent".into()); }
    Ok(Arc::new(bytes))
}

#[cfg(target_arch = "wasm32")]
pub type DecodeTransport = std::rc::Rc<dyn Fn(DecodeRequest, Vec<Vec<u8>>) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Vec<u8>, String>>>>>;

#[cfg(target_arch = "wasm32")]
pub fn install(renderer: &mut crate::WgpuRasterizer, transport: DecodeTransport) {
    let images = transport.clone();
    renderer.set_browser_image_decoder(std::rc::Rc::new(move |source, coordinate, destination| {
        let transport = images.clone();
        Box::pin(async move {
            let tile = source.tiles.get(&coordinate).ok_or("Missing immutable image tile")?;
            let compressed = tile.read_compressed().await?;
            let mut profiles = Vec::new();
            let profile = ProfileReference::detach(&source.interpretation.profile, &mut profiles);
            let interpretation = source.interpretation.clone().with_profile(profile);
            let mut buffers = vec![compressed.as_ref().to_vec()];
            drop(compressed);
            let mut counts = Vec::new();
            for profile in profiles {
                let blocks: Vec<Vec<u8>> = profile.chunks(layer_core::package::MAX_RANGE_BYTES).map(<[u8]>::to_vec).collect();
                counts.push(blocks.len());
                buffers.extend(blocks);
            }
            let request = DecodeRequest::Image { interpretation, destination, extent: source.extent, coordinate, profiles: counts };
            image_pixels(transport(request, buffers).await?, &source)
        })
    }));
    let rasters = transport.clone();
    renderer.set_browser_raster_decoder(std::rc::Rc::new(move |blob, space, _destination, native_channels| {
        let transport = rasters.clone();
        Box::pin(async move {
            let compressed = blob.read_compressed().await?;
            let request = DecodeRequest::Raster { descriptor: blob.descriptor, space, native_channels };
            raster_pixels(transport(request, vec![compressed.as_ref().to_vec()]).await?, blob.descriptor, native_channels)
        })
    }));
    renderer.set_browser_nearest_coordinate_decoder(std::rc::Rc::new(move |inverse, size, first, count| {
        let transport = transport.clone();
        Box::pin(async move {
            if count > 65536 { return Err("Oversized Nearest coordinate request".into()); }
            nearest_coordinates(transport(DecodeRequest::Nearest { inverse, size, first, count }, Vec::new()).await?, count)
        })
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web10_a_packed_decode_request_round_trips_its_payloads_and_metadata() {
        let request = DecodeRequest::Nearest { inverse: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], size: [4, 4], first: 2, count: 3 };
        let buffers = vec![vec![1, 2, 3], Vec::new(), vec![9; 70]];
        let (DecodeRequest::Nearest { size, first, count, .. }, unpacked) = unpack(&pack(&request, &buffers).unwrap()).unwrap() else { panic!("the request kind") };
        assert_eq!((size, first, count), ([4, 4], 2, 3));
        assert_eq!(unpacked, buffers);
        assert!(unpack(&[0, 1, 2]).is_err());
    }
}

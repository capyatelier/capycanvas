use super::{TILE_SIZE, TileBlob};
use crate::color::PixelDescriptor;

const MAX_CHUNK_BYTES: usize = 16 * 1024 * 1024;
const MAX_CHUNK_TILES: usize = 256;
const FINGERPRINT_BYTES: usize = 32;

pub fn encode_tiles(bytes: &[u8], descriptors: Vec<PixelDescriptor>) -> Result<Vec<TileBlob>, String> {
    if bytes.len() > MAX_CHUNK_BYTES || descriptors.len() > MAX_CHUNK_TILES {
        return Err("Raster worker chunk exceeds its budget".into());
    }
    let mut result = Vec::with_capacity(descriptors.len());
    let mut offset = 0;
    for descriptor in descriptors {
        let size = descriptor.byte_len([TILE_SIZE; 2]).ok_or("Unsupported raster pixels")?;
        let raw = bytes.get(offset..offset + size).ok_or("Incomplete raster worker chunk")?;
        result.push(TileBlob::encode(descriptor, raw)?);
        offset += size;
    }
    if offset != bytes.len() {
        return Err("Trailing raster worker input".into());
    }
    Ok(result)
}

pub fn pack_tiles(tiles: &[TileBlob]) -> Result<Vec<u8>, String> {
    let mut result = Vec::new();
    for tile in tiles {
        result.extend_from_slice(&(tile.compressed_len() as u32).to_le_bytes());
        result.extend_from_slice(&tile.encoded_fingerprint().ok_or("Missing encoded raster fingerprint")?);
        result.extend_from_slice(&tile.memory_compressed()?.ok_or("Encoded raster bytes are unavailable")?);
    }
    Ok(result)
}

pub fn unpack_tiles(bytes: &[u8], descriptors: Vec<PixelDescriptor>) -> Result<Vec<TileBlob>, String> {
    let mut offset = 0;
    let mut take = |size: usize| {
        let end = offset + size;
        let taken = bytes.get(offset..end).ok_or("Incomplete raster worker result");
        offset = end;
        taken
    };
    let blobs = descriptors.into_iter().map(|descriptor| {
        let size = u32::from_le_bytes(take(4)?.try_into().map_err(|_| "Incomplete raster worker result")?) as usize;
        let fingerprint = take(FINGERPRINT_BYTES)?.try_into().map_err(|_| "Incomplete raster worker fingerprint")?;
        let encoded = take(size)?;
        TileBlob::from_verified_resource_with_encoded_fingerprint(crate::PortableId::random(), descriptor, encoded.into(), Some(fingerprint))
    }).collect::<Result<Vec<_>, String>>()?;
    if offset != bytes.len() {
        return Err("Trailing raster worker data".into());
    }
    Ok(blobs)
}

pub fn encode_request(mut bytes: Vec<u8>, descriptors: &[PixelDescriptor]) -> Result<Vec<u8>, String> {
    let header = serde_json::to_vec(descriptors).map_err(|error| error.to_string())?;
    bytes.reserve_exact(header.len() + 4);
    bytes.extend_from_slice(&header);
    bytes.extend_from_slice(&(header.len() as u32).to_le_bytes());
    Ok(bytes)
}

pub fn encode_job(mut request: Vec<u8>) -> Result<Vec<u8>, String> {
    let split = request.len().checked_sub(4).ok_or("Incomplete raster worker request")?;
    let header = u32::from_le_bytes(request[split..].try_into().map_err(|_| "Incomplete raster worker request")?) as usize;
    let start = split.checked_sub(header).ok_or("Incomplete raster worker request")?;
    let descriptors = serde_json::from_slice(&request[start..split]).map_err(|error| error.to_string())?;
    request.truncate(start);
    pack_tiles(&encode_tiles(&request, descriptors)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_encode_request_round_trips_through_the_worker_job_into_the_same_tiles() {
        let descriptor = crate::color::DocumentColor::default().paint_descriptor();
        let size = descriptor.byte_len([TILE_SIZE; 2]).unwrap();
        let pixels: Vec<u8> = (0..2 * size).map(|index| (index % 251) as u8).collect();
        let descriptors = vec![descriptor; 2];
        let reply = encode_job(encode_request(pixels.clone(), &descriptors).unwrap()).unwrap();
        let tiles = unpack_tiles(&reply, descriptors).unwrap();
        let decoded: Vec<u8> = tiles.iter().flat_map(|tile| tile.decode_on_worker().unwrap()).collect();
        assert_eq!(decoded, pixels);
        assert!(unpack_tiles(&reply[..reply.len() - 1], vec![descriptor; 2]).is_err());
        assert!(encode_job(vec![0; 3]).is_err());
    }
}

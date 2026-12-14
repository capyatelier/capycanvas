use super::{TILE_SIZE, TileBlob};
use crate::color::PixelDescriptor;

const MAX_CHUNK_BYTES: usize = 16 * 1024 * 1024;
const MAX_CHUNK_TILES: usize = 256;
const FINGERPRINT_BYTES: usize = 32;

pub fn encode_descriptors(descriptors: &[PixelDescriptor]) -> Result<Vec<u8>, String> {
    if descriptors.len() > MAX_CHUNK_TILES {
        return Err("Raster worker chunk exceeds its budget".into());
    }
    serde_json::to_vec(descriptors).map_err(|error| error.to_string())
}

pub fn decode_descriptors(bytes: &[u8]) -> Result<Vec<PixelDescriptor>, String> {
    serde_json::from_slice(bytes).map_err(|error| error.to_string())
}

pub fn encode_tiles_with(
    byte_len: usize,
    descriptors: &[PixelDescriptor],
    mut read_tile: impl FnMut(usize, &mut [u8]) -> Result<(), String>,
) -> Result<Vec<TileBlob>, String> {
    if byte_len > MAX_CHUNK_BYTES || descriptors.len() > MAX_CHUNK_TILES {
        return Err("Raster worker chunk exceeds its budget".into());
    }
    let mut result = Vec::with_capacity(descriptors.len());
    let mut scratch = Vec::new();
    let mut offset = 0usize;
    for &descriptor in descriptors {
        let size = descriptor.byte_len([TILE_SIZE; 2]).ok_or("Unsupported raster pixels")?;
        let end = offset.checked_add(size).ok_or("Incomplete raster worker chunk")?;
        if end > byte_len {
            return Err("Incomplete raster worker chunk".into());
        }
        scratch.resize(size, 0);
        read_tile(offset, &mut scratch)?;
        result.push(TileBlob::encode(descriptor, &scratch)?);
        offset = end;
    }
    if offset != byte_len {
        return Err("Trailing raster worker input".into());
    }
    Ok(result)
}

pub fn encode_packed_with(
    meta: &[u8],
    byte_len: usize,
    read_tile: impl FnMut(usize, &mut [u8]) -> Result<(), String>,
) -> Result<Vec<u8>, String> {
    let descriptors = decode_descriptors(meta)?;
    pack_tiles(&encode_tiles_with(byte_len, &descriptors, read_tile)?)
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
    let mut offset = 0usize;
    let mut take = |size: usize| {
        let end = offset.checked_add(size).ok_or("Incomplete raster worker result")?;
        let taken = bytes.get(offset..end).ok_or("Incomplete raster worker result")?;
        offset = end;
        Ok::<_, &str>(taken)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::{DocumentColor, RgbSpace, SampleDepth};

    #[test]
    fn tile_by_tile_chunk_encoding_round_trips_mixed_descriptors_without_full_chunk_reads() {
        let rgba8 = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 }.paint_descriptor();
        let rgba16 = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U16 }.paint_descriptor();
        let mask8 = PixelDescriptor::COVERAGE8;
        let descriptors = vec![rgba8, rgba16, mask8];
        let sizes: Vec<usize> = descriptors.iter().map(|d| d.byte_len([TILE_SIZE; 2]).unwrap()).collect();
        let total: usize = sizes.iter().sum();
        let pixels: Vec<u8> = (0..total).map(|index| (index % 251) as u8).collect();
        let meta = encode_descriptors(&descriptors).unwrap();

        let mut reads = Vec::new();
        let reply = encode_packed_with(&meta, pixels.len(), |offset, dst| {
            reads.push((offset, dst.len()));
            dst.copy_from_slice(&pixels[offset..offset + dst.len()]);
            Ok(())
        }).unwrap();

        assert_eq!(reads, vec![(0, sizes[0]), (sizes[0], sizes[1]), (sizes[0] + sizes[1], sizes[2])]);
        assert!(reads.iter().all(|(_, len)| *len < total));

        let tiles = unpack_tiles(&reply, descriptors.clone()).unwrap();
        let decoded: Vec<u8> = tiles.iter().flat_map(|tile| tile.decode_on_worker().unwrap()).collect();
        assert_eq!(decoded, pixels);
        assert!(unpack_tiles(&reply[..reply.len() - 1], descriptors.clone()).is_err());
        let mut extended = reply.clone();
        extended.push(0);
        assert!(unpack_tiles(&extended, descriptors).is_err());
    }

    #[test]
    fn tile_by_tile_chunk_encoding_handles_empty_and_rejects_malformed_inputs() {
        let descriptor = DocumentColor::default().paint_descriptor();
        let size = descriptor.byte_len([TILE_SIZE; 2]).unwrap();
        let empty_meta = encode_descriptors(&[]).unwrap();
        let empty_reply = encode_packed_with(&empty_meta, 0, |_, _| panic!("empty chunk must not read")).unwrap();
        assert!(unpack_tiles(&empty_reply, Vec::new()).unwrap().is_empty());

        let one_meta = encode_descriptors(&[descriptor]).unwrap();
        assert!(encode_packed_with(b"not-json", 0, |_, _| Ok(())).is_err());
        assert!(encode_packed_with(&one_meta, size - 1, |_, _| Ok(())).is_err());
        assert!(encode_packed_with(&one_meta, size + 1, |_, dst| { dst.fill(0); Ok(()) }).is_err());
        assert!(encode_packed_with(&one_meta, MAX_CHUNK_BYTES + 1, |_, _| Ok(())).is_err());
        assert!(encode_descriptors(&vec![descriptor; MAX_CHUNK_TILES + 1]).is_err());
        assert!(encode_tiles_with(0, &vec![descriptor; MAX_CHUNK_TILES + 1], |_, _| Ok(())).is_err());
        assert_eq!(
            encode_packed_with(&one_meta, size, |_, _| Err("source read failed".into())),
            Err("source read failed".into()),
        );
    }
}

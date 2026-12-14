pub fn put_utf16be(out: &mut Vec<u8>, s: &str) {
    let units: Vec<u16> = s.encode_utf16().collect();
    out.extend_from_slice(&(units.len() as u32).to_be_bytes());
    for u in units {
        out.extend_from_slice(&u.to_be_bytes());
    }
}

#[allow(clippy::too_many_arguments)]
pub fn make_offscreen_attr(
    width: u32,
    height: u32,
    grid_w: u32,
    grid_h: u32,
    default_white: bool,
    first_channels: u32,
    second_channels: u32,
    bit_packed: bool,
) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&16u32.to_be_bytes());
    out.extend_from_slice(&102u32.to_be_bytes());
    out.extend_from_slice(&42u32.to_be_bytes());
    out.extend_from_slice(&0u32.to_be_bytes());
    put_utf16be(&mut out, "Parameter");
    for v in [width, height, grid_w, grid_h] {
        out.extend_from_slice(&v.to_be_bytes());
    }
    let mut params = [0u32; 16];
    params[1] = first_channels;
    params[2] = second_channels;
    params[8] = if bit_packed { 32 } else { 0 };
    for v in params {
        out.extend_from_slice(&v.to_be_bytes());
    }
    put_utf16be(&mut out, "InitColor");
    out.extend_from_slice(&0u32.to_be_bytes());
    out.extend_from_slice(&u32::from(default_white).to_be_bytes());
    out
}

pub fn make_block_stream(blocks: &[Option<Vec<u8>>], with_status_and_checksum: bool) -> Vec<u8> {
    let mut out = Vec::new();
    for block in blocks {
        let mut inner = Vec::new();
        inner.extend_from_slice(&[0u8; 16]);
        match block {
            None => inner.extend_from_slice(&0u32.to_be_bytes()),
            Some(compressed) => {
                inner.extend_from_slice(&1u32.to_be_bytes());
                inner.extend_from_slice(&((compressed.len() + 4) as u32).to_be_bytes());
                inner.extend_from_slice(&0u32.to_be_bytes());
                inner.extend_from_slice(compressed);
            }
        }
        let mut begin = Vec::new();
        put_utf16be(&mut begin, "BlockDataBeginChunk");
        let mut end = Vec::new();
        put_utf16be(&mut end, "BlockDataEndChunk");
        let total = 4 + begin.len() + inner.len() + end.len();
        out.extend_from_slice(&(total as u32).to_be_bytes());
        out.extend_from_slice(&begin);
        out.extend_from_slice(&inner);
        out.extend_from_slice(&end);
    }
    if with_status_and_checksum {
        put_utf16be(&mut out, "BlockStatus");
        out.extend_from_slice(&0u32.to_be_bytes());
        out.extend_from_slice(&(blocks.len() as u32).to_be_bytes());
        out.extend_from_slice(&0u32.to_be_bytes());
        for b in blocks {
            out.extend_from_slice(&u32::from(b.is_some()).to_be_bytes());
        }
        put_utf16be(&mut out, "BlockCheckSum");
        out.extend_from_slice(&[0u8; 12]);
        for _ in blocks {
            out.extend_from_slice(&0u32.to_be_bytes());
        }
    }
    out
}

pub fn solid_png(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
    rgba_png(width, height, &vec![rgba; (width * height) as usize])
}

pub fn rgba_png(width: u32, height: u32, pixels: &[[u8; 4]]) -> Vec<u8> {
    use psd_format::compression::zip_compress;

    fn png_chunk(tag: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in tag.iter().chain(data.iter()) {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
            }
        }
        let mut out = Vec::with_capacity(12 + data.len());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(tag);
        out.extend_from_slice(data);
        out.extend_from_slice(&(!crc).to_be_bytes());
        out
    }

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    let mut raw_png = Vec::with_capacity(height as usize * (1 + width as usize * 4));
    for row in pixels.chunks_exact(width as usize) {
        raw_png.push(0);
        raw_png.extend(row.iter().flatten());
    }
    let mut png = vec![137, 80, 78, 71, 13, 10, 26, 10];
    png.extend_from_slice(&png_chunk(b"IHDR", &ihdr));
    png.extend_from_slice(&png_chunk(b"IDAT", &zip_compress(&raw_png)));
    png.extend_from_slice(&png_chunk(b"IEND", &[]));
    png
}

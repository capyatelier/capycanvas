use layer_core::raster::{RasterData, RasterPlane, RasterTile, RasterWatercolor, TileBlob, TileKey, TILE_SIZE};

pub fn wet_raster(color: layer_core::color::DocumentColor, watercolor: RasterWatercolor, pages: impl IntoIterator<Item = [u32; 2]>,
    pigment: [u8; 4], wetness: u8, wet: impl Fn(u32, u32) -> bool) -> RasterData {
    let mut data = RasterData { watercolor: Some(watercolor), ..Default::default() };
    for coordinate in pages {
        let (mut colors, mut water) = (vec![0; (TILE_SIZE * TILE_SIZE * 4) as usize], vec![0; (TILE_SIZE * TILE_SIZE) as usize]);
        for (index, (rgba, depth)) in colors.as_chunks_mut::<4>().0.iter_mut().zip(&mut water).enumerate() {
            let index = index as u32;
            if wet(coordinate[0] * TILE_SIZE + index % TILE_SIZE, coordinate[1] * TILE_SIZE + index / TILE_SIZE) {
                rgba.copy_from_slice(&pigment);
                *depth = wetness;
            }
        }
        for (plane, bytes) in [(RasterPlane::Color, colors), (RasterPlane::WatercolorWetness, water)] {
            data.tiles.insert(TileKey { plane, coordinate }, RasterTile::backed(TileBlob::encode(plane.descriptor(color), &bytes).unwrap()));
        }
    }
    data
}

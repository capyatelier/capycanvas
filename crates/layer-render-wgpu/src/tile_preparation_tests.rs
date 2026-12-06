use crate::WgpuRasterizer;
use crate::residency::Class;
use layer_core::color::{DocumentColor, RgbSpace};
use layer_core::raster::TileBlob;
use std::sync::Arc;

#[test]
fn web10_a_tile_whose_preparation_failed_waits_instead_of_failing_the_canvas_frame() {
    let mut renderer = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let color = DocumentColor::default();
    let blob = Arc::new(TileBlob::encode(color.paint_descriptor(), &vec![0; 256 * 256 * 4 * color.depth.bytes()]).unwrap());
    renderer.failed_raster_tiles.push((Arc::downgrade(&blob), RgbSpace::Srgb, RgbSpace::Srgb, "the tile failed to decode".into()));
    assert!(!renderer.request_raster_decode_to(blob.clone(), RgbSpace::Srgb, RgbSpace::Srgb, Class::Authored).unwrap(),
        "a tile that failed to prepare stays unprepared, and the request is not an error that ends the canvas worker");
    assert_eq!(renderer.failed_raster_tiles.len(), 1, "the failure is not resubmitted on every request");
}

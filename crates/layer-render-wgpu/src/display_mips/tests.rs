use crate::test_support::float_pixels as pixels;
use super::*;
use layer_core::color::{DocumentColor, SampleDepth, RgbSpace};

impl Plan {
    pub fn level_size(self, level: i32) -> [u32; 2] {
        texel_size([self.bounds.width(), self.bounds.height()], level)
    }
}

#[test]
fn large_photo_display_plans_bound_pixels_without_changing_document_dimensions() {
    for extent in [
        [6000, 4000],
        [8192, 5464],
        [10000, 6000],
        [32768, 1],
        [513, 273],
        [1, 1],
    ] {
        let plan = Plan::new(extent).unwrap();
        assert_eq!(plan.extent, extent);
        assert!(plan.size.into_iter().all(|v| v <= MAX_SIDE));
        assert_eq!(plan.size, extent.map(|v| v.div_ceil(1 << plan.level)));
        assert!(plan.pixel_bytes_through(plan.level as u32) <= 6 * 1024 * 1024);
        if plan.level > 0 {
            assert!(
                extent
                    .into_iter()
                    .any(|v| v.div_ceil(1 << (plan.level - 1)) > MAX_SIDE)
            );
        }
    }
    for extent in [[0, 1], [1, 0], [u32::MAX, u32::MAX]] {
        assert!(Plan::new(extent).is_err());
    }
}

#[test]
fn whole_layer_records_at_the_widest_square_fit_one_uniform_buffer() {
    let r = WgpuRasterizer::new_native_headless(DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 }).unwrap();
    let pipelines = Pipelines::new(&r.device);
    let image = Image::with_mips(&r, Plan::at([PAGE_SIZE; 2], 4), MAX_LEVEL);
    let views: Vec<_> = std::iter::once(&image.view).chain(&image.reduced).collect();
    let scope = r.device.push_error_scope(wgpu::ErrorFilter::Validation);
    drop(CompleteUpdates::from_level(&r.device, &pipelines, Plan::at([layer_core::MAX_EXTENT + PAGE_SIZE; 2], MAX_LEVEL as i32), 4, &views));
    assert!(pollster::block_on(scope.pop()).is_none());
}

fn value(x: u32, y: u32) -> [f32; 4] {
    let alpha = ((x * 7 + y * 3) % 17) as f32 / 16.;
    [
        if (x + y).is_multiple_of(2) { -0.125 } else { 1.125 } * alpha,
        ((x * 13 + y * 29) % 257) as f32 / 256. * alpha,
        ((x / 256 + y / 256) % 7) as f32 / 6. * alpha,
        alpha,
    ]
}
fn upload(r: &WgpuRasterizer, extent: [u32; 2], pixels: &[[f32; 4]]) -> wgpu::Texture {
    let texture = create_color_target(&r.device, extent, "independent mip source").0;
    let bytes: Vec<_> = pixels
        .iter()
        .flatten()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    r.queue.write_texture(
        texture.as_image_copy(),
        &bytes,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(extent[0] * 16),
            rows_per_image: Some(extent[1]),
        },
        texture.size(),
    );
    texture
}

fn mip_pixels(r: &WgpuRasterizer, image: &Image, level: i32) -> Vec<[f32; 4]> {
    let size = image.plan.level_size(level);
    let target = create_color_target(&r.device, size, "mip readback").0;
    let mut encoder = crate::submission::CommandEncoder::new(&r.device, &Default::default());
    encoder.copy_texture_to_texture(wgpu::TexelCopyTextureInfo { mip_level: (level - image.plan.level) as u32,
        ..image.texture.as_image_copy() }, target.as_image_copy(), target.size());
    encoder.submit(&r.queue);
    pixels(r, &target)
}

#[test]
fn queued_tile_mips_match_float64_area_reference_through_partial_edges_and_updates() {
    let r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::ProPhoto,
        depth: SampleDepth::U16,
    })
    .unwrap();
    let pipelines = Pipelines::new(&r.device);
    pollster::block_on(r.compilation.prepare_all([&pipelines.reduce,&pipelines.fused_reduce])).unwrap();
    for extent in [[257, 3], [513, 273], [2051, 1027], [4097, 1]] {
        let plan = Plan::new(extent).unwrap();
        let expected: Vec<_> = (0..extent[1])
            .flat_map(|y| (0..extent[0]).map(move |x| value(x, y)))
            .collect();
        let source = upload(&r, extent, &expected);
        let source_before = pixels(&r, &source);
        let last = 8;
        let mut image = Image::with_mips(&r, plan, last);
        let mut encoder = crate::submission::CommandEncoder::new(&r.device, &Default::default());
        // Reuse scratch and edge records in a single queued submission. Visit
        // partial tiles first to expose stale padding and mutable-uniform bugs.
        let mut tiles: Vec<_> = page_coordinates(PixelRect::full(extent)).collect();
        tiles.reverse();
        for coordinate in tiles {
            let origin=coordinate.map(|v|v*PAGE_SIZE);
            let valid=image.tile_extent(coordinate).unwrap();
            image.copy_to_scratch(&mut encoder,&source,PixelRect::new(origin[0],origin[1],origin[0]+valid[0],origin[1]+valid[1]),[0;2]).unwrap();
            image.reduce_scratch(&r.device,&pipelines,&mut encoder,coordinate).unwrap();
        }
        image.generate_mips(&r.device, &pipelines, &mut encoder);
        encoder.submit(&r.queue);
        let levels: Vec<_> = (plan.level..=last as i32).map(|level| (level, mip_pixels(&r, &image, level))).collect();
        for (level, actual) in &levels {
            let scale = 1 << level;
            let size = extent.map(|n| n.div_ceil(scale));
            for y in 0..size[1] {
                for x in 0..size[0] {
                    let mut sum = [0f64; 4];
                    let mut count = 0;
                    for yy in y * scale..((y + 1) * scale).min(extent[1]) {
                        for xx in x * scale..((x + 1) * scale).min(extent[0]) {
                            let input = expected[(yy * extent[0] + xx) as usize];
                            for i in 0..4 {
                                sum[i] += input[i] as f64;
                            }
                            count += 1;
                        }
                    }
                    for i in 0..4 {
                        let a = actual[(y * size[0] + x) as usize][i] as f64;
                        let b = sum[i] / f64::from(count);
                        assert!(
                            (a - b).abs() < 3e-7,
                            "{extent:?} {x},{y} channel {i}: {a} != {b}"
                        );
                    }
                }
            }
        }
        assert_eq!(
            source_before,
            pixels(&r, &source),
            "display reduction never writes artwork"
        );
        assert!(image.records.len() <= 4);

        // A later tile update changes only that tile's derived footprint.
        let changed = [0.03125, 0.125, 0.25, 0.5];
        let tile = upload(
            &r,
            [PAGE_SIZE; 2],
            &vec![changed; PAGE_SIZE.pow(2) as usize],
        );
        let mut encoder = crate::submission::CommandEncoder::new(&r.device, &Default::default());
        image.copy_to_scratch(&mut encoder,&tile,PixelRect::full(image.tile_extent([0;2]).unwrap()),[0;2]).unwrap();
        image.reduce_scratch(&r.device,&pipelines,&mut encoder,[0;2]).unwrap();
        image.generate_mips(&r.device, &pipelines, &mut encoder);
        encoder.submit(&r.queue);
        for (level, actual) in &levels {
            let updated = mip_pixels(&r, &image, *level);
            let scale = 1 << level;
            let size = extent.map(|n| n.div_ceil(scale));
            for y in 0..size[1] {
                for x in 0..size[0] {
                    let index = (y * size[0] + x) as usize;
        assert_eq!(
            updated[index],
            if x * scale < PAGE_SIZE && y * scale < PAGE_SIZE {
                changed
            } else {
                actual[index]
            }
        );
                }
            }
        }
    }
}

#[test]
fn signed_view_levels_and_fine_windows_scale_past_one_hundred_percent() {
    let at = |zoom: f32| [zoom, 0., 0., zoom, 0., 0.];
    for (zoom, expected) in [
        (0.5, 1),
        (1.0, 0),
        (1.5, -1),
        (2.0, -1),
        (2.5, -2),
        (4.0, -2),
        (8.0, -3),
        (16.0, -4),
        (32.0, -5),
        (128.0, -7),
        (256.0, -7),
    ] {
        assert_eq!(view_level_signed(at(zoom), -MAX_FINE_LEVEL, 4), Some(expected), "zoom {zoom}");
    }
    assert_eq!(view_level_signed(at(4.0), 0, 4), Some(0));

    let extent = [4000, 3000];
    for level in -MAX_FINE_LEVEL..=0 {
        let span = cell_span(level);
        let bounds = PixelRect::new(1024, 512, 1024 + span, 512 + span);
        let plan = Plan::window(extent, level, bounds);
        assert_eq!(plan.size, [PAGE_SIZE; 2], "level {level} cell size");
        let texels = texel_rect(bounds.window_local(bounds), level);
        assert_eq!(texels, [0, 0, PAGE_SIZE, PAGE_SIZE], "level {level} texel rect");
        let doc = texel_to_doc(PixelRect::new(0, 0, PAGE_SIZE, PAGE_SIZE), [bounds.min_x(), bounds.min_y()], level, bounds);
        assert_eq!(doc, bounds, "level {level} doc round-trip");
    }
}

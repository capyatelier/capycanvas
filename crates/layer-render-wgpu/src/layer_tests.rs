//! Pixel assertions and bounded GPU-completion timings for layer composition.
use super::*;
use crate::test_support::packet;
use layer_core::{Document, SceneView, CoverageSnapshot, RasterOperation, RasterOperationKind, Point, Rect, Selection, StrokeId,
    authored::{Occurrence, OccurrenceContent, RecordChange, SourceTarget, Stack}};
use placement::{paint_document, target, paint, paint_mut, occurrence_mut, set_mask, mask_snapshot, reveal_all};
use layer_render::{DabStyle, ViewState};
#[path = "tonal_tests.rs"]
mod tonal_selection;
#[path = "selection_option_tests.rs"]
mod selection_options;
#[path = "enclose_fill_tests.rs"]
mod enclose_fill;
#[path = "selection_paint_tests.rs"]
pub(crate) mod selection_painting;
#[path = "submission_tests.rs"]
mod submissions;
#[path = "paint_transform_tests.rs"]
pub(crate) mod transforms;
#[path = "transform_latency_tests.rs"]
mod transform_latency;
#[path = "transform_oracle_tests.rs"]
mod transform_oracles;
#[path = "placement_tests.rs"]
pub(crate) mod placement;
#[path = "placement_material_tests.rs"]
mod placement_material;
#[path = "erase_tests.rs"]
pub(crate) mod erase;
#[path = "../tests/support/wet_fixture.rs"]
pub(crate) mod wet_fixture;
#[path = "liquify_tests.rs"]
mod liquify;
#[path = "crop_overlay_tests.rs"]
mod crop_overlay;
#[path = "paper_shade_tests.rs"]
pub(crate) mod paper_shade;
#[path = "paint_mixing_tests.rs"]
mod paint_mixing;

fn limited_renderer(storage_binding_bytes: u64) -> WgpuRasterizer {
    let reference = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let required_limits = wgpu::Limits { max_storage_buffer_binding_size: storage_binding_bytes, ..reference.device().limits() };
    let (device, queue) = pollster::block_on(reference.adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("limited storage bindings"), required_features: reference.device().features(), required_limits,
        memory_hints: crate::memory_hints(&reference.adapter), ..Default::default() })).unwrap();
    let mut renderer = *WgpuRasterizer::from_wgpu_inner(reference.adapter.clone(), device.into(), queue, Initialization::Headless).unwrap();
    renderer.initialize_native(Default::default()).unwrap();
    renderer
}

fn view() -> ViewState { crate::test_support::view([128; 2]) }
pub(super) fn dab(color: [f32; 4]) -> Dab {
    Dab {
        center: Point { x: 64., y: 64. },
        radii: [60., 60.],
        rotation: [1., 0.],
        dilution: 0.0, motion: [0.; 2],
        color_rgba_linear: color,
        flow: 1.,
        hardness: 1.,
        texture_sign: [1.; 2],
        material: [0.; 4],
        previous: [0.0; 4],
        contact: [0.0; 4],
        previous_contact: [0.0; 4],
        live: Default::default(),
    }
}
pub(super) fn batch(target: SourceTarget) -> DabBatch {
    let damage = Rect { min: Point { x: 0., y: 0. }, max: Point { x: 128., y: 128. } };
    crate::test_support::dab_batch(target, crate::tests::test_style(BrushExecution::Dry), damage)
}
fn submit(
    r: &mut WgpuRasterizer,
    scene: SceneView<'_>,
    dabs: &[Dab],
    batches: &[DabBatch],
    reset: bool,
) {
    crate::test_support::submit_committed(r, FramePacket { dabs, dab_batches: batches, reset_layers: reset, ..packet(scene, [128, 128]) })
    .unwrap();
}
fn pixel(r: &mut WgpuRasterizer, x: usize, y: usize) -> [u8; 4] {
    r.readback_srgb_rgba8().unwrap()[(y * 128 + x) * 4..][..4]
        .try_into()
        .unwrap()
}

#[test]
fn retained_scene_viewport_preserves_pixels_outside_local_paint_and_preview_damage() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let make_target = || crate::create_target(&r.device, [512, 512], format, "retained scene viewport regression").0;
    let target = make_target();
    let reference = make_target();
    let buffered = make_target();
    let shared_again = make_target();
    let mut document = paint_document([1024; 2], "scene paint");
    set_mask(&mut document, reveal_all([1024; 2], [0, 0]));
    let camera = ViewState { width_px: 512, height_px: 512,
        ..view() };
    let mut retained = crate::ViewportPresenter::for_surface(&r, format, crate::SdrSurfaceColor::Srgb).unwrap();
    retained.set_target_retention(crate::TargetRetention::Kept);
    pollster::block_on(retained.prepare(&r)).unwrap();
    for (i, (x, y, preview)) in [(85., 90., false), (365., 330., true),
        (95., 370., true), (360., 100., false)].into_iter().enumerate() {
        let mut ink = dab([0.8, 0.1, 0.2, 0.7]);
        ink.center = Point { x, y };
        ink.radii = [24.; 2];
        ink.previous = [24., 24., 1., 0.];
        ink.contact = [1., 0., 0., 0.];
        let mut stroke = batch(placement::target(&document));
        stroke.kind = if preview { DabBatchKind::Preview } else { DabBatchKind::Persistent };
        stroke.style = preset_style(layer_core::DefaultBrushPreset::Pencil);
        stroke.damage = ink.bounds();
        let revision = r.composite_revision;
        crate::test_support::submit_ready(&mut r, FramePacket {
            view: camera,
            dabs: &[ink],
            dab_batches: &[stroke],
            reset_layers: i == 0,
            composite_all: i == 0,
            ..packet(document.scene(), [1024; 2])
        }).unwrap();
        if i > 0 { assert!(r.composite_damage_since(revision).unwrap().area() < 1024 * 1024); }
        let cursor = [layer_render::CursorSegment { from: [x + 24., y - 24.],
            to: [x + 140., y + 24.], distance: 0., marker: 2., scale: 1. }];
        retained.set_cursor(r.device(), &cursor, crate::OutputScale::ONE);
        retained.present(&r, &target.create_view(&Default::default()), camera, [0.2; 4]).unwrap();
        let mut full = crate::ViewportPresenter::for_surface(&r, format, crate::SdrSurfaceColor::Srgb).unwrap();
        pollster::block_on(full.prepare(&r)).unwrap();
        full.set_cursor(r.device(), &cursor, crate::OutputScale::ONE);
        full.present(&r, &reference.create_view(&Default::default()), camera, [0.2; 4]).unwrap();
        assert_eq!(page_bytes(&r, &target), page_bytes(&r, &reference), "frame {i}");
    }
    // A swapchain mode change replaces the image even when the scene and view
    // are unchanged. Neither transition may inherit old image damage/history.
    retained.set_target_retention(crate::TargetRetention::Discarded);
    retained.present(&r, &buffered.create_view(&Default::default()), camera, [0.2; 4]).unwrap();
    assert_eq!(page_bytes(&r, &buffered), page_bytes(&r, &reference), "new buffered image");
    retained.set_target_retention(crate::TargetRetention::Kept);
    retained.present(&r, &shared_again.create_view(&Default::default()), camera, [0.2; 4]).unwrap();
    assert_eq!(page_bytes(&r, &shared_again), page_bytes(&r, &reference), "new shared image");
}

#[test]
fn a_displayed_target_only_receives_finished_regions() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let camera = ViewState { width_px: 512, height_px: 512, ..view() };
    let document = paint_document([1024; 2], "displayed viewport");
    let displayed = r.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("displayed image that refuses rendering"),
        size: wgpu::Extent3d { width: 512, height: 512, depth_or_array_layers: 1 },
        mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format,
        usage: wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::TEXTURE_BINDING, view_formats: &[],
    });
    let mut live = crate::ViewportPresenter::for_surface(&r, format, crate::SdrSurfaceColor::Srgb).unwrap();
    live.set_target_retention(crate::TargetRetention::Kept);
    pollster::block_on(live.prepare(&r)).unwrap();
    for (i, (x, surround)) in [(85., 0.2), (365., 0.2), (200., 0.2), (300., 0.6), (120., 0.6)].into_iter().enumerate() {
        let ink = Dab { center: Point { x, y: x }, radii: [24.; 2], previous: [24., 24., 1., 0.],
            contact: [1., 0., 0., 0.], ..dab([0.8, 0.1, 0.2, 0.7]) };
        let stroke = DabBatch { style: preset_style(layer_core::DefaultBrushPreset::Pencil), damage: ink.bounds(), ..batch(placement::target(&document)) };
        crate::test_support::submit_ready(&mut r, FramePacket { view: camera, dabs: &[ink], dab_batches: &[stroke],
            reset_layers: i == 0, composite_all: i == 0, ..packet(document.scene(), [1024; 2]) }).unwrap();
        let cursor = [layer_render::CursorSegment { from: [x - 40., x], to: [x + 40., x], distance: 0., marker: 2., scale: 1. }];
        let reference = crate::create_target(&r.device, [512; 2], format, "full repaint").0;
        let mut full = crate::ViewportPresenter::for_surface(&r, format, crate::SdrSurfaceColor::Srgb).unwrap();
        pollster::block_on(full.prepare(&r)).unwrap();
        full.set_cursor(r.device(), &cursor, crate::OutputScale::ONE);
        full.present(&r, &reference.create_view(&Default::default()), camera, [surround; 4]).unwrap();
        match i {
            3 => live.commit_present(false),
            4 => {
                let mut replacement = crate::ViewportPresenter::for_surface(&r, format, crate::SdrSurfaceColor::Srgb).unwrap();
                pollster::block_on(replacement.prepare(&r)).unwrap();
                replacement.inherit_target(&live);
                live = replacement;
            }
            _ => {}
        }
        live.set_cursor(r.device(), &cursor, crate::OutputScale::ONE);
        if i == 0 {
            let first = crate::create_target(&r.device, [512; 2], format, "first image").0;
            live.present(&r, &first.create_view(&Default::default()), camera, [surround; 4]).unwrap();
            let mut encoder = r.device.create_command_encoder(&Default::default());
            encoder.copy_texture_to_texture(first.as_image_copy(), displayed.as_image_copy(), first.size());
            r.queue.submit([encoder.finish()]);
        } else {
            live.present(&r, &displayed.create_view(&Default::default()), camera, [surround; 4]).unwrap();
        }
        assert_eq!(page_bytes(&r, &displayed), page_bytes(&r, &reference), "frame {i}");
    }
}

#[test]
fn copied_retention_matches_full_repaints_and_shades_only_damage_into_fresh_targets() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut document = paint_document([1024; 2], "copied viewport");
    set_mask(&mut document, reveal_all([1024; 2], [0, 0]));
    let mut copied = crate::ViewportPresenter::for_surface(&r, format, crate::SdrSurfaceColor::Srgb).unwrap();
    copied.set_target_retention(crate::TargetRetention::Copied);
    pollster::block_on(copied.prepare(&r)).unwrap();
    let square = ViewState { width_px: 512, height_px: 512, ..view() };
    let panned = ViewState { document_to_surface: [1., 0., 0., 1., -96., -64.], ..square };
    let resized = ViewState { width_px: 384, height_px: 448, ..panned };
    for (i, (camera, ink, partial)) in [
        (square, None, false),
        (square, Some((365., 330.)), false),
        (square, Some((420., 420.)), true),
        (panned, None, false),
        (panned, Some((360., 200.)), false),
        (panned, Some((430., 160.)), true),
        (resized, None, false),
        (resized, Some((250., 150.)), false),
        (resized, Some((170., 170.)), true),
    ].into_iter().enumerate() {
        let dabs: Vec<_> = ink.map(|(x, y)| Dab { center: Point { x, y }, radii: [24.; 2], previous: [24., 24., 1., 0.],
            contact: [1., 0., 0., 0.], ..dab([0.8, 0.1, 0.2, 0.7]) }).into_iter().collect();
        let batches: Vec<_> = dabs.iter().map(|ink| DabBatch { style: preset_style(layer_core::DefaultBrushPreset::Pencil),
            damage: ink.bounds(), ..batch(placement::target(&document)) }).collect();
        let frame = FramePacket { view: camera, dabs: &dabs, dab_batches: &batches, reset_layers: i == 0, composite_all: i == 0,
            ..packet(document.scene(), [1024; 2]) };
        if ink.is_some() { crate::test_support::submit_ready(&mut r, frame).unwrap(); } else { crate::test_support::submit_settled(&mut r, frame); }
        let extent = [camera.width_px, camera.height_px];
        let target = crate::create_target(&r.device, extent, format, "copied swapchain image").0;
        copied.present(&r, &target.create_view(&Default::default()), camera, [0.2; 4]).unwrap();
        let reference = crate::create_target(&r.device, extent, format, "full repaint").0;
        let mut full = crate::ViewportPresenter::for_surface(&r, format, crate::SdrSurfaceColor::Srgb).unwrap();
        pollster::block_on(full.prepare(&r)).unwrap();
        full.present(&r, &reference.create_view(&Default::default()), camera, [0.2; 4]).unwrap();
        assert_eq!(page_bytes(&r, &target), page_bytes(&r, &reference), "frame {i}");
        let area = u64::from(extent[0]) * u64::from(extent[1]);
        if partial {
            assert!(copied.damage_area_pixels() < area / 4 && copied.shaded_area_pixels() < area / 4,
                "frame {i} shades only its damage: {} presented, {} shaded", copied.damage_area_pixels(), copied.shaded_area_pixels());
        } else {
            assert_eq!(copied.damage_area_pixels(), area, "frame {i} repaints fully");
        }
    }
}

#[test]
fn oversized_surface_preserves_viewport_pixels_and_overlays_at_every_rotation() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let document = paint_document([128; 2], "viewport artwork");
    submit(&mut r, document.scene(), &[dab([0.8, 0.1, 0.2, 1.])], &[batch(placement::target(&document))], true);
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let camera = ViewState { width_px: 173, height_px: 117,
        document_to_surface: [0.65, 0., 0., 0.65, 23., 17.] };
    let crop = layer_core::Affine([78., 0., 0., 86., 10., 4.]);
    let cursor = [layer_render::CursorSegment { from: [14., 80.], to: [150., 100.],
        distance: 0., marker: 2., scale: 1. }];
    for turns in 0u32..4 {
        let extent = if turns.is_multiple_of(2) { [camera.width_px, camera.height_px] }
            else { [camera.height_px, camera.width_px] };
        let capacity = [extent[0] + 95, extent[1] + 139];
        let exact = crate::create_target(&r.device, extent, format, "exact viewport target").0;
        let oversized = crate::create_target(&r.device, capacity, format, "oversized viewport target").0;
        let mut presenters = std::array::from_fn::<_, 2, _>(|_| {
            let mut presenter = crate::ViewportPresenter::for_surface(&r, format, crate::SdrSurfaceColor::Srgb).unwrap();
            presenter.set_surface_rotation(turns);
            pollster::block_on(presenter.prepare(&r)).unwrap();
            presenter
        });
        let mut previous = None;
        for overlays in 0..3 {
            r.set_crop_overlay((overlays > 0).then(|| layer_render::CropOverlay {
                to_crop: crop.inverse().unwrap(), dim: 0.5,
            }));
            for (presenter, target) in presenters.iter_mut().zip([&exact, &oversized]) {
                presenter.set_cursor(r.device(), if overlays == 2 { &cursor } else { &[] }, crate::OutputScale::ONE);
                presenter.present(&r, &target.create_view(&Default::default()), camera, [0.2, 0.3, 0.4, 1.]).unwrap();
            }
            let expected = page_bytes(&r, &exact);
            let actual = page_bytes(&r, &oversized);
            let row = extent[0] as usize * 4;
            let mismatch = expected.chunks_exact(row).zip(actual.chunks_exact(capacity[0] as usize * 4))
                .enumerate().find_map(|(y, (a, b))| a.iter().zip(b).position(|(a, b)| a != b).map(|x| (x / 4, y)));
            assert!(mismatch.is_none(), "rotation {turns}, overlay stage {overlays}: different pixel at {mismatch:?}");
            if let Some(before) = previous {
                assert!(expected != before, "rotation {turns}, overlay stage {overlays}: the overlay must be visible");
            }
            previous = Some(expected);
        }
    }
}

// Inspect persistent pigment/wetness independently of layer-level effects.
// This is test-only readback, never a drawing or selection raster path.
pub(super) fn page_bytes(r: &WgpuRasterizer, texture: impl Into<crate::source_access::TileTexture>) -> Vec<u8> {
    let texture = &texture.into();
    let row = texture.width() * texture.format().block_copy_size(None).unwrap();
    let stride = row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let buffer = r.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("test persistent page"),
        size: u64::from(stride) * u64::from(texture.height()),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut encoder = crate::submission::CommandEncoder::new(&r.device, &Default::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(stride),
                rows_per_image: None,
            },
        },
        texture.size(),
    );
    let submission = encoder.submit(&r.queue).expect("live test submission");
    let (send, receive) = mpsc::channel();
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            send.send(result).unwrap();
        });
    r.device
        .poll(wgpu::PollType::Wait {
            submission_index: Some(submission),
            timeout: Some(READBACK_TIMEOUT),
        })
        .unwrap();
    receive.recv().unwrap().unwrap();
    let bytes = buffer.slice(..).get_mapped_range().unwrap()
        .chunks_exact(stride as usize).flat_map(|line| line[..row as usize].iter().copied()).collect();
    buffer.unmap();
    bytes
}
fn left_mask() -> CoverageSnapshot {
    let mut m = reveal_all([128; 2], [0, 0]);
    m.source.default_coverage = 0.;
    crate::test_support::materialize_mask(&mut m.source,
        Selection::polygon(vec![
            Point { x: 0., y: 0. },
            Point { x: 64., y: 0. },
            Point { x: 64., y: 128. },
            Point { x: 0., y: 128. },
        ])
        .unwrap(),
        Default::default(),
    );
    m
}

pub(crate) fn preset_style(preset: layer_core::DefaultBrushPreset) -> DabStyle {
    let brush = layer_core::default_brush(preset);
    let native_grain = brush.supports_native_stamp_grain();
    let grain_ceiling_mapped = brush.mappings.iter().any(|m| m.target == layer_core::BrushTarget::GrainInteriorStreaks);
    DabStyle {
        second_brush: None,
        second_color_tip: None,
        stroke_color: None,
        recursive_opacity: 1.0,
        second_color: [0.; 3],
        random_turn: brush.random_tip_turn(),
        diameter: brush.diameter,
        spacing: brush.spacing,
        opacity: brush.opacity,
        alpha_locked: false,
        selection: None,
        tip: brush.tip,
        tip_colors: brush.tip_colors,
        tip_bounds: Default::default(),
        watercolor_tip: brush.shape.watercolor_tip,
        follow_direction: brush.shape.follow_direction,
        mode: if preset == layer_core::DefaultBrushPreset::Eraser {
            DabMode::Erase
        } else {
            DabMode::Paint
        },
        execution: brush.execution,
        grain: brush.grain.clone(),
        paper: None,
        rendering: brush.rendering,
        wet_mix: brush.wet_mix,
        transport: brush.transport,
        deform: brush.deform,
        blender: brush.blender,
        liquify: None,
        contact: brush.contact,
        full_contacts_cover_end_pose: false,
        retouch: None,
        blend_space: layer_core::BlendSpace::Linear,
        grain_seed: None,
        ordered_stamp: false,
        classic_tip_lod: false,
        sharp_grain: false,
        recursive_mixing: false,
        burnt_edge_blend: layer_core::BrushBlendMode::Multiply,
        gamma_blend: false,
        native_grain,
        grain_ceiling_mapped,
        wide_on_screen: false,
        pooled_contact: false,
        symmetry: None,
    }
}

#[test]
fn scanline_selection_handles_holes_crossings_offcanvas_and_wide_rows() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let extent = [2048, 128];
    let mut outside = Selection::polygon(vec![
        Point { x: -40., y: -10. },
        Point { x: 2031.5, y: 5. },
        Point { x: 2050., y: 135. },
        Point { x: -1., y: 113. },
    ])
    .unwrap();
    let hole = Selection::polygon(vec![
        Point { x: 7.25, y: 3.75 },
        Point { x: 1950., y: 125. },
        Point { x: 17.25, y: 105. },
        Point { x: 1910., y: 10. },
    ])
    .unwrap();
    outside.shape = layer_core::SelectionShape::Contours(
        vec![outside.contours()[0].clone(), hole.contours()[0].clone()].into(),
    );
    let render = |r: &mut WgpuRasterizer, document: &Document, brush: &DabBatch| {
        let mut d = dab([1.; 4]);
        d.center = Point { x: 1024., y: 64. };
        d.radii = [3000.; 2];
        crate::test_support::submit_ready(r, FramePacket {
            view: ViewState { width_px: 2048, ..view() },
            dabs: &[d],
            dab_batches: std::slice::from_ref(brush),
            reset_layers: true,
            ..packet(document.scene(), extent)
        })
        .unwrap();
        r.readback_srgb_rgba8().unwrap()
    };
    for inverted in [false, true] {
        for delta in [
            Point::default(),
            Point {
                x: 0.375,
                y: -0.125,
            },
        ] {
            let mut geometry = outside.translated(delta);
            geometry.inverted = inverted;
            let mut document = paint_document(extent, "scanline reference");
            let mut mask = reveal_all(extent, [0, 0]);
            mask.source.default_coverage = f32::from(inverted);
    crate::test_support::materialize_mask(&mut mask.source, geometry.clone(), document.composition().color);
            set_mask(&mut document, mask);
            let mut b = batch(target(&document));
            b.damage = Rect {
                min: Point::default(),
                max: Point { x: 2048., y: 128. },
            };
            let reference = render(&mut r, &document, &b);
            occurrence_mut(&mut document).mask = None;
            b.style.selection = Some(std::sync::Arc::new(geometry));
            let actual = render(&mut r, &document, &b);
            for (i, (a, b)) in actual.iter().zip(reference).enumerate() {
                assert!(
                    a.abs_diff(b) <= 1,
                    "coverage mismatch at byte {i}: {a} vs {b}, inverted={inverted}"
                );
            }
        }
    }
}

#[test]
fn connected_and_global_regions_select_painted_disks() {
    use layer_render::{RegionRequest, RegionSource};
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let document = paint_document([128; 2], "disks");
    let mut left = dab([1., 0., 0., 1.]);
    left.center = Point { x: 32., y: 64. };
    left.radii = [16.; 2];
    let mut right = left;
    right.center.x = 96.;
    let mut disks = batch(target(&document));
    disks.dab_count = 2;
    submit(&mut r, document.scene(), &[left, right], &[disks], true);
    for contiguous in [true, false] {
        let result = crate::test_support::receive_request(&mut r, RegionRequest { trail: None, fill_areas: None, colour_mode: Default::default(), fill: None, reference_count: None, paper: None,
            enclosure: None, contiguous,
            selection: None,
            request_id: 1,
            source: RegionSource::Source(target(&document)),
            position: [32, 64],
            tolerance: 0.,
            refinement: Default::default(),
            limit: None,
        });
        let [x0, y0, x1, y1] = result.pixels.bounds();
        assert!(x0 <= 20 && y0 <= 52 && y1 >= 76, "{contiguous}: {:?}", result.pixels.bounds());
        assert_eq!(x1 < 64, contiguous, "{:?}", result.pixels.bounds());
    }
}

#[test]
fn clipping_stack_keeps_soft_base_alpha_and_group_opacity_once() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut document = paint_document([128; 2], "base");
    let base = placement::occurrence_id(&document);
    let base_target = target(&document);
    let source = paint(&document).clone();
    let (a, a_target) = placement::append_paint(&mut document, "clip a", source.clone());
    let (b, b_target) = placement::append_paint(&mut document, "clip b", source);
    document.artwork.occurrences.get_mut(a).unwrap().attachment = layer_core::Attachment::Clip;
    document.artwork.occurrences.get_mut(b).unwrap().attachment = layer_core::Attachment::Clip;
    let root = document.composition().result;
    let stack = RecordChange::replace(&document.artwork.stacks, root, Some(Stack { entries: vec![b, a, base] })).unwrap();
    document.apply(layer_core::Edit::Stack(stack)).unwrap();
    let batches = [batch(base_target), batch(a_target), batch(b_target)];
    let dabs = [
        dab([1., 0., 0., 0.4]),
        dab([0., 1., 0., 1.]),
        dab([0., 0., 1., 1.]),
    ];
    for (i, (dab, batch)) in dabs.iter().zip(&batches).enumerate() {
        submit(
            &mut r,
            document.scene(),
            std::slice::from_ref(dab),
            std::slice::from_ref(batch),
            i == 0,
        );
    }
    assert_eq!(pixel(&mut r, 64, 64), [0, 0, 255, 102]); // export is straight-alpha sRGB
    let children = RecordChange::insert(&document.artwork.stacks, Stack { entries: vec![b, a, base] });
    let mut group = Occurrence::new(OccurrenceContent::Stack(children.handle), "group");
    group.opacity = 0.5;
    let group = RecordChange::insert(&document.artwork.occurrences, group);
    let group_id = group.handle;
    let stack = RecordChange::replace(&document.artwork.stacks, root, Some(Stack { entries: vec![group_id] })).unwrap();
    document.apply(layer_core::Edit::Batch(vec![layer_core::Edit::Stack(children), layer_core::Edit::Occurrence(group), layer_core::Edit::Stack(stack)])).unwrap();
    submit(&mut r, document.scene(), &[], &[], false);
    let p = pixel(&mut r, 64, 64);
    assert!((p[3] as i32 - 51).abs() <= 1, "{p:?}");
    document.artwork.occurrences.get_mut(group_id).unwrap().visible = false;
    submit(&mut r, document.scene(), &[], &[], false);
    assert_eq!(pixel(&mut r, 64, 64), [0; 4]);
}

#[test]
fn apply_mask_preserves_pixels_and_does_not_remain_a_live_mask() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut document = paint_document([128; 2], "paint");
    set_mask(&mut document, left_mask());
    submit(&mut r, document.scene(), &[dab([1., 0., 0., 1.])], &[batch(target(&document))], true);
    let before = r.readback_srgb_rgba8().unwrap();
    let coverage = mask_snapshot(&document);
    occurrence_mut(&mut document).mask = None;
    paint_mut(&mut document).operations = Arc::new(vec![RasterOperation {
        placement: layer_core::Affine::IDENTITY,
        coverage,
        kind: RasterOperationKind::ApplyMask,
    }]);
    let mut op = batch(target(&document));
    op.dab_count = 0;
    op.kind = DabBatchKind::RasterOperation(0);
    submit(&mut r, document.scene(), &[], &[op], false);
    assert_eq!(r.readback_srgb_rgba8().unwrap(), before);
    submit(&mut r, document.scene(), &[dab([0., 1., 0., 1.])], &[batch(target(&document))], false);
    assert_eq!(
        pixel(&mut r, 90, 64),
        [0, 255, 0, 255],
        "new paint can extend the baked silhouette"
    );
}

#[test]
fn alpha_lock_preserves_partial_alpha_and_eraser_is_noop() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let document = paint_document([128; 2], "paint");
    submit(
        &mut r,
        document.scene(),
        &[dab([1., 0., 0., 0.4])],
        &[batch(target(&document))],
        true,
    );
    let mut locked = batch(target(&document));
    locked.style.alpha_locked = true;
    submit(
        &mut r,
        document.scene(),
        &[dab([0., 0., 1., 0.5])],
        &[locked.clone()],
        false,
    );
    let p = pixel(&mut r, 64, 64);
    assert!(
        (p[0] as i32 - p[2] as i32).abs() <= 1,
        "equal red/blue contributions: {p:?}"
    );
    assert_eq!(p[3], 102);
    locked.style.mode = DabMode::Erase;
    submit(&mut r, document.scene(), &[dab([1.; 4])], &[locked], false);
    assert_eq!(pixel(&mut r, 64, 64), p);
}

fn pencil_contact(target: SourceTarget, center: Point, radius: f32) -> (Dab, DabBatch) {
    let style = preset_style(layer_core::DefaultBrushPreset::Pencil);
    let relief = style.contact.unwrap().dry.unwrap().pose(0.5).relief;
    let mut ink = dab([0.2, 0.3, 0.4, 0.9]);
    ink.center = center;
    ink.radii = [radius; 2];
    ink.previous = [radius, radius, 1., 0.];
    ink.contact = [0.7, relief[0], relief[1], relief[2]];
    ink.previous_contact = ink.contact;
    let mut stroke = batch(target);
    stroke.style = style;
    stroke.damage = ink.bounds();
    (ink, stroke)
}

#[test]
fn in_place_dry_strokes_match_ping_pong_pages() {
    let extent = [1280; 2];
    let render = |in_place: bool| {
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        if !in_place { crate::test_support::write_only_dry_material(&mut r); }
        let document = paint_document(extent, "wide dry stroke");
        let (ink, stroke) = pencil_contact(target(&document), Point { x: 640., y: 640. }, 600.);
        crate::test_support::submit_ready(&mut r, FramePacket { dabs: &[ink], dab_batches: &[stroke], ..packet(document.scene(), extent) }).unwrap();
        let versions = r.raster_versions(document.scene(), target(&document)).unwrap();
        let mut pages: Vec<_> = r.paint_layers.iter().find(|l| l.id == target(&document)).unwrap().pages.iter()
            .map(|p| (p.coordinate, page_bytes(&r, &p.active().read(versions.tile(layer_core::raster::RasterPlane::Color, p.coordinate), None).unwrap().value().texture))).collect();
        pages.sort_by_key(|(coordinate, _)| *coordinate);
        pages
    };
    let in_place = render(true);
    assert!(in_place.iter().any(|(_, bytes)| bytes.as_chunks::<16>().0.iter().any(|p| p[12..] != [0; 4])), "the stroke paints");
    assert!(in_place == render(false), "in-place pages match the ping-pong pages exactly");
}

#[test]
fn mask_strokes_match_on_devices_without_in_place_storage() {
    let render = |in_place: bool| {
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        if !in_place { crate::test_support::write_only_dry_material(&mut r); }
        let extent = [768; 2];
        let mut document = paint_document(extent, "mask stroke");
        set_mask(&mut document, reveal_all(extent, [0; 2]));
        let mask = SourceTarget::Coverage(mask_snapshot(&document).target);
        let pages = || (0..9u32).map(|page| [page % 3, page / 3]);
        let mut frame = |dabs: &[Dab], stroke: &DabBatch| crate::test_support::submit_ready(&mut r,
            FramePacket { dabs, dab_batches: std::slice::from_ref(stroke), ..packet(document.scene(), extent) }).unwrap();
        for [x, y] in pages() {
            let (mut ink, stroke) = pencil_contact(mask, Point { x: x as f32 * 256. + 128., y: y as f32 * 256. + 128. }, 80.);
            ink.color_rgba_linear = [(y * 3 + x) as f32 * 0.1, 0., 0., 1.];
            frame(&[ink], &stroke);
        }
        let (ink, mut stroke) = pencil_contact(mask, Point { x: 384., y: 384. }, 330.);
        stroke.style.mode = DabMode::Erase;
        frame(&[ink], &stroke);
        pages().map(|page| crate::test_support::mask_page_bytes(&r, mask, page)).collect::<Vec<_>>()
    };
    let in_place = render(true);
    let middles: std::collections::BTreeSet<_> = in_place.iter().map(|page| page[(128 * 256 + 128) * 4..][..4].to_vec()).collect();
    assert_eq!(middles.len(), 9, "every page starts from its own value");
    assert!(in_place[0][..4] == 1f32.to_le_bytes(), "the strokes leave the corner alone");
    assert!(in_place == render(false), "both kinds of device leave the same mask");
}

#[test]
fn a_mask_stroke_takes_as_many_passes_for_many_contacts_as_for_one() {
    use crate::test_support::PassCounts;
    let extent = [768; 2];
    let mut document = paint_document(extent, "mask contacts");
    set_mask(&mut document, reveal_all(extent, [0; 2]));
    let mask = SourceTarget::Coverage(mask_snapshot(&document).target);
    for preset in [layer_core::DefaultBrushPreset::GPen, layer_core::DefaultBrushPreset::Pencil] {
        for kind in [DabBatchKind::Persistent, DabBatchKind::Preview] {
            let [one, many] = [1, 40].map(|contacts| {
                let mut r = WgpuRasterizer::native_headless_without(Default::default(), wgpu::Features::FLOAT32_BLENDABLE).unwrap();
                let (ink, mut stroke) = pencil_contact(mask, Point { x: 384., y: 384. }, 300.);
                (stroke.style, stroke.kind, stroke.dab_count) = (preset_style(preset), kind, contacts);
                let dabs = vec![ink; contacts as usize];
                let mut frame = || crate::test_support::submit_ready(&mut r,
                    FramePacket { dabs: &dabs, dab_batches: std::slice::from_ref(&stroke), ..packet(document.scene(), extent) }).unwrap();
                frame();
                let before = PassCounts::snapshot();
                frame();
                PassCounts::snapshot().delta(before).total
            });
            assert_eq!(one, many, "{preset:?} {kind:?}");
        }
    }
}

#[test]
fn display_predictions_wider_than_the_input_sets_match_single_page_predictions() {
    let extent = [1024; 2];
    let document = paint_document(extent, "wide display prediction");
    let pages: Vec<[u32; 2]> = (0..4).flat_map(|y| (0..4).map(move |x| [x, y])).collect();
    let at = |page: [u32; 2], offset: f32| Point { x: page[0] as f32 * 256. + 128. + offset, y: page[1] as f32 * 256. + 128. + offset };
    let predict = |predicted: &[[u32; 2]]| {
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let mut frame = packet(document.scene(), extent);
        frame.view.document_to_surface = [0.125, 0., 0., 0.125, 0., 0.];
        frame.view.width_px = 128;
        frame.view.height_px = 128;
        let base: Vec<_> = pages.iter().enumerate().map(|(i, &page)| {
            let mut paint = dab([0.25 * (i % 4) as f32, 0.125 * (i / 4) as f32, 0.5, 1.]);
            paint.center = at(page, 0.);
            paint.radii = [100.; 2];
            paint
        }).collect();
        let mut committed = batch(target(&document));
        committed.dab_count = base.len() as u32;
        committed.damage = Rect::from_extent(extent);
        crate::test_support::submit_ready(&mut r, FramePacket { dabs: &base, dab_batches: &[committed], ..frame }).unwrap();
        let ink: Vec<_> = predicted.iter().map(|&page| {
            let mut ink = dab([0.9, 0.2, 0.1, 1.]);
            ink.center = at(page, 40.);
            ink.radii = [24.; 2];
            ink
        }).collect();
        let mut stroke = batch(target(&document));
        stroke.style = preset_style(layer_core::DefaultBrushPreset::GPen);
        stroke.style.opacity = 0.5;
        stroke.dab_count = ink.len() as u32;
        stroke.damage = Rect::from_extent(extent);
        stroke.kind = DabBatchKind::Preview;
        stroke.stroke_end = false;
        crate::test_support::submit_ready(&mut r, FramePacket { dabs: &ink, dab_batches: std::slice::from_ref(&stroke), composite_all: false, ..frame }).unwrap();
        assert!(r.dry_display_gathers(&stroke), "the prediction averages its inputs at display resolution");
        let predicted: Vec<_> = predicted.iter().map(|&page| {
            let expected = r.preview_expected(target(&document), layer_core::raster::RasterPlane::Color, page, scene::PreviewStage::Final).unwrap();
            page_bytes(&r, &r.preview_page(target(&document), page).unwrap().active().read(expected, None).unwrap().value().texture)
        }).collect();
        (r.dry_display_inputs.len(), predicted)
    };
    let (sets, together) = predict(&pages);
    assert!(pages.len() > dry_material::DISPLAY_INPUT_SETS, "the prediction covers more pages than the input sets");
    assert_eq!(sets, dry_material::DISPLAY_INPUT_SETS, "input sets stay bounded by the set, not the prediction");
    for index in [0, 7, 8, 15] {
        let (_, alone) = predict(&[pages[index]]);
        assert!(together[index] == alone[0], "page {:?} matches its prediction alone", pages[index]);
    }
}

#[test]
fn small_swept_contact_preview_matches_commit_and_preserves_distant_pixels() {
    use layer_core::color::{DocumentColor, SampleDepth, RgbSpace};
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor {
        space: RgbSpace::Srgb, depth: SampleDepth::U8,
    }).unwrap();
    let document = paint_document([1024; 2], "small swept preview");
    let render = |r: &mut WgpuRasterizer, dabs: &[Dab], batches: &[DabBatch], reset| {
        crate::test_support::submit_ready(r, FramePacket {
            view: view(),
            dabs,
            dab_batches: batches,
            reset_layers: reset,
            ..packet(document.scene(), [1024; 2])
        }).unwrap();
    };
    for preset in layer_core::CONTACT_BRUSH_PRESETS {
        use layer_core::DefaultBrushPreset::{BlockEraser, Eraser, HardEraser, SoftEraser};
        let erases = matches!(preset, Eraser | BlockEraser | HardEraser | SoftEraser);
        let (base_color, ink_color) = if erases { ([0.7, 0.1, 0.2, 1.], [0., 0., 0., 1.]) } else { ([0.7, 0.1, 0.2, 0.8], [0.1, 0.3, 0.8, 0.7]) };
        let mut base = dab(base_color);
        base.center = Point { x: 512., y: 512. };
        base.radii = [900.; 2];
        let mut base_batch = batch(target(&document));
        base_batch.damage = base.bounds();
        let mut first = dab(ink_color);
        first.center = Point { x: 260., y: 255. };
        first.radii = [9., 4.];
        first.previous = [0.6, 1.2, 0.8, 0.6];
        first.motion = [29., -17.];
        first.contact = [0.9, 0.7, 1., 0.3];
        first.previous_contact = [0.1, 0.2, 0., 0.3];
        let mut stroke = batch(target(&document));
        stroke.stroke_id = StrokeId(2);
        stroke.style = if erases {
            DabStyle::for_brush(&layer_core::default_brush(preset), layer_core::StrokeTool::Eraser)
        } else { preset_style(preset) };
        if let Some(dry) = stroke.style.contact.and_then(|c| c.dry) {
            let current = dry.pose(0.7).relief;
            let previous = dry.pose(0.2).relief;
            first.contact = [0.9, current[0], current[1], current[2]];
            first.previous_contact = [0.1, previous[0], previous[1], previous[2]];
        }
        let mut last = first;
        last.center = Point { x: 770., y: 790. };
        last.motion = [-21., 31.];
        stroke.dab_count = 2;
        stroke.damage = first.bounds().union(last.bounds());
        render(&mut r, &[base], &[base_batch.clone()], true);
        let original = r.readback_srgb_rgba8().unwrap();
        render(&mut r, &[first, last], &[stroke.clone()], false);
        let committed = r.readback_srgb_rgba8().unwrap();
        assert!(original != committed, "{preset:?} must deposit");
        for (x, y) in [(260, 255), (770, 790)].into_iter().filter(|_| erases) {
            let i = (y * 1024 + x) * 4 + 3;
            assert!(committed[i] < original[i], "{preset:?} must erase at ({x}, {y})");
        }
        render(&mut r, &[base], &[base_batch], true);
        stroke.kind = DabBatchKind::Preview;
        stroke.stroke_end = false;
        render(&mut r, &[first, last], &[stroke.clone()], false);
        let predicted = r.readback_srgb_rgba8().unwrap();
        let maximum = predicted.chunks(4).zip(committed.chunks(4)).filter(|(p, c)| p[3] != 0 || c[3] != 0)
            .flat_map(|(p, c)| p.iter().zip(c).map(|(a, b)| a.abs_diff(*b))).max().unwrap_or(0);
        assert!(maximum <= 1, "{preset:?}: predicted vs committed maximum error {maximum}");
        for (x,y) in [(512,512), (100,100), (950,950)] {
            let i = (y*1024+x)*4;
            assert_eq!(&predicted[i..i+4], &original[i..i+4], "{preset:?}: untouched ({x}, {y})");
        }
        // Reuse the prediction pool with the opposite diagonal. The old
        // contacts remain inside the bounding rectangle but outside the new
        // sparse plan; they must resolve to persistent paint, not pooled pixels.
        first.center.y = 790.;
        last.center.y = 255.;
        stroke.damage = first.bounds().union(last.bounds());
        render(&mut r, &[first, last], &[stroke], false);
        let moved = r.readback_srgb_rgba8().unwrap();
        for (x, y) in [(260, 255), (770, 790)] {
            let i = (y * 1024 + x) * 4;
            assert_eq!(&moved[i..i+4], &original[i..i+4], "{preset:?}: retired prediction ({x}, {y})");
        }
        render(&mut r, &[], &[], false);
        assert_eq!(r.readback_srgb_rgba8().unwrap(), original, "{preset:?}: cancel restores pixels");
    }
}

#[test]
fn a_swept_contact_skips_only_what_its_start_pose_already_laid() {
    use layer_core::{AntiAliasingStrength::{Strong, Weak}, DefaultBrushPreset::{BlockEraser, CalligraphyPen, Eraser, GPen}, StrokeTool};
    let extent = [1024; 2];
    let document = paint_document(extent, "laid contact");
    let mut r = WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
    let mut base = dab([0.7, 0.1, 0.2, 1.]);
    base.center = Point { x: 512., y: 512. };
    base.radii = [900.; 2];
    let mut background = batch(target(&document));
    background.damage = base.bounds();
    for (preset, tool, flow, elongated) in [(Eraser, StrokeTool::Eraser, 1., false), (BlockEraser, StrokeTool::Eraser, 1., true),
        (GPen, StrokeTool::Brush, 0.6, false), (CalligraphyPen, StrokeTool::Brush, 0.6, true)] {
        for (hardness, changes, strength, edge_relative) in [(0.9, false, Weak, 0.), (0.9, true, Weak, 0.), (0.2, false, Weak, 0.), (0.2, true, Weak, 0.),
            (1., false, Strong, 0.), (1., true, Strong, 0.), (1., true, Strong, 0.05)] {
            let mut chain: Vec<Dab> = Vec::new();
            for step in 0..14 {
                let t = step as f32 / 13.;
                let (sin, cos) = if changes { 0.4 + 1.2 * t } else { 0.4 }.sin_cos();
                let radius = if changes { 300. - 90. * (5. * t).sin() } else { 300. };
                let mut next = dab([0.1, 0.3, 0.8, 1.]);
                next.center = Point { x: 330. + 380. * t, y: 420. + 160. * (4. * t).sin() };
                next.radii = [radius, if elongated { 0.5 * radius } else { radius }];
                (next.rotation, next.hardness, next.flow) = ([cos, sin], hardness, flow);
                next.contact = [0.4 + 0.6 * t, 0., t, 0.];
                let last = *chain.last().unwrap_or(&next);
                next.motion = [next.center.x - last.center.x, next.center.y - last.center.y];
                next.previous = [last.radii[0], last.radii[1], last.rotation[0], last.rotation[1]];
                next.previous_contact = last.contact;
                chain.push(next);
            }
            let mut draw = |fiber_strength| {
                let mut stroke = batch(target(&document));
                stroke.style = DabStyle::for_brush(&layer_core::default_brush(preset), tool);
                stroke.style.contact = Some(layer_core::BrushContact { fiber_strength, edge_relative, ..Default::default() });
                stroke.style.rendering.anti_aliasing_strength = strength;
                stroke.style.contact.as_mut().unwrap().rectangular = preset == BlockEraser;
                (stroke.stroke_id, stroke.stroke_end, stroke.damage) = (StrokeId(2), false, base.bounds());
                let part = |kind, first: u32, end: u32| DabBatch { kind, stroke_start: false, first_dab: first, dab_count: end - first, ..stroke.clone() };
                let mut show = |dabs: &[Dab], batches: &[DabBatch], reset_layers| {
                    crate::test_support::submit_ready(&mut r, FramePacket { view: view(), dabs, dab_batches: batches, reset_layers, ..packet(document.scene(), extent) }).unwrap();
                    r.readback_srgb_rgba8().unwrap()
                };
                show(&[base], std::slice::from_ref(&background), true);
                show(&chain[..8], &[DabBatch { stroke_start: true, ..part(DabBatchKind::Persistent, 0, 8) }], false);
                let live = show(&chain[8..], &[part(DabBatchKind::Persistent, 0, 4), part(DabBatchKind::Preview, 4, 6)], false);
                let planned: u64 = crate::brush_tiles::plan(&part(DabBatchKind::Preview, 13, 14), &chain[13..], extent).iter()
                    .map(|tile| tile.local.area()).sum();
                (live, planned)
            };
            let [(all, every), (skipped, some)] = [draw(1e-9), draw(0.)];
            let weighted = |pixels: &[u8]| pixels.as_chunks::<4>().0.iter().flat_map(|&[r, g, b, a]| [r, g, b, 255].map(|v| f32::from(v) * f32::from(a) / 255.)).collect::<Vec<_>>();
            let worst = weighted(&all).iter().zip(weighted(&skipped)).map(|(a, b)| (a - b).abs()).fold(0., f32::max);
            assert!(worst < 1.5, "{preset:?} at {hardness} {strength:?} {edge_relative}, changing {changes}: a skipped pixel is off by {worst}");
            if !changes && hardness > 0.5 { assert!(4 * some < 3 * every, "{preset:?}: {some} of {every} pixels planned"); }
        }
    }
}

#[test]
fn a_persistent_stroke_start_preview_redrawn_under_its_held_declaration_accepts_its_recorded_inputs() {
    for preset in [layer_core::DefaultBrushPreset::GPen, layer_core::DefaultBrushPreset::ScatterBlender] { redrawn_persistent_stroke_start_preview(preset); }
}

fn redrawn_persistent_stroke_start_preview(preset: layer_core::DefaultBrushPreset) {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let document = paint_document([1024; 2], "redrawn persistent stroke start preview");
    let mut base = dab([0.6, 0.3, 0.2, 0.8]); base.center = Point { x: 512., y: 512. }; base.radii = [600.; 2];
    let mut background = batch(target(&document)); background.damage = base.bounds();
    crate::test_support::submit_settled(&mut r, FramePacket { dabs: &[base], dab_batches: &[background], ..packet(document.scene(), [1024; 2]) });
    let mut ink = dab([0.2, 0.3, 0.4, 0.9]); ink.center = Point { x: 256., y: 256. }; ink.radii = [120.; 2];
    let mut preview = batch(target(&document));
    preview.style = preset_style(preset);
    if preset == layer_core::DefaultBrushPreset::GPen { preview.style.opacity = 0.5; }
    preview.stroke_id = StrokeId(7); preview.kind = DabBatchKind::Preview; preview.stroke_end = false; preview.damage = ink.bounds();
    assert!(WgpuRasterizer::tracks_stroke_start(&preview) && r.preview_from_persistent(std::slice::from_ref(&preview)), "{preset:?}");
    let frame = FramePacket { dabs: &[ink], dab_batches: std::slice::from_ref(&preview), ..packet(document.scene(), [1024; 2]) };
    crate::test_support::submit_ready(&mut r, frame).unwrap();
    let mut panned = frame; panned.view.document_to_surface[4] += 1.;
    crate::test_support::submit_ready(&mut r, panned).unwrap();
}

#[test]
fn a_color_png_preview_declaration_is_not_reused_after_its_batch_index_changes() {
    let extent = [512; 2];
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, extent[0], extent[1]);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header().unwrap().write_image_data(&[70, 130, 200, 255].repeat(512 * 512)).unwrap();
    }
    let image = layer_color::photo::read_photo(std::io::Cursor::new(png), crate::test_support::photo_limits()).unwrap();
    let mut document = paint_document(extent, "colour PNG preview declaration layout");
    placement::set_source(&mut document, Arc::new(image));
    let mut r = WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
    r.ensure_document_metadata(extent, document.scene()).unwrap();
    r.reconcile_rasters(packet(document.scene(), extent), false, &[]).unwrap();
    let mut ink = dab([0., 0., 0., 1.]);
    ink.center = Point { x: 200., y: 200. }; ink.radii = [24.; 2];
    let mut preview = batch(target(&document));
    preview.style = preset_style(layer_core::DefaultBrushPreset::GPen);
    preview.style.opacity = 0.5;
    preview.stroke_id = StrokeId(7); preview.kind = DabBatchKind::Preview; preview.stroke_end = false;
    preview.damage = ink.bounds();
    let prefix = DabBatch { kind: DabBatchKind::Persistent, dab_count: 0, damage: Rect::EMPTY, stroke_start: false, stroke_end: false, ..preview.clone() };
    let dabs = [ink];
    let first_batches = [prefix, preview.clone()];
    let next_batches = [preview];
    let view = ViewState { width_px: 128, height_px: 128, document_to_surface: [0.25, 0., 0., 0.25, 0., 0.] };
    let first = FramePacket { view, dabs: &dabs, dab_batches: &first_batches, ..packet(document.scene(), extent) };
    let next = FramePacket { dab_batches: &next_batches, ..first };
    let first_plans = brush_tiles::plan_packet(first, |target| first.scene.target_extent(target)).unwrap();
    let next_plans = brush_tiles::plan_packet(next, |target| next.scene.target_extent(target)).unwrap();
    let quality = scene::PreviewQuality { level: 2, contribution: false, requires_base: true, seeded: false };
    let mut encoder = crate::submission::CommandEncoder::new(&r.device, &Default::default());
    assert!(!r.prepare_preview_declaration(first, quality, &first_plans, true, None, &encoder.submission()).unwrap());
    let authored_before = r.preview_declaration(target(&document)).unwrap().authored_version();
    assert!(!r.prepare_preview_declaration(next, quality, &next_plans, true, None, &encoder.submission()).unwrap(),
        "a Preview declaration retains packet-local batch indices and cannot be reused after the prefix disappears");
    let authored_after = r.preview_declaration(target(&document)).unwrap().authored_version().unwrap();
    assert_eq!(authored_before.unwrap().matches(&authored_after), Some(true), "packet-local indices cannot change authored pixels");
    assert!(r.prepare_preview_declaration(next, quality, &next_plans, true, None, &encoder.submission()).unwrap(), "an unchanged execution layout still reuses its declaration");
}

#[test]
fn a_declare_pass_creates_no_bind_groups() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut document = paint_document([1024; 2], "declared bind groups");
    let mut ink = dab([0.4, 0.2, 0.1, 0.9]); ink.center = Point { x: 512., y: 512. }; ink.radii = [400.; 2];
    let mut stroke = batch(target(&document)); stroke.damage = ink.bounds();
    paint_mut(&mut document).raster = layer_core::raster::RasterRevision::pending();
    for (dabs, batches) in [(&[ink][..], std::slice::from_ref(&stroke)), (&[][..], &[][..])] {
        let mut frame = packet(document.scene(), [1024; 2]);
        frame.view.document_to_surface = [0.5, 0., 0., 0.5, 0., 0.]; frame.view.width_px = 512; frame.view.height_px = 512;
        crate::test_support::submit_ready(&mut r, FramePacket { dabs, dab_batches: batches, ..frame }).unwrap();
    }
    assert!(r.scale_display.is_some(), "the frame refines a reduced display");
    assert_eq!(crate::scene::sources::DECLARED_GPU_OBJECTS.with(std::cell::Cell::get), 0);
}

fn render_ink(brush: &layer_core::BrushSnapshot, dabs: &[Dab]) -> Vec<u8> {
    render_ink_on([256; 2], brush, dabs)
}

fn render_ink_on(extent: [u32; 2], brush: &layer_core::BrushSnapshot, dabs: &[Dab]) -> Vec<u8> {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let document = paint_document(extent, "ink stroke");
    let damage = Rect { min: Point { x: 0., y: 0. }, max: Point { x: extent[0] as f32, y: extent[1] as f32 } };
    let style = DabStyle::for_brush(brush, layer_core::StrokeTool::Brush);
    let batches = [DabBatch { dab_count: dabs.len() as u32, ..crate::test_support::dab_batch(target(&document), style, damage) }];
    crate::test_support::submit_ready(&mut r, FramePacket { dabs, dab_batches: &batches, ..packet(document.scene(), extent) }).unwrap();
    r.readback_srgb_rgba8().unwrap()
}

fn ink_stroke(brush: layer_core::BrushSnapshot, segments: u32, path: impl Fn(f32) -> Point, pressure: impl Fn(f32) -> f32) -> Vec<u8> {
    ink_stroke_on([256; 2], brush, segments, path, pressure)
}

fn ink_stroke_on(extent: [u32; 2], mut brush: layer_core::BrushSnapshot, segments: u32, path: impl Fn(f32) -> Point, pressure: impl Fn(f32) -> f32) -> Vec<u8> {
    let document = paint_document(extent, "ink stroke");
    brush.color_rgba_linear = [0., 0., 0., 1.];
    let points: Vec<_> = (0..=segments).map(|i| {
        let t = i as f32 / segments as f32;
        layer_core::StrokePoint {
            position: path(t),
            pressure: pressure(t), tilt: [0.; 2], twist: 0., elapsed_micros: i * 256_000 / segments,
        }
    }).collect();
    let stroke = layer_core::Stroke::new(StrokeId(1), target(&document), layer_core::StrokeTool::Brush, brush.clone(), points).unwrap();
    let mut dabs = Vec::new();
    layer_engine::DabGenerator::generate(&stroke, layer_core::color::DocumentColor::default().space, &mut dabs);
    render_ink_on(extent, &brush, &dabs)
}

#[test]
fn a_hairline_flat_nib_lays_no_ink_more_than_a_pixel_beyond_its_bounds() {
    let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::CalligraphyPen);
    brush.rendering.accumulation = layer_core::BrushAccumulation::Uniform;
    brush.grain = None;
    brush.contact = brush.contact.map(|contact| layer_core::BrushContact {
        paper: 0., edge_roughness: 0., fiber_strength: 0., depletion: 0., ..contact
    });
    let rotation = [0.96f32.sqrt(), 0.2];
    let radii = [20., 0.5];
    let center = Point { x: 43.924286, y: 60.3 };
    let nib = Dab {
        center, radii, rotation,
        previous: [radii[0], radii[1], rotation[0], rotation[1]],
        contact: [1., 0., 0., 0.], previous_contact: [1., 0., 0., 0.],
        ..dab([0., 0., 0., 1.])
    };
    let pixels = render_ink(&brush, &[nib]);
    let mut inked = 0;
    for y in 0..256usize {
        for x in 0..256usize {
            let alpha = pixels[(y * 256 + x) * 4 + 3];
            if alpha == 0 { continue; }
            inked += 1;
            let (dx, dy) = (x as f32 + 0.5 - center.x, y as f32 + 0.5 - center.y);
            let along = (dx * rotation[0] + dy * rotation[1]).abs() - radii[0];
            let across = (dy * rotation[0] - dx * rotation[1]).abs() - radii[1];
            assert!(along.max(across) < 1.0, "ink {alpha} at ({x}, {y}), {along} px past the tip and {across} px past the side");
        }
    }
    assert!(inked > 20, "the nib lays its stroke: {inked} pixels");
}

#[test]
fn an_angled_ink_nib_lays_no_ribs_at_each_pen_event() {
    let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::AntiquePen);
    brush.grain = None;
    brush.contact = brush.contact.map(|contact| layer_core::BrushContact { paper: 0., edge_roughness: 0., depletion: 0.05, ..contact });
    let pixels = ink_stroke(brush, 72, |t| Point { x: 30. + 196. * t, y: 128. }, |_| 0.9);
    let alpha = |x: usize, y: usize| f32::from(pixels[(y * 256 + x) * 4 + 3]);
    let core = || (122..135usize).flat_map(|y| (70..190usize).map(move |x| (x, y)));
    let count = core().count() as f32;
    let mean = core().map(|(x, y)| alpha(x, y)).sum::<f32>() / count;
    let along = core().map(|(x, y)| (alpha(x + 1, y) - alpha(x, y)).abs()).sum::<f32>() / count;
    assert!(mean > 150. && mean < 245., "the depleted ink is partly covered: {mean}");
    assert!(along < 0.5, "ink changes by {along} levels per pixel along the stroke");
}

#[test]
fn strand_ink_pressed_harder_mid_stroke_fills_in_at_once() {
    let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::BrushedInk);
    brush.grain = None;
    brush.diameter = 40.;
    brush.mappings = std::sync::Arc::from([]);
    brush.contact = brush.contact.map(|contact| layer_core::BrushContact { paper: 0., edge_roughness: 0., depletion: 0., ..contact });
    let path = |t: f32| Point { x: 20. + 216. * t, y: 128. };
    let firm = ink_stroke(brush.clone(), 72, path, |_| 1.);
    let stepped = ink_stroke(brush, 72, path, |t| if t < 0.5 { 0.2 } else { 1. });
    let difference = |columns: std::ops::Range<usize>| {
        let pixels = || (108..116usize).chain(140..148).flat_map(|y| columns.clone().map(move |x| (y * 256 + x) * 4 + 3));
        pixels().map(|i| f32::from(firm[i].abs_diff(stepped[i]))).sum::<f32>() / pixels().count() as f32
    };
    let light = difference(60..100);
    let pressed = difference(130..144);
    assert!(light > 8., "light pressure separates the strands: {light}");
    assert!(pressed < light * 0.25, "pressing harder fills the strands within half a diameter: {pressed} against {light}");
}

fn blotty_stroke(diameter: f32, relative: bool, path: impl Fn(f32) -> Point) -> Vec<u8> {
    let mut brush = layer_core::BrushSnapshot { diameter, ..layer_core::default_brush(layer_core::DefaultBrushPreset::BlottyInk) };
    if !relative { brush.contact.as_mut().unwrap().edge_relative = 0.; }
    ink_stroke(brush, 96, path, |_| 1.)
}

fn alpha(pixels: &[u8], x: usize, y: usize) -> f32 {
    f32::from(pixels[(y * 256 + x) * 4 + 3])
}

#[test]
fn blotty_pen_covers_what_its_fixed_pixel_blots_covered_at_its_default_size() {
    let across = |t: f32| Point { x: 8. + 240. * t, y: 128. };
    let (relative, fixed) = (blotty_stroke(46., true, across), blotty_stroke(46., false, across));
    let pixels = || (0..256usize).flat_map(|y| (0..256usize).map(move |x| (x, y)));
    let inked = |p: &[u8]| pixels().filter(|&(x, y)| alpha(p, x, y) > 127.).count() as f32;
    let shared = pixels().filter(|&(x, y)| alpha(&relative, x, y) > 127. && alpha(&fixed, x, y) > 127.).count() as f32;
    let union = inked(&relative) + inked(&fixed) - shared;
    assert!(shared > 0.95 * union, "at 46 px the relative blots share {shared} of {union} inked pixels with the fixed-pixel ones");
}

#[test]
fn relative_blots_grow_with_the_brush_and_fixed_blots_keep_their_pixel_size() {
    let difference = |relative: bool| {
        let small = blotty_stroke(32., relative, |t| Point { x: 8. + 64. * t, y: 40. });
        let large = blotty_stroke(96., relative, |t| Point { x: 24. + 192. * t, y: 120. });
        let reduced = |x: usize, y: usize| (0..9).map(|i| alpha(&large, 3 * x + i % 3, 3 * y + i / 3)).sum::<f32>() / 9.;
        let cells = || (0..80usize).flat_map(|y| (0..85usize).map(move |x| (x, y)));
        cells().map(|(x, y)| (alpha(&small, x, y) - reduced(x, y)).abs()).sum::<f32>() / cells().count() as f32
    };
    let (relative, fixed) = (difference(true), difference(false));
    assert!(3. * relative < fixed, "a three times larger brush draws its blots {relative} levels from the smaller one scaled up, against {fixed} for fixed blots");
}

#[test]
fn rough_pens_draw_one_unbroken_edge_at_140_px() {
    use layer_core::DefaultBrushPreset::*;
    for preset in [BlottyInk, FloodedReedPen, AntiquePen, RoughGPen, WetInk, BrushedInk, RealisticPen] {
        let mut brush = layer_core::BrushSnapshot { diameter: 140., ..layer_core::default_brush(preset) };
        let contact = brush.contact.as_mut().unwrap();
        (contact.fiber_strength, contact.depletion) = (0., 0.);
        let pixels = ink_stroke(brush, 24, |t| Point { x: -60. + 376. * t, y: 128. }, |_| 1.);
        let inked = |x: usize, y: usize| alpha(&pixels, x, y) > 127.;
        let crossings = (0..256usize).flat_map(|x| (1..256usize).map(move |y| (x, y))).filter(|&(x, y)| inked(x, y) != inked(x, y - 1)).count() as f32 / 256.;
        assert!((2. ..2.3).contains(&crossings), "{preset:?} crosses its edge {crossings} times a column instead of twice");
    }
}

fn upper_rim_width(pixels: &[u8], x: usize, center: usize) -> Option<usize> {
    (alpha(pixels, x, 0) < 26. && alpha(pixels, x, center) > 229.)
        .then(|| (0..center).filter(|&y| (25.5..229.5).contains(&alpha(pixels, x, y))).count())
}

fn median_upper_rim(pixels: &[u8], center: f32) -> usize {
    let mut widths: Vec<usize> = (32..224).filter_map(|x| upper_rim_width(pixels, x, center as usize)).collect();
    assert!(widths.len() > 144, "only {} of 192 columns cross both the 10 % and the 90 % ink levels", widths.len());
    widths.sort_unstable();
    widths[widths.len() / 2]
}

fn blotty(diameter: f32, roughness: f32, relative: f32) -> layer_core::BrushSnapshot {
    let mut brush = layer_core::BrushSnapshot { diameter, ..layer_core::default_brush(layer_core::DefaultBrushPreset::BlottyInk) };
    let contact = brush.contact.as_mut().unwrap();
    (contact.edge_roughness, contact.edge_relative) = (roughness, relative);
    brush
}

#[test]
fn blotty_pen_rims_stay_crisp_from_the_smallest_blots_to_200_px() {
    let stock = 8. / 46.;
    let across = |y: f32| move |t: f32| Point { x: -60. + 376. * t, y };
    for (diameter, y) in [(24., 128.), (54., 128.), (55., 128.), (200., 236.)] {
        for (pressure, ramp) in [(1., 0.), (1., 0.6)] {
            let rim = median_upper_rim(&ink_stroke(blotty(diameter, 0.8, stock), 96, across(y), |t| pressure - ramp * t), y);
            assert!(rim <= 3, "a {diameter} px Blotty Pen rim takes {rim} px from 10 % to 90 % ink");
        }
    }
    let fixed = median_upper_rim(&ink_stroke(blotty(200., 0.8, 0.), 96, across(236.), |_| 1.), 236.);
    assert!(fixed > 3, "fixed-pixel blots keep their soft {fixed} px rim at 200 px");
    let extreme = median_upper_rim(&ink_stroke(blotty(200., 1., 0.5), 96, across(236.), |t| 1. - 0.6 * t), 236.);
    assert!(extreme <= 3, "the largest blots keep a {extreme} px rim");
}

#[test]
fn the_largest_blots_ease_inside_the_contact_reach_instead_of_cutting_straight() {
    let extent = [2304, 1024];
    let brush = layer_core::BrushSnapshot { mappings: Arc::default(), ..blotty(200., 1., 0.5) };
    let pixels = ink_stroke_on(extent, brush, 96, |t| Point { x: 1700. + 600. * t, y: 851. }, |_| 0.3);
    let alpha = |x: usize, y: usize| f32::from(pixels[(y * extent[0] as usize + x) * 4 + 3]);
    let reached: Vec<usize> = (1973..1990).filter(|&x| alpha(x, 995) > 229.).collect();
    assert!(reached.is_empty(), "blots fill to the 1.45 radius reach at x {reached:?}");
}

fn flat_nib_edge_softness(brush: layer_core::BrushSnapshot, pressure: [f32; 2]) -> Vec<(u8, usize)> {
    let pixels = ink_stroke(brush, 64, |t| Point { x: 20. + 216. * t, y: 128. }, |t| pressure[0] + (pressure[1] - pressure[0]) * t);
    [100usize, 128, 156].map(|x| {
        let column: Vec<u8> = (0..256).map(|y| pixels[(y * 256 + x) * 4 + 3]).collect();
        let full = column.iter().copied().max().unwrap();
        (full, column.iter().filter(|&&a| a > full / 10 && a < full - full / 10).count())
    }).to_vec()
}

#[test]
fn an_angled_flat_nib_at_full_hardness_sweeps_edges_about_a_pixel_soft() {
    for accumulation in [layer_core::BrushAccumulation::Uniform, layer_core::BrushAccumulation::Flow] {
        for pressure in [[0.8, 0.8], [0.3, 1.0]] {
            let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::CalligraphyPen);
            brush.rendering.accumulation = accumulation;
            brush.hardness = 1.0;
            for (full, soft) in flat_nib_edge_softness(brush, pressure) {
                assert!(full > 200 && soft <= 4, "{accumulation:?} pressure {pressure:?}: {soft} partly covered pixels under {full}");
            }
        }
    }
}

#[test]
fn a_flat_nib_at_70_percent_hardness_draws_edges_between_crisp_and_soft() {
    let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::CalligraphyPen);
    brush.diameter = 38.;
    brush.hardness = 0.7;
    brush.mappings = Arc::from([layer_core::BrushMapping {
        curve: layer_core::BrushCurve { samples: std::array::from_fn(|i| (i as f32 / 15.).powf(1.2)) },
        output_scale: 0.99, output_bias: 0.01, ..layer_core::BrushMapping::pressure_size() }]);
    for pressure in [[0.8, 0.8], [0.3, 1.0]] {
        for (full, soft) in flat_nib_edge_softness(brush.clone(), pressure) {
            assert!(full > 200 && (3..=5).contains(&soft), "pressure {pressure:?}: {soft} partly covered pixels under {full}");
        }
    }
}

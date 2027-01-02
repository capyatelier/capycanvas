use super::*;
use wgpu::util::DeviceExt;
use crate::test_support::{float_pixels, page_texture, upload_page};
use crate::PAGE_SIZE;
use crate::WgpuRasterizer;

const PITCH: u32 = CellPitch::Fine.pitch();
const SLOT_EXTENT: wgpu::Extent3d = CellPitch::Fine.slot_extent();

fn texel(x: f32, y: f32) -> u8 {
    let v = 0.5 + 0.22 * (x * 0.37 + y * 0.11).sin() * (y * 0.29 - x * 0.07).cos() + 0.12 * ((x * 1.7).sin() * (y * 1.3).cos());
    (v.clamp(0., 1.) * 255.).round() as u8
}

fn paper_u8(raw: u8) -> u8 {
    let v = (0.5 + (f32::from(raw) / 255. - 0.5) * (0.12 / 0.17)).clamp(0., 1.);
    (v * 255.).round() as u8
}

struct Harness { r: WgpuRasterizer, paper: wgpu::Texture }

#[derive(Clone, Copy)]
struct Cell { state: [f32; 4], pops: [f32; 4], deposit: [f32; 4], word: u32 }

fn prewet(water: f32, dye: f32) -> Cell {
    Cell { state: [water, dye, dye, dye], pops: [water / 6.; 4], deposit: [0.; 4], word: u32::MAX }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Look {
    drying: f32,
    rewet_lift: f32,
    pin: f32,
}
impl Default for Look {
    fn default() -> Self {
        Self { drying: DEFAULT_EVAPORATION, rewet_lift: 1., pin: DEFAULT_PIN }
    }
}
impl Look {
    fn step_look(self) -> StepLook {
        StepLook { rewet_lift: self.rewet_lift, pin: self.pin }
    }
}

const TRANSPORT: Look = Look { drying: 0., rewet_lift: 0., pin: 0.7 };
const FLOOD: Look = Look { pin: 0., ..TRANSPORT };

#[derive(Clone, Copy, Debug)]
struct SimpleDab {
    center: [f32; 2],
    radii: [f32; 2],
    rotation: [f32; 2],
    hardness: f32,
    water: f32,
    absorbance: [f32; 3],
    pickup: f32,
    flow: f32,
}

fn simple_brush_and_dabs(dabs: &[SimpleDab]) -> Option<(BrushRecordInit, [f32; 2], Vec<Dab>)> {
    let first = dabs.iter().find(|d| d.flow > 0.)?;
    let r_px = (first.radii[0] * first.radii[1]).sqrt();
    let r_cells = (r_px / (CELL_PIXELS as f32 * 1.35)).max(0.25);
    let capacity = 90.0 * r_cells.max(1.0) * r_cells.max(1.0) * 1000.0;
    let wb = capacity * (first.water * 0.5);
    let vt = 3.0 * r_cells * r_cells;
    let tip_stock = if wb > 1e-9 { [1.4 * vt, 1.4 * vt, 1.4 * vt, 0.0] } else { [0.0; 4] };
    let sharpness = if first.hardness >= 1.0 { 1000.0 } else { 1.5 + 2.5 * first.hardness.clamp(0.0, 1.0) };
    let init = BrushRecordInit {
        wp: [wb, 0.0, 0.0, 0.0],
        tip_cap: [0.0, 0.0, 0.0, capacity],
        phys: [r_cells, first.pickup, 0.0, sharpness],
        char_p: [0.0, 14.0, 0.0, 6.0],
        dyn_p: [0.0, 0.0, 1.0, 2.0],
        aux_p: [3.0, 0.0, 2.0, 0.0],
        tr_c03: [0.0; 4],
        tr_g03: [0.0; 4],
        tr_p03: [0.0; 4],
        tr_45_a: [0.0; 4],
        tr_45_b: [0.0, 0.0, 1.0, 0.0],
        stock: [wb, wb, wb, 0.0],
        tip_stock,
        guide: [0.0; 4],
    };
    let tip = [first.center[0] / CELL_PIXELS as f32 - 0.5, first.center[1] / CELL_PIXELS as f32 - 0.5];
    let gpu: Vec<Dab> = dabs.iter().map(|d| {
        let c = [d.center[0] / CELL_PIXELS as f32 - 0.5, d.center[1] / CELL_PIXELS as f32 - 0.5];
        let rb = (d.radii[0].max(d.radii[1]) / CELL_PIXELS as f32).max(0.25);
        Dab {
            centre: c,
            axis: [1.0, 0.0],
            move_dir: [1.0, 0.0],
            rb,
            lp: rb,
            elong_s: 0.0,
            pressure: 1.0,
            speed: 0.0,
            travel: 0.0,
            turn_bias: 0.0,
            sweep: [0.0; 2],
            release_exposure: 1.0,
            p_prev: 1.0,
            exchange_rate: d.flow,
            exposure: 1.0,
            chisel: d.rotation,
            reach_cells: (d.radii[0].max(d.radii[1]) * 1.07 + 4.0) / CELL_PIXELS as f32,
            contact_reach_cells: (d.radii[0].max(d.radii[1]) * 1.07 + 4.0) / CELL_PIXELS as f32,
            native_contact: 1.35 * r_cells < 3.0,
            wash_tip: 0,
            r_cells,
            sharpness: 0.0,
            absorbance: d.absorbance,
            pitch: CellPitch::Fine,
        }
    }).collect();
    Some((init, tip, gpu))
}

fn inject_simple_slot(layer: &mut WetLayer, encoder: &mut CommandEncoder, uploads: &mut Uploads, slot: u32, dabs: &[SimpleDab]) -> Result<(), GpuRasterError> {
    let Some((init, tip, gpu)) = simple_brush_and_dabs(dabs) else { return Ok(()) };
    layer.open_brush(encoder, uploads, slot, &init, tip)?;
    layer.inject_stroke(encoder, uploads, slot, &gpu, false, false)
}

fn inject_simple(layer: &mut WetLayer, encoder: &mut CommandEncoder, uploads: &mut Uploads, dabs: &[SimpleDab]) -> Result<(), GpuRasterError> {
    inject_simple_slot(layer, encoder, uploads, 0, dabs)
}

impl Harness {
    fn new(flat: bool) -> Self {
        Self::with_paper([64, 64], |x, y| if flat { 128 } else { texel(x as f32, y as f32) })
    }
    fn with_paper(size: [u32; 2], height: impl Fn(u32, u32) -> u8) -> Self {
        let r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        pollster::block_on(r.device.compilation().unwrap().prepare_all(pipelines(&r).kernels())).unwrap();
        let bytes: Vec<u8> = (0..size[0] * size[1]).map(|i| height(i % size[0], i / size[0])).collect();
        let extent = wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 };
        let paper = r.device.create_texture(&wgpu::TextureDescriptor {
            label: None, size: extent, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST, view_formats: &[],
        });
        r.queue.write_texture(paper.as_image_copy(), &bytes,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(size[0]), rows_per_image: Some(size[1]) }, extent);
        Self { r, paper }
    }
    fn run<T>(&self, record: impl FnOnce(&mut CommandEncoder) -> T) -> T {
        let mut encoder = CommandEncoder::new(&self.r.device, &Default::default());
        let value = record(&mut encoder);
        encoder.submit(&self.r.queue);
        crate::test_support::complete_device(&self.r.device);
        value
    }
    fn run_with_uploads<T>(&self, record: impl FnOnce(&mut CommandEncoder, &mut Uploads) -> T) -> T {
        let mut encoder = CommandEncoder::new(&self.r.device, &Default::default());
        let mut uploads = crate::Uploads::new(&self.r.device, 4096);
        let value = record(&mut encoder, &mut uploads);
        uploads.finish(&encoder);
        encoder.submit(&self.r.queue);
        crate::test_support::complete_device(&self.r.device);
        value
    }
    fn inject(&self, layer: &mut WetLayer, dabs: &[SimpleDab]) {
        self.run_with_uploads(|encoder, uploads| inject_simple(layer, encoder, uploads, dabs).unwrap());
    }
    fn layer_in(&self, tiles: &[[u32; 2]], extent: [u32; 2]) -> WetLayer { self.layer_with(pipelines(&self.r).clone(), tiles, extent) }
    fn layer_at_pitch(&self, pitch: CellPitch, tiles: &[[u32; 2]], extent: [u32; 2]) -> WetLayer {
        let p = pipelines_for(&self.r.device, &self.r.queue, pitch).clone();
        crate::compile::execute(|| for kernel in p.kernels() { let _ = kernel.compile(); });
        self.layer_with(p, tiles, extent)
    }
    fn layer_with(&self, pipelines: Arc<Pipelines>, tiles: &[[u32; 2]], extent: [u32; 2]) -> WetLayer {
        let grain = Grain { tile: [self.paper.width() as f32, self.paper.height() as f32, 0., 0.], axes: Grain::FLAT.axes };
        let mut layer = WetLayer::new(&self.r.device, pipelines, self.paper.create_view(&Default::default()), grain, extent).unwrap();
        self.add(&mut layer, tiles);
        layer
    }
    fn layer(&self, tiles: &[[u32; 2]]) -> WetLayer { self.layer_in(tiles, [1 << 16; 2]) }
    fn add(&self, layer: &mut WetLayer, tiles: &[[u32; 2]]) {
        self.run(|encoder| for &tile in tiles { layer.allocate(encoder, tile).unwrap(); });
    }
    fn steps(&self, layer: &mut WetLayer, serials: std::ops::Range<u64>, look: Look) {
        self.run(|encoder| for serial in serials { self.step(encoder, layer, tick(serial), look); });
    }
    fn step(&self, encoder: &mut CommandEncoder, layer: &mut WetLayer, tick: Tick, look: Look) {
        let mut uploads = crate::Uploads::new(&self.r.device, 4096);
        layer.set_evaporation(look.drying);
        layer.step_with_look(encoder, &mut uploads, tick, look.step_look()).unwrap();
        uploads.finish(encoder);
    }
    fn tile_field(&self, layer: &WetLayer, field: usize, tile: [u32; 2]) -> Vec<u8> {
        let pitch = layer.pitch();
        self.read_region(slot_copy(layer.fields()[field], layer.slot(tile).unwrap(), pitch), pitch.slot_extent())
    }
    fn read_region(&self, source: wgpu::TexelCopyTextureInfo<'_>, size: wgpu::Extent3d) -> Vec<u8> {
        let row = size.width * source.texture.format().block_copy_size(None).unwrap();
        let stride = row.div_ceil(256) * 256;
        let buffer = self.r.device.create_buffer(&wgpu::BufferDescriptor { label: None, size: u64::from(stride * size.height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
        self.run(|encoder| encoder.copy_texture_to_buffer(source,
            wgpu::TexelCopyBufferInfo { buffer: &buffer, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: Some(size.height) } },
            size));
        crate::raster::unpadded_rows(&self.mapped(&buffer), stride, row)
    }
    fn regions(&self, layer: &WetLayer, slot: u32) -> Vec<Vec<u8>> {
        layer.slot_regions(slot).into_iter().map(|(source, size)| self.read_region(source, size)).collect()
    }
    fn link_codes(&self, layer: &WetLayer, tile: [u32; 2]) -> Vec<u32> {
        let (source, size) = layer.slot_regions(layer.slot(tile).unwrap())[8];
        self.read_region(source, size).as_chunks::<8>().0.iter().map(|b| u32::from_le_bytes(b[..4].try_into().unwrap())).collect()
    }
    fn paper_pixels(&self, layer: &WetLayer, tile: [u32; 2]) -> Vec<u8> {
        let (source, size) = layer.slot_regions(layer.slot(tile).unwrap())[9];
        self.read_region(source, size)
    }
    fn mapped(&self, buffer: &wgpu::Buffer) -> Vec<u8> {
        buffer.slice(..).map_async(wgpu::MapMode::Read, |result| result.unwrap());
        crate::test_support::complete_device(&self.r.device);
        buffer.slice(..).get_mapped_range().unwrap().to_vec()
    }
    fn activity(&self, layer: &WetLayer, slot: u32) -> [u32; 5] {
        let buffer = self.r.device.create_buffer(&wgpu::BufferDescriptor { label: None, size: ACTIVITY_BYTES,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
        self.run(|encoder| encoder.copy_buffer_to_buffer(layer.activity(), u64::from(slot) * ACTIVITY_BYTES, &buffer, 0, ACTIVITY_BYTES));
        let bytes = self.mapped(&buffer);
        std::array::from_fn(|i| u32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap()))
    }
    fn tile_rgba(&self, layer: &WetLayer, field: usize, tile: [u32; 2]) -> Vec<[f32; 4]> {
        self.tile_field(layer, field, tile).as_chunks::<16>().0.iter()
            .map(|t| std::array::from_fn(|i| f32::from_le_bytes(t[i * 4..i * 4 + 4].try_into().unwrap()))).collect()
    }
    fn words(&self, layer: &WetLayer, tile: [u32; 2]) -> Vec<u32> {
        self.tile_field(layer, 3, tile).as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b)).collect()
    }
    fn padded(&self, layer: &WetLayer, tile: [u32; 2]) -> Vec<Vec<u8>> {
        let slot = layer.slot(tile).unwrap();
        let pitch = layer.pitch();
        let side = pitch.pitch();
        layer.atlas.fields.iter().flat_map(Fields::planes).map(|plane| {
            let source = slot_copy(&plane.texture, slot, pitch);
            let origin = wgpu::Origin3d { x: source.origin.x - 1, y: source.origin.y - 1, z: 0 };
            self.read_region(wgpu::TexelCopyTextureInfo { origin, ..source }, wgpu::Extent3d { width: side, height: side, depth_or_array_layers: 1 })
        }).collect()
    }
    fn set_tile(&self, layer: &WetLayer, tile: [u32; 2], cell: impl Fn([u32; 2]) -> Cell) {
        let slot = layer.slot(tile).unwrap();
        let pitch = layer.pitch();
        let cells = pitch.slot_cells();
        let mut fields: [Vec<u8>; 4] = Default::default();
        for y in 0..cells {
            for x in 0..cells {
                let c = cell([tile[0] * cells + x, tile[1] * cells + y]);
                for (field, values) in [c.state, c.pops, c.deposit].iter().enumerate() {
                    fields[field].extend(values.iter().flat_map(|v| v.to_le_bytes()));
                }
                fields[3].extend(c.word.to_le_bytes());
            }
        }
        for (texture, bytes) in layer.fields().into_iter().zip(&fields) {
            let row = cells * texture.format().block_copy_size(None).unwrap();
            self.r.queue.write_texture(slot_copy(texture, slot, pitch), bytes,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(cells) }, pitch.slot_extent());
        }
        let dirty: Vec<u8> = std::iter::repeat_n(1u32.to_le_bytes(), layer.atlas.capacity() as usize * 4)
            .chain(std::iter::repeat_n(u32::MAX.to_le_bytes(), layer.atlas.capacity() as usize * 4))
            .flatten().collect();
        self.r.queue.write_buffer(&layer.tile_flags, 0, &dirty);
    }
    fn totals(&self, layer: &WetLayer, tiles: &[[u32; 2]]) -> [f64; 4] {
        tiles.iter().flat_map(|&t| self.tile_rgba(layer, 0, t).into_iter().zip(self.tile_rgba(layer, 2, t))).fold([0.; 4], |mut sum, (s, d)| {
            sum[0] += f64::from(s[0]);
            for c in 1..4 { sum[c] += f64::from(s[c] + d[c - 1]); }
            sum
        })
    }
    fn assert_mobile_water_fits(&self, layer: &WetLayer, tiles: &[[u32; 2]]) {
        for &t in tiles {
            for (i, (s, p)) in self.tile_rgba(layer, 0, t).into_iter().zip(self.tile_rgba(layer, 1, t)).enumerate() {
                assert!(p.iter().all(|v| *v >= 0.) && p.iter().sum::<f32>() <= s[0], "tile {t:?} cell {i}: W {} pops {p:?}", s[0]);
            }
        }
    }
}

#[test]
fn a_wet_field_copy_rewinds_pigment_and_velocity_across_a_tile_edge() {
    let h = Harness::new(false);
    let tiles = [[1, 0], [0, 0]];
    let mut live = h.layer_in(&tiles, [512, 256]);
    for tile in tiles {
        h.set_tile(&live, tile, |[x, y]| prewet(1.4 + y as f32 / 256., x as f32 / 256.));
    }
    live.push_coarse_forces(&[CoarseForce::from_velocity([64., 32.], 10., [1.7, 0.4], 1.)]);
    h.steps(&mut live, 0..5, TRANSPORT);
    let memory = h.run(|encoder| history::Fields::capture(&live, encoder));
    let restore = || h.run(|encoder| memory.restore(&h.r.device, encoder, &tiles).unwrap());
    let original = h.tile_rgba(&live, 0, tiles[0]);
    let mut rewound = restore();
    for serial in 5..13 {
        for tile in tiles {
            for field in 0..4 {
                let a = h.tile_field(&live, field, tile);
                let b = h.tile_field(&rewound, field, tile);
                assert!(a == b, "field {field} tile {tile:?} tick {serial}, first differing byte {:?}", a.iter().zip(b).position(|(a, b)| *a != b));
            }
        }
        h.steps(&mut live, serial..serial + 1, TRANSPORT);
        h.steps(&mut rewound, serial..serial + 1, TRANSPORT);
    }
    assert!(original != h.tile_rgba(&live, 0, tiles[0]));
    assert!(original == h.tile_rgba(&restore(), 0, tiles[0]));
}

fn tick(serial: u64) -> Tick {
    Tick { grow: serial.is_multiple_of(4) }
}

fn wash(center: [f32; 2], radius: f32) -> SimpleDab {
    SimpleDab { center, radii: [radius; 2], rotation: [1., 0.], hardness: 1., water: 1.55, absorbance: [0.9, 0.5, 0.2], pickup: 1., flow: 0.6 }
}

fn stroke(from: [f32; 2], to: [f32; 2], radius: f32) -> Vec<SimpleDab> {
    (0..=24).map(|i| {
        let t = i as f32 / 24.;
        wash([from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t], radius)
    }).collect()
}

#[test]
fn travelled_film_exposure_adds_across_samples_and_counts_equal_times_once() {
    let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Mop);
    let style = layer_render::DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
    let exposure = |samples: usize, elapsed: f32| {
        let mut dab = crate::tests::test_dab([64.; 2], [0.5; 4], brush.flow);
        dab.contact[0] = 1.0;
        dab.previous_contact = [0.; 4];
        let (mut record, _, _) = wet::StrokeRecord::open(&dab, &style, CellPitch::Fine);
        let first = record.advance(&dab, &style).unwrap().0;
        assert_eq!(first.sweep, [0.; 2]);
        let mut total = 0.;
        for _ in 0..samples {
            dab.motion = [240. / samples as f32, 0.];
            dab.center.x += dab.motion[0];
            dab.previous_contact[0] = elapsed / samples as f32;
            total += record.advance(&dab, &style).unwrap().0.release_exposure;
        }
        dab.previous_contact[0] = 0.;
        dab.motion = [0.; 2];
        assert_eq!(record.advance(&dab, &style).unwrap().0.release_exposure, 0.);
        total
    };
    let swept = exposure(6, 0.);
    assert!(swept > 8.);
    assert!((exposure(24, 0.01) - swept).abs() < 2e-4);
    assert!((exposure(12, 1.) - 240.).abs() < 2e-4);
}

#[test]
fn dabs_within_a_cell_on_a_straight_steady_run_join_one_swept_dab_with_the_same_travel_and_time() {
    let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::WatercolorDetail);
    let mut style = layer_render::DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
    style.diameter = 32.;
    let run = |moves: &[f32]| {
        let mut dab = crate::tests::test_dab([64.; 2], [0.5; 4], brush.flow);
        dab.contact[0] = 1.0;
        dab.previous_contact = [0.; 4];
        let (mut record, _, _) = wet::StrokeRecord::open(&dab, &style, CellPitch::Fine);
        let (mut joined, mut separate) = (Vec::new(), Vec::new());
        for (step, &dx) in std::iter::once(&0.).chain(moves).enumerate() {
            if step > 0 {
                dab.motion = [dx, 0.];
                dab.center.x += dx;
                dab.previous_contact[0] = 1. / 480.;
            }
            let gpu = record.advance(&dab, &style).unwrap().0;
            separate.push(gpu);
            record.admit(gpu, &mut joined);
        }
        record.release(&mut joined);
        (joined, separate)
    };
    let (joined, separate) = run(&[1.; 96]);
    let travel = 96. / super::CELL_PIXELS as f32;
    assert!(joined.len() as f32 <= travel + 2., "{} GPU dabs for {travel} cells of travel", joined.len());
    assert!(joined.len() * 3 < separate.len(), "{} of {} dabs", joined.len(), separate.len());
    assert_eq!(joined[0], separate[0], "the opening dab stays on its own");
    let sum = |dabs: &[super::Dab], f: fn(&super::Dab) -> f32| dabs.iter().map(f).sum::<f32>();
    assert!((sum(&joined, |d| d.sweep[0]) - sum(&separate, |d| d.sweep[0])).abs() < 1e-4);
    assert!((sum(&joined, |d| d.exposure) - sum(&separate, |d| d.exposure)).abs() < 1e-4);
    assert!((sum(&joined, |d| d.release_exposure.abs()) - sum(&separate, |d| d.release_exposure.abs())).abs() < 1e-3);
    assert_eq!(joined.last().unwrap().centre, separate.last().unwrap().centre);
    let (back, separate) = run(&[1., 1., -1., -1.]);
    assert_eq!(back.len(), 3, "a reversal ends the span: {back:?} from {separate:?}");
    let turning: Vec<f32> = (0..8).map(|i| if i % 2 == 0 { 0.4 } else { -0.4 }).collect();
    assert_eq!(run(&turning).0.len(), 9, "alternating moves never join");
}

#[test]
fn a_broad_brush_joins_dabs_up_to_a_quarter_of_its_half_width_within_four_sample_periods() {
    let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::WatercolorWash);
    let mut style = layer_render::DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
    style.diameter = 512.;
    let mut dab = crate::tests::test_dab([1024.; 2], [0.5; 4], brush.flow);
    dab.radii = [256.; 2];
    dab.contact[0] = 1.0;
    dab.previous_contact = [0.; 4];
    let (mut record, _, _) = wet::StrokeRecord::open(&dab, &style, CellPitch::Fine);
    let (mut joined, mut separate) = (Vec::new(), Vec::new());
    for step in 0..=64 {
        if step > 0 {
            dab.motion = [15., 0.];
            dab.center.x += 15.;
            dab.previous_contact[0] = 1. / 960.;
        }
        let gpu = record.advance(&dab, &style).unwrap().0;
        separate.push(gpu);
        record.admit(gpu, &mut joined);
    }
    record.release(&mut joined);
    assert!(joined.len() * 3 <= separate.len() + 3, "{} of {} dabs", joined.len(), separate.len());
    for dab in &joined[1..] {
        assert!(dab.sweep[0] <= 0.25 * dab.rb + 15. / super::CELL_PIXELS as f32, "{dab:?}");
        assert!(dab.exposure <= 4.0 + 1e-4, "{dab:?}");
    }
    let sum = |dabs: &[super::Dab], f: fn(&super::Dab) -> f32| dabs.iter().map(f).sum::<f32>();
    assert!((sum(&joined, |d| d.sweep[0]) - sum(&separate, |d| d.sweep[0])).abs() < 1e-3);
    assert!((sum(&joined, |d| d.exposure) - sum(&separate, |d| d.exposure)).abs() < 1e-4);
}

#[test]
fn first_contact_takes_the_pen_lean_and_keeps_its_heading_at_rest() {
    let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::WatercolorWash);
    let style = layer_render::DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
    let mut dab = crate::tests::test_dab([128.; 2], [0.5; 4], brush.flow);
    let azimuth = 30f32.to_radians();
    let lean = 25f32.to_radians().cos();
    dab.contact[0] = 1.0;
    dab.motion = [0.; 2];
    dab.previous_contact = [1. / 240., 1., azimuth, lean];
    let (mut record, _, _) = wet::StrokeRecord::open(&dab, &style, CellPitch::Fine);
    let first = record.advance(&dab, &style).unwrap().0;
    assert!((first.elong_s - lean).abs() < 1e-5);
    assert!(first.axis[0] * azimuth.cos() + first.axis[1] * azimuth.sin() < -0.99999);
    assert_eq!(first.turn_bias, 0.0);
    dab.previous_contact[3] = 0.;
    for _ in 0..600 {
        let at_rest = record.advance(&dab, &style).unwrap().0;
        assert!(at_rest.axis[0] * azimuth.cos() + at_rest.axis[1] * azimuth.sin() < -0.99999);
    }
}

#[test]
fn switching_from_a_fine_round_to_broad_wash_reports_a_lost_brush_buffer() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    let h = Harness::new(true);
    let mut layer = h.layer_in(&[[0, 0]], [256; 2]);
    for (slot, preset, diameter, count) in [
        (0, DefaultBrushPreset::WatercolorWash, 8., 3),
        (1, DefaultBrushPreset::Mop, 160., 1),
    ] {
        let mut brush = layer_core::default_brush(preset);
        brush.diameter = diameter;
        let style = layer_render::DabStyle::for_brush(&brush, StrokeTool::Brush);
        let mut dab = crate::tests::test_dab([128., 128.], [0.1, 0.2, 0.8, 1.], brush.flow);
        dab.radii = [diameter * 0.5; 2];
        dab.contact[0] = 1.;
        let (mut record, init, tip) = wet::StrokeRecord::open(&dab, &style, CellPitch::Fine);
        let dabs: Vec<_> = (0..count).map(|_| {
            dab.center.x += 1.;
            record.advance(&dab, &style).unwrap().0
        }).collect();
        h.run_with_uploads(|encoder, uploads| {
            layer.open_brush(encoder, uploads, slot, &init, tip).unwrap();
            layer.inject_stroke(encoder, uploads, slot, &[], false, false).unwrap();
            layer.inject_stroke(encoder, uploads, slot, &dabs, true, true).unwrap();
            if slot == 0 { layer.settle_brushes(encoder, 1).unwrap(); }
        });
    }
    assert!(h.tile_rgba(&layer, 0, [0, 0]).iter().any(|cell| cell[0] > 0.));
    let mut encoder = CommandEncoder::new(&h.r.device, &Default::default());
    h.r.device.destroy();
    assert!(matches!(layer.settle_brushes(&mut encoder, 2), Err(GpuRasterError::MapFailed(_))));
}

#[test]
fn all_twelve_watercolor_presets_resolve_to_a14_gpu_brush_records() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    let expected = [
        (DefaultBrushPreset::WatercolorWash, 0, 8.0, 0.8, 0.5, 1.8, 1.0, 4.0, 1.0, 1.0, 1.0),
        (DefaultBrushPreset::Mop, 2, 20.0, 0.55, 0.45, 3.0, 0.8, 1.5, 0.5, 0.3, 0.5),
        (DefaultBrushPreset::WatercolorDetail, 0, 2.5, 0.7, 0.85, 1.5, 1.0, 4.0, 0.5, 0.5, 0.5),
        (DefaultBrushPreset::WetWatercolor, 0, 10.0, 1.0, 0.55, 1.4, 0.6, 4.0, 0.6, 0.6, 1.0),
        (DefaultBrushPreset::FlatWash, 1, 12.0, 0.7, 0.5, 1.2, 1.0, 4.0, 0.8, 0.8, 1.0),
        (DefaultBrushPreset::WatercolorGlaze, 0, 12.0, 0.6, 0.33, 1.6, 0.3, 4.0, 0.4, 0.3, 0.3),
        (DefaultBrushPreset::DryBrush, 0, 10.0, 0.25, 0.95, 1.0, 1.0, 4.0, 1.5, 1.0, 1.0),
        (DefaultBrushPreset::Rigger, 3, 3.0, 0.9, 0.9, 2.5, 0.6, 4.0, 0.6, 0.5, 0.5),
        (DefaultBrushPreset::ClearWater, 0, 8.0, 0.7, 0.0, 1.0, 1.0, 4.0, 1.0, 1.0, 1.0),
        (DefaultBrushPreset::LiftingBrush, 0, 8.0, 0.12, 0.0, 1.0, 1.5, 4.0, 1.0, 0.0, 1.0),
        (DefaultBrushPreset::Filbert, 4, 13.75, 0.75, 0.48, 1.0, 1.0, 2.5, 0.8, 0.4, 1.0),
        (DefaultBrushPreset::Charger, 0, 7.0, 1.0, 0.6549, 4.0, 0.408, 4.0, 1.12, 0.8, 0.5),
    ];
    for (preset, tip_code, r_cells, load, strength, cap_factor, pull, sharp, char_k, ridge, shear) in expected {
        let brush = layer_core::default_brush(preset);
        let style = layer_render::DabStyle::for_brush(&brush, StrokeTool::Brush);
        let mut dab = crate::tests::test_dab([128., 128.], [0.2, 0.3, 0.8, 1.0], brush.flow);
        dab.radii = [brush.diameter * 0.5; 2];
        dab.hardness = brush.hardness;
        dab.contact[0] = 1.0;
        let (mut rec, init, _) = wet::StrokeRecord::open(&dab, &style, CellPitch::Fine);
        assert_eq!(rec.tip_shape, tip_code, "{preset:?}");
        assert!((init.phys[0] - r_cells).abs() < 1e-5, "{preset:?}");
        let length = match preset {
            DefaultBrushPreset::WatercolorDetail => 6.28125,
            DefaultBrushPreset::Rigger => 6.125,
            DefaultBrushPreset::Charger => 7.125,
            _ => r_cells,
        };
        let cap = 90.0 * r_cells * length * cap_factor;
        assert!((init.tip_cap[3] - cap).abs() < 1e-2, "{preset:?}");
        assert!((init.wp[0] - load * cap).abs() < 1e-2, "{preset:?}");
        assert!((init.phys[1] - pull).abs() < 1e-5, "{preset:?}");
        assert!((init.phys[3] - sharp).abs() < 1e-5, "{preset:?}");
        assert!((init.char_p[0] - char_k).abs() < 1e-5, "{preset:?}");
        assert!((init.dyn_p[0] - ridge).abs() < 1e-5, "{preset:?}");
        assert!((init.dyn_p[1] - shear).abs() < 1e-5, "{preset:?}");
        assert_eq!(init.wp[1..4], [0.0; 3], "{preset:?} starts with zero paper pickup");
        assert_eq!(init.tip_cap[0..3], [0.0; 3], "{preset:?} tip starts with zero paper pickup");
        let (gpu_dab, _) = rec.advance(&dab, &style).expect("first dab advances");
        if strength == 0.0 {
            assert_eq!(gpu_dab.absorbance, [0.0; 3], "{preset:?} carries zero absorbance");
        } else {
            let expected_r = -0.2f32.ln() * f32::powf(strength, 1.5) * (load * cap);
            let stock_r = init.stock[0] * gpu_dab.absorbance[0];
            assert!((stock_r - expected_r).abs() / expected_r.max(1.0) < 1e-4, "{preset:?}: {stock_r} vs {expected_r}");
        }
    }
}

#[test]
fn every_watercolor_tip_follows_the_width_of_its_dab() {
    use layer_core::{DefaultBrushPreset, StrokeTool, WatercolorTip};
    for tip in WatercolorTip::ALL {
        let mut brush = layer_core::default_brush(DefaultBrushPreset::WatercolorWash);
        brush.shape.watercolor_tip = tip;
        let style = layer_render::DabStyle::for_brush(&brush, StrokeTool::Brush);
        let half_width = |share: f32, pressure: f32| {
            let mut dab = crate::tests::test_dab([128., 128.], [0.2, 0.3, 0.8, 1.0], brush.flow);
            dab.radii = [brush.diameter * 0.5 * share; 2];
            dab.contact[0] = pressure;
            wet::StrokeRecord::open(&dab, &style, CellPitch::Fine).0.advance(&dab, &style).unwrap().0.rb
        };
        let cells = brush.diameter * 0.5 / CellPitch::Fine.cell_pixels() as f32;
        for pressure in [0.1, 0.5, 1.0] {
            let full = half_width(1.0, pressure);
            assert!((full - cells * tip.half_width(pressure)).abs() < 1e-4, "{tip:?} at {pressure}");
            assert!((half_width(0.5, pressure) - full * 0.5).abs() < 1e-4, "{tip:?} at {pressure} ignores the dab's width");
        }
    }

    let round_b = layer_core::default_brush(DefaultBrushPreset::WatercolorWash);
    let round_style = layer_render::DabStyle::for_brush(&round_b, StrokeTool::Brush);
    let mut round_dab = crate::tests::test_dab([128., 128.], [0.2, 0.3, 0.8, 1.0], round_b.flow);
    round_dab.contact[0] = 0.7;
    round_dab.radii = [round_b.diameter * 0.5, round_b.diameter * 0.25];
    round_dab.live.wash_tip = layer_core::StrokeInkTip::ASPECT;
    let round_live = wet::StrokeRecord::open(&round_dab, &round_style, CellPitch::Fine).0.advance(&round_dab, &round_style).unwrap().0;
    let mut round_fixed_b = round_b.clone();
    round_fixed_b.aspect = 2.0;
    let round_fixed_style = layer_render::DabStyle::for_brush(&round_fixed_b, StrokeTool::Brush);
    let mut round_fixed_dab = round_dab;
    round_fixed_dab.live.wash_tip = 0;
    let round_fixed = wet::StrokeRecord::open(&round_fixed_dab, &round_fixed_style, CellPitch::Fine).0.advance(&round_fixed_dab, &round_fixed_style).unwrap().0;
    assert!((round_live.rb - round_fixed.rb).abs() < 1e-5 && (round_live.lp - round_fixed.lp).abs() < 1e-5);

    for preset in [DefaultBrushPreset::FlatWash, DefaultBrushPreset::Filbert] {
        let mut b = layer_core::default_brush(preset);
        b.shape.follow_direction = 0.0;
        let style = layer_render::DabStyle::for_brush(&b, StrokeTool::Brush);
        let theta = 0.85_f32;
        let mut dab = crate::tests::test_dab([128., 128.], [0.2, 0.3, 0.8, 1.0], b.flow);
        dab.contact[0] = 0.7;
        dab.rotation = [theta.cos(), theta.sin()];
        dab.live.wash_tip = layer_core::StrokeInkTip::ANGLE;
        let live = wet::StrokeRecord::open(&dab, &style, CellPitch::Fine).0.advance(&dab, &style).unwrap().0;
        assert!((live.chisel[0] - theta.cos()).abs() < 1e-5 && (live.chisel[1] - theta.sin()).abs() < 1e-5, "{preset:?}");
    }

    for tip in WatercolorTip::ALL {
        let mut b = layer_core::default_brush(DefaultBrushPreset::WatercolorWash);
        b.shape.watercolor_tip = tip;
        b.hardness = 0.9;
        let style = layer_render::DabStyle::for_brush(&b, StrokeTool::Brush);
        let mut d0 = crate::tests::test_dab([128., 128.], [0.2, 0.3, 0.8, 1.0], b.flow);
        d0.contact[0] = 0.7;
        d0.hardness = 0.9;
        let (mut rec, init, _) = wet::StrokeRecord::open(&d0, &style, CellPitch::Fine);
        let g0 = rec.advance(&d0, &style).unwrap().0;
        assert_eq!(g0.sharpness, 0.0);
        assert_eq!(g0.words()[23].to_bits(), 0.0_f32.to_bits(), "{tip:?}: unchanged writes +0.0");
        assert!((init.phys[3] - (1.5 + 2.5 * 0.9)).abs() < 1e-5);
        let mut d1 = d0;
        d1.center.x += 4.0;
        d1.motion = [4.0, 0.0];
        d1.hardness = 0.1;
        d1.live.wash_tip = layer_core::StrokeInkTip::HARDNESS;
        let g1 = rec.advance(&d1, &style).unwrap().0;
        let want = 1.5 + 2.5 * 0.1;
        assert!((g1.sharpness - want).abs() < 1e-5 && (g1.words()[23] + want).abs() < 1e-5, "{tip:?}: override writes negative sharpness");

        let mut f0 = d0;
        f0.hardness = 0.2;
        f0.live.wash_tip = layer_core::StrokeInkTip::HARDNESS;
        let (mut frec, _, _) = wet::StrokeRecord::open(&f0, &style, CellPitch::Fine);
        let fg0 = frec.advance(&f0, &style).unwrap().0;
        assert!((fg0.words()[23] + (1.5 + 2.5 * 0.2)).abs() < 1e-5);
        let mut f1 = d0;
        f1.center.x += 4.0;
        f1.motion = [4.0, 0.0];
        f1.hardness = 0.9;
        f1.live.wash_tip = 0;
        let fg1 = frec.advance(&f1, &style).unwrap().0;
        assert!((fg1.words()[23] + (1.5 + 2.5 * 0.9)).abs() < 1e-5, "{tip:?}: first-dab live hardness keeps per-print return sharpness");
    }
}

#[test]
fn shuffled_slots_and_a_grown_atlas_compute_the_same_cells_as_ordered_slots() {
    let h = Harness::new(false);
    let tiles = [[0, 0], [1, 0], [2, 0], [0, 1], [1, 1], [2, 1]];
    let mut ordered = h.layer(&tiles);
    let mut shuffled = h.layer(&[[7, 7], [8, 8], [2, 1], [0, 1], [1, 1], [9, 9], [2, 0], [1, 0], [0, 0]]);
    let painted = shuffled.slot([7, 7]).unwrap();
    h.inject(&mut shuffled, &[wash([7. * 256. + 250., 7. * 256. + 128.], 60.)]);
    h.steps(&mut shuffled, 0..4, Look::default());
    assert_ne!(h.activity(&shuffled, painted), [0; 5]);
    for tile in [[7, 7], [9, 9], [8, 8]] { shuffled.release(tile); }
    assert_ne!(ordered.slot([0, 0]), shuffled.slot([0, 0]));
    let dabs = stroke([40., 250.], [700., 270.], 70.);
    for layer in [&mut ordered, &mut shuffled] {
        h.inject(layer, &dabs[..12]);
        h.steps(layer, 0..31, Look::default());
    }
    let live: Vec<u32> = tiles.iter().map(|&t| shuffled.slot(t).unwrap()).collect();
    let before: Vec<_> = live.iter().map(|&slot| (h.regions(&shuffled, slot), h.activity(&shuffled, slot))).collect();
    h.add(&mut shuffled, &(0..30).map(|i| [20 + i, 20]).collect::<Vec<_>>());
    assert_eq!(live.iter().map(|&slot| (h.regions(&shuffled, slot), h.activity(&shuffled, slot))).collect::<Vec<_>>(), before);
    assert_eq!(shuffled.slot([20, 20]), Some(painted));
    assert_eq!(h.activity(&shuffled, painted), [0; 5]);
    assert!(h.words(&shuffled, [20, 20]).iter().all(|&w| w == 0));
    assert!(shuffled.slot([49, 20]).unwrap() >= ATLAS_SLOTS);
    for layer in [&mut ordered, &mut shuffled] {
        h.inject(layer, &dabs[12..]);
        h.steps(layer, 31..60, Look::default());
    }
    for tile in tiles {
        for field in 0..4 {
            assert_eq!(h.tile_field(&ordered, field, tile), h.tile_field(&shuffled, field, tile), "tile {tile:?} field {field}");
        }
    }
}

#[test]
fn dye_crosses_a_seam_as_it_crosses_the_interior() {
    let h = Harness::new(true);
    let tiles = [[0, 0], [1, 0]];
    let profile = |from: u32| {
        let mut layer = h.layer(&tiles);
        for &tile in &tiles { h.set_tile(&layer, tile, |[x, _]| prewet(1.5, if (from..from + 8).contains(&x) { 0.5 } else { 0. })); }
        h.steps(&mut layer, 0..90, TRANSPORT);
        let cells: Vec<[f32; 4]> = tiles.iter().flat_map(|&t| h.tile_rgba(&layer, 0, t)).collect();
        let row = 20 * 64;
        (0..32).map(|d| { let x = from + 4 + d - 16; cells[(x / 64) as usize * 4096 + row + (x % 64) as usize][1] }).collect::<Vec<_>>()
    };
    let (seam, interior) = (profile(56), profile(24));
    assert!(seam[22] > 0.01, "{seam:?}");
    assert_eq!(seam, interior);
}

#[test]
fn a_dab_on_a_four_tile_corner_spreads_symmetrically() {
    let h = Harness::new(true);
    let tiles = [[0, 0], [1, 0], [0, 1], [1, 1]];
    let mut layer = h.layer(&tiles);
    h.inject(&mut layer, &[SimpleDab { center: [256., 256.], radii: [88.; 2], rotation: [1., 0.], hardness: 1., water: 1.6, absorbance: [0.8, 0.8, 0.8], pickup: 1., flow: 0.6 }]);
    h.steps(&mut layer, 0..45, Look::default());
    let mut grid = vec![[0f32; 4]; 128 * 128];
    for tile in tiles {
        for (i, (state, deposit)) in h.tile_rgba(&layer, 0, tile).into_iter().zip(h.tile_rgba(&layer, 2, tile)).enumerate() {
            grid[(tile[1] as usize * 64 + i / 64) * 128 + tile[0] as usize * 64 + i % 64] =
                [state[0], state[1] + deposit[0], state[2] + deposit[1], state[3] + deposit[2]];
        }
    }
    let grid = &grid;
    let worst = (0..128 * 128).map(|i| {
        let (x, y) = (i % 128, i / 128);
        [grid[y * 128 + 127 - x], grid[(127 - y) * 128 + x], grid[x * 128 + y]].into_iter()
            .flat_map(|b| (0..4).map(move |c| (grid[i][c] - b[c]).abs())).fold(0f32, f32::max)
    }).fold(0f32, f32::max);
    let peak = grid.iter().map(|v| v[0]).fold(0f32, f32::max);
    assert!(peak > 0.1, "{peak}");
    assert!(worst <= 45. * 2f32.powi(-24) * peak, "asymmetry {worst}");
}

#[test]
fn a_closed_domain_conserves_water_and_pigment_and_keeps_moving_water_within_each_cell() {
    let h = Harness::new(false);
    let tiles = [[0, 0], [1, 0], [0, 1], [1, 1]];
    let mut layer = h.layer(&tiles);
    h.inject(&mut layer, &stroke([60., 60.], [450., 420.], 60.));
    h.assert_mobile_water_fits(&layer, &tiles);
    let before = h.totals(&layer, &tiles);
    h.steps(&mut layer, 0..600, Look { drying: 0., rewet_lift: 0., ..Look::default() });
    let after = h.totals(&layer, &tiles);
    h.assert_mobile_water_fits(&layer, &tiles);
    for c in 0..4 {
        assert!(before[c] > 100.);
        assert!(((after[c] - before[c]) / before[c]).abs() < 600. * 2f64.powi(-24), "channel {c}: {before:?} -> {after:?}");
    }
}

#[test]
fn water_stops_at_the_document_edge() {
    let h = Harness::new(true);
    let tiles = [[0, 0], [1, 0]];
    let mut layer = h.layer_in(&tiles, [260, 256]);
    h.set_tile(&layer, [1, 0], |[x, _]| if x == 64 { prewet(1.6, 0.3) } else { prewet(0., 0.) });
    h.steps(&mut layer, 0..60, FLOOD);
    let cells = h.tile_rgba(&layer, 0, [1, 0]);
    assert!(cells.iter().enumerate().all(|(i, c)| i % 64 == 0 || c[0] == 0.), "water left the document");
    let total: f32 = tiles.iter().flat_map(|&t| h.tile_rgba(&layer, 0, t)).map(|c| c[0]).sum();
    assert!((total - 1.6 * 64.).abs() < 60. * 2f32.powi(-24) * 1.6 * 64., "{total}");
    assert!(h.tile_rgba(&layer, 0, [0, 0]).iter().any(|c| c[0] > 0.01));
}

#[test]
fn injection_scales_each_population_with_the_water() {
    let h = Harness::new(true);
    let mut layer = h.layer(&[[0, 0]]);
    let moving = [0.1, 0.05, 0.02, 0.06];
    h.set_tile(&layer, [0, 0], |[x, _]| if x < 48 { Cell { state: [0.4, 0., 0., 0.], pops: moving, deposit: [0.; 4], word: 0 } } else { prewet(0., 0.) });
    let centre = |layer: &WetLayer, x: usize| (h.tile_rgba(layer, 0, [0, 0])[32 * 64 + x], h.tile_rgba(layer, 1, [0, 0])[32 * 64 + x]);
    let flat_cap = 0.7 + 0.6 * (1. - 128. / 255.);
    for water in [0.6f32, 0.45] {
        let expected_w = water * flat_cap;
        let before = centre(&layer, 30);
        h.inject(&mut layer, &[SimpleDab { center: [130., 130.], radii: [90.; 2], rotation: [1., 0.], hardness: 1., water, absorbance: [0.5; 3], pickup: 1., flow: 1. }]);
        let (state, pops) = centre(&layer, 30);
        assert!((state[0] - expected_w).abs() < 1e-5, "{state:?}");
        for (p, q) in pops.iter().zip(before.1) { assert!((p - q * expected_w / before.0[0]).abs() < 1e-5, "{pops:?} from {before:?}"); }
        let (dry_state, dry_pops) = centre(&layer, 50);
        assert!((dry_state[0] - expected_w).abs() < 1e-5 && dry_pops.iter().all(|p| (p - dry_state[0] / 6.).abs() < 1e-5), "{dry_state:?} {dry_pops:?}");
    }
}

#[test]
fn only_an_underfilled_brush_touches_film_outside_its_contact() {
    let h = Harness::new(true);
    for (load, suction) in [(0.499, true), (0.5, false)] {
        let mut layer = h.layer(&[[0, 0]]);
        let (mut init, tip, mut dabs) = simple_brush_and_dabs(&[SimpleDab {
            center: [130.; 2], radii: [32.; 2], rotation: [1., 0.], hardness: 1., water: 1.,
            absorbance: [0.5; 3], pickup: 1., flow: 1.,
        }]).unwrap();
        init.wp[0] = init.tip_cap[3] * load;
        dabs[0].reach_cells = 19.;
        h.set_tile(&layer, [0, 0], |_| Cell { deposit: [0.; 4], ..prewet(2., 0.) });
        h.run_with_uploads(|encoder, uploads| {
            layer.open_brush(encoder, uploads, 0, &init, tip).unwrap();
            layer.inject_stroke(encoder, uploads, 0, &dabs, false, false).unwrap();
        });
        let i = 32 * 64 + 44;
        assert_eq!(h.tile_rgba(&layer, 0, [0, 0])[i][0] < 2., suction);
        assert_eq!(h.tile_rgba(&layer, 2, [0, 0])[i][3] > 0., suction);
    }
}

#[test]
fn a_dab_without_flow_or_covered_pixels_leaves_no_water_pigment_or_extent() {
    let h = Harness::new(true);
    let mut layer = h.layer(&[[0, 0]]);
    h.inject(&mut layer, &[
        SimpleDab { center: [100., 100.], radii: [60.; 2], rotation: [1., 0.], hardness: 1., water: 0.6, absorbance: [3.; 3], pickup: 1., flow: 0. },
    ]);
    let (init, tip, mut dabs) = simple_brush_and_dabs(&[SimpleDab { center: [100., 100.], radii: [60.; 2], rotation: [1., 0.], hardness: 1., water: 0.6, absorbance: [3.; 3], pickup: 1., flow: 1. }]).unwrap();
    dabs[0].pressure = 0.0;
    h.run_with_uploads(|encoder, uploads| {
        layer.open_brush(encoder, uploads, 0, &init, tip).unwrap();
        layer.inject_stroke(encoder, uploads, 0, &dabs, false, false).unwrap();
    });
    assert!(h.tile_field(&layer, 0, [0, 0]).iter().all(|&b| b == 0));
    assert!(h.words(&layer, [0, 0]).iter().all(|&w| w == 0));
}

#[test]
fn the_extent_grows_into_wet_cells_only_on_growth_ticks() {
    let h = Harness::new(true);
    let mut layer = h.layer(&[[0, 0]]);
    h.set_tile(&layer, [0, 0], |[x, _]| Cell { word: 0, ..prewet(if x < 32 { 0.75 } else { 0. }, 0.) });
    h.run(|encoder| h.step(encoder, &mut layer, Tick { grow: false }, TRANSPORT));
    assert!(h.words(&layer, [0, 0]).iter().all(|&w| w == 0));
    h.run(|encoder| h.step(encoder, &mut layer, Tick { grow: true }, TRANSPORT));
    assert!(f32::from_bits(h.activity(&layer, 0)[2]) >= 1., "growth reports its tile as changed");
    let words = h.words(&layer, [0, 0]);
    assert!(words.iter().enumerate().all(|(i, &w)| if i % 64 < 32 { w == u32::MAX } else { i % 64 == 32 || w == 0 }), "{:x?}", &words[..64]);
}

#[test]
fn the_step_reports_its_largest_change_and_the_borders_it_reaches() {
    let h = Harness::new(true);
    let tiles = [[0, 0], [1, 0], [0, 1], [1, 1]];
    let mut layer = h.layer(&tiles);
    for &tile in &tiles {
        h.set_tile(&layer, tile, |cell| {
            let base = if cell == [63, 63] { prewet(1.6, 0.2) } else { prewet(1.5, 0.) };
            Cell { deposit: [0., 0., 0., 2.], ..base }
        });
    }
    let fields = |layer: &WetLayer, tile| h.tile_rgba(layer, 0, tile).into_iter().zip(h.tile_rgba(layer, 2, tile)).collect::<Vec<_>>();
    let before: Vec<_> = tiles.iter().map(|&tile| fields(&layer, tile)).collect();
    h.steps(&mut layer, 0..1, TRANSPORT);
    let p_flat = 1. - f32::from(255 - paper_u8(128)) / 255.;
    let cap = 0.7 + 0.6 * (1. - p_flat);
    for ((&tile, before), borders) in tiles.iter().zip(before).zip([1 | 2 | 16, 4 | 2 | 32, 1 | 8 | 128, 0]) {
        let channel_span = |d: [f32; 3]| {
            d.into_iter().fold(0f32, f32::max) + d.into_iter().map(|v| -v).fold(0f32, f32::max)
        };
        let largest = fields(&layer, tile).into_iter().zip(before).map(|((state, deposit), (was, deposited))| {
            let phi0 = smoothstep(0.6, 1., was[0] / cap);
            let phi1 = smoothstep(0.6, 1., state[0] / cap);
            let sf0 = phi0 * (1. + 0.3 * (was[0] / cap).clamp(0., 1.));
            let sf1 = phi1 * (1. + 0.3 * (state[0] / cap).clamp(0., 1.));
            let d_sus = channel_span([1, 2, 3].map(|c| state[c] * sf1 - was[c] * sf0));
            let d_dep = channel_span([0, 1, 2].map(|c| (deposit[c] + state[c + 1] * (1. - phi1)) - (deposited[c] + was[c + 1] * (1. - phi0))));
            let ext0 = deposited[3].max((was[0] / cap).min(2.));
            let ext1 = deposit[3].max((state[0] / cap).min(2.));
            let d_cov = ((1.4 * ext1).clamp(0., 1.) - (1.4 * ext0).clamp(0., 1.)).abs();
            let d_wt = (ext1.clamp(0., 1.) - ext0.clamp(0., 1.)).abs();
            d_sus + 1.8 * d_dep + 9.4 * d_cov + 4. * d_wt
        }).fold(0f32, f32::max);
        let [_, _, change, flags, _] = h.activity(&layer, layer.slot(tile).unwrap());
        let reported = f32::from_bits(change);
        assert!(reported >= largest && reported - largest <= largest * 2e-3 + 1e-6, "tile {tile:?}: {reported} vs {largest}");
        assert_eq!(flags, borders, "tile {tile:?}");
    }
}

#[test]
fn an_epsilon_change_moves_the_bake_by_at_most_half_an_8_bit_step() {
    let h = Harness::new(false);
    let tiles = [[0, 0], [1, 0], [0, 1], [1, 1]];
    let baked = |perturb: fn(&mut Cell)| {
        let mut layer = h.layer(&tiles);
        for &tile in &tiles {
            h.set_tile(&layer, tile, |[x, y]| {
                let mut cell = painted(x as i32, y as i32);
                perturb(&mut cell);
                cell
            });
        }
        tiles.map(|tile| bake_page(&h, &mut layer, tile))
    };
    let before = baked(|_| {});
    const EPS: f32 = super::wet::EPSILON;
    type Perturb = (&'static str, fn(&mut Cell));
    let cases: [Perturb; 4] = [
        ("suspended", |cell| for v in &mut cell.state[1..] { *v += EPS / 1.8; }),
        ("deposit", |cell| for v in &mut cell.deposit[..3] { *v += EPS / 1.8; }),
        ("extent", |cell| cell.deposit[3] += EPS / 18.),
        ("water", |cell| cell.state[0] += EPS / 4.),
    ];
    for (name, perturb) in cases {
        let after = baked(perturb);
        let moved = before.iter().flatten().zip(after.iter().flatten()).flat_map(|(a, b)| (0..4).map(move |c| (a[c] - b[c]).abs())).fold(0f32, f32::max);
        assert!(moved * 255. <= 0.5, "an epsilon {name} change moved the bake by {} 8-bit steps", moved * 255.);
    }
}

#[test]
fn fixed_60hz_clock_produces_identical_fields_across_display_rates_and_switches() {
    let h = Harness::new(false);
    let tiles = [[0, 0], [1, 0], [2, 0]];
    let run_schedule = |schedule: &[(u32, u64)], strain: u8| -> (Vec<Vec<u8>>, [f64; 4], u64, bool) {
        let mut layer = h.layer(&tiles);
        for &tile in &tiles {
            h.set_tile(&layer, tile, |[x, y]| {
                let in_bloom = (12..44).contains(&x) && (16..48).contains(&y);
                let w = if in_bloom { 1.8 } else { 1.3 };
                let dye = if in_bloom { 0.8 } else { 0. };
                let u = if in_bloom { 0.2 } else { 0. };
                Cell {
                    state: [w, dye, dye * 0.5, 0.],
                    pops: [w / 6. * (1. + 3. * u), w / 6., w / 6. * (1. - 3. * u), w / 6.],
                    deposit: [0., 0., 0., w],
                    word: u32::MAX,
                }
            });
        }
        let mut timeline = Timeline::default();
        timeline.start(0);
        let mut seg_start_ns = 0u64;
        for &(hz, frames) in schedule {
            for frame in 1..=frames {
                let now_ns = seg_start_ns + frame * 1_000_000_000 / u64::from(hz);
                let due = timeline.due_paced(
                    now_ns + 4_000_000,
                    strain,
                    super::timeline::MAX_STEPS_PER_FRAME,
                    1,
                    1_000_000_000 / u64::from(hz),
                );
                for _ in 0..due {
                    let tick = timeline.tick(0);
                    h.run(|encoder| h.step(encoder, &mut layer, tick, Look::default()));
                    timeline.advance();
                }
            }
            seg_start_ns += frames * 1_000_000_000 / u64::from(hz);
        }
        let mut fields = Vec::with_capacity(tiles.len() * 4);
        for &t in &tiles {
            for f in 0..4 {
                fields.push(h.tile_field(&layer, f, t));
            }
        }
        (fields, h.totals(&layer, &tiles), timeline.paper(), timeline.tick(0).grow)
    };

    let ref_60 = run_schedule(&[(60, 60)], 0);
    assert_eq!(ref_60.2, 360, "60 reference steps advance one paper second");
    for &(hz, frames) in &[(30u32, 30u64), (45, 45), (90, 90), (120, 120)] {
        let got = run_schedule(&[(hz, frames)], 0);
        assert_eq!(got.2, ref_60.2, "{hz} Hz paper time");
        assert_eq!(got.3, ref_60.3, "{hz} Hz growth phase");
        assert_eq!(got.1, ref_60.1, "{hz} Hz mass");
        assert!(got.0 == ref_60.0, "{hz} Hz fields match 60 Hz bit-for-bit");
    }
    let switched = run_schedule(&[(30, 10), (120, 40), (45, 15)], 0);
    assert_eq!(switched.2, ref_60.2, "30->120->45 paper time");
    assert_eq!(switched.3, ref_60.3, "30->120->45 growth phase");
    assert_eq!(switched.1, ref_60.1, "30->120->45 mass");
    assert!(switched.0 == ref_60.0, "30->120->45 fields match 60 Hz bit-for-bit");

    let strained = run_schedule(&[(60, 80)], 1);
    assert_eq!(strained.2, ref_60.2, "dropping 1 in 4 due ticks over 80 frames yields 60 paper ticks");
    assert_eq!(strained.3, ref_60.3, "strained growth phase matches at equal paper time");
    assert!(strained.0 == ref_60.0, "dropped ticks advance neither paper time nor drying");
}

#[test]
fn the_timeline_runs_due_steps_and_drops_what_it_cannot_catch_up() {
    let ms = 1_000_000u64;
    let mut timeline = Timeline::default();
    assert_eq!(timeline.due(5_000 * ms), 0);
    timeline.start(1_000 * ms);
    timeline.start(1_003 * ms);
    assert_eq!(timeline.seal(), Some(1_000 * ms));
    assert_eq!(timeline.due(1_016 * ms), 0);
    assert_eq!(timeline.next_due(), Some(1_000 * ms + 16_666_667));
    assert_eq!({ timeline }.due(1_000 * ms + 16_666_666), 0);
    assert_eq!(timeline.due(1_034 * ms), 2);
    for grow in [true, false] {
        assert_eq!(timeline.tick(0), Tick { grow });
        timeline.advance();
    }
    assert_eq!(timeline.seal(), Some(1_033_333_334));
    assert_eq!(timeline.due(1_034 * ms), 0);
    assert_eq!(timeline.due(2_000 * ms), 2);
    assert_eq!(timeline.seal(), Some(1_966_666_667));
    timeline.advance();
    timeline.advance();
    assert_eq!(timeline.due(2_000 * ms), 0);
    assert_eq!(timeline.paper(), 4 * 6, "four reference 60 Hz steps");
    timeline.stop();
    timeline.start(3_000 * ms);
    assert_eq!((timeline.tick(0), timeline.paper()), (Tick { grow: true }, 4 * 6));
    assert_eq!(timeline.due(3_017 * ms), 1);
}

#[test]
fn each_step_is_due_at_the_instant_the_timeline_names() {
    let mut timeline = Timeline::default();
    timeline.start(7);
    for _ in 0..60 {
        let due = timeline.next_due().unwrap();
        assert_eq!({ timeline }.due(due - 1), 0);
        assert_eq!(timeline.due(due), 1);
        timeline.advance();
    }
    assert_eq!(timeline.seal(), Some(1_000_000_007));
}

#[test]
fn growth_comes_every_fifteenth_of_a_second_of_paper_time() {
    let mut timeline = Timeline::default();
    let grown: Vec<u64> = (0..60).filter(|_| { let grow = timeline.tick(0).grow; timeline.advance(); grow }).collect();
    assert_eq!(grown, (0..15).map(|i| i * 4).collect::<Vec<_>>());
}

struct Scene<'a> {
    cells: &'a dyn Fn(i32, i32) -> Cell,
    codes: &'a dyn Fn(i32, i32) -> u32,
    paper: &'a dyn Fn(i32, i32) -> f32,
    resident: [i32; 2],
    doc: [i32; 2],
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

fn oracle_extent(scene: &Scene, x: i32, y: i32) -> f32 {
    let cx = x.clamp(0, scene.doc[0] - 1);
    let cy = y.clamp(0, scene.doc[1] - 1);
    if !(0..scene.resident[0]).contains(&cx) || !(0..scene.resident[1]).contains(&cy) { return 0.; }
    let c = (scene.cells)(cx, cy);
    let p = 1. - ((scene.codes)(cx, cy) & 255) as f32 / 255.;
    let cap = 0.7 + 0.6 * (1. - p);
    (1.4 * c.deposit[3].max((c.state[0] / cap).min(2.))).clamp(0., 1.)
}

fn oracle_reach(scene: &Scene, x: i32, y: i32) -> f32 {
    let cx = x.clamp(0, scene.doc[0] - 1);
    let cy = y.clamp(0, scene.doc[1] - 1);
    let x0 = (cx - 4).max(0);
    let x1 = (cx + 4).min(scene.doc[0] - 1);
    let y0 = (cy - 4).max(0);
    let y1 = (cy + 4).min(scene.doc[1] - 1);
    let w = (x1 - x0 + 1) as usize;
    let h = (y1 - y0 + 1) as usize;
    let mut cur: Vec<f32> = (y0..=y1).flat_map(|gy| (x0..=x1).map(move |gx| oracle_extent(scene, gx, gy))).collect();
    let blur_once = |src: &[f32]| -> Vec<f32> {
        let mut hpass = vec![0f32; w * h];
        for r in 0..h {
            for c in 0..w {
                let l = if c == 0 { 0 } else { c - 1 };
                let ri = if c + 1 == w { c } else { c + 1 };
                hpass[r * w + c] = (src[r * w + l] + 2. * src[r * w + c] + src[r * w + ri]) * 0.25;
            }
        }
        let mut dst = vec![0f32; w * h];
        for r in 0..h {
            let u = if r == 0 { 0 } else { r - 1 };
            let d = if r + 1 == h { r } else { r + 1 };
            for c in 0..w {
                dst[r * w + c] = (hpass[u * w + c] + 2. * hpass[r * w + c] + hpass[d * w + c]) * 0.25;
            }
        }
        dst
    };
    let idx = (cy - y0) as usize * w + (cx - x0) as usize;
    cur = blur_once(&cur);
    let b1 = cur[idx];
    for _ in 0..3 { cur = blur_once(&cur); }
    cur[idx].max(0.9 * b1)
}

fn paint_oracle(scene: &Scene, pixel: [i32; 2], base: [f32; 4]) -> [f32; 4] {
    let raw_pos = [(pixel[0] as f32 + 0.5) / 4. - 0.5, (pixel[1] as f32 + 0.5) / 4. - 0.5];
    let gpos = [raw_pos[0].clamp(0., (scene.doc[0] - 1) as f32), raw_pos[1].clamp(0., (scene.doc[1] - 1) as f32)];
    let o0 = [gpos[0].floor() as i32, gpos[1].floor() as i32];
    let o1 = [(o0[0] + 1).min(scene.doc[0] - 1), (o0[1] + 1).min(scene.doc[1] - 1)];
    let f = [gpos[0] - o0[0] as f32, gpos[1] - o0[1] as f32];
    let own = (scene.cells)(pixel[0] / 4, pixel[1] / 4).word;
    let level = ((own >> (2 * ((pixel[1] % 4) * 4 + pixel[0] % 4))) & 3) as f32 / 3.;
    let mut t = [1f32; 3];
    if level > 0. {
        let mut cover = 0.;
        let (mut dep, mut sus, mut p_up, mut wt_sum) = ([0f32; 3], [0f32; 3], 0f32, 0f32);
        for (x, y, weight) in [
            (o0[0], o0[1], (1. - f[0]) * (1. - f[1])),
            (o1[0], o0[1], f[0] * (1. - f[1])),
            (o0[0], o1[1], (1. - f[0]) * f[1]),
            (o1[0], o1[1], f[0] * f[1]),
        ] {
            cover += weight * oracle_reach(scene, x, y);
            let p = 1. - ((scene.codes)(x, y) & 255) as f32 / 255.;
            p_up += weight * p;
            if !(0..scene.resident[0]).contains(&x) || !(0..scene.resident[1]).contains(&y) { continue; }
            let c = (scene.cells)(x, y);
            let cap = 0.7 + 0.6 * (1. - p);
            let ext = c.deposit[3].max((c.state[0] / cap).min(2.));
            let wt = weight * ext.clamp(0., 1.);
            let phi = smoothstep(0.6, 1.0, c.state[0] / cap);
            let wet_gain = 1. + 0.3 * (c.state[0] / cap).clamp(0., 1.);
            for i in 0..3 {
                dep[i] += wt * (c.deposit[i] + c.state[i + 1] * (1. - phi));
                sus[i] += wt * (c.state[i + 1] * phi * wet_gain);
            }
            wt_sum += wt;
        }
        let pixel_h = (scene.paper)(pixel[0], pixel[1]);
        let alpha = smoothstep(0.42, 0.58, cover + 0.35 * (pixel_h - 0.5)) * level;
        if alpha > 0. {
            let norm = wt_sum.max(1e-3);
            let gran_g = 0.5 * 1.28f32;
            let gran = (1. + gran_g * (0.5 - pixel_h)) / (1. + gran_g * (0.5 - p_up)).max(1e-3);
            t = std::array::from_fn(|i| {
                let density = (dep[i] / norm) * gran + sus[i] / norm;
                1. + alpha * ((-density).exp() - 1.)
            });
        }
    }
    let minimum = t[0].min(t[1]).min(t[2]);
    let clear = 1. - base[3];
    [base[0] * t[0] + clear * (t[0] - minimum), base[1] * t[1] + clear * (t[1] - minimum), base[2] * t[2] + clear * (t[2] - minimum), base[3] + clear * (1. - minimum)]
}

fn painted(x: i32, y: i32) -> Cell {
    let w = 0.4 + 0.12 * ((x * 7 + y * 3) % 11) as f32;
    Cell {
        state: [w, 0.02 * (x % 5) as f32, 0.03 * (y % 4) as f32, 0.01 * ((x + y) % 7) as f32],
        pops: [0.; 4],
        deposit: [0.05 * ((x * 3 + y) % 9) as f32, 0.02 * ((y * 5) % 7) as f32, 0.04 * (x % 3) as f32, (0.6 + 0.1 * ((x + y) % 8) as f32).min(2.)],
        word: [u32::MAX, 0x5555_5555, 0, 0xAAAA_0F0F][((x + 2 * y) % 4) as usize],
    }
}

fn base_of(x: u32, y: u32) -> [f32; 4] { let a = ((x * 13 + y * 7) % 17) as f32 / 16.; [0.3 * a, 0.5 * a, 0.2 * a, a] }

fn bake_page(h: &Harness, layer: &mut WetLayer, tile: [u32; 2]) -> Vec<[f32; 4]> {
    let base = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
    upload_page(&h.r, &base, &(0..PAGE_SIZE * PAGE_SIZE).flat_map(|i| base_of(i % PAGE_SIZE, i / PAGE_SIZE)).flat_map(f32::to_le_bytes).collect::<Vec<u8>>());
    let out = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
    h.run_with_uploads(|encoder, uploads| layer.bake(encoder, uploads, tile, Some(&base.create_view(&Default::default())), &out.create_view(&Default::default()), false).unwrap());
    float_pixels(&h.r, &out)
}

fn bake_bits(h: &Harness, layer: &mut WetLayer, tile: [u32; 2], base: Option<&wgpu::TextureView>, out: (&wgpu::Texture, &wgpu::TextureView), alpha_locked: bool)
    -> Vec<[u32; 4]> {
    let seed: Vec<u8> = std::iter::repeat_n([0.25f32, 0.5, 0.75, 1.], (PAGE_SIZE * PAGE_SIZE) as usize).flatten().flat_map(f32::to_le_bytes).collect();
    upload_page(&h.r, out.0, &seed);
    h.run_with_uploads(|encoder, uploads| layer.bake(encoder, uploads, tile, base, out.1, alpha_locked).unwrap());
    float_pixels(&h.r, out.0).into_iter().map(|pixel| pixel.map(f32::to_bits)).collect()
}

#[test]
fn an_empty_base_bakes_the_pixels_a_zero_base_bakes_with_and_without_alpha_lock() {
    let h = Harness::new(false);
    let tiles = [[0, 0], [1, 0]];
    let mut layer = h.layer(&tiles);
    let blocks = |[x, y]: [u32; 2]| { let cell = painted(x as i32, y as i32); Cell { word: if (x / 4 + y / 4) % 2 == 0 { 0 } else { cell.word }, ..cell } };
    for &tile in &tiles { h.set_tile(&layer, tile, blocks); }
    let zero = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float).create_view(&Default::default());
    let populated = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
    upload_page(&h.r, &populated, &(0..PAGE_SIZE * PAGE_SIZE).flat_map(|i| base_of(i % PAGE_SIZE, i / PAGE_SIZE)).flat_map(f32::to_le_bytes).collect::<Vec<u8>>());
    let populated = populated.create_view(&Default::default());
    let out = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
    let view = out.create_view(&Default::default());
    for alpha_locked in [false, true] {
        for tile in tiles {
            let over = bake_bits(&h, &mut layer, tile, Some(&populated), (&out, &view), alpha_locked);
            let empty = bake_bits(&h, &mut layer, tile, None, (&out, &view), alpha_locked);
            assert!(over != empty, "tile {tile:?} with alpha lock {alpha_locked} shows its populated base");
            assert!(empty == bake_bits(&h, &mut layer, tile, Some(&zero), (&out, &view), alpha_locked), "tile {tile:?} with alpha lock {alpha_locked}");
            for [x, y] in [[9, 2], [1, 5], [10, 17], [17, 6]] {
                assert_eq!(empty[y * PAGE_SIZE as usize + x], [0; 4], "unpainted pixel ({x}, {y}) of tile {tile:?} with alpha lock {alpha_locked} is +0");
            }
        }
    }
}

#[test]
fn a_frames_steps_their_growth_and_its_bakes_share_one_compute_pass() {
    let h = Harness::new(true);
    let tiles = [[0, 0], [1, 0], [0, 1], [1, 1]];
    let mut layer = h.layer(&tiles);
    h.run_with_uploads(|encoder, uploads| layer.prepare(encoder, uploads).unwrap());
    let pages: Vec<_> = (0..5).map(|_| page_texture(&h.r, wgpu::TextureFormat::Rgba32Float).create_view(&Default::default())).collect();
    let passes = h.run_with_uploads(|encoder, uploads| {
        for serial in 0..2 { layer.step(encoder, uploads, tick(serial)).unwrap(); }
        for (tile, out) in tiles.iter().zip(&pages[1..]) { layer.bake(encoder, uploads, *tile, Some(&pages[0]), out, false).unwrap(); }
        encoder.pass_count()
    });
    assert_eq!(passes, 1, "two steps, a growth and four bakes");
}

#[test]
fn the_bake_lays_the_paint_function_over_the_layer_across_seams_on_varying_paper() {
    let h = Harness::new(false);
    let tiles = [[0, 0], [1, 0], [0, 1], [1, 1]];
    for extent in [[512, 512], [1 << 16, 1 << 16]] {
        let mut layer = h.layer_in(&tiles, extent);
        for &tile in &tiles { h.set_tile(&layer, tile, |[x, y]| painted(x as i32, y as i32)); }
        let pages: Vec<Vec<[f32; 4]>> = tiles.iter().map(|&tile| bake_page(&h, &mut layer, tile)).collect();
        let codes: Vec<Vec<u32>> = tiles.iter().map(|&tile| h.link_codes(&layer, tile)).collect();
        let papers: Vec<Vec<u8>> = tiles.iter().map(|&tile| h.paper_pixels(&layer, tile)).collect();
        let paper_at = |x: i32, y: i32| -> u8 {
            let tile = (y / 256 * 2 + x / 256) as usize;
            let (lx, ly) = ((x % 256) as usize, (y % 256) as usize);
            papers[tile][((ly / 4) * 256 + (lx / 4) * 4 + (ly % 4)) * 4 + (lx % 4)]
        };
        if extent == [512, 512] {
            for y in 0..512 {
                for x in 0..512 {
                    let stored = paper_at(x, y);
                    let want = paper_u8(texel((x % 64) as f32, (y % 64) as f32));
                    assert!((i32::from(stored) - i32::from(want)).abs() <= 1, "paper {x},{y}: stored {stored} vs {want}");
                }
            }
            for (codes, tile) in codes.iter().zip(tiles) {
                for (i, code) in codes.iter().enumerate() {
                    let (x, y) = (tile[0] * 64 + i as u32 % 64, tile[1] * 64 + i as u32 / 64);
                    let sum: u32 = (0..16).map(|p| u32::from(paper_at((x * 4 + p % 4) as i32, (y * 4 + p / 4) as i32))).sum();
                    let exact = 255. - sum as f32 / 16.;
                    let accepted = if exact.fract() == 0.5 { [exact.floor(), exact.ceil()] } else { [exact.round(); 2] };
                    assert!(accepted.contains(&((code & 255) as f32)), "cell {x},{y}: code {} for {exact}", code & 255);
                }
            }
        }
        let scene = Scene {
            cells: &painted,
            codes: &|x, y| {
                let (wx, wy) = (x.rem_euclid(128), y.rem_euclid(128));
                codes[(wy / 64 * 2 + wx / 64) as usize][((wy % 64) * 64 + wx % 64) as usize]
            },
            paper: &|x, y| f32::from(paper_at(x, y)) / 255.,
            resident: [128, 128],
            doc: [extent[0].div_ceil(4) as i32, extent[1].div_ceil(4) as i32],
        };
        for (page, tile) in pages.iter().zip(tiles) {
            for y in [0u32, 1, 3, 101, 254, 255] {
                for x in [0u32, 1, 2, 5, 130, 254, 255] {
                    let expected = paint_oracle(&scene, [(tile[0] * 256 + x) as i32, (tile[1] * 256 + y) as i32], base_of(x, y));
                    let got = page[(y * PAGE_SIZE + x) as usize];
                    for c in 0..4 { assert!((got[c] - expected[c]).abs() < 2e-4, "extent {extent:?} tile {tile:?} pixel {x},{y}: {got:?} vs {expected:?}"); }
                }
            }
        }
    }
}

#[test]
fn an_empty_or_excluded_neighbour_does_not_change_the_baked_paint() {
    let h = Harness::with_paper([512, 256], |x, _| if x < 256 { 255 } else { 0 });
    let edge = |[x, _]: [u32; 2]| if x == 63 { Cell { deposit: [1.; 4], ..prewet(1.2, 0.1) } } else { Cell { word: 0, ..prewet(0., 0.) } };
    let mut alone = h.layer(&[[0, 0]]);
    h.set_tile(&alone, [0, 0], edge);
    let before = bake_page(&h, &mut alone, [0, 0]);
    h.add(&mut alone, &[[1, 0]]);
    assert_eq!(bake_page(&h, &mut alone, [0, 0]), before);

    let white = Harness::with_paper([64, 64], |_, _| 255);
    let column = |x: i32, _: i32| if x == 64 { Cell { deposit: [1.; 4], ..prewet(1.2, 0.1) } } else { Cell { word: 0, ..prewet(0., 0.) } };
    for extent in [[260, 256], [1 << 16, 256]] {
        let mut layer = white.layer_in(&[[0, 0], [1, 0]], extent);
        white.set_tile(&layer, [1, 0], |[x, y]| column(x as i32, y as i32));
        let page = bake_page(&white, &mut layer, [1, 0]);
        let white_u8 = white.paper_pixels(&layer, [1, 0])[0];
        assert!((i32::from(white_u8) - i32::from(paper_u8(255))).abs() <= 1, "white paper {white_u8}");
        let white_code = u32::from(255 - white_u8);
        let white_h = f32::from(white_u8) / 255.;
        let scene = Scene {
            cells: &column,
            codes: &|_, _| white_code,
            paper: &|_, _| white_h,
            resident: [128, 64],
            doc: [extent[0].div_ceil(4) as i32, extent[1].div_ceil(4) as i32],
        };
        for x in [0u32, 2, 3, 4] {
            let expected = paint_oracle(&scene, [256 + x as i32, 7], base_of(x, 7));
            let got = page[(7 * PAGE_SIZE + x) as usize];
            for c in 0..4 { assert!((got[c] - expected[c]).abs() < 1e-3, "extent {extent:?} pixel {x}: {got:?} vs {expected:?}"); }
        }
    }
}

#[test]
fn a_released_neighbour_leaves_its_seam_as_an_empty_edge_does() {
    let h = Harness::new(true);
    let half_wet = |[x, _]: [u32; 2]| Cell { word: 0, ..prewet(if x < 32 { 1.6 } else { 0. }, 0.3) };
    let mut alone = h.layer(&[[0, 0]]);
    let mut released = h.layer(&[[0, 0], [1, 0]]);
    h.set_tile(&alone, [0, 0], half_wet);
    h.set_tile(&released, [0, 0], half_wet);
    h.set_tile(&released, [1, 0], |_| prewet(1.75, 0.3));
    bake_page(&h, &mut released, [0, 0]);
    released.release([1, 0]);
    for layer in [&mut alone, &mut released] { h.steps(layer, 0..8, TRANSPORT); }
    for field in 0..4 { assert_eq!(h.tile_field(&alone, field, [0, 0]), h.tile_field(&released, field, [0, 0]), "field {field}"); }
}

#[test]
fn a_closed_gate_keeps_pigment_and_an_open_one_takes_its_share() {
    for (sum_word, open) in [(0x6AAu32, false), (0xAAA, true)] {
        let h = Harness::new(true);
        let mut layer = h.layer(&[[0, 0]]);
        h.set_tile(&layer, [0, 0], |[x, y]| match (x, y) {
            (32, 32) => prewet(1.5, 0.5),
            (33, 32) => Cell { word: sum_word, ..prewet(1.5, 0.) },
            _ => prewet(1.5, 0.),
        });
        h.steps(&mut layer, 0..1, TRANSPORT);
        let cells = h.tile_rgba(&layer, 0, [0, 0]);
        let paper_h = f32::from(paper_u8(128)) / 255.;
        let cap = 0.7 + 0.6 * (1. - paper_h);
        let film = (1.5 - cap).max(0.);
        let conc = 0.5 / 1.5;
        let c_mean = 0.5 * 3. * conc;
        let disp = (0.005 * film.min(0.8) + 0.02 * (film / 0.3).min(1.).powi(3) / (1. + 2. * c_mean)).min(0.2 * 1.5);
        let share = disp * conc;
        let received = cells[32 * 64 + 33][1];
        assert!(if open { (received - share).abs() < 5e-6 } else { received == 0. }, "gate open {open}: received {received}, share {share}");
        let total: f32 = cells.iter().map(|c| c[1]).sum();
        assert!((total - 0.5).abs() < 1e-6, "{total}");
    }
}

#[test]
fn repeated_injection_never_lets_moving_water_exceed_the_water() {
    let h = Harness::with_paper([64, 64], |_, _| 255);
    let mut layer = h.layer(&[[0, 0]]);
    h.set_tile(&layer, [0, 0], |_| Cell { state: [0.125, 0., 0., 0.], pops: [0.0395813, 0.02082825, 0.00208282, 0.02082825], deposit: [0.; 4], word: u32::MAX });
    let dab = SimpleDab { center: [128., 128.], radii: [400.; 2], rotation: [1., 0.], hardness: 1., water: 0.125 + 15. / 16. * 2f32.powi(-13), absorbance: [0.; 3], pickup: 1., flow: 1. };
    let (init, tip, gpu) = simple_brush_and_dabs(&[dab]).unwrap();
    h.run_with_uploads(|encoder, uploads| {
        layer.open_brush(encoder, uploads, 0, &init, tip).unwrap();
        for _ in 0..700 { layer.inject_stroke(encoder, uploads, 0, &gpu, false, false).unwrap(); }
    });
    h.assert_mobile_water_fits(&layer, &[[0, 0]]);
}

#[test]
fn a_tiny_deposit_onto_heavy_paint_stays_within_the_f32_rounding_bound() {
    let h = Harness::new(true);
    let tiles = [[0, 0], [1, 0], [0, 1], [1, 1]];
    let mut layer = h.layer(&tiles);
    let suspended = 4.7e-5;
    for &tile in &tiles { h.set_tile(&layer, tile, |_| Cell { state: [0.1875, suspended, suspended, suspended], pops: [0.03125; 4], deposit: [8., 8., 8., 0.], word: u32::MAX }); }
    let before = h.totals(&layer, &tiles);
    h.steps(&mut layer, 0..600, Look { drying: 0., rewet_lift: 0., ..Look::default() });
    let after = h.totals(&layer, &tiles);
    for c in 0..4 { assert!(((after[c] - before[c]) / before[c]).abs() < 600. * 2f64.powi(-24), "channel {c}: {before:?} -> {after:?}"); }
}

#[test]
fn a_full_core_dab_raises_only_the_documented_selected_levels() {
    let h = Harness::new(true);
    let tiles = [[0, 0], [1, 0]];
    let dab = SimpleDab { center: [200., 128.], radii: [90.; 2], rotation: [1., 0.], hardness: 1., water: 0.6, absorbance: [0.5; 3], pickup: 1., flow: 1. };
    let mut whole = h.layer_in(&tiles, [258, 256]);
    h.inject(&mut whole, &[dab]);
    assert_eq!(h.words(&whole, [0, 0])[32 * 64 + 40], u32::MAX, "an unselected core inside the document fills every level");
    let flat_cap = 0.7 + 0.6 * (1. - 128. / 255.);
    assert!((h.tile_rgba(&whole, 0, [0, 0])[32 * 64 + 40][0] - dab.water * flat_cap).abs() < 1e-5, "an unselected core inside the document takes the dab's water");
    assert_eq!(h.words(&whole, [1, 0])[32 * 64], 0x0F0F_0F0F, "the core across the document edge fills only its documented half");
    let header = [0u32, 0, 260, 256, 0, 2, 0, 0];
    let bytes: Vec<u8> = header.into_iter().chain(std::iter::repeat_n(0x8080_8080, 65 * 256)).flat_map(u32::to_le_bytes).collect();
    let selection = h.r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: &bytes, usage: wgpu::BufferUsages::STORAGE });
    let mut selected = h.layer_in(&tiles, [258, 256]);
    selected.select(Some(&selection));
    h.inject(&mut selected, &[dab]);
    assert_eq!(h.words(&selected, [0, 0])[32 * 64 + 40], 0x5555_5555, "a half-selected core takes the selected level");
}

#[test]
fn growth_leaves_out_tiles_a_sample_proved_dry_and_writes_the_words_a_full_dispatch_writes() {
    let h = Harness::new(false);
    let tiles = [[0, 0], [1, 0], [2, 0], [3, 0], [4, 0]];
    let (mut skipping, mut full) = (h.layer(&tiles), h.layer(&tiles));
    let slots: Vec<u32> = tiles.iter().map(|&tile| skipping.slot(tile).unwrap()).collect();
    let same = |skipping: &WetLayer, full: &WetLayer, serial: u64| for (&tile, &slot) in tiles.iter().zip(&slots) {
        assert!(h.padded(skipping, tile) == h.padded(full, tile), "tile {tile:?} after tick {serial}");
        assert_eq!(h.activity(skipping, slot), h.activity(full, slot), "tile {tile:?} after tick {serial}");
    };
    for layer in [&mut skipping, &mut full] {
        h.inject(layer, &[SimpleDab { water: 2.8, flow: 1., ..wash([200., 128.], 46.) }]);
        h.steps(layer, 1..3, FLOOD);
    }
    assert_eq!(quiet(&h, &mut skipping), slots[1..].iter().copied().collect(), "the sample sees water only in the painted tile");
    h.run(|encoder| full.sample(encoder));
    for layer in [&mut skipping, &mut full] { h.steps(layer, 3..5, FLOOD); }
    assert_eq!(skipping.growing.listed(), slots, "the first growth tick that proves tiles dry still grows them");
    assert_eq!(mirrored(&skipping), slots[2..].iter().copied().collect(), "the first growth tick proves the three far tiles dry");
    same(&skipping, &full, 4);
    let before = h.words(&full, [3, 0]);
    for layer in [&mut skipping, &mut full] { h.inject(layer, &[SimpleDab { water: 2.8, flow: 1., ..wash([4.5 * 256., 128.], 115.) }]); }
    for serial in 5..57 {
        for layer in [&mut skipping, &mut full] { h.steps(layer, serial..serial + 1, FLOOD); }
        if !tick(serial).grow { continue; }
        same(&skipping, &full, serial);
        assert_eq!(skipping.growing.listed(), [&slots[..2], &slots[3..]].concat(), "only the tile between the two fronts is left out at tick {serial}");
        assert_eq!(mirrored(&skipping), [slots[2]].into(), "only the tile between the two fronts stays proved dry at tick {serial}");
    }
    assert!(h.words(&full, [3, 0]) != before, "the new front grows the tile next to the one left out");
    assert!(h.tile_rgba(&full, 0, [1, 0]).iter().any(|cell| cell[0] > 0.), "the first front reaches the tile on the other side");
}

#[test]
fn a_tile_that_grew_at_the_last_growth_tick_grows_once_more_before_growth_leaves_it_out() {
    const PARCHING: Look = Look { drying: 1000., ..FLOOD };
    let h = Harness::new(false);
    let (mut skipping, mut full) = (h.layer(&[[0, 0]]), h.layer(&[[0, 0]]));
    let slot = skipping.slot([0, 0]).unwrap();
    for layer in [&mut skipping, &mut full] {
        h.inject(layer, &[SimpleDab { water: 1.8, flow: 1., ..wash([128., 128.], 60.) }]);
    }
    let painted = h.words(&full, [0, 0]);
    for layer in [&mut skipping, &mut full] {
        h.steps(layer, 1..5, FLOOD);
        h.steps(layer, 5..7, PARCHING);
        h.run(|encoder| layer.sample(encoder));
        h.steps(layer, 7..8, PARCHING);
    }
    assert!(h.words(&full, [0, 0]) != painted, "the wash grows before it dries");
    assert_eq!(quiet(&h, &mut skipping), [slot].into(), "the wash has dried by the sample");
    h.run(|encoder| full.sample(encoder));
    for serial in 8..13 {
        for layer in [&mut skipping, &mut full] { h.steps(layer, serial..serial + 1, PARCHING); }
        if !tick(serial).grow { continue; }
        assert!(h.padded(&skipping, [0, 0]) == h.padded(&full, [0, 0]), "tick {serial}");
        assert_eq!(skipping.growing.listed(), if serial == 8 { vec![slot] } else { vec![] }, "the dry tile grows at tick 8 and is left out at tick {serial}");
        assert_eq!(mirrored(&skipping), [slot].into(), "the dry tile is proved dry at tick {serial}");
    }
    for layer in [&mut skipping, &mut full] { h.inject(layer, &[wash([128., 128.], 30.)]); }
    let before = crate::test_support::PassCounts::snapshot();
    for layer in [&mut skipping, &mut full] { h.steps(layer, 13..17, PARCHING); }
    let created = crate::test_support::PassCounts::snapshot().delta(before);
    assert_eq!(skipping.growing.listed(), [slot], "a dab makes the tile grow again at tick 16");
    assert_eq!(created.bind_groups, 0, "a changed grow list reuses the bind groups cached at tick 8");
    assert!(h.padded(&skipping, [0, 0]) == h.padded(&full, [0, 0]), "tick 16");
}

#[test]
fn growth_ticks_recorded_in_one_submission_each_grow_the_tiles_their_own_list_names() {
    const PARCHING: Look = Look { drying: 1000., ..FLOOD };
    let h = Harness::new(false);
    let tiles = [[0, 0], [2, 0]];
    let (mut skipping, mut full) = (h.layer(&tiles), h.layer(&tiles));
    let [dried, inked] = tiles.map(|tile| skipping.slot(tile).unwrap());
    for layer in [&mut skipping, &mut full] {
        h.inject(layer, &[SimpleDab { water: 1.8, flow: 1., ..wash([128., 128.], 60.) }]);
        h.steps(layer, 1..5, FLOOD);
        h.steps(layer, 5..7, PARCHING);
        h.run(|encoder| layer.sample(encoder));
        h.steps(layer, 7..8, PARCHING);
    }
    assert_eq!(quiet(&h, &mut skipping), [dried, inked].into(), "both tiles are dry by the sample");
    h.run(|encoder| full.sample(encoder));
    let same = |skipping: &WetLayer, full: &WetLayer, serial: u64| for tile in tiles {
        assert!(h.padded(skipping, tile) == h.padded(full, tile), "tile {tile:?} after tick {serial}");
    };
    for layer in [&mut skipping, &mut full] {
        h.inject(layer, &[wash([2.5 * 256., 128.], 30.)]);
        h.steps(layer, 8..13, PARCHING);
    }
    same(&skipping, &full, 12);
    assert_eq!(skipping.growing.listed(), [inked], "tick 12 leaves out the tile tick 8 grew in the same submission");
    for layer in [&mut skipping, &mut full] { h.steps(layer, 13..17, PARCHING); }
    same(&skipping, &full, 16);
    assert_eq!(skipping.growing.listed(), [inked], "a later submission leaves the dry tile out");
}

fn mirrored(layer: &WetLayer) -> BTreeSet<u32> {
    layer.dryness.mirrored.iter().enumerate().filter(|&(_, &mirrored)| mirrored).map(|(slot, _)| slot as u32).collect()
}

fn quiet(h: &Harness, layer: &mut WetLayer) -> BTreeSet<u32> {
    let taken = layer.steps();
    let readback = h.run(|encoder| layer.sample(encoder).0);
    let words = h.mapped(&readback);
    readback.unmap();
    let quiet: BTreeSet<u32> = layer.residents().into_iter().map(|(slot, ..)| slot).filter(|&slot| words[slot as usize * ACTIVITY_BYTES as usize..][..4] == [0; 4]).collect();
    layer.observe(taken);
    for &slot in &quiet { layer.quiet(slot); }
    quiet
}

#[test]
fn a_list_that_changes_within_one_submission_grows_each_tick_from_its_own_list() {
    const PARCHING: Look = Look { drying: 1000., ..FLOOD };
    let h = Harness::new(false);
    let tiles = [[0, 0], [2, 0]];
    let (mut skipping, mut full) = (h.layer(&tiles), h.layer(&tiles));
    let [drying, dry] = tiles.map(|tile| skipping.slot(tile).unwrap());
    for layer in [&mut skipping, &mut full] {
        h.inject(layer, &[SimpleDab { water: 1.8, flow: 1., ..wash([128., 128.], 60.) }]);
        h.steps(layer, 1..3, FLOOD);
    }
    assert_eq!(quiet(&h, &mut skipping), [dry].into(), "the first sample sees water only in the painted tile");
    h.run(|encoder| full.sample(encoder));
    for layer in [&mut skipping, &mut full] { h.steps(layer, 3..5, FLOOD); }
    assert_eq!((skipping.growing.listed().to_vec(), mirrored(&skipping)), (vec![drying, dry], [dry].into()), "tick 4 proves only the unpainted tile dry");
    for layer in [&mut skipping, &mut full] {
        h.steps(layer, 5..7, PARCHING);
        h.run(|encoder| layer.sample(encoder));
        h.steps(layer, 7..8, PARCHING);
    }
    assert_eq!(quiet(&h, &mut skipping), [drying, dry].into(), "the wash has dried by the second sample");
    h.run(|encoder| full.sample(encoder));
    for (layer, skips) in [(&mut skipping, true), (&mut full, false)] {
        h.run_with_uploads(|encoder, uploads| {
            layer.set_evaporation(PARCHING.drying);
            layer.step_with_look(encoder, uploads, tick(8), PARCHING.step_look()).unwrap();
            if skips { assert_eq!(layer.growing.listed(), [drying], "tick 8 grows only the tile that dried since tick 4"); }
            inject_simple(layer, encoder, uploads, &[wash([2.5 * 256., 128.], 30.)]).unwrap();
            for serial in 9..13 { layer.step_with_look(encoder, uploads, tick(serial), PARCHING.step_look()).unwrap(); }
        });
    }
    assert_eq!(skipping.growing.listed(), [dry], "tick 12 grows only the tile the dab wet");
    for (tile, slot) in tiles.into_iter().zip([drying, dry]) {
        assert!(h.padded(&skipping, tile) == h.padded(&full, tile), "tile {tile:?} after tick 12");
        assert_eq!(h.activity(&skipping, slot), h.activity(&full, slot), "tile {tile:?} after tick 12");
    }
}

#[test]
fn a_retry_that_needs_the_abandoned_list_grows_from_its_own_upload() {
    const PARCHING: Look = Look { drying: 1000., ..FLOOD };
    let h = Harness::new(false);
    let tiles = [[0, 0], [2, 0]];
    let (mut skipping, mut full) = (h.layer(&tiles), h.layer(&tiles));
    let [dried, inked] = tiles.map(|tile| skipping.slot(tile).unwrap());
    for layer in [&mut skipping, &mut full] {
        h.inject(layer, &[SimpleDab { water: 1.8, flow: 1., ..wash([128., 128.], 60.) }]);
        h.steps(layer, 1..5, FLOOD);
        h.steps(layer, 5..7, PARCHING);
        h.run(|encoder| layer.sample(encoder));
        h.steps(layer, 7..8, PARCHING);
    }
    assert_eq!(quiet(&h, &mut skipping), [dried, inked].into(), "both tiles are dry by the sample");
    h.run(|encoder| full.sample(encoder));
    for layer in [&mut skipping, &mut full] {
        h.steps(layer, 8..9, PARCHING);
        h.inject(layer, &[wash([2.5 * 256., 128.], 30.)]);
    }
    assert_eq!(skipping.growing.listed(), [dried, inked], "tick 8 grows both tiles it first proves dry");
    let phase = skipping.phase();
    let mut abandoned = CommandEncoder::new(&h.r.device, &Default::default());
    for serial in 9..13 { h.step(&mut abandoned, &mut skipping, tick(serial), PARCHING); }
    assert_eq!(skipping.growing.listed(), [inked], "the abandoned tick 12 grows only the tile the dab wet");
    drop(abandoned);
    skipping.set_phase(phase);
    for layer in [&mut skipping, &mut full] { h.steps(layer, 9..13, PARCHING); }
    assert_eq!(skipping.growing.listed(), [inked], "the retried tick 12 grows only the tile the dab wet");
    for (tile, slot) in tiles.into_iter().zip([dried, inked]) {
        assert!(h.padded(&skipping, tile) == h.padded(&full, tile), "tile {tile:?} after tick 12");
        assert_eq!(h.activity(&skipping, slot), h.activity(&full, slot), "tile {tile:?} after tick 12");
    }
}

#[test]
fn a_retry_that_needs_the_last_submitted_list_grows_from_its_own_upload() {
    let h = Harness::new(false);
    let tiles = [[0, 0], [2, 0]];
    let (mut skipping, mut full) = (h.layer(&tiles), h.layer(&tiles));
    let [dry, wet] = tiles.map(|tile| skipping.slot(tile).unwrap());
    for layer in [&mut skipping, &mut full] {
        h.inject(layer, &[SimpleDab { water: 1.8, flow: 1., ..wash([2.5 * 256., 128.], 60.) }]);
        h.steps(layer, 1..3, FLOOD);
    }
    assert_eq!(quiet(&h, &mut skipping), [dry].into(), "the sample sees water only in the painted tile");
    h.run(|encoder| full.sample(encoder));
    for layer in [&mut skipping, &mut full] { h.steps(layer, 3..9, FLOOD); }
    assert_eq!(skipping.growing.listed(), [wet], "tick 8 leaves out the tile tick 4 proved dry");
    let saved = skipping.clone();
    let mut abandoned = CommandEncoder::new(&h.r.device, &Default::default());
    let mut uploads = crate::Uploads::new(&h.r.device, 4096);
    inject_simple(&mut skipping, &mut abandoned, &mut uploads, &[wash([128., 128.], 30.)]).unwrap();
    skipping.set_evaporation(FLOOD.drying);
    for serial in 9..13 { skipping.step_with_look(&mut abandoned, &mut uploads, tick(serial), FLOOD.step_look()).unwrap(); }
    uploads.finish(&abandoned);
    assert_eq!(skipping.growing.listed(), [dry, wet], "the abandoned tick 12 also grows the tile its dab wet");
    drop(abandoned);
    skipping = saved;
    for layer in [&mut skipping, &mut full] { h.steps(layer, 9..13, FLOOD); }
    assert_eq!(skipping.growing.listed(), [wet], "the retried tick 12 grows only the painted tile");
    for (tile, slot) in tiles.into_iter().zip([dry, wet]) {
        assert!(h.padded(&skipping, tile) == h.padded(&full, tile), "tile {tile:?} after tick 12");
        assert_eq!(h.activity(&skipping, slot), h.activity(&full, slot), "tile {tile:?} after tick 12");
    }
}

#[test]
fn a_dab_between_a_sample_and_its_observation_keeps_the_tile_growing() {
    const PARCHING: Look = Look { drying: 1000., ..FLOOD };
    let h = Harness::new(false);
    let (mut skipping, mut full) = (h.layer(&[[0, 0]]), h.layer(&[[0, 0]]));
    let slot = skipping.slot([0, 0]).unwrap();
    for layer in [&mut skipping, &mut full] {
        h.inject(layer, &[SimpleDab { water: 1.8, flow: 1., ..wash([128., 128.], 60.) }]);
        h.steps(layer, 1..5, FLOOD);
        h.steps(layer, 5..7, PARCHING);
        h.run(|encoder| layer.sample(encoder));
        h.steps(layer, 7..8, PARCHING);
    }
    let taken = skipping.steps();
    let readback = h.run(|encoder| skipping.sample(encoder).0);
    h.run(|encoder| full.sample(encoder));
    for layer in [&mut skipping, &mut full] { h.inject(layer, &[SimpleDab { water: 1.8, flow: 1., ..wash([128., 128.], 60.) }]); }
    assert_eq!(h.mapped(&readback)[slot as usize * ACTIVITY_BYTES as usize..][..4], [0; 4], "the wash has dried by the sample");
    readback.unmap();
    skipping.observe(taken);
    skipping.quiet(slot);
    for serial in 8..13 {
        for layer in [&mut skipping, &mut full] { h.steps(layer, serial..serial + 1, FLOOD); }
        if !tick(serial).grow { continue; }
        assert_eq!(skipping.growing.listed(), [slot], "the dab after the sample keeps the tile growing at tick {serial}");
        assert!(h.padded(&skipping, [0, 0]) == h.padded(&full, [0, 0]), "tick {serial}");
    }
}

fn without_dry_tile_culling() -> String {
    let mut source = include_str!("sim.wgsl").to_owned();
    for name in ["tile_is_dry_culled_ro", "tile_is_dry_culled_rw"] {
        let signature = format!("fn {name}(index: u32) -> bool {{");
        let start = source.find(&signature).unwrap() + signature.len();
        let end = start + source[start..].find("\n}").unwrap();
        source.replace_range(start..end, " return false;");
    }
    source
}

#[test]
fn still_dry_step_bypass_matches_full_transport_across_dry_rim_and_settling_cells() {
    let h = Harness::new(false);
    let tiles = [[0, 0], [1, 0], [0, 1], [1, 1]];
    let full_sim = without_dry_tile_culling();
    let look = Look::default();
    let receivers = [[10u32, 80], [20, 80], [30, 80], [40, 80]];
    let fixture = |[x, y]: [u32; 2]| {
        let empty = Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.; 4], word: 0 };
        match [x, y] {
            [2, 20] => Cell { deposit: [f32::from_bits(0x8000_0000), 0., 0., 0.], ..empty },
            [3, 20] => Cell { deposit: [0., f32::from_bits(0x8000_0000), 0., 0.], ..empty },
            [4, 20] => Cell { deposit: [0., 0., f32::from_bits(0x8000_0000), 0.], ..empty },
            [5, 20] => Cell { deposit: [0., 0., 0., f32::from_bits(0x8000_0000)], ..empty },
            [6, 20] => Cell { deposit: [f32::from_bits(0x0000_0001), 0., 0., 0.], ..empty },
            [7, 20] => Cell { deposit: [0., f32::from_bits(0x007F_FFFF), 0., 0.], ..empty },
            [8, 20] => Cell { deposit: [0., 0., f32::from_bits(0x007F_FFFF), 0.], ..empty },
            [9, 20] => Cell { deposit: [f32::from_bits(0x0080_0000), f32::from_bits(0x0080_0000), f32::from_bits(0x0080_0000), 0.], ..empty },
            [10, 20] => Cell { state: [f32::from_bits(0x8000_0000), 0., 0., 0.], ..empty },
            [11, 20] => Cell { pops: [f32::from_bits(0x8000_0000), 0., 0., 0.], ..empty },
            [12, 20] => Cell { deposit: [f32::from_bits(0x0000_0001), f32::from_bits(0x007F_FFFF), f32::from_bits(0x8000_0000), 0.], ..empty },
            [9, 80] => Cell { state: [2.5, 0.4, 0.1, 0.], pops: [0.4, 0., 0., 0.], deposit: [0.; 4], word: u32::MAX },
            [20, 79] => Cell { state: [2.5, 0.1, 0.4, 0.], pops: [0., 0.4, 0., 0.], deposit: [0.; 4], word: u32::MAX },
            [31, 80] => Cell { state: [2.5, 0., 0.1, 0.4], pops: [0., 0., 0.4, 0.], deposit: [0.; 4], word: u32::MAX },
            [40, 81] => Cell { state: [2.5, 0.3, 0.3, 0.1], pops: [0., 0., 0., 0.4], deposit: [0.; 4], word: u32::MAX },
            [10, 80] | [20, 80] | [30, 80] | [40, 80] => Cell { word: u32::MAX, ..empty },
            _ if x < 16 && y < 16 => empty,
            _ if (20..36).contains(&x) && y < 16 => Cell { deposit: [0.4, 0.25, 0.1, 0.], word: u32::MAX, ..empty },
            _ if (48..64).contains(&x) && y < 16 => Cell { deposit: [0.3, 0.15, 0.05, 0.8], word: u32::MAX, ..empty },
            _ if (70..86).contains(&x) && y < 16 => Cell { state: [0., 0.35, 0.2, 0.1], deposit: [0.1, 0.05, 0.02, 0.], word: u32::MAX, ..empty },
            _ if (56..72).contains(&x) && (56..72).contains(&y) => prewet(1.55, 0.4),
            _ => empty,
        }
    };
    let full_p = Arc::new(Pipelines::with_sim(&h.r.device, &h.r.queue, &full_sim, CellPitch::Fine));
    pollster::block_on(h.r.device.compilation().unwrap().prepare_all(full_p.kernels())).unwrap();
    let mut fast = h.layer_in(&tiles, [1 << 16; 2]);
    let mut full = h.layer_with(full_p, &tiles, [1 << 16; 2]);
    for layer in [&mut fast, &mut full] {
        for &tile in &tiles { h.set_tile(layer, tile, fixture); }
    }
    for range in [0..1, 1..24] {
        for layer in [&mut fast, &mut full] { h.steps(layer, range.clone(), look); }
        for &tile in &tiles {
            assert!(h.padded(&fast, tile) == h.padded(&full, tile), "tile {tile:?} after {range:?}");
            assert_eq!(h.activity(&fast, fast.slot(tile).unwrap()), h.activity(&full, full.slot(tile).unwrap()),
                "tile {tile:?} activity after {range:?}");
        }
        if range == (0..1) {
            let tile01 = h.tile_rgba(&fast, 0, [0, 1]);
            for [rx, ry] in receivers {
                let received = tile01[((ry - 64) * 64 + rx) as usize];
                assert!(received[0] > 0., "dry receiver ({rx},{ry}) must receive incoming axis population: {received:?}");
            }
        }
    }
    let settled_dry = h.tile_rgba(&fast, 2, [0, 0])[10 * 64 + 28];
    assert_eq!(settled_dry, [0.4, 0.25, 0.1, 0.], "still dry settled pigment is preserved");
    let peak_cell = h.tile_rgba(&fast, 2, [0, 0])[10 * 64 + 50];
    assert_eq!(peak_cell[3], 0.8, "peak saturation is preserved on dry cells: {peak_cell:?}");
    let settling_state = h.tile_rgba(&fast, 0, [1, 0])[10 * 64 + 10];
    let settling_dep = h.tile_rgba(&fast, 2, [1, 0])[10 * 64 + 10];
    assert_eq!(settling_state, [0.; 4], "dry settling cell clears suspended pigment");
    assert!(settling_dep[0] > 0.4, "dry settling cell moves suspended pigment to deposit: {settling_dep:?}");
}

#[test]
fn unselected_grow_shortcut_matches_masked_path_with_and_without_selection_edge() {
    let h = Harness::new(false);
    let tiles = [[0, 0], [1, 0], [0, 1], [1, 1]];
    let extent = [510, 510];
    let sim = include_str!("sim.wgsl");
    let grow_at = sim.find("fn grow(").expect("sim.wgsl must define fn grow");
    let grow_end = sim[grow_at..].find("\nfn ").map_or(sim.len(), |end| grow_at + end);
    let grow_src = &sim[grow_at..grow_end];
    let needle = "if brush_selection.info.y == 0u {";
    assert_eq!(grow_src.matches(needle).count(), 1, "fn grow must contain one unselected branch");
    let masked_sim = format!("{}{}{}", &sim[..grow_at], grow_src.replacen(needle, "if false {", 1), &sim[grow_end..]);
    let ref_p = Arc::new(Pipelines::with_sim(&h.r.device, &h.r.queue, &masked_sim, CellPitch::Fine));
    pollster::block_on(h.r.device.compilation().unwrap().prepare_all(ref_p.kernels())).unwrap();
    let header = [0u32, 0, 512, 512, 0, 2, 0, 0];
    let row_words: Vec<u32> = (0..128u32).map(|w| {
        let base = w * 4;
        let byte = |x: u32| if x < 248 { 0xFFu32 } else if x == 248 { 0xB0 } else if x == 249 { 0x60 } else if x == 250 { 0x20 } else if x < 264 { 0xAA } else { 0x00 };
        byte(base) | (byte(base + 1) << 8) | (byte(base + 2) << 16) | (byte(base + 3) << 24)
    }).collect();
    let selection_bytes: Vec<u8> = header.into_iter()
        .chain(std::iter::repeat_n(&row_words, 512).flatten().copied())
        .flat_map(u32::to_le_bytes).collect();
    let selection = h.r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None, contents: &selection_bytes, usage: wgpu::BufferUsages::STORAGE,
    });
    let seed = |[x, y]: [u32; 2]| {
        let wet = (56..72).contains(&x) && (56..72).contains(&y) || (x >= 124 && y >= 124);
        let word = match (x + y) % 4 { 0 => 0, 1 => 0x5555_5555, 2 => 0x0303_0000, _ => 0xAAAA_0F0F };
        Cell { word, ..prewet(if wet { 1.5 } else { 0. }, if wet { 0.3 } else { 0. }) }
    };
    for (selected, label) in [(None, "unselected"), (Some(&selection), "selection edge")] {
        let mut fast = h.layer_in(&tiles, extent);
        let mut reference = h.layer_with(ref_p.clone(), &tiles, extent);
        for layer in [&mut fast, &mut reference] {
            layer.select(selected);
            for &tile in &tiles { h.set_tile(layer, tile, seed); }
        }
        let initial: Vec<Vec<u32>> = tiles.iter().map(|&t| h.words(&fast, t)).collect();
        for serial in 0..13 {
            for layer in [&mut fast, &mut reference] { h.steps(layer, serial..serial + 1, FLOOD); }
            if tick(serial).grow {
                assert_eq!(fast.growing.listed(), reference.growing.listed(), "{label} tick {serial} dispatched tiles");
                for &tile in &tiles {
                    assert!(h.padded(&fast, tile) == h.padded(&reference, tile), "{label} tile {tile:?} tick {serial}");
                    assert_eq!(h.activity(&fast, fast.slot(tile).unwrap()), h.activity(&reference, reference.slot(tile).unwrap()),
                        "{label} tile {tile:?} activity tick {serial}");
                }
            }
        }
        let grown: Vec<Vec<u32>> = tiles.iter().map(|&t| h.words(&fast, t)).collect();
        assert_ne!(grown, initial, "{label}: extent must grow during test");
        if selected.is_some() {
            let has_fractional = grown.iter().zip(&initial).flat_map(|(after, before)| after.iter().zip(before))
                .any(|(&after, &before)| after != before && (0..16).any(|bit| {
                    let old = (before >> (2 * bit)) & 3;
                    let new = (after >> (2 * bit)) & 3;
                    new > old && (new == 1 || new == 2)
                }));
            assert!(has_fractional, "selection edge must produce newly grown fractional levels 1 or 2");
        }
    }
}

#[test]
fn phi_settling_and_rest_drag_conserve_mass() {
    let h = Harness::new(true);
    let mut layer = h.layer(&[[0, 0]]);
    h.set_tile(&layer, [0, 0], |[x, _]| {
        if x < 16 { prewet(1.6, 0.8) }
        else if x < 32 { prewet(1.05, 0.0) }
        else if x < 48 { prewet(0.06, 0.4) }
        else { Cell { state: [1.5, 0., 0., 0.], pops: [1.5 / 6.; 4], deposit: [0.5, 0.3, 0.1, 1.5], word: u32::MAX } }
    });
    let before = h.totals(&layer, &[[0, 0]]);
    h.steps(&mut layer, 0..30, Look { drying: 0., rewet_lift: 1., pin: 0.7 });
    let after_wet = h.totals(&layer, &[[0, 0]]);
    h.assert_mobile_water_fits(&layer, &[[0, 0]]);
    for c in 0..4 {
        assert!(((after_wet[c] - before[c]) / before[c]).abs() < 30. * 2f64.powi(-23), "channel {c}: {before:?} -> {after_wet:?}");
    }
    let relifted = h.tile_rgba(&layer, 0, [0, 0])[32 * 64 + 56];
    let dep_left = h.tile_rgba(&layer, 2, [0, 0])[32 * 64 + 56];
    assert!(relifted[1] > 0.05 && dep_left[0] < 0.45, "standing film relifts deposit: state={relifted:?} dep={dep_left:?}");
    assert!(dep_left[3] >= 1.49, "peak saturation retained: {dep_left:?}");

    h.steps(&mut layer, 30..60, Look::default());
    let locked_state = h.tile_rgba(&layer, 0, [0, 0])[32 * 64 + 40];
    let locked_dep = h.tile_rgba(&layer, 2, [0, 0])[32 * 64 + 40];
    assert!(locked_state[0] < 0.05 && locked_state[1] == 0. && locked_dep[0] > 0.35, "w < SETTLE locks pigment: {locked_state:?} {locked_dep:?}");
    let after_dry = h.totals(&layer, &[[0, 0]]);
    for c in 1..4 {
        assert!(((after_dry[c] - before[c]) / before[c]).abs() < 60. * 2f64.powi(-23), "pigment channel {c}: {before:?} -> {after_dry:?}");
    }
}

#[test]
fn pigment_in_half_a_paper_cell_has_twice_the_optical_density() {
    let h = Harness::new(true);
    let mut layer = h.layer_in(&[[0, 0]], [256; 2]);
    h.set_tile(&layer, [0, 0], |_| Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.04, 0.04, 0.04, 0.12], word: u32::MAX });
    let coverage: Vec<u8> = (0..64 * 64).flat_map(|i| {
        let mask = if i % 64 < 32 { 0x0f0f0f0fu32 } else { u32::MAX };
        [0u32, mask].map(u32::to_le_bytes).into_iter().flatten()
    }).collect();
    h.r.queue.write_texture(slot_copy(layer.dry_cov_texture(), layer.slot([0, 0]).unwrap(), CellPitch::Fine), &coverage,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(64 * 8), rows_per_image: None }, SLOT_EXTENT);
    let out = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
    h.run_with_uploads(|enc, uploads| layer.bake(enc, uploads, [0, 0], None, &out.create_view(&Default::default()), false).unwrap());
    let pixels = float_pixels(&h.r, &out);
    let density = |x: usize| -(1. - pixels[128 * PAGE_SIZE as usize + x][3]).ln();
    assert!(density(160) > 0.03);
    assert!((density(64) - 2. * density(160)).abs() < 0.002);
    assert_eq!(density(66), 0.);
}

#[test]
fn a_round_wash_fades_at_lift_without_a_second_patch_of_ink() {
    let h = Harness::new(true);
    let mut layer = h.layer_in(&[[0, 0]], [256; 2]);
    let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::WatercolorWash);
    let style = layer_render::DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
    let mut pen = crate::tests::test_dab([96., 128.], [0., 0., 0., 1.], brush.flow);
    pen.radii = [32.; 2];
    pen.hardness = brush.hardness;
    let (mut record, init, tip) = wet::StrokeRecord::open(&pen, &style, CellPitch::Fine);
    let mut dabs = Vec::new();
    for i in 0..=24 {
        pen.center.x = 96. + 2. * i as f32;
        pen.contact[0] = 0.75 - 0.03 * i as f32;
        pen.motion = [if i == 0 { 0. } else { 2. }, 0.];
        pen.previous_contact[0] = 1. / 240.;
        dabs.push(record.advance(&pen, &style).unwrap().0);
    }
    let out = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
    h.run_with_uploads(|enc, uploads| {
        layer.open_brush(enc, uploads, 0, &init, tip).unwrap();
        layer.inject_stroke(enc, uploads, 0, &dabs, false, false).unwrap();
        layer.bake(enc, uploads, [0, 0], None, &out.create_view(&Default::default()), false).unwrap();
    });
    let pixels = float_pixels(&h.r, &out);
    let peak = |x: usize| pixels.as_chunks::<{ PAGE_SIZE as usize }>().0.iter().map(|row| row[x][3]).fold(0., f32::max);
    assert!(peak(112) > 0.1, "the stroke body must paint");
    assert!(peak(144) < 1. / 255., "opacity at lift: {}", peak(144));
}

#[test]
fn a_held_lift_pools_within_the_pinned_film_on_dry_paper_and_floods_a_wash() {
    let h = Harness::new(true);
    let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::InkWash);
    let style = layer_render::DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
    let lift = |wash: f32| {
        let mut layer = h.layer_in(&[[0, 0]], [256; 2]);
        if wash > 0. { h.set_tile(&layer, [0, 0], |_| prewet(wash, 0.)); }
        let mut pen = crate::tests::test_dab([128., 120.], brush.color_rgba_linear, brush.flow);
        pen.radii = [brush.diameter / 2.; 2];
        pen.hardness = brush.hardness;
        pen.contact[0] = 0.72;
        pen.previous_contact = [1. / 240., 0.72, std::f32::consts::FRAC_PI_2, 0.7];
        let (mut record, init, tip) = wet::StrokeRecord::open(&pen, &style, CellPitch::Fine);
        let dabs: Vec<_> = (0..30).map(|_| record.advance(&pen, &style).unwrap().0).collect();
        h.run_with_uploads(|enc, uploads| {
            layer.open_brush(enc, uploads, 0, &init, tip).unwrap();
            layer.inject_stroke(enc, uploads, 0, &dabs, false, false).unwrap();
        });
        let out = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
        let density = |layer: &mut WetLayer| {
            h.run_with_uploads(|enc, uploads| layer.bake(enc, uploads, [0, 0], None, &out.create_view(&Default::default()), false).unwrap());
            float_pixels(&h.r, &out).iter().map(|p| -(1. - p[3]).ln()).fold(0., f32::max)
        };
        let held = density(&mut layer);
        assert_eq!(record.dwell_factor(), 1.);
        h.run_with_uploads(|enc, uploads| layer.apply_bead(enc, uploads, &record.last_patch.unwrap(), record.dwell_factor(), 0).unwrap());
        let water = h.tile_rgba(&layer, 0, [0, 0]).iter().map(|cell| cell[0]).fold(0., f32::max);
        (held, density(&mut layer), water)
    };
    let paper = 128. / 255.;
    let pinned = 0.7 + 0.6 * (1. - paper) + 0.7 * (0.4 + 1.2 * paper);
    let (held, lifted, water) = lift(0.);
    assert!(water <= pinned + 0.01, "a bead on dry paper rose to {water}, past the pinned film {pinned}");
    assert!(lifted > held && lifted < 1.5 * held, "lifting a held stroke turned its peak density {held} into {lifted}");
    let (_, _, flooded) = lift(1.2);
    assert!(flooded > pinned + 0.5, "a bead into a wash stays at {flooded}, so it cannot bloom");
}

#[test]
fn a_six_pixel_diagonal_leaves_ink_between_cell_centres() {
    let h = Harness::new(true);
    for stride in [1, 12] {
        let mut layer = h.layer_in(&[[0, 0]], [256; 2]);
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::WatercolorWash);
        brush.diameter = 6.;
        let style = layer_render::DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
        let mut dab = crate::tests::test_dab([96.5, 80.5], [0., 0., 0., 1.], brush.flow);
        dab.radii = [3.; 2];
        dab.contact[0] = 0.6;
        dab.previous_contact = [1. / 240., 0.6, 0., 0.];
        let (mut record, init, tip) = wet::StrokeRecord::open(&dab, &style, CellPitch::Fine);
        let mut dabs = vec![record.advance(&dab, &style).unwrap().0];
        for _ in 0..48 / stride {
            dab.motion = [stride as f32, 0.5 * stride as f32];
            dab.center.x += stride as f32;
            dab.center.y += 0.5 * stride as f32;
            dab.previous_contact[0] = 0.000125 * stride as f32;
            dabs.push(record.advance(&dab, &style).unwrap().0);
        }
        h.run_with_uploads(|enc, uploads| {
            layer.open_brush(enc, uploads, 0, &init, tip).unwrap();
            layer.inject_stroke(enc, uploads, 0, &dabs, false, false).unwrap();
        });
        let out = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
        h.run_with_uploads(|enc, uploads| layer.bake(enc, uploads, [0, 0], None, &out.create_view(&Default::default()), false).unwrap());
        let pixels = float_pixels(&h.r, &out);
        for x in 99..142 {
            let y = 80 + (x - 96) / 2;
            let opacity = |y: usize| pixels[y * PAGE_SIZE as usize + x][3];
            assert!(opacity(y).max(opacity(y + 1)) > 0.05, "gap with {stride} px spacing at {x},{y}: {}", opacity(y));
            assert_eq!(opacity(y + 6), 0., "ink outside the narrow contact at {x},{y}");
        }
    }
}

#[test]
fn thin_keep_preserves_single_cell_line_and_achromatic_granulation() {
    let flat = Harness::with_paper([64, 64], |_, _| 192);
    let mut line = flat.layer(&[[0, 0]]);
    flat.set_tile(&line, [0, 0], |[x, _]| {
        if x == 32 {
            Cell { state: [0.; 4], pops: [0.; 4], deposit: [1., 1., 1., 1.], word: u32::MAX }
        } else {
            Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.; 4], word: 0 }
        }
    });
    let out = page_texture(&flat.r, wgpu::TextureFormat::Rgba32Float);
    flat.run_with_uploads(|encoder, uploads| line.bake(encoder, uploads, [0, 0], None, &out.create_view(&Default::default()), false).unwrap());
    let flat_pixels = float_pixels(&flat.r, &out);
    assert!(flat_pixels[128 * PAGE_SIZE as usize + 129][3] > 0.1, "thin_keep keeps 1-cell line visible where blur^4 vanishes: {:?}", flat_pixels[128 * PAGE_SIZE as usize + 129]);
    assert_eq!(flat_pixels[128 * PAGE_SIZE as usize + 116][3], 0., "outside thin_keep reach stays transparent");

    let h = Harness::with_paper([64, 64], |x, _| if x % 4 < 2 { 240 } else { 16 });
    let mut layer = h.layer(&[[0, 0]]);
    h.set_tile(&layer, [0, 0], |[x, _]| {
        if (31..=33).contains(&x) {
            Cell { state: [0.; 4], pops: [0.; 4], deposit: [1., 1., 1., 1.], word: u32::MAX }
        } else {
            Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.; 4], word: 0 }
        }
    });
    let out = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
    h.run_with_uploads(|encoder, uploads| layer.bake(encoder, uploads, [0, 0], None, &out.create_view(&Default::default()), false).unwrap());
    let pixels = float_pixels(&h.r, &out);
    let high_px = pixels[128 * PAGE_SIZE as usize + 128];
    let low_px = pixels[128 * PAGE_SIZE as usize + 130];
    assert!(high_px[3] > 0.5 && low_px[3] > 0.5, "3-cell stripe covers both peaks and valleys: {high_px:?} {low_px:?}");
    let t = |p: [f32; 4], c: usize| p[c] + (1. - p[3]);
    let delta: [f32; 3] = std::array::from_fn(|c| (t(high_px, c) - t(low_px, c)).abs());
    assert!(delta[0] > 0.01 && (delta[0] - delta[1]).abs() < 1e-6 && (delta[1] - delta[2]).abs() < 1e-6,
        "scalar granulation modulates R, G, and B equally: {delta:?}");
}

#[test]
fn dispatch_list_packs_4097_sentinels_and_last_chunk_runs_only_the_final_id() {
    let h = Harness::new(true);
    let tiles = [[0, 0], [1, 0]];
    let layer = h.layer(&tiles);
    let [slot_a, slot_b] = tiles.map(|t| layer.slot(t).unwrap());
    let mut list = DispatchList::new(&h.r.device, "Watercolor sentinel test", DISPATCH_SLOTS + 1, DISPATCH_SLOTS);
    assert_eq!(list.buffers.len(), 2);
    assert_eq!(list.bytes(), 2 * DISPATCH_BYTES as u64);

    let texture = &layer.atlas.hold.texture;
    let seed = 1f32.to_le_bytes().repeat((SLOT_CELLS * SLOT_CELLS) as usize);
    let fill = |slot| h.r.queue.write_texture(slot_copy(texture, slot, CellPitch::Fine), &seed,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(SLOT_CELLS * 4), rows_per_image: Some(SLOT_CELLS) }, SLOT_EXTENT);
    let read = |slot| h.read_region(slot_copy(texture, slot, CellPitch::Fine), SLOT_EXTENT);
    fill(slot_a);
    fill(slot_b);
    let poison = vec![slot_b; DISPATCH_SLOTS];
    let mut sentinels: Vec<u32> = (0..DISPATCH_SLOTS as u32).map(|i| 0xBEEF_0000 + i).collect();
    sentinels.push(slot_a);
    let clear = |encoder: &mut CommandEncoder, list: &wgpu::Buffer, count| {
        layer.dispatch(encoder, Entry::ClearHold, &[list.as_entire_binding(), layer.atlas.hold.resource()],
            [PITCH.div_ceil(8), PITCH.div_ceil(8), count]);
    };
    h.run_with_uploads(|encoder, uploads| {
        uploads.write_mapped(encoder, &list.buffers[1], 0, DISPATCH_BYTES as u64,
            |mapped| crate::vector::fill_words(mapped, 0, poison.iter().copied())).unwrap();
        list.write(encoder, uploads, &sentinels).unwrap();
        assert_eq!(list.counts, [DISPATCH_SLOTS as u32, 1]);
        let (last_buf, last_count) = list.chunks().last().unwrap();
        assert_eq!(last_count, 1);
        clear(encoder, last_buf, last_count);
    });
    assert!(read(slot_a).iter().all(|&byte| byte == 0), "final 4097th slot was cleared");
    assert_eq!(read(slot_b), seed, "poisoned tail entry after count=1 was never read");

    fill(slot_a);
    h.run_with_uploads(|encoder, uploads| {
        list.write(encoder, uploads, &[slot_b]).unwrap();
        assert_eq!(list.counts, [1]);
        let (first_buf, first_count) = list.chunks().next().unwrap();
        clear(encoder, first_buf, first_count);
    });
    assert!(read(slot_b).iter().all(|&byte| byte == 0), "shrunk prefix dispatch clears slot_b");
    assert_eq!(read(slot_a), seed, "shrunk prefix never reads the stale sentinel");
}

#[test]
fn compact_contact_selector_bounds_full_tail_and_empty_descriptors() {
    let h = Harness::new(true);
    let tiles = [[0, 0], [1, 0]];
    let mut layer = h.layer_in(&tiles, [512, 256]);
    let [a, b] = tiles.map(|tile| layer.slot(tile).unwrap());
    let mut list = DispatchList::new(&h.r.device, "Watercolor contact list test", CONTACT_TILES + 1, CONTACT_TILES);
    let groups: [_; 2] = std::array::from_fn(|_| h.r.device.create_buffer(&wgpu::BufferDescriptor {
        label: None, size: CONTACT_BYTES, mapped_at_creation: false,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::INDIRECT | wgpu::BufferUsages::COPY_SRC,
    }));
    let readback = h.r.device.create_buffer(&wgpu::BufferDescriptor {
        label: None, size: CONTACT_BYTES, mapped_at_creation: false,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
    });
    let (init, tip, dabs) = simple_brush_and_dabs(&[wash([256., 128.], 500.), wash([258., 2.], 1.), wash([1000., 1000.], 1.)]).unwrap();
    let slots: Vec<_> = std::iter::repeat_n(a, CONTACT_TILES).chain([b]).collect();
    h.run_with_uploads(|encoder, uploads| {
        layer.open_brush(encoder, uploads, 0, &init, tip).unwrap();
        let poison = vec![a; DISPATCH_SLOTS];
        uploads.write_mapped(encoder, &list.buffers[1], 0, DISPATCH_BYTES as u64,
            |mapped| crate::vector::fill_words(mapped, 0, poison.iter().copied())).unwrap();
        list.write_chunks(encoder, uploads, &slots, CONTACT_TILES).unwrap();
    });
    assert_eq!(list.counts, [CONTACT_TILES as u32, 1]);
    let select = |encoder: &mut CommandEncoder, chunk: usize, dab: u32| {
        let meta = layer.select_meta([0, 0, list.counts[chunk] << 4, dab], &dabs[dab as usize]).unwrap();
        layer.dispatch(encoder, Entry::SelectDabGroups, &[
            layer.slots.as_entire_binding(), list.buffers[chunk].as_entire_binding(),
            layer.brush_record.as_entire_binding(), meta.as_entire_binding(), groups[chunk].as_entire_binding(),
            layer.tile_flags.as_entire_binding(), layer.disp_state.as_entire_binding(),
        ], [1; 3]);
    };
    let read = |chunk: usize| {
        h.run(|encoder| encoder.copy_buffer_to_buffer(&groups[chunk], 0, &readback, 0, CONTACT_BYTES));
        let bytes = h.mapped(&readback);
        readback.unmap();
        bytes.as_chunks::<4>().0.iter().map(|word| u32::from_le_bytes(*word)).collect::<Vec<_>>()
    };
    h.run(|encoder| { select(encoder, 0, 0); select(encoder, 1, 0); });
    let list_words = (CONTACT_LIST_STRIDE / 4) as usize;
    let keys = |words: &[u32], list_idx: u64, count: usize| {
        let base = list_idx as usize * list_words;
        assert_eq!(words[base + DISPATCH_SLOTS..base + DISPATCH_SLOTS + 4], [1, 1, count as u32, 0]);
        let mut keys: Vec<_> = words[base..base + count].iter().map(|&k| k & 0x7fff_ffff).collect();
        keys.sort_unstable();
        keys
    };
    let first: Vec<_> = (0..64u32).flat_map(|lane| std::iter::repeat_n(a << 6 | lane, CONTACT_TILES)).collect();
    let tail: Vec<_> = (0..64u32).map(|lane| b << 6 | lane).collect();
    let full = read(0);
    assert_eq!(keys(&full, LIST_CONTACT, DISPATCH_SLOTS), first);
    assert_eq!(keys(&full, LIST_BODY, DISPATCH_SLOTS), first);
    assert_eq!(keys(&full, LIST_DEMAND, DISPATCH_SLOTS), first);
    let old_tail = read(1);
    assert_eq!(keys(&old_tail, LIST_CONTACT, INJECT_GROUPS_PER_TILE), tail);
    assert_eq!(keys(&old_tail, LIST_BODY, INJECT_GROUPS_PER_TILE), tail);
    assert_eq!(keys(&old_tail, LIST_DEMAND, INJECT_GROUPS_PER_TILE), tail);

    h.run(|encoder| select(encoder, 1, 1));
    let shrunk = read(1);
    assert_eq!(keys(&shrunk, LIST_CONTACT, 1), [b << 6]);
    assert_eq!(keys(&shrunk, LIST_BODY, 1), [b << 6]);
    assert_eq!(keys(&shrunk, LIST_DEMAND, 1), [b << 6]);
    assert_eq!(shrunk[1..DISPATCH_SLOTS], old_tail[1..DISPATCH_SLOTS]);
    h.run(|encoder| select(encoder, 1, 2));
    let empty = read(1);
    assert!(keys(&empty, LIST_CONTACT, 0).is_empty());
    assert!(keys(&empty, LIST_BODY, 0).is_empty());
    assert!(keys(&empty, LIST_DEMAND, 0).is_empty());
    assert_eq!(empty[..DISPATCH_SLOTS], shrunk[..DISPATCH_SLOTS]);
}

#[test]
fn inner_border_strip_change_marks_cardinal_and_diagonal_neighbours() {
    let h = Harness::new(true);
    let tiles = [[0, 0], [1, 0], [0, 1], [1, 1]];
    let mut layer = h.layer(&tiles);
    for &tile in &tiles {
        h.set_tile(&layer, tile, |cell| {
            if cell == [60, 60] {
                Cell { state: [0.3, 0.2, 0.2, 0.2], pops: [0.3 / 6.; 4], deposit: [0.; 4], word: u32::MAX }
            } else if cell == [59, 60] {
                Cell { state: [1.8, 0.2, 0.2, 0.2], pops: [0.5, 0.3, 0.3, 0.3], deposit: [0., 0., 0., 2.], word: u32::MAX }
            } else {
                Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.; 4], word: 0 }
            }
        });
    }
    h.steps(&mut layer, 0..1, TRANSPORT);
    let [_, _, change, borders, _] = h.activity(&layer, layer.slot([0, 0]).unwrap());
    assert!(f32::from_bits(change) > 0.01, "inner border strip coverage change reports change: {}", f32::from_bits(change));
    assert_eq!(borders, 1 | 2 | 16, "a reach-coverage change at local (60, 60) reaches east, south and southeast neighbours: {borders:#b}");

    let mut saturated = h.layer(&tiles);
    for &tile in &tiles {
        h.set_tile(&saturated, tile, |cell| {
            let base = if cell == [60, 60] { prewet(1.6, 0.2) } else { prewet(1.5, 0.) };
            Cell { deposit: [0., 0., 0., 2.], ..base }
        });
    }
    h.steps(&mut saturated, 0..1, TRANSPORT);
    let [_, _, sat_change, sat_borders, _] = h.activity(&saturated, saturated.slot([0, 0]).unwrap());
    assert!(f32::from_bits(sat_change) > 0.01, "saturated pigment shift still reports own change");
    assert_eq!(sat_borders, 0, "saturated interior change 4 cells from edge does not dirty neighbouring tiles: {sat_borders:#b}");
}

#[test]
fn document_corner_and_partial_last_tile_edge_pad_to_unit_reach() {
    let h = Harness::new(true);
    let tiles = [[0, 0], [1, 0], [0, 1], [1, 1]];
    let mut layer = h.layer_in(&tiles, [258, 258]);
    let fill = Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.6, 0.6, 0.6, 1.0], word: u32::MAX };
    for &tile in &tiles {
        h.set_tile(&layer, tile, |[x, y]| if x < 65 && y < 65 { fill } else { Cell { word: 0, ..prewet(0., 0.) } });
    }
    let bake_clear = |layer: &mut WetLayer, tile: [u32; 2]| {
        let out = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
        h.run_with_uploads(|encoder, uploads| layer.bake(encoder, uploads, tile, None, &out.create_view(&Default::default()), false).unwrap());
        float_pixels(&h.r, &out)
    };
    let top_left = bake_clear(&mut layer, [0, 0]);
    let bottom_right = bake_clear(&mut layer, [1, 1]);
    let interior = top_left[128 * PAGE_SIZE as usize + 128];
    let corner_00 = top_left[0];
    let corner_last = bottom_right[PAGE_SIZE as usize + 1];
    let expected_alpha = 1. - (-0.6f32).exp();
    assert!((interior[3] - expected_alpha).abs() < 2e-3, "interior alpha: {interior:?} vs {expected_alpha}");
    assert!((corner_00[3] - interior[3]).abs() < 1e-4, "document corner (0,0) has unit reach: {corner_00:?} vs {interior:?}");
    assert!((corner_last[3] - interior[3]).abs() < 1e-4, "partial last-tile corner (257,257) has unit reach: {corner_last:?} vs {interior:?}");
}

#[test]
fn absent_in_document_neighbour_keeps_pin_threshold_unchanged() {
    let h = Harness::new(true);
    let setup = |[x, _]: [u32; 2]| if x < 63 { prewet(1.68, 0.2) } else { Cell { word: 0, ..prewet(0., 0.) } };
    let mut absent = h.layer_in(&[[0, 0]], [512, 256]);
    let mut resident = h.layer_in(&[[0, 0], [1, 0]], [512, 256]);
    let mut doc_edge = h.layer_in(&[[0, 0]], [256, 256]);
    for layer in [&mut absent, &mut resident, &mut doc_edge] {
        h.set_tile(layer, [0, 0], setup);
        h.steps(layer, 0..1, TRANSPORT);
    }
    let w_absent = h.tile_rgba(&absent, 0, [0, 0])[32 * 64 + 63][0];
    let w_resident = h.tile_rgba(&resident, 0, [0, 0])[32 * 64 + 63][0];
    let w_edge = h.tile_rgba(&doc_edge, 0, [0, 0])[32 * 64 + 63][0];
    assert_eq!(w_absent, 0., "absent in-document neighbour stays dry below interior pin threshold");
    assert_eq!(w_resident, w_absent, "allocating an empty in-document neighbour leaves pin threshold identical");
    assert!(w_edge > 0.05, "true document edge pads wet for curvature and unpins: {w_edge}");
}

#[test]
fn paper_height_interpolates_by_geometry_alone_in_granulation() {
    let h = Harness::with_paper([512, 64], |x, _| if x < 128 { 255 } else { 0 });
    let mut layer = h.layer_in(&[[0, 0]], [256, 256]);
    h.set_tile(&layer, [0, 0], |[x, _]| {
        if x < 32 {
            Cell { state: [0.; 4], pops: [0.; 4], deposit: [0., 1., 0., 1.], word: u32::MAX }
        } else {
            Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.; 4], word: 0 }
        }
    });
    let out = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
    h.run_with_uploads(|encoder, uploads| layer.bake(encoder, uploads, [0, 0], None, &out.create_view(&Default::default()), false).unwrap());
    let pixels = float_pixels(&h.r, &out);
    let codes = h.link_codes(&layer, [0, 0]);
    let paper = h.paper_pixels(&layer, [0, 0]);
    let p0 = 1. - (codes[32 * 64 + 31] & 255) as f32 / 255.;
    let p1 = 1. - (codes[32 * 64 + 32] & 255) as f32 / 255.;
    let p_px = f32::from(paper[(32 * 256 + 31 * 4) * 4 + 3]) / 255.;
    let p_up = 0.625 * p0 + 0.375 * p1;
    let g = 0.5 * 1.28f32;
    let gran_geom = (1. + g * (0.5 - p_px)) / (1. + g * (0.5 - p_up));
    let gran_extent = (1. + g * (0.5 - p_px)) / (1. + g * (0.5 - p0));
    let expected = 1. - (-gran_geom).exp();
    let buggy = 1. - (-gran_extent).exp();
    let got = pixels[128 * PAGE_SIZE as usize + 127][3];
    assert!((expected - buggy).abs() > 0.05, "test must separate geometric ({expected}) from extent-weighted ({buggy})");
    assert!((got - expected).abs() < 2e-3, "pixel (127,128) granulation alpha {got} must match geometric {expected}, not {buggy}");
}

#[test]
fn per_channel_donor_room_matches_a9_front_and_handles_opposite_signs() {
    let h = Harness::new(true);
    let mut single = h.layer(&[[0, 0]]);
    let w = 2.0f32;
    let u = 0.3f32;
    let moving = [w / 6. * (1. + 3. * u), w / 6., w / 6. * (1. - 3. * u), w / 6.];
    h.set_tile(&single, [0, 0], |[x, y]| {
        let red = if [x, y] == [32, 32] { 1.0 } else { 0.0 };
        Cell { state: [w, red, 0., 0.], pops: moving, deposit: [0., 0., 0., 2.], word: u32::MAX }
    });
    h.steps(&mut single, 0..1, TRANSPORT);
    let east_red = h.tile_rgba(&single, 0, [0, 0])[32 * 64 + 33][1];
    assert!((east_red - 0.4136).abs() < 0.005, "one-way wet front should transfer about 0.414 red, got {east_red}");

    let mut opposing = h.layer(&[[0, 0]]);
    h.set_tile(&opposing, [0, 0], |[x, y]| match [x, y] {
        [32, 32] => Cell { state: [2.0, 1.0, 0., 0.], pops: [0.65, 0.65, 0.02, 0.65], deposit: [0., 0., 0., 2.], word: u32::MAX },
        [33, 32] => Cell { state: [2.0, 0., 0., 1.0], pops: [0.02, 0.65, 0.65, 0.65], deposit: [0., 0., 0., 2.], word: u32::MAX },
        _ => Cell { state: [2.0, 0., 0., 0.], pops: [2. / 6.; 4], deposit: [0., 0., 0., 2.], word: u32::MAX },
    });
    let before = h.totals(&opposing, &[[0, 0]]);
    h.steps(&mut opposing, 0..30, TRANSPORT);
    let after = h.totals(&opposing, &[[0, 0]]);
    for c in 0..4 {
        if before[c] > 0. {
            assert!(((after[c] - before[c]) / before[c]).abs() < 30. * 2f64.powi(-22), "channel {c}: {before:?} -> {after:?}");
        }
    }
    let cells = h.tile_rgba(&opposing, 0, [0, 0]);
    assert!(cells.iter().all(|s| s.iter().all(|v| *v >= 0.)), "all cells remain non-negative");
    assert!(cells[32 * 64 + 33][1] > 0.05 && cells[32 * 64 + 32][3] > 0.05, "red moved east and blue moved west across the shared face");
}

#[test]
fn abandoned_step_rolls_back_step_parameter_cache() {
    let h = Harness::new(true);
    let seed = |_| Cell { state: [1.5, 0.2, 0.1, 0.], pops: [1.5 / 6.; 4], deposit: [0.8, 0.5, 0.2, 1.5], word: u32::MAX };
    let (mut retried, mut clean) = (h.layer(&[[0, 0]]), h.layer(&[[0, 0]]));
    for layer in [&mut retried, &mut clean] {
        h.set_tile(layer, [0, 0], seed);
        h.steps(layer, 0..1, Look::default());
    }
    let phase = retried.phase();
    let dry_off = Look { drying: 0., rewet_lift: 0., pin: 0.7 };
    let mut abandoned = CommandEncoder::new(&h.r.device, &Default::default());
    h.step(&mut abandoned, &mut retried, tick(1), dry_off);
    drop(abandoned);
    retried.set_phase(phase);
    for layer in [&mut retried, &mut clean] { h.steps(layer, 1..2, dry_off); }
    assert!(h.padded(&retried, [0, 0]) == h.padded(&clean, [0, 0]), "retry after abandoned parameter change matches clean run");
}

#[test]
fn partial_selection_scales_single_dab_dose_by_admitted_pixels() {
    let h = Harness::new(true);
    let mut layer = h.layer_in(&[[0, 0]], [256, 256]);
    let header = [0u32, 0, 256, 256, 0, 2, 0, 0];
    let mut mask = vec![0u8; 256 * 256];
    mask[128 * 256 + 128] = 255;
    for y in 128..132 {
        for x in 132..136 {
            mask[y * 256 + x] = 255;
        }
    }
    let bytes: Vec<u8> = header.into_iter().flat_map(u32::to_le_bytes).chain(mask).collect();
    let selection = h.r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None, contents: &bytes, usage: wgpu::BufferUsages::STORAGE,
    });
    layer.select(Some(&selection));
    let dab = SimpleDab { center: [132., 130.], radii: [40.; 2], rotation: [1., 0.], hardness: 1., water: 1.6, absorbance: [0.5; 3], pickup: 1., flow: 1. };
    h.inject(&mut layer, &[dab]);
    let cells = h.tile_rgba(&layer, 0, [0, 0]);
    let one_px = cells[32 * 64 + 32][0];
    let full_cell = cells[32 * 64 + 33][0];
    let flat_cap = 0.7 + 0.6 * (1. - 128. / 255.);
    assert!((one_px - 1.6 * flat_cap / 16.).abs() < 1e-5, "one selected pixel delivers 1/16 dose: {one_px}");
    assert!((full_cell - 1.6 * flat_cap).abs() < 1e-5, "adjacent fully selected cell delivers full dose: {full_cell}");
}

fn diagonal_band_share(values: &[f64], side: usize) -> f64 {
    let mean = values.iter().sum::<f64>() / values.len() as f64;
    let centered: Vec<f64> = values.iter().map(|&v| v - mean).collect();
    let half = (side / 2) as isize;
    let mut row_re = vec![0.0; side * side];
    let mut row_im = vec![0.0; side * side];
    let tau = std::f64::consts::TAU / side as f64;
    for y in 0..side {
        for kx in 0..side {
            let mut re = 0.0;
            let mut im = 0.0;
            for x in 0..side {
                let angle = tau * (kx * x) as f64;
                let v = centered[y * side + x];
                re += v * angle.cos();
                im -= v * angle.sin();
            }
            row_re[y * side + kx] = re;
            row_im[y * side + kx] = im;
        }
    }
    let (mut fine, mut diag) = (0.0, 0.0);
    for ky in 0..side {
        let fy = if (ky as isize) < half { ky as f64 } else { ky as f64 - side as f64 } / side as f64;
        for kx in 0..side {
            let fx = if (kx as isize) < half { kx as f64 } else { kx as f64 - side as f64 } / side as f64;
            let r = fx.hypot(fy);
            if r < 0.08 { continue; }
            let mut re = 0.0;
            let mut im = 0.0;
            for y in 0..side {
                let angle = tau * (ky * y) as f64;
                let (c, s) = (angle.cos(), angle.sin());
                let (rr, ri) = (row_re[y * side + kx], row_im[y * side + kx]);
                re += rr * c + ri * s;
                im += ri * c - rr * s;
            }
            let power = re * re + im * im;
            fine += power;
            let angle = fy.abs().atan2(fx.abs());
            if (0.2..=0.6).contains(&r) && (angle - std::f64::consts::FRAC_PI_4).abs() <= std::f64::consts::FRAC_PI_4 / 3.0 {
                diag += power;
            }
        }
    }
    if fine > 0.0 { diag / fine } else { 0.0 }
}

#[test]
fn two_rate_collision_suppresses_diagonal_hatching_and_conserves_mass_and_momentum() {
    let h = Harness::new(true);
    let mut flat = h.layer(&[[0, 0]]);
    h.set_tile(&flat, [0, 0], |_| Cell { state: [1.6, 0., 0., 0.], pops: [0.40, 0.30, 0.20, 0.20], deposit: [0., 0., 0., 1.6], word: u32::MAX });
    let before = h.totals(&flat, &[[0, 0]]);
    h.steps(&mut flat, 0..1, TRANSPORT);
    let after = h.totals(&flat, &[[0, 0]]);
    assert!(((after[0] - before[0]) / before[0]).abs() < 2f64.powi(-21), "water mass conserved: {before:?} -> {after:?}");
    let state = h.tile_rgba(&flat, 0, [0, 0])[32 * 64 + 32];
    let pops = h.tile_rgba(&flat, 1, [0, 0])[32 * 64 + 32];
    let flat_byte = ((0.5 + (0.12 / 0.17) * (128.0_f32 / 255.0 - 0.5)).clamp(0.0, 1.0) * 255.0).round();
    let p_flat = flat_byte / 255.0;
    let kappa_flat = 0.1 * (1.3 - 0.6 * p_flat);
    let w_out = state[0];
    let px_out = pops[0] - pops[2];
    let py_out = pops[1] - pops[3];
    let rest_out = w_out - (pops[0] + pops[1] + pops[2] + pops[3]);
    let expected_rest = 0.50 + 1.6 * (1.6 / 3.0 - 0.50);
    assert!((w_out - 1.6).abs() < 1e-5, "interior mass conserved: {w_out}");
    assert!((px_out - (1.0 - 2.0 * kappa_flat) * 0.20).abs() < 1e-5, "x momentum conserved across two-rate collision: {px_out}");
    assert!((py_out - (1.0 - 2.0 * kappa_flat) * 0.10).abs() < 1e-5, "y momentum conserved across two-rate collision: {py_out}");
    assert!((rest_out - expected_rest).abs() < 1e-4, "rest mode relaxes at omega_e=1.6: got {rest_out}, expected {expected_rest}");

    let hash = |x: u32, y: u32, seed: u32| -> f32 {
        let mut h = x.wrapping_mul(374761393).wrapping_add(y.wrapping_mul(668265263)).wrapping_add(seed.wrapping_mul(1442695041));
        h = (h ^ (h >> 13)).wrapping_mul(1274126177);
        ((h ^ (h >> 16)) & 0xffff) as f32 / 65535.0
    };
    let smooth_noise = |x: u32, y: u32, cell: u32, seed: u32| -> f32 {
        let grid = 256 / cell;
        let gx = (x / cell) % grid;
        let gy = (y / cell) % grid;
        let fx = (x % cell) as f32 / cell as f32;
        let fy = (y % cell) as f32 / cell as f32;
        let sx = fx * fx * (3.0 - 2.0 * fx);
        let sy = fy * fy * (3.0 - 2.0 * fy);
        let gx1 = (gx + 1) % grid;
        let gy1 = (gy + 1) % grid;
        let n00 = hash(gx, gy, seed);
        let n10 = hash(gx1, gy, seed);
        let n01 = hash(gx, gy1, seed);
        let n11 = hash(gx1, gy1, seed);
        let nx0 = n00 + sx * (n10 - n00);
        let nx1 = n01 + sx * (n11 - n01);
        nx0 + sy * (nx1 - nx0)
    };
    let textured = Harness::with_paper([256, 256], |x, y| {
        let v = (0.50 * smooth_noise(x, y, 32, 1)
            + 0.25 * smooth_noise(x, y, 16, 2)
            + 0.15 * smooth_noise(x, y, 8, 3)
            + 0.10 * smooth_noise(x, y, 4, 4))
            .clamp(0.0, 1.0);
        (v * 255.0).round() as u8
    });
    let mut still = textured.layer(&[[0, 0]]);
    textured.set_tile(&still, [0, 0], |_| Cell { state: [1.25, 0.2, 0.2, 0.2], pops: [1.25 / 6.; 4], deposit: [0., 0., 0., 1.25], word: u32::MAX });
    textured.steps(&mut still, 0..180, TRANSPORT);
    let water = textured.tile_rgba(&still, 0, [0, 0]);
    let links = textured.link_codes(&still, [0, 0]);
    let patch = 32usize;
    let mut w_patch = Vec::with_capacity(patch * patch);
    let mut p_patch = Vec::with_capacity(patch * patch);
    for y in 16..48 {
        for x in 16..48 {
            w_patch.push(f64::from(water[y * 64 + x][0]));
            let word = links[y * 64 + x];
            p_patch.push(1.0 - f64::from(word & 0xff) / 255.0);
        }
    }
    let paper_share = diagonal_band_share(&p_patch, patch);
    let water_share = diagonal_band_share(&w_patch, patch);
    assert!(water_share < 0.22 && water_share <= paper_share + 0.08,
        "still wet wash must not accumulate +/-45 deg hatching: water_share={water_share:.4}, paper_share={paper_share:.4}");
}

#[test]
fn inject_steps_growth_and_bakes_share_one_compute_pass() {
    let h = Harness::new(true);
    let tiles = [[0, 0], [1, 0], [0, 1], [1, 1]];
    let mut layer = h.layer(&tiles);
    h.run_with_uploads(|encoder, uploads| layer.prepare(encoder, uploads).unwrap());
    let pages: Vec<_> = (0..5).map(|_| page_texture(&h.r, wgpu::TextureFormat::Rgba32Float).create_view(&Default::default())).collect();
    let dabs = stroke([200., 200.], [320., 320.], 48.);
    let passes = h.run_with_uploads(|encoder, uploads| {
        inject_simple(&mut layer, encoder, uploads, &dabs).unwrap();
        for serial in 0..2 { layer.step(encoder, uploads, tick(serial)).unwrap(); }
        layer.prepare_reach(encoder, uploads, &tiles).unwrap();
        for (tile, out) in tiles.iter().zip(&pages[1..]) {
            layer.bake_prepared(encoder, *tile, Some(&pages[0]), out, false).unwrap();
        }
        encoder.pass_count()
    });
    assert_eq!(passes, 1, "spare, inject, growth, two steps, reach passes and four bakes share one compute pass");
}

#[test]
fn selection_edge_evaporation_matches_whether_excluded_neighbour_is_allocated_or_absent() {
    let h = Harness::new(true);
    let header = [0u32, 0, 256, 256, 0, 2, 0, 0];
    let bytes: Vec<u8> = header.into_iter().flat_map(u32::to_le_bytes).chain(vec![255u8; 256 * 256]).collect();
    let selection = h.r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None, contents: &bytes, usage: wgpu::BufferUsages::STORAGE,
    });
    let mut absent = h.layer_in(&[[0, 0]], [512, 256]);
    let mut allocated = h.layer_in(&[[0, 0], [1, 0]], [512, 256]);
    for layer in [&mut absent, &mut allocated] {
        layer.select(Some(&selection));
        h.set_tile(layer, [0, 0], |[x, _]| if x >= 60 { prewet(1.5, 0.3) } else { prewet(0., 0.) });
        h.steps(layer, 0..1, Look::default());
    }
    let w_absent = h.tile_rgba(&absent, 0, [0, 0])[32 * 64 + 63][0];
    let w_allocated = h.tile_rgba(&allocated, 0, [0, 0])[32 * 64 + 63][0];
    assert_eq!(w_absent.to_bits(), w_allocated.to_bits(), "selection edge evaporation must match whether excluded neighbour is absent ({w_absent}) or allocated ({w_allocated})");
}

#[test]
fn resident_and_absent_neighbour_granulation_match_on_half_quantized_paper() {
    let h = Harness::with_paper([512, 256], |x, y| {
        if (256..260).contains(&x) && (128..132).contains(&y) {
            let idx = (y - 128) * 4 + (x - 256);
            if idx < 14 { 133 } else { 127 }
        } else {
            128
        }
    });
    let mut layer = h.layer_in(&[[0, 0]], [512, 256]);
    h.set_tile(&layer, [0, 0], |[x, _]| {
        if x >= 60 {
            Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.3, 1.0, 0.5, 1.0], word: u32::MAX }
        } else {
            Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.; 4], word: 0 }
        }
    });
    let bake = |layer: &mut WetLayer| {
        let out = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
        h.run_with_uploads(|encoder, uploads| layer.bake(encoder, uploads, [0, 0], None, &out.create_view(&Default::default()), false).unwrap());
        float_pixels(&h.r, &out)
    };
    let before = bake(&mut layer);
    h.add(&mut layer, &[[1, 0]]);
    let after = bake(&mut layer);
    let idx = 130 * PAGE_SIZE as usize + 255;
    assert_eq!(before[idx], after[idx], "allocating an empty neighbour with a half-quantized paper stencil must not shift granulation: {:?} vs {:?}", before[idx], after[idx]);
}

#[test]
fn reversed_flow_dispersion_admits_full_donor_allowance() {
    let h = Harness::new(true);
    let header = [128u32, 128, 8, 4, 0, 2, 0, 0];
    let bytes: Vec<u8> = header.into_iter().flat_map(u32::to_le_bytes).chain(vec![255u8; 8 * 4]).collect();
    let selection = h.r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None, contents: &bytes, usage: wgpu::BufferUsages::STORAGE,
    });
    let mut layer = h.layer(&[[0, 0]]);
    layer.select(Some(&selection));
    let w = 2.0f32;
    let u = -0.3f32;
    let pops = [w / 6. * (1. + 3. * u), w / 6., w / 6. * (1. - 3. * u), w / 6.];
    h.set_tile(&layer, [0, 0], |[x, y]| {
        if y == 32 && x == 32 {
            Cell { state: [w, 1.0, 0.0, 0.0], pops, deposit: [0., 0., 0., w], word: u32::MAX }
        } else if y == 32 && x == 33 {
            Cell { state: [w, 0.0, 0.0, 0.0], pops, deposit: [0., 0., 0., w], word: u32::MAX }
        } else {
            Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.; 4], word: 0 }
        }
    });
    h.steps(&mut layer, 0..1, TRANSPORT);
    let after = h.tile_rgba(&layer, 0, [0, 0]);
    let west = after[32 * 64 + 32][1];
    let east = after[32 * 64 + 33][1];
    assert!((east - 0.14368).abs() < 0.001, "east cell should gain ~0.14368 red via dispersion against flow, got {east}");
    assert!(((1.0 - west) - east).abs() < 1e-5, "west loss ({}) must equal east gain ({east})", 1.0 - west);
}

#[test]
fn post_step_reach_fast_path_matches_full_water_extent_read() {
    let h = Harness::new(true);
    let mut layer = h.layer(&[[0, 0]]);
    let dabs = [wash([128., 128.], 40.)];
    h.run_with_uploads(|encoder, uploads| inject_simple(&mut layer, encoder, uploads, &dabs).unwrap());
    assert!(layer.reach_needs_water);
    let injected_out = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
    h.run_with_uploads(|encoder, uploads| layer.bake(encoder, uploads, [0, 0], None, &injected_out.create_view(&Default::default()), false).unwrap());
    let injected_px = float_pixels(&h.r, &injected_out);
    assert!(injected_px.iter().any(|p| p[3] > 0.1), "pre-step bake reads water extent from state_in");

    h.steps(&mut layer, 0..1, Look::default());
    assert!(!layer.reach_needs_water);
    let fast_out = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
    h.run_with_uploads(|encoder, uploads| layer.bake(encoder, uploads, [0, 0], None, &fast_out.create_view(&Default::default()), false).unwrap());

    let mut full = layer.clone();
    full.reach_needs_water = true;
    full.reach_reset = true;
    full.topology_changed = true;
    let full_out = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
    h.run_with_uploads(|encoder, uploads| full.bake(encoder, uploads, [0, 0], None, &full_out.create_view(&Default::default()), false).unwrap());
    assert_eq!(float_pixels(&h.r, &fast_out), float_pixels(&h.r, &full_out), "post-step dep.w reach fast path must match full water+deposit read bit for bit");
}

#[test]
fn two_injects_in_one_encoder_reuse_inject_list_in_submission_order() {
    let h = Harness::new(true);
    let mut layer = h.layer(&[[0, 0], [1, 0]]);
    h.run_with_uploads(|encoder, uploads| layer.prepare(encoder, uploads).unwrap());
    let dab_a = [SimpleDab { center: [128., 128.], radii: [24.; 2], rotation: [1., 0.], hardness: 1., water: 1.4, absorbance: [0.9, 0.1, 0.0], pickup: 1., flow: 0.8 }];
    let dab_b = [SimpleDab { center: [384., 128.], radii: [24.; 2], rotation: [1., 0.], hardness: 1., water: 1.4, absorbance: [0.0, 0.2, 0.9], pickup: 1., flow: 0.8 }];
    let bytes_before = layer.bytes();
    h.run_with_uploads(|encoder, uploads| {
        inject_simple_slot(&mut layer, encoder, uploads, 0, &dab_a).unwrap();
        inject_simple_slot(&mut layer, encoder, uploads, 1, &dab_b).unwrap();
    });
    assert_eq!(layer.bytes(), bytes_before);
    let cell_a = h.tile_rgba(&layer, 0, [0, 0])[32 * 64 + 32];
    let cell_b = h.tile_rgba(&layer, 0, [1, 0])[32 * 64 + 32];
    assert!(cell_a[0] > 0.8 && cell_a[1] > 0.5 && cell_a[3] < 0.05, "first inject landed on tile [0, 0]: {cell_a:?}");
    assert!(cell_b[0] > 0.8 && cell_b[3] > 0.5 && cell_b[1] < 0.05, "second inject landed on tile [1, 0]: {cell_b:?}");
}

#[test]
fn partial_workgroup_document_edge_treats_outside_cells_as_wet() {
    let h = Harness::new(true);
    let mut layer = h.layer_in(&[[0, 0]], [20, 32]);
    h.set_tile(&layer, [0, 0], |[x, y]| {
        if x < 5 && y < 8 {
            Cell { state: [1.0, 0., 0., 0.], pops: [0.; 4], deposit: [0., 0., 0., 1.0], word: u32::MAX }
        } else {
            Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.; 4], word: 0 }
        }
    });
    h.steps(&mut layer, 0..1, Look { drying: 1., rewet_lift: 0., pin: 0.7 });
    let edge_water = h.tile_rgba(&layer, 0, [0, 0])[3 * 64 + 4][0];
    assert!((edge_water - 0.99875).abs() < 1e-6, "edge cell retained {edge_water} water");
}

#[test]
fn saturated_four_face_donor_packing_conserves_and_bounds_retention() {
    let h = Harness::new(true);
    let mut layer = h.layer(&[[0, 0]]);
    h.set_tile(&layer, [0, 0], |[x, y]| {
        if x == 32 && y == 32 {
            Cell { state: [2.0, 1.0, 0., 0.], pops: [0.5; 4], deposit: [0., 0., 0., 2.0], word: u32::MAX }
        } else {
            Cell { state: [2.0, 0., 0., 0.], pops: [0.; 4], deposit: [0., 0., 0., 2.0], word: u32::MAX }
        }
    });
    h.steps(&mut layer, 0..1, TRANSPORT);
    let after = h.tile_rgba(&layer, 0, [0, 0]);
    let retained = after[32 * 64 + 32][1];
    let transferred = after[32 * 64 + 33][1] + after[32 * 64 + 31][1] + after[33 * 64 + 32][1] + after[31 * 64 + 32][1];
    assert!((retained + transferred - 1.0).abs() < 1e-5, "mass conserved: retained={retained} transferred={transferred}");
    assert!(retained >= 0.1 && (retained - 0.1).abs() < 0.005, "packed donor allowance must retain within 0.005 of the 0.1 reserve without under-retaining, got {retained}");
}

#[test]
fn shiny_puddle_evaporation_reports_zero_displayed_change_and_keeps_wettest() {
    let h = Harness::new(true);
    let mut layer = h.layer(&[[0, 0]]);
    h.set_tile(&layer, [0, 0], |_| Cell {
        state: [1.6, 0.3, 0.2, 0.1],
        pops: [1.6 / 6.; 4],
        deposit: [0.1, 0.05, 0.02, 1.6],
        word: u32::MAX,
    });
    h.steps(&mut layer, 0..1, Look { drying: 1., rewet_lift: 0., pin: 0.7 });
    let [wettest, _, change, borders, _] = h.activity(&layer, layer.slot([0, 0]).unwrap());
    assert!(f32::from_bits(wettest) > 1.5, "evaporating shiny puddle remains wet: {}", f32::from_bits(wettest));
    assert_eq!(f32::from_bits(change), 0.0, "evaporation above cap must report zero displayed change, got {}", f32::from_bits(change));
    assert_eq!(borders, 0, "evaporation above cap must not dirty neighbours: {borders:#b}");
}

#[test]
fn reach_cache_skips_unchanged_tiles_and_invalidates_across_border() {
    let h = Harness::new(true);
    let tiles = [[0, 0], [1, 0]];
    let mut layer = h.layer(&tiles);
    h.set_tile(&layer, [0, 0], |[x, _]| if x >= 56 {
        Cell { state: [1.6, 0.5, 0.1, 0.1], pops: [1.6 / 6.; 4], deposit: [0., 0., 0., 1.6], word: u32::MAX }
    } else {
        Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.; 4], word: 0 }
    });
    h.set_tile(&layer, [1, 0], |_| Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.; 4], word: 0 });
    let out = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
    let view = out.create_view(&Default::default());
    h.run_with_uploads(|encoder, uploads| {
        layer.prepare_reach(encoder, uploads, &tiles).unwrap();
        layer.bake_prepared(encoder, [0, 0], None, &view, false).unwrap();
    });
    let slot0 = layer.slot([0, 0]).unwrap();
    let slot1 = layer.slot([1, 0]).unwrap();
    let read_dirty = |layer: &WetLayer, slot: u32| -> u32 {
        let buf = h.r.device.create_buffer(&wgpu::BufferDescriptor {
            label: None, size: 4, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false,
        });
        h.run(|encoder| encoder.copy_buffer_to_buffer(&layer.tile_flags, u64::from(slot) * 4, &buf, 0, 4));
        let bytes = h.mapped(&buf);
        u32::from_le_bytes(bytes[..4].try_into().unwrap())
    };
    assert_eq!(read_dirty(&layer, slot0), 0, "prepare_reach clears dirty flag for slot 0");
    assert_eq!(read_dirty(&layer, slot1), 0, "prepare_reach clears dirty flag for slot 1");

    let sentinel = vec![0.42f32; (PITCH * PITCH) as usize];
    let sentinel_bytes: Vec<u8> = sentinel.iter().flat_map(|v| v.to_le_bytes()).collect();
    let [ox, oy] = [slot0 % ATLAS_SLOTS * PITCH, slot0 / ATLAS_SLOTS * PITCH];
    h.r.queue.write_texture(
        wgpu::TexelCopyTextureInfo { texture: &layer.atlas.reach.texture, mip_level: 0, origin: wgpu::Origin3d { x: ox, y: oy, z: 0 }, aspect: wgpu::TextureAspect::All },
        &sentinel_bytes,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(PITCH * 4), rows_per_image: Some(PITCH) },
        wgpu::Extent3d { width: PITCH, height: PITCH, depth_or_array_layers: 1 },
    );
    h.run_with_uploads(|encoder, uploads| layer.prepare_reach(encoder, uploads, &[[0, 0]]).unwrap());
    let reach0 = h.read_region(
        wgpu::TexelCopyTextureInfo { texture: &layer.atlas.reach.texture, mip_level: 0, origin: wgpu::Origin3d { x: ox, y: oy, z: 0 }, aspect: wgpu::TextureAspect::All },
        wgpu::Extent3d { width: PITCH, height: PITCH, depth_or_array_layers: 1 },
    );
    let cached_val = f32::from_le_bytes(reach0[0..4].try_into().unwrap());
    assert_eq!(cached_val, 0.42, "clean reach tile must skip recomputation and keep cached reach: {cached_val}");

    let border_dab = [SimpleDab { center: [262., 128.], radii: [8.; 2], rotation: [1., 0.], hardness: 1., water: 1.5, absorbance: [0.5; 3], pickup: 1., flow: 1. }];
    h.inject(&mut layer, &border_dab);
    assert_eq!(read_dirty(&layer, slot1), 1, "inject dirties its own tile reach");
    assert_eq!(read_dirty(&layer, slot0), 1, "inject within 5 cells of west seam dirties neighbour tile reach");

    h.run_with_uploads(|encoder, uploads| {
        layer.prepare_reach(encoder, uploads, &[[0, 0]]).unwrap();
        layer.bake_prepared(encoder, [0, 0], None, &view, false).unwrap();
    });
    let baked_cached = float_pixels(&h.r, &out);
    let mut forced = layer.clone();
    forced.reach_reset = true;
    forced.topology_changed = true;
    let forced_out = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
    h.run_with_uploads(|encoder, uploads| forced.bake(encoder, uploads, [0, 0], None, &forced_out.create_view(&Default::default()), false).unwrap());
    assert_eq!(baked_cached, float_pixels(&h.r, &forced_out), "border-invalidated reach matches forced recomputation bit for bit");
}

#[test]
fn circular_footprints_exclude_untouched_corner_tiles() {
    let h = Harness::new(true);
    let tiles: Vec<[u32; 2]> = (0..5).flat_map(|y| (0..5).map(move |x| [x, y])).collect();
    let layer = h.layer(&tiles);
    let (_, _, gpu_dabs) = simple_brush_and_dabs(&[SimpleDab { center: [727., 727.], radii: [256.; 2], rotation: [1., 0.], hardness: 1., water: 1.5, absorbance: [0.5; 3], pickup: 1., flow: 1. }]).unwrap();
    let touched = layer.touched(&gpu_dabs, 0.0);
    assert!(touched.len() <= 12, "512 px circular touched set excludes untouched corners: {}", touched.len());
    assert!(!touched.contains(&layer.slot([4, 4]).unwrap()), "far corner tile [4, 4] is outside dab circle");
    assert!(!touched.contains(&layer.slot([4, 1]).unwrap()), "far corner tile [4, 1] is outside dab circle");
    assert!(!touched.contains(&layer.slot([1, 4]).unwrap()), "far corner tile [1, 4] is outside dab circle");
    let baked = super::wet::dab_support_tiles(&gpu_dabs, 0.0, CellPitch::Fine.bake_margin(), true, [5, 5]);
    assert!(!baked.contains(&[4, 4]), "far corner tile [4, 4] is outside 5-cell bake halo");
    assert!(baked.contains(&[2, 2]) && baked.contains(&[3, 2]) && baked.contains(&[2, 3]), "covered interior tiles are included");
}

#[test]
fn sub_threshold_rim_transfer_forwards_drift_and_schedules_neighbour_within_stalest() {
    let h = Harness::new(true);
    let tiles = [[0, 0], [1, 0]];
    let look = Look { drying: 0., rewet_lift: 0., pin: 0.7 };
    let out = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
    let out_view = out.create_view(&Default::default());
    let bake_transparent = |layer: &mut WetLayer, tile: [u32; 2]| {
        h.run_with_uploads(|encoder, uploads| layer.bake(encoder, uploads, tile, None, &out_view, false).unwrap());
        float_pixels(&h.r, &out)
    };
    let cases = [
        ("opposing_rim", [0., 0.0036, 0.], false),
        ("single_channel_sub_noticed", [0., 0., 0.], true),
    ];
    for (label, col63_rgb, expect_sub_noticed) in cases {
        let mut layer = h.layer(&tiles);
        h.set_tile(&layer, [0, 0], |[x, _]| {
            let rgb = if x == 63 { col63_rgb } else { [0.0036, 0., 0.] };
            Cell { state: [2., rgb[0], rgb[1], rgb[2]], pops: [0.; 4], deposit: [0., 0., 0., 2.], word: u32::MAX }
        });
        h.set_tile(&layer, [1, 0], |_| Cell { state: [2., 0., 0., 0.], pops: [0.; 4], deposit: [0., 0., 0., 2.], word: 3 });
        let before_b = bake_transparent(&mut layer, [1, 0]);
        h.steps(&mut layer, 1..2, look);
        let after_b = bake_transparent(&mut layer, [1, 0]);
        let px_delta = (0..4).map(|c| (after_b[128 * 256][c] - before_b[128 * 256][c]).abs()).fold(0f32, f32::max);
        assert!(px_delta > 0., "{label}: neighbour pixel (256, 128) moved by {px_delta}");
        let [_, _, change_a_bits, borders_a, _] = h.activity(&layer, layer.slot([0, 0]).unwrap());
        let [_, _, change_b_bits, borders_b, _] = h.activity(&layer, layer.slot([1, 0]).unwrap());
        let change_a = f32::from_bits(change_a_bits);
        let change_b = f32::from_bits(change_b_bits);
        assert!(change_a > 0., "{label}: tile A reports positive change: {change_a}");
        if expect_sub_noticed {
            assert!(change_a < 1. / 16384., "{label}: expected sub-NOTICED change, got {change_a}");
        }
        assert_ne!(borders_a & 1, 0, "{label}: tile A forwards east rim border bit: {borders_a:#b}");
        let doc = crate::layer_tests::placement::paint_document([512, 256], label);
        let target = crate::layer_tests::placement::target(&doc);
        let mut wet = super::Wet::default();
        let charge = h.r.raster_tiers.paint.charge(0);
        wet.create(target, layer, super::wet::WashState::new(super::wet::Context { paper: None, selection: None, alpha_locked: false }), charge);
        for &tile in &tiles {
            wet.wrote(target, tile);
        }
        wet.advance(target, 1);
        wet.sample(target, |tile| if tile == [0, 0] { (change_a, borders_a) } else { (change_b, borders_b) });
        let target_state = wet.target(target).unwrap();
        assert!(target_state.due([1, 0], 0, 0).is_none(), "{label}: sub-epsilon change waits before STALEST");
        assert!(target_state.due([1, 0], 0, super::wet::STALEST).is_some(), "{label}: tile B must become due within STALEST frames");
    }
}

#[test]
fn opposing_channel_stripe_change_bound_covers_baked_transparent_delta() {
    let h = Harness::new(true);
    let mut layer = h.layer(&[[0, 0]]);
    h.set_tile(&layer, [0, 0], |[x, _]| {
        let rgb = if (x / 2) % 2 == 0 { [0.12, 0., 0.] } else { [0., 0.12, 0.] };
        Cell { state: [2., rgb[0], rgb[1], rgb[2]], pops: [0.; 4], deposit: [0., 0., 0., 2.], word: u32::MAX }
    });
    let out = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
    let out_view = out.create_view(&Default::default());
    let bake_transparent = |layer: &mut WetLayer| {
        h.run_with_uploads(|encoder, uploads| layer.bake(encoder, uploads, [0, 0], None, &out_view, false).unwrap());
        float_pixels(&h.r, &out)
    };
    let before = bake_transparent(&mut layer);
    h.steps(&mut layer, 1..2, Look { drying: 0., rewet_lift: 0., pin: 0.7 });
    let [_, _, change_bits, _, _] = h.activity(&layer, layer.slot([0, 0]).unwrap());
    let reported = f32::from_bits(change_bits);
    let after = bake_transparent(&mut layer);
    let max_baked = before.iter().zip(&after)
        .flat_map(|(a, b)| (0..4).map(move |c| (a[c] - b[c]).abs()))
        .fold(0f32, f32::max);
    let green_84_128 = (after[128 * 256 + 84][1] - before[128 * 256 + 84][1]).abs();
    assert!(green_84_128 * 255. > 0.75, "expected ~0.81 8-bit green step at (84, 128), got {}", green_84_128 * 255.);
    assert!(reported >= max_baked, "reported change {reported} must cover baked delta {max_baked}");
    assert!(reported >= super::wet::EPSILON, "reported change {reported} must reach EPSILON {}", super::wet::EPSILON);
}

fn read_coarse_rgba(h: &Harness, texture: &wgpu::Texture, layer: &WetLayer, ctile: [u32; 2]) -> Vec<[f32; 4]> {
    let slot = layer.coarse.tile_slot(ctile).unwrap();
    let [x, y] = [slot % coarse::COARSE_SLOTS * coarse::COARSE_TILE, slot / coarse::COARSE_SLOTS * coarse::COARSE_TILE];
    let source = wgpu::TexelCopyTextureInfo { texture, mip_level: 0, origin: wgpu::Origin3d { x, y, z: 0 }, aspect: wgpu::TextureAspect::All };
    let extent = wgpu::Extent3d { width: coarse::COARSE_TILE, height: coarse::COARSE_TILE, depth_or_array_layers: 1 };
    h.read_region(source, extent).as_chunks::<16>().0.iter()
        .map(|b| std::array::from_fn(|i| f32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap()))).collect()
}

fn read_coarse_r32(h: &Harness, texture: &wgpu::Texture, layer: &WetLayer, ctile: [u32; 2]) -> Vec<f32> {
    let slot = layer.coarse.tile_slot(ctile).unwrap();
    let [x, y] = [slot % coarse::COARSE_SLOTS * coarse::COARSE_TILE, slot / coarse::COARSE_SLOTS * coarse::COARSE_TILE];
    let source = wgpu::TexelCopyTextureInfo { texture, mip_level: 0, origin: wgpu::Origin3d { x, y, z: 0 }, aspect: wgpu::TextureAspect::All };
    let extent = wgpu::Extent3d { width: coarse::COARSE_TILE, height: coarse::COARSE_TILE, depth_or_array_layers: 1 };
    h.read_region(source, extent).as_chunks::<4>().0.iter()
        .map(|b| f32::from_le_bytes(*b)).collect()
}

fn run_coarse_only(h: &Harness, layer: &mut WetLayer) {
    h.run_with_uploads(|encoder, uploads| {
        layer.prepare(encoder, uploads).unwrap();
        if layer.coarse.step(
            &layer.device, &layer.pipelines.coarse, encoder, uploads, layer.extent, layer.selected,
            &layer.slots, &layer.resident, layer.parity, &layer.atlas.fields, &layer.atlas.link,
            &layer.atlas.carry_f16, &layer.atlas.flux_a, &layer.atlas.flux_b, &layer.atlas.act_r32,
            &layer.pipelines.linear_clamp, &layer.activity, &layer.tile_flags,
        ).unwrap() {
            layer.parity = 1 - layer.parity;
        }
    });
}

struct CpuCoarseOut {
    meta: Vec<[f32; 3]>,
    u: Vec<[f32; 2]>,
    q: Vec<f32>,
    state_balanced: Vec<[f32; 4]>,
    state_literal: Vec<[f32; 4]>,
}

fn cpu_unsliced_coarse_step(
    w_cells: usize,
    h_cells: usize,
    cap: f32,
    state_in: &[[f32; 4]],
    u_prev: &[[f32; 2]],
    forces: &[CoarseForce],
) -> CpuCoarseOut {
    let f = coarse::COARSE_F as usize;
    let wc = w_cells / f;
    let hc = h_cells / f;
    let cidx = |x: i32, y: i32| -> usize {
        let cx = x.clamp(0, wc as i32 - 1) as usize;
        let cy = y.clamp(0, hc as i32 - 1) as usize;
        cy * wc + cx
    };
    let fidx = |x: i32, y: i32| -> usize {
        let fx = x.clamp(0, w_cells as i32 - 1) as usize;
        let fy = y.clamp(0, h_cells as i32 - 1) as usize;
        fy * w_cells + fx
    };
    let mut mf = vec![0f32; w_cells * h_cells];
    let mut film = vec![0f32; w_cells * h_cells];
    for i in 0..state_in.len() {
        let fl = (state_in[i][0] - cap).max(0.0);
        film[i] = fl;
        let t = (fl / 0.3).clamp(0.0, 1.0);
        mf[i] = t * t;
    }
    let mut mc_raw = vec![0f32; wc * hc];
    let mut film_c = vec![0f32; wc * hc];
    for cy in 0..hc {
        for cx in 0..wc {
            let (mut sm, mut sf) = (0f32, 0f32);
            for dy in 0..f {
                for dx in 0..f {
                    let i = (cy * f + dy) * w_cells + (cx * f + dx);
                    sm += mf[i];
                    sf += film[i];
                }
            }
            mc_raw[cy * wc + cx] = sm / 25.0;
            film_c[cy * wc + cx] = sf / 25.0;
        }
    }
    let blur_2d = |src: &[f32], gw: usize, gh: usize| -> Vec<f32> {
        let mut out = vec![0f32; gw * gh];
        let at = |x: i32, y: i32| src[y.clamp(0, gh as i32 - 1) as usize * gw + x.clamp(0, gw as i32 - 1) as usize];
        for y in 0..gh as i32 {
            for x in 0..gw as i32 {
                let c = at(x, y);
                let ax = (at(x + 1, y) + at(x - 1, y)) + (at(x, y + 1) + at(x, y - 1));
                let dg = (at(x + 1, y + 1) + at(x - 1, y - 1)) + (at(x - 1, y + 1) + at(x + 1, y - 1));
                out[y as usize * gw + x as usize] = (4.0 * c + 2.0 * ax + dg) / 16.0;
            }
        }
        out
    };
    let mc = blur_2d(&mc_raw, wc, hc);
    let live: Vec<f32> = mc.iter().map(|&v| smoothstep(0.0, 0.1, v)).collect();
    let mut u = u_prev.to_vec();
    for cy in 0..hc {
        for cx in 0..wc {
            let xf = (cx * f) as f32 + 2.0;
            let yf = (cy * f) as f32 + 2.0;
            let cur = &mut u[cy * wc + cx];
            for force in forces {
                let dist = (xf - force.center[0]).hypot(yf - force.center[1]);
                let a = ((1.0 - dist / (force.radius + 2.5)) * 2.0).clamp(0.0, 1.0);
                if a > 0.0 {
                    cur[0] += (force.drag * a) * (force.goal[0] - cur[0]);
                    cur[1] += (force.drag * a) * (force.goal[1] - cur[1]);
                }
            }
        }
    }
    let bilerp2 = |field: &[[f32; 2]], gw: usize, gh: usize, px: f32, py: f32| -> [f32; 2] {
        let sx = px.clamp(0.0, (gw - 1) as f32);
        let sy = py.clamp(0.0, (gh - 1) as f32);
        let x0 = (sx.floor() as usize).min(gw.saturating_sub(2));
        let y0 = (sy.floor() as usize).min(gh.saturating_sub(2));
        let x1 = (x0 + 1).min(gw - 1);
        let y1 = (y0 + 1).min(gh - 1);
        let fx = sx - x0 as f32;
        let fy = sy - y0 as f32;
        let p00 = field[y0 * gw + x0];
        let p10 = field[y0 * gw + x1];
        let p01 = field[y1 * gw + x0];
        let p11 = field[y1 * gw + x1];
        [0, 1].map(|k| {
            let a = p00[k] + (p10[k] - p00[k]) * fx;
            let b = p01[k] + (p11[k] - p01[k]) * fx;
            a + (b - a) * fy
        })
    };
    let mut u_adv = vec![[0f32; 2]; wc * hc];
    for cy in 0..hc {
        for cx in 0..wc {
            let idx = cy * wc + cx;
            let mut v = bilerp2(&u, wc, hc, cx as f32 - u[idx][0] / f as f32, cy as f32 - u[idx][1] / f as f32);
            let tau = (1.5 * film_c[idx] * film_c[idx]).min(1.0);
            let decay = (-1.0 / (60.0 * tau).max(1e-3)).exp();
            v[0] *= decay;
            v[1] *= decay;
            u_adv[idx] = v;
        }
    }
    let mut vort = vec![0f32; wc * hc];
    for cy in 0..hc as i32 {
        for cx in 0..wc as i32 {
            vort[cy as usize * wc + cx as usize] = 0.5 * (u_adv[cidx(cx + 1, cy)][1] - u_adv[cidx(cx - 1, cy)][1])
                - 0.5 * (u_adv[cidx(cx, cy + 1)][0] - u_adv[cidx(cx, cy - 1)][0]);
        }
    }
    let mut u_conf = vec![[0f32; 2]; wc * hc];
    for cy in 0..hc as i32 {
        for cx in 0..wc as i32 {
            let idx = cy as usize * wc + cx as usize;
            let gx = 0.5 * (vort[cidx(cx + 1, cy)].abs() - vort[cidx(cx - 1, cy)].abs());
            let gy = 0.5 * (vort[cidx(cx, cy + 1)].abs() - vort[cidx(cx, cy - 1)].abs());
            let norm = gx.hypot(gy) + 1e-6;
            let t = (film_c[idx] / 0.3).clamp(0.0, 1.0);
            let gate = t * t;
            let mut fx = 0.15 * gate * vort[idx] / norm * gy;
            let mut fy = -0.15 * gate * vort[idx] / norm * gx;
            let mag = fx.hypot(fy);
            if mag > 0.6 {
                let s = 0.6 / mag.max(1e-9);
                fx *= s;
                fy *= s;
            }
            u_conf[idx] = [(u_adv[idx][0] + fx) * live[idx], (u_adv[idx][1] + fy) * live[idx]];
        }
    }
    let mut u_visc = vec![[0f32; 2]; wc * hc];
    for cy in 0..hc as i32 {
        for cx in 0..wc as i32 {
            let idx = cy as usize * wc + cx as usize;
            let u0 = u_conf[idx];
            let ue = u_conf[cidx(cx + 1, cy)];
            let uw = u_conf[cidx(cx - 1, cy)];
            let us = u_conf[cidx(cx, cy + 1)];
            let un = u_conf[cidx(cx, cy - 1)];
            u_visc[idx] = [0, 1].map(|k| (u0[k] + 0.05 * ((ue[k] + uw[k]) + (us[k] + un[k]) - 4.0 * u0[k])) * live[idx]);
        }
    }
    let u_zero = |x: i32, y: i32| -> [f32; 2] {
        if x < 0 || y < 0 || x >= wc as i32 || y >= hc as i32 { [0.0; 2] } else { u_visc[y as usize * wc + x as usize] }
    };
    let mut div = vec![0f32; wc * hc];
    for cy in 0..hc as i32 {
        for cx in 0..wc as i32 {
            div[cy as usize * wc + cx as usize] = 0.5 * ((u_zero(cx + 1, cy)[0] - u_zero(cx - 1, cy)[0])
                + (u_zero(cx, cy + 1)[1] - u_zero(cx, cy - 1)[1]));
        }
    }
    let mut q = vec![0f32; wc * hc];
    for _ in 0..12 {
        let mut next = vec![0f32; wc * hc];
        for cy in 0..hc as i32 {
            for cx in 0..wc as i32 {
                let idx = cy as usize * wc + cx as usize;
                let nb = (q[cidx(cx + 1, cy)] + q[cidx(cx - 1, cy)]) + (q[cidx(cx, cy + 1)] + q[cidx(cx, cy - 1)]);
                let tau = (1.5 * film_c[idx].powi(2)).min(1.0);
                if tau > 0.0 {
                    let length_sq = 9810.0 * (2.1 * film_c[idx]) / (3600.0 * (1.0 + 1.0 / (60.0 * tau)));
                    next[idx] = (nb - div[idx]) * live[idx] / (4.0 + 1.69f32.powi(2) / length_sq);
                }
            }
        }
        q = next;
    }
    let mut u_proj = vec![[0f32; 2]; wc * hc];
    let mut e = vec![0f32; wc * hc];
    for cy in 0..hc as i32 {
        for cx in 0..wc as i32 {
            let idx = cy as usize * wc + cx as usize;
            let gx = 0.5 * (q[cidx(cx + 1, cy)] - q[cidx(cx - 1, cy)]);
            let gy = 0.5 * (q[cidx(cx, cy + 1)] - q[cidx(cx, cy - 1)]);
            let ux = (u_visc[idx][0] - gx) * live[idx];
            let uy = (u_visc[idx][1] - gy) * live[idx];
            u_proj[idx] = [ux, uy];
            e[idx] = (ux * ux + uy * uy) * mc[idx];
        }
    }
    let mut tea_c = vec![[0f32; 2]; wc * hc];
    for cy in 0..hc as i32 {
        for cx in 0..wc as i32 {
            tea_c[cy as usize * wc + cx as usize] = [
                0.5 * (e[cidx(cx + 1, cy)] - e[cidx(cx - 1, cy)]) / f as f32,
                0.5 * (e[cidx(cx, cy + 1)] - e[cidx(cx, cy - 1)]) / f as f32,
            ];
        }
    }
    let md = blur_2d(&blur_2d(&mf, w_cells, h_cells), w_cells, h_cells);
    let mut disp = vec![[0f32; 2]; w_cells * h_cells];
    let mut tea = vec![[0f32; 2]; w_cells * h_cells];
    let mut in_reg = vec![false; w_cells * h_cells];
    for fy in 0..h_cells {
        for fx in 0..w_cells {
            let idx = fy * w_cells + fx;
            let cp = [(fx as f32 - 2.0) / f as f32, (fy as f32 - 2.0) / f as f32];
            let bu = bilerp2(&u_proj, wc, hc, cp[0], cp[1]);
            let dr = [bu[0] * md[idx], bu[1] * md[idx]];
            let mag = dr[0].hypot(dr[1]);
            let fade = smoothstep(0.025, 0.075, mag);
            if mag > 0.025 {
                disp[idx] = [dr[0] * fade, dr[1] * fade];
                let bt = bilerp2(&tea_c, wc, hc, cp[0], cp[1]);
                tea[idx] = [bt[0] * mf[idx], bt[1] * mf[idx]];
                in_reg[idx] = true;
            }
        }
    }
    let bilerp4 = |field: &[[f32; 4]], px: f32, py: f32| -> [f32; 4] {
        let sx = px.clamp(0.0, (w_cells - 1) as f32);
        let sy = py.clamp(0.0, (h_cells - 1) as f32);
        let x0 = (sx.floor() as usize).min(w_cells - 2);
        let y0 = (sy.floor() as usize).min(h_cells - 2);
        let fx = sx - x0 as f32;
        let fy = sy - y0 as f32;
        let w00 = (1.0 - fx) * (1.0 - fy);
        let w10 = fx * (1.0 - fy);
        let w01 = (1.0 - fx) * fy;
        let w11 = fx * fy;
        let (a, b, c, d) = (field[y0 * w_cells + x0], field[y0 * w_cells + x0 + 1], field[(y0 + 1) * w_cells + x0], field[(y0 + 1) * w_cells + x0 + 1]);
        [0, 1, 2, 3].map(|k| a[k] * w00 + b[k] * w10 + c[k] * w01 + d[k] * w11)
    };
    let bounds4 = |px: f32, py: f32| -> ([f32; 4], [f32; 4]) {
        let sx = px.clamp(0.0, (w_cells - 1) as f32);
        let sy = py.clamp(0.0, (h_cells - 1) as f32);
        let x0 = (sx.floor() as usize).min(w_cells - 2);
        let y0 = (sy.floor() as usize).min(h_cells - 2);
        let taps = [state_in[y0 * w_cells + x0], state_in[y0 * w_cells + x0 + 1], state_in[(y0 + 1) * w_cells + x0], state_in[(y0 + 1) * w_cells + x0 + 1]];
        let lo = [0, 1, 2, 3].map(|k| taps.iter().map(|t| t[k]).fold(f32::INFINITY, f32::min));
        let hi = [0, 1, 2, 3].map(|k| taps.iter().map(|t| t[k]).fold(f32::NEG_INFINITY, f32::max));
        (lo, hi)
    };
    let mut fwd = vec![[0f32; 4]; w_cells * h_cells];
    let mut srcs = vec![([0f32; 2], [0f32; 2]); w_cells * h_cells];
    for fy in 0..h_cells {
        for fx in 0..w_cells {
            let idx = fy * w_cells + fx;
            let d = disp[idx];
            let mx = (fx as f32 - 0.5 * d[0]).clamp(0.0, (w_cells - 1) as f32);
            let my = (fy as f32 - 0.5 * d[1]).clamp(0.0, (h_cells - 1) as f32);
            let d_mid = bilerp2(&disp, w_cells, h_cells, mx, my);
            let src = [(fx as f32 - d_mid[0]).clamp(0.0, (w_cells - 1) as f32), (fy as f32 - d_mid[1]).clamp(0.0, (h_cells - 1) as f32)];
            let tsrc = [(src[0] + tea[idx][0]).clamp(0.0, (w_cells - 1) as f32), (src[1] + tea[idx][1]).clamp(0.0, (h_cells - 1) as f32)];
            srcs[idx] = (src, tsrc);
            let wf = bilerp4(state_in, src[0], src[1])[0];
            let sf = bilerp4(state_in, tsrc[0], tsrc[1]);
            fwd[idx] = [wf, sf[1], sf[2], sf[3]];
        }
    }
    let mut mc_out = state_in.to_vec();
    let mut lo_all = vec![[0f32; 4]; w_cells * h_cells];
    let mut hi_all = vec![[0f32; 4]; w_cells * h_cells];
    let (mut before, mut after, mut room_up, mut room_dn) = ([0f64; 4], [0f64; 4], [0f64; 4], [0f64; 4]);
    for fy in 0..h_cells {
        for fx in 0..w_cells {
            let idx = fy * w_cells + fx;
            if !in_reg[idx] { continue; }
            let (src, tsrc) = srcs[idx];
            let rw = bilerp4(&fwd, 2.0 * fx as f32 - src[0], 2.0 * fy as f32 - src[1])[0];
            let rs = bilerp4(&fwd, 2.0 * fx as f32 - tsrc[0], 2.0 * fy as f32 - tsrc[1]);
            let (bw_lo, bw_hi) = bounds4(src[0], src[1]);
            let (bs_lo, bs_hi) = bounds4(tsrc[0], tsrc[1]);
            let lo = [bw_lo[0], bs_lo[1], bs_lo[2], bs_lo[3]];
            let hi = [bw_hi[0], bs_hi[1], bs_hi[2], bs_hi[3]];
            let rev = [rw, rs[1], rs[2], rs[3]];
            let val = [0, 1, 2, 3].map(|k| (fwd[idx][k] + 0.5 * (state_in[idx][k] - rev[k])).clamp(lo[k], hi[k]));
            mc_out[idx] = val;
            lo_all[idx] = lo;
            hi_all[idx] = hi;
            for k in 0..4 {
                before[k] += f64::from(state_in[idx][k]);
                after[k] += f64::from(val[k]);
                room_up[k] += f64::from((hi[k] - val[k]).max(0.0));
                room_dn[k] += f64::from((val[k] - lo[k]).max(0.0));
            }
        }
    }
    let mut scales = [1f32; 4];
    for k in 1..4 {
        scales[k] = if before[k] <= 0.0 {
            0.0
        } else if after[k] > 1e-12 {
            (before[k] / after[k]).clamp(0.9, 1.1) as f32
        } else {
            1.0
        };
    }
    let mut state_literal = mc_out.clone();
    for fy in 0..h_cells {
        for fx in 0..w_cells {
            let idx = fy * w_cells + fx;
            if !in_reg[idx] { continue; }
            for k in 1..4 {
                state_literal[idx][k] *= scales[k];
            }
        }
    }
    let _ = (lo_all, hi_all, room_up, room_dn, fidx, srcs);
    let meta = (0..wc * hc).map(|i| [mc[i], live[i], film_c[i]]).collect();
    CpuCoarseOut { meta, u: u_proj, q, state_balanced: state_literal.clone(), state_literal }
}

#[test]
fn distant_tiles_keep_their_fields_when_another_part_of_the_wash_moves() {
    let h = Harness::new(true);
    let tiles: Vec<_> = (0..8).map(|x| [x, 0]).collect();
    let far = [7, 0];
    let mut layer = h.layer_in(&tiles, [8 * 256, 256]);
    for &tile in &tiles {
        h.set_tile(&layer, tile, |[x, _]| prewet(1.6, if x % 16 < 8 { 0.8 } else { 0.2 }));
    }
    let fields = |layer: &WetLayer, tile| (0..4).map(|i| h.tile_field(layer, i, tile)).collect::<Vec<_>>();
    let stationary = fields(&layer, far);
    let moving = fields(&layer, tiles[0]);
    let stale = 3.0_f32.to_le_bytes().repeat((4 * SLOT_CELLS * SLOT_CELLS) as usize);
    h.r.queue.write_texture(slot_copy(layer.flux_textures()[0], layer.slot(far).unwrap(), CellPitch::Fine),
        &stale, wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(16 * SLOT_CELLS), rows_per_image: None }, SLOT_EXTENT);
    layer.push_coarse_forces(&[CoarseForce::from_velocity([32., 32.], 12., [0.06, 0.], 4.)]);
    h.run_with_uploads(|encoder, uploads| layer.step_coarse(encoder, uploads).unwrap());
    let peak = |t| read_coarse_rgba(&h, t, &layer, [0, 0]).into_iter().map(|v| v[0].abs().max(v[1].abs())).fold(0.0_f32, f32::max);
    let (velocity, energy_gradient) = (peak(layer.coarse.u_texture()), peak(layer.coarse.u_aux_texture()));
    assert!(velocity > 0.025 && energy_gradient < 0.0125, "velocity {velocity}, energy gradient {energy_gradient}");
    assert!(fields(&layer, tiles[0]) != moving);
    assert!(fields(&layer, far) == stationary);
}

#[test]
fn coarse_fields_and_carry_match_unsliced_f5_reference_across_tile_corner() {
    let h = Harness::new(true);
    let tiles = [[0, 0], [1, 0], [0, 1], [1, 1]];
    let extent = [512, 512];
    let mut layer = h.layer_in(&tiles, extent);
    let p_flat = 1.0 - f32::from(255 - paper_u8(128)) / 255.0;
    let cap = 0.7 + 0.6 * (1.0 - p_flat);
    let seed = |[x, y]: [u32; 2]| {
        let dx = x as f32 - 66.0;
        let dy = y as f32 - 66.0;
        let r = dx.hypot(dy);
        if r <= 38.0 {
            let w = 1.75 - 0.5 * (r / 38.0).powi(2);
            let sr = 0.6 * (1.0 - ((x as f32 - 56.0).hypot(y as f32 - 62.0) / 36.0).clamp(0.0, 1.0));
            let sg = 0.5 * (1.0 - ((x as f32 - 74.0).hypot(y as f32 - 72.0) / 36.0).clamp(0.0, 1.0));
            let sb = 0.4 * (1.0 - ((x as f32 - 64.0).hypot(y as f32 - 52.0) / 36.0).clamp(0.0, 1.0));
            Cell { state: [w, sr, sg, sb], pops: [w / 6.0; 4], deposit: [0., 0., 0., w / cap], word: u32::MAX }
        } else {
            Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.; 4], word: 0 }
        }
    };
    let mut cpu_state = vec![[0f32; 4]; 128 * 128];
    for &tile in &tiles {
        h.set_tile(&layer, tile, seed);
        for ly in 0..64 {
            for lx in 0..64 {
                let gx = tile[0] * 64 + lx;
                let gy = tile[1] * 64 + ly;
                cpu_state[(gy * 128 + gx) as usize] = seed([gx, gy]).state;
            }
        }
    }
    let forces = [
        CoarseForce::from_velocity([58.0, 62.0], 11.0, [2.0, 0.2], 1.0),
        CoarseForce::from_velocity([64.0, 64.0], 11.0, [1.7, 0.8], 1.0),
        CoarseForce::from_velocity([70.0, 70.0], 11.0, [1.2, 1.4], 1.0),
        CoarseForce::from_velocity([76.0, 78.0], 11.0, [0.8, 1.9], 1.0),
    ];
    let wc = 128 / 5;
    let hc = 128 / 5;
    let mut cpu_u = vec![[0f32; 2]; wc * hc];
    let mut last_cpu = None;
    let mut max_state_t0 = 0f32;
    let mut max_state_t1 = 0f32;
    let mut sum_l1 = 0f64;
    let mut tick0_errs = (0f32, 0f32, 0f32);
    for tick_idx in 0..2 {
        let tick_forces = if tick_idx == 0 { &forces[..] } else { &[][..] };
        layer.push_coarse_forces(tick_forces);
        run_coarse_only(&h, &mut layer);
        let out = cpu_unsliced_coarse_step(128, 128, cap, &cpu_state, &cpu_u, tick_forces);
        if tick_idx == 0 {
            for cty in 0..2u32 {
                for ctx in 0..2u32 {
                    let gpu_meta = read_coarse_rgba(&h, layer.coarse.meta_texture(), &layer, [ctx, cty]);
                    let gpu_u = read_coarse_rgba(&h, layer.coarse.u_texture(), &layer, [ctx, cty]);
                    let gpu_q = read_coarse_r32(&h, layer.coarse.q_texture(), &layer, [ctx, cty]);
                    for ly in 0..16u32 {
                        for lx in 0..16u32 {
                            let cx = (ctx * 16 + lx) as usize;
                            let cy = (cty * 16 + ly) as usize;
                            if cx >= wc || cy >= hc { continue; }
                            let ci = cy * wc + cx;
                            let li = (ly * 16 + lx) as usize;
                            for k in 0..3 { tick0_errs.0 = tick0_errs.0.max((gpu_meta[li][k] - out.meta[ci][k]).abs()); }
                            for k in 0..2 { tick0_errs.1 = tick0_errs.1.max((gpu_u[li][k] - out.u[ci][k]).abs()); }
                            tick0_errs.2 = tick0_errs.2.max((gpu_q[li] - out.q[ci]).abs());
                        }
                    }
                }
            }
        }
        for &tile in &tiles {
            let cells = h.tile_rgba(&layer, 0, tile);
            for ly in 0..64 {
                for lx in 0..64 {
                    let gx = tile[0] as usize * 64 + lx;
                    let gy = tile[1] as usize * 64 + ly;
                    let ci = gy * 128 + gx;
                    let g = cells[ly * 64 + lx];
                    for k in 0..4 {
                        let d = (g[k] - out.state_balanced[ci][k]).abs();
                        if tick_idx == 0 {
                            max_state_t0 = max_state_t0.max(d);
                        } else {
                            sum_l1 += f64::from(d);
                            max_state_t1 = max_state_t1.max(d);
                        }
                    }
                }
            }
        }
        cpu_u = out.u.clone();
        cpu_state = out.state_balanced.clone();
        last_cpu = Some(out);
    }
    let cpu = last_cpu.unwrap();

    let (mut max_meta, mut max_u, mut max_q) = (0f32, 0f32, 0f32);
    for cty in 0..2u32 {
        for ctx in 0..2u32 {
            let gpu_meta = read_coarse_rgba(&h, layer.coarse.meta_texture(), &layer, [ctx, cty]);
            let gpu_u = read_coarse_rgba(&h, layer.coarse.u_texture(), &layer, [ctx, cty]);
            let gpu_q = read_coarse_r32(&h, layer.coarse.q_texture(), &layer, [ctx, cty]);
            for ly in 0..16u32 {
                for lx in 0..16u32 {
                    let cx = (ctx * 16 + lx) as usize;
                    let cy = (cty * 16 + ly) as usize;
                    if cx >= wc || cy >= hc { continue; }
                    let ci = cy * wc + cx;
                    let li = (ly * 16 + lx) as usize;
                    for k in 0..3 { max_meta = max_meta.max((gpu_meta[li][k] - cpu.meta[ci][k]).abs()); }
                    for k in 0..2 { max_u = max_u.max((gpu_u[li][k] - cpu.u[ci][k]).abs()); }
                    max_q = max_q.max((gpu_q[li] - cpu.q[ci]).abs());
                }
            }
        }
    }
    assert!(tick0_errs.0 < 1e-4, "tick 0 coarse meta max err {}", tick0_errs.0);
    assert!(tick0_errs.2 < 5e-4, "tick 0 12-Jacobi q max err {}", tick0_errs.2);
    assert!(tick0_errs.1 < 5e-4, "tick 0 projected u max err {}", tick0_errs.1);
    assert!(max_meta < 5e-3, "tick 1 coarse meta max err {max_meta}");
    assert!(max_q < 5e-3, "tick 1 12-Jacobi q max err {max_q}");
    assert!(max_u < 5e-3, "tick 1 projected u max err {max_u}");

    let mut gpu_totals = [0f64; 4];
    let mut cpu_bal_totals = [0f64; 4];
    let mut cpu_lit_totals = [0f64; 4];
    let mut bal_vs_lit_l1 = 0f64;
    for &tile in &tiles {
        let cells = h.tile_rgba(&layer, 0, tile);
        for ly in 0..64 {
            for lx in 0..64 {
                let gx = tile[0] as usize * 64 + lx;
                let gy = tile[1] as usize * 64 + ly;
                let ci = gy * 128 + gx;
                let g = cells[ly * 64 + lx];
                for k in 0..4 {
                    gpu_totals[k] += f64::from(g[k]);
                    cpu_bal_totals[k] += f64::from(cpu.state_balanced[ci][k]);
                    cpu_lit_totals[k] += f64::from(cpu.state_literal[ci][k]);
                    bal_vs_lit_l1 += f64::from((cpu.state_balanced[ci][k] - cpu.state_literal[ci][k]).abs());
                }
            }
        }
    }
    let mean_l1 = sum_l1 / (128.0 * 128.0 * 4.0);
    assert!(max_state_t0 < 2e-2, "tick 0 GPU carry v2 matches unsliced CPU F=5 reference: max_err={max_state_t0}");
    assert!(
        mean_l1 < 2e-4 && max_state_t1 < 2e-2,
        "tick 1 GPU carry v2 matches unsliced CPU F=5 reference: max_err={max_state_t1} mean_l1={mean_l1}"
    );
    let water_rel = (gpu_totals[0] - cpu_lit_totals[0]).abs() / cpu_lit_totals[0].max(1e-9);
    assert!(water_rel < 2e-3, "water total matches unsliced CPU reference: gpu={} cpu={} rel={water_rel}", gpu_totals[0], cpu_lit_totals[0]);
    for k in 1..4 {
        let rel = (gpu_totals[k] - cpu_bal_totals[k]).abs() / cpu_bal_totals[k].max(1e-9);
        assert!(rel < 2e-5, "channel {k} mass conserved: gpu={} cpu={} rel={rel}", gpu_totals[k], cpu_bal_totals[k]);
    }
    let _ = bal_vs_lit_l1;
}

#[test]
fn coarse_turn_across_tile_corner_is_slot_permutation_invariant_and_swirls() {
    let h = Harness::new(false);
    let extent = [512, 512];
    let tiles_a = [[0, 0], [1, 0], [0, 1], [1, 1]];
    let tiles_b = [[1, 1], [0, 1], [1, 0], [0, 0]];
    let seed = |[x, y]: [u32; 2]| {
        let r = (x as f32 - 64.0).hypot(y as f32 - 64.0);
        if r <= 44.0 {
            let w = 1.65;
            let sr = if x < 64 { 0.8 } else { 0.1 };
            let sg = if y < 64 { 0.7 } else { 0.1 };
            Cell { state: [w, sr, sg, 0.2], pops: [w / 6.0; 4], deposit: [0., 0., 0., 1.65], word: u32::MAX }
        } else {
            Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.; 4], word: 0 }
        }
    };
    let turn_forces = [
        vec![CoarseForce::from_velocity([50.0, 56.0], 10.0, [2.2, 0.0], 1.0)],
        vec![CoarseForce::from_velocity([60.0, 58.0], 10.0, [1.8, 1.0], 1.0)],
        vec![CoarseForce::from_velocity([68.0, 66.0], 10.0, [0.8, 2.0], 1.0)],
        vec![CoarseForce::from_velocity([66.0, 76.0], 10.0, [-0.4, 2.1], 1.0)],
    ];
    let run_order = |order: &[[u32; 2]], decoy: bool| {
        let mut layer = h.layer_in(&[], extent);
        if decoy {
            h.add(&mut layer, &[[1, 1], [0, 0]]);
            layer.release([1, 1]);
            layer.release([0, 0]);
        }
        h.add(&mut layer, order);
        for &tile in order { h.set_tile(&layer, tile, seed); }
        let before = h.totals(&layer, &tiles_a);
        for (i, f) in turn_forces.iter().enumerate() {
            layer.push_coarse_forces(f);
            h.steps(&mut layer, (i as u64 + 1)..(i as u64 + 2), TRANSPORT);
        }
        let u_after_turn: Vec<Vec<[f32; 4]>> = [(0, 0), (1, 0), (0, 1), (1, 1)].into_iter()
            .map(|(cx, cy)| read_coarse_rgba(&h, layer.coarse.u_texture(), &layer, [cx, cy])).collect();
        for i in 5..11u64 {
            h.steps(&mut layer, i..(i + 1), TRANSPORT);
        }
        let after = h.totals(&layer, &tiles_a);
        let water_rel = (after[0] - before[0]).abs() / before[0].max(1e-9);
        assert!(water_rel < 2e-2, "unscaled water drift stays bounded across turn + coast: rel={water_rel}");
        for k in 1..4 {
            let rel = (after[k] - before[k]).abs() / before[k].max(1e-9);
            assert!(rel < 2e-5, "channel {k} mass conserved across turn + coast: rel={rel}");
        }
        let out = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
        let view = out.create_view(&Default::default());
        let baked: Vec<Vec<u8>> = tiles_a.iter().map(|&tile| {
            h.run_with_uploads(|encoder, uploads| layer.bake(encoder, uploads, tile, None, &view, false).unwrap());
            h.read_region(out.as_image_copy(), wgpu::Extent3d { width: PAGE_SIZE, height: PAGE_SIZE, depth_or_array_layers: 1 })
        }).collect();
        (baked, u_after_turn)
    };
    let (baked_a, u_a) = run_order(&tiles_a, false);
    let (baked_b, _) = run_order(&tiles_b, true);
    for (i, (a, b)) in baked_a.iter().zip(&baked_b).enumerate() {
        assert_eq!(a, b, "tile {i} native baked bytes must be bit-identical under slot permutation");
    }
    let u_at = |cx: usize, cy: usize| -> [f32; 2] {
        let t = (cy / 16) * 2 + (cx / 16);
        let p = u_a[t][(cy % 16) * 16 + (cx % 16)];
        [p[0], p[1]]
    };
    let mut signed_vort = 0f32;
    for cy in 11..15 {
        for cx in 10..14 {
            let dvdx = 0.5 * (u_at(cx + 1, cy)[1] - u_at(cx - 1, cy)[1]);
            let dudy = 0.5 * (u_at(cx, cy + 1)[0] - u_at(cx, cy - 1)[0]);
            signed_vort += dvdx - dudy;
        }
    }
    assert!(signed_vort > 0.2, "clockwise (+x -> +y) turn must induce positive screen-space swirl curl: {signed_vort}");
}

#[test]
fn coarse_coast_decays_monotonically_and_stops_cleanly() {
    let h = Harness::new(true);
    let extent = [256, 256];
    let energy = |layer: &WetLayer| -> f32 {
        read_coarse_rgba(&h, layer.coarse.u_texture(), layer, [0, 0]).iter()
            .map(|v| v[0] * v[0] + v[1] * v[1]).sum()
    };
    let mut deep = h.layer_in(&[[0, 0]], extent);
    h.set_tile(&deep, [0, 0], |[x, y]| {
        if (x as f32 - 32.0).hypot(y as f32 - 32.0) <= 24.0 {
            Cell { state: [1.7, 0.5, 0.2, 0.1], pops: [1.7 / 6.0; 4], deposit: [0., 0., 0., 1.7], word: u32::MAX }
        } else {
            Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.; 4], word: 0 }
        }
    });
    deep.push_coarse_forces(&[CoarseForce::from_velocity([32.0, 32.0], 10.0, [2.0, 0.0], 1.0)]);
    h.steps(&mut deep, 1..2, TRANSPORT);
    let e1 = energy(&deep);
    for s in 2..12 { h.steps(&mut deep, s..(s + 1), TRANSPORT); }
    let e11 = energy(&deep);
    for s in 12..32 { h.steps(&mut deep, s..(s + 1), TRANSPORT); }
    let e31 = energy(&deep);
    for s in 32..62 { h.steps(&mut deep, s..(s + 1), TRANSPORT); }
    let e61 = energy(&deep);
    assert!(e1 > 0.5, "forced wash acquires kinetic energy: {e1}");
    assert!(e11 < e1 && e31 < e11 && e61 < e31, "coasting kinetic energy decays monotonically: {e1} -> {e11} -> {e31} -> {e61}");
    assert!(e61 < 0.25 * e1, "calibrated depth friction decays energy over 1 s of coast: {e61} vs {e1}");

    let mut shallow = h.layer_in(&[[0, 0]], extent);
    h.set_tile(&shallow, [0, 0], |[x, y]| {
        if (x as f32 - 32.0).hypot(y as f32 - 32.0) <= 24.0 {
            Cell { state: [1.12, 0.5, 0.2, 0.1], pops: [1.12 / 6.0; 4], deposit: [0., 0., 0., 1.12], word: u32::MAX }
        } else {
            Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.; 4], word: 0 }
        }
    });
    shallow.push_coarse_forces(&[CoarseForce::from_velocity([32.0, 32.0], 10.0, [2.0, 0.0], 1.0)]);
    for s in 1..20 { h.steps(&mut shallow, s..(s + 1), TRANSPORT); }
    let e_shallow = energy(&shallow);
    assert!(e_shallow < 1e-6, "thin film stops rapidly under depth-squared friction: {e_shallow}");
    let flags_buf = h.r.device.create_buffer(&wgpu::BufferDescriptor {
        label: None, size: coarse::STATE_FLAGS_BYTES, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false,
    });
    h.run(|encoder| encoder.copy_buffer_to_buffer(shallow.coarse.stats_buffer(), coarse::STATE_FLAGS_OFFSET, &flags_buf, 0, coarse::STATE_FLAGS_BYTES));
    let flags = h.mapped(&flags_buf);
    let post_moving = u32::from_le_bytes(flags[4..8].try_into().unwrap());
    assert_eq!(post_moving, 0, "stopped wash clears coarse moving flag");
    shallow.set_coarse_moving(false);
    assert!(!shallow.coarse.is_moving());
}

#[test]
fn split_selection_blocks_coarse_and_carry_transfer_across_closed_boundary() {
    let h = Harness::new(true);
    let tiles = [[0, 0], [1, 0]];
    let extent = [512, 256];
    let header = [0u32, 0, 512, 256, 0, 2, 0, 0];
    let mut mask = vec![0u8; 512 * 256];
    for y in 48..208 {
        for x in 32..252 { mask[y * 512 + x] = 255; }
        for x in 256..480 { mask[y * 512 + x] = 255; }
    }
    let bytes: Vec<u8> = header.into_iter().flat_map(u32::to_le_bytes).chain(mask).collect();
    let selection = h.r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None, contents: &bytes, usage: wgpu::BufferUsages::STORAGE,
    });
    let mut layer = h.layer_in(&tiles, extent);
    layer.select(Some(&selection));
    h.set_tile(&layer, [0, 0], |[x, y]| {
        if (12..52).contains(&y) && (12..63).contains(&x) {
            Cell { state: [1.7, 0.9, 0.0, 0.0], pops: [1.7 / 6.0; 4], deposit: [0., 0., 0., 1.7], word: u32::MAX }
        } else {
            Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.; 4], word: 0 }
        }
    });
    h.set_tile(&layer, [1, 0], |[x, y]| {
        if (12..52).contains(&y) && (64..116).contains(&x) {
            Cell { state: [1.7, 0.0, 0.8, 0.0], pops: [1.7 / 6.0; 4], deposit: [0., 0., 0., 1.7], word: u32::MAX }
        } else {
            Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.; 4], word: 0 }
        }
    });
    let left_before = h.totals(&layer, &[[0, 0]]);
    let right_before = h.totals(&layer, &[[1, 0]]);
    for s in 1..7u64 {
        layer.push_coarse_forces(&[
            CoarseForce::from_velocity([52.0, 32.0], 14.0, [2.6, 0.0], 1.0),
        ]);
        h.steps(&mut layer, s..(s + 1), TRANSPORT);
    }
    let left_cells = h.tile_rgba(&layer, 0, [0, 0]);
    let right_cells = h.tile_rgba(&layer, 0, [1, 0]);
    let barrier_max = (0..64).map(|y| {
        let c = left_cells[y * 64 + 63];
        c[0].max(c[1]).max(c[2]).max(c[3])
    }).fold(0f32, f32::max);
    let leaked_red_right = right_cells.iter().map(|c| c[1]).fold(0f32, f32::max);
    let leaked_green_left = left_cells.iter().map(|c| c[2]).fold(0f32, f32::max);
    assert_eq!(barrier_max, 0.0, "excluded 1-cell selection barrier stays completely dry: {barrier_max}");
    assert_eq!(leaked_red_right, 0.0, "zero red pigment crosses closed selection boundary into right island: {leaked_red_right}");
    assert_eq!(leaked_green_left, 0.0, "zero green pigment crosses closed selection boundary into left island: {leaked_green_left}");
    let left_after = h.totals(&layer, &[[0, 0]]);
    let right_after = h.totals(&layer, &[[1, 0]]);
    assert!((left_after[1] - left_before[1]).abs() / left_before[1] < 1e-5, "left red mass conserved");
    assert!((right_after[2] - right_before[2]).abs() / right_before[2] < 1e-5, "right green mass conserved");
}

#[test]
fn a_held_contact_brakes_a_current_between_input_packets() {
    let h = Harness::new(false);
    let velocity = |held| {
        let mut layer = h.layer_in(&[[0, 0]], [256; 2]);
        h.set_tile(&layer, [0, 0], |_| prewet(2., 0.));
        let at = [32., 32.];
        let moving = CoarseForce::from_velocity(at, 15., [1., 0.], 4.);
        let still = CoarseForce::from_velocity(at, 15., [0.; 2], 4.);
        layer.push_coarse_forces(&[moving]);
        if held { layer.coarse.hold_contacts([still].into_iter()); }
        run_coarse_only(&h, &mut layer);
        if held { layer.coarse.hold_contacts([still].into_iter()); }
        run_coarse_only(&h, &mut layer);
        read_coarse_rgba(&h, layer.coarse.u_texture(), &layer, [0, 0])[6 * 16 + 6][0]
    };
    let coasting = velocity(false);
    assert!(coasting > 0.05 && velocity(true) < 0.9 * coasting);
}

#[test]
fn an_abrupt_stop_keeps_water_and_pigment_in_the_wash() {
    let h = Harness::new(true);
    let tiles = [[0, 0], [1, 0], [0, 1], [1, 1]];
    let extent = [512, 512];
    let mut layer = h.layer_in(&tiles, extent);
    for &tile in &tiles {
        h.set_tile(&layer, tile, |[x, y]| {
            let cx = (x as f32).clamp(26.0, 68.0);
            let r = (x as f32 - cx).hypot(y as f32 - 64.0);
            if r <= 16.0 {
                let t = 1.0 - (r / 16.0).powi(2);
                let w = 1.15 + 0.65 * t;
                let sr = 0.85 * t.powf(0.4);
                Cell { state: [w, sr, 0.15 * sr, 0.05 * sr], pops: [w / 6.0; 4], deposit: [0., 0., 0., w], word: u32::MAX }
            } else {
                Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.; 4], word: 0 }
            }
        });
    }
    let steady = [1.4, 0.0];
    for tick_i in 0..3u64 {
        let cx = 48.0 + tick_i as f32 * 6.0;
        layer.push_coarse_forces(&[CoarseForce::from_velocity([cx, 64.0], 11.0, steady, 1.0)]);
        h.steps(&mut layer, (tick_i + 1)..(tick_i + 2), TRANSPORT);
    }
    let stop = [0.84, 0.50, 0.30, 0.18].map(|speed| CoarseForce::from_velocity([66., 64.], 11., [speed, 0.], 1.0));
    layer.push_coarse_forces(&stop);
    h.steps(&mut layer, 4..5, TRANSPORT);
    let (mut min_w, mut min_sr) = (f32::INFINITY, f32::INFINITY);
    for &tile in &tiles {
        let cells = h.tile_rgba(&layer, 0, tile);
        for ly in 0..64 {
            for lx in 0..64 {
                let gx = tile[0] * 64 + lx;
                let gy = tile[1] * 64 + ly;
                if (52..69).contains(&gx) && (58..70).contains(&gy) {
                    let c = cells[(ly * 64 + lx) as usize];
                    min_w = min_w.min(c[0]);
                    min_sr = min_sr.min(c[1]);
                }
            }
        }
    }
    assert!(min_w > 1.45 && min_sr > 0.70, "abrupt stop punctured the wash: water={min_w}, red={min_sr}");
}

#[test]
fn coarse_carry_inject_step_and_bake_share_one_compute_pass() {
    let h = Harness::new(true);
    let tiles = [[0, 0], [1, 0], [0, 1], [1, 1]];
    let mut layer = h.layer_in(&tiles, [512, 512]);
    h.run_with_uploads(|encoder, uploads| layer.prepare(encoder, uploads).unwrap());
    let pages: Vec<_> = (0..4).map(|_| page_texture(&h.r, wgpu::TextureFormat::Rgba32Float).create_view(&Default::default())).collect();
    let dabs = stroke([180., 180.], [320., 320.], 48.);
    layer.push_coarse_forces(&[CoarseForce::from_velocity([64.0, 64.0], 11.0, [1.8, 1.2], 1.0)]);
    let passes = h.run_with_uploads(|encoder, uploads| {
        inject_simple(&mut layer, encoder, uploads, &dabs).unwrap();
        layer.step(encoder, uploads, tick(0)).unwrap();
        layer.prepare_reach(encoder, uploads, &tiles).unwrap();
        for (tile, view) in tiles.iter().zip(&pages) {
            layer.bake_prepared(encoder, *tile, None, view, false).unwrap();
        }
        encoder.pass_count()
    });
    assert_eq!(passes, 1, "coarse + carry + inject + grow + step + reach + bake share one compute pass: got {passes}");
}

fn make_selection_buffer(h: &Harness, extent: [u32; 2], admitted: impl Fn(u32, u32) -> bool) -> wgpu::Buffer {
    let header = [0u32, 0, extent[0], extent[1], 0, 2, 0, 0];
    let mut mask = vec![0u8; (extent[0] * extent[1]) as usize];
    for y in 0..extent[1] {
        for x in 0..extent[0] {
            if admitted(x / 4, y / 4) {
                mask[(y * extent[0] + x) as usize] = 255;
            }
        }
    }
    let bytes: Vec<u8> = header.into_iter().flat_map(u32::to_le_bytes).chain(mask).collect();
    h.r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: &bytes,
        usage: wgpu::BufferUsages::STORAGE,
    })
}

fn f32_to_f16_bits(v: f32) -> u16 {
    let bits = v.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xff) as i32;
    let frac = bits & 0x7fffff;
    if exp == 0xff {
        return sign | 0x7c00 | if frac != 0 { 0x0200 } else { 0 };
    }
    let e = exp - 127 + 15;
    if e >= 31 {
        return sign | 0x7c00;
    }
    if e <= 0 {
        if e < -10 {
            return sign;
        }
        let m = frac | 0x800000;
        let shift = (14 - e) as u32;
        let half = 1u32 << (shift - 1);
        let round = (m + half - 1 + ((m >> shift) & 1)) >> shift;
        return sign | (round as u16);
    }
    let round = frac + 0x0fff + ((frac >> 13) & 1);
    if round >= 0x800000 {
        return sign | (((e + 1) as u16) << 10);
    }
    sign | ((e as u16) << 10) | ((round >> 13) as u16)
}

fn write_prepared_disp(h: &Harness, layer: &WetLayer, disp_fn: impl Fn([u32; 2]) -> [f32; 4]) {
    let df = coarse::doc_cells(layer.extent, layer.pitch());
    let tiles: Vec<[u32; 2]> = layer.tiles().collect();
    for tile in tiles {
        let slot = layer.slot(tile).unwrap();
        let mut bytes = Vec::with_capacity((PITCH * PITCH * 8) as usize);
        for py in 0..PITCH as i32 {
            for px in 0..PITCH as i32 {
                let gx = tile[0] as i32 * SLOT_CELLS as i32 + px - 1;
                let gy = tile[1] as i32 * SLOT_CELLS as i32 + py - 1;
                let in_doc = gx >= 0 && gy >= 0 && (gx as u32) < df[0] && (gy as u32) < df[1];
                let resident = in_doc && layer.slot([gx as u32 / SLOT_CELLS, gy as u32 / SLOT_CELLS]).is_some();
                let sample = if resident {
                    [gx as u32, gy as u32]
                } else {
                    let cx = (px - 1).clamp(0, SLOT_CELLS as i32 - 1) as u32;
                    let cy = (py - 1).clamp(0, SLOT_CELLS as i32 - 1) as u32;
                    [tile[0] * SLOT_CELLS + cx, tile[1] * SLOT_CELLS + cy]
                };
                let v = disp_fn(sample);
                for f in [v[0], v[1], v[2], v[3]] {
                    bytes.extend_from_slice(&f32_to_f16_bits(f).to_le_bytes());
                }
            }
        }
        let [ox, oy] = carry_slot_origin(slot, layer.atlas.capacity(), layer.pitch());
        h.r.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &layer.atlas.carry_f16[1].texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x: ox - 1, y: oy - 1, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            &bytes,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(PITCH * 8), rows_per_image: Some(PITCH) },
            wgpu::Extent3d { width: PITCH, height: PITCH, depth_or_array_layers: 1 },
        );
    }
}

fn run_prepared_carry(h: &Harness, layer: &mut WetLayer, moving: bool, run_sync: bool) {
    h.run_with_uploads(|encoder, uploads| {
        layer.prepare(encoder, uploads).unwrap();
        layer.coarse.run_prepared_carry(
            &layer.device, &layer.pipelines.coarse, encoder, uploads, layer.extent, layer.selected,
            &layer.slots, &layer.resident, layer.parity, &layer.atlas.fields, &layer.atlas.link,
            &layer.atlas.carry_f16, &layer.atlas.flux_a, &layer.atlas.flux_b, &layer.atlas.act_r32,
            &layer.pipelines.linear_clamp, &layer.activity, &layer.tile_flags, moving, run_sync,
        ).unwrap();
    });
    layer.parity = 1 - layer.parity;
}

#[test]
fn carry_v2_global_rgb_renorm_clamp_zero_opening_unscaled_water_and_threshold() {
    let h = Harness::new(true);
    let extent = [256, 256];

    let mut layer = h.layer_in(&[[0, 0]], extent);
    h.set_tile(&layer, [0, 0], |[x, y]| {
        if (10..26).contains(&x) && (10..18).contains(&y) {
            let r = if x < 18 { 3000.0 } else { 1000.0 };
            Cell { state: [1.6, r, 0., 0.5], pops: [1.6 / 6.; 4], deposit: [0., 0., 0., 1.6], word: u32::MAX }
        } else {
            Cell { state: [1.6, 0., 2.0, 0.], pops: [1.6 / 6.; 4], deposit: [0., 0., 0., 1.6], word: u32::MAX }
        }
    });
    h.run_with_uploads(|encoder, uploads| layer.prepare(encoder, uploads).unwrap());
    let moving_mask = |[x, y]: [u32; 2]| (11..26).contains(&x) && (10..18).contains(&y);
    let before_cells = h.tile_rgba(&layer, 0, [0, 0]);
    let mut sum_before = [0f64; 3];
    for y in 0..64u32 {
        for x in 0..64u32 {
            if moving_mask([x, y]) {
                let c = before_cells[(y * 64 + x) as usize];
                for k in 0..3 { sum_before[k] += f64::from(c[k + 1]); }
            }
        }
    }
    write_prepared_disp(&h, &layer, |p| if moving_mask(p) { [0.5, 0., 0., 0.] } else { [0.; 4] });
    run_prepared_carry(&h, &mut layer, true, true);
    let after_cells = h.tile_rgba(&layer, 0, [0, 0]);
    let mut sum_after = [0f64; 3];
    for y in 0..64u32 {
        for x in 0..64u32 {
            let c = after_cells[(y * 64 + x) as usize];
            if moving_mask([x, y]) {
                for k in 0..3 { sum_after[k] += f64::from(c[k + 1]); }
                assert_eq!(c[2], 0.0, "zero-opening green channel must stay exact 0.0 at ({x},{y}), got {}", c[2]);
            } else {
                assert_eq!(c, before_cells[(y * 64 + x) as usize], "stationary cell ({x},{y}) untouched");
            }
        }
    }
    assert!((sum_after[0] - sum_before[0]).abs() / sum_before[0] < 2e-3, "high-pigment red conserved: before={} after={}", sum_before[0], sum_after[0]);
    assert!((sum_after[2] - sum_before[2]).abs() / sum_before[2] < 2e-3, "blue conserved: before={} after={}", sum_before[2], sum_after[2]);

    let mut clamped = h.layer_in(&[[0, 0]], extent);
    h.set_tile(&clamped, [0, 0], |[x, y]| {
        if x == 9 && (8..40).contains(&y) {
            Cell { state: [1.6, 1.0, 0., 0.], pops: [1.6 / 6.; 4], deposit: [0., 0., 0., 1.6], word: u32::MAX }
        } else if (10..12).contains(&x) && (8..40).contains(&y) {
            Cell { state: [1.6, 0., 0., 0.], pops: [1.6 / 6.; 4], deposit: [0., 0., 0., 1.6], word: u32::MAX }
        } else if (32..40).contains(&x) && (32..40).contains(&y) {
            Cell { state: [1.6, 1.0, 1.0, 1.0], pops: [1.6 / 6.; 4], deposit: [0., 0., 0., 1.6], word: u32::MAX }
        } else {
            Cell { state: [1.6, 0., 0., 0.], pops: [1.6 / 6.; 4], deposit: [0., 0., 0., 1.6], word: u32::MAX }
        }
    });
    h.run_with_uploads(|encoder, uploads| clamped.prepare(encoder, uploads).unwrap());
    write_prepared_disp(&h, &clamped, |[x, y]| {
        if ((10..12).contains(&x) && (8..40).contains(&y)) || ((33..39).contains(&x) && (33..39).contains(&y)) {
            [1.0, 0., 0., 0.]
        } else {
            [0.; 4]
        }
    });
    run_prepared_carry(&h, &mut clamped, true, true);
    let c_after = h.tile_rgba(&clamped, 0, [0, 0]);
    let neutral = c_after[36 * 64 + 36];
    assert!((neutral[1] - 0.9).abs() < 5e-3, "red scale must clamp at 0.9: got {}", neutral[1]);
    assert!((neutral[2] - 1.0).abs() < 5e-3, "unchanged green channel stays ~1.0: got {}", neutral[2]);

    let run_with_u = |water: f32, u_val: f32| -> (bool, f32) {
        let mut l = h.layer_in(&[[0, 0]], extent);
        h.set_tile(&l, [0, 0], |[x, _]| {
            Cell { state: [water, if x < 32 { 1.0 } else { 0. }, 0., 0.], pops: [water / 6.; 4], deposit: [0., 0., 0., water], word: u32::MAX }
        });
        h.run_with_uploads(|encoder, uploads| l.prepare(encoder, uploads).unwrap());
        let slot = l.coarse.tile_slot([0, 0]).unwrap();
        let origin = wgpu::Origin3d { x: (slot % 16) * 16, y: (slot / 16) * 16, z: 0 };
        let layout = wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(16 * 16), rows_per_image: Some(16) };
        let ext = wgpu::Extent3d { width: 16, height: 16, depth_or_array_layers: 1 };
        let u_bytes: Vec<u8> = std::iter::repeat_n([u_val, 0f32, 0., 0.], 256).flatten().flat_map(f32::to_le_bytes).collect();
        let tea_bytes: Vec<u8> = std::iter::repeat_n([-0.5f32, 0., 0., 0.], 256).flatten().flat_map(f32::to_le_bytes).collect();
        h.r.queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: l.coarse.u_texture(), mip_level: 0, origin, aspect: wgpu::TextureAspect::All },
            &u_bytes, layout, ext,
        );
        h.r.queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: l.coarse.u_aux_texture(), mip_level: 0, origin, aspect: wgpu::TextureAspect::All },
            &tea_bytes, layout, ext,
        );
        h.run_with_uploads(|encoder, uploads| {
            l.coarse.run_carry_from_coarse_u(
                &l.device, &l.pipelines.coarse, encoder, uploads, l.extent, l.selected,
                &l.slots, &l.resident, l.parity, &l.atlas.fields, &l.atlas.link,
                &l.atlas.carry_f16, &l.atlas.flux_a, &l.atlas.flux_b, &l.atlas.act_r32,
                &l.pipelines.linear_clamp, &l.activity, &l.tile_flags,
            ).unwrap();
        });
        l.parity = 1 - l.parity;
        let [flux_a_tex, _] = l.flux_textures();
        let fslot = l.slot([0, 0]).unwrap();
        let mc_bytes = h.read_region(slot_copy(flux_a_tex, fslot, CellPitch::Fine), SLOT_EXTENT);
        let mc_cell = f32::from_le_bytes(mc_bytes[(32 * 64 + 32) * 16..(32 * 64 + 32) * 16 + 4].try_into().unwrap());
        let cells = h.tile_rgba(&l, 0, [0, 0]);
        (mc_cell >= 0.0, cells[32 * 64 + 32][1])
    };
    let (in_hi, red_hi) = run_with_u(2.0, 0.025001);
    let (in_lo, red_lo) = run_with_u(2.0, 0.024999);
    assert!(in_hi && red_hi > 0.2, "strict pre-fade speed 0.025001 must enter moving mask and drift pigment: in={in_hi} red={red_hi}");
    assert!(!in_lo && red_lo == 0.0, "strict pre-fade speed 0.024999 must stay excluded from moving mask: in={in_lo} red={red_lo}");

    let (part_hi, part_red_hi) = run_with_u(1.2109979, 0.04998203);
    let (part_lo, part_red_lo) = run_with_u(1.2109979, 0.049978);
    assert!(part_hi && part_red_hi > 0.1, "partial-mobility 0.025001 must enter moving mask in f32 and drift pigment: in={part_hi} red={part_red_hi}");
    assert!(!part_lo && part_red_lo == 0.0, "partial-mobility 0.024999 must stay excluded: in={part_lo} red={part_red_lo}");

    let h127 = Harness::with_paper([64, 64], |_, _| 127);
    let run_127 = |water: f32, u_val: f32| -> (bool, f32) {
        let mut l = h127.layer_in(&[[0, 0]], extent);
        h127.set_tile(&l, [0, 0], |[x, _]| {
            Cell { state: [water, if x < 32 { 1.0 } else { 0. }, 0., 0.], pops: [water / 6.; 4], deposit: [0., 0., 0., water], word: u32::MAX }
        });
        h127.run_with_uploads(|encoder, uploads| l.prepare(encoder, uploads).unwrap());
        let slot = l.coarse.tile_slot([0, 0]).unwrap();
        let origin = wgpu::Origin3d { x: (slot % 16) * 16, y: (slot / 16) * 16, z: 0 };
        let layout = wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(16 * 16), rows_per_image: Some(16) };
        let ext = wgpu::Extent3d { width: 16, height: 16, depth_or_array_layers: 1 };
        let u_bytes: Vec<u8> = std::iter::repeat_n([u_val, 0f32, 0., 0.], 256).flatten().flat_map(f32::to_le_bytes).collect();
        let tea_bytes: Vec<u8> = std::iter::repeat_n([-0.5f32, 0., 0., 0.], 256).flatten().flat_map(f32::to_le_bytes).collect();
        h127.r.queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: l.coarse.u_texture(), mip_level: 0, origin, aspect: wgpu::TextureAspect::All },
            &u_bytes, layout, ext,
        );
        h127.r.queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: l.coarse.u_aux_texture(), mip_level: 0, origin, aspect: wgpu::TextureAspect::All },
            &tea_bytes, layout, ext,
        );
        h127.run_with_uploads(|encoder, uploads| {
            l.coarse.run_carry_from_coarse_u(
                &l.device, &l.pipelines.coarse, encoder, uploads, l.extent, l.selected,
                &l.slots, &l.resident, l.parity, &l.atlas.fields, &l.atlas.link,
                &l.atlas.carry_f16, &l.atlas.flux_a, &l.atlas.flux_b, &l.atlas.act_r32,
                &l.pipelines.linear_clamp, &l.activity, &l.tile_flags,
            ).unwrap();
        });
        l.parity = 1 - l.parity;
        let [flux_a_tex, _] = l.flux_textures();
        let fslot = l.slot([0, 0]).unwrap();
        let mc_bytes = h127.read_region(slot_copy(flux_a_tex, fslot, CellPitch::Fine), SLOT_EXTENT);
        let mc_cell = f32::from_le_bytes(mc_bytes[(32 * 64 + 32) * 16..(32 * 64 + 32) * 16 + 4].try_into().unwrap());
        let cells = h127.tile_rgba(&l, 0, [0, 0]);
        (mc_cell >= 0.0, cells[32 * 64 + 32][1])
    };
    let (p127_hi, p127_red_hi) = run_127(1.2133509, 0.04998203);
    let (p127_lo, p127_red_lo) = run_127(1.2133509, 0.049978);
    assert!(p127_hi && p127_red_hi > 0.1, "water 1.2133509 partial-mobility 0.025001 must enter moving mask in f32: in={p127_hi} red={p127_red_hi}");
    assert!(!p127_lo && p127_red_lo == 0.0, "water 1.2133509 partial-mobility 0.024999 must stay excluded: in={p127_lo} red={p127_red_lo}");
}

#[test]
fn coarse_velocity_clamps_to_one_tile_and_diagonal_ray_samples_intended_donor() {
    let h = Harness::new(true);
    let extent = [768, 768];
    let tiles: Vec<[u32; 2]> = (0..3).flat_map(|ty| (0..3).map(move |tx| [tx, ty])).collect();

    let mut forced = h.layer_in(&tiles, extent);
    for &tile in &tiles {
        h.set_tile(&forced, tile, |_| {
            Cell { state: [2.0, 0.5, 0., 0.], pops: [2.0 / 6.; 4], deposit: [0., 0., 0., 2.0], word: u32::MAX }
        });
    }
    forced.push_coarse_forces(&[
        CoarseForce { center: [96.0, 96.0], radius: 32.0, segment: [0.; 2], drag: 1.0, goal: [240.0, -80.0] },
    ]);
    h.run_with_uploads(|encoder, uploads| forced.step_coarse(encoder, uploads).unwrap());
    let u_px = float_pixels(&h.r, forced.coarse.u_texture());
    let max_speed = u_px.iter().map(|p| p[0].hypot(p[1])).fold(0f32, f32::max);
    assert!(max_speed > 10.0, "huge force must build strong coarse velocity: max_speed={max_speed}");
    assert!(max_speed <= 64.0 + 1e-3, "coarse velocity must clamp to 64 fine cells/tick: max_speed={max_speed}");

    let run_diag = |u_vec: [f32; 2], donor: [u32; 2]| -> f32 {
        let mut layer = h.layer_in(&tiles, extent);
        for &tile in &tiles {
            h.set_tile(&layer, tile, |[x, y]| {
                let near = (x as i32 - donor[0] as i32).abs() <= 2 && (y as i32 - donor[1] as i32).abs() <= 2;
                Cell { state: [2.0, if near { 1.0 } else { 0.0 }, 0., 0.], pops: [2.0 / 6.; 4], deposit: [0., 0., 0., 2.0], word: u32::MAX }
            });
        }
        h.run_with_uploads(|encoder, uploads| layer.prepare(encoder, uploads).unwrap());
        let u_bytes: Vec<u8> = std::iter::repeat_n([u_vec[0], u_vec[1], 0., 0.], 256).flatten().flat_map(f32::to_le_bytes).collect();
        let zero_bytes: Vec<u8> = std::iter::repeat_n(0f32, 256 * 4).flat_map(f32::to_le_bytes).collect();
        let layout = wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(16 * 16), rows_per_image: Some(16) };
        let ext = wgpu::Extent3d { width: 16, height: 16, depth_or_array_layers: 1 };
        for cy in 0..4u32 {
            for cx in 0..4u32 {
                let Some(slot) = layer.coarse.tile_slot([cx, cy]) else { continue };
                let origin = wgpu::Origin3d { x: (slot % 16) * 16, y: (slot / 16) * 16, z: 0 };
                h.r.queue.write_texture(
                    wgpu::TexelCopyTextureInfo { texture: layer.coarse.u_texture(), mip_level: 0, origin, aspect: wgpu::TextureAspect::All },
                    &u_bytes, layout, ext,
                );
                h.r.queue.write_texture(
                    wgpu::TexelCopyTextureInfo { texture: layer.coarse.u_aux_texture(), mip_level: 0, origin, aspect: wgpu::TextureAspect::All },
                    &zero_bytes, layout, ext,
                );
            }
        }
        h.run_with_uploads(|encoder, uploads| {
            layer.coarse.run_carry_from_coarse_u(
                &layer.device, &layer.pipelines.coarse, encoder, uploads, layer.extent, layer.selected,
                &layer.slots, &layer.resident, layer.parity, &layer.atlas.fields, &layer.atlas.link,
                &layer.atlas.carry_f16, &layer.atlas.flux_a, &layer.atlas.flux_b, &layer.atlas.act_r32,
                &layer.pipelines.linear_clamp, &layer.activity, &layer.tile_flags,
            ).unwrap();
        });
        layer.parity = 1 - layer.parity;
        h.tile_rgba(&layer, 0, [1, 1])[24 * 64 + 24][1]
    };

    let at_diag = run_diag([-48.0, 32.0], [88 + 48, 88 - 32]);
    assert!(at_diag > 0.8, "diagonal (-48, 32) ray on interior fast tile must hit donor (136, 56): got {at_diag}");
    let scale = 64.0 / (130.0f32).hypot(32.0);
    let clamped_donor = [
        (88.0 + 130.0 * scale).round() as u32,
        (88.0 - 32.0 * scale).round() as u32,
    ];
    let at_clamped = run_diag([-130.0, 32.0], clamped_donor);
    assert!(at_clamped > 0.8, "clamped (-130, 32) ray must preserve direction to donor {clamped_donor:?}: got {at_clamped}");
}

#[test]
fn carry_blocks_closed_diagonal_corner_and_long_trace_wall() {
    let h = Harness::new(true);
    let extent = [256, 256];
    let selection = make_selection_buffer(&h, extent, |gx, gy| {
        matches!((gx, gy), (4, 4) | (5, 5) | (14, 14) | (15, 15))
    });
    let mut layer = h.layer_in(&[[0, 0]], extent);
    layer.select(Some(&selection));
    h.set_tile(&layer, [0, 0], |[x, y]| {
        match (x, y) {
            (4, 4) | (14, 14) => Cell { state: [1.6, 0., 0., 0.], pops: [1.6 / 6.; 4], deposit: [0., 0., 0., 1.6], word: u32::MAX },
            (5, 5) | (15, 15) => Cell { state: [1.6, 1., 0., 0.], pops: [1.6 / 6.; 4], deposit: [0., 0., 0., 1.6], word: u32::MAX },
            _ => Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.; 4], word: 0 },
        }
    });
    h.run_with_uploads(|encoder, uploads| layer.prepare(encoder, uploads).unwrap());
    write_prepared_disp(&h, &layer, |[x, y]| {
        match (x, y) {
            (4, 4) => [-0.4, -0.4, 0., 0.],
            (14, 14) => [-0.8, -0.8, 0., 0.],
            _ => [0.; 4],
        }
    });
    run_prepared_carry(&h, &mut layer, true, false);
    let cells = h.tile_rgba(&layer, 0, [0, 0]);
    assert_eq!(cells[4 * 64 + 4][1], 0.0, "closed diagonal corner (4,4) must read 0.0 red, got {}", cells[4 * 64 + 4][1]);
    assert_eq!(cells[14 * 64 + 14][1], 0.0, "closed diagonal vertex (14,14) must read 0.0 red, got {}", cells[14 * 64 + 14][1]);

    let wide = [512, 256];
    let wall_sel = make_selection_buffer(&h, wide, |gx, gy| gy == 10 && gx != 32 && gx < 96);
    let mut walled = h.layer_in(&[[0, 0], [1, 0]], wide);
    walled.select(Some(&wall_sel));
    for &tile in &[[0, 0], [1, 0]] {
        h.set_tile(&walled, tile, |[x, y]| {
            if y == 10 && x < 32 {
                Cell { state: [1.6, 0., 0., 0.], pops: [1.6 / 6.; 4], deposit: [0., 0., 0., 1.6], word: u32::MAX }
            } else if y == 10 && (33..96).contains(&x) {
                Cell { state: [1.6, 1., 0., 0.], pops: [1.6 / 6.; 4], deposit: [0., 0., 0., 1.6], word: u32::MAX }
            } else {
                Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.; 4], word: 0 }
            }
        });
    }
    h.run_with_uploads(|encoder, uploads| walled.prepare(encoder, uploads).unwrap());
    write_prepared_disp(&h, &walled, |[x, y]| {
        if x == 0 && y == 10 { [-64.0, 0., 0., 0.] } else { [0.; 4] }
    });
    run_prepared_carry(&h, &mut walled, true, false);
    let left_cells = h.tile_rgba(&walled, 0, [0, 0]);
    assert_eq!(left_cells[10 * 64][1], 0.0, "64-cell trace must not skip 1-cell wall at x=32: got {}", left_cells[10 * 64][1]);
}

#[test]
fn carry_and_step_sum_per_tile_bake_bounds_and_forward_combined_bound() {
    let h = Harness::new(true);
    let tiles = [[0, 0], [1, 0]];
    let mut layer = h.layer_in(&tiles, [512, 256]);
    for &tile in &tiles {
        h.set_tile(&layer, tile, |[x, _]| {
            let v = if (x % 4) < 2 { 0.072 } else { 0.0 };
            Cell { state: [1.6, v, v, v], pops: [1.6 / 6.; 4], deposit: [0., 0., 0., 1.6], word: u32::MAX }
        });
    }
    let out = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
    let out_view = out.create_view(&Default::default());
    let bake_tile = |layer: &mut WetLayer, tile: [u32; 2]| {
        h.run_with_uploads(|encoder, uploads| layer.bake(encoder, uploads, tile, None, &out_view, false).unwrap());
        float_pixels(&h.r, &out)
    };
    let before = bake_tile(&mut layer, [0, 0]);
    h.run_with_uploads(|encoder, uploads| layer.prepare(encoder, uploads).unwrap());
    write_prepared_disp(&h, &layer, |_| [0.025, 0., 0., 0.]);
    run_prepared_carry(&h, &mut layer, true, true);
    layer.set_evaporation(TRANSPORT.drying);
    h.run_with_uploads(|encoder, uploads| layer.step_lattice_with_look(encoder, uploads, tick(1), TRANSPORT.step_look()).unwrap());
    let after = bake_tile(&mut layer, [0, 0]);
    let max_baked = before.iter().zip(&after)
        .flat_map(|(a, b)| (0..4).map(move |c| (a[c] - b[c]).abs()))
        .fold(0f32, f32::max);
    let [_, _, step_bits, borders, carry_bits] = h.activity(&layer, layer.slot([0, 0]).unwrap());
    let step_bound = f32::from_bits(step_bits);
    let carry_bound = f32::from_bits(carry_bits);
    let combined = step_bound + carry_bound;
    assert!(carry_bound > 0. && carry_bound < super::wet::EPSILON, "carry bound alone below EPSILON: {carry_bound}");
    assert!(step_bound > 0. && step_bound < super::wet::EPSILON, "step bound alone below EPSILON: {step_bound}");
    assert!(max_baked > super::wet::EPSILON, "baked change exceeds EPSILON: {max_baked}");
    assert!(combined >= max_baked, "combined bound {combined} (step {step_bound} + carry {carry_bound}) must cover baked {max_baked}");
    assert!(combined >= super::wet::EPSILON, "combined bound {combined} must exceed EPSILON");
    assert_ne!(borders & 1, 0, "east rim border bit must be set for forwarding: {borders:#b}");

    let (readback, size) = h.run(|encoder| layer.sample(encoder));
    let bytes = h.mapped(&readback);
    let words: Vec<u32> = bytes[..size as usize].as_chunks::<4>().0.iter().map(|w| u32::from_le_bytes(*w)).collect();
    let split = words.len() - 4;
    let slot0 = layer.slot([0, 0]).unwrap() as usize;
    let read_combined = f32::from_bits(words[slot0 * 5 + 2]) + f32::from_bits(words[slot0 * 5 + 4]);
    assert_eq!(split % 5, 0);
    assert!((read_combined - combined).abs() < 1e-7);
}

#[test]
fn two_due_ticks_in_one_submission_match_two_separate_submissions() {
    let h = Harness::new(true);
    let extent = [256, 256];
    let seed = |[x, y]: [u32; 2]| {
        if (x as f32 - 32.0).hypot(y as f32 - 32.0) <= 22.0 {
            Cell { state: [1.65, 0.7, 0.2, 0.1], pops: [1.65 / 6.; 4], deposit: [0., 0., 0., 1.65], word: u32::MAX }
        } else {
            Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.; 4], word: 0 }
        }
    };
    let f1 = [CoarseForce::from_velocity([28.0, 32.0], 10.0, [1.5, 0.0], 1.0)];
    let f2 = [CoarseForce::from_velocity([34.0, 32.0], 10.0, [2.2, 0.6], 1.0)];

    let mut batched = h.layer_in(&[[0, 0]], extent);
    let mut split = h.layer_in(&[[0, 0]], extent);
    let mut control = h.layer_in(&[[0, 0]], extent);
    for layer in [&mut batched, &mut split, &mut control] {
        h.set_tile(layer, [0, 0], seed);
        layer.push_coarse_forces(&f1);
        h.steps(layer, 1..2, TRANSPORT);
    }

    batched.push_coarse_forces(&f2);
    batched.set_evaporation(TRANSPORT.drying);
    h.run_with_uploads(|encoder, uploads| {
        batched.step_with_look(encoder, uploads, tick(2), TRANSPORT.step_look()).unwrap();
        batched.step_with_look(encoder, uploads, tick(3), TRANSPORT.step_look()).unwrap();
    });

    split.push_coarse_forces(&f2);
    h.steps(&mut split, 2..3, TRANSPORT);
    h.steps(&mut split, 3..4, TRANSPORT);

    h.steps(&mut control, 2..3, TRANSPORT);
    h.steps(&mut control, 3..4, TRANSPORT);

    let u_batched = read_coarse_rgba(&h, batched.coarse.u_texture(), &batched, [0, 0]);
    let u_split = read_coarse_rgba(&h, split.coarse.u_texture(), &split, [0, 0]);
    let u_ctrl = read_coarse_rgba(&h, control.coarse.u_texture(), &control, [0, 0]);
    let max_u_diff = u_batched.iter().zip(&u_split)
        .flat_map(|(a, b)| (0..2).map(move |k| (a[k] - b[k]).abs()))
        .fold(0f32, f32::max);
    let diff_vs_ctrl = u_batched.iter().zip(&u_ctrl)
        .flat_map(|(a, b)| (0..2).map(move |k| (a[k] - b[k]).abs()))
        .fold(0f32, f32::max);
    assert!(diff_vs_ctrl > 0.2, "second submission force f2 must affect velocity: {diff_vs_ctrl}");
    assert!(max_u_diff < 1e-6, "two ticks in one submission must match two submissions: max_u_diff={max_u_diff}");
    let s_batched = h.tile_rgba(&batched, 0, [0, 0]);
    let s_split = h.tile_rgba(&split, 0, [0, 0]);
    let max_s_diff = s_batched.iter().zip(&s_split)
        .flat_map(|(a, b)| (0..4).map(move |k| (a[k] - b[k]).abs()))
        .fold(0f32, f32::max);
    assert!(max_s_diff < 1e-6, "fine state after two batched ticks must match split submissions: {max_s_diff}");
}

#[test]
fn coarse_force_queue_preserves_prefix_past_256_forces_in_order() {
    let h = Harness::new(true);
    let extent = [256, 256];
    let mut layer = h.layer_in(&[[0, 0]], extent);
    h.set_tile(&layer, [0, 0], |[x, y]| {
        let left = (x as f32 - 16.0).hypot(y as f32 - 32.0) <= 10.0;
        let right = (x as f32 - 48.0).hypot(y as f32 - 32.0) <= 10.0;
        if left || right {
            Cell { state: [1.7, 0.5, 0.2, 0.1], pops: [1.7 / 6.; 4], deposit: [0., 0., 0., 1.7], word: u32::MAX }
        } else {
            Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.; 4], word: 0 }
        }
    });
    let mut forces = Vec::with_capacity(257);
    forces.push(CoarseForce::from_velocity([16.0, 32.0], 6.0, [2.0, 0.0], 1.0));
    for _ in 0..256 {
        forces.push(CoarseForce::from_velocity([48.0, 32.0], 6.0, [0.0, 1.5], 1.0));
    }
    layer.push_coarse_forces(&forces);
    h.steps(&mut layer, 1..2, TRANSPORT);
    let u = read_coarse_rgba(&h, layer.coarse.u_texture(), &layer, [0, 0]);
    let left_u = u[6 * 16 + 3];
    let right_u = u[6 * 16 + 9];
    assert!(left_u[0] > 0.3, "force 0 on left patch must survive past 256 subsequent forces: {left_u:?}");
    assert!(right_u[1] > 0.3, "subsequent chunk forces on right patch must apply: {right_u:?}");
}

#[test]
fn carry_preserves_sub_half_precision_film_and_uses_resident_donor_bounds() {
    let h = Harness::new(false);
    let tiles: Vec<_> = (0..3).flat_map(|y| (0..3).map(move |x| [x,y])).collect();
    let mut layer = h.layer_in(&tiles, [768; 2]);
    for tile in tiles {
        h.set_tile(&layer, tile, |[x, _]| prewet(if x % 64 == 24 { 1.5003 } else { 1.5001 }, 0.25001));
    }
    write_prepared_disp(&h, &layer, |_| [1.5, 0., 0., 0.]);
    run_prepared_carry(&h, &mut layer, true, true);
    for tile in [[0, 1], [1, 1]] {
        let state = h.tile_rgba(&layer, 0, tile);
        for x in [12, 24] {
            assert_eq!(state[24 * 64 + x][0], 1.5001, "{tile:?} x={x}");
            assert!((state[24 * 64 + x][1] - 0.25001).abs() < 2e-6);
        }
    }
}

#[test]
fn carry_v2_separates_water_from_pigment_drift_handles_stationary_flip_and_full_apply_pops() {
    let h = Harness::new(true);
    let extent = [256, 256];
    let run_drift = |tea_y: f32| {
        let mut layer = h.layer_in(&[[0, 0]], extent);
        let row_a = [1.0f32, 2.0, 1.0, 1.0];
        h.set_tile(&layer, [0, 0], |[x, y]| {
            if (10..14).contains(&x) && y == 10 {
                let w = row_a[(x - 10) as usize];
                Cell { state: [w, 0.2, 0., 0.], pops: [w / 6.; 4], deposit: [0., 0., 0., w], word: u32::MAX }
            } else if (10..14).contains(&x) && y == 38 {
                Cell { state: [2.0, 0.9, 0., 0.], pops: [2.0 / 6.; 4], deposit: [0., 0., 0., 2.0], word: u32::MAX }
            } else {
                Cell { state: [1.0, 0., 0., 0.], pops: [1.0 / 6.; 4], deposit: [0., 0., 0., 1.0], word: u32::MAX }
            }
        });
        h.run_with_uploads(|encoder, uploads| layer.prepare(encoder, uploads).unwrap());
        write_prepared_disp(&h, &layer, |[x, y]| {
            if x == 12 && y == 10 {
                [0.5, 0., 0., tea_y]
            } else if (10..14).contains(&x) && y == 10 {
                [0.5, 0., 0., 0.]
            } else {
                [0.; 4]
            }
        });
        run_prepared_carry(&h, &mut layer, true, true);
        h.tile_rgba(&layer, 0, [0, 0])
    };
    let no_tea = run_drift(0.0);
    let with_tea = run_drift(28.0);
    for x in 10..14 {
        assert_eq!(no_tea[10 * 64 + x][0].to_bits(), with_tea[10 * 64 + x][0].to_bits(), "water at x={x} must be unaffected by pigment drift");
    }
    assert!(with_tea[10 * 64 + 12][1] > no_tea[10 * 64 + 12][1] + 0.3, "pigment drift must sample row y=38 independently of water");

    let mut stationary = h.layer_in(&[[0, 0]], extent);
    h.set_tile(&stationary, [0, 0], |_| Cell { state: [2.0, 0.9, 0., 0.], pops: [2.0 / 6.; 4], deposit: [0., 0., 0., 2.0], word: u32::MAX });
    stationary.parity = 1 - stationary.parity;
    h.set_tile(&stationary, [0, 0], |_| Cell { state: [1.0, 0.2, 0., 0.], pops: [1.0 / 6.; 4], deposit: [0., 0., 0., 1.0], word: u32::MAX });
    h.run_with_uploads(|encoder, uploads| stationary.prepare(encoder, uploads).unwrap());
    run_prepared_carry(&h, &mut stationary, false, true);
    let after_stat = h.tile_rgba(&stationary, 0, [0, 0])[32 * 64 + 32];
    assert_eq!(after_stat[0], 1.0, "stationary carry tick must copy current water (1.0), not flip to stale spare (2.0): {after_stat:?}");
    assert_eq!(after_stat[1], 0.2, "stationary carry tick must copy current pigment (0.2), not stale spare (0.9): {after_stat:?}");
    stationary.set_evaporation(TRANSPORT.drying);
    h.run_with_uploads(|encoder, uploads| stationary.step_lattice_with_look(encoder, uploads, tick(1), TRANSPORT.step_look()).unwrap());
    let after_lat = h.tile_rgba(&stationary, 0, [0, 0])[32 * 64 + 32];
    assert!((after_lat[0] - 1.0).abs() < 1e-4, "following lattice tick must see 1.0, not stale 2.0: {after_lat:?}");

    let mut full = h.layer_in(&[[0, 0]], extent);
    h.set_tile(&full, [0, 0], |[x, _]| {
        if x < 32 {
            Cell { state: [2.0, 0.5, 0., 0.], pops: [0.3; 4], deposit: [0., 0., 0., 1.2], word: u32::MAX }
        } else {
            Cell { state: [1.5, 0.5, 0., 0.], pops: [0.25; 4], deposit: [0., 0., 0., 1.2], word: u32::MAX }
        }
    });
    h.run_with_uploads(|encoder, uploads| full.prepare(encoder, uploads).unwrap());
    write_prepared_disp(&h, &full, |[x, y]| if (28..38).contains(&x) && (28..38).contains(&y) { [1.0, 0., 0., 0.] } else { [0.; 4] });
    run_prepared_carry(&h, &mut full, true, true);
    let st = h.tile_rgba(&full, 0, [0, 0])[32 * 64 + 32];
    let pops = h.tile_rgba(&full, 1, [0, 0])[32 * 64 + 32];
    let dep = h.tile_rgba(&full, 2, [0, 0])[32 * 64 + 32];
    assert!((st[0] - 2.0).abs() < 1e-3, "water at x=32 must rise to 2.0: {st:?}");
    for d in 0..4 {
        assert!((pops[d] - (1.0 / 3.0)).abs() < 2e-3, "full apply must rescale pop[{d}] from 0.25 to 1/3: {pops:?}");
    }
    assert!(dep[3] > 1.9, "full apply must raise deposit wetness peak to new water/cap: {dep:?}");
}

#[test]
fn carry_closes_absent_tile_faces_with_selection_off() {
    let h = Harness::new(true);
    let extent = [768, 256];
    let mut layer = h.layer_in(&[[0, 0], [2, 0]], extent);
    h.set_tile(&layer, [0, 0], |[x, y]| {
        if x == 63 && y == 10 {
            Cell { state: [1.6, 0., 0., 0.], pops: [1.6 / 6.; 4], deposit: [0., 0., 0., 1.6], word: u32::MAX }
        } else {
            Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.; 4], word: 0 }
        }
    });
    h.set_tile(&layer, [2, 0], |[x, y]| {
        if (x == 128 || x == 129) && y == 10 {
            Cell { state: [1.6, 1., 0., 0.], pops: [1.6 / 6.; 4], deposit: [0., 0., 0., 1.6], word: u32::MAX }
        } else {
            Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.; 4], word: 0 }
        }
    });
    h.run_with_uploads(|encoder, uploads| layer.prepare(encoder, uploads).unwrap());
    write_prepared_disp(&h, &layer, |[x, y]| {
        if x == 63 && y == 10 {
            [0.05, 0., 66.05, 0.]
        } else if (x == 128 || x == 129) && y == 10 {
            [0.05, 0., -65.95, 0.]
        } else {
            [0.; 4]
        }
    });
    run_prepared_carry(&h, &mut layer, true, false);
    let t0 = h.tile_rgba(&layer, 0, [0, 0]);
    let t2 = h.tile_rgba(&layer, 0, [2, 0]);
    assert_eq!(t0[10 * 64 + 63][1], 0.0, "left edge across absent tile 1 must keep 0.0 red: got {}", t0[10 * 64 + 63][1]);
    assert_eq!(t2[10 * 64][1], 1.0, "west rim across absent tile 1 must keep 1.0 red: got {}", t2[10 * 64][1]);
    assert_eq!(t2[10 * 64 + 1][1], 1.0, "right cell across absent tile 1 must keep 1.0 red: got {}", t2[10 * 64 + 1][1]);
}

#[test]
fn carry_v2_is_bit_exact_under_slot_permutation_split_chunks_and_long_ray() {
    let h = Harness::new(true);
    let extent = [512, 256];
    let run_order = |order: [[u32; 2]; 2], split: bool, dx: f32| {
        let mut layer = h.layer_in(&order, extent);
        for &tile in &order {
            h.set_tile(&layer, tile, |[x, y]| {
                let r = if (x + y) % 5 < 2 { 0.85 } else { 0.15 };
                let g = if x < 72 { 0.7 } else { 0.1 };
                Cell { state: [1.6, r, g, 0.3], pops: [1.6 / 6.; 4], deposit: [0., 0., 0., 1.6], word: u32::MAX }
            });
        }
        h.run_with_uploads(|encoder, uploads| layer.prepare(encoder, uploads).unwrap());
        if split {
            let s0 = layer.slot([0, 0]).unwrap();
            let s1 = layer.slot([1, 0]).unwrap();
            h.run_with_uploads(|encoder, uploads| layer.split_resident_for_test(encoder, uploads, &[&[s0], &[s1]]).unwrap());
        }
        write_prepared_disp(&h, &layer, |[x, y]| {
            if (10..118).contains(&x) && (10..54).contains(&y) { [dx, 0., 0., 0.] } else { [0.; 4] }
        });
        run_prepared_carry(&h, &mut layer, true, true);
        let t0: Vec<u32> = h.tile_rgba(&layer, 0, [0, 0]).into_iter().flatten().map(f32::to_bits).collect();
        let t1: Vec<u32> = h.tile_rgba(&layer, 0, [1, 0]).into_iter().flatten().map(f32::to_bits).collect();
        (t0, t1)
    };
    let a = run_order([[0, 0], [1, 0]], false, 0.5);
    let b = run_order([[1, 0], [0, 0]], false, 0.5);
    let c = run_order([[1, 0], [0, 0]], true, 0.5);
    assert_eq!(a, b, "carry v2 must be bit-exact under physical slot permutation");
    assert_eq!(a, c, "carry v2 must be bit-exact across split dispatch chunks");

    let long_a = run_order([[0, 0], [1, 0]], false, 42.0);
    let long_b = run_order([[1, 0], [0, 0]], false, 42.0);
    assert_eq!(long_a, long_b, "long-ray |D|=42 fallback must be bit-exact under slot permutation");
}

#[test]
fn single_eval_flux_conserves_pigment_bit_exact_on_one_face_three_cell_and_seeded_wash() {
    let h = Harness::new(true);
    let mut one_face = h.layer(&[[0, 0]]);
    h.set_tile(&one_face, [0, 0], |[x, y]| match (x, y) {
        (32, 32) => Cell { state: [1.5, 1.0, 0.75, 0.5], pops: [1.5 / 6.; 4], deposit: [0.; 4], word: u32::MAX },
        (33, 32) => Cell { state: [1.5, 0., 0., 0.], pops: [1.5 / 6.; 4], deposit: [0.; 4], word: u32::MAX },
        _ => Cell { state: [1.5, 0., 0., 0.], pops: [1.5 / 6.; 4], deposit: [0.; 4], word: 0 },
    });
    h.steps(&mut one_face, 0..1, TRANSPORT);
    let cells = h.tile_rgba(&one_face, 0, [0, 0]);
    let donor = cells[32 * 64 + 32];
    let recv = cells[32 * 64 + 33];
    for (c, init) in [(1usize, 1.0f32), (2, 0.75), (3, 0.5)] {
        assert!(recv[c] > 0.0, "channel {c} must transfer pigment");
        assert_eq!((donor[c] + recv[c]).to_bits(), init.to_bits(), "channel {c}: donor {} + recv {} != {init}", donor[c], recv[c]);
    }

    let mut three_cell = h.layer(&[[0, 0]]);
    let init_m = [[1.0f32, 0.5, 0.25], [0.25, 0.75, 0.125], [0.0, 0.125, 0.5]];
    h.set_tile(&three_cell, [0, 0], |[x, y]| match (x, y) {
        (31, 32) => Cell { state: [1.8, init_m[0][0], init_m[0][1], init_m[0][2]], pops: [1.8 / 6.; 4], deposit: [0.; 4], word: u32::MAX },
        (32, 32) => Cell { state: [1.4, init_m[1][0], init_m[1][1], init_m[1][2]], pops: [1.4 / 6.; 4], deposit: [0.; 4], word: u32::MAX },
        (33, 32) => Cell { state: [1.1, init_m[2][0], init_m[2][1], init_m[2][2]], pops: [1.1 / 6.; 4], deposit: [0.; 4], word: u32::MAX },
        _ => Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.; 4], word: 0 },
    });
    let expected_sum: [f64; 3] = std::array::from_fn(|c| init_m.iter().map(|m| f64::from(m[c])).sum());
    h.steps(&mut three_cell, 0..8, TRANSPORT);
    let cells3 = h.tile_rgba(&three_cell, 0, [0, 0]);
    for c in 0..3 {
        let got: f64 = [31, 32, 33].into_iter().map(|x| f64::from(cells3[32 * 64 + x][c + 1])).sum();
        assert!((got - expected_sum[c]).abs() < 1e-6, "three-cell channel {c}: {got} vs {}", expected_sum[c]);
    }

    let hv = Harness::new(false);
    let tiles = [[0, 0], [1, 0], [0, 1], [1, 1]];
    let mut wash = hv.layer(&tiles);
    for &tile in &tiles {
        hv.set_tile(&wash, tile, |[x, y]| {
            let p = painted(x as i32, y as i32);
            let boost = if (x + y) % 7 == 0 { 2.0 } else { 1.0 };
            Cell { state: [p.state[0], p.state[1] * boost, p.state[2] * boost, p.state[3] * boost], pops: [p.state[0] / 6.; 4], ..p }
        });
    }
    let before_tiles: Vec<Vec<[f32; 4]>> = tiles.iter().map(|&t| hv.tile_rgba(&wash, 0, t)).collect();
    let before_dep: Vec<Vec<[f32; 4]>> = tiles.iter().map(|&t| hv.tile_rgba(&wash, 2, t)).collect();
    hv.steps(&mut wash, 0..1, TRANSPORT);
    let after_tiles: Vec<Vec<[f32; 4]>> = tiles.iter().map(|&t| hv.tile_rgba(&wash, 0, t)).collect();
    let after_dep: Vec<Vec<[f32; 4]>> = tiles.iter().map(|&t| hv.tile_rgba(&wash, 2, t)).collect();
    let read_flux = |tex: &wgpu::Texture, tile: [u32; 2]| -> Vec<[u32; 4]> {
        let slot = wash.slot(tile).unwrap();
        let src = slot_copy(tex, slot, CellPitch::Fine);
        let origin = wgpu::Origin3d { x: src.origin.x - 1, y: src.origin.y - 1, z: 0 };
        let bytes = hv.read_region(wgpu::TexelCopyTextureInfo { origin, ..src }, wgpu::Extent3d { width: PITCH, height: PITCH, depth_or_array_layers: 1 });
        bytes.as_chunks::<16>().0.iter().map(|b| std::array::from_fn(|k| u32::from_le_bytes(b[k * 4..k * 4 + 4].try_into().unwrap()))).collect()
    };
    let [flux_a_tex, flux_b_tex] = wash.flux_textures();
    let flux_a: Vec<Vec<[u32; 4]>> = tiles.iter().map(|&t| read_flux(flux_a_tex, t)).collect();
    let flux_b: Vec<Vec<[u32; 4]>> = tiles.iter().map(|&t| read_flux(flux_b_tex, t)).collect();
    let unpack_uf16 = |u: u32| -> f32 {
        if u == 0 { 0.0 } else { f32::from_bits((((u >> 10) + 96) << 23) | ((u & 0x3FF) << 13)) }
    };
    let out_east = |f: [u32; 4]| [unpack_uf16(f[0] & 0xFFFF), unpack_uf16(f[0] >> 16), unpack_uf16(f[1] & 0xFFFF)];
    let out_west = |f: [u32; 4]| [unpack_uf16(f[1] >> 16), unpack_uf16(f[2] & 0xFFFF), unpack_uf16(f[2] >> 16)];
    let out_south = out_east;
    let out_north = out_west;
    let pad_idx = |x: i32, y: i32| ((y + 1) * PITCH as i32 + (x + 1)) as usize;
    for y in 0..64i32 {
        assert_eq!(flux_a[0][pad_idx(63, y)], flux_a[1][pad_idx(-1, y)], "east seam halo row {y}");
        assert_eq!(flux_a[1][pad_idx(0, y)], flux_a[0][pad_idx(64, y)], "west seam halo row {y}");
        assert_eq!(flux_a[2][pad_idx(63, y)], flux_a[3][pad_idx(-1, y)], "south-east seam halo row {y}");
        assert_eq!(flux_a[3][pad_idx(0, y)], flux_a[2][pad_idx(64, y)], "south-west seam halo row {y}");
    }
    for x in 0..64i32 {
        assert_eq!(flux_b[0][pad_idx(x, 63)], flux_b[2][pad_idx(x, -1)], "south seam halo col {x}");
        assert_eq!(flux_b[2][pad_idx(x, 0)], flux_b[0][pad_idx(x, 64)], "north seam halo col {x}");
        assert_eq!(flux_b[1][pad_idx(x, 63)], flux_b[3][pad_idx(x, -1)], "east-south seam halo col {x}");
        assert_eq!(flux_b[3][pad_idx(x, 0)], flux_b[1][pad_idx(x, 64)], "east-north seam halo col {x}");
    }
    let mut nonzero_faces = 0usize;
    let mut seam_faces = 0usize;
    let mut sum_out = [0f64; 3];
    let mut sum_in = [0f64; 3];
    for (ti, &[tx, ty]) in tiles.iter().enumerate() {
        let links = hv.link_codes(&wash, [tx, ty]);
        for ly in 0..64i32 {
            for lx in 0..64i32 {
                let ci = (ly * 64 + lx) as usize;
                let og = (links[ci] >> 8) & (links[ci] >> 13) & 15;
                let fa = flux_a[ti][pad_idx(lx, ly)];
                let fb = flux_b[ti][pad_idx(lx, ly)];
                let oe = out_east(fa);
                let ow = out_west(fa);
                let os = out_south(fb);
                let on = out_north(fb);
                let ie = if (og & 1) != 0 && (lx < 63 || tx == 0) { out_west(flux_a[ti][pad_idx(lx + 1, ly)]) } else { [0.; 3] };
                let is = if (og & 2) != 0 && (ly < 63 || ty == 0) { out_north(flux_b[ti][pad_idx(lx, ly + 1)]) } else { [0.; 3] };
                let iw = if (og & 4) != 0 && (lx > 0 || tx == 1) { out_east(flux_a[ti][pad_idx(lx - 1, ly)]) } else { [0.; 3] };
                let in_ = if (og & 8) != 0 && (ly > 0 || ty == 1) { out_south(flux_b[ti][pad_idx(lx, ly - 1)]) } else { [0.; 3] };
                for f in [oe, ow, os, on] {
                    if f.iter().any(|&v| v > 0.0) { nonzero_faces += 1; }
                }
                if (lx == 63 && tx == 0 && oe.iter().any(|&v| v > 0.0)) || (lx == 0 && tx == 1 && ow.iter().any(|&v| v > 0.0))
                    || (ly == 63 && ty == 0 && os.iter().any(|&v| v > 0.0)) || (ly == 0 && ty == 1 && on.iter().any(|&v| v > 0.0))
                {
                    seam_faces += 1;
                }
                let w2 = f32::from_bits(fb[3]);
                for c in 0..3 {
                    sum_out[c] += f64::from(oe[c]) + f64::from(ow[c]) + f64::from(os[c]) + f64::from(on[c]);
                    sum_in[c] += f64::from(iw[c]) + f64::from(ie[c]) + f64::from(in_[c]) + f64::from(is[c]);
                    let expected_m = ((before_tiles[ti][ci][c + 1] - (oe[c] + ow[c] + os[c] + on[c])) + (iw[c] + ie[c] + in_[c] + is[c])).max(0.0);
                    let (exp_s, exp_d) = if w2 < 0.05 { (0.0, before_dep[ti][ci][c] + expected_m) } else { (expected_m, before_dep[ti][ci][c]) };
                    assert!((after_tiles[ti][ci][c + 1] - exp_s).abs() <= 4. * f32::EPSILON, "tile {ti} ({lx},{ly}) ch {c} suspended");
                    assert!((after_dep[ti][ci][c] - exp_d).abs() <= 4. * f32::EPSILON, "tile {ti} ({lx},{ly}) ch {c} deposit");
                }
            }
        }
    }
    assert!(nonzero_faces > 5000, "wash must produce stored face transfers: {nonzero_faces}");
    assert!(seam_faces > 100, "wash must produce cross-seam stored transfers: {seam_faces}");
    for c in 0..3 {
        assert_eq!(sum_out[c], sum_in[c], "channel {c} stored transfers must balance identically: out={} in={}", sum_out[c], sum_in[c]);
    }
}

#[test]
fn split_dispatch_lists_deliver_flux_across_seam_before_settle() {
    let h = Harness::new(true);
    let tiles = [[0, 0], [1, 0]];
    let mut layer = h.layer_in(&tiles, [512, 256]);
    h.set_tile(&layer, [0, 0], |[x, y]| match (x, y) {
        (63, 32) => Cell { state: [1.5, 0., 0., 0.], pops: [0.; 4], deposit: [0.; 4], word: u32::MAX },
        _ => Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.; 4], word: u32::MAX },
    });
    h.set_tile(&layer, [1, 0], |[x, y]| match (x, y) {
        (64, 32) => Cell { state: [2.0, 0.923_380_5, 0., 0.], pops: [0., 0., 1.1111, 0.], deposit: [0.; 4], word: u32::MAX },
        _ => Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.; 4], word: u32::MAX },
    });
    let s0 = layer.slot([0, 0]).unwrap();
    let s1 = layer.slot([1, 0]).unwrap();
    h.run_with_uploads(|encoder, uploads| {
        layer.split_resident_for_test(encoder, uploads, &[&[s0], &[s1]]).unwrap();
        layer.set_evaporation(TRANSPORT.drying);
        layer.step_lattice_with_look(encoder, uploads, Tick { grow: false }, TRANSPORT.step_look()).unwrap();
    });
    let recv = h.tile_rgba(&layer, 0, [0, 0])[32 * 64 + 63];
    let donor = h.tile_rgba(&layer, 0, [1, 0])[32 * 64];
    assert_eq!(recv[1].to_bits(), 0.600_097_66_f32.to_bits(), "receiver at x=63 must receive exact flux from list 2 donor: got {}", recv[1]);
    assert!((donor[1] - 0.323_282_84).abs() < 1e-6, "donor at x=64 red: got {}", donor[1]);
    assert_eq!((donor[1] + recv[1]).to_bits(), 0.923_380_5_f32.to_bits(), "split-list seam must conserve red bit-for-bit");
}

#[test]
fn exact_dry_tile_cull_matches_full_across_two_parity_flips_and_rewet_across_seam() {
    let h = Harness::new(true);
    let no_cull_sim = without_dry_tile_culling();
    let full_pipes = Arc::new(Pipelines::with_sim(&h.r.device, &h.r.queue, &no_cull_sim, CellPitch::Fine));
    pollster::block_on(h.r.device.compilation().unwrap().prepare_all(full_pipes.kernels())).unwrap();
    let tiles = [[0, 0], [1, 0], [2, 0]];
    let mut culled = h.layer_in(&tiles, [1024, 256]);
    let mut full = h.layer_with(full_pipes, &tiles, [1024, 256]);
    for layer in [&mut culled, &mut full] {
        h.set_tile(layer, [0, 0], |[x, _]| if x < 24 { prewet(1.5, 0.3) } else { Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.; 4], word: u32::MAX } });
        h.set_tile(layer, [1, 0], |[x, y]| if (x, y) == (96, 32) {
            Cell { state: [0., 0.35, 0., 0.], pops: [0.; 4], deposit: [0.10, 0., 0., 0.], word: u32::MAX }
        } else {
            Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.; 4], word: u32::MAX }
        });
        h.set_tile(layer, [2, 0], |_| Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.2, 0.1, 0.05, 0.4], word: u32::MAX });
    }
    let look = Look { drying: 0.5, rewet_lift: 0., pin: 0.7 };
    h.steps(&mut culled, 0..1, look);
    h.steps(&mut full, 0..1, look);
    for layer in [&culled, &full] {
        let st = h.tile_rgba(layer, 0, [1, 0])[32 * 64 + 32];
        let dp = h.tile_rgba(layer, 2, [1, 0])[32 * 64 + 32];
        assert_eq!(st[1], 0.0, "dry cell suspended red must move into deposit");
        assert!((dp[0] - 0.45).abs() < 1e-6, "dry cell deposit must receive 0.35 red: got {}", dp[0]);
    }
    h.steps(&mut culled, 1..6, look);
    h.steps(&mut full, 1..6, look);
    for &tile in &tiles {
        assert_eq!(h.padded(&culled, tile), h.padded(&full, tile), "tile {tile:?} before rewet");
        assert_eq!(h.activity(&culled, culled.slot(tile).unwrap()), h.activity(&full, full.slot(tile).unwrap()), "activity {tile:?} before rewet");
    }
    let seam_dab = SimpleDab { center: [496., 128.], radii: [16., 16.], rotation: [1., 0.], hardness: 1., water: 2.2, absorbance: [0.6, 0.2, 0.1], pickup: 0., flow: 1. };
    for layer in [&mut culled, &mut full] {
        h.run_with_uploads(|encoder, uploads| inject_simple(layer, encoder, uploads, &[seam_dab]).unwrap());
        h.steps(layer, 6..12, look);
    }
    let t2 = h.tile_rgba(&culled, 0, [2, 0]);
    assert!(t2[32 * 64][0] > 0.0, "water must cross seam into previously culled tile [2, 0]");
    for &tile in &tiles {
        assert_eq!(h.padded(&culled, tile), h.padded(&full, tile), "tile {tile:?} after rewet");
        assert_eq!(h.activity(&culled, culled.slot(tile).unwrap()), h.activity(&full, full.slot(tile).unwrap()), "activity {tile:?} after rewet");
    }
}

#[test]
fn topo_cache_distinguishes_absent_tile_refreshes_on_wet_crossing_and_hits_pin_threshold() {
    let h = Harness::new(true);
    let look = Look { drying: 1., rewet_lift: 0., pin: 0.7 };
    let mut absent = h.layer_in(&[[0, 0]], [512, 256]);
    let mut exterior = h.layer_in(&[[0, 0]], [256, 256]);
    for layer in [&mut absent, &mut exterior] {
        h.set_tile(layer, [0, 0], |_| Cell { state: [1., 0., 0., 0.], pops: [0.; 4], deposit: [0.; 4], word: u32::MAX });
        h.run(|encoder| h.step(encoder, layer, Tick { grow: false }, look));
    }
    let w_absent = h.tile_rgba(&absent, 0, [0, 0])[32 * 64 + 63][0];
    let w_exterior = h.tile_rgba(&exterior, 0, [0, 0])[32 * 64 + 63][0];
    assert!((w_absent - 0.9985625).abs() < 1e-6, "absent east tile water: {w_absent}");
    assert!((w_exterior - 0.99875).abs() < 1e-6, "document exterior east water: {w_exterior}");

    let mut crossing = h.layer_in(&[[0, 0]], [512, 256]);
    h.set_tile(&crossing, [0, 0], |[x, y]| match (x, y) {
        (32, 32) => Cell { state: [1.0, 0., 0., 0.], pops: [0.; 4], deposit: [0.; 4], word: u32::MAX },
        (33, 32) => Cell { state: [0.0305, 0., 0., 0.], pops: [0.; 4], deposit: [0.; 4], word: u32::MAX },
        _ => Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.; 4], word: u32::MAX },
    });
    h.run(|encoder| h.step(encoder, &mut crossing, Tick { grow: false }, look));
    let after1 = h.tile_rgba(&crossing, 0, [0, 0]);
    assert!(after1[32 * 64 + 33][0] < 0.03, "neighbour must cross below WET on tick 1: {}", after1[32 * 64 + 33][0]);
    let w1 = after1[32 * 64 + 32][0];
    let p1 = h.tile_rgba(&crossing, 1, [0, 0]);
    let mut fresh_dry = h.layer_in(&[[0, 0]], [512, 256]);
    h.set_tile(&fresh_dry, [0, 0], |[x, y]| {
        let i = (y * 64 + x) as usize;
        Cell { state: after1[i], pops: p1[i], deposit: [0.; 4], word: u32::MAX }
    });
    h.run(|encoder| h.step(encoder, &mut crossing, Tick { grow: false }, look));
    h.run(|encoder| h.step(encoder, &mut fresh_dry, Tick { grow: false }, look));
    let w2 = h.tile_rgba(&crossing, 0, [0, 0])[32 * 64 + 32][0];
    let w2_ref = h.tile_rgba(&fresh_dry, 0, [0, 0])[32 * 64 + 32][0];
    assert_eq!(w2.to_bits(), w2_ref.to_bits(), "tick 2 must match fresh topology: {w2} vs {w2_ref}");
    assert!(((w1 - w2) - 0.002).abs() < 2e-6, "tick 2 must refresh exposed evaporation to ~0.002 (not 0.0018125): got {}", w1 - w2);

    let hp = Harness::with_paper([64, 64], |_, _| 127);
    let mut pin_case = hp.layer_in(&[[0, 0]], [256, 256]);
    let paper_h = f32::from(paper_u8(127)) / 255.;
    let cap = 0.7 + 0.6 * (1. - paper_h);
    let donor_w = cap + 0.994184;
    hp.set_tile(&pin_case, [0, 0], |[x, y]| match (x, y) {
        (32, 32) => Cell { state: [donor_w, 0., 0., 0.], pops: [donor_w / 6., 0., 0., 0.], deposit: [0.; 4], word: u32::MAX },
        _ => Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.; 4], word: u32::MAX },
    });
    hp.run(|encoder| hp.step(encoder, &mut pin_case, Tick { grow: false }, Look { drying: 0., rewet_lift: 0., pin: 0.7 }));
    let recv_w = hp.tile_rgba(&pin_case, 0, [0, 0])[32 * 64 + 33][0];
    assert!((recv_w - 0.166280).abs() < 2e-5, "pin threshold receiver water: {recv_w}");
}

#[test]
fn activity_packing_preserves_sub_f16_rim_change_rounds_up_and_keeps_carry_word() {
    let h = Harness::new(true);
    let mut layer = h.layer_in(&[[0, 0], [1, 0]], [512, 256]);
    h.set_tile(&layer, [0, 0], |[x, y]| Cell {
        state: [2., 0., 0., 0.],
        pops: [2. / 6.; 4],
        deposit: [if (x, y) == (63, 32) { 1e-6 } else { 0. }, 0., 0., 2.],
        word: u32::MAX,
    });
    h.set_tile(&layer, [1, 0], |_| Cell { state: [2., 0., 0., 0.], pops: [2. / 6.; 4], deposit: [0., 0., 0., 2.], word: u32::MAX });
    h.run(|encoder| h.step(encoder, &mut layer, Tick { grow: false }, Look { drying: 0., rewet_lift: 1., pin: 0.7 }));
    let [_, _, change_bits, borders, _] = h.activity(&layer, layer.slot([0, 0]).unwrap());
    let change = f32::from_bits(change_bits);
    assert!((2.47e-8..1. / 16384.).contains(&change), "sub-f16 rim change must round up cleanly: {change:e}");
    assert_ne!(borders & 1, 0, "east rim border flag must survive packing: {borders:#x}");

    h.set_tile(&layer, [0, 0], |[x, y]| Cell {
        state: [2., if (x, y) == (16, 16) { 0.8 } else { 0. }, 0., 0.],
        pops: [2. / 6.; 4],
        deposit: [0., 0., 0., 2.],
        word: u32::MAX,
    });
    h.run_with_uploads(|encoder, uploads| layer.prepare(encoder, uploads).unwrap());
    write_prepared_disp(&h, &layer, |[x, y]| if (x, y) == (16, 16) || (x, y) == (17, 16) { [0.5, 0., 0., 0.] } else { [0.; 4] });
    run_prepared_carry(&h, &mut layer, true, true);
    let carry_before = f32::from_bits(h.activity(&layer, layer.slot([0, 0]).unwrap())[4]);
    assert!(carry_before > 0.0, "carry must write activity word 5");
    h.run(|encoder| h.step(encoder, &mut layer, Tick { grow: false }, TRANSPORT));
    let carry_after = f32::from_bits(h.activity(&layer, layer.slot([0, 0]).unwrap())[4]);
    assert_eq!(carry_after, carry_before, "step reducer must preserve carry word 5");
}

#[test]
fn scheduled_growth_and_collision_advance_partial_coverage_after_zero_change_tick() {
    let h = Harness::new(true);
    let mut layer = h.layer_in(&[[0, 0]], [256, 256]);
    h.set_tile(&layer, [0, 0], |_| Cell {
        state: [0.4, 0., 0., 0.],
        pops: [0.; 4],
        deposit: [0.2, 0., 0., 1.0],
        word: 0x5555_5555,
    });
    let look = Look { drying: 1., rewet_lift: 0., pin: 0.7 };
    h.run(|encoder| h.step(encoder, &mut layer, Tick { grow: false }, look));
    let act0 = h.activity(&layer, layer.slot([0, 0]).unwrap());
    assert_eq!(f32::from_bits(act0[2]), 0.0, "non-growth damp tick reports zero change");
    h.run(|encoder| h.step(encoder, &mut layer, Tick { grow: true }, look));
    let act1 = h.activity(&layer, layer.slot([0, 0]).unwrap());
    let change1 = f32::from_bits(act1[2]);
    assert!(change1 >= 0.99, "due growth tick must report coverage change: {change1}");
    assert_eq!(act1[3], 0xff, "due growth tick must set all eight border flags: {:#x}", act1[3]);
    let words = h.words(&layer, [0, 0]);
    assert_eq!(words[32 * 64 + 32], u32::MAX, "due growth tick must advance 0x55555555 to full coverage");
    let pops = h.tile_rgba(&layer, 1, [0, 0])[32 * 64 + 32];
    for (dir, p) in pops.into_iter().enumerate() {
        assert!((p - 0.0469623).abs() < 2e-4, "dir {dir} population must follow ordinary collision: {p}");
    }
}

#[test]
fn activity_bound_covers_baked_pixel_change_on_alternating_east_population_fixture() {
    let h = Harness::new(true);
    let bake_empty = |layer: &mut WetLayer| -> Vec<[f32; 4]> {
        let out = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
        h.run_with_uploads(|encoder, uploads| {
            layer.bake(encoder, uploads, [0, 0], None, &out.create_view(&Default::default()), false).unwrap();
        });
        float_pixels(&h.r, &out)
    };
    let cases = [
        (0.35790628f32, 0.357_485_7_f32, 0.12f32),
        (0.3575629f32, 0.35714272f32, 0.005f32),
        (0.356_722_53_f32, 0.35714272f32, 0.005f32),
    ];
    for (water, peak, east_pop) in cases {
        let mut layer = h.layer_in(&[[0, 0]], [256, 256]);
        h.set_tile(&layer, [0, 0], |[x, _]| Cell {
            state: [water, 0., 0., 0.],
            pops: if x % 2 == 0 { [east_pop, 0., 0., 0.] } else { [0.; 4] },
            deposit: [4., 4., 4., peak],
            word: u32::MAX,
        });
        let before = bake_empty(&mut layer);
        h.run(|encoder| h.step(encoder, &mut layer, Tick { grow: false }, TRANSPORT));
        let reported = f32::from_bits(h.activity(&layer, layer.slot([0, 0]).unwrap())[2]);
        let after = bake_empty(&mut layer);
        let mut max_diff = 0f32;
        let mut worst = (0usize, 0usize, 0usize, 0f32, 0f32);
        for (i, (a, b)) in before.iter().zip(&after).enumerate() {
            for c in 0..4 {
                let d = (b[c] - a[c]).abs();
                if d > max_diff {
                    max_diff = d;
                    worst = (i % PAGE_SIZE as usize, i / PAGE_SIZE as usize, c, a[c], b[c]);
                }
            }
        }
        assert!(
            reported >= max_diff,
            "case ({water}, {peak}, {east_pop}): activity bound {reported} must cover max baked pixel diff {max_diff} at ({}, {}) ch {} ({} -> {})",
            worst.0, worst.1, worst.2, worst.3, worst.4,
        );
    }
}

#[test]
fn tilted_taps_lay_the_heel_toward_the_handle_and_the_chisel_across_it() {
    use layer_core::{DefaultBrushPreset as P, StrokeTool};
    let h = Harness::new(true);
    let tap = |preset, azimuth: f32, inclination: f32, rotation| {
        let mut brush = layer_core::default_brush(preset);
        brush.diameter = 96.;
        if let Some(contact) = &mut brush.contact { contact.edge_roughness = 0.; }
        let style = layer_render::DabStyle::for_brush(&brush, StrokeTool::Brush);
        let mut pen = crate::tests::test_dab([130.; 2], [0., 0., 0., 1.], brush.flow);
        pen.radii = [48.; 2];
        pen.rotation = rotation;
        pen.contact[0] = 0.8;
        pen.previous_contact = [1. / 240., 0.8, azimuth, inclination];
        let (mut stroke, init, tip) = wet::StrokeRecord::open(&pen, &style, CellPitch::Fine);
        let (dab, force) = stroke.advance(&pen, &style).unwrap();
        let mut layer = h.layer_in(&[[0, 0]], [256; 2]);
        h.run_with_uploads(|enc, uploads| {
            layer.open_brush(enc, uploads, 0, &init, tip).unwrap();
            layer.inject_stroke(enc, uploads, 0, &[dab], false, false).unwrap();
        });
        let (sin, cos) = azimuth.sin_cos();
        let mut moments = [0.; 4];
        for (i, cell) in h.tile_rgba(&layer, 0, [0, 0]).iter().enumerate() {
            let (x, y) = ((i % 64) as f32 - tip[0], (i / 64) as f32 - tip[1]);
            let along = cos * x + sin * y;
            let across = cos * y - sin * x;
            for (sum, moment) in moments.iter_mut().zip([1., along, along * along, across * across]) {
                *sum += cell[0] * moment;
            }
        }
        assert!(moments[0] > 0.);
        (moments.map(|v| v / moments[0]), force.unwrap(), dab)
    };
    for preset in [P::WatercolorWash, P::FlatWash, P::Filbert, P::Mop, P::Rigger] {
        for azimuth in [std::f32::consts::FRAC_PI_4, 3. * std::f32::consts::FRAC_PI_4] {
            let (moments, force, _) = tap(preset, azimuth, 0.866, [1., 0.]);
            assert!(moments[1] > 0.2, "{preset:?} heel offset along lean: {moments:?}");
            if matches!(preset, P::FlatWash | P::Filbert) {
                let (sin, cos) = azimuth.sin_cos();
                assert!(moments[3] > moments[2], "{preset:?} cutting edge: {moments:?}");
                assert!((cos * force.segment[0] + sin * force.segment[1]).abs() < 1e-4);
                assert!(force.segment[0].hypot(force.segment[1]) > 1.);
            }
        }
    }
    let (upright, _, _) = tap(P::Rigger, 0., 0., [1., 0.]);
    let (noisy, _, _) = tap(P::Rigger, 2., 0.035, [1., 0.]);
    assert!(upright[1].abs() < 0.1 && (upright[2] - upright[3]).abs() < 0.1 && upright[2] < 5., "upright Rigger moments: {upright:?}");
    assert!((noisy[2] + noisy[3] - upright[2] - upright[3]).abs() < 1e-4);
    let (_, _, flat) = tap(P::FlatWash, 0., 0., [0., 1.]);
    assert!(flat.chisel[1].abs() > 0.999);
}

#[test]
fn five_tip_shapes_dry_brush_tooth_and_lifting_water_tools_behave_distinctly() {
    use layer_core::{DefaultBrushPreset, StrokeTool, WatercolorTip};
    use layer_render::DabStyle;

    let read_brush_wp = |h: &Harness, layer: &WetLayer, slot: u32| -> [f32; 4] {
        let buf = h.r.device.create_buffer(&wgpu::BufferDescriptor {
            label: None, size: 16, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false,
        });
        h.run(|encoder| encoder.copy_buffer_to_buffer(layer.brush_record_buffer(), u64::from(slot) * BRUSH_RECORD_STRIDE, &buf, 0, 16));
        let bytes = h.mapped(&buf);
        std::array::from_fn(|i| f32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap()))
    };

    let h_flat = Harness::new(true);
    let mut footprints = Vec::new();
    for tip in [WatercolorTip::Round, WatercolorTip::Flat, WatercolorTip::Mop, WatercolorTip::Rigger, WatercolorTip::Filbert] {
        let mut brush = layer_core::default_brush(DefaultBrushPreset::WatercolorWash);
        brush.diameter = 96.0;
        brush.shape.watercolor_tip = tip;
        let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
        let mut layer = h_flat.layer_in(&[[0, 0]], [256, 256]);
        let mut dabs_in = Vec::new();
        for i in 0..8 {
            let mut d = crate::tests::test_dab([96.0 + i as f32 * 8.0, 128.0], [0.15, 0.25, 0.85, 1.0], 0.54);
            d.radii = [48.0, 48.0];
            d.rotation = [0.0, 1.0];
            d.motion = if i == 0 { [0.0, 0.0] } else { [8.0, 0.0] };
            d.contact = [0.85, 0.0, 0.0, 0.0];
            d.previous_contact = [1.0 / 240.0, 0.85, 0.0, 0.0];
            dabs_in.push(d);
        }
        let (mut rec, init, start_tip) = wet::StrokeRecord::open(&dabs_in[0], &style, CellPitch::Fine);
        let mut gpu_dabs = Vec::new();
        for d in &dabs_in {
            if let Some((gd, _)) = rec.advance(d, &style) {
                gpu_dabs.push(gd);
            }
        }
        h_flat.run_with_uploads(|encoder, uploads| {
            layer.open_brush(encoder, uploads, 0, &init, start_tip).unwrap();
            layer.inject_stroke(encoder, uploads, 0, &gpu_dabs, false, false).unwrap();
            layer.settle_brushes(encoder, 1).unwrap();
        });
        let cells = h_flat.tile_rgba(&layer, 0, [0, 0]);
        let water: Vec<f32> = cells.iter().map(|c| c[0]).collect();
        assert!(water.iter().any(|&w| w > 0.2), "{tip:?} must deposit water");
        footprints.push((tip, water));
    }
    for i in 0..footprints.len() {
        for j in (i + 1)..footprints.len() {
            let diff = footprints[i].1.iter().zip(&footprints[j].1).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
            assert!(diff > 0.05, "{:?} and {:?} must produce distinct marks: diff={diff}", footprints[i].0, footprints[j].0);
        }
    }

    for preset in [DefaultBrushPreset::ClearWater, DefaultBrushPreset::LiftingBrush] {
        let mut brush = layer_core::default_brush(preset);
        brush.color_rgba_linear = [0.05, 0.1, 0.9, 1.0];
        let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
        let mut layer = h_flat.layer_in(&[[0, 0]], [256, 256]);
        h_flat.set_tile(&layer, [0, 0], |[x, y]| {
            if (16..48).contains(&x) && (16..48).contains(&y) {
                Cell { state: [1.4, 0.8, 0.4, 0.1], pops: [1.4 / 6.; 4], deposit: [0.3, 0.15, 0.05, 1.4], word: u32::MAX }
            } else {
                Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.; 4], word: 0 }
            }
        });
        let before = h_flat.totals(&layer, &[[0, 0]]);
        let mut d = crate::tests::test_dab([128.0, 128.0], [0.05, 0.1, 0.9, 1.0], 0.54);
        d.radii = [32.0, 32.0];
        d.contact = [0.9, 0.0, 0.0, 0.0];
        d.previous_contact = [1.0 / 240.0, 0.9, 0.0, 0.0];
        let (mut rec, init, start_tip) = wet::StrokeRecord::open(&d, &style, CellPitch::Fine);
        assert_eq!(init.wp[1..4], [0.0, 0.0, 0.0], "{preset:?} must open with zero pigment");
        let mut gpu_dabs = Vec::new();
        for _ in 0..8 {
            gpu_dabs.push(rec.advance(&d, &style).unwrap().0);
        }
        h_flat.run_with_uploads(|encoder, uploads| {
            layer.open_brush(encoder, uploads, 0, &init, start_tip).unwrap();
            layer.inject_stroke(encoder, uploads, 0, &gpu_dabs, false, false).unwrap();
            layer.settle_brushes(encoder, 1).unwrap();
        });
        let after = h_flat.totals(&layer, &[[0, 0]]);
        for c in 1..4 {
            assert!(after[c] <= before[c] + 1e-3, "{preset:?} must not add pigment on ch {c}: {} -> {}", before[c], after[c]);
        }
        if preset == DefaultBrushPreset::LiftingBrush {
            let wp = read_brush_wp(&h_flat, &layer, 0);
            assert!(after[1] < before[1] - 1.0, "LiftingBrush must remove pigment from wash: {} -> {}", before[1], after[1]);
            assert!(wp[1] > 1.0, "LiftingBrush must collect picked-up pigment in GPU brush record: {wp:?}");
        }
    }

    let h_tex = Harness::new(false);
    let dry_brush = layer_core::default_brush(DefaultBrushPreset::DryBrush);
    let dry_style = DabStyle::for_brush(&dry_brush, StrokeTool::Brush);
    let mut dry_layer = h_tex.layer_in(&[[0, 0]], [256, 256]);
    let mut d = crate::tests::test_dab([128.0, 128.0], [0.1, 0.15, 0.7, 1.0], 0.54);
    d.radii = [40.0, 40.0];
    d.contact = [0.6, 0.0, 0.0, 0.0];
    d.previous_contact = [1.0 / 240.0, 0.6, 0.0, 0.0];
    let (mut rec, init, start_tip) = wet::StrokeRecord::open(&d, &dry_style, CellPitch::Fine);
    let gpu_dabs: Vec<_> = (0..6).map(|_| rec.advance(&d, &dry_style).unwrap().0).collect();
    h_tex.run_with_uploads(|encoder, uploads| {
        dry_layer.open_brush(encoder, uploads, 0, &init, start_tip).unwrap();
        dry_layer.inject_stroke(encoder, uploads, 0, &gpu_dabs, false, false).unwrap();
        dry_layer.settle_brushes(encoder, 1).unwrap();
    });
    let dry_bytes = h_tex.read_region(slot_copy(dry_layer.dry_cov_texture(), dry_layer.slot([0, 0]).unwrap(), CellPitch::Fine), SLOT_EXTENT);
    let dry_vals: Vec<f32> = dry_bytes.as_chunks::<8>().0.iter().map(|b| f32::from_le_bytes(b[..4].try_into().unwrap())).collect();
    let dry_vals = &dry_vals;
    let max_dry = dry_vals.iter().copied().fold(0f32, f32::max);
    let zero_inside = (24..40).flat_map(|y| (24..40).map(move |x| dry_vals[y * 64 + x])).filter(|&v| v < 0.05).count();
    let high_inside = (24..40).flat_map(|y| (24..40).map(move |x| dry_vals[y * 64 + x])).filter(|&v| v > 0.5).count();
    assert!(max_dry > 0.5 && zero_inside > 10 && high_inside > 10, "DryBrush must write broken tooth dry_cov: max={max_dry} zero={zero_inside} high={high_inside}");

    let run_a7 = |ridge_shear: bool| {
        let mut layer = h_flat.layer_in(&[[0, 0]], [256, 256]);
        h_flat.set_tile(&layer, [0, 0], |[x, y]| {
            if (12..52).contains(&x) && (12..52).contains(&y) {
                let red = if x < 32 { 0.9 } else { 0.1 };
                Cell { state: [1.3, red, 0.2, 0.1], pops: [1.3 / 6.; 4], deposit: [0., 0., 0., 1.8], word: u32::MAX }
            } else {
                Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.; 4], word: 0 }
            }
        });
        let brush = layer_core::default_brush(DefaultBrushPreset::WatercolorWash);
        let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
        let mut d0 = crate::tests::test_dab([80.0, 128.0], [0.1, 0.2, 0.8, 1.0], 0.54);
        d0.radii = [32.0, 32.0];
        d0.contact = [0.85, 0.0, 0.0, 0.0];
        d0.previous_contact = [1.0 / 240.0, 0.85, 0.0, 0.0];
        let (mut rec, init, start_tip) = wet::StrokeRecord::open(&d0, &style, CellPitch::Fine);
        let mut gpu = Vec::new();
        for i in 0..8 {
            let mut di = d0;
            di.center = layer_core::Point { x: 80.0 + i as f32 * 10.0, y: 128.0 };
            di.motion = if i == 0 { [0.0, 0.0] } else { [10.0, 0.0] };
            gpu.push(rec.advance(&di, &style).unwrap().0);
        }
        h_flat.run_with_uploads(|encoder, uploads| {
            layer.open_brush(encoder, uploads, 0, &init, start_tip).unwrap();
            layer.inject_stroke(encoder, uploads, 0, &gpu, ridge_shear, ridge_shear).unwrap();
            layer.settle_brushes(encoder, 1).unwrap();
        });
        (h_flat.totals(&layer, &[[0, 0]]), h_flat.tile_rgba(&layer, 0, [0, 0]))
    };
    let (tot_off, cells_off) = run_a7(false);
    let (tot_on, cells_on) = run_a7(true);
    let max_pigment_change = cells_off.iter().zip(&cells_on).map(|(a, b)| (a[1] - b[1]).abs()).fold(0f32, f32::max);
    assert!(max_pigment_change > 0.02, "the ridge and its hair tracks should move pigment by more than 0.02, got {max_pigment_change}");
    for c in 1..4 {
        assert!((tot_on[c] - tot_off[c]).abs() / tot_off[c].max(1.0) < 2e-3, "A7 must conserve pigment ch {c}: {} vs {}", tot_off[c], tot_on[c]);
    }
}

#[test]
fn stirring_a_512px_wet_ring_keeps_the_interior_dry() {
    let h = Harness::new(true);
    let extent = [1536, 1536];
    let tiles: Vec<[u32; 2]> = (0..6).flat_map(|y| (0..6).map(move |x| [x, y])).collect();
    let mut layer = h.layer_in(&tiles, extent);
    let cx = 192.0f32;
    let cy = 192.0f32;
    let ring_r = 128.0f32;
    let band_hw = 56.0f32;
    for &tile in &tiles {
        h.set_tile(&layer, tile, |[x, y]| {
            let d = ((x as f32 - cx).hypot(y as f32 - cy) - ring_r).abs();
            if d <= band_hw {
                let t = 1.0 - (d / band_hw).powi(2);
                let w = 1.15 + 0.55 * t;
                let pig = 0.75 * t.powf(0.4);
                Cell { state: [w, pig, 0.2 * pig, 0.1 * pig], pops: [w / 6.0; 4], deposit: [0., 0., 0., w], word: u32::MAX }
            } else {
                Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.; 4], word: 0 }
            }
        });
    }
    let samples = 128usize;
    for step_i in 0..16u64 {
        let mut tick_forces = Vec::new();
        for sub in 0..4usize {
            let k = step_i as usize * 4 + sub;
            let theta = (k as f32 / samples as f32) * std::f32::consts::TAU;
            let pos = [cx + ring_r * theta.cos(), cy + ring_r * theta.sin()];
            let speed = 2.2f32;
            let vel = [-speed * theta.sin(), speed * theta.cos()];
            tick_forces.push(CoarseForce::from_velocity(pos, 64.0, vel, 1.0));
        }
        layer.push_coarse_forces(&tick_forces);
        h.steps(&mut layer, (step_i + 1)..(step_i + 2), Look::default());
    }
    h.steps(&mut layer, 17..80, Look::default());
    let mut interior_max_w = 0.0f32;
    let mut interior_max_pig = 0.0f32;
    let mut ring_min_w = f32::INFINITY;
    let mut ring_min_pig = f32::INFINITY;
    for &tile in &tiles {
        let cells = h.tile_rgba(&layer, 0, tile);
        let deps = h.tile_rgba(&layer, 2, tile);
        for ly in 0..64u32 {
            for lx in 0..64u32 {
                let gx = tile[0] * 64 + lx;
                let gy = tile[1] * 64 + ly;
                let c = cells[(ly * 64 + lx) as usize];
                let d = deps[(ly * 64 + lx) as usize];
                assert!(c.iter().all(|v| v.is_finite() && *v >= 0.0), "non-finite or negative cell at ({gx},{gy}): {c:?}");
                let pig = c[1] + d[0];
                let dist = (gx as f32 - cx).hypot(gy as f32 - cy);
                if dist <= 32.0 {
                    interior_max_w = interior_max_w.max(c[0]);
                    interior_max_pig = interior_max_pig.max(pig);
                } else if (dist - ring_r).abs() <= 8.0 {
                    ring_min_w = ring_min_w.min(c[0]);
                    ring_min_pig = ring_min_pig.min(pig);
                }
            }
        }
    }
    assert_eq!(interior_max_w, 0.0, "512 px ring interior must stay dry: max_w={interior_max_w}");
    assert_eq!(interior_max_pig, 0.0, "512 px ring interior must stay pigment-free: max_pig={interior_max_pig}");
    assert!(ring_min_w > 0.5, "512 px ring must not suffer water puncture: ring_min_w={ring_min_w}");
    assert!(ring_min_pig > 0.3, "512 px ring must not suffer pigment puncture: ring_min_pig={ring_min_pig}");

    let out_interior = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
    let out_ring = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
    h.run_with_uploads(|encoder, uploads| {
        layer.bake(encoder, uploads, [3, 3], None, &out_interior.create_view(&Default::default()), false).unwrap();
        layer.bake(encoder, uploads, [4, 3], None, &out_ring.create_view(&Default::default()), false).unwrap();
    });
    let px_interior = float_pixels(&h.r, &out_interior);
    let mut center_max_alpha = 0.0f32;
    for y in 0..64usize {
        for x in 0..64usize {
            center_max_alpha = center_max_alpha.max(px_interior[y * 256 + x][3]);
        }
    }
    assert_eq!(center_max_alpha, 0.0, "baked interior pixels must remain clear: {center_max_alpha}");
    let px_ring = float_pixels(&h.r, &out_ring);
    let mut ring_min_alpha = f32::INFINITY;
    let mut ring_max_r_over_white = 0.0f32;
    for y in 0..32usize {
        for x in 220..256usize {
            let p = px_ring[y * 256 + x];
            let a = p[3];
            let r_over_white = p[0] + (1.0 - a);
            ring_min_alpha = ring_min_alpha.min(a);
            ring_max_r_over_white = ring_max_r_over_white.max(r_over_white);
        }
    }
    assert!(ring_min_alpha > 0.4, "baked ring band must remain opaque without white-shard holes: {ring_min_alpha}");
    assert!(ring_max_r_over_white < 0.72, "baked ring band must not turn white: {ring_max_r_over_white}");
}

fn read_brush_record(h: &Harness, layer: &WetLayer, slot: u32) -> [f32; BRUSH_RECORD_STRIDE as usize / 4] {
    let buf = h.r.device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: BRUSH_RECORD_STRIDE,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    h.run(|encoder| encoder.copy_buffer_to_buffer(layer.brush_record_buffer(), u64::from(slot) * BRUSH_RECORD_STRIDE, &buf, 0, BRUSH_RECORD_STRIDE));
    let bytes = h.mapped(&buf);
    std::array::from_fn(|i| f32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap()))
}

fn sum_paper_water_and_pigment(h: &Harness, layer: &WetLayer, tiles: &[[u32; 2]]) -> (f64, [f64; 3]) {
    let mut w = 0.0f64;
    let mut p = [0.0f64; 3];
    for &tile in tiles {
        let st = h.tile_rgba(layer, 0, tile);
        let dp = h.tile_rgba(layer, 2, tile);
        for (s, d) in st.iter().zip(&dp) {
            w += f64::from(s[0]);
            for c in 0..3 {
                p[c] += f64::from(s[c + 1]) + f64::from(d[c]);
            }
        }
    }
    (w, p)
}

#[test]
fn water_and_pigment_ledger_conserves_brush_plus_paper_and_caps_pickup_and_tip() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    use layer_render::DabStyle;

    let h = Harness::new(true);
    let tiles = [[0, 0]];
    let mut brush = layer_core::default_brush(DefaultBrushPreset::WatercolorWash);
    brush.diameter = 64.0;
    brush.transport.as_mut().unwrap().capacity = 0.01;
    brush.transport.as_mut().unwrap().water_load = 1.0;
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let abs = {
        let [r, g, b, alpha] = [0.15f32, 0.45, 0.85, 1.0];
        let load = alpha * style.opacity * style.wet_mix.amount_of_paint * style.wet_mix.density * (1.0 - style.wet_mix.dilution);
        [r, g, b].map(|c| -c.clamp((-5f32).exp(), 1.0).ln() * load)
    };
    let mut layer = h.layer_in(&tiles, [256, 256]);
    let mut first = crate::tests::test_dab([128.0, 128.0], [0.15, 0.45, 0.85, 1.0], 0.54);
    first.radii = [32.0, 32.0];
    first.contact = [1.0, 0.0, 0.0, 0.0];
    first.previous_contact = [1.0 / 240.0, 1.0, 0.0, 0.0];
    let (mut rec, init, tip) = super::wet::StrokeRecord::open(&first, &style, CellPitch::Fine);
    let wb0 = f64::from(init.wp[0]);
    let pig0: [f64; 3] = std::array::from_fn(|c| f64::from(init.stock[c] + init.tip_stock[c]) * f64::from(abs[c]));
    let mut gpu_dabs = Vec::new();
    for _ in 0..8 {
        if let Some((gd, _)) = rec.advance(&first, &style) {
            gpu_dabs.push(gd);
        }
    }
    h.run_with_uploads(|encoder, uploads| {
        layer.open_brush(encoder, uploads, 0, &init, tip).unwrap();
        layer.inject_stroke(encoder, uploads, 0, &gpu_dabs, false, false).unwrap();
    });
    let br1 = read_brush_record(&h, &layer, 0);
    let (paper_w1, paper_p1) = sum_paper_water_and_pigment(&h, &layer, &tiles);
    let wb1 = f64::from(br1[0]);
    assert!(paper_w1 <= wb0 + 1e-2, "paper water {paper_w1} must not exceed opening brush water {wb0}");
    assert!((wb1 + paper_w1 - wb0).abs() < 2e-2, "water must be conserved: before={wb0}, after={}", wb1 + paper_w1);
    for c in 0..3 {
        let brush_p1 = f64::from(br1[44 + c] + br1[48 + c]) * f64::from(abs[c]) + f64::from(br1[1 + c] + br1[4 + c]);
        assert!(
            (brush_p1 + paper_p1[c] - pig0[c]).abs() < 2e-2,
            "pigment ch {c} must be conserved: before={}, after={}",
            pig0[c],
            brush_p1 + paper_p1[c],
        );
    }

    let mut pickup_layer = h.layer_in(&tiles, [256, 256]);
    h.set_tile(&pickup_layer, [0, 0], |_| Cell {
        state: [4.0, 0.8, 0.4, 0.2], pops: [4.0 / 6.0; 4], deposit: [0.2, 0.1, 0.05, 2.0], word: u32::MAX,
    });
    let (pw0, pp0) = sum_paper_water_and_pigment(&h, &pickup_layer, &tiles);
    let mut full_brush = layer_core::default_brush(DefaultBrushPreset::WatercolorWash);
    full_brush.diameter = 64.0;
    full_brush.transport.as_mut().unwrap().capacity = 0.01;
    full_brush.transport.as_mut().unwrap().water_load = 1.04;
    let full_style = DabStyle::for_brush(&full_brush, StrokeTool::Brush);
    let (mut p_rec, p_init, p_tip) = super::wet::StrokeRecord::open(&first, &full_style, CellPitch::Fine);
    let p_cap = f64::from(p_init.tip_cap[3]);
    let p_wb0 = f64::from(p_init.wp[0]);
    let p_abs = {
        let [r, g, b, alpha] = first.color_rgba_linear;
        let load = alpha * full_style.opacity * full_style.wet_mix.amount_of_paint * full_style.wet_mix.density * (1.0 - full_style.wet_mix.dilution);
        [r, g, b].map(|c| -c.clamp((-5f32).exp(), 1.0).ln() * load)
    };
    let p_pig0: [f64; 3] = std::array::from_fn(|c| f64::from(p_init.stock[c] + p_init.tip_stock[c]) * f64::from(p_abs[c]));
    let mut lift_dabs = Vec::new();
    for _ in 0..8 {
        if let Some((gd, _)) = p_rec.advance(&first, &full_style) {
            lift_dabs.push(gd);
        }
    }
    h.run_with_uploads(|encoder, uploads| {
        pickup_layer.open_brush(encoder, uploads, 0, &p_init, p_tip).unwrap();
        pickup_layer.inject_stroke(encoder, uploads, 0, &lift_dabs, false, false).unwrap();
    });
    let p_br1 = read_brush_record(&h, &pickup_layer, 0);
    let (pw1, pp1) = sum_paper_water_and_pigment(&h, &pickup_layer, &tiles);
    let p_wb1 = f64::from(p_br1[0]);
    assert!(p_wb1 <= 1.05 * p_cap + 1e-3, "pickup must respect receiver room: wb1={p_wb1}, max={}", 1.05 * p_cap);
    assert!((p_wb1 + pw1 - (p_wb0 + pw0)).abs() < 2e-2, "pickup water must be conserved: {} vs {}", p_wb0 + pw0, p_wb1 + pw1);
    for c in 0..3 {
        let bp1 = f64::from(p_br1[44 + c] + p_br1[48 + c]) * f64::from(p_abs[c]) + f64::from(p_br1[1 + c] + p_br1[4 + c]);
        assert!((bp1 + pp1[c] - (p_pig0[c] + pp0[c])).abs() < 2e-2, "pickup pigment ch {c} must be conserved: {} vs {}", p_pig0[c] + pp0[c], bp1 + pp1[c]);
    }

    let mut tip_layer = h.layer_in(&tiles, [256, 256]);
    h.set_tile(&tip_layer, [0, 0], |_| Cell {
        state: [2.0, 0.0, 0.0, 0.0], pops: [2.0 / 6.0; 4], deposit: [0.0, 0.0, 0.0, 2.0], word: u32::MAX,
    });
    let mut tip_init = init;
    tip_init.stock = [0.0; 4];
    tip_init.tip_stock = [1.5, 1.5, 1.5, 0.0];
    let tip_pig0: [f64; 3] = std::array::from_fn(|c| f64::from(tip_init.tip_stock[c]) * f64::from(abs[c]));
    h.run_with_uploads(|encoder, uploads| {
        tip_layer.open_brush(encoder, uploads, 0, &tip_init, tip).unwrap();
        tip_layer.inject_stroke(encoder, uploads, 0, &gpu_dabs, false, false).unwrap();
    });
    let t_br1 = read_brush_record(&h, &tip_layer, 0);
    let (_, tp1) = sum_paper_water_and_pigment(&h, &tip_layer, &tiles);
    for c in 0..3 {
        let bp1 = f64::from(t_br1[44 + c] + t_br1[48 + c]) * f64::from(abs[c]) + f64::from(t_br1[1 + c] + t_br1[4 + c]);
        assert!(
            (bp1 + tp1[c] - tip_pig0[c]).abs() < 2e-2,
            "tip shared donor limit must conserve ch {c}: before={}, after={} (paper={}, brush={})",
            tip_pig0[c],
            bp1 + tp1[c],
            tp1[c],
            bp1,
        );
    }

    let mut tiny_layer = h.layer_in(&tiles, [256, 256]);
    let mut tiny_dab = crate::tests::test_dab([130.0, 130.0], [0.15, 0.45, 0.85, 1.0], 0.0005);
    tiny_dab.radii = [8.0, 8.0];
    tiny_dab.contact = [0.5, 0.0, 0.0, 0.0];
    tiny_dab.previous_contact = [1.0 / 240.0, 0.5, 0.0, 0.0];
    let mut tiny_brush = layer_core::default_brush(DefaultBrushPreset::WatercolorWash);
    tiny_brush.diameter = 16.0;
    let tiny_style = DabStyle::for_brush(&tiny_brush, StrokeTool::Brush);
    let (mut t_rec, tiny_init, tiny_tip) = super::wet::StrokeRecord::open(&tiny_dab, &tiny_style, CellPitch::Fine);
    let tiny_wb0 = f64::from(tiny_init.wp[0]);
    let (tiny_gd, _) = t_rec.advance(&tiny_dab, &tiny_style).unwrap();
    h.run_with_uploads(|encoder, uploads| {
        tiny_layer.open_brush(encoder, uploads, 0, &tiny_init, tiny_tip).unwrap();
        tiny_layer.inject_stroke(encoder, uploads, 0, &[tiny_gd], false, false).unwrap();
    });
    let tiny_br1 = read_brush_record(&h, &tiny_layer, 0);
    let (tiny_pw1, _) = sum_paper_water_and_pigment(&h, &tiny_layer, &tiles);
    let tiny_debit = tiny_wb0 - f64::from(tiny_br1[0]);
    assert!(tiny_pw1 > 1e-4 && tiny_pw1 < 0.05, "expected tiny water deposit, got {tiny_pw1}");
    assert!(tiny_debit > 0.0 && (tiny_debit - tiny_pw1).abs() < 1e-4, "tiny negative Q48.16 debit must preserve sign and magnitude: debit={tiny_debit}, paper={tiny_pw1}");
}

#[test]
fn settling_a_nearly_empty_brush_stops_at_equal_concentrations() {
    let h = Harness::new(false);
    let mut layer = h.layer(&[[0, 0]]);
    let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::WatercolorWash);
    brush.transport.as_mut().unwrap().water_load = 2.;
    let style = layer_render::DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
    let contact = crate::tests::test_dab([128.; 2], [0.25; 4], 0.54);
    let (_, mut init, tip) = wet::StrokeRecord::open(&contact, &style, CellPitch::Fine);
    assert_eq!(init.wp[0], 1.05 * init.tip_cap[3]);
    let tip_water = 3. * init.phys[0].powi(2);
    init.wp = [tip_water / 10., 10., 0., 0.];
    init.tip_cap[1] = 5.;
    h.run_with_uploads(|enc, uploads| {
        layer.open_brush(enc, uploads, 0, &init, tip).unwrap();
        layer.dispatch(enc, Entry::SettleBrush, &[layer.brush_record.as_entire_binding(),
            layer.dab_meta([1, 0, 0, 0]).unwrap().as_entire_binding()], [1; 3]);
    });
    let after = read_brush_record(&h, &layer, 0);
    for (c, total) in [10., 5., 0.].into_iter().enumerate() {
        assert!((after[1+c] + after[4+c] - total).abs() < 1e-5);
        assert!((after[1+c] / init.wp[0] - after[4+c] / tip_water).abs() < 1e-6);
    }
}

#[test]
fn a_spent_belly_source_leaves_other_colours_available_before_settlement() {
    let h = Harness::new(false);
    let tiles = [[0, 0]];
    let mut layer = h.layer_in(&tiles, [256; 2]);
    let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::WatercolorWash);
    let style = layer_render::DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
    let mut contact = crate::tests::test_dab([128.; 2], [0.25; 4], 0.54);
    contact.radii = [32.; 2];
    contact.contact[0] = 1.;
    let (mut record, mut init, tip) = wet::StrokeRecord::open(&contact, &style, CellPitch::Fine);
    let d = record.advance(&contact, &style).unwrap().0;
    init.wp[1] = 1e-6;
    init.tip_stock = [0.; 4];
    h.run_with_uploads(|enc, uploads| {
        layer.open_brush(enc, uploads, 0, &init, tip).unwrap();
        uploads.write_at(enc, &layer.brush_record, 4, &0f32.to_le_bytes()).unwrap();
        uploads.write_at(enc, &layer.brush_record, 45 * 4, &0f32.to_le_bytes()).unwrap();
        layer.inject_stroke(enc, uploads, 0, &[d], false, false).unwrap();
        layer.inject_stroke(enc, uploads, 0, &[d], false, false).unwrap();
    });
    let (_, rgb) = sum_paper_water_and_pigment(&h, &layer, &tiles);
    assert!(rgb[0] > 0.1 && rgb[1] == 0. && (rgb[0] - rgb[2]).abs() < 1e-6, "{rgb:?}");
}

#[test]
fn signed_brush_totals_preserve_tip_stock_and_round_once_when_committed() {
    let h = Harness::new(false);
    let mut layer = h.layer(&[[0, 0]]);
    let (mut init, tip, _) = simple_brush_and_dabs(&[wash([128.; 2], 32.)]).unwrap();
    init.wp = [10368., 0., 0., 0.];
    init.stock = [10368., 10368., 10368., 0.];
    init.tip_stock = [192., 192., 192., 0.];
    init.tip_cap = [0., 0., 0., 10368.];

    let debit = |mid, high| [0, 0, 0, mid, high, u32::MAX, u32::MAX, u32::MAX, u32::MAX, u32::MAX];
    let mut totals = [[0u32; 10]; 13];
    totals[0] = debit(0, 4_217_589_482);
    totals[4..7].fill(debit(2_147_483_648, 4_193_559_668));
    totals[7..9].fill(debit(1_383_399_424, 4_294_965_951));
    totals[1][2..5].copy_from_slice(&[1 << 10, 1 << 29, 1 << 21]);
    totals[2][3..5].copy_from_slice(&[1 << 29, 1 << 21]);
    let bytes: Vec<_> = totals.iter().flatten().flat_map(|word| word.to_le_bytes()).collect();
    h.run_with_uploads(|enc, uploads| {
        layer.open_brush(enc, uploads, 0, &init, tip).unwrap();
        uploads.write_at(enc, &layer.brush_delta, 0, &bytes).unwrap();
        layer.dispatch(enc, Entry::DabCommitBrush, &[
            layer.brush_record.as_entire_binding(), layer.brush_delta.as_entire_binding(),
            layer.dab_meta([0; 4]).unwrap().as_entire_binding(),
        ], [1; 3]);
    });
    let record = read_brush_record(&h, &layer, 0);
    assert_eq!(record[0], 10368. - 36.896618_f32);
    assert_eq!(record[44..47], [10368. - 48.354923_f32; 3]);
    assert_eq!(record[48..51], [192. - 0.0006411924_f32, 192. - 0.0006411924_f32, 192.]);
    assert_eq!(record[1].to_bits(), 1f32.to_bits() + 1);
    assert_eq!(record[2], 1.);
}

#[test]
fn trace_pickup_preserves_each_clean_colour_across_injects_before_a_tick() {
    let h = Harness::new(false);
    let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::WatercolorWash);
    let style = layer_render::DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
    let mut contact = crate::tests::test_dab([128.; 2], [0.25; 4], 0.54);
    contact.radii = [32.; 2];
    contact.contact[0] = 1.;
    contact.previous_contact[0] = 1. / 240.;
    let (mut record, mut init, tip) = wet::StrokeRecord::open(&contact, &style, CellPitch::Fine);
    let dab = record.advance(&contact, &style).unwrap().0;
    init.stock = [0.; 4];
    init.tip_stock = [1., 1., 1., 0.];
    init.tip_cap[1] = 1e-6;
    let tiles = [[0, 0]];
    let mut layer = h.layer_in(&tiles, [256; 2]);
    h.set_tile(&layer, [0, 0], |_| prewet(2., 0.));
    h.run_with_uploads(|enc, uploads| layer.open_brush(enc, uploads, 0, &init, tip).unwrap());
    for _ in 0..2 {
        h.run_with_uploads(|enc, uploads| layer.inject_stroke(enc, uploads, 0, &[dab], false, false).unwrap());
        let (_, paper) = sum_paper_water_and_pigment(&h, &layer, &tiles);
        let stock = read_brush_record(&h, &layer, 0);
        assert!(paper[0] > 1e-4 && (paper[1] - paper[0]).abs() < 2e-6, "{paper:?}");
        for c in 0..3 {
            let total = paper[c] + f64::from(stock[1+c] + stock[4+c])
                + f64::from((stock[44+c] + stock[48+c]) * dab.absorbance[c]);
            assert!((total - f64::from(dab.absorbance[c] + init.tip_cap[c])).abs() < 2e-6, "{c}: {total}");
        }
    }
}

#[test]
fn blue_crossing_wet_red_in_short_brush_intervals_keeps_its_colour_and_load() {
    let h = Harness::new(false);
    let tiles: Vec<_> = (0..3).flat_map(|y| (0..7).map(move |x| [x, y])).collect();
    let mut layer = h.layer_in(&tiles, [1792, 768]);
    for &tile in &tiles {
        h.set_tile(&layer, tile, |[x, _]| if (90..113).contains(&x) {
            Cell { state: [2., 0., 4., 4.], ..prewet(2., 0.) }
        } else { prewet(0., 0.) });
    }
    let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::WatercolorWash);
    brush.diameter = 512.;
    let style = layer_render::DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
    let contact = |i: usize| {
        let mut d = crate::tests::test_dab([128. + 22. * i as f32, 384.], [0., 0., 1., 1.], brush.flow);
        d.radii = [256.; 2];
        d.motion = [if i == 0 { 0. } else { 22. }, 0.];
        d.contact[0] = 0.6;
        d.previous_contact = [1. / 240., 0.6, std::f32::consts::PI * 1.5, 0.34];
        d
    };
    let (mut record, init, tip) = wet::StrokeRecord::open(&contact(0), &style, CellPitch::Fine);
    let dabs: Vec<_> = (0..64).map(|i| record.advance(&contact(i), &style).unwrap().0).collect();
    let inventory = |layer: &WetLayer| {
        let brush = read_brush_record(&h, layer, 0);
        let (water, pigment) = sum_paper_water_and_pigment(&h, layer, &tiles);
        std::array::from_fn::<_, 4, _>(|channel| if channel == 3 { water + f64::from(brush[0]) } else {
            pigment[channel] + f64::from(brush[1 + channel]) + f64::from(brush[4 + channel])
                + (f64::from(brush[44 + channel]) + f64::from(brush[48 + channel])) * f64::from(dabs[0].absorbance[channel])
        })
    };
    h.run_with_uploads(|e, u| layer.open_brush(e, u, 0, &init, tip).unwrap());
    let opening = inventory(&layer);
    for interval in dabs.chunks(4) {
        h.run_with_uploads(|e, u| {
            layer.refresh_brush_opening(e, 1).unwrap();
            layer.inject_stroke(e, u, 0, interval, true, true).unwrap();
        });
    }
    for (before, after) in opening.into_iter().zip(inventory(&layer)) {
        assert!((after - before).abs() < 2e-6 * before.max(1.), "{before} → {after}");
    }
    let out = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
    let view = out.create_view(&Default::default());
    let mut tail = Vec::new();
    for x in 3..6 {
        h.run_with_uploads(|e, u| layer.bake(e, u, [x, 1], None, &view, false).unwrap());
        let pixels = float_pixels(&h.r, &out);
        for col in (32..224).step_by(32) {
            let code = |c: usize| {
                let mut values: Vec<_> = (124..133).flat_map(|row| (col-4..=col+4).map(move |col| row*256+col))
                    .map(|i| layer_core::color::srgb_encode(pixels[i][c] + 1. - pixels[i][3])).collect();
                values.sort_unstable_by(f32::total_cmp);
                (255. * values[values.len()/2]).round() as i32
            };
            tail.push([code(0), code(1), code(2)]);
        }
    }
    assert!(tail.iter().all(|&[r, g, b]| b > g + 10 && g - r < 20), "{tail:?}");
    for (i, &[r, g, _]) in tail.iter().enumerate() {
        for &[next_r, next_g, _] in tail.iter().skip(i + 1).take(6) {
            assert!((next_g - next_r) - (g - r) < 20, "{tail:?}");
        }
    }
}

#[test]
fn per_dab_colour_and_opacity_mappings_with_separate_paper_pickup() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    use layer_render::DabStyle;

    let h = Harness::new(true);
    let tiles = [[0, 0], [1, 0]];
    let mut layer = h.layer_in(&tiles, [512, 256]);
    let mut brush = layer_core::default_brush(DefaultBrushPreset::WatercolorWash);
    brush.diameter = 48.0;
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);

    let make = |x: f32, color: [f32; 4]| {
        let mut d = crate::tests::test_dab([x, 128.0], color, 0.54);
        d.radii = [24.0, 24.0];
        d.contact = [1.0, 0.0, 0.0, 0.0];
        d.previous_contact = [1.0 / 240.0, 1.0, 0.0, 0.0];
        d
    };
    let d_red = make(64.0, [0.95, 0.04, 0.04, 1.0]);
    let d_blue = make(192.0, [0.04, 0.04, 0.95, 1.0]);
    let d_blue_low_alpha = make(384.0, [0.04, 0.04, 0.95, 0.25]);
    let (mut rec, init, tip) = super::wet::StrokeRecord::open(&d_red, &style, CellPitch::Fine);
    let g_red = rec.advance(&d_red, &style).unwrap().0;
    let g_blue = rec.advance(&d_blue, &style).unwrap().0;
    let g_low = rec.advance(&d_blue_low_alpha, &style).unwrap().0;
    h.run_with_uploads(|encoder, uploads| {
        layer.open_brush(encoder, uploads, 0, &init, tip).unwrap();
        layer.inject_stroke(encoder, uploads, 0, &[g_red], false, false).unwrap();
        layer.inject_stroke(encoder, uploads, 0, &[g_blue], false, false).unwrap();
        layer.inject_stroke(encoder, uploads, 0, &[g_low], false, false).unwrap();
    });
    let st0 = h.tile_rgba(&layer, 0, [0, 0]);
    let st1 = h.tile_rgba(&layer, 0, [1, 0]);
    let at0 = |gx: usize, gy: usize| st0[gy * 64 + gx];
    let at1 = |lx: usize, gy: usize| st1[gy * 64 + lx];
    let red_cell = at0(16, 32);
    let blue_cell = at0(48, 32);
    let low_cell = at1(32, 32);
    assert!(red_cell[3] > 5.0 * red_cell[1], "patch A must deposit red (high B abs, low R abs): {red_cell:?}");
    assert!(blue_cell[1] > 5.0 * blue_cell[3], "patch B in same stroke must deposit blue (high R abs, low B abs): {blue_cell:?}");
    assert!(low_cell[1] > 0.05 && low_cell[1] < 0.45 * blue_cell[1], "opacity mapping must scale clean pigment: low={low_cell:?}, full={blue_cell:?}");

    let mut pick_layer = h.layer_in(&tiles, [512, 256]);
    h.set_tile(&pick_layer, [0, 0], |[x, _]| {
        if x < 32 {
            Cell { state: [2.2, 0.0, 0.0, 4.0], pops: [2.2 / 6.0; 4], deposit: [0.0, 0.0, 0.0, 2.0], word: u32::MAX }
        } else {
            Cell { state: [0.0; 4], pops: [0.0; 4], deposit: [0.0; 4], word: 0 }
        }
    });
    let d_p1 = make(64.0, [0.95, 0.04, 0.95, 1.0]);
    let d_p2 = make(384.0, [0.04, 0.95, 0.95, 1.0]);
    let (mut p_rec, p_init, p_tip) = super::wet::StrokeRecord::open(&d_p1, &style, CellPitch::Fine);
    let mut pick_dabs = Vec::new();
    for _ in 0..4 {
        pick_dabs.push(p_rec.advance(&d_p1, &style).unwrap().0);
    }
    let gp2 = p_rec.advance(&d_p2, &style).unwrap().0;
    h.run_with_uploads(|encoder, uploads| {
        pick_layer.open_brush(encoder, uploads, 0, &p_init, p_tip).unwrap();
        pick_layer.inject_stroke(encoder, uploads, 0, &pick_dabs, false, false).unwrap();
        pick_layer.settle_brushes(encoder, 1).unwrap();
        pick_layer.inject_stroke(encoder, uploads, 0, &[gp2], false, false).unwrap();
    });
    let dst = h.tile_rgba(&pick_layer, 0, [1, 0])[32 * 64 + 32];
    assert!(dst[1] > 0.2 && dst[3] > 0.008 && dst[3] > 1.5 * dst[2], "clean patch 2 must carry both new dab colour (ch 0) and picked-up paper pigment (ch 2): {dst:?}");
}

#[test]
fn hair_shear_follows_open_faces_across_closed_selection() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    use layer_render::DabStyle;

    let h = Harness::new(true);
    let mut brush = layer_core::default_brush(DefaultBrushPreset::ClearWater);
    brush.diameter = 128.0;
    brush.contact.as_mut().unwrap().ridge = 0.0;
    brush.contact.as_mut().unwrap().hair_drag = 3.0;
    brush.transport.as_mut().unwrap().water_load = 0.;
    brush.transport.as_mut().unwrap().pull_scale = 0.;
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let mut d0 = crate::tests::test_dab([148.0, 128.0], [1.0, 1.0, 1.0, 0.0], 0.54);
    d0.radii = [64.0, 64.0];
    d0.contact = [1.0, 0.0, 0.0, 0.0];
    d0.previous_contact = [1.0 / 240.0, 1.0, 0.0, 0.0];
    let (mut rec, init, tip) = super::wet::StrokeRecord::open(&d0, &style, CellPitch::Fine);
    let gpu_dabs: Vec<_> = (0..8).filter_map(|i| {
        let mut d = d0;
        d.center.x = 160.0 - i as f32 * 8.0;
        d.motion = [-8.0, 0.0];
        rec.advance(&d, &style).map(|(gd, _)| gd)
    }).collect();

    for closed in [true, false] {
        let mut layer = h.layer_in(&[[0, 0]], [256, 256]);
        let header = [0u32, 0, 256, 256, 0, 2, 0, 0];
        let mut mask = vec![255u8; 256 * 256];
        if closed {
            for row in mask.chunks_mut(256) { row[132..136].fill(0); }
        }
        let bytes: Vec<u8> = header.into_iter().flat_map(u32::to_le_bytes).chain(mask).collect();
        let selection = h.r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None, contents: &bytes, usage: wgpu::BufferUsages::STORAGE,
        });
        layer.select(Some(&selection));
        h.set_tile(&layer, [0, 0], |[x, _]| {
            if x == 33 && closed { Cell { word: 0, ..prewet(0., 0.) } }
            else if x == 33 { prewet(0.65, 0.) }
            else { Cell { state: [0.65, if x >= 34 { 1. } else { 0. }, 0., 0.],
                deposit: [0., 0., 0., 0.65], ..prewet(0.65, 0.) } }
        });
        h.run_with_uploads(|encoder, uploads| {
            layer.open_brush(encoder, uploads, 0, &init, tip).unwrap();
            layer.inject_stroke(encoder, uploads, 0, &gpu_dabs, false, true).unwrap();
        });
        let st = h.tile_rgba(&layer, 0, [0, 0]);
        let br = read_brush_record(&h, &layer, 0);
        let left = st.as_chunks::<64>().0.iter().flat_map(|row| &row[..33]).map(|s| s[1]).fold(0., f32::max);
        let wall = st.as_chunks::<64>().0.iter().map(|row| row[33][1]).fold(0., f32::max);
        let total = st.iter().map(|s| f64::from(s[1])).sum::<f64>();
        if closed {
            assert_eq!(left, 0., "hair shear must not pull red across the closed selection: {left}");
            assert_eq!(wall, 0., "unadmitted wall must remain clear");
        } else {
            assert!(wall > 0.001, "admitted face must transport pigment: {wall}");
        }
        assert_eq!(br[1] + br[4], 0., "no pigment exchange with the brush");
        assert!((total - 30. * 64.).abs() < 0.2, "paper mass conserved: {total}");
    }
}

#[test]
fn shear_bounds_each_colour_correction_and_restores_a_vanished_channel() {
    let h = Harness::new(false);
    let layer = h.layer(&[[0, 0]]);
    let sums = h.r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None, contents: &[2f32, 1., 1., 0., 1., 2., 0., 0.].map(f32::to_le_bytes).concat(),
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
    });
    let result = h.r.device.create_buffer(&wgpu::BufferDescriptor {
        label: None, size: 16, mapped_at_creation: false,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
    });
    h.run(|encoder| {
        layer.dispatch(encoder, Entry::ShearScales, &[layer.dab_meta([0, 1, 0, 0]).unwrap().as_entire_binding(), sums.as_entire_binding()], [1; 3]);
        encoder.copy_buffer_to_buffer(&sums, 0, &result, 0, 16);
    });
    assert_eq!(h.mapped(&result), [1f32, 1.1, 0.9, -1.].map(f32::to_le_bytes).concat());
}

#[test]
fn a_ridge_moves_water_and_its_suspended_colour_together() {
    let h = Harness::new(true);
    let tile = [0, 0];
    let cells = [32 * 64 + 31, 32 * 64 + 32];
    let damp = cells.map(|i| i + 64);
    let (_, _, mut dabs) = simple_brush_and_dabs(&[wash([128.; 2], 32.)]).unwrap();
    dabs[0].move_dir = [0., -1.];
    let mut layer = h.layer_in(&[tile], [256; 2]);
    h.set_tile(&layer, tile, |[x, y]| {
        let water = match (x, y) {
            (31, 32) => 2.,
            (31, 33) => 0.8,
            (32, 32 | 33) => 1.5,
            _ => 0.,
        };
        Cell { state: [water, 0.4 * water, if x == 31 { water } else { 0. }, 0.],
            pops: [0.125 * water; 4], deposit: [0.3, 0.1, 0.2, 1.], word: u32::MAX }
    });
    let slot = layer.slot(tile).unwrap();
    let run = |layer: &mut WetLayer| h.run_with_uploads(|enc, uploads| {
        layer.prepare(enc, uploads).unwrap();
        layer.write_inject_list(enc, uploads, &[slot]).unwrap();
        layer.write_dab_packet(enc, uploads, &dabs, &[slot]).unwrap();
        let meta_offset = layer.write_contact_meta_words(enc, uploads, [0, 0.15f32.to_bits(), 0, 0]).unwrap();
        layer.displace_ridge_with(enc, meta_offset, None, None).unwrap();
    });
    let initial = h.tile_rgba(&layer, 0, tile);
    layer.set_test_disp_blocks(&h.r.queue, slot, 0, &[], 0);
    run(&mut layer);
    assert_eq!(h.tile_rgba(&layer, 0, tile), initial);
    let mut drive = vec![0u8; 64 * 64 * 4];
    for i in [cells[0], damp[0]] { drive[i * 4..i * 4 + 4].copy_from_slice(&1.0f32.to_le_bytes()); }
    let origin = wgpu::Origin3d { x: (slot % ATLAS_SLOTS) * SLOT_CELLS, y: (slot / ATLAS_SLOTS) * SLOT_CELLS, z: 0 };
    h.r.queue.write_texture(wgpu::TexelCopyTextureInfo { origin, ..layer.atlas.act_r32.texture.as_image_copy() }, &drive,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(64 * 4), rows_per_image: None }, SLOT_EXTENT);
    layer.set_test_disp_blocks(&h.r.queue, slot, 1u64 << ((4 << 3) | 3), &[[3, 4], [4, 4]], 0);
    run(&mut layer);
    let after = h.tile_rgba(&layer, 0, tile);
    let transferred = after[cells[1]][0] - initial[cells[1]][0];
    let code = h.link_codes(&layer, tile)[cells[0]] & 255;
    let capacity = 0.7 + 0.6 * code as f32 / 255.;
    assert!((transferred - 0.15 * (2. - capacity)).abs() < 1e-6);
    for i in damp { assert_eq!(after[i], initial[i], "water held by the paper must stay put"); }
    assert!((after[cells[1]][2] - transferred).abs() < 1e-6);
    for channel in 0..4 {
        let sum = |field: &[[f32; 4]]| cells.iter().map(|&i| field[i][channel]).sum::<f32>();
        assert!((sum(&after) - sum(&initial)).abs() < 1e-6);
    }
    let pops = h.tile_rgba(&layer, 1, tile);
    let deposit = h.tile_rgba(&layer, 2, tile);
    for i in cells {
        let wet = after[i];
        assert!(wet.iter().all(|&v| v >= 0.));
        assert!((wet[1] / wet[0] - 0.4).abs() < 1e-6);
        assert!(pops[i].iter().all(|&p| (p - 0.125 * wet[0]).abs() < 1e-6));
        assert_eq!(&deposit[i][..3], &[0.3, 0.1, 0.2]);
    }
}

#[test]
fn ridge_seam_conservation_and_shear_zero_after_sum() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    use layer_render::DabStyle;

    let h = Harness::new(true);
    let tiles = [[0, 0], [1, 0], [2, 0]];
    let mut layer = h.layer_in(&tiles, [768, 256]);
    for &tile in &tiles {
        h.set_tile(&layer, tile, |[x, _]| {
            let r = 0.8 + 0.002 * x as f32;
            Cell { state: [1.6, r, 0.5, 0.3], pops: [1.6 / 6.0; 4], deposit: [0.0, 0.0, 0.0, 1.6], word: u32::MAX }
        });
    }
    h.steps(&mut layer, 1..4, Look { drying: 0.0, rewet_lift: 0.0, pin: 0.7 });
    let (_, pig_before) = sum_paper_water_and_pigment(&h, &layer, &tiles);

    let mut brush = layer_core::default_brush(DefaultBrushPreset::ClearWater);
    brush.diameter = 64.0;
    brush.contact.as_mut().unwrap().ridge = 2.0;
    brush.contact.as_mut().unwrap().hair_drag = 0.0;
    brush.transport.as_mut().unwrap().water_load = 0.8;
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let mut d0 = crate::tests::test_dab([180.0, 128.0], [1.0, 1.0, 1.0, 0.0], 0.54);
    d0.radii = [32.0, 32.0];
    d0.contact = [1.0, 0.0, 0.0, 0.0];
    d0.previous_contact = [1.0 / 240.0, 1.0, 0.0, 0.0];
    let (mut rec, init, tip) = super::wet::StrokeRecord::open(&d0, &style, CellPitch::Fine);
    let mut gpu_dabs = Vec::new();
    for i in 0..4 {
        let mut d = d0;
        d.center.x = 180.0 + i as f32 * 4.0;
        d.motion = [4.0, 0.0];
        if let Some((mut gd, _)) = rec.advance(&d, &style) {
            gd.exchange_rate = 1e-6;
            gpu_dabs.push(gd);
        }
    }
    h.run_with_uploads(|encoder, uploads| {
        layer.open_brush(encoder, uploads, 0, &init, tip).unwrap();
        layer.inject_stroke(encoder, uploads, 0, &gpu_dabs, true, false).unwrap();
    });
    let st1 = h.tile_rgba(&layer, 0, [1, 0]);
    let st2 = h.tile_rgba(&layer, 0, [2, 0]);
    let col62 = st1[32 * 64 + 62][1];
    let col63 = st1[32 * 64 + 63][1];
    let col64 = st2[32 * 64][1];
    assert!(
        (col63 - col62).abs() < 0.01 && (col64 - col63).abs() < 0.01,
        "stale flux_a halo must not create vertical tile-seam drop: col62={col62}, col63={col63}, col64={col64}",
    );
    let (_, pig_after) = sum_paper_water_and_pigment(&h, &layer, &tiles);
    let r_br = read_brush_record(&h, &layer, 0);
    for c in 0..3 {
        let total_after = pig_after[c] + f64::from(r_br[1 + c] + r_br[4 + c]);
        assert!((total_after - pig_before[c]).abs() < 5e-2, "ridge must conserve pigment across untouched seam ch {c}: {} vs {total_after}", pig_before[c]);
    }

    let mut shear_layer = h.layer_in(&[[0, 0]], [256, 256]);
    h.set_tile(&shear_layer, [0, 0], |[x, y]| {
        let near = ((x as f32 - 32.0).hypot(y as f32 - 32.0)) <= 1.2;
        let red = if near { 1.0 } else { 0.0 };
        Cell { state: [1.4, red, 0.0, 0.0], pops: [1.4 / 6.0; 4], deposit: [0.0, 0.0, 0.0, 1.4], word: u32::MAX }
    });
    let (_, sb) = sum_paper_water_and_pigment(&h, &shear_layer, &[[0, 0]]);
    let mut sbrush = layer_core::default_brush(DefaultBrushPreset::ClearWater);
    sbrush.diameter = 128.0;
    sbrush.contact.as_mut().unwrap().ridge = 0.0;
    sbrush.contact.as_mut().unwrap().hair_drag = 8.0;
    sbrush.transport.as_mut().unwrap().water_load = 0.7;
    let sstyle = DabStyle::for_brush(&sbrush, StrokeTool::Brush);
    let mut sd0 = crate::tests::test_dab([128.0, 128.0], [1.0, 1.0, 1.0, 0.0], 0.54);
    sd0.radii = [64.0, 64.0];
    sd0.contact = [1.0, 0.0, 0.0, 0.0];
    sd0.previous_contact = [1.0 / 240.0, 1.0, 0.0, 0.0];
    let (mut srec, sinit, stip) = super::wet::StrokeRecord::open(&sd0, &sstyle, CellPitch::Fine);
    let mut sdabs = Vec::new();
    for i in 0..10 {
        let mut d = sd0;
        d.center.x = 100.0 + i as f32 * 8.0;
        d.motion = [8.0, 0.0];
        if let Some((mut gd, _)) = srec.advance(&d, &sstyle) {
            gd.exchange_rate = 1e-6;
            sdabs.push(gd);
        }
    }
    h.run_with_uploads(|encoder, uploads| {
        shear_layer.open_brush(encoder, uploads, 0, &sinit, stip).unwrap();
        shear_layer.inject_stroke(encoder, uploads, 0, &sdabs, false, true).unwrap();
    });
    let (_, sa) = sum_paper_water_and_pigment(&h, &shear_layer, &[[0, 0]]);
    let s_br = read_brush_record(&h, &shear_layer, 0);
    let sa_total = sa[0] + f64::from(s_br[1] + s_br[4]);
    assert!((sa_total - sb[0]).abs() < 5e-2, "shear with zero after-sum must preserve original red channel: before={}, after={sa_total}", sb[0]);
}

#[test]
fn a_bent_lift_positions_its_water_on_the_wet_part_of_the_contact_across_tiles() {
    let h = Harness::new(true);
    let tiles = [[1, 0], [0, 0]];
    let mut layer = h.layer_in(&tiles, [512, 256]);
    let initial = |x: u32, y: u32| if x < 67 || y >= 32 { 0.25 } else { 0.0 };
    for &tile in &tiles { h.set_tile(&layer, tile, |[x, y]| prewet(initial(x, y), 0.)); }
    let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Mop);
    let style = layer_render::DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
    let dab = crate::tests::test_dab([252., 128.], [0., 0., 1., 1.], brush.flow);
    let (_, mut init, tip) = wet::StrokeRecord::open(&dab, &style, CellPitch::Fine);
    init.tip_cap[3] = 100.;
    init.wp[0] = 90.;
    let bead = wet::LastPatch { centre: [63., 32.], axis: [1., 0.], width: 10., length: 18.,
        elong: 0., reach: 18., bend: [0.14, 0.], speed: 0., pressure: 1., absorbance: [0.; 3], pitch: CellPitch::Fine };
    h.run_with_uploads(|e, u| {
        layer.open_brush(e, u, 0, &init, tip).unwrap();
        layer.apply_bead(e, u, &bead, 1., 0).unwrap();
    });
    let (mut foot, mut moment, mut amount, mut actual_moment) = (0., 0., 0., 0.);
    let mut far = f64::NEG_INFINITY;
    for tile in tiles {
        for (i, state) in h.tile_rgba(&layer, 0, tile).iter().enumerate() {
            let x = tile[0] * SLOT_CELLS + i as u32 % SLOT_CELLS;
            let y = i as u32 / SLOT_CELLS;
            let along = f64::from(x) - 63.;
            let distance = (along / 18.).hypot((f64::from(y) - 32.) / 10.);
            let added = f64::from(state[0] - initial(x, y));
            if initial(x, y) == 0. || distance >= 1. { assert_eq!(added, 0.); continue; }
            let weight = (1. - distance).powf(0.4);
            foot += weight;
            moment += weight * along;
            far = far.max(along);
            amount += added;
            actual_moment += added * along;
        }
    }
    let base = moment / foot;
    let goal = base + 0.8 * (18.0_f64 * 0.14).min(far - base);
    assert!((amount - 8.25).abs() < 0.001, "released {amount}");
    assert!((actual_moment / amount - goal).abs() < 0.001, "centroid {}, expected {goal}", actual_moment / amount);
}

#[test]
fn seam_translation_invariance() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    use layer_render::DabStyle;

    let mut h = Harness::new(true);
    let extent = [1024, 512];
    let tiles = [[0, 0], [1, 0], [2, 0], [0, 1], [1, 1], [2, 1]];
    let mut brush = layer_core::default_brush(DefaultBrushPreset::WatercolorWash);
    brush.diameter = 96.0;
    brush.contact.as_mut().unwrap().edge_roughness = 0.0;
    brush.contact.as_mut().unwrap().fiber_strength = 0.0;
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);

    let run_shifted = |h: &mut Harness, x_shift_cells: i32, do_step: bool, do_bead: bool, ridge: bool, shear: bool| -> Vec<[f32; 4]> {
        let mut layer = h.layer_in(&tiles, extent);
        let shift_px = (x_shift_cells * CELL_PIXELS as i32) as f32;
        let mut raw = Vec::new();
        for i in 0..40 {
            let x = 180.0 + shift_px + i as f32 * 4.0;
            let y = 160.0;
            let mut d = crate::tests::test_dab([x, y], [0.05, 0.10, 0.45, 1.0], 0.54);
            d.radii = [48.0, 48.0];
            d.motion = [if i == 0 { 0.0 } else { 4.0 }, 0.0];
            d.contact = [0.85, 0.0, 0.0, 0.0];
            d.previous_contact = [1.0 / 60.0, 0.85, 0.0, 0.34];
            raw.push(d);
        }
        let (mut rec, init, tip) = super::wet::StrokeRecord::open(&raw[0], &style, CellPitch::Fine);
        let mut init_fixed = init;
        init_fixed.dyn_p[2] = 17.0;
        init_fixed.dyn_p[3] = 31.0;
        init_fixed.aux_p[0] = 43.0;
        init_fixed.tr_c03 = [-0.6, -0.2, 0.25, 0.65];
        init_fixed.tr_g03 = [0.8, 0.7, 0.9, 0.6];
        init_fixed.tr_p03 = [0.5, 1.5, 2.5, 3.5];
        init_fixed.tr_45_a = [-0.8, 0.85, 0.75, 0.85];
        init_fixed.tr_45_b = [4.5, 5.5, 1.0, 0.0];
        let mut gpu = Vec::new();
        for d in &raw {
            if let Some((gd, _)) = rec.advance(d, &style) {
                gpu.push(gd);
            }
        }
        h.run_with_uploads(|encoder, uploads| {
            layer.open_brush(encoder, uploads, 0, &init_fixed, tip).unwrap();
            for (fi, chunk) in gpu.chunks(4).enumerate() {
                if do_step && fi > 0 {
                    let fc: Vec<_> = chunk.iter().filter(|d| d.speed > 1e-4).map(|d| {
                        CoarseForce::from_velocity(d.centre, (d.rb * d.lp).sqrt(), [d.move_dir[0] * d.speed, d.move_dir[1] * d.speed], d.exposure)
                    }).collect();
                    layer.push_coarse_forces(&fc);
                    layer.step(encoder, uploads, Tick { grow: true }).unwrap();
                }
                layer.inject_stroke(encoder, uploads, 0, chunk, ridge, shear).unwrap();
            }
            if do_bead {
                let patch = wet::LastPatch { speed: 0., pressure: 1., ..rec.last_patch.unwrap() };
                layer.apply_bead(encoder, uploads, &patch, 1., 0).unwrap();
            }
        });
        let read_tile = |layer: &WetLayer, tile: [u32; 2]| -> Vec<[f32; 4]> {
            let slot = layer.slot(tile).unwrap();
            let [ox, oy] = slot_origin(slot, layer.pitch());
            let f = layer.fields();
            let s_all = float_pixels(&h.r, f[0]);
            let sw = f[0].width() as usize;
            let mut s = Vec::with_capacity(64 * 64);
            for y in 0..64 {
                for x in 0..64 {
                    s.push(s_all[(oy as usize + y) * sw + (ox as usize + x)]);
                }
            }
            s
        };
        let t0 = read_tile(&layer, [0, 0]);
        let t1 = read_tile(&layer, [1, 0]);
        let t2 = read_tile(&layer, [2, 0]);
        let mut states = Vec::new();
        for y in 0..64 {
            for gx in 32..112 {
                let cx = gx + x_shift_cells;
                let tile_idx = (cx / 64) as usize;
                let lx = (cx % 64) as usize;
                let src = match tile_idx { 0 => &t0, 1 => &t1, _ => &t2 };
                states.push(src[y * 64 + lx]);
            }
        }
        states
    };

    for &(label, do_step, do_bead, ridge, shear) in &[
        ("inject+ridge+shear", false, false, true, true),
        ("bead_only", false, true, true, true),
        ("step_only", true, false, true, true),
        ("step+bead", true, true, true, true),
    ] {
        let s0 = run_shifted(&mut h, 0, do_step, do_bead, ridge, shear);
        let s1 = run_shifted(&mut h, 20, do_step, do_bead, ridge, shear);
        let mut max_w = 0.0f32;
        let mut max_p = 0.0f32;
        let mut worst_xy = (0, 0);
        let mut worst_ab = ([0.0f32; 4], [0.0f32; 4]);
        for y in 0..64 {
            for i in 0..80 {
                let a = s0[y * 80 + i];
                let b = s1[y * 80 + i];
                let dw = (a[0] - b[0]).abs();
                let dp = (a[1] - b[1]).abs().max((a[2] - b[2]).abs()).max((a[3] - b[3]).abs());
                if dw > max_w { max_w = dw; }
                if dp > max_p { max_p = dp; worst_xy = (32 + i, y); worst_ab = (a, b); }
            }
        }
        let (w_tol, p_tol) = if do_step { (5e-3, 5e-3) } else { (1e-4, 1e-4) };
        assert!(
            max_w < w_tol && max_p < p_tol,
            "{label} diverged across tile seam: max_w={max_w:.6} max_p={max_p:.6} worst={worst_xy:?} a={:?} b={:?}",
            worst_ab.0,
            worst_ab.1,
        );
    }
}

#[test]
fn dry_brush_tooth_gating_and_release_max_normalization() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    use layer_render::DabStyle;

    let h = Harness::new(true);
    let extent = [256, 256];
    let tiles = [[0, 0]];
    let brush = layer_core::default_brush(DefaultBrushPreset::DryBrush);
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let mut dab = crate::tests::test_dab([128.0, 128.0], [0.147, 0.073, 0.033, 1.0], brush.flow);
    dab.radii = [brush.diameter * 0.5; 2];
    dab.hardness = brush.hardness;
    dab.contact = [0.6, 0.0, 0.0, 0.0];
    dab.previous_contact = [1.0 / 240.0, 0.6, 0.0, 0.0];

    let (mut rec, init, tip) = wet::StrokeRecord::open(&dab, &style, CellPitch::Fine);
    let (gpu_dab, _) = rec.advance(&dab, &style).unwrap();
    let mut layer = h.layer_in(&tiles, extent);
    h.run_with_uploads(|encoder, uploads| {
        layer.open_brush(encoder, uploads, 0, &init, tip).unwrap();
        layer.inject_stroke(encoder, uploads, 0, &[gpu_dab], false, false).unwrap();
    });
    let st = h.tile_rgba(&layer, 0, [0, 0]);
    let mut wet_cells = 0usize;
    let mut skipped_cells = 0usize;
    let mut max_pig = 0.0f32;
    for y in 26..38 {
        for x in 26..38 {
            let idx = y * 64 + x;
            max_pig = max_pig.max(st[idx][3]);
            if st[idx][0] > 0.015 {
                wet_cells += 1;
            } else {
                skipped_cells += 1;
            }
        }
    }
    assert!(wet_cells > 0 && skipped_cells > 0, "dry brush must produce both hits and tooth skips: hits={wet_cells} skips={skipped_cells}");
    assert!(max_pig > 0.03, "dry brush peak tooth hit must deposit strong pigment, got {max_pig}");
}

#[test]
fn dry_brush_skips_paper_valleys_wider_than_a_simulation_cell() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    use layer_render::DabStyle;

    let h = Harness::with_paper([16, 16], |x, _| if x % 4 < 2 { 32 } else { 224 });
    let mut layer = h.layer_in(&[[0, 0]], [256, 256]);
    let mut brush = layer_core::default_brush(DefaultBrushPreset::DryBrush);
    brush.diameter = 144.0;
    let contact = brush.contact.as_mut().unwrap();
    contact.fibers = 0.0;
    contact.edge_roughness = 0.0;
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let mut d = crate::tests::test_dab([130.0, 130.0], [0.2, 0.1, 0.05, 1.0], 0.54);
    d.radii = [72.0; 2];
    d.contact[0] = 1.0;
    let (mut rec, init, tip) = wet::StrokeRecord::open(&d, &style, CellPitch::Fine);
    let dab = rec.advance(&d, &style).unwrap().0;
    h.run_with_uploads(|enc, uploads| {
        layer.open_brush(enc, uploads, 0, &init, tip).unwrap();
        layer.inject_stroke(enc, uploads, 0, &[dab], false, false).unwrap();
    });
    let out = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
    h.run_with_uploads(|enc, uploads| layer.bake(enc, uploads, [0, 0], None, &out.create_view(&Default::default()), false).unwrap());
    let pixels = float_pixels(&h.r, &out);
    let row = &pixels[130 * PAGE_SIZE as usize + 90..130 * PAGE_SIZE as usize + 170];
    assert!(row.windows(5).any(|span| span.iter().all(|p| p[3] > 0.1)), "missing painted paper ridge");
    assert!(row.windows(5).any(|span| span.iter().all(|p| p[3] < 0.04) && span.iter().any(|p| p[3] == 0.)),
        "missing paper valley with a bare centre and pale shoulders");
}

#[test]
fn dry_brush_holes_follow_the_height_of_the_paper_shoulder() {
    let h = Harness::new(true);
    let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::DryBrush);
    brush.diameter = 144.;
    brush.contact.as_mut().unwrap().fibers = 0.;
    let style = layer_render::DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
    let render = |crest: u8, pressure: f32| {
        let mut layer = h.layer_in(&[[0, 0]], [256; 2]);
        let mut pen = crate::tests::test_dab([130., 130.], [0., 0., 0., 1.], brush.flow);
        pen.radii = [72.; 2];
        pen.contact[0] = pressure;
        pen.previous_contact[0] = 1. / 240.;
        let (mut record, mut init, tip) = wet::StrokeRecord::open(&pen, &style, CellPitch::Fine);
        init.aux_p[0] = 0.;
        let dab = record.advance(&pen, &style).unwrap().0;
        h.run_with_uploads(|enc, uploads| layer.open_brush(enc, uploads, 0, &init, tip).unwrap());
        let link = slot_copy(&layer.atlas.link.texture, layer.slot([0, 0]).unwrap(), CellPitch::Fine);
        let mut paper = h.read_region(link, SLOT_EXTENT);
        for (i, cell) in paper.as_chunks_mut::<8>().0.iter_mut().enumerate() {
            cell[3] = if i % 64 < 32 { 32 } else { crest };
        }
        h.r.queue.write_texture(link, &paper,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(64 * 8), rows_per_image: None }, SLOT_EXTENT);
        let out = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
        h.run_with_uploads(|enc, uploads| {
            layer.inject_stroke(enc, uploads, 0, &[dab], false, false).unwrap();
            layer.bake(enc, uploads, [0, 0], None, &out.create_view(&Default::default()), false).unwrap();
        });
        if pressure < 0.25 {
            let coverage = h.read_region(slot_copy(layer.dry_cov_texture(), layer.slot([0, 0]).unwrap(), CellPitch::Fine), SLOT_EXTENT);
            let peak = coverage.as_chunks::<8>().0.iter().map(|c| f32::from_le_bytes(c[..4].try_into().unwrap())).fold(0., f32::max);
            assert!(peak > 0. && peak <= 4. * pressure, "dry contact {peak} at pressure {pressure}");
        }
        let pixels = float_pixels(&h.r, &out);
        [123, 128, 132].map(|x| pixels[130 * PAGE_SIZE as usize + x][3])
    };
    let near = render(166, 1.);
    let high = render(245, 1.);
    let grazing = render(245, 0.04);
    assert!(near[0] == 0. && high[0] == 0. && near[2] > 0.1 && high[2] > 0.1, "valley and crests: {near:?}, {high:?}");
    assert!(high[1] > near[1] + 0.02, "paper shoulder: {near:?}, {high:?}");
    assert!(grazing[2] < high[2] * 0.1, "grazing tip: {grazing:?}, full tip: {high:?}");
}

#[test]
fn bristles_leave_fibre_held_pigment_until_the_brush_is_thirsty() {
    let h = Harness::new(true);
    let tile = [0, 0];
    let donor = 32 * 64 + 30;
    let puddle = donor + 4;
    for brush_saturation in [4.0_f32, 0.] {
        let mut layer = h.layer_in(&[tile], [256; 2]);
        let slot = layer.slot(tile).unwrap();
        h.set_tile(&layer, tile, |[x, y]| {
            let water = if (30..=31).contains(&x) { 0.75 } else { 2. };
            Cell { state: [water, u8::from(x == 30 && y == 32) as f32, u8::from(x == 34 && y == 32) as f32, 0.2 * water],
                ..prewet(water, 0.) }
        });
        h.run_with_uploads(|enc, uploads| {
            layer.prepare(enc, uploads).unwrap();
            layer.write_inject_list(enc, uploads, &[slot]).unwrap();
        });
        let drive = [brush_saturation, f32::from_bits(1), 1., 0.].map(f32::to_le_bytes).concat().repeat(64 * 64);
        h.r.queue.write_texture(slot_copy(&layer.atlas.flux_a.texture, slot, CellPitch::Fine), &drive,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(64 * 16), rows_per_image: None }, SLOT_EXTENT);
        layer.set_test_disp_blocks(&h.r.queue, slot, 0, &[], u64::MAX);
        h.run_with_uploads(|enc, uploads| layer.displace_hair(enc, uploads, 1, None).unwrap());
        let paper = h.tile_rgba(&layer, 0, tile);
        let cap = 0.7 + 0.6 * (h.link_codes(&layer, tile)[puddle] & 255) as f32 / 255.;
        if brush_saturation > 0. {
            assert_eq!(paper[donor][1], 1.);
            assert_eq!(paper[donor + 1][1], 0.);
            assert!((paper[puddle][2] - cap / 2.).abs() < 0.001, "puddle retained {:?}", paper[puddle]);
        } else {
            assert!(paper[donor + 1][1] > 0.99, "thirsty bristles must lift dye from damp paper");
        }
        assert!(paper[puddle + 1][2] > 0.1, "free dye must move");
        assert!(paper.iter().all(|cell| (cell[3] - 0.2 * cell[0]).abs() < 1e-5), "uniform dye concentration changed across the depth step");
        for c in [1, 2] { assert!((paper.iter().map(|p| p[c]).sum::<f32>() - 1.).abs() < 1e-5); }
    }
}

#[test]
fn a_lifting_brush_spreads_hair_drag_across_the_wet_contact() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    use layer_render::DabStyle;

    let h = Harness::new(true);
    let drag = |load| {
        let mut brush = layer_core::default_brush(DefaultBrushPreset::LiftingBrush);
        brush.transport.as_mut().unwrap().water_load = load;
        let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
        let mut d = crate::tests::test_dab([130.0, 130.0], [1.0; 4], 0.54);
        d.radii = [32.0; 2];
        d.contact[0] = 1.0;
        let (mut rec, mut init, tip) = wet::StrokeRecord::open(&d, &style, CellPitch::Fine);
        let mut dab = rec.advance(&d, &style).unwrap().0;
        dab.speed = 1.0;
        init.tr_c03 = [0.0; 4];
        init.tr_g03 = [0.7; 4];
        init.tr_p03 = [0.0; 4];
        init.tr_45_a = [0.0, 0.0, 0.7, 0.7];
        init.tr_45_b = [0.0, 0.0, 1.0, 0.0];
        let mut layer = h.layer_in(&[[0, 0]], [256, 256]);
        h.set_tile(&layer, [0, 0], |_| prewet(1.0, 0.4));
        h.run_with_uploads(|enc, uploads| {
            layer.open_brush(enc, uploads, 0, &init, tip).unwrap();
            layer.inject_stroke(enc, uploads, 0, &[dab], false, true).unwrap();
        });
        let slot = layer.slot([0, 0]).unwrap();
        let bytes = h.read_region(slot_copy(&layer.atlas.flux_a.texture, slot, CellPitch::Fine), SLOT_EXTENT);
        [32, 34].map(|y| {
            let offset = ((y * 64 + 32) * 4 + 2) * 4;
            f32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
        })
    };
    let [center, shoulder] = drag(0.12);
    assert!(center > 0.01 && shoulder > 0.5 * center, "lifting drag {center} at center and {shoulder} two cells away");
    let [center, shoulder] = drag(1.0);
    assert!(center > 0.01 && shoulder < 0.25 * center, "loaded brush lost its separate hair tracks");
}

#[test]
fn broad_short_dabs_match_the_full_contact_path_in_water_and_on_dry_paper() {
    let h = Harness::new(false);
    let simple = SimpleDab { center: [128., 128.], radii: [36.; 2], rotation: [1., 0.], hardness: 0.7,
        water: 0.55, absorbance: [1., 0.6, 0.2], pickup: 0.9, flow: 0.85 };
    let (mut init, tip, dabs) = simple_brush_and_dabs(&[simple]).unwrap();
    init.aux_p[2] = 0.;
    let first = Dab { sweep: [2., -2.], elong_s: 0.65, ..dabs[0] };
    let second = Dab { centre: [35.2, 32.1], absorbance: [0.1, 0.6, 1.], ..first };
    let boundary = Dab { rb: 3., sweep: [0.75; 2], ..first };
    assert!(boundary.uses_cell_midpoint());
    assert!(!Dab { rb: 2.99, ..boundary }.uses_cell_midpoint());
    assert!(!Dab { sweep: [0., 2.], ..boundary }.uses_cell_midpoint());
    let run = |idle_radius| {
        let mut layer = h.layer_in(&[[0, 0]], [256; 2]);
        h.set_tile(&layer, [0, 0], |[x, _]| prewet(if x < 32 { 1.8 } else { 0. }, 0.07));
        let idle = Dab { rb: idle_radius, exchange_rate: 0., sweep: [0.; 2], ..second };
        h.run_with_uploads(|encoder, uploads| {
            layer.open_brush(encoder, uploads, 0, &init, tip).unwrap();
            layer.inject_stroke(encoder, uploads, 0, &[first, second, idle], false, false).unwrap();
        });
        (h.padded(&layer, [0, 0]), read_brush_record(&h, &layer, 0))
    };
    let (midpoint, record) = run(3.);
    let (full, reference_record) = run(2.);
    assert!(midpoint == full);
    assert_eq!(record, reference_record);
}

#[test]
fn overlapping_dry_dabs_use_the_wetness_left_by_the_previous_contact() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    use layer_render::DabStyle;

    let h = Harness::with_paper([16, 16], |_, _| 0);
    let brush = layer_core::default_brush(DefaultBrushPreset::DryBrush);
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let mut first = crate::tests::test_dab([82.0, 130.0], [0.15, 0.07, 0.03, 1.0], 0.54);
    first.radii = [40.0; 2];
    first.hardness = 1.0;
    first.contact[0] = 1.0;
    first.previous_contact = [1.0 / 240.0, 1.0, 0.0, 0.0];
    let (mut rec, init, tip) = wet::StrokeRecord::open(&first, &style, CellPitch::Fine);
    let mut second = first;
    second.center.x += 52.0;
    let dabs = [first, second].map(|d| rec.advance(&d, &style).unwrap().0);
    let run = |size| {
        let mut layer = h.layer_in(&[[0, 0]], [256, 256]);
        h.set_tile(&layer, [0, 0], |p| prewet(if p == [20, 32] { 0.2 } else { 0.0255 }, 0.0));
        h.run_with_uploads(|enc, uploads| {
            layer.open_brush(enc, uploads, 0, &init, tip).unwrap();
            for chunk in dabs.chunks(size) {
                layer.inject_stroke(enc, uploads, 0, chunk, false, false).unwrap();
            }
        });
        h.tile_rgba(&layer, 0, [0, 0])
    };
    let reference = run(1);
    let grouped = run(2);
    let error = reference.iter().zip(&grouped).map(|(a, b)| (a[0] - b[0]).abs()).fold(0.0_f32, f32::max);
    assert!(error < 1e-5, "grouped dry contacts changed the water dose by {error}");
}

#[test]
fn round_wash_hair_and_ridge_match_across_input_packets() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    use layer_render::DabStyle;

    let h = Harness::new(false);
    let tiles = [[0, 0], [1, 0], [0, 1], [1, 1]];
    let brush = layer_core::default_brush(DefaultBrushPreset::WatercolorWash);
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let mut contact = crate::tests::test_dab([240., 256.], [0.2, 0.3, 0.8, 1.], brush.flow);
    contact.radii = [brush.diameter * 0.5; 2];
    contact.hardness = brush.hardness;
    contact.contact = [1., 0., 0., 0.];
    contact.previous_contact = [1. / 240., 1., 0., 0.];
    let (mut record, opening, tip) = wet::StrokeRecord::open(&contact, &style, CellPitch::Fine);
    let dabs = std::array::from_fn::<_, 4, _>(|i| {
        let mut dab = contact;
        dab.center.x += 6. * i as f32;
        dab.motion = [6., 0.];
        record.advance(&dab, &style).unwrap().0
    });
    let run = |packet_size, hair| {
        let mut layer = h.layer_in(&tiles, [512; 2]);
        for tile in tiles {
            h.set_tile(&layer, tile, |[x, y]| {
                if !(40..88).contains(&x) || !(40..88).contains(&y) { return prewet(0., 0.); }
                let w = if x < 64 { 1.25 } else { 0.85 };
                let dye = if y < 64 { [1.5, 0.1, 0.05] } else { [0.05, 0.7, 1.0] };
                Cell { state: [w, dye[0], dye[1], dye[2]], pops: [w / 6.; 4],
                    deposit: [0.13, 0.03, 0.21, 1.8], word: u32::MAX }
            });
        }
        h.run_with_uploads(|encoder, uploads| {
            layer.open_brush(encoder, uploads, 0, &opening, tip).unwrap();
            for packet in dabs.chunks(packet_size) {
                layer.inject_stroke(encoder, uploads, 0, packet, true, hair).unwrap();
            }
        });
        let fields = std::array::from_fn::<_, 4, _>(|field|
            tiles.iter().flat_map(|&tile| h.tile_field(&layer, field, tile)).collect::<Vec<_>>());
        (fields, read_brush_record(&h, &layer, 0).map(f32::to_bits))
    };
    let (single, stock) = run(1, true);
    let (grouped, grouped_stock) = run(4, true);
    assert_eq!(grouped_stock, stock);
    for (field, (a, b)) in single.iter().zip(&grouped).enumerate() {
        assert!(a == b, "field {field} changed with packet size");
    }
    let (ridge_only, _) = run(1, false);
    assert!(single[0] != ridge_only[0], "hair must move suspended colour");
}

#[test]
fn ridge_water_colour_and_lattice_are_bit_identical_across_dab_packets() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    use layer_render::DabStyle;

    let h = Harness::new(true);
    let tiles = [[0, 0]];
    let run = |dab_count, chunk_size, ridge| {
        let mut layer = h.layer_in(&tiles, [256, 256]);
        h.set_tile(&layer, [0, 0], |[x, y]| {
            if (6..58).contains(&x) && (6..58).contains(&y) {
                Cell { state: [1.15, 0.0, 2.0, 0.0], pops: [1.15 / 6.0; 4], deposit: [0.0, 0.0, 0.0, 1.8], word: u32::MAX }
            } else {
                Cell { state: [0.0; 4], pops: [0.0; 4], deposit: [0.0; 4], word: 0 }
            }
        });
        let mut brush = layer_core::default_brush(DefaultBrushPreset::ClearWater);
        brush.diameter = 96.0;
        brush.contact.as_mut().unwrap().ridge = 2.0;
        brush.contact.as_mut().unwrap().hair_drag = 0.0;
        brush.transport.as_mut().unwrap().water_load = 1.0;
        let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
        let mut d0 = crate::tests::test_dab([80.0, 128.0], [1.0, 1.0, 1.0, 0.0], 0.54);
        d0.radii = [48.0, 48.0];
        d0.contact = [0.8, 0.0, 0.0, 0.0];
        d0.previous_contact = [1.0 / 240.0, 0.8, 0.0, 0.0];
        let (mut rec, init, tip) = super::wet::StrokeRecord::open(&d0, &style, CellPitch::Fine);
        let mut all = Vec::new();
        for i in 0..dab_count {
            let mut d = d0;
            d.center.x = 80.0 + i as f32 * 6.0;
            d.motion = [6.0, 0.0];
            if let Some((mut gd, _)) = rec.advance(&d, &style) {
                gd.exchange_rate = 1e-6;
                all.push(gd);
            }
        }
        h.run_with_uploads(|encoder, uploads| {
            layer.open_brush(encoder, uploads, 0, &init, tip).unwrap();
            for chunk in all.chunks(chunk_size) {
                layer.inject_stroke(encoder, uploads, 0, chunk, ridge, false).unwrap();
            }
        });
        assert_eq!(all.len(), dab_count);
        std::array::from_fn::<_, 4, _>(|field| h.tile_field(&layer, field, [0, 0]))
    };
    for dab_count in [4, 12] {
        let grouped = run(dab_count, 4, true);
        let single = run(dab_count, 1, true);
        if dab_count == 12 {
            let unpushed = run(dab_count, 4, false);
            let green = |cell: &[u8; 16]| f32::from_le_bytes(cell[8..12].try_into().unwrap());
            let change = grouped[0].as_chunks::<16>().0.iter().zip(unpushed[0].as_chunks::<16>().0)
                .map(|(pushed, still)| green(pushed) - green(still));
            assert!(change.clone().any(|v| v > 0.01) && change.into_iter().any(|v| v < -0.01), "the ridge must move suspended green between cells");
        }
        for (field, (a, b)) in grouped.iter().zip(&single).enumerate() {
            assert!(a == b, "field {field} differs after {dab_count} dabs at byte {:?}", a.iter().zip(b).position(|(x, y)| x != y));
        }
    }
}

#[test]
fn clear_water_zero_stir_does_not_vacuum_belly_pigment() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    use layer_render::DabStyle;

    let h = Harness::new(true);
    let tiles = [[0, 0]];
    let mut layer = h.layer_in(&tiles, [256, 256]);
    h.set_tile(&layer, [0, 0], |[x, y]| {
        if (8..56).contains(&x) && (8..56).contains(&y) {
            Cell { state: [1.6, 0.0, 3.0, 0.0], pops: [1.6 / 6.0; 4], deposit: [0.0, 0.0, 0.0, 1.6], word: u32::MAX }
        } else {
            Cell { state: [0.0; 4], pops: [0.0; 4], deposit: [0.0; 4], word: 0 }
        }
    });
    let mut brush = layer_core::default_brush(DefaultBrushPreset::ClearWater);
    brush.diameter = 96.0;
    brush.transport.as_mut().unwrap().water_load = 1.0;
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let mut dab = crate::tests::test_dab([128.0, 128.0], [1.0, 1.0, 1.0, 0.0], 0.54);
    dab.radii = [48.0, 48.0];
    dab.contact = [0.7, 0.0, 0.0, 0.0];
    dab.previous_contact = [1.0 / 240.0, 0.7, 0.0, 0.0];
    let (mut rec, init, tip) = super::wet::StrokeRecord::open(&dab, &style, CellPitch::Fine);
    let dabs: Vec<_> = (0..4).map(|_| rec.advance(&dab, &style).unwrap().0).collect();
    h.run_with_uploads(|encoder, uploads| {
        layer.open_brush(encoder, uploads, 0, &init, tip).unwrap();
        layer.inject_stroke(encoder, uploads, 0, &dabs, false, false).unwrap();
    });
    let br = read_brush_record(&h, &layer, 0);
    assert!(br[2] < 1e-4, "ClearWater with q_in == 0 must not vacuum pigment into belly via legacy stir: pb_g={}", br[2]);
    assert!(br[5] > 1.0, "tip_mix must still absorb pigment into tip reservoir: pt_g={}", br[5]);
}

#[test]
fn deep_wash_speed_contours_one_second_after_a_64_or_256_px_pull() {
    let h = Harness::new(true);
    let tiles: Vec<_> = (0..4).flat_map(|y| (0..4).map(move |x| [x, y])).collect();
    let extent = [1024; 2];
    let cell_px = CELL_PIXELS as f32;
    let start = [102.0f32, 127.0f32];
    let speed = 300.0 / cell_px / 240.0;
    let last_x = (start[0] + 120.0 * speed) * cell_px;
    let first_x = start[0] * cell_px;
    let centre_y = start[1] * cell_px;
    let threshold = 0.05 * 300.0 / cell_px / 60.0;
    let measure = |diameter: f32| {
        let mut layer = h.layer_in(&tiles, extent);
        for &tile in &tiles {
            h.set_tile(&layer, tile, |_| Cell {
                state: [2.0, 0.3, 0.1, 0.0], pops: [2.0 / 6.0; 4],
                deposit: [0., 0., 0., 2.0], word: u32::MAX,
            });
        }
        let radius = diameter / (2 * CELL_PIXELS) as f32;
        for tick in 0..90 {
            if tick < 30 {
                for sub in 1..=4 {
                    let x = start[0] + (4 * tick + sub) as f32 * speed;
                    let force = CoarseForce::from_velocity([x, start[1]], radius, [speed, 0.0], 1.0);
                    layer.push_coarse_forces(&[force]);
                }
            }
            run_coarse_only(&h, &mut layer);
        }
        let side = coarse::doc_coarse(extent)[0] as usize;
        let tile_side = coarse::COARSE_TILE as usize;
        let mut field = vec![[0.0; 2]; side * side];
        for ty in 0..side.div_ceil(tile_side) {
            for tx in 0..side.div_ceil(tile_side) {
                let tile = read_coarse_rgba(&h, layer.coarse.u_texture(), &layer, [tx as u32, ty as u32]);
                for (i, u) in tile.iter().enumerate() {
                    let (x, y) = (tile_side * tx + i % tile_side, tile_side * ty + i / tile_side);
                    if x < side && y < side { field[y * side + x] = [u[0], u[1]]; }
                }
            }
        }
        let mut reach = 0.0f32;
        let mut transverse_reach = 0.0f32;
        let pitch = (CELL_PIXELS * coarse::COARSE_F) as usize;
        let first = (CELL_PIXELS * (coarse::COARSE_F / 2)) as usize;
        let pixels = first..first + (side - 1) * pitch;
        for py in pixels.clone() {
            for px in pixels.clone() {
                let (x, y) = ((px - first) / pitch, (py - first) / pitch);
                let fx = ((px - first) % pitch) as f32 / pitch as f32;
                let fy = ((py - first) % pitch) as f32 / pitch as f32;
                let u = [0, 1].map(|k| {
                    let row = |y: usize| field[y * side + x][k] * (1.0 - fx) + field[y * side + x + 1][k] * fx;
                    row(y) * (1.0 - fy) + row(y + 1) * fy
                });
                let mag = u[0].hypot(u[1]);
                if mag >= threshold {
                    let cx = (px as f32).clamp(first_x, last_x);
                    transverse_reach = transverse_reach.max((py as f32 - centre_y).abs() - diameter * 0.5);
                    reach = reach.max((px as f32 - cx).hypot(py as f32 - centre_y) - diameter * 0.5);
                }
            }
        }
        (reach, transverse_reach)
    };
    for (diameter, expected, expected_transverse) in [(64.0, 94.0, 94.0), (256.0, 183.0, 131.0)] {
        let (reach, transverse) = measure(diameter);
        assert!((reach - expected).abs() <= 5.0 && (transverse - expected_transverse).abs() <= 5.0,
            "{diameter} px brush, 5% speed contour after 1 s: {reach} px maximum, {transverse} px transverse");
    }
}

#[test]
fn sliding_drag_targets_only_the_filtered_tip_speed_at_every_radius() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    let brush = layer_core::default_brush(DefaultBrushPreset::WatercolorWash);
    for diameter in [64.0, 256.0] {
        let mut style = layer_render::DabStyle::for_brush(&brush, StrokeTool::Brush);
        style.diameter = diameter;
        let mut dab = crate::tests::test_dab([400.0, 400.0], [0.1, 0.2, 0.8, 1.0], 0.54);
        dab.motion = [0.0; 2];
        dab.radii = [diameter * 0.5; 2];
        dab.contact[0] = 1.0;
        dab.previous_contact[0] = 1.0 / 240.0;
        let (mut stroke, _, _) = wet::StrokeRecord::open(&dab, &style, CellPitch::Fine);
        for _ in 0..8 {
            assert_eq!(stroke.advance(&dab, &style).unwrap().1.unwrap().goal, [0.; 2]);
        }
        let mut velocity = 0.0f32;
        for dx in [4.0, 8.0, -12.0, 0.0] {
            dab.center.x += dx;
            velocity += 0.4 * (dx / CELL_PIXELS as f32 - velocity);
            let (_, Some(force)) = stroke.advance(&dab, &style).unwrap() else { panic!("moving tip lost its force") };
            assert!((force.goal[0] - 0.7 * 4.0 * velocity).abs() < 1e-5);
            assert_eq!(force.goal[1], 0.0);
            assert!((0.0..=1.0).contains(&force.drag));
        }
        dab.previous_contact[0] = 0.5;
        dab.center.x -= 48.;
        let (_, Some(reversed)) = stroke.advance(&dab, &style).unwrap() else { panic!() };
        assert!((reversed.goal[0] + 0.28).abs() < 1e-5);
    }
}

#[test]
fn moving_one_puddle_leaves_water_across_dry_paper_at_rest() {
    let h = Harness::new(true);
    let tiles = [[0, 0], [1, 0]];
    let mut layer = h.layer_in(&tiles, [512, 256]);
    for &tile in &tiles {
        h.set_tile(&layer, tile, |[x, _]| prewet(if !(45..75).contains(&x) { 2.0 } else { 0.0 }, 0.0));
    }
    layer.push_coarse_forces(&[CoarseForce::from_velocity([37., 32.], 8., [1., 0.], 1.0)]);
    for _ in 0..8 { run_coarse_only(&h, &mut layer); }
    let mut left_peak = 0.0f32;
    for tx in 0..2 {
        let u = read_coarse_rgba(&h, layer.coarse.u_texture(), &layer, [tx, 0]);
        for (i, v) in u.iter().enumerate() {
            let x = (tx as usize * 16 + i % 16) * 5 + 2;
            if x < 45 { left_peak = left_peak.max(v[0].hypot(v[1])); }
            if (75..128).contains(&x) { assert_eq!([v[0], v[1]], [0.0; 2]); }
        }
    }
    assert!(left_peak > 0.05);
}

fn tip_exchange_gap(seconds: f32) {
    use layer_core::{DefaultBrushPreset as P, StrokeTool};
    let h = Harness::new(true);
    let mut brush = layer_core::default_brush(P::WatercolorWash);
    brush.diameter = 64.;
    brush.transport.as_mut().unwrap().water_load = 1.;
    let style = layer_render::DabStyle::for_brush(&brush, StrokeTool::Brush);
    let mut pen = crate::tests::test_dab([128.; 2], [0.2, 0.2, 0.2, 1.], brush.flow);
    pen.radii = [16.; 2];
    pen.contact[0] = 1.;
    pen.previous_contact = [1. / 240., 1., 0., 0.];
    let (mut stroke, mut init, tip) = wet::StrokeRecord::open(&pen, &style, CellPitch::Fine);
    init.stock = [0.; 4];
    let (first, _) = stroke.advance(&pen, &style).unwrap();
    let mut layer = h.layer_in(&[[0, 0]], [256; 2]);
    h.set_tile(&layer, [0, 0], |_| prewet(2., 0.));
    h.run_with_uploads(|enc, uploads| {
        layer.open_brush(enc, uploads, 0, &init, tip).unwrap();
        layer.inject_stroke(enc, uploads, 0, &[first], false, false).unwrap();
    });
    let before = read_brush_record(&h, &layer, 0);
    let ct = (before[48] * first.absorbance[0] + before[4]) / (3. * init.phys[0].powi(2));
    let peak_before = h.tile_rgba(&layer, 0, [0, 0]).iter().map(|s| s[1] / s[0]).fold(0., f32::max);
    pen.center.x += 4.;
    pen.motion = [4., 0.];
    pen.previous_contact[0] = seconds;
    let (next, _) = stroke.advance(&pen, &style).unwrap();
    h.run_with_uploads(|enc, uploads| layer.inject_stroke(enc, uploads, 0, &[next], false, false).unwrap());
    let peak = h.tile_rgba(&layer, 0, [0, 0]).iter().map(|s| s[1] / s[0]).fold(0., f32::max);
    assert!(peak_before > 0.001 && peak > peak_before, "tip must deliver pigment");
    assert!(peak <= ct.max(peak_before) * 1.00001, "gap {seconds} overshot the tip concentration: {peak} > {ct}");
}

#[test]
fn a_sparse_100ms_gap_does_not_overshoot_tip_concentration() { tip_exchange_gap(0.1); }

#[test]
fn a_held_500ms_gap_does_not_overshoot_tip_concentration() { tip_exchange_gap(0.5); }

fn shared_tip_wet_cells(h: &Harness, transform: impl Fn([u32; 2]) -> [u32; 2], packets: &[usize]) -> (Vec<[f32; 4]>, [f32; BRUSH_RECORD_STRIDE as usize / 4]) {
    let tiles = [[0, 0], [1, 0], [0, 1], [1, 1]];
    let mut layer = h.layer_in(&tiles, [512; 2]);
    for tile in tiles {
        h.set_tile(&layer, tile, |cell| {
            let [x, y] = transform(cell);
            let pigment = if (50..78).contains(&y) && (50..60).contains(&x) {
                [1.5, 0., 0.]
            } else if (50..78).contains(&y) && (68..78).contains(&x) {
                [0., 1.1, 0.]
            } else { [0.; 3] };
            Cell { state: [1.6, pigment[0], pigment[1], pigment[2]], ..prewet(1.6, 0.) }
        });
    }
    let (mut init, tip, dabs) = simple_brush_and_dabs(&[SimpleDab {
        center: [256.; 2], radii: [96.; 2], rotation: [1., 0.], hardness: 1.,
        water: 2., absorbance: [0., 0., 0.5], pickup: 0., flow: 0.12,
    }]).unwrap();
    init.stock = [0.; 4];
    init.tip_stock = [0., 0., 10., 0.];
    let dab = Dab { exposure: 8., release_exposure: 8., ..dabs[0] };
    let (_, initial_paper) = sum_paper_water_and_pigment(h, &layer, &tiles);
    h.run_with_uploads(|e, u| layer.open_brush(e, u, 0, &init, tip).unwrap());
    for &count in packets {
        h.run_with_uploads(|e, u| {
            layer.inject_stroke(e, u, 0, &vec![dab; count], false, false).unwrap();
        });
    }
    let brush = read_brush_record(h, &layer, 0);
    let (_, paper) = sum_paper_water_and_pigment(h, &layer, &tiles);
    for c in 0..3 {
        let before = initial_paper[c] + f64::from(init.tip_stock[c] * dab.absorbance[c]);
        let after = paper[c] + f64::from(brush[1+c]) + f64::from(brush[4+c])
            + f64::from(brush[44+c] + brush[48+c]) * f64::from(dab.absorbance[c]);
        assert!((before - after).abs() < 2e-5 * before.max(1.), "channel {c}: {before} → {after}");
        for value in [brush[1+c], brush[4+c], brush[44+c], brush[48+c]] {
            assert!(value.is_finite() && value >= 0., "channel {c}: negative or nonfinite inventory {value}");
        }
    }
    let mut cells = vec![[0.; 4]; 128*128];
    for tile in tiles {
        for (i, value) in h.tile_rgba(&layer, 0, tile).into_iter().enumerate() {
            let x = tile[0] as usize * 64 + i % 64;
            let y = tile[1] as usize * 64 + i / 64;
            cells[y*128+x] = value;
        }
    }
    (cells, brush)
}

#[test]
fn a_dab_uses_the_opening_tip_colour_in_every_direction() {
    let h = Harness::new(true);
    let (cells, _) = shared_tip_wet_cells(&h, |p| p, &[1]);
    let centre = cells[64*128+63];
    assert_eq!([centre[1], centre[2]], [0.; 2], "pickup elsewhere in the dab cannot change its opening colour");
    let (later, _) = shared_tip_wet_cells(&h, |p| p, &[2]);
    let second = later[64*128+63];
    assert!(second[1] > 0.001 && second[2] > 0.001, "the next dab releases the pickup: {second:?}");
    let neighbouring = cells[63*128+64];
    for c in 1..4 {
        assert!((centre[c]/centre[0] - neighbouring[c]/neighbouring[0]).abs() < 2e-5, "unequal concentration at equivalent interior cells: {centre:?} {neighbouring:?}");
    }
    type CoordinateMap = fn([u32; 2]) -> [u32; 2];
    let transforms: [(CoordinateMap, CoordinateMap); 2] = [
        (|[x,y]| [127-x,y], |[x,y]| [127-x,y]),
        (|[x,y]| [y,127-x], |[x,y]| [127-y,x]),
    ];
    for (transform, inverse) in transforms {
        let (other, _) = shared_tip_wet_cells(&h, inverse, &[1]);
        for y in 0..128 {
            for x in 0..128 {
                let [u,v] = transform([x,y]);
                let (a,b) = (cells[(y*128+x) as usize], other[(v*128+u) as usize]);
                for c in 0..4 {
                    assert!((a[c]-b[c]).abs() < 2e-5 * a[c].abs().max(1.), "cell {x},{y} channel {c}: {a:?} vs {b:?}");
                }
            }
        }
    }
}

#[test]
fn shared_tip_exchange_does_not_depend_on_dab_packet_boundaries() {
    let h = Harness::new(true);
    let (packet, a) = shared_tip_wet_cells(&h, |p| p, &[4]);
    let (singletons, b) = shared_tip_wet_cells(&h, |p| p, &[1, 1, 1, 1]);
    for (i, (a,b)) in packet.into_iter().zip(singletons).enumerate() {
        for c in 0..4 {
            assert_eq!(a[c].to_bits(), b[c].to_bits(), "cell {i} channel {c}: {a:?} vs {b:?}");
        }
    }
    for i in [0, 1, 2, 3, 4, 5, 6, 44, 45, 46, 48, 49, 50] {
        assert_eq!(a[i].to_bits(), b[i].to_bits(), "brush stock {i}: {} vs {}", a[i], b[i]);
    }
}

#[test]
fn a_ten_pixel_tip_feeds_the_middle_of_a_fast_sample_interval() {
    let h = Harness::new(true);
    let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::WatercolorWash);
    brush.diameter = 10.;
    let style = layer_render::DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
    let mut pen = crate::tests::test_dab([100., 128.], [0.2, 0.2, 0.2, 1.], brush.flow);
    pen.radii = [5.; 2];
    pen.contact[0] = 1.;
    pen.previous_contact = [1. / 60., 1., 0., 0.];
    let (mut stroke, mut init, tip) = wet::StrokeRecord::open(&pen, &style, CellPitch::Fine);
    init.stock = [0.; 4];
    let (first, _) = stroke.advance(&pen, &style).unwrap();
    pen.center.x += 25.;
    pen.motion = [25., 0.];
    let (second, _) = stroke.advance(&pen, &style).unwrap();
    let mut layer = h.layer_in(&[[0, 0]], [256; 2]);
    h.set_tile(&layer, [0, 0], |_| prewet(2., 0.));
    h.run_with_uploads(|enc, uploads| {
        layer.open_brush(enc, uploads, 0, &init, tip).unwrap();
        layer.inject_stroke(enc, uploads, 0, &[first, second], false, false).unwrap();
    });
    let state = h.tile_rgba(&layer, 0, [0, 0]);
    assert!(state[31 * 64 + 28][1] > 0.001, "tip pigment must reach halfway between samples");
}

#[test]
fn absent_donor_anchor_does_not_sample_the_atlas_origin() {
    let h = Harness::new(true);
    let shader = format!("{}{}\n{}", CellPitch::Fine.shader_header(), include_str!("coarse.wgsl"), r#"
@group(0) @binding(99) var<storage, read_write> probe: array<vec4<f32>, 4>;
@compute @workgroup_size(1) fn main() {
    let bounds = open_donor_extrema(vec2<f32>(63.75, 20.0), vec2<i32>(64, 20));
    probe[0] = bounds.lo;
    probe[1] = bounds.hi;
    let valid = open_donor_extrema(vec2<f32>(63.25, 20.0), vec2<i32>(63, 20));
    probe[2] = valid.lo;
    probe[3] = valid.hi;
}"#);
    let module = h.r.device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None, source: wgpu::ShaderSource::Wgsl(shader.into()),
    });
    let pipeline = h.r.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None, layout: None, module: &module, entry_point: Some("main"),
        compilation_options: Default::default(), cache: None,
    });
    let params = h.r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None, usage: wgpu::BufferUsages::UNIFORM,
        contents: &[128u32, 64, 26, 13, 2, 1, 2, 1, 0, 0, 0, 1, 0, 0, 0, 0].into_iter().flat_map(u32::to_le_bytes).collect::<Vec<_>>(),
    });
    let grid = h.r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None, usage: wgpu::BufferUsages::STORAGE, contents: &[1u32, 0].into_iter().flat_map(u32::to_le_bytes).collect::<Vec<_>>(),
    });
    let texture = |format| h.r.device.create_texture(&wgpu::TextureDescriptor {
        label: None, size: wgpu::Extent3d { width: 66, height: 66, depth_or_array_layers: 1 },
        mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST, view_formats: &[],
    });
    let state = texture(wgpu::TextureFormat::Rgba32Float);
    let link = texture(wgpu::TextureFormat::R32Uint);
    let mut cells = vec![[0.5f32, 1., 2., 3.]; 66 * 66];
    cells[0] = [9., 8., 7., 6.];
    h.r.queue.write_texture(state.as_image_copy(), &cells.iter().flatten().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>(),
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(66 * 16), rows_per_image: Some(66) }, state.size());
    let output = h.r.device.create_buffer(&wgpu::BufferDescriptor {
        label: None, size: 64, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false,
    });
    let read = h.r.device.create_buffer(&wgpu::BufferDescriptor {
        label: None, size: 64, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
    });
    let state_view = state.create_view(&Default::default());
    let link_view = link.create_view(&Default::default());
    let bind = h.r.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None, layout: &pipeline.get_bind_group_layout(0), entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: params.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 3, resource: grid.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 11, resource: wgpu::BindingResource::TextureView(&state_view) },
            wgpu::BindGroupEntry { binding: 14, resource: wgpu::BindingResource::TextureView(&link_view) },
            wgpu::BindGroupEntry { binding: 99, resource: output.as_entire_binding() },
        ],
    });
    let mut encoder = h.r.device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bind, &[]);
        pass.dispatch_workgroups(1, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&output, 0, &read, 0, 64);
    h.r.queue.submit([encoder.finish()]);
    let bytes = h.mapped(&read);
    let values: Vec<[f32; 4]> = bytes.as_chunks::<16>().0.iter().map(|b| std::array::from_fn(|i| f32::from_le_bytes(b[i * 4..i * 4 + 4].try_into().unwrap()))).collect();
    assert_eq!(values[2..], [[0.5, 1., 2., 3.]; 2]);
    assert_eq!(values[..2], [[0.; 4]; 2], "absent anchor inherited unrelated atlas texel");
}

#[test]
fn contact_prefixes_match_after_slot_reuse_across_seams_and_selection() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    use layer_render::DabStyle;

    let h = Harness::new(false);
    let tiles = [[0, 0], [1, 0], [0, 1], [1, 1], [2, 1]];
    let extent = [768, 512];
    let replaced = [2, 0];
    let selection = make_selection_buffer(&h, extent, |x, y| x != 67 && !(x < 48 && y > 61));
    let mut brush = layer_core::default_brush(DefaultBrushPreset::WatercolorWash);
    brush.diameter = 96.;
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let mut contact = crate::tests::test_dab([200., 250.], [0.2, 0.3, 0.8, 1.], brush.flow);
    contact.radii = [48.; 2];
    contact.contact = [0.8, 0., 0., 0.];
    contact.previous_contact = [1. / 240., 0.8, 0., 0.];
    let (mut record, opening, tip) = wet::StrokeRecord::open(&contact, &style, CellPitch::Fine);
    let dabs: Vec<_> = [[200., 250.], [250., 254.], [260., 260.], [320., 268.], [510., 290.], [540., 300.]]
        .into_iter().map(|[x, y]| {
            contact.motion = [x - contact.center.x, y - contact.center.y];
            contact.center.x = x;
            contact.center.y = y;
            record.advance(&contact, &style).unwrap().0
        }).collect();
    let setup = |selected, reuse| {
        let mut initial = tiles;
        if reuse { initial[4] = replaced; }
        let mut layer = h.layer_in(&initial, extent);
        if reuse {
            let old = layer.slot(replaced).unwrap();
            h.set_tile(&layer, replaced, |_| Cell { deposit: [0.1, 0.2, 0.3, 1.8], ..prewet(1.2, 0.7) });
            let (_, _, mut prime) = simple_brush_and_dabs(&[wash([650., 120.], 96.)]).unwrap();
            prime[0].speed = 1.;
            prime[0].travel = 3.;
            prime[0].sweep = [3., 0.];
            h.run_with_uploads(|encoder, uploads| {
                layer.open_brush(encoder, uploads, 0, &opening, tip).unwrap();
                layer.inject_stroke(encoder, uploads, 0, &prime, true, true).unwrap();
            });
            layer.release(replaced);
            h.add(&mut layer, &[tiles[4]]);
            assert_eq!(layer.slot(tiles[4]), Some(old));
        }
        for tile in tiles {
            h.set_tile(&layer, tile, |[x, y]| {
                let water = 0.1 + ((x * 11 + y * 7) % 21) as f32 / 10.;
                Cell {
                    state: [water, (x % 17) as f32 / 13., (y % 11) as f32 / 17., 0.15],
                    pops: [water / 6.; 4], deposit: [0.07, 0.13, 0.05, 1.8], word: u32::MAX,
                }
            });
        }
        if selected { layer.select(Some(&selection)); }
        h.run_with_uploads(|encoder, uploads| layer.open_brush(encoder, uploads, 0, &opening, tip).unwrap());
        layer
    };
    let capture = |layer: &WetLayer| {
        let mut fields: Vec<Vec<u8>> = tiles.iter().flat_map(|&tile| {
            let slot = layer.slot(tile).unwrap();
            let textures = [layer.fields()[0], layer.fields()[1], layer.fields()[2], layer.fields()[3],
                layer.dry_cov_texture(), &layer.atlas.hold.texture, &layer.atlas.link.texture];
            textures.map(|texture| h.read_region(slot_copy(texture, slot, CellPitch::Fine), SLOT_EXTENT))
        }).collect();
        fields.push(read_brush_record(&h, layer, 0).into_iter().flat_map(f32::to_le_bytes).collect());
        let flags = h.r.device.create_buffer(&wgpu::BufferDescriptor {
            label: None, size: layer.tile_flags.size(), mapped_at_creation: false,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        });
        h.run(|encoder| encoder.copy_buffer_to_buffer(&layer.tile_flags, 0, &flags, 0, flags.size()));
        fields.push(h.mapped(&flags));
        fields
    };
    let same = |a: Vec<Vec<u8>>, b: Vec<Vec<u8>>, label: &str| {
        assert_eq!(a.len(), b.len());
        for (field, (a, b)) in a.iter().zip(&b).enumerate() {
            assert!(a == b, "{label}: field {field} differs at byte {:?}", a.iter().zip(b).position(|(a,b)| a != b));
        }
    };
    for selected in [false, true] {
        let mut singleton = setup(selected, true);
        let mut fresh = setup(selected, false);
        for (i, dab) in dabs.iter().enumerate() {
            h.run_with_uploads(|encoder, uploads| singleton.inject_stroke(encoder, uploads, 0, std::slice::from_ref(dab), true, true).unwrap());
            h.run_with_uploads(|encoder, uploads| fresh.inject_stroke(encoder, uploads, 0, std::slice::from_ref(dab), true, true).unwrap());
            same(capture(&singleton), capture(&fresh), "reused slot and fresh slot");
            let mut grouped = setup(selected, true);
            h.run_with_uploads(|encoder, uploads| grouped.inject_stroke(encoder, uploads, 0, &dabs[..=i], true, true).unwrap());
            same(capture(&singleton), capture(&grouped), &format!("selected {selected}, prefix {}", i + 1));
            if i + 1 == dabs.len() {
                h.steps(&mut singleton, 0..1, TRANSPORT);
                h.steps(&mut grouped, 0..1, TRANSPORT);
                same(capture(&singleton), capture(&grouped), "next paper tick");
                for tile in tiles {
                    assert!(bake_page(&h, &mut singleton, tile) == bake_page(&h, &mut grouped, tile), "baked tile {tile:?}");
                }
            }
        }
    }
}

#[test]
fn a_ridge_contact_preserves_both_dry_parities_outside_its_ink() {
    let h = Harness::new(true);
    let tiles = [[0, 0], [1, 0]];
    let mut layer = h.layer_in(&tiles, [512, 256]);
    h.steps(&mut layer, 0..2, TRANSPORT);
    let (init, tip, mut dabs) = simple_brush_and_dabs(&[wash([225., 128.], 24.)]).unwrap();
    dabs[0].speed = 1.;
    assert!(layer.touched(&dabs, 2.).contains(&layer.slot(tiles[1]).unwrap()));
    h.run_with_uploads(|encoder, uploads| {
        layer.open_brush(encoder, uploads, 0, &init, tip).unwrap();
        layer.inject_stroke(encoder, uploads, 0, &dabs, true, false).unwrap();
    });
    assert!(h.tile_rgba(&layer, 0, tiles[0]).iter().any(|s| s[0] > 0.));
    assert!(h.tile_rgba(&layer, 0, tiles[1]).iter().all(|s| *s == [0.; 4]));
    h.steps(&mut layer, 2..3, TRANSPORT);
    assert!(h.tile_rgba(&layer, 0, tiles[1]).iter().all(|s| *s == [0.; 4]), "a dry tile keeps zero state when the lattice flips");
}

#[test]
fn coarse_pitch_adapter_tier_and_extent() {
    let pick = |n: &str, ty| { let mut i = wgpu::AdapterInfo::new(ty, wgpu::Backend::Vulkan); i.name = n.into(); pitch_for_adapter(&i) };
    for n in ["Mali-G52 MC2", "Mali-G51", "Mali-G31", "Mali-T880", "Adreno (TM) 512", "Adreno (TM) 610", "PowerVR Rogue GE8320"] {
        assert_eq!(pick(n, wgpu::DeviceType::IntegratedGpu), CellPitch::Coarse);
    }
    for (n, ty) in [("Mali-G57 MC2", wgpu::DeviceType::IntegratedGpu), ("Adreno (TM) 640", wgpu::DeviceType::IntegratedGpu),
        ("Adreno (TM) 735", wgpu::DeviceType::IntegratedGpu), ("Apple M3", wgpu::DeviceType::IntegratedGpu),
        ("NVIDIA GeForce RTX 4090", wgpu::DeviceType::DiscreteGpu), ("Mali-G52 MC2", wgpu::DeviceType::Cpu)] {
        assert_eq!(pick(n, ty), CellPitch::Fine);
    }
    assert_eq!((coarse::doc_coarse([33, 33]), coarse::doc_coarse([256, 256])), ([1, 1], [12, 12]));
}

#[test]
fn coarse_pitch_invariants_overlap_conservation_history_halo_and_contact() {
    let (h, pitch, flat_cap) = (Harness::new(true), CellPitch::Coarse, 0.7 + 0.6 * (1. - 128. / 255.));
    let mut ov = h.layer_at_pitch(pitch, &[[0, 0]], [512, 512]);
    h.set_tile(&ov, [0, 0], |_| prewet(flat_cap + 1., 0.2));
    ov.push_coarse_forces(&[CoarseForce::from_velocity([0., 0.], 1., [1e-3, 0.], 1.)]);
    run_coarse_only(&h, &mut ov);
    assert!((read_coarse_rgba(&h, ov.coarse.meta_texture(), &ov, [0, 0])[12 * 16 + 12][2] - 16. / 25.).abs() < 1e-4);
    h.add(&mut ov, &[[1, 1]]);
    h.set_tile(&ov, [1, 1], |_| prewet(flat_cap + 1., 0.2));
    ov.push_coarse_forces(&[CoarseForce::from_velocity([0., 0.], 1., [1e-3, 0.], 1.)]);
    run_coarse_only(&h, &mut ov);
    assert!((read_coarse_rgba(&h, ov.coarse.meta_texture(), &ov, [0, 0])[12 * 16 + 12][2] - 17. / 25.).abs() < 1e-4);

    let tiles = [[0, 0], [1, 0]];
    let mut live = h.layer_at_pitch(pitch, &tiles, [512, 256]);
    h.set_tile(&live, [0, 0], |_| Cell { state: [1.8, 0.6, 0., 0.1], pops: [0.3; 4], deposit: [0.; 4], word: u32::MAX });
    h.set_tile(&live, [1, 0], |_| Cell { state: [1.5, 0., 0.7, 0.2], pops: [0.25; 4], deposit: [0.; 4], word: u32::MAX });
    let before = h.totals(&live, &tiles);
    h.steps(&mut live, 0..3, TRANSPORT);
    let after = h.totals(&live, &tiles);
    for (&actual, &expected) in after.iter().zip(&before) { assert!((actual - expected).abs() < 1e-3); }
    live.push_coarse_forces(&[CoarseForce::from_velocity([32., 16.], 8., [1.5, 0.2], 1.)]);
    h.steps(&mut live, 3..8, TRANSPORT);
    let after = h.totals(&live, &tiles);
    for (&actual, &expected) in after[1..].iter().zip(&before[1..]) { assert!((actual - expected).abs() < 1e-2); }
    h.assert_mobile_water_fits(&live, &tiles);
    let snap = h.run(|enc| history::Fields::capture(&live, enc));
    let mut rewound = h.run(|enc| snap.restore(&h.r.device, enc, &tiles).unwrap());
    h.steps(&mut live, 8..12, TRANSPORT);
    h.steps(&mut rewound, 8..12, TRANSPORT);
    for tile in tiles { for f in 0..4 { assert_eq!(h.tile_field(&live, f, tile), h.tile_field(&rewound, f, tile)); } }

    let hv = Harness::new(false);
    let bake_clear = |l: &mut WetLayer, rect: crate::PixelRect| {
        let out = page_texture(&hv.r, wgpu::TextureFormat::Rgba32Float);
        hv.run_with_uploads(|e, u| { l.prepare_bake(e, u, &[[0, 0]], |_| rect).unwrap(); l.bake_region(e, [0, 0], None, &out.create_view(&Default::default()), false, rect).unwrap(); });
        float_pixels(&hv.r, &out)
    };
    let mut seam = hv.layer_at_pitch(pitch, &[[0, 0]], [512, 512]);
    hv.set_tile(&seam, [0, 0], |[x, y]| match (x, y) {
        (31, 16) => Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.4, 0.4, 0.4, 0.12], word: 3 },
        (15, 16) => Cell { state: [0.; 4], pops: [0.; 4], deposit: [5., 0., 5., 0.12], word: 3u32 << 22 },
        _ => Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.; 4], word: 0 },
    });
    let mut dry = vec![0u32; 32 * 32 * 2];
    (dry[(16 * 32 + 31) * 2 + 1], dry[(16 * 32 + 15) * 2 + 1]) = (3, 3u32 << 22);
    hv.r.queue.write_texture(slot_copy(seam.dry_cov_texture(), seam.slot([0, 0]).unwrap(), pitch),
        &dry.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>(),
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(32 * 8), rows_per_image: Some(32) }, pitch.slot_extent());
    hv.run_with_uploads(|e, u| seam.prepare(e, u).unwrap());
    let alone = bake_clear(&mut seam, crate::PixelRect::full([PAGE_SIZE; 2]));
    assert!(alone[130 * PAGE_SIZE as usize + 255][3] == 0. && alone.iter().flatten().all(|c| c.is_finite()));
    assert!(alone[133 * PAGE_SIZE as usize + 127][3] > alone[133 * PAGE_SIZE as usize + 128][3] && alone[133 * PAGE_SIZE as usize + 128][3] > 0.);
    hv.add(&mut seam, &[[1, 0]]);
    hv.run_with_uploads(|e, u| seam.prepare(e, u).unwrap());
    let with_empty = bake_clear(&mut seam, crate::PixelRect::full([PAGE_SIZE; 2]));
    assert_eq!(alone, with_empty);
    let rect = crate::PixelRect::new(224, 112, 256, 144);
    let partial = bake_clear(&mut seam, rect);
    for y in rect.min_y()..rect.max_y() { for x in rect.min_x()..rect.max_x() {
        assert_eq!(partial[(y * PAGE_SIZE + x) as usize].map(f32::to_bits), with_empty[(y * PAGE_SIZE + x) as usize].map(f32::to_bits));
    } }

    for p in [CellPitch::Coarse, CellPitch::Fine] {
        let (cell_px, slot) = (p.cell_pixels(), p.slot_cells());
        let expected = 0.001 * cell_px as f32 * 255.;
        for (col, word) in [(3u32, 0xC0C0C0C0u32), (2, 0x30303030)] {
            let mut dilute = h.layer_at_pitch(p, &[[0, 0]], [256, 256]);
            h.set_tile(&dilute, [0, 0], |[x, y]| if (x, y) == (15, 16) {
                Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.001, 0.001, 0.001, 0.12], word }
            } else { Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.; 4], word: 0 } });
            let mut ddry = vec![0u32; (slot * slot * 2) as usize];
            ddry[((16 * slot + 15) * 2 + 1) as usize] = word;
            h.r.queue.write_texture(slot_copy(dilute.dry_cov_texture(), dilute.slot([0, 0]).unwrap(), p),
                &ddry.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>(),
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(slot * 8), rows_per_image: Some(slot) }, p.slot_extent());
            let dout = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
            let full = crate::PixelRect::full([PAGE_SIZE; 2]);
            h.run_with_uploads(|e, u| {
                dilute.prepare(e, u).unwrap();
                dilute.prepare_bake(e, u, &[[0, 0]], |_| full).unwrap();
                dilute.bake_region(e, [0, 0], None, &dout.create_view(&Default::default()), false, full).unwrap();
            });
            let dpx = float_pixels(&h.r, &dout);
            let row = (16 * cell_px + cell_px / 2) as usize * PAGE_SIZE as usize;
            let x0 = (15 * cell_px + col * (cell_px / 4) - 1) as usize;
            let cols: [f32; 4] = std::array::from_fn(|i| dpx[row + x0 + i][3] * 255.);
            let total: f32 = cols.iter().sum();
            assert!((total - expected).abs() < 0.02, "dilute conservation ({p:?}, col={col}): {cols:?} sum={total}");
            if p == CellPitch::Coarse {
                assert!(cols[2] > cols[3] && cols[1] > cols[0], "dilute rim taper (col={col}): {cols:?}");
            }
        }
    }

    let base_tex = page_texture(&hv.r, wgpu::TextureFormat::Rgba32Float);
    let base_px = vec![[0.42f32, 0.42, 0.42, 0.70]; (PAGE_SIZE * PAGE_SIZE) as usize];
    hv.r.queue.write_texture(base_tex.as_image_copy(),
        &base_px.iter().flatten().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>(),
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(PAGE_SIZE * 16), rows_per_image: Some(PAGE_SIZE) },
        wgpu::Extent3d { width: PAGE_SIZE, height: PAGE_SIZE, depth_or_array_layers: 1 });
    let base_view = base_tex.create_view(&Default::default());
    for p in [CellPitch::Fine, CellPitch::Coarse] {
        let mut l = hv.layer_at_pitch(p, &[[0, 0]], [256, 256]);
        let out = page_texture(&hv.r, wgpu::TextureFormat::Rgba32Float);
        let full = crate::PixelRect::full([PAGE_SIZE; 2]);
        hv.run_with_uploads(|e, u| { l.prepare_bake(e, u, &[[0, 0]], |_| full).unwrap(); l.bake_region(e, [0, 0], Some(&base_view), &out.create_view(&Default::default()), true, full).unwrap(); });
        let px = float_pixels(&hv.r, &out)[0][0];
        if p == CellPitch::Coarse {
            assert_eq!(px.to_bits(), 0.42f32.to_bits(), "Coarse alpha-lock unit-t bypass");
        } else {
            assert!(px.to_bits() != 0.42f32.to_bits() && (px - 0.42f32).abs() <= 2. * f32::EPSILON, "Fine alpha-lock runs 4px path: {:#x}", px.to_bits());
        }
    }

    let mut sel_layer = h.layer_at_pitch(pitch, &[[0, 0]], [256, 256]);
    let mut mask = vec![0u8; 256 * 256];
    mask[128 * 256 + 128] = 255;
    for y in 128..136 { for x in 136..144 { mask[y * 256 + x] = 255; } }
    let bytes: Vec<u8> = [0u32, 0, 256, 256, 0, 2, 0, 0].into_iter().flat_map(u32::to_le_bytes).chain(mask).collect();
    let sel = h.r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: &bytes, usage: wgpu::BufferUsages::STORAGE });
    sel_layer.select(Some(&sel));
    let style = layer_render::DabStyle::for_brush(&layer_core::default_brush(layer_core::DefaultBrushPreset::WatercolorWash), layer_core::StrokeTool::Brush);
    let mut pen = crate::tests::test_dab([136., 132.], [0.2, 0.3, 0.8, 1.], 1.0);
    (pen.radii, pen.contact[0]) = ([48.; 2], 1.0);
    let (mut rec, init, tip) = wet::StrokeRecord::open(&pen, &style, pitch);
    let dab = rec.advance(&pen, &style).unwrap().0;
    h.run_with_uploads(|e, u| { sel_layer.open_brush(e, u, 0, &init, tip).unwrap(); sel_layer.inject_stroke(e, u, 0, &[dab], false, false).unwrap(); });
    let cells = h.tile_rgba(&sel_layer, 0, [0, 0]);
    assert!((cells[16 * 32 + 16][0] / cells[16 * 32 + 17][0] - 1.0 / 64.0).abs() < 2e-3);

    let mut small_mask = vec![0u8; 256 * 256];
    small_mask[128 * 256 + 128] = 255;
    for y in 128..130 { for x in 134..136 { small_mask[y * 256 + x] = 255; } }
    let sbytes: Vec<u8> = [0u32, 0, 256, 256, 0, 2, 0, 0].into_iter().flat_map(u32::to_le_bytes).chain(small_mask).collect();
    let ssel = h.r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: &sbytes, usage: wgpu::BufferUsages::STORAGE });
    let mut dstyle = layer_render::DabStyle::for_brush(&layer_core::default_brush(layer_core::DefaultBrushPreset::WatercolorDetail), layer_core::StrokeTool::Brush);
    dstyle.diameter = 4.;
    let dose_at = |x: f32| {
        let mut l = h.layer_at_pitch(pitch, &[[0, 0]], [256, 256]);
        l.select(Some(&ssel));
        let mut p = crate::tests::test_dab([x, 129.], [0.2, 0.3, 0.8, 1.], 1.0);
        (p.radii, p.contact[0]) = ([2.; 2], 1.0);
        let (mut r, init, tip) = wet::StrokeRecord::open(&p, &dstyle, pitch);
        let d = r.advance(&p, &dstyle).unwrap().0;
        h.run_with_uploads(|e, u| { l.open_brush(e, u, 0, &init, tip).unwrap(); l.inject_stroke(e, u, 0, &[d], false, false).unwrap(); });
        (h.tile_rgba(&l, 0, [0, 0])[16 * 32 + 16][0], h.words(&l, [0, 0])[16 * 32 + 16])
    };
    let ((w_one, m_one), (w_four, m_four)) = (dose_at(129.), dose_at(135.));
    assert!(w_one > 0. && (w_four / w_one - 4.0).abs() < 0.15, "small-brush orientation dose: {w_one} vs {w_four}");
    assert!((m_one & 3) != 0 && ((m_four >> 6) & 3) != 0, "coverage words: {m_one:#x}, {m_four:#x}");
}

#[test]
fn coarse_packed_bake_matches_direct_across_subcell_phases_ramps_seams_corners_and_selection() {
    let pitch = CellPitch::Coarse;
    let h = Harness::new(false);
    let compare = |l: &mut WetLayer, tile: [u32; 2], rect: crate::PixelRect| {
        let out_p = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
        let out_d = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
        h.run_with_uploads(|e, u| {
            l.prepare_bake(e, u, &[tile], |_| rect).unwrap();
            l.bake_region(e, tile, None, &out_p.create_view(&Default::default()), false, rect).unwrap();
            l.bake_region_direct(e, tile, None, &out_d.create_view(&Default::default()), false, rect).unwrap();
        });
        let packed = float_pixels(&h.r, &out_p);
        let direct = float_pixels(&h.r, &out_d);
        let mut worst = (0.0_f32, 0u32, 0u32, [0.; 4], [0.; 4]);
        for (i, (&a, &b)) in packed.iter().zip(&direct).enumerate() {
            let d = a.iter().zip(b).map(|(x, y)| (x - y).abs()).fold(0.0_f32, f32::max);
            if d > worst.0 { worst = (d, i as u32 % PAGE_SIZE, i as u32 / PAGE_SIZE, a, b); }
        }
        (packed, direct, worst)
    };
    let write_dry = |l: &WetLayer, tile: [u32; 2], dry: &[u32]| {
        h.r.queue.write_texture(slot_copy(l.dry_cov_texture(), l.slot(tile).unwrap(), pitch),
            &dry.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>(),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(32 * 8), rows_per_image: Some(32) }, pitch.slot_extent());
    };
    let full = crate::PixelRect::full([PAGE_SIZE; 2]);

    let mut phases = h.layer_at_pitch(pitch, &[[0, 0]], [256, 256]);
    assert_eq!(phases.bytes(), WetLayer::atlas_bytes([256, 256], &[[0, 0]], pitch));
    let mut dry = vec![0u32; 32 * 32 * 2];
    let mut words = vec![0u32; 32 * 32];
    for y in 0..32u32 {
        for x in 0..32u32 {
            let idx = y * 32 + x;
            let (mut word, mut cword) = (0u32, 0u32);
            for bit in 0..16u32 {
                let l = (idx + bit * 3 + x) & 3;
                let c = ((idx * 5 + bit) & 3).min(l);
                word |= l << (2 * bit);
                cword |= c << (2 * bit);
            }
            words[idx as usize] = word;
            dry[(idx * 2 + 1) as usize] = cword;
        }
    }
    h.set_tile(&phases, [0, 0], |[x, y]| Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.05, 0.2, 0.4, 0.12], word: words[(y * 32 + x) as usize] });
    write_dry(&phases, [0, 0], &dry);
    h.run_with_uploads(|e, u| phases.prepare(e, u).unwrap());
    let (_, _, phase_diff) = compare(&mut phases, [0, 0], full);
    assert!(phase_diff.0 < 1e-5, "4-phase RGBA8Unorm subcell recovery matches direct taps: worst={phase_diff:?}");

    let mut ramp = h.layer_at_pitch(pitch, &[[0, 0], [1, 0], [1, 1]], [512, 512]);
    let mut dry_w = vec![0u32; 32 * 32 * 2];
    let mut dry_e = vec![0u32; 32 * 32 * 2];
    let mut dry_se = vec![0u32; 32 * 32 * 2];
    for y in 0..32usize {
        for x in 0..32usize {
            let idx = y * 32 + x;
            dry_w[idx * 2] = if y >= 16 { ((x as f32 / 31.0) * 0.8).to_bits() } else { 0 };
            dry_w[idx * 2 + 1] = if x == 31 && y >= 24 { 0xC0C0C0C0 } else { 0 };
            dry_e[idx * 2] = if x == 0 && y >= 16 { 0.42f32.to_bits() } else { 0 };
            dry_e[idx * 2 + 1] = if x == 0 && y == 31 { 0xFFFF0000 } else { 0 };
            dry_se[idx * 2 + 1] = if x == 0 && y == 0 { 0x000000FF } else { 0 };
        }
    }
    h.set_tile(&ramp, [0, 0], |[x, y]| {
        let w = if y < 16 { (x as f32 / 31.0) * 1.4 } else { 0.0 };
        Cell { state: [w, 0.4 * w, 0.1 * w, 0.8 * w], pops: [0.; 4], deposit: [0.25, 0.1, 0.35, 0.25 * (x as f32 / 31.0)], word: if x >= 4 { u32::MAX } else { 0 } }
    });
    h.set_tile(&ramp, [1, 0], |[x, y]| {
        Cell { state: [if x == 0 && y < 16 { 0.55 } else { 0.0 }, 0.2, 0.3, 0.1], pops: [0.; 4], deposit: [0.1, 0.2, 0.15, 0.1], word: if x == 0 { u32::MAX } else { 0 } }
    });
    h.set_tile(&ramp, [1, 1], |[x, y]| {
        Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.3, 0.05, 0.2, 0.15], word: if x == 0 && y == 0 { u32::MAX } else { 0 } }
    });
    write_dry(&ramp, [0, 0], &dry_w);
    write_dry(&ramp, [1, 0], &dry_e);
    write_dry(&ramp, [1, 1], &dry_se);
    h.run_with_uploads(|e, u| ramp.prepare(e, u).unwrap());
    for tile in [[0, 0], [1, 0], [1, 1]] {
        let (_, _, diff) = compare(&mut ramp, tile, full);
        assert!(diff.0 < 0.005, "tile {tile:?} faint ramp + dilute seam + absent-south neighbour worst={diff:?}");
    }
    let partial_rect = crate::PixelRect::new(16, 16, 96, 80);
    let (p_rect, d_rect, rect_diff) = compare(&mut ramp, [0, 0], partial_rect);
    assert!(rect_diff.0 < 0.005, "partial dirty rect worst={rect_diff:?}");
    assert!(p_rect.iter().zip(&d_rect).enumerate().all(|(i, (a, b))| {
        let (x, y) = (i as u32 % PAGE_SIZE, i as u32 / PAGE_SIZE);
        let inside = x >= partial_rect.min_x() && x < partial_rect.max_x() && y >= partial_rect.min_y() && y < partial_rect.max_y();
        inside || (*a == [0.; 4] && *b == [0.; 4])
    }));

    let mut corner = h.layer_at_pitch(pitch, &[[0, 0]], [101, 103]);
    let mut cdry = vec![0u32; 32 * 32 * 2];
    for idx in 0..32 * 32 {
        cdry[idx * 2] = 0.45f32.to_bits();
        cdry[idx * 2 + 1] = 0xFFFFFFFF;
    }
    h.set_tile(&corner, [0, 0], |_| Cell { state: [1.1, 0.5, 0.2, 0.7], pops: [0.; 4], deposit: [0.3, 0.2, 0.4, 0.5], word: u32::MAX });
    write_dry(&corner, [0, 0], &cdry);
    h.run_with_uploads(|e, u| corner.prepare(e, u).unwrap());
    let (cp, cd, corner_diff) = compare(&mut corner, [0, 0], full);
    assert!(corner_diff.0 < 0.005, "partial-extent canvas corner worst={corner_diff:?}");
    assert_eq!(cp[103 * PAGE_SIZE as usize + 101], [0.; 4]);
    assert_eq!(cd[103 * PAGE_SIZE as usize + 101], [0.; 4]);

    let mut mask = vec![255u8; 256 * 256];
    mask[64 * 256 + 64] = 0;
    for y in 80..88 { for x in 80..88 { mask[y * 256 + x] = 0; } }
    mask[83 * 256 + 83] = 255;
    let sbytes: Vec<u8> = [0u32, 0, 256, 256, 0, 2, 0, 0].into_iter().flat_map(u32::to_le_bytes).chain(mask).collect();
    let sel = h.r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: &sbytes, usage: wgpu::BufferUsages::STORAGE });
    phases.select(Some(&sel));
    let (sp, sd, sel_diff) = compare(&mut phases, [0, 0], full);
    assert!(sel_diff.0 < 1e-5, "partial selection hole/island worst={sel_diff:?}");
    assert_eq!(sp[64 * PAGE_SIZE as usize + 64][3], 0.0, "single-pixel selection hole stays clear");
    assert!(sp[83 * PAGE_SIZE as usize + 83][3] > 0.0 && sd[83 * PAGE_SIZE as usize + 83][3] > 0.0, "single-pixel selection island paints");

    h.add(&mut ramp, &[[0, 1]]);
    h.run_with_uploads(|e, u| ramp.prepare(e, u).unwrap());
    let (np, nd, new_diff) = compare(&mut ramp, [0, 1], full);
    assert!(new_diff.0 < 0.005, "newly admitted empty tile [0, 1] seam/corner matches direct: worst={new_diff:?}");
    assert!(np[0..PAGE_SIZE as usize].iter().chain(nd[0..PAGE_SIZE as usize].iter()).any(|p| p[3] > 0.01));
}

#[test]
fn tight_body_culling_covers_all_tip_shapes_both_pitches_and_inner_suction_ring() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    use layer_render::DabStyle;

    let h = Harness::new(true);
    let extent = [512, 512];
    let tiles = [[0, 0], [1, 0], [0, 1], [1, 1]];
    let mut sel_mask = vec![255u8; 512 * 512];
    for y in 0..512usize {
        for x in 0..512usize {
            if x > 268 && y > 268 {
                sel_mask[y * 512 + x] = 128;
            }
        }
    }
    let sbytes: Vec<u8> = [0u32, 0, 512, 512, 0, 2, 0, 0].into_iter().flat_map(u32::to_le_bytes).chain(sel_mask).collect();
    let sel_buf = h.r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None, contents: &sbytes, usage: wgpu::BufferUsages::STORAGE,
    });
    let presets = [
        (DefaultBrushPreset::WatercolorWash, 220.0f32),
        (DefaultBrushPreset::FlatWash, 220.0),
        (DefaultBrushPreset::Filbert, 200.0),
        (DefaultBrushPreset::Mop, 220.0),
        (DefaultBrushPreset::Rigger, 140.0),
    ];
    let angle = 0.62f32;
    let rot = [angle.cos(), angle.sin()];
    for pitch in [CellPitch::Fine, CellPitch::Coarse] {
        let cells = pitch.slot_cells() as usize;
        for (preset, diameter) in presets {
            let mut brush = layer_core::default_brush(preset);
            brush.diameter = diameter;
            if let Some(t) = brush.transport.as_mut() { t.water_load = 1.0; }
            let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
            let mut layer = h.layer_at_pitch(pitch, &tiles, extent);
            layer.select(Some(&sel_buf));
            let mut raw = Vec::new();
            for step in 0..4 {
                let f = step as f32;
                let mut d = crate::tests::test_dab([196.0 + 36.0 * f, 204.0 + 32.0 * f], [0.05, 0.12, 0.55, 1.0], 0.85);
                d.radii = [0.5 * diameter, 0.5 * diameter];
                d.rotation = rot;
                d.motion = if step == 0 { [0.0, 0.0] } else { [36.0, 32.0] };
                d.contact = [0.85, 0.25, rot[0], rot[1]];
                d.previous_contact = [1.0 / 60.0, 0.85, 0.25, 0.20];
                raw.push(d);
            }
            let (mut rec, init, tip) = super::wet::StrokeRecord::open(&raw[0], &style, pitch);
            let gpu: Vec<_> = raw.iter().filter_map(|d| rec.advance(d, &style).map(|(g, _)| g)).collect();
            let mut ordered_layer = h.layer_at_pitch(pitch, &tiles, extent);
            ordered_layer.select(Some(&sel_buf));
            h.run_with_uploads(|enc, uploads| {
                layer.open_brush(enc, uploads, 0, &init, tip).unwrap();
                layer.inject_stroke(enc, uploads, 0, &gpu, true, true).unwrap();
                ordered_layer.open_brush(enc, uploads, 0, &init, tip).unwrap();
                for dab in &gpu {
                    ordered_layer.inject_stroke(enc, uploads, 0, std::slice::from_ref(dab), true, true).unwrap();
                }
            });
            assert_all_eight_outputs_match(&h, &layer, &ordered_layer, &tiles, 0, &format!("tight_body {preset:?} {pitch:?}"));
            let corner_water: f32 = tiles.iter().map(|&t| h.tile_rgba(&layer, 0, t).iter().map(|c| c[0]).sum::<f32>()).sum();
            assert!(corner_water > 1.0, "{preset:?} {pitch:?} deposited water across corner");
            let counts = ordered_layer.contact_list_counts(&h.r.device, &h.r.queue);
            assert!(counts[1] > 0 && counts[1] <= counts[0], "{preset:?} {pitch:?} body={} contact={}", counts[1], counts[0]);
            if matches!(preset, DefaultBrushPreset::FlatWash | DefaultBrushPreset::WatercolorWash) {
                assert!(counts[1] < counts[0], "{preset:?} {pitch:?} tight body must cull blocks: body={} contact={}", counts[1], counts[0]);
            }

            let mut thirsty = layer_core::default_brush(preset);
            thirsty.diameter = diameter;
            if let Some(t) = thirsty.transport.as_mut() { t.water_load = 0.05; }
            let thirsty_style = DabStyle::for_brush(&thirsty, StrokeTool::Brush);
            let mut wet_layer = h.layer_at_pitch(pitch, &tiles, extent);
            wet_layer.select(Some(&sel_buf));
            for tile in tiles {
                h.set_tile(&wet_layer, tile, |_| Cell {
                    state: [1.8, 0.35, 0.20, 0.10], pops: [0.22; 4], deposit: [0.05, 0.05, 0.05, 1.0], word: u32::MAX,
                });
            }
            let mut d0 = crate::tests::test_dab([256.0, 256.0], [0.4, 0.1, 0.1, 1.0], 0.9);
            d0.radii = [0.5 * diameter, 0.5 * diameter];
            d0.rotation = rot;
            d0.motion = [24.0 * rot[0], 24.0 * rot[1]];
            d0.contact = [0.9, 0.25, rot[0], rot[1]];
            d0.previous_contact = [1.0 / 60.0, 0.9, 0.25, 0.20];
            let (mut trec, tinit, ttip) = super::wet::StrokeRecord::open(&d0, &thirsty_style, pitch);
            let (tdab, _) = trec.advance(&d0, &thirsty_style).unwrap();
            h.run_with_uploads(|enc, uploads| {
                wet_layer.open_brush(enc, uploads, 0, &tinit, ttip).unwrap();
                wet_layer.inject_stroke(enc, uploads, 0, &[tdab], false, false).unwrap();
            });
            let mut inner_ring_uptake = 0.0f32;
            let r_contact = tdab.contact_reach_cells;
            let centre_cell = tdab.centre;
            let body_blocks: std::collections::BTreeSet<u32> = wet_layer.contact_list_keys(&h.r.device, &h.r.queue, LIST_BODY).into_iter().collect();
            for tile in tiles {
                let s = wet_layer.slot(tile).unwrap();
                let after = h.tile_rgba(&wet_layer, 0, tile);
                for ly in 0..cells {
                    for lx in 0..cells {
                        let bkey = (s << 6) | (((ly / 8) as u32) << 3) | ((lx / 8) as u32);
                        if body_blocks.contains(&bkey) { continue; }
                        let gx = tile[0] as f32 * cells as f32 + lx as f32;
                        let gy = tile[1] as f32 * cells as f32 + ly as f32;
                        let dist = ((gx - centre_cell[0]).powi(2) + (gy - centre_cell[1]).powi(2)).sqrt();
                        let idx = ly * cells + lx;
                        if dist <= r_contact && after[idx][0] < 1.8 - 1e-4 {
                            inner_ring_uptake += 1.8 - after[idx][0];
                        }
                    }
                }
            }
            if matches!(preset, DefaultBrushPreset::FlatWash | DefaultBrushPreset::WatercolorWash | DefaultBrushPreset::Filbert) {
                assert!(inner_ring_uptake > 0.01, "{preset:?} {pitch:?} inner suction ring lost water uptake: {inner_ring_uptake}");
            }
        }
    }
}

#[test]
fn half_load_round_wash_preserves_inner_ring_suction_pickup() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    use layer_render::DabStyle;

    let h = Harness::new(true);
    let tiles = [[0, 0]];
    let extent = [256, 256];
    let mut full_body_sim = include_str!("sim.wgsl").to_owned();
    let sig = "fn tight_body_block_hit(b: BodyTest, centre: vec2<f32>) -> bool {";
    let start = full_body_sim.find(sig).unwrap() + sig.len();
    let end = start + full_body_sim[start..].find("\n}").unwrap();
    full_body_sim.replace_range(start..end, " return true;");
    let ref_p = Arc::new(Pipelines::with_sim(&h.r.device, &h.r.queue, &full_body_sim, CellPitch::Fine));
    let old_suction_sim = include_str!("sim.wgsl").replace("exchange_suction(bslot)", "suction");
    let old_p = Arc::new(Pipelines::with_sim(&h.r.device, &h.r.queue, &old_suction_sim, CellPitch::Fine));
    pollster::block_on(h.r.device.compilation().unwrap().prepare_all(ref_p.kernels())).unwrap();
    pollster::block_on(h.r.device.compilation().unwrap().prepare_all(old_p.kernels())).unwrap();

    let mut brush = layer_core::default_brush(DefaultBrushPreset::WatercolorWash);
    brush.diameter = 210.0;
    let transport = brush.transport.as_mut().unwrap();
    transport.capacity = 0.01;
    transport.water_load = 0.5;
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let mut d = crate::tests::test_dab([128.0, 128.0], [0.15, 0.45, 0.85, 1.0], 0.54);
    d.radii = [105.0, 105.0];
    d.motion = [0.0, 0.0];
    d.contact = [1.0, 0.0, 0.0, 1.0];
    d.previous_contact = [1.0 / 240.0, 1.0, 0.0, 0.0];
    let (mut rec, init, tip) = super::wet::StrokeRecord::open(&d, &style, CellPitch::Fine);
    let (dab, _) = rec.advance(&d, &style).unwrap();
    assert_eq!(init.wp[0], 0.5 * init.tip_cap[3], "opening water must sit on exact half-load boundary");

    let mut actual = h.layer_in(&tiles, extent);
    let mut expected = h.layer_with(ref_p, &tiles, extent);
    let mut broken = h.layer_with(old_p, &tiles, extent);
    for layer in [&mut actual, &mut expected, &mut broken] {
        h.set_tile(layer, [0, 0], |_| Cell {
            state: [4.0, 0.8, 0.4, 0.2], pops: [4.0 / 6.0; 4], deposit: [0.2, 0.1, 0.05, 2.0], word: u32::MAX,
        });
        h.run_with_uploads(|enc, uploads| {
            layer.open_brush(enc, uploads, 0, &init, tip).unwrap();
            layer.inject_stroke(enc, uploads, 0, &[dab], false, false).unwrap();
        });
    }
    let slot = actual.slot([0, 0]).unwrap();
    let body_blocks: std::collections::BTreeSet<u32> = actual.contact_list_keys(&h.r.device, &h.r.queue, LIST_BODY).into_iter().collect();
    let (probe_x, probe_y) = (7u32, 47u32);
    let probe_block = (slot << 6) | ((probe_y / 8) << 3) | (probe_x / 8);
    assert!(!body_blocks.contains(&probe_block), "cell (7,47) must lie outside LIST_BODY");
    for field in 0..3 {
        let a = h.tile_rgba(&actual, field, [0, 0]);
        let e = h.tile_rgba(&expected, field, [0, 0]);
        assert_eq!(
            a.iter().map(|c| c.map(f32::to_bits)).collect::<Vec<_>>(),
            e.iter().map(|c| c.map(f32::to_bits)).collect::<Vec<_>>(),
            "half-load field {field} differed from circle-body parent",
        );
    }
    let probe_e = h.tile_rgba(&expected, 0, [0, 0])[47 * 64 + 7];
    let probe_b = h.tile_rgba(&broken, 0, [0, 0])[47 * 64 + 7];
    if probe_e[0] < 4.0 {
        assert_eq!(probe_b[0], 4.0, "selector-only guard must miss half-load inner-ring uptake");
    }
    assert_eq!(
        read_brush_record(&h, &actual, 0).iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
        read_brush_record(&h, &expected, 0).iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
        "half-load brush record differed from circle-body parent",
    );
}

#[test]
fn disjoint_ridges_ignore_prior_span_drive_and_bead_publishes_without_ridge() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    use layer_render::DabStyle;

    let h = Harness::new(true);
    let extent = [512, 256];
    let tiles = [[0, 0], [1, 0]];
    let mut brush = layer_core::default_brush(DefaultBrushPreset::WatercolorWash);
    brush.diameter = 128.0;
    if let Some(t) = brush.transport.as_mut() { t.water_load = 1.0; }
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);

    let read_act = |layer: &WetLayer, tile: [u32; 2], pitch: CellPitch| -> Vec<f32> {
        let s = layer.slot(tile).unwrap();
        let side = pitch.slot_cells();
        let origin = wgpu::Origin3d { x: (s % ATLAS_SLOTS) * side, y: (s / ATLAS_SLOTS) * side, z: 0 };
        let raw = h.read_region(wgpu::TexelCopyTextureInfo { origin, ..layer.atlas.act_r32.texture.as_image_copy() }, pitch.slot_extent());
        raw.as_chunks::<4>().0.iter().map(|&b| f32::from_le_bytes(b)).collect()
    };

    for pitch in [CellPitch::Fine, CellPitch::Coarse] {
        let px = pitch.cell_pixels() as f32;
        let side = pitch.slot_cells() as usize;
        let seam_px = side as f32 * px;
        let fill_receding = |layer: &WetLayer| {
            for tile in tiles {
                let codes = h.link_codes(layer, tile);
                h.set_tile(layer, tile, |[x, y]| {
                    let lx = (x - tile[0] * pitch.slot_cells()) as usize;
                    let ly = (y - tile[1] * pitch.slot_cells()) as usize;
                    let cap = 0.7 + 0.6 * (codes[ly * side + lx] & 255) as f32 / 255.0;
                    let w = cap + 0.1;
                    let g = x as f32 * 0.01 + y as f32 * 0.005;
                    Cell { state: [w, 0.3 + g, 0.2, 0.4], pops: [w / 6.0; 4], deposit: [0.1, 0.1, 0.1, 1.8], word: u32::MAX }
                });
            }
        };
        let make_dab = |cx_px: f32, cy_px: f32| {
            let mut d = crate::tests::test_dab([cx_px, cy_px], [0.05, 0.10, 0.55, 1.0], 0.9);
            d.radii = [64.0, 64.0];
            d.motion = [0.0, 28.0];
            d.contact = [0.9, 0.0, 0.0, 1.0];
            d.previous_contact = [1.0 / 60.0, 0.9, 0.0, 0.34];
            let (mut rec, init, tip) = super::wet::StrokeRecord::open(&d, &style, pitch);
            let (gd, _) = rec.advance(&d, &style).unwrap();
            (init, tip, gd)
        };
        let (init1, tip1, dab1) = make_dab(seam_px - 8.0 * px, 128.0);
        let rb_s = dab1.rb.max(1.0 / pitch.scale_f32());
        let cx2_px = (side as f32 + 1.15 * rb_s - 0.3 + 0.5) * px;
        let (init2, tip2, dab2) = make_dab(cx2_px, 128.0);

        let no_own_guard_sim = include_str!("sim.wgsl").replace(
            "let magnitude = bitcast<f32>(select(0u, raw_mag, (displacement_group(index, local) & 2u) != 0u));",
            "let magnitude = bitcast<f32>(raw_mag);",
        );
        let no_nb_guard_sim = include_str!("sim.wgsl").replace(
            "let neighbour_mag = bitcast<f32>(select(0u, neighbour_bits, valid & nb_has_ridge));",
            "let neighbour_mag = bitcast<f32>(select(0u, neighbour_bits, valid));",
        );
        let no_own_p = Arc::new(Pipelines::with_sim(&h.r.device, &h.r.queue, &no_own_guard_sim, pitch));
        let no_nb_p = Arc::new(Pipelines::with_sim(&h.r.device, &h.r.queue, &no_nb_guard_sim, pitch));
        pollster::block_on(h.r.device.compilation().unwrap().prepare_all(no_own_p.kernels())).unwrap();
        pollster::block_on(h.r.device.compilation().unwrap().prepare_all(no_nb_p.kernels())).unwrap();

        let mut stale = h.layer_at_pitch(pitch, &tiles, extent);
        let mut clean = h.layer_at_pitch(pitch, &tiles, extent);
        let mut broken_own = h.layer_with(no_own_p, &tiles, extent);
        let mut broken_nb = h.layer_with(no_nb_p, &tiles, extent);
        for layer in [&mut stale, &mut clean, &mut broken_own, &mut broken_nb] {
            h.run_with_uploads(|enc, uploads| layer.prepare(enc, uploads).unwrap());
        }
        for layer in [&mut stale, &mut broken_own, &mut broken_nb] {
            fill_receding(layer);
            h.run_with_uploads(|enc, uploads| {
                layer.open_brush(enc, uploads, 0, &init1, tip1).unwrap();
                layer.inject_stroke(enc, uploads, 0, &[dab1], true, false).unwrap();
            });
        }
        let span1_left_seam_max = (0..side).map(|y| read_act(&stale, [0, 0], pitch)[y * side + (side - 1)].abs()).fold(0.0f32, f32::max);
        assert!(span1_left_seam_max > 1e-3, "{pitch:?} span 1 must produce nonzero ridge magnitude at seam: {span1_left_seam_max}");

        let seeded: Vec<_> = tiles.iter().map(|&t| {
            fill_receding(&clean);
            h.tile_rgba(&clean, 0, t)
        }).collect();
        for layer in [&mut stale, &mut clean, &mut broken_own, &mut broken_nb] {
            fill_receding(layer);
            h.run_with_uploads(|enc, uploads| {
                layer.open_brush(enc, uploads, 0, &init2, tip2).unwrap();
                layer.inject_stroke(enc, uploads, 0, &[dab2], true, false).unwrap();
            });
        }
        let left_slot = stale.slot([0, 0]).unwrap();
        let fields_keys: std::collections::BTreeSet<u32> = stale.contact_list_keys(&h.r.device, &h.r.queue, LIST_FIELDS).into_iter().collect();
        let seam_col_block = (side / 8 - 1) as u32;
        assert!((0..(side / 8) as u32).all(|by| !fields_keys.contains(&((left_slot << 6) | (by << 3) | seam_col_block))),
            "{pitch:?} span 2 LIST_FIELDS must exclude left seam blocks so span 1 act_r32 stays stale");
        let span2_right_seam_max = (0..side).map(|y| read_act(&clean, [1, 0], pitch)[y * side].abs()).fold(0.0f32, f32::max);
        assert!(span2_right_seam_max > 1e-3, "{pitch:?} span 2 must produce nonzero ridge magnitude at seam: {span2_right_seam_max}");

        let mut moved_across_seam = false;
        let mut own_leaked = false;
        let mut nb_leaked = false;
        for (ti, &tile) in tiles.iter().enumerate() {
            let s_stale = h.tile_rgba(&stale, 0, tile);
            let s_clean = h.tile_rgba(&clean, 0, tile);
            assert_eq!(
                s_stale.iter().map(|c| c.map(f32::to_bits)).collect::<Vec<_>>(),
                s_clean.iter().map(|c| c.map(f32::to_bits)).collect::<Vec<_>>(),
                "stale act_r32 leaked into disjoint ridge at {pitch:?} tile {tile:?}",
            );
            let p_stale = h.tile_rgba(&stale, 1, tile);
            let p_clean = h.tile_rgba(&clean, 1, tile);
            assert_eq!(
                p_stale.iter().map(|c| c.map(f32::to_bits)).collect::<Vec<_>>(),
                p_clean.iter().map(|c| c.map(f32::to_bits)).collect::<Vec<_>>(),
                "stale act_r32 leaked into pops at {pitch:?} tile {tile:?}",
            );
            if h.tile_rgba(&broken_own, 0, tile).iter().zip(&s_clean).any(|(a, b)| a.map(f32::to_bits) != b.map(f32::to_bits)) {
                own_leaked = true;
            }
            if h.tile_rgba(&broken_nb, 0, tile).iter().zip(&s_clean).any(|(a, b)| a.map(f32::to_bits) != b.map(f32::to_bits)) {
                nb_leaked = true;
            }
            if tile == [0, 0] {
                for y in 0..side {
                    if (s_clean[y * side + (side - 1)][0] - seeded[ti][y * side + (side - 1)][0]).abs() > 1e-4 {
                        moved_across_seam = true;
                    }
                }
            }
        }
        assert!(moved_across_seam, "{pitch:?} ridge did not reach tile seam receiver");
        assert!(own_leaked, "{pitch:?} removing own-load guard must change result");
        assert!(nb_leaked, "{pitch:?} removing neighbour-load guard must change result");

        let before_left: f32 = h.tile_rgba(&stale, 0, [0, 0]).iter().map(|c| c[0]).sum();
        let before_right: f32 = h.tile_rgba(&stale, 0, [1, 0]).iter().map(|c| c[0]).sum();
        let bead = wet::LastPatch {
            centre: [seam_px / px - 1.0, 128.0 / px], axis: [1., 0.], width: 8.0 / (px / 4.0), length: 14.0 / (px / 4.0),
            elong: 0., reach: 14.0 / (px / 4.0), bend: [0.14, 0.], speed: 0., pressure: 1., absorbance: [0.2, 0.3, 0.4], pitch,
        };
        let mut binit = init1;
        binit.tip_cap[3] = 100.0;
        binit.wp[0] = 120.0;
        h.run_with_uploads(|enc, uploads| {
            stale.open_brush(enc, uploads, 0, &binit, tip1).unwrap();
            stale.apply_bead(enc, uploads, &bead, 1.0, 0).unwrap();
        });
        let after_left: f32 = h.tile_rgba(&stale, 0, [0, 0]).iter().map(|c| c[0]).sum();
        let after_right: f32 = h.tile_rgba(&stale, 0, [1, 0]).iter().map(|c| c[0]).sum();
        assert!(after_left > before_left + 1.0 && after_right > before_right + 1.0,
            "{pitch:?} bead failed to publish across tile seam without ridge: left {} -> {}, right {} -> {}",
            before_left, after_left, before_right, after_right);
    }
}

fn without_water_mask_culling() -> String {
    include_str!("sim.wgsl")
        .replace(
            "let free_w = vec2<u32>(tile_flags_ro[4u * stride + index], tile_flags_ro[5u * stride + index]);",
            "let free_w = vec2<u32>(0xffffffffu, 0xffffffffu);",
        )
        .replace(
            "let any_w = vec2<u32>(tile_flags_ro[6u * stride + index], tile_flags_ro[7u * stride + index]);",
            "let any_w = vec2<u32>(0xffffffffu, 0xffffffffu);",
        )
}

#[test]
fn water_mask_culling_matches_unculled_across_lattice_carry_and_bead() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    use layer_render::DabStyle;

    let h = Harness::new(true);
    let unculled_sim = without_water_mask_culling();
    let look = Look::default();

    let mut thirsty = layer_core::default_brush(DefaultBrushPreset::WatercolorWash);
    thirsty.diameter = 140.0;
    if let Some(t) = thirsty.transport.as_mut() { t.water_load = 0.05; }
    let thirsty_style = DabStyle::for_brush(&thirsty, StrokeTool::Brush);

    let assert_same = |actual: &WetLayer, expected: &WetLayer, tiles: &[[u32; 2]], label: &str| {
        for &tile in tiles {
            for field in 0..3 {
                let a = h.tile_rgba(actual, field, tile);
                let e = h.tile_rgba(expected, field, tile);
                assert_eq!(
                    a.iter().map(|c| c.map(f32::to_bits)).collect::<Vec<_>>(),
                    e.iter().map(|c| c.map(f32::to_bits)).collect::<Vec<_>>(),
                    "{label}: field {field} tile {tile:?} differed from unculled",
                );
            }
        }
        assert_eq!(
            read_brush_record(&h, actual, 0).iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
            read_brush_record(&h, expected, 0).iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
            "{label}: brush record differed from unculled",
        );
    };

    for pitch in [CellPitch::Fine, CellPitch::Coarse] {
        let ref_p = Arc::new(Pipelines::with_sim(&h.r.device, &h.r.queue, &unculled_sim, pitch));
        pollster::block_on(h.r.device.compilation().unwrap().prepare_all(ref_p.kernels())).unwrap();
        let px = pitch.cell_pixels() as f32;
        let side = pitch.slot_cells();

        let tiles = [[0, 0]];
        let extent = [256, 256];
        let mut actual = h.layer_at_pitch(pitch, &tiles, extent);
        let mut expected = h.layer_with(ref_p.clone(), &tiles, extent);
        for layer in [&mut actual, &mut expected] {
            h.set_tile(layer, [0, 0], |[x, y]| {
                if x == 8 && y == 0 {
                    Cell { state: [2.2, 0.4, 0.2, 0.1], pops: [0.35; 4], deposit: [0.05, 0.05, 0.05, 1.5], word: u32::MAX }
                } else if x == 16 && y == 0 {
                    Cell { state: [0.45, 0.2, 0.1, 0.05], pops: [0.08; 4], deposit: [0.02, 0.02, 0.02, 0.5], word: u32::MAX }
                } else {
                    Cell { state: [0.0; 4], pops: [0.0; 4], deposit: [0.0; 4], word: 0 }
                }
            });
            h.steps(layer, 0..1, look);
        }
        let mut d = crate::tests::test_dab([148.0, 128.0], [0.1, 0.2, 0.5, 1.0], 0.9);
        d.radii = [70.0, 70.0];
        d.motion = [0.0, 0.0];
        d.contact = [0.9, 0.0, 0.0, 1.0];
        d.previous_contact = [1.0 / 60.0, 0.9, 0.0, 0.0];
        let (mut rec, init, tip) = super::wet::StrokeRecord::open(&d, &thirsty_style, pitch);
        let (dab, _) = rec.advance(&d, &thirsty_style).unwrap();
        for layer in [&mut actual, &mut expected] {
            h.run_with_uploads(|enc, uploads| {
                layer.open_brush(enc, uploads, 0, &init, tip).unwrap();
                layer.inject_stroke(enc, uploads, 0, &[dab], false, false).unwrap();
            });
        }
        assert_same(&actual, &expected, &tiles, &format!("lattice {pitch:?}"));
        let act_counts = actual.contact_list_counts(&h.r.device, &h.r.queue);
        let exp_counts = expected.contact_list_counts(&h.r.device, &h.r.queue);
        assert!(act_counts[2] < act_counts[0], "{pitch:?} demand must skip damp halo blocks: demand={} contact={}", act_counts[2], act_counts[0]);
        assert!(act_counts[0] < exp_counts[0], "{pitch:?} contact must skip dry halo blocks: actual={} unculled={}", act_counts[0], exp_counts[0]);
        let slot0 = actual.slot([0, 0]).unwrap();
        let demand_keys = actual.contact_list_keys(&h.r.device, &h.r.queue, LIST_DEMAND);
        assert!(demand_keys.contains(&((slot0 << 6) | 1)), "{pitch:?} block key 1 (cell 8,0) must remain in LIST_DEMAND");

        let carry_tiles = [[0, 0], [1, 0]];
        let carry_extent = [512, 256];
        let mut c_act = h.layer_at_pitch(pitch, &carry_tiles, carry_extent);
        let mut c_exp = h.layer_with(ref_p.clone(), &carry_tiles, carry_extent);
        for layer in [&mut c_act, &mut c_exp] {
            for &tile in &carry_tiles {
                h.set_tile(layer, tile, |[x, y]| {
                    if x < side / 2 && y < side / 2 {
                        Cell { state: [2.4, 0.5, 0.25, 0.1], pops: [0.4; 4], deposit: [0.05, 0.05, 0.05, 1.5], word: u32::MAX }
                    } else if x < side && y < side / 2 {
                        Cell { state: [0.48, 0.2, 0.1, 0.05], pops: [0.12; 4], deposit: [0.02, 0.02, 0.02, 0.5], word: u32::MAX }
                    } else {
                        Cell { state: [0.0; 4], pops: [0.0; 4], deposit: [0.0; 4], word: 0 }
                    }
                });
            }
            layer.push_coarse_forces(&[CoarseForce::from_velocity([16.0 * (4.0 / px), 16.0 * (4.0 / px)], 14.0, [0.15, 0.02], 4.0)]);
            h.run_with_uploads(|enc, uploads| { layer.step_coarse(enc, uploads).unwrap(); });
            h.run_with_uploads(|enc, uploads| {
                layer.open_brush(enc, uploads, 0, &init, tip).unwrap();
                layer.inject_stroke(enc, uploads, 0, &[dab], false, false).unwrap();
            });
            h.steps(layer, 1..2, look);
        }
        assert_same(&c_act, &c_exp, &carry_tiles, &format!("carry->thirsty->tick {pitch:?}"));

        let mut b_act = h.layer_at_pitch(pitch, &tiles, extent);
        let mut b_exp = h.layer_with(ref_p, &tiles, extent);
        let patch_cells = 64 / pitch.cell_pixels();
        let patch_water = |layer: &WetLayer| -> f32 {
            let st = h.tile_rgba(layer, 0, [0, 0]);
            let mut sum = 0.0f32;
            for y in 0..patch_cells as usize {
                for x in 0..patch_cells as usize { sum += st[y * side as usize + x][0]; }
            }
            sum
        };
        for layer in [&mut b_act, &mut b_exp] {
            h.run_with_uploads(|enc, uploads| layer.prepare(enc, uploads).unwrap());
            let codes = h.link_codes(layer, [0, 0]);
            h.set_tile(layer, [0, 0], |[x, y]| {
                let cap = 0.7 + 0.6 * (codes[y as usize * side as usize + x as usize] & 255) as f32 / 255.0;
                if x < patch_cells && y < patch_cells {
                    let w = cap - 0.05;
                    Cell { state: [w, 0.3, 0.15, 0.05], pops: [w / 6.0; 4], deposit: [0.05, 0.05, 0.05, 0.9], word: u32::MAX }
                } else {
                    Cell { state: [0.0; 4], pops: [0.0; 4], deposit: [0.0; 4], word: 0 }
                }
            });
            h.steps(layer, 0..1, look);
            let mut binit = init;
            binit.tip_cap[3] = 100.0;
            binit.wp[0] = 120.0;
            let mid = 0.5 * patch_cells as f32;
            let bead = wet::LastPatch {
                centre: [mid, mid], axis: [1.0, 0.0], width: mid, length: mid, elong: 0.0, reach: mid,
                bend: [0.0, 0.0], speed: 0.0, pressure: 1.0, absorbance: [0.2, 0.3, 0.4], pitch,
            };
            h.run_with_uploads(|enc, uploads| {
                layer.open_brush(enc, uploads, 0, &binit, tip).unwrap();
                layer.apply_bead(enc, uploads, &bead, 1.0, 0).unwrap();
            });
        }
        let after_bead = patch_water(&b_act);
        for layer in [&mut b_act, &mut b_exp] {
            h.run_with_uploads(|enc, uploads| {
                layer.open_brush(enc, uploads, 0, &init, tip).unwrap();
                layer.inject_stroke(enc, uploads, 0, &[dab], false, false).unwrap();
            });
        }
        assert_same(&b_act, &b_exp, &tiles, &format!("bead->thirsty {pitch:?}"));
        let after_suck = patch_water(&b_act);
        assert!(after_suck < after_bead - 1e-3, "{pitch:?} thirsty halo must suck water raised above cap by bead: {after_bead} -> {after_suck}");
    }
}

#[test]
fn water_masks_survive_atlas_growth_history_restore_and_abandoned_work() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    use layer_render::DabStyle;

    let h = Harness::new(true);
    let unculled_sim = without_water_mask_culling();
    let look = Look::default();

    let mut thirsty = layer_core::default_brush(DefaultBrushPreset::WatercolorWash);
    thirsty.diameter = 140.0;
    if let Some(t) = thirsty.transport.as_mut() { t.water_load = 0.05; }
    let thirsty_style = DabStyle::for_brush(&thirsty, StrokeTool::Brush);

    for pitch in [CellPitch::Fine, CellPitch::Coarse] {
        let ref_p = Arc::new(Pipelines::with_sim(&h.r.device, &h.r.queue, &unculled_sim, pitch));
        pollster::block_on(h.r.device.compilation().unwrap().prepare_all(ref_p.kernels())).unwrap();
        let extent = [2048, 2048];
        let base_tiles = [[0, 0]];
        let extra_tiles: Vec<[u32; 2]> = (1..=33u32).map(|i| [i % 8, i / 8]).collect();
        let side = pitch.slot_cells() as usize;
        let patch_cells = 64 / pitch.cell_pixels();
        let patch_water = |layer: &WetLayer| -> f32 {
            let st = h.tile_rgba(layer, 0, [0, 0]);
            let mut sum = 0.0f32;
            for y in 0..patch_cells as usize {
                for x in 0..patch_cells as usize { sum += st[y * side + x][0]; }
            }
            sum
        };

        let mut d = crate::tests::test_dab([152.0, 148.0], [0.1, 0.2, 0.5, 1.0], 0.9);
        d.radii = [70.0, 70.0];
        d.motion = [0.0, 0.0];
        d.contact = [0.9, 0.0, 0.0, 1.0];
        d.previous_contact = [1.0 / 60.0, 0.9, 0.0, 0.0];
        let (mut rec, init, tip) = super::wet::StrokeRecord::open(&d, &thirsty_style, pitch);
        let (dab, _) = rec.advance(&d, &thirsty_style).unwrap();

        let mut actual = h.layer_at_pitch(pitch, &base_tiles, extent);
        let mut expected = h.layer_with(ref_p, &base_tiles, extent);
        for layer in [&mut actual, &mut expected] {
            h.set_tile(layer, [0, 0], |[x, y]| {
                if x < patch_cells && y < patch_cells {
                    Cell { state: [2.6, 0.5, 0.3, 0.1], pops: [0.4; 4], deposit: [0.05, 0.05, 0.05, 1.8], word: u32::MAX }
                } else {
                    Cell { state: [0.0; 4], pops: [0.0; 4], deposit: [0.0; 4], word: 0 }
                }
            });
            h.steps(layer, 0..1, look);
        }

        let saved_act = h.run(|enc| super::history::Fields::capture(&actual, enc));
        let saved_exp = h.run(|enc| super::history::Fields::capture(&expected, enc));

        for layer in [&mut actual, &mut expected] {
            h.run(|enc| { layer.allocate_batch(enc, &extra_tiles).unwrap(); });
            assert!(layer.atlas.capacity() >= 64, "atlas must grow past 32 slots");
        }
        {
            let mut abandoned_enc = CommandEncoder::new(&h.r.device, &Default::default());
            let mut abandoned_uploads = crate::Uploads::new(&h.r.device, 4096);
            let mut scratch = actual.clone();
            scratch.set_evaporation(look.drying);
            scratch.step_with_look(&mut abandoned_enc, &mut abandoned_uploads, tick(1), look.step_look()).unwrap();
            drop(abandoned_enc);
        }
        let before_growth_suck = patch_water(&actual);
        for layer in [&mut actual, &mut expected] {
            h.run_with_uploads(|enc, uploads| {
                layer.open_brush(enc, uploads, 0, &init, tip).unwrap();
                layer.inject_stroke(enc, uploads, 0, &[dab], false, false).unwrap();
            });
        }
        let after_growth_suck = patch_water(&actual);
        assert!(after_growth_suck < before_growth_suck - 1e-3, "{pitch:?} suction after atlas growth must take up water: {before_growth_suck} -> {after_growth_suck}");
        for field in 0..3 {
            assert_eq!(
                h.tile_rgba(&actual, field, [0, 0]).iter().map(|c| c.map(f32::to_bits)).collect::<Vec<_>>(),
                h.tile_rgba(&expected, field, [0, 0]).iter().map(|c| c.map(f32::to_bits)).collect::<Vec<_>>(),
                "{pitch:?} field {field} differed after atlas growth + abandoned work",
            );
        }

        let mut restored_act = h.run(|enc| saved_act.restore(&h.r.device, enc, &base_tiles).unwrap());
        let mut restored_exp = h.run(|enc| saved_exp.restore(&h.r.device, enc, &base_tiles).unwrap());
        let before_restore_suck = patch_water(&restored_act);
        for layer in [&mut restored_act, &mut restored_exp] {
            h.run_with_uploads(|enc, uploads| {
                layer.open_brush(enc, uploads, 0, &init, tip).unwrap();
                layer.inject_stroke(enc, uploads, 0, &[dab], false, false).unwrap();
            });
        }
        let after_restore_suck = patch_water(&restored_act);
        assert!(after_restore_suck < before_restore_suck - 1e-3, "{pitch:?} suction immediately after history restore must take up water: {before_restore_suck} -> {after_restore_suck}");
        for field in 0..3 {
            assert_eq!(
                h.tile_rgba(&restored_act, field, [0, 0]).iter().map(|c| c.map(f32::to_bits)).collect::<Vec<_>>(),
                h.tile_rgba(&restored_exp, field, [0, 0]).iter().map(|c| c.map(f32::to_bits)).collect::<Vec<_>>(),
                "{pitch:?} field {field} differed immediately after history restore",
            );
        }
        assert_eq!(
            read_brush_record(&h, &restored_act, 0).iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
            read_brush_record(&h, &restored_exp, 0).iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
            "{pitch:?} brush record differed immediately after history restore",
        );
    }
}

#[test]
fn carry_free_water_mask_matches_contact_capacity_at_rounding_boundaries() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    use layer_render::DabStyle;

    let h = Harness::new(true);
    let unculled_sim = without_water_mask_culling();
    let ref_p = Arc::new(Pipelines::with_sim(&h.r.device, &h.r.queue, &unculled_sim, CellPitch::Fine));
    pollster::block_on(h.r.device.compilation().unwrap().prepare_all(ref_p.kernels())).unwrap();

    let tiles = [[0, 0]];
    let extent = [256, 256];
    let side = CellPitch::Fine.slot_cells() as usize;

    let write_paper_bytes = |layer: &WetLayer, byte_at: &dyn Fn(usize, usize) -> u32| {
        let slot = layer.slot([0, 0]).unwrap();
        let raw = h.read_region(slot_copy(&layer.atlas.link.texture, slot, CellPitch::Fine), CellPitch::Fine.slot_extent());
        let mut out = Vec::with_capacity(raw.len());
        for (i, chunk) in raw.as_chunks::<8>().0.iter().enumerate() {
            let x = i % side;
            let y = i / side;
            let w0 = (u32::from_le_bytes(chunk[..4].try_into().unwrap()) & !255u32) | (byte_at(x, y) & 255u32);
            out.extend_from_slice(&w0.to_le_bytes());
            out.extend_from_slice(&chunk[4..8]);
        }
        let row = (side as u32) * 8;
        h.r.queue.write_texture(
            slot_copy(&layer.atlas.link.texture, slot, CellPitch::Fine),
            &out,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(side as u32) },
            CellPitch::Fine.slot_extent(),
        );
    };

    let mut brush = layer_core::default_brush(DefaultBrushPreset::WatercolorWash);
    brush.diameter = 96.0;
    let transport = brush.transport.as_mut().unwrap();
    transport.water_load = 0.2;
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let mut d = crate::tests::test_dab([128.0, 128.0], [0.15, 0.45, 0.85, 1.0], 0.54);
    d.radii = [48.0, 48.0];
    d.motion = [0.0, 0.0];
    d.contact = [1.0, 0.0, 0.0, 1.0];
    d.previous_contact = [1.0 / 60.0, 1.0, 0.0, 0.0];
    let (mut rec, mut init, tip) = super::wet::StrokeRecord::open(&d, &style, CellPitch::Fine);
    let (mut dab, _) = rec.advance(&d, &style).unwrap();
    init.tip_cap[3] = 129.6;
    init.wp[0] = 0.2 * 129.6;
    dab.exposure = 4.0;

    let probe_body = {
        let mut probe = h.layer_in(&tiles, extent);
        h.run_with_uploads(|enc, uploads| {
            probe.open_brush(enc, uploads, 0, &init, tip).unwrap();
            probe.inject_stroke(enc, uploads, 0, &[dab], false, false).unwrap();
        });
        let s = probe.slot([0, 0]).unwrap();
        let keys: std::collections::BTreeSet<u32> = probe.contact_list_keys(&h.r.device, &h.r.queue, LIST_BODY).into_iter().collect();
        keys.into_iter().map(move |k| k ^ (s << 6)).collect::<std::collections::BTreeSet<u32>>()
    };

    let run_case = |label: &str, byte_at: &dyn Fn(usize, usize) -> u32, halo_w: f32, expect_demand_halo: bool| {
        let mut actual = h.layer_in(&tiles, extent);
        let mut expected = h.layer_with(ref_p.clone(), &tiles, extent);
        for layer in [&mut actual, &mut expected] {
            h.run_with_uploads(|enc, uploads| layer.prepare(enc, uploads).unwrap());
            write_paper_bytes(layer, byte_at);
            h.set_tile(layer, [0, 0], |[x, y]| {
                let blk = ((y / 8) << 3) | (x / 8);
                let w = if probe_body.contains(&blk) { 1.125 } else { halo_w };
                Cell { state: [w, 0.4, 0.2, 0.1], pops: [w / 6.0; 4], deposit: [0.05, 0.05, 0.05, 1.5], word: u32::MAX }
            });
            let before_parity = layer.parity;
            layer.set_coarse_moving(true);
            h.run_with_uploads(|enc, uploads| { layer.step_coarse(enc, uploads).unwrap(); });
            assert_ne!(layer.parity, before_parity, "{label}: early carry must run carry_apply_full");
        }
        let before = h.tile_rgba(&expected, 0, [0, 0]);
        for layer in [&mut actual, &mut expected] {
            h.run_with_uploads(|enc, uploads| {
                layer.open_brush(enc, uploads, 0, &init, tip).unwrap();
                layer.inject_stroke(enc, uploads, 0, &[dab], false, false).unwrap();
            });
        }
        let slot = actual.slot([0, 0]).unwrap();
        let body_blocks: std::collections::BTreeSet<u32> = actual.contact_list_keys(&h.r.device, &h.r.queue, LIST_BODY).into_iter().collect();
        let demand_blocks: std::collections::BTreeSet<u32> = actual.contact_list_keys(&h.r.device, &h.r.queue, LIST_DEMAND).into_iter().collect();
        let a_state = h.tile_rgba(&actual, 0, [0, 0]);
        let e_state = h.tile_rgba(&expected, 0, [0, 0]);
        for y in 0..side {
            for x in 0..side {
                let idx = y * side + x;
                let bkey = (slot << 6) | (((y / 8) as u32) << 3) | ((x / 8) as u32);
                if !body_blocks.contains(&bkey) && e_state[idx][0] < before[idx][0] {
                    assert!(
                        demand_blocks.contains(&bkey),
                        "{label}: halo block ({},{}) had uptake {} -> {} but was missing from LIST_DEMAND",
                        x / 8, y / 8, before[idx][0], e_state[idx][0],
                    );
                }
            }
        }
        if expect_demand_halo {
            assert!(
                demand_blocks.len() > body_blocks.len(),
                "{label}: expected positive-demand halo blocks in LIST_DEMAND (body={}, demand={})",
                body_blocks.len(), demand_blocks.len(),
            );
        }
        assert_eq!(
            a_state[32 * side + 32][0].to_bits(),
            e_state[32 * side + 32][0].to_bits(),
            "{label}: competing cell (32,32) water differed: {:#010x} vs {:#010x}",
            a_state[32 * side + 32][0].to_bits(),
            e_state[32 * side + 32][0].to_bits(),
        );
        for field in 0..3 {
            let a = h.tile_rgba(&actual, field, [0, 0]);
            let e = h.tile_rgba(&expected, field, [0, 0]);
            assert_eq!(
                a.iter().map(|c| c.map(f32::to_bits)).collect::<Vec<_>>(),
                e.iter().map(|c| c.map(f32::to_bits)).collect::<Vec<_>>(),
                "{label}: field {field} differed from unculled",
            );
        }
        assert_eq!(
            read_brush_record(&h, &actual, 0).iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
            read_brush_record(&h, &expected, 0).iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
            "{label}: brush record differed from unculled",
        );
    };

    run_case("byte 90 competing budget", &|_, _| 90, f32::from_bits(0x3f69_696a), true);

    let boundary_bytes: Vec<u32> = (0u32..=255).filter(|&b| {
        let carry_cap = 0.7f32 + 0.6f32 * (b as f32) / 255.0f32;
        let height = 1.0f32 - (b as f32) / 255.0f32;
        let contact_cap = 0.7f32 + 0.6f32 * (1.0f32 - height);
        carry_cap.to_bits() != contact_cap.to_bits()
    }).collect();
    for &b in boundary_bytes.iter().take(6).chain([0u32, 90, 255].iter()) {
        let carry_cap = 0.7f32 + 0.6f32 * (b as f32) / 255.0f32;
        let height = 1.0f32 - (b as f32) / 255.0f32;
        let contact_cap = 0.7f32 + 0.6f32 * (1.0f32 - height);
        for (tag, halo_w, expect_halo) in [
            ("-1ulp", contact_cap.next_down(), false),
            ("0ulp", contact_cap, false),
            ("+1ulp", contact_cap.next_up(), true),
            ("carry_cap", carry_cap, carry_cap > contact_cap),
        ] {
            run_case(&format!("byte {b} {tag}"), &|_, _| b, halo_w, expect_halo);
        }
    }
}

#[test]
fn moving_same_support_dabs_keep_single_compute_pass_and_exact_disp_lists() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    use layer_render::DabStyle;

    let h = Harness::new(true);
    for pitch in [CellPitch::Fine, CellPitch::Coarse] {
        let tiles = [[0, 0], [1, 0]];
        let extent = [512, 256];
        let mut brush = layer_core::default_brush(DefaultBrushPreset::WatercolorDetail);
        brush.diameter = 32.0;
        brush.transport.as_mut().unwrap().water_load = 1.0;
        let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
        let first = crate::tests::test_dab([100.0, 128.0], [0.15, 0.08, 0.03, 1.0], 0.8);
        let (mut rec, init, tip) = super::wet::StrokeRecord::open(&first, &style, pitch);
        assert!(rec.ridge_k > 0.0 && rec.shear_k > 0.0);
        let mut dabs = Vec::new();
        for step in 0..8 {
            let mut d = crate::tests::test_dab([100.0 + step as f32 * 4.0, 128.0], [0.15, 0.08, 0.03, 1.0], 0.8);
            d.radii = [16.0, 16.0];
            d.motion = [4.0, 0.0];
            d.contact = [1.0, 0.0, 0.0, 1.0];
            d.previous_contact = [1.0 / 240.0, 1.0, 0.0, 0.0];
            if let Some((mut gd, _)) = rec.advance(&d, &style) {
                gd.speed = 1.5;
                dabs.push(gd);
            }
        }
        assert_eq!(dabs.len(), 8);

        let mut layer = h.layer_at_pitch(pitch, &tiles, extent);
        let mut ordered = h.layer_at_pitch(pitch, &tiles, extent);
        h.run_with_uploads(|enc, uploads| {
            layer.prepare(enc, uploads).unwrap();
            layer.open_brush(enc, uploads, 0, &init, tip).unwrap();
            ordered.prepare(enc, uploads).unwrap();
            ordered.open_brush(enc, uploads, 0, &init, tip).unwrap();
        });
        let mut passes = 0u64;
        h.run_with_uploads(|enc, uploads| {
            let before = enc.pass_count();
            layer.inject_stroke(enc, uploads, 0, &dabs, true, true).unwrap();
            passes = enc.pass_count() - before;
        });
        assert_eq!(passes, 1, "{pitch:?}: 8 same-support moving dabs must stay inside 1 shared compute pass, got {passes}");
        h.run_with_uploads(|enc, uploads| {
            for dab in &dabs {
                ordered.inject_stroke(enc, uploads, 0, std::slice::from_ref(dab), true, true).unwrap();
            }
        });
        assert_all_eight_outputs_match(&h, &layer, &ordered, &tiles, 0, &format!("moving_same_support {pitch:?}"));
        let counts = ordered.contact_list_counts(&h.r.device, &h.r.queue);
        assert_eq!(counts[4], 0, "{pitch:?}: fresh loaded stroke must emit 0 ridge workgroups, got {}", counts[4]);
        assert!(counts[5] > 0, "{pitch:?}: overlapping wet moving dabs must emit shear workgroups");
    }
}

#[test]
fn broad_2048px_wash_exceeding_4096_blocks_consumes_full_disp_mask_bit_exact() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    use layer_render::DabStyle;

    let h = Harness::new(true);
    let extent = [4096, 4096];
    let tiles: Vec<[u32; 2]> = (0..16u32).flat_map(|ty| (0..16u32).map(move |tx| [tx, ty])).collect();
    let full_chunked_sim = include_str!("sim.wgsl").replace(
        "mask = vec2<u32>(atomicLoad(&disp_state.mask[base]), atomicLoad(&disp_state.mask[base + 1u]));",
        "mask = vec2<u32>(0xffffffffu, 0xffffffffu);",
    );
    let ref_p = Arc::new(Pipelines::with_sim(&h.r.device, &h.r.queue, &full_chunked_sim, CellPitch::Fine));
    pollster::block_on(h.r.device.compilation().unwrap().prepare_all(ref_p.kernels())).unwrap();

    let mut brush = layer_core::default_brush(DefaultBrushPreset::WatercolorWash);
    brush.diameter = 2048.0;
    brush.transport.as_mut().unwrap().water_load = 1.0;
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let mut d = crate::tests::test_dab([2048.0, 2048.0], [0.55, 0.08, 0.06, 1.0], 1.0);
    d.radii = [1024.0, 1024.0];
    d.motion = [80.0, 0.0];
    d.contact = [1.0, 0.0, 0.0, 1.0];
    d.previous_contact = [1.0 / 60.0, 1.0, 0.0, 0.0];
    let (mut rec, init, tip) = super::wet::StrokeRecord::open(&d, &style, CellPitch::Fine);
    let (mut dab, _) = rec.advance(&d, &style).unwrap();
    dab.centre = [511.5, 511.5];
    dab.axis = [1.0, 0.0];
    dab.move_dir = [1.0, 0.0];
    dab.chisel = [1.0, 0.0];
    dab.rb = 281.6;
    dab.lp = 462.3872;
    dab.elong_s = 0.6;
    dab.pressure = 1.0;
    dab.speed = 1.0;
    dab.sweep = [0.0, 0.0];
    dab.contact_reach_cells = 550.0;
    dab.reach_cells = 550.0;
    dab.exposure = 4.0;

    let run_broad = |pipelines: Option<Arc<Pipelines>>| {
        let mut layer = match pipelines {
            Some(p) => h.layer_with(p, &tiles, extent),
            None => h.layer_in(&tiles, extent),
        };
        h.run_with_uploads(|enc, uploads| layer.prepare(enc, uploads).unwrap());
        let link_size = layer.atlas.link.texture.size();
        let link_raw = h.read_region(layer.atlas.link.texture.as_image_copy(), link_size);
        let mut link_out = Vec::with_capacity(link_raw.len());
        for chunk in link_raw.as_chunks::<8>().0 {
            let w0 = (u32::from_le_bytes(chunk[..4].try_into().unwrap()) & !255u32) | 128u32;
            link_out.extend_from_slice(&w0.to_le_bytes());
            link_out.extend_from_slice(&chunk[4..8]);
        }
        h.r.queue.write_texture(
            layer.atlas.link.texture.as_image_copy(),
            &link_out,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(link_size.width * 8), rows_per_image: Some(link_size.height) },
            link_size,
        );
        let atlas_size = layer.fields()[0].size();
        let texels = (atlas_size.width * atlas_size.height) as usize;
        let fill_f32x4 = |tex: &wgpu::Texture, v: [f32; 4]| {
            let cell: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
            let data = cell.repeat(texels);
            h.r.queue.write_texture(
                tex.as_image_copy(),
                &data,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(atlas_size.width * 16), rows_per_image: Some(atlas_size.height) },
                atlas_size,
            );
        };
        fill_f32x4(layer.fields()[0], [1.1, 0.35, 0.15, 0.08]);
        fill_f32x4(layer.fields()[1], [1.1 / 6.0; 4]);
        fill_f32x4(layer.fields()[2], [0.05, 0.05, 0.05, 1.8]);
        let words_data = u32::MAX.to_le_bytes().repeat(texels);
        h.r.queue.write_texture(
            layer.fields()[3].as_image_copy(),
            &words_data,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(atlas_size.width * 4), rows_per_image: Some(atlas_size.height) },
            atlas_size,
        );
        let dirty: Vec<u8> = std::iter::repeat_n(1u32.to_le_bytes(), layer.atlas.capacity() as usize * 4)
            .chain(std::iter::repeat_n(u32::MAX.to_le_bytes(), layer.atlas.capacity() as usize * 4))
            .flatten().collect();
        h.r.queue.write_buffer(&layer.tile_flags, 0, &dirty);

        h.run_with_uploads(|enc, uploads| {
            layer.open_brush(enc, uploads, 0, &init, tip).unwrap();
            layer.inject_stroke(enc, uploads, 0, &[dab], true, true).unwrap();
        });
        assert_eq!(layer.inject_list.counts.len(), 4);
        assert!(!layer.span_wide_disp(layer.inject_list.counts.iter().sum()));
        let ridge_mask = layer.disp_mask_blocks(&h.r.device, &h.r.queue, true);
        let shear_mask = layer.disp_mask_blocks(&h.r.device, &h.r.queue, false);
        let ridge_keys = layer.consumed_disp_keys(&h.r.device, &h.r.queue, true);
        let shear_keys = layer.consumed_disp_keys(&h.r.device, &h.r.queue, false);
        let fields = [
            h.read_region(layer.fields()[0].as_image_copy(), atlas_size),
            h.read_region(layer.fields()[1].as_image_copy(), atlas_size),
            h.read_region(layer.fields()[2].as_image_copy(), atlas_size),
        ];
        (ridge_mask, shear_mask, ridge_keys, shear_keys, fields)
    };

    let (ridge_mask, shear_mask, ridge_keys, shear_keys, act_fields) = run_broad(None);
    assert!(
        ridge_mask.len() > DISPATCH_SLOTS,
        "2048px broad wash must exceed 4096 active ridge blocks, got {}",
        ridge_mask.len(),
    );
    assert_eq!(ridge_keys.len(), ridge_mask.len(), "each active ridge key must appear once");
    assert_eq!(
        ridge_keys.iter().copied().collect::<std::collections::BTreeSet<_>>(),
        ridge_mask,
        "consumed ridge key set must equal full ridge mask",
    );
    assert!(!shear_mask.is_empty(), "broad wash must exercise active shear blocks");
    assert_eq!(shear_keys.len(), shear_mask.len(), "each active shear key must appear once");
    assert_eq!(
        shear_keys.iter().copied().collect::<std::collections::BTreeSet<_>>(),
        shear_mask,
        "consumed shear key set must equal full shear mask",
    );

    let (_, _, ridge_keys_2, shear_keys_2, act_fields_2) = run_broad(None);
    assert_eq!(ridge_keys, ridge_keys_2, "chunked ridge keys must be deterministic");
    assert_eq!(shear_keys, shear_keys_2, "chunked shear keys must be deterministic");
    assert_eq!(act_fields, act_fields_2, "repeated broad runs must match bit-for-bit");

    let (_, _, _, _, ref_fields) = run_broad(Some(ref_p));
    for (idx, (act, exp)) in act_fields.iter().zip(&ref_fields).enumerate() {
        assert_eq!(act, exp, "broad 2048px field {idx} differed from full chunked reference");
    }
}

#[test]
fn loaded_fast_wet_contact_cache_matches_uncached_at_low_tooth() {
    use layer_core::{DefaultBrushPreset, StrokeTool};

    let h = Harness::new(false);
    let tiles = [[0, 0]];
    let extent = [256, 256];
    let sim = include_str!("sim.wgsl");

    let uncached_sim = sim
        .replace(
            "                    if in_body {\n                        let cached = textureLoad(pops_in, at, 0);\n                        contact = cached.xy;\n                        blot = cached.w;\n                        profile = clamp(contact.y / max(dab_at(i).chisel.w, 1e-9), 0.0, 1.0);\n                    } else {",
            "                    if in_body {\n                        let bxy = (cell_pos * SCALE + 0.5 * (SCALE - 1.0)) / max(brush_records[bslot].char_p.w, 0.5);\n                        blot = 0.7 * vnoise(bxy.x, bxy.y, 0.0) + 0.3 * vnoise(bxy.x * 2.17 + 17.3, bxy.y * 2.17 + 17.3, 0.0);\n                        let c = dab_contact_pair(bslot, i, cell_pos, lword, blot, w_sim, (dab_meta.z & MIDPOINT_FLAG) != 0u).contact;\n                        contact = c.shape.xy;\n                        profile = clamp(contact.y / max(dab_at(i).chisel.w, 1e-9), 0.0, 1.0);\n                    } else {",
        )
        .replace(
            "                if in_body {\n                    let cached = textureLoad(pops_in, at0, 0);\n                    contact = cached.xyz;\n                    blot = cached.w;\n                    if (dab_meta.z & MIDPOINT_FLAG) == 0u { sample_pixels = textureLoad(words_in, at0, 0).x; }\n                } else if need_exchange {",
            "                if in_body {\n                    let bxy = (cell_pos * SCALE + 0.5 * (SCALE - 1.0)) / max(brush_records[bslot].char_p.w, 0.5);\n                    blot = 0.7 * vnoise(bxy.x, bxy.y, 0.0) + 0.3 * vnoise(bxy.x * 2.17 + 17.3, bxy.y * 2.17 + 17.3, 0.0);\n                    let c = dab_contact_pair(bslot, i, cell_pos, lword, blot, w_sim, (dab_meta.z & MIDPOINT_FLAG) != 0u).contact;\n                    contact = c.shape;\n                    sample_pixels = c.pixels;\n                } else if need_exchange {",
        );
    assert_ne!(uncached_sim, sim);

    let reused_rel_sim = sim.replace(
        "            if need_real {\n                tooth_mask = mask;\n                tooth_coverage = select(0.0, tooth.coverage, load < 0.4);\n            }",
        "            tooth_mask = mask;\n            if need_real {\n                tooth_coverage = select(0.0, tooth.coverage, load < 0.4);\n            }",
    );
    assert_ne!(reused_rel_sim, sim);

    for pitch in [CellPitch::Fine, CellPitch::Coarse] {
        let actual_p = Arc::new(Pipelines::for_pitch(&h.r.device, &h.r.queue, pitch));
        let uncached_p = Arc::new(Pipelines::with_sim(&h.r.device, &h.r.queue, &uncached_sim, pitch));
        let broken_p = Arc::new(Pipelines::with_sim(&h.r.device, &h.r.queue, &reused_rel_sim, pitch));
        for p in [&actual_p, &uncached_p, &broken_p] {
            pollster::block_on(h.r.device.compilation().unwrap().prepare_all(p.kernels())).unwrap();
        }

        let mut brush = layer_core::default_brush(DefaultBrushPreset::WatercolorDetail);
        brush.diameter = 20.0;
        brush.transport.as_mut().unwrap().water_load = 1.0;
        let style = layer_render::DabStyle::for_brush(&brush, StrokeTool::Brush);
        let mut c0 = crate::tests::test_dab([128.0, 128.0], [0.1, 0.2, 0.8, 1.0], brush.flow);
        c0.radii = [10.0, 10.0];
        c0.contact[0] = 1.0;
        let mut c1 = c0;
        c1.center.x += 4.0;
        let (mut record, init, tip) = wet::StrokeRecord::open(&c0, &style, pitch);
        let _ = record.advance(&c0, &style);
        let mut dab = record.advance(&c1, &style).unwrap().0;
        dab.exposure = 0.25;
        dab.release_exposure = 1.6875;

        for tooth_byte in [0u32, 255u32] {
            let run_case = |pipelines: Arc<Pipelines>| {
                let mut layer = h.layer_with(pipelines, &tiles, extent);
                h.set_tile(&layer, [0, 0], |_| Cell {
                    state: [0.2, 0.0, 0.0, 0.0],
                    pops: [0.2 / 6.0; 4],
                    deposit: [0.0, 0.0, 0.0, 0.2],
                    word: u32::MAX,
                });
                h.run_with_uploads(|enc, uploads| layer.prepare(enc, uploads).unwrap());
                let link_size = layer.atlas.link.texture.size();
                let raw_link = h.read_region(layer.atlas.link.texture.as_image_copy(), link_size);
                let mut patched = Vec::with_capacity(raw_link.len());
                for chunk in raw_link.as_chunks::<8>().0 {
                    let w0 = (u32::from_le_bytes(chunk[..4].try_into().unwrap()) & 0x00ff_ffff) | (tooth_byte << 24);
                    patched.extend_from_slice(&w0.to_le_bytes());
                    patched.extend_from_slice(&chunk[4..8]);
                }
                h.r.queue.write_texture(
                    layer.atlas.link.texture.as_image_copy(),
                    &patched,
                    wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(link_size.width * 8), rows_per_image: Some(link_size.height) },
                    link_size,
                );
                h.run_with_uploads(|enc, uploads| {
                    layer.open_brush(enc, uploads, 0, &init, tip).unwrap();
                    layer.inject_stroke(enc, uploads, 0, &[dab], true, true).unwrap();
                });
                let slot = layer.slot([0, 0]).unwrap();
                let ext = pitch.slot_extent();
                let fields: Vec<Vec<u8>> = [
                    layer.fields()[0],
                    layer.fields()[1],
                    layer.fields()[2],
                    layer.fields()[3],
                    layer.dry_cov_texture(),
                    &layer.atlas.hold.texture,
                ].into_iter().map(|tex| h.read_region(slot_copy(tex, slot, pitch), ext)).collect();
                let brush_rec: Vec<u32> = read_brush_record(&h, &layer, 0).into_iter().map(f32::to_bits).collect();
                (fields, brush_rec)
            };

            let (act_fields, act_br) = run_case(actual_p.clone());
            let (exp_fields, exp_br) = run_case(uncached_p.clone());
            let (bad_fields, bad_br) = run_case(broken_p.clone());

            for (idx, (a, e)) in act_fields.iter().zip(&exp_fields).enumerate() {
                assert_eq!(a, e, "{pitch:?} tooth {tooth_byte} field {idx} differed from uncached contact");
            }
            assert_eq!(act_br, exp_br, "{pitch:?} tooth {tooth_byte} brush record differed from uncached contact");

            let changed_cells = bad_fields[0].as_chunks::<16>().0.iter().zip(exp_fields[0].as_chunks::<16>().0)
                .filter(|(a, b)| a != b).count();
            let changed_br = bad_br.iter().zip(&exp_br).filter(|(a, b)| a != b).count();
            if tooth_byte == 0 {
                assert!(changed_cells > 0 && changed_br > 0,
                    "{pitch:?} tooth 0 counterexample must catch reusing release-max contact: cells={changed_cells} br={changed_br}");
            } else {
                assert_eq!(changed_cells, 0, "{pitch:?} tooth 255 should match");
                assert_eq!(changed_br, 0, "{pitch:?} tooth 255 brush record should match");
            }
        }
    }
}

#[test]
fn cached_contact_pipeline_reuses_bindings_and_skips_zero_shear_exact() {
    use layer_core::{DefaultBrushPreset, StrokeTool};

    let h = Harness::new(false);
    let tiles = [[0, 0], [1, 0]];
    let extent = [512, 256];
    let mut brush = layer_core::default_brush(DefaultBrushPreset::WatercolorWash);
    brush.diameter = 48.0;
    let style = layer_render::DabStyle::for_brush(&brush, StrokeTool::Brush);
    let mut c0 = crate::tests::test_dab([128.0, 128.0], [0.1, 0.2, 0.8, 1.0], brush.flow);
    c0.radii = [24.0, 24.0];
    c0.contact[0] = 1.0;
    let (mut record, init, tip) = wet::StrokeRecord::open(&c0, &style, CellPitch::Fine);
    let mut dabs = Vec::new();
    for step in 0..4 {
        let mut c = c0;
        c.center.x += 4.0 * step as f32;
        dabs.push(record.advance(&c, &style).unwrap().0);
    }

    let mut layer = h.layer_in(&tiles, extent);
    h.run_with_uploads(|enc, uploads| {
        layer.open_brush(enc, uploads, 0, &init, tip).unwrap();
        layer.inject_stroke(enc, uploads, 0, &dabs, true, true).unwrap();
    });
    let before = crate::test_support::PassCounts::snapshot();
    h.run_with_uploads(|enc, uploads| {
        layer.inject_stroke(enc, uploads, 0, &dabs, true, true).unwrap();
    });
    let delta = crate::test_support::PassCounts::snapshot().delta(before);
    assert_eq!(delta.bind_groups, 0, "steady-state inject must reuse cached bind groups: {delta:?}");

    let mut tiny_dab = dabs[1];
    tiny_dab.exposure = 0.02;
    tiny_dab.release_exposure = 0.02;
    tiny_dab.rb = 1.0;
    tiny_dab.lp = 1.0;
    let mut reuse_layer = h.layer_in(&tiles, extent);
    let mut fresh_layer = h.layer_in(&tiles, extent);
    h.run_with_uploads(|enc, uploads| {
        reuse_layer.open_brush(enc, uploads, 0, &init, tip).unwrap();
        reuse_layer.inject_stroke(enc, uploads, 0, &dabs, false, false).unwrap();
        reuse_layer.open_brush(enc, uploads, 1, &init, [384.0 / 4.0, 128.0 / 4.0]).unwrap();
        let mut shifted = tiny_dab;
        shifted.centre[0] += 64.0;
        reuse_layer.inject_stroke(enc, uploads, 1, &[shifted], false, false).unwrap();
    });
    h.run_with_uploads(|enc, uploads| {
        fresh_layer.open_brush(enc, uploads, 1, &init, [384.0 / 4.0, 128.0 / 4.0]).unwrap();
        let mut shifted = tiny_dab;
        shifted.centre[0] += 64.0;
        fresh_layer.inject_stroke(enc, uploads, 1, &[shifted], false, false).unwrap();
    });
    assert_eq!(
        h.tile_rgba(&reuse_layer, 0, [1, 0]).iter().map(|c| c.map(f32::to_bits)).collect::<Vec<_>>(),
        h.tile_rgba(&fresh_layer, 0, [1, 0]).iter().map(|c| c.map(f32::to_bits)).collect::<Vec<_>>(),
        "self-zeroing rel_max_buf must leave zero stale peak for subsequent intervals in the same submission",
    );

    let mut dry_layer = h.layer_in(&[[0, 0]], [256, 256]);
    let mut dry_dab = dabs[1];
    dry_dab.speed = 1.0;
    dry_dab.exposure = 1.0;
    dry_dab.move_dir = [1.0, 0.0];
    assert!(WetLayer::dab_can_shear(&dry_dab, init.dyn_p[1], CellPitch::Fine));
    h.run_with_uploads(|enc, uploads| {
        dry_layer.open_brush(enc, uploads, 0, &init, tip).unwrap();
        dry_layer.inject_stroke(enc, uploads, 0, &[dry_dab], false, true).unwrap();
    });
    assert_eq!(dry_layer.shear_indirect_dims(&h.r.device, &h.r.queue), [0, 0],
        "dry paper with zero shear blocks must leave indirect shear sum and scale counts at 0");

    let mut wet_layer = h.layer_in(&[[0, 0]], [256, 256]);
    h.set_tile(&wet_layer, [0, 0], |_| Cell {
        state: [1.2, 0.4, 0.1, 0.0],
        pops: [0.2; 4],
        deposit: [0.0, 0.0, 0.0, 1.2],
        word: u32::MAX,
    });
    h.run_with_uploads(|enc, uploads| {
        wet_layer.open_brush(enc, uploads, 0, &init, tip).unwrap();
        wet_layer.inject_stroke(enc, uploads, 0, &[dry_dab], false, true).unwrap();
    });
    assert_eq!(wet_layer.shear_indirect_dims(&h.r.device, &h.r.queue), [1, 1],
        "active wet shear must dispatch 1 scale workgroup and tile-count sum workgroups");

    let mut low_exp_dab = dry_dab;
    low_exp_dab.exposure = 0.0189;
    assert!(!WetLayer::dab_can_shear(&low_exp_dab, init.dyn_p[1], CellPitch::Fine));
    let mut skip_layer = h.layer_in(&[[0, 0]], [256, 256]);
    let mut noskip_layer = h.layer_in(&[[0, 0]], [256, 256]);
    for l in [&mut skip_layer, &mut noskip_layer] {
        h.set_tile(l, [0, 0], |_| Cell {
            state: [1.2, 0.4, 0.1, 0.0],
            pops: [0.2; 4],
            deposit: [0.0, 0.0, 0.0, 1.2],
            word: u32::MAX,
        });
    }
    h.run_with_uploads(|enc, uploads| {
        skip_layer.open_brush(enc, uploads, 0, &init, tip).unwrap();
        skip_layer.inject_stroke(enc, uploads, 0, &[low_exp_dab], false, true).unwrap();
        noskip_layer.open_brush(enc, uploads, 0, &init, tip).unwrap();
        noskip_layer.brush_shear_k[0] = 100.0;
        noskip_layer.inject_stroke(enc, uploads, 0, &[low_exp_dab], false, true).unwrap();
    });
    assert_eq!(noskip_layer.shear_indirect_dims(&h.r.device, &h.r.queue), [0, 0],
        "forced GPU dab_fields at exposure 0.0189 must also find zero active shear blocks");
    assert_eq!(
        h.tile_rgba(&skip_layer, 0, [0, 0]).iter().map(|c| c.map(f32::to_bits)).collect::<Vec<_>>(),
        h.tile_rgba(&noskip_layer, 0, [0, 0]).iter().map(|c| c.map(f32::to_bits)).collect::<Vec<_>>(),
        "host conservative shear skip must be 0-bit exact below the 0.02 threshold",
    );

    let wrap_count = CONTACT_META_SLOTS + 12;
    let mut wrap_dabs = Vec::with_capacity(wrap_count);
    for k in 0..wrap_count {
        let mut d = tiny_dab;
        d.centre = [20.0 + (k % 24) as f32, 20.0 + ((k / 24) % 24) as f32];
        wrap_dabs.push(d);
    }
    let mut one_sub = h.layer_in(&[[0, 0]], [256, 256]);
    let mut per_sub = h.layer_in(&[[0, 0]], [256, 256]);
    h.run_with_uploads(|enc, uploads| {
        one_sub.open_brush(enc, uploads, 0, &init, tip).unwrap();
        one_sub.inject_stroke(enc, uploads, 0, &wrap_dabs, false, false).unwrap();
    });
    h.run_with_uploads(|enc, uploads| {
        per_sub.open_brush(enc, uploads, 0, &init, tip).unwrap();
    });
    for chunk in wrap_dabs.chunks(64) {
        h.run_with_uploads(|enc, uploads| {
            per_sub.inject_stroke(enc, uploads, 0, chunk, false, false).unwrap();
        });
    }
    assert_eq!(
        h.tile_rgba(&one_sub, 0, [0, 0]).iter().map(|c| c.map(f32::to_bits)).collect::<Vec<_>>(),
        h.tile_rgba(&per_sub, 0, [0, 0]).iter().map(|c| c.map(f32::to_bits)).collect::<Vec<_>>(),
        "contact_meta ring wrap-around within one submission must match separate submissions bit-for-bit",
    );
    assert_eq!(
        read_brush_record(&h, &one_sub, 0).iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
        read_brush_record(&h, &per_sub, 0).iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
    );
}

fn read_tile_flags_all(h: &Harness, layer: &WetLayer) -> Vec<u32> {
    let bytes = layer.tile_flags.size();
    let rb = h.r.device.create_buffer(&wgpu::BufferDescriptor {
        label: None, size: bytes, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false,
    });
    h.run(|enc| enc.copy_buffer_to_buffer(&layer.tile_flags, 0, &rb, 0, bytes));
    h.mapped(&rb).as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b)).collect()
}

fn read_padded_plane(h: &Harness, layer: &WetLayer, texture: &wgpu::Texture, tile: [u32; 2]) -> Vec<u8> {
    let slot = layer.slot(tile).unwrap();
    let pitch = layer.pitch();
    let side = pitch.pitch();
    let src = slot_copy(texture, slot, pitch);
    let origin = wgpu::Origin3d { x: src.origin.x - 1, y: src.origin.y - 1, z: 0 };
    h.read_region(wgpu::TexelCopyTextureInfo { origin, ..src }, wgpu::Extent3d { width: side, height: side, depth_or_array_layers: 1 })
}

fn same_within_rounding(a: f32, b: f32) -> bool { (a - b).abs() <= 1e-5 * a.abs().max(1.) }

fn assert_all_eight_outputs_match(h: &Harness, a: &WetLayer, b: &WetLayer, tiles: &[[u32; 2]], slot: u32, label: &str) {
    let (br_a, br_b) = (read_brush_record(h, a, slot), read_brush_record(h, b, slot));
    assert!(br_a.iter().zip(&br_b).all(|(x, y)| same_within_rounding(*x, *y)), "{label}: brush_record {br_a:?} {br_b:?}");
    for &t in tiles {
        let cur_a = &a.atlas.fields[a.parity];
        let cur_b = &b.atlas.fields[b.parity];
        let w_a = &a.atlas.fields[a.word_parity].words;
        let w_b = &b.atlas.fields[b.word_parity].words;
        for (name, ta, tb, floats) in [
            ("state", &cur_a.state.texture, &cur_b.state.texture, [true; 2]),
            ("pops", &cur_a.pops.texture, &cur_b.pops.texture, [true; 2]),
            ("deposit", &cur_a.deposit.texture, &cur_b.deposit.texture, [true; 2]),
            ("words", &w_a.texture, &w_b.texture, [false; 2]),
            ("dry_cov", &a.atlas.dry_cov.texture, &b.atlas.dry_cov.texture, [true, false]),
            ("hold", &a.atlas.hold.texture, &b.atlas.hold.texture, [true; 2]),
        ] {
            let words = |layer, texture| read_padded_plane(h, layer, texture, t).as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b)).collect::<Vec<_>>();
            let first = words(a, ta).into_iter().zip(words(b, tb)).enumerate()
                .find(|&(i, (x, y))| x != y && !(floats[i % 2] && same_within_rounding(f32::from_bits(x), f32::from_bits(y))));
            assert!(first.is_none(), "{label}: tile {t:?} {name} mismatch at word {first:?}");
        }
    }
    assert_eq!(read_tile_flags_all(h, a), read_tile_flags_all(h, b), "{label}: tile_flags mismatch");
}

fn read_ribbon_resume_span(h: &Harness, layer: &WetLayer) -> u32 {
    let rb = h.r.device.create_buffer(&wgpu::BufferDescriptor {
        label: None, size: 4, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false,
    });
    h.run(|enc| enc.copy_buffer_to_buffer(&layer.ribbon_cells, 0, &rb, 0, 4));
    u32::from_le_bytes(h.mapped(&rb).try_into().unwrap())
}

fn assert_post_tick_and_bake_match(h: &Harness, a: &mut WetLayer, b: &mut WetLayer, tiles: &[[u32; 2]], slot: u32, label: &str) {
    h.run(|enc| {
        a.settle_brushes(enc, 1u32 << slot).unwrap();
        b.settle_brushes(enc, 1u32 << slot).unwrap();
    });
    h.steps(a, 0..4, Look::default());
    h.steps(b, 0..4, Look::default());
    assert_all_eight_outputs_match(h, a, b, tiles, slot, &format!("{label} post-tick"));
    let full = crate::PixelRect::full([PAGE_SIZE; 2]);
    let out_a = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
    let out_b = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
    h.run_with_uploads(|enc, u| {
        a.prepare_bake(enc, u, tiles, |_| full).unwrap();
        b.prepare_bake(enc, u, tiles, |_| full).unwrap();
    });
    for &t in tiles {
        h.run(|enc| {
            a.bake_region(enc, t, None, &out_a.create_view(&Default::default()), false, full).unwrap();
            b.bake_region(enc, t, None, &out_b.create_view(&Default::default()), false, full).unwrap();
        });
        let difference = crate::test_support::max_error(&float_pixels(&h.r, &out_a), &float_pixels(&h.r, &out_b));
        assert!(difference <= 1e-5, "{label} post-bake tile {t:?}: {difference}");
    }
}

fn assert_ribbon_admits(layer: &WetLayer, slot: u32, dabs: &[Dab], run_ridge: bool, run_shear: bool, label: &str) {
    let pitch = layer.pitch();
    let ridge_k = layer.brush_ridge_k[slot as usize];
    let shear_k = layer.brush_shear_k[slot as usize];
    let flags: Vec<_> = dabs.iter().map(|d| (run_ridge && ridge_k > 0.0 && d.speed > 1e-3, run_shear && WetLayer::dab_can_shear(d, shear_k, pitch))).collect();
    let any_shear = flags.iter().any(|&(_, s)| s);
    let any_ridge = flags.iter().any(|&(r, _)| r);
    let margin = if any_shear { 18.0 / pitch.scale_f32() } else if any_ridge { 2.0 } else { 0.0 };
    let specs = layer.build_ribbon_specs(dabs, &flags, shear_k, margin, pitch);
    let (count, bbox) = WetLayer::pack_ribbon_packet(&specs, pitch.slot_cells() as i32);
    assert!(count >= RIBBON_MIN_SPANS && bbox.is_some(), "{label}: expected ribbon admission, got count={count} bbox={bbox:?}");
}

#[test]
fn ribbon_thirsty_wet_recross_and_water_mask_growth_match_ordered() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    use layer_render::DabStyle;

    let h = Harness::new(false);
    let extent = [512, 256];
    let tiles = [[0, 0], [1, 0]];
    for pitch in [CellPitch::Fine, CellPitch::Coarse] {
        let cells = pitch.slot_cells();
        let px = pitch.cell_pixels() as f32;
        let mut brush = layer_core::default_brush(DefaultBrushPreset::WatercolorDetail);
        brush.diameter = 24.0;
        brush.transport.as_mut().unwrap().water_load = 0.12;
        let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
        let mut dabs = Vec::new();
        let mut first = crate::tests::test_dab([80.0, 128.0], [0.15, 0.25, 0.85, 1.0], 0.9);
        first.radii = [12.0, 12.0];
        first.contact = [0.9, 0.0, 1.0, 0.0];
        first.previous_contact = [1.0 / 120.0, 0.9, 0.0, 0.0];
        let (mut rec, init, tip) = super::wet::StrokeRecord::open(&first, &style, pitch);
        for step in 0..8 {
            let mut d = first;
            d.center.x = 80.0 + step as f32 * 14.0;
            d.motion = if step == 0 { [0.0, 0.0] } else { [14.0, 0.0] };
            if let Some((gd, _)) = rec.advance(&d, &style) { dabs.push(gd); }
        }
        assert_eq!(dabs.len(), 8);

        let seed = |layer: &WetLayer| {
            for &t in &tiles {
                h.set_tile(layer, t, |[gx, gy]| {
                    let wx = (gx as f32 + 0.5) * px;
                    let wy = (gy as f32 + 0.5) * px;
                    if (96.0..144.0).contains(&wx) && (96.0..160.0).contains(&wy) {
                        Cell { state: [0.65, 0.18, 0.04, 0.02], pops: [0.08; 4], deposit: [0.02, 0.01, 0.0, 0.65], word: u32::MAX }
                    } else if (144.0..208.0).contains(&wx) && (96.0..160.0).contains(&wy) {
                        Cell { state: [1.35, 0.12, 0.28, 0.05], pops: [0.18; 4], deposit: [0.01, 0.04, 0.01, 1.35], word: u32::MAX }
                    } else {
                        Cell { state: [0.0; 4], pops: [0.0; 4], deposit: [0.0; 4], word: 0 }
                    }
                });
            }
            let cap = layer.atlas.capacity() as usize;
            let mut flags = vec![0u32; cap * TILE_FLAGS_PLANES as usize];
            for &t in &tiles {
                let s = layer.slot(t).unwrap() as usize;
                let data = h.tile_rgba(layer, 0, t);
                let mut free_lo = 0u32;
                let mut free_hi = 0u32;
                let mut any_lo = 0u32;
                let mut any_hi = 0u32;
                for ly in 0..cells {
                    for lx in 0..cells {
                        let w = data[(ly * cells + lx) as usize][0];
                        let blk = ((ly / 8) << 3) | (lx / 8);
                        if w > 0.7 {
                            if blk < 32 { free_lo |= 1u32 << blk; } else { free_hi |= 1u32 << (blk - 32); }
                        }
                        if w > 0.0 {
                            if blk < 32 { any_lo |= 1u32 << blk; } else { any_hi |= 1u32 << (blk - 32); }
                        }
                    }
                }
                flags[4 * cap + s] = free_lo;
                flags[5 * cap + s] = free_hi;
                flags[6 * cap + s] = any_lo;
                flags[7 * cap + s] = any_hi;
            }
            let bytes: Vec<u8> = flags.into_iter().flat_map(u32::to_le_bytes).collect();
            h.r.queue.write_buffer(&layer.tile_flags, 0, &bytes);
        };

        for k in 2..=dabs.len() {
            let mut rib = h.layer_at_pitch(pitch, &tiles, extent);
            let mut ord = h.layer_at_pitch(pitch, &tiles, extent);
            seed(&rib);
            seed(&ord);
            h.run_with_uploads(|enc, u| {
                rib.open_brush(enc, u, 0, &init, tip).unwrap();
                ord.open_brush(enc, u, 0, &init, tip).unwrap();
            });
            if k == dabs.len() { assert_ribbon_admits(&rib, 0, &dabs, true, true, &format!("thirsty {pitch:?}")); }
            h.run_with_uploads(|enc, u| {
                rib.inject_stroke(enc, u, 0, &dabs[..k], true, true).unwrap();
                for dab in &dabs[..k] {
                    ord.inject_stroke(enc, u, 0, std::slice::from_ref(dab), true, true).unwrap();
                }
            });
            assert_all_eight_outputs_match(&h, &rib, &ord, &tiles, 0, &format!("thirsty {pitch:?} k={k}"));
            if k == dabs.len() {
                assert_post_tick_and_bake_match(&h, &mut rib, &mut ord, &tiles, 0, &format!("thirsty {pitch:?}"));
            }
        }

        let mut wet_brush = layer_core::default_brush(DefaultBrushPreset::WatercolorDetail);
        wet_brush.diameter = 24.0;
        wet_brush.transport.as_mut().unwrap().water_load = 1.0;
        let wet_style = DabStyle::for_brush(&wet_brush, StrokeTool::Brush);
        let (mut wrec, winit, wtip) = super::wet::StrokeRecord::open(&first, &wet_style, pitch);
        let mut grow_dabs = Vec::new();
        for step in 0..8 {
            let mut d = first;
            d.center.x = if step < 4 { 100.0 + step as f32 * 8.0 } else { 124.0 - (step - 4) as f32 * 8.0 };
            d.motion = if step == 0 { [0.0, 0.0] } else if step < 4 { [8.0, 0.0] } else { [-8.0, 0.0] };
            if let Some((gd, _)) = wrec.advance(&d, &wet_style) { grow_dabs.push(gd); }
        }
        let mut rib = h.layer_at_pitch(pitch, &tiles, extent);
        let mut ord = h.layer_at_pitch(pitch, &tiles, extent);
        h.run_with_uploads(|enc, u| {
            rib.open_brush(enc, u, 0, &winit, wtip).unwrap();
            ord.open_brush(enc, u, 0, &winit, wtip).unwrap();
        });
        assert_ribbon_admits(&rib, 0, &grow_dabs, true, true, &format!("mask_growth {pitch:?}"));
        h.run_with_uploads(|enc, u| {
            rib.inject_stroke(enc, u, 0, &grow_dabs, true, true).unwrap();
            for dab in &grow_dabs {
                ord.inject_stroke(enc, u, 0, std::slice::from_ref(dab), true, true).unwrap();
            }
        });
        assert_all_eight_outputs_match(&h, &rib, &ord, &tiles, 0, &format!("mask_growth {pitch:?}"));
        assert_post_tick_and_bake_match(&h, &mut rib, &mut ord, &tiles, 0, &format!("mask_growth {pitch:?}"));
    }
}

#[test]
fn ribbon_fast_loaded_detail_round_tooth_counterexample_and_w11_admission() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    use layer_render::DabStyle;

    for tooth_byte in [0u8, 255u8] {
        let h = Harness::with_paper([64, 64], |_, _| tooth_byte);
        let extent = [512, 256];
        let tiles = [[0, 0], [1, 0]];
        for pitch in [CellPitch::Fine, CellPitch::Coarse] {
            let mut brush = layer_core::default_brush(DefaultBrushPreset::WatercolorDetail);
            brush.diameter = 20.0;
            brush.transport.as_mut().unwrap().water_load = 1.0;
            let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
            let mut first = crate::tests::test_dab([100.0, 128.0], [0.05, 0.15, 0.85, 1.0], 0.9);
            first.radii = [10.0, 10.0];
            first.contact = [0.9, 0.0, 1.0, 0.0];
            first.previous_contact = [1.0 / 240.0, 0.9, 0.0, 0.0];
            let (mut rec, init, tip) = super::wet::StrokeRecord::open(&first, &style, pitch);
            let mut dabs = Vec::new();
            for step in 0..6 {
                let mut d = first;
                d.center.x = 100.0 + step as f32 * 18.0;
                d.motion = if step == 0 { [0.0, 0.0] } else { [18.0, 0.0] };
                if let Some((mut gd, _)) = rec.advance(&d, &style) {
                    gd.release_exposure = 4.0;
                    gd.exposure = 0.5;
                    gd.speed = 2.0;
                    dabs.push(gd);
                }
            }
            for k in 2..=dabs.len() {
                let mut rib = h.layer_at_pitch(pitch, &tiles, extent);
                let mut ord = h.layer_at_pitch(pitch, &tiles, extent);
                for l in [&rib, &ord] {
                    for &t in &tiles {
                        h.set_tile(l, t, |_| Cell { state: [0.2, 0.02, 0.04, 0.06], pops: [0.02; 4], deposit: [0.0; 4], word: u32::MAX });
                    }
                }
                h.run_with_uploads(|enc, u| {
                    rib.open_brush(enc, u, 0, &init, tip).unwrap();
                    ord.open_brush(enc, u, 0, &init, tip).unwrap();
                });
                if k == dabs.len() {
                    assert_ribbon_admits(&rib, 0, &dabs, true, true, &format!("tooth={tooth_byte} {pitch:?}"));
                }
                h.run_with_uploads(|enc, u| {
                    rib.inject_stroke(enc, u, 0, &dabs[..k], true, true).unwrap();
                    for dab in &dabs[..k] {
                        ord.inject_stroke(enc, u, 0, std::slice::from_ref(dab), true, true).unwrap();
                    }
                });
                assert_all_eight_outputs_match(&h, &rib, &ord, &tiles, 0, &format!("tooth={tooth_byte} {pitch:?} k={k}"));
                if k == dabs.len() {
                    assert_post_tick_and_bake_match(&h, &mut rib, &mut ord, &tiles, 0, &format!("tooth={tooth_byte} {pitch:?}"));
                }
            }
        }
    }

    let h = Harness::new(false);
    let tiles = [[0, 0], [1, 0]];
    let mut w11_brush = layer_core::default_brush(DefaultBrushPreset::WatercolorDetail);
    w11_brush.diameter = 44.0;
    let w11_style = DabStyle::for_brush(&w11_brush, StrokeTool::Brush);
    let mut first = crate::tests::test_dab([120.0, 128.0], [0.2, 0.3, 0.8, 1.0], 0.9);
    first.radii = [22.0, 22.0];
    first.contact = [0.9, 0.0, 1.0, 0.0];
    first.previous_contact = [1.0 / 120.0, 0.9, 0.0, 0.0];
    let (mut rec, init, tip) = super::wet::StrokeRecord::open(&first, &w11_style, CellPitch::Coarse);
    let mut w11_dabs = Vec::new();
    for step in 0..8 {
        let mut d = first;
        d.center.x = 120.0 + step as f32 * 10.0;
        d.motion = if step == 0 { [0.0, 0.0] } else { [10.0, 0.0] };
        if let Some((gd, _)) = rec.advance(&d, &w11_style) { w11_dabs.push(gd); }
    }
    assert!((w11_dabs[1].rb - 2.75).abs() < 0.25, "W11 rb near 2.75: {}", w11_dabs[1].rb);
    let mut rib = h.layer_at_pitch(CellPitch::Coarse, &tiles, [512, 256]);
    let mut ord = h.layer_at_pitch(CellPitch::Coarse, &tiles, [512, 256]);
    h.run_with_uploads(|enc, u| {
        rib.open_brush(enc, u, 0, &init, tip).unwrap();
        ord.open_brush(enc, u, 0, &init, tip).unwrap();
    });
    assert_ribbon_admits(&rib, 0, &w11_dabs, true, true, "W11 rb=2.75 Coarse");
    h.run_with_uploads(|enc, u| {
        rib.inject_stroke(enc, u, 0, &w11_dabs, true, true).unwrap();
        for dab in &w11_dabs {
            ord.inject_stroke(enc, u, 0, std::slice::from_ref(dab), true, true).unwrap();
        }
    });
    assert_all_eight_outputs_match(&h, &rib, &ord, &tiles, 0, "W11 rb=2.75 Coarse");
}

#[test]
fn ribbon_trace_pickup_and_receding_ridge_post_tip_flux_before_publish() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    use layer_render::DabStyle;

    let h = Harness::new(false);
    let extent = [512, 256];
    let tiles = [[0, 0], [1, 0]];
    for pitch in [CellPitch::Fine, CellPitch::Coarse] {
        let px = pitch.cell_pixels() as f32;
        let mut clean_brush = layer_core::default_brush(DefaultBrushPreset::WatercolorDetail);
        clean_brush.diameter = 24.0;
        clean_brush.transport.as_mut().unwrap().water_load = 0.6;
        let clean_style = DabStyle::for_brush(&clean_brush, StrokeTool::Brush);
        let mut first = crate::tests::test_dab([180.0, 128.0], [1e-5, 0.0, 0.0, 1.0], 0.9);
        first.radii = [12.0, 12.0];
        first.contact = [0.9, 0.0, 1.0, 0.0];
        first.previous_contact = [1.0 / 120.0, 0.9, 0.0, 0.0];
        let (mut rec, init, tip) = super::wet::StrokeRecord::open(&first, &clean_style, pitch);
        let mut pickup_dabs = Vec::new();
        for step in 0..8 {
            let mut d = first;
            d.center.x = 180.0 + step as f32 * 16.0;
            d.motion = if step == 0 { [0.0, 0.0] } else { [16.0, 0.0] };
            if let Some((gd, _)) = rec.advance(&d, &clean_style) { pickup_dabs.push(gd); }
        }
        let seed_strips = |l: &WetLayer| {
            for &t in &tiles {
                h.set_tile(l, t, |[gx, _]| {
                    let wx = (gx as f32 + 0.5) * px;
                    if wx < 220.0 {
                        Cell { state: [1.3, 0.45, 0.02, 0.01], pops: [0.16; 4], deposit: [0.05, 0.0, 0.0, 1.3], word: u32::MAX }
                    } else if wx < 280.0 {
                        Cell { state: [1.3, 0.01, 0.42, 0.03], pops: [0.16; 4], deposit: [0.0, 0.05, 0.0, 1.3], word: u32::MAX }
                    } else {
                        Cell { state: [1.3, 0.02, 0.01, 0.44], pops: [0.16; 4], deposit: [0.0, 0.0, 0.05, 1.3], word: u32::MAX }
                    }
                });
            }
        };
        for k in 2..=pickup_dabs.len() {
            let mut rib = h.layer_at_pitch(pitch, &tiles, extent);
            let mut ord = h.layer_at_pitch(pitch, &tiles, extent);
            seed_strips(&rib);
            seed_strips(&ord);
            h.run_with_uploads(|enc, u| {
                rib.open_brush(enc, u, 0, &init, tip).unwrap();
                ord.open_brush(enc, u, 0, &init, tip).unwrap();
            });
            if k == pickup_dabs.len() { assert_ribbon_admits(&rib, 0, &pickup_dabs, true, true, &format!("pickup {pitch:?}")); }
            h.run_with_uploads(|enc, u| {
                rib.inject_stroke(enc, u, 0, &pickup_dabs[..k], true, true).unwrap();
                for dab in &pickup_dabs[..k] {
                    ord.inject_stroke(enc, u, 0, std::slice::from_ref(dab), true, true).unwrap();
                }
            });
            assert_all_eight_outputs_match(&h, &rib, &ord, &tiles, 0, &format!("pickup {pitch:?} k={k}"));
            if k == pickup_dabs.len() {
                assert_post_tick_and_bake_match(&h, &mut rib, &mut ord, &tiles, 0, &format!("pickup {pitch:?}"));
            }
        }

        let mut ridge_brush = layer_core::default_brush(DefaultBrushPreset::WatercolorDetail);
        ridge_brush.diameter = 28.0;
        ridge_brush.transport.as_mut().unwrap().water_load = 1.0;
        let ridge_style = DabStyle::for_brush(&ridge_brush, StrokeTool::Brush);
        let mut rfirst = crate::tests::test_dab([224.0, 128.0], [0.85, 0.12, 0.05, 1.0], 0.9);
        rfirst.radii = [14.0, 14.0];
        rfirst.contact = [1.0, 0.0, 1.0, 0.0];
        rfirst.previous_contact = [1.0 / 60.0, 1.0, 0.0, 0.0];
        let (mut rrec, rinit, rtip) = super::wet::StrokeRecord::open(&rfirst, &ridge_style, pitch);
        assert!(rrec.ridge_k > 0.0);
        let mut ridge_dabs = Vec::new();
        for step in 0..6 {
            let mut d = rfirst;
            d.center.x = 224.0 + step as f32 * 12.0;
            d.motion = [12.0, 0.0];
            if let Some((mut gd, _)) = rrec.advance(&d, &ridge_style) {
                gd.speed = 1.8;
                gd.exposure = 1.0;
                gd.release_exposure = 1.0;
                ridge_dabs.push(gd);
            }
        }
        let seed_receding = |l: &WetLayer| {
            for &t in &tiles {
                h.set_tile(l, t, |[gx, gy]| {
                    let g = (gx as f32 * 0.03 + gy as f32 * 0.02).sin().abs();
                    Cell {
                        state: [0.82, 0.10 + 0.15 * g, 0.25, 0.35 - 0.1 * g],
                        pops: [0.12; 4],
                        deposit: [0.04, 0.08, 0.12, 1.85],
                        word: u32::MAX,
                    }
                });
            }
        };
        for k in 2..=ridge_dabs.len() {
            let mut rib = h.layer_at_pitch(pitch, &tiles, extent);
            let mut ord = h.layer_at_pitch(pitch, &tiles, extent);
            seed_receding(&rib);
            seed_receding(&ord);
            h.run_with_uploads(|enc, u| {
                rib.open_brush(enc, u, 0, &rinit, rtip).unwrap();
                ord.open_brush(enc, u, 0, &rinit, rtip).unwrap();
            });
            if k == ridge_dabs.len() { assert_ribbon_admits(&rib, 0, &ridge_dabs, true, false, &format!("ridge {pitch:?}")); }
            h.run_with_uploads(|enc, u| {
                rib.inject_stroke(enc, u, 0, &ridge_dabs[..k], true, false).unwrap();
                for dab in &ridge_dabs[..k] {
                    ord.inject_stroke(enc, u, 0, std::slice::from_ref(dab), true, false).unwrap();
                }
            });
            assert_all_eight_outputs_match(&h, &rib, &ord, &tiles, 0, &format!("ridge {pitch:?} k={k}"));
            if k == ridge_dabs.len() {
                assert_post_tick_and_bake_match(&h, &mut rib, &mut ord, &tiles, 0, &format!("ridge {pitch:?}"));
            }
        }
    }
}

#[test]
fn ribbon_shear_seam_selection_wall_and_gpu_handoffs_k0_mid_last_plus_reuse() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    use layer_render::DabStyle;

    let h = Harness::new(false);
    let extent = [512, 256];
    let tiles = [[0, 0], [1, 0]];
    let mut sel_mask = vec![255u8; 512 * 256];
    for y in 0..256 {
        for x in 252..260 {
            if y < 120 {
                sel_mask[y * 512 + x] = 0;
            }
        }
    }
    let sbytes: Vec<u8> = [0u32, 0, 512, 256, 0, 2, 0, 0].into_iter().flat_map(u32::to_le_bytes).chain(sel_mask).collect();
    let sel_buf = h.r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None, contents: &sbytes, usage: wgpu::BufferUsages::STORAGE,
    });

    for pitch in [CellPitch::Fine, CellPitch::Coarse] {
        let px = pitch.cell_pixels() as f32;
        let mut brush = layer_core::default_brush(DefaultBrushPreset::WatercolorDetail);
        brush.diameter = 24.0;
        brush.transport.as_mut().unwrap().water_load = 0.85;
        let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
        let mut first = crate::tests::test_dab([180.0, 128.0], [0.8, 0.15, 0.05, 1.0], 0.9);
        first.radii = [12.0, 12.0];
        first.contact = [0.9, 0.0, 1.0, 0.0];
        first.previous_contact = [1.0 / 120.0, 0.9, 0.0, 0.0];
        let (mut rec, init, tip) = super::wet::StrokeRecord::open(&first, &style, pitch);
        let mut dabs = Vec::new();
        for step in 0..6 {
            let mut d = first;
            d.center.x = 200.0 + step as f32 * 16.0;
            d.motion = [16.0, 0.0];
            if let Some((mut gd, _)) = rec.advance(&d, &style) {
                gd.speed = 1.6;
                gd.exposure = 0.7;
                gd.release_exposure = 0.7;
                dabs.push(gd);
            }
        }
        assert_eq!(dabs.len(), 6);

        for (case_name, wet_x_min, expected_resume) in [
            ("k=0", 0.0f32, 0u32),
            ("k=mid", 244.0f32, 3u32),
            ("k=last", 278.0f32, 5u32),
        ] {
            let seed = |l: &WetLayer| {
                for &t in &tiles {
                    h.set_tile(l, t, |[gx, gy]| {
                        let wx = (gx as f32 + 0.5) * px;
                        let wy = (gy as f32 + 0.5) * px;
                        if wx >= wet_x_min {
                            let g = ((wx - wet_x_min) * 0.02 + wy * 0.015).sin().abs();
                            Cell {
                                state: [1.1, 0.05 + 0.4 * g, 0.35 * (1.0 - g), 0.25],
                                pops: [0.14; 4],
                                deposit: [0.02, 0.03, 0.04, 1.6],
                                word: u32::MAX,
                            }
                        } else {
                            Cell { state: [0.0; 4], pops: [0.0; 4], deposit: [0.0; 4], word: 0 }
                        }
                    });
                }
            };

            let mut plain_probe = h.layer_at_pitch(pitch, &tiles, extent);
            plain_probe.select(Some(&sel_buf));
            seed(&plain_probe);
            h.run_with_uploads(|enc, u| {
                plain_probe.open_brush(enc, u, 0, &init, tip).unwrap();
                plain_probe.prepare(enc, u).unwrap();
            });
            assert_ribbon_admits(&plain_probe, 0, &dabs, true, true, &format!("shear {case_name} {pitch:?}"));
            let shear_k = plain_probe.brush_shear_k[0];
            let ridge_k = plain_probe.brush_ridge_k[0];
            let dflags: Vec<_> = dabs.iter().map(|d| (ridge_k > 0.0 && d.speed > 1e-3, WetLayer::dab_can_shear(d, shear_k, pitch))).collect();
            let specs = plain_probe.build_ribbon_specs(&dabs, &dflags, shear_k, 18.0 / pitch.scale_f32(), pitch);
            let (cnt, bbox_opt) = WetLayer::pack_ribbon_packet(&specs, pitch.slot_cells() as i32);
            assert_eq!(cnt, dabs.len(), "shear {case_name} {pitch:?} must fit in one packet");
            let bbox = bbox_opt.unwrap();
            h.run_with_uploads(|enc, u| {
                let side = pitch.slot_cells() as i32;
                let [bx0, by0, bx1, by1] = bbox;
                let bw = bx1 - bx0 + 1;
                let bh = by1 - by0 + 1;
                let blk_x0 = bx0 >> 3;
                let blk_y0 = by0 >> 3;
                let blk_w = (bx1 >> 3) - blk_x0 + 1;
                let blk_h = (by1 >> 3) - blk_y0 + 1;
                let tx0 = bx0 / side;
                let ty0 = by0 / side;
                let tx1 = bx1 / side;
                let ty1 = by1 / side;
                let tw = tx1 - tx0 + 1;
                let th = ty1 - ty0 + 1;
                let mut tile_slots = [MISSING; RIBBON_MAX_TILES];
                for ty in 0..th {
                    for tx in 0..tw {
                        tile_slots[(ty * tw + tx) as usize] = plain_probe.slot([(tx0 + tx) as u32, (ty0 + ty) as u32]).unwrap_or(MISSING);
                    }
                }
                let mut max_bw = 1u32;
                let mut max_bh = 1u32;
                let mut geom_off = 0u32;
                let mut span_words = [0u32; RIBBON_MAX_SPANS * 16];
                let mut dab_words = [0u32; RIBBON_MAX_SPANS * 28];
                for (k, (dab, spec)) in dabs.iter().zip(&specs).enumerate() {
                    let ridge_cap = 0.15 * (dab.exposure / 4.0).clamp(0.0, 1.0);
                    let flags = u32::from(spec.shear) | (u32::from(spec.ridge) << 1)
                        | (u32::from(dab.uses_cell_midpoint()) << 2) | ((spec.support_tiles.len() as u32) << 8);
                    let body_box = if let Some([sx0, sy0, sx1, sy1]) = spec.body {
                        let (w, hh) = (sx1 - sx0 + 1, sy1 - sy0 + 1);
                        let o = geom_off;
                        geom_off += (w * hh) as u32;
                        max_bw = max_bw.max(w as u32);
                        max_bh = max_bh.max(hh as u32);
                        (o, [sx0 - bx0, sy0 - by0, w, hh])
                    } else { (geom_off, [0, 0, 0, 0]) };
                    let block_box = spec.rw.map_or([0, 0, -1, -1], |[rx0, ry0, rx1, ry1]| [(rx0 >> 3) - blk_x0, (ry0 >> 3) - blk_y0, (rx1 >> 3) - blk_x0, (ry1 >> 3) - blk_y0]);
                    let mut stiles = [0xffu32; 4];
                    for (ti, &[tx, ty]) in spec.support_tiles.iter().enumerate() {
                        let (itx, ity) = (tx as i32, ty as i32);
                        if itx >= tx0 && itx <= tx1 && ity >= ty0 && ity <= ty1 {
                            stiles[ti] = ((ity - ty0) * tw + (itx - tx0)) as u32;
                        }
                    }
                    let base = k * 16;
                    span_words[base..base + 4].copy_from_slice(&[body_box.0, ridge_cap.to_bits(), flags, k as u32]);
                    span_words[base + 4..base + 8].copy_from_slice(&body_box.1.map(|v| v as u32));
                    span_words[base + 8..base + 12].copy_from_slice(&block_box.map(|v| v as u32));
                    span_words[base + 12..base + 16].copy_from_slice(&stiles);
                    let dbase = k * 28;
                    for (dst, w) in dab_words[dbase..dbase + 28].iter_mut().zip(dab.words()) { *dst = w.to_bits(); }
                }
                let (meta_off, prologue) = plain_probe.reserve_ribbon_meta(enc);
                let cmds = if prologue { enc.prologue() } else { &mut **enc };
                u.write_mapped(cmds, &plain_probe.ribbon_meta, meta_off, RIBBON_META_SIZE, |mapped| {
                    let header = [
                        0, dabs.len() as u32, 0, 0,
                        bx0 as u32, by0 as u32, bw as u32, bh as u32,
                        blk_x0 as u32, blk_y0 as u32, blk_w as u32, blk_h as u32,
                        tx0 as u32, ty0 as u32, tw as u32, th as u32,
                    ];
                    crate::vector::fill_words(mapped, 0, header.into_iter().chain(tile_slots).chain(span_words).chain(dab_words));
                }).unwrap();
                let off = meta_off as u32;
                let bgrid = [(bw as u32).div_ceil(8), (bh as u32).div_ceil(8), 1];
                let pgrid = [max_bw.div_ceil(8), max_bh.div_ceil(8), dabs.len() as u32];
                let gg = plain_probe.cached(Entry::RibbonGather, 0, |l| {
                    let cur = &l.atlas.fields[l.parity];
                    let wc = &l.atlas.fields[l.word_parity].words;
                    l.bound(Entry::RibbonGather, &[
                        l.step_params.as_entire_binding(), cur.state.resource(), cur.pops.resource(), cur.deposit.resource(),
                        wc.resource(), l.atlas.link.resource(), l.tile_flags.as_entire_binding(), l.atlas.dry_cov.resource(),
                        l.atlas.hold.resource(), l.brush_record.as_entire_binding(), l.ribbon_cells.as_entire_binding(), l.ribbon_meta_binding(),
                    ])
                });
                plain_probe.run_entry(enc, Entry::RibbonGather, &gg, &[off], bgrid, None);
                let pg = plain_probe.cached(Entry::RibbonPrecomputeContact, 0, |l| l.bound(Entry::RibbonPrecomputeContact, &[
                    l.step_params.as_entire_binding(), l.brush_record.as_entire_binding(), l.ribbon_cells.as_entire_binding(),
                    l.ribbon_geom.as_entire_binding(), l.ribbon_meta_binding(),
                ]));
                plain_probe.run_entry(enc, Entry::RibbonPrecomputeContact, &pg, &[off], pgrid, None);
                let plg = plain_probe.cached(Entry::RibbonCausalPlain, 0, |l| l.bound(Entry::RibbonCausalPlain, &[
                    l.brush_record.as_entire_binding(), l.ribbon_cells.as_entire_binding(), l.ribbon_geom.as_entire_binding(),
                    l.ribbon_tmp.as_entire_binding(), l.ribbon_meta_binding(),
                ]));
                plain_probe.run_entry(enc, Entry::RibbonCausalPlain, &plg, &[off], [1, 1, 1], None);
            });
            let actual_resume = read_ribbon_resume_span(&h, &plain_probe);
            assert_eq!(actual_resume, expected_resume, "shear handoff {case_name} {pitch:?}: expected resume_span={expected_resume}, got {actual_resume}");

            let mut rib = h.layer_at_pitch(pitch, &tiles, extent);
            let mut ord = h.layer_at_pitch(pitch, &tiles, extent);
            rib.select(Some(&sel_buf));
            ord.select(Some(&sel_buf));
            seed(&rib);
            seed(&ord);
            h.run_with_uploads(|enc, u| {
                rib.open_brush(enc, u, 0, &init, tip).unwrap();
                ord.open_brush(enc, u, 0, &init, tip).unwrap();
                rib.inject_stroke(enc, u, 0, &dabs, true, true).unwrap();
                for dab in &dabs {
                    ord.inject_stroke(enc, u, 0, std::slice::from_ref(dab), true, true).unwrap();
                }
            });
            assert_eq!(read_ribbon_resume_span(&h, &rib), dabs.len() as u32, "shear {case_name} {pitch:?} must finish all spans");
            assert_all_eight_outputs_match(&h, &rib, &ord, &tiles, 0, &format!("shear {case_name} {pitch:?}"));

            let mut plain_dabs = dabs[..4].to_vec();
            for d in &mut plain_dabs {
                d.speed = 0.0;
                d.sweep = [0.0, 0.0];
                d.centre[1] += 8.0 / pitch.scale_f32();
            }
            h.run_with_uploads(|enc, u| {
                rib.inject_stroke(enc, u, 0, &plain_dabs, false, false).unwrap();
                for dab in &plain_dabs {
                    ord.inject_stroke(enc, u, 0, std::slice::from_ref(dab), false, false).unwrap();
                }
            });
            assert_eq!(read_ribbon_resume_span(&h, &rib), plain_dabs.len() as u32, "shear-free reuse {case_name} {pitch:?}");
            assert_all_eight_outputs_match(&h, &rib, &ord, &tiles, 0, &format!("shear-free reuse {case_name} {pitch:?}"));
            assert_post_tick_and_bake_match(&h, &mut rib, &mut ord, &tiles, 0, &format!("shear+reuse {case_name} {pitch:?}"));
        }
    }
}

#[test]
fn ribbon_signed_tie_backlog_1024_fallback_and_packet_boundaries() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    use layer_render::DabStyle;

    let h = Harness::new(false);
    let extent = [512, 256];
    let tiles = [[0, 0], [1, 0]];
    let pitch = CellPitch::Coarse;

    let mut brush = layer_core::default_brush(DefaultBrushPreset::WatercolorDetail);
    brush.diameter = 20.0;
    brush.transport.as_mut().unwrap().water_load = 0.35;
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let mut first = crate::tests::test_dab([120.0, 128.0], [0.4, 0.2, 0.7, 1.0], 0.9);
    first.radii = [10.0, 10.0];
    first.contact = [0.9, 0.0, 1.0, 0.0];
    first.previous_contact = [1.0 / 120.0, 0.9, 0.0, 0.0];
    let (mut rec, init, tip) = super::wet::StrokeRecord::open(&first, &style, pitch);
    let mut mixed = Vec::new();
    for step in 0..8 {
        let mut d = first;
        d.center.x = 120.0 + (step % 4) as f32 * 16.0;
        d.center.y = 120.0 + (step / 4) as f32 * 16.0;
        d.motion = [4.0, 0.0];
        if let Some((mut gd, _)) = rec.advance(&d, &style) {
            gd.speed = 1.0;
            gd.exposure = 0.5;
            gd.release_exposure = 0.5;
            mixed.push(gd);
        }
    }
    let mut high_shear = mixed[3];
    high_shear.speed = 3.0;
    high_shear.exposure = 10.0;
    high_shear.release_exposure = 10.0;
    let mut with_fallback = Vec::new();
    with_fallback.extend_from_slice(&mixed[..4]);
    with_fallback.push(high_shear);
    with_fallback.extend_from_slice(&mixed[4..]);

    let seed_checker = |l: &WetLayer| {
        for &t in &tiles {
            h.set_tile(l, t, |[gx, gy]| {
                if (gx + gy) % 2 == 0 {
                    Cell { state: [1.8, 0.5, 0.1, 0.2], pops: [0.22; 4], deposit: [0.05, 0.02, 0.03, 1.8], word: u32::MAX }
                } else {
                    Cell { state: [0.0; 4], pops: [0.0; 4], deposit: [0.0; 4], word: 0 }
                }
            });
        }
    };

    let mut rib = h.layer_at_pitch(pitch, &tiles, extent);
    let mut ord = h.layer_at_pitch(pitch, &tiles, extent);
    seed_checker(&rib);
    seed_checker(&ord);
    h.run_with_uploads(|enc, u| {
        rib.open_brush(enc, u, 0, &init, tip).unwrap();
        ord.open_brush(enc, u, 0, &init, tip).unwrap();
    });
    let side = pitch.slot_cells() as i32;
    let fb_flags: Vec<(bool, bool)> = with_fallback.iter()
        .map(|d| (rib.brush_ridge_k[0] > 0.0 && d.speed > 1e-3, WetLayer::dab_can_shear(d, rib.brush_shear_k[0], pitch)))
        .collect();
    let fb_specs = rib.build_ribbon_specs(&with_fallback, &fb_flags, rib.brush_shear_k[0], 18.0 / pitch.scale_f32(), pitch);
    assert_eq!(fb_specs.len(), 9);
    assert!(fb_specs[..4].iter().all(|s| s.eligible), "prefix spans must be ribbon-eligible");
    assert!(!fb_specs[4].eligible, "high-shear span must exceed the 2-cell limit and reject to ordered fallback");
    assert!(fb_specs[5..].iter().all(|s| s.eligible), "suffix spans must be ribbon-eligible");
    assert_eq!(WetLayer::pack_ribbon_packet(&fb_specs[..], side).0, 4, "prefix must pack 4 spans");
    assert_eq!(WetLayer::pack_ribbon_packet(&fb_specs[4..], side).0, 0, "rejected span must fall back to ordered");
    assert_eq!(WetLayer::pack_ribbon_packet(&fb_specs[5..], side).0, 4, "suffix must readmit 4 spans");
    h.run_with_uploads(|enc, u| {
        rib.inject_stroke(enc, u, 0, &with_fallback, true, true).unwrap();
        for dab in &with_fallback {
            ord.inject_stroke(enc, u, 0, std::slice::from_ref(dab), true, true).unwrap();
        }
    });
    assert_all_eight_outputs_match(&h, &rib, &ord, &tiles, 0, "signed_tie + mid-interval shear fallback");

    let mut b1_init = init;
    b1_init.wp = [init.wp[0] * 1.4, 0.0, 0.0, 0.0];
    let bead = wet::LastPatch {
        centre: mixed[0].centre,
        axis: mixed[0].axis,
        width: mixed[0].rb,
        length: mixed[0].lp,
        elong: mixed[0].elong_s,
        reach: mixed[0].reach_cells,
        bend: [0.2, -0.1],
        speed: 0.5,
        pressure: 0.8,
        absorbance: mixed[0].absorbance,
        pitch,
    };
    h.run_with_uploads(|enc, u| {
        rib.refresh_brush_opening(enc, 1u32 << 0).unwrap();
        ord.refresh_brush_opening(enc, 1u32 << 0).unwrap();
        rib.inject_stroke(enc, u, 0, &mixed[..4], true, true).unwrap();
        for dab in &mixed[..4] { ord.inject_stroke(enc, u, 0, std::slice::from_ref(dab), true, true).unwrap(); }
        rib.open_brush(enc, u, 1, &b1_init, tip).unwrap();
        ord.open_brush(enc, u, 1, &b1_init, tip).unwrap();
        rib.inject_stroke(enc, u, 1, &mixed[4..], true, false).unwrap();
        for dab in &mixed[4..] { ord.inject_stroke(enc, u, 1, std::slice::from_ref(dab), true, false).unwrap(); }
        rib.apply_bead(enc, u, &bead, 0.5, 0).unwrap();
        ord.apply_bead(enc, u, &bead, 0.5, 0).unwrap();
    });
    assert_all_eight_outputs_match(&h, &rib, &ord, &tiles, 0, "packet boundaries slot 0");
    assert_all_eight_outputs_match(&h, &rib, &ord, &tiles, 1, "packet boundaries slot 1");
    assert_post_tick_and_bake_match(&h, &mut rib, &mut ord, &tiles, 0, "packet boundaries");

    let mut backlog = Vec::with_capacity(1024);
    for k in 0..1024 {
        let mut d = mixed[k % mixed.len()];
        d.centre = [16.0 + (k % 16) as f32 * 0.5, 16.0 + ((k / 16) % 16) as f32 * 0.5];
        d.speed = 0.0;
        d.sweep = [0.0, 0.0];
        d.exposure = 0.05;
        d.release_exposure = 0.05;
        backlog.push(d);
    }
    let mut b_rib = h.layer_at_pitch(pitch, &tiles, extent);
    let mut b_ord = h.layer_at_pitch(pitch, &tiles, extent);
    h.run_with_uploads(|enc, u| {
        b_rib.open_brush(enc, u, 0, &init, tip).unwrap();
        b_rib.inject_stroke(enc, u, 0, &backlog, false, false).unwrap();
    });
    h.run_with_uploads(|enc, u| {
        b_ord.open_brush(enc, u, 0, &init, tip).unwrap();
    });
    for chunk in backlog.chunks(64) {
        h.run_with_uploads(|enc, u| {
            for dab in chunk {
                b_ord.inject_stroke(enc, u, 0, std::slice::from_ref(dab), false, false).unwrap();
            }
        });
    }
    assert_all_eight_outputs_match(&h, &b_rib, &b_ord, &tiles, 0, "1024-span backlog split");
}

#[test]
fn ribbon_visit_charging_wet_ridge_and_active_shear_tail_rotation() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    use layer_render::DabStyle;

    let h = Harness::new(false);
    let extent = [256, 256];
    let tiles = [[0, 0]];
    for pitch in [CellPitch::Fine, CellPitch::Coarse] {
        let px = pitch.cell_pixels() as f32;
        let side = pitch.slot_cells() as i32;
        let mut brush = layer_core::default_brush(DefaultBrushPreset::WatercolorDetail);
        brush.diameter = 4.0;
        brush.transport.as_mut().unwrap().water_load = 0.85;
        let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
        let mut first = crate::tests::test_dab([11.5 * px, 11.5 * px], [0.7, 0.2, 0.1, 1.0], 0.9);
        first.radii = [2.0, 2.0];
        first.contact = [0.9, 0.0, 1.0, 0.0];
        first.previous_contact = [1.0 / 120.0, 0.9, 0.0, 0.0];
        let (mut rec, init, tip) = super::wet::StrokeRecord::open(&first, &style, pitch);
        let mut ridge_dabs = Vec::new();
        for step in 0..6 {
            let mut d = first;
            d.center.x = (11.5 + (step as f32 - 2.5) * 0.02) * px;
            d.motion = [0.1 * px, 0.0];
            if let Some((mut gd, _)) = rec.advance(&d, &style) {
                gd.centre = [11.5, 11.5];
                gd.sweep = [0.1, 0.0];
                gd.contact_reach_cells = 1.2;
                gd.reach_cells = 2.5;
                gd.speed = 1.6;
                gd.exposure = 0.8;
                gd.release_exposure = 0.8;
                ridge_dabs.push(gd);
            }
        }
        assert_eq!(ridge_dabs.len(), 6);

        let seed_wet_ridge = |l: &WetLayer| {
            h.set_tile(l, [0, 0], |[gx, gy]| {
                let g = (gx as f32 * 0.07 + gy as f32 * 0.05).sin().abs();
                Cell { state: [0.82, 0.15 + 0.1 * g, 0.25, 0.30], pops: [0.12; 4], deposit: [0.04, 0.08, 0.12, 1.85], word: u32::MAX }
            });
        };

        let mut rib = h.layer_at_pitch(pitch, &tiles, extent);
        let mut ord = h.layer_at_pitch(pitch, &tiles, extent);
        seed_wet_ridge(&rib);
        seed_wet_ridge(&ord);
        h.run_with_uploads(|enc, u| {
            rib.open_brush(enc, u, 0, &init, tip).unwrap();
            ord.open_brush(enc, u, 0, &init, tip).unwrap();
        });
        let ridge_flags: Vec<(bool, bool)> = ridge_dabs.iter().map(|_| (true, false)).collect();
        let ridge_specs = rib.build_ribbon_specs(&ridge_dabs, &ridge_flags, rib.brush_shear_k[0], 2.0, pitch);
        let (packed, bbox) = WetLayer::pack_ribbon_packet(&ridge_specs, side);
        assert_eq!(packed, 6, "6-span wet-ridge fixture must pack in one packet ({pitch:?})");
        let [bx0, by0, bx1, by1] = bbox.unwrap();
        let packet_blocks = (((bx1 >> 3) - (bx0 >> 3) + 1) * ((by1 >> 3) - (by0 >> 3) + 1)) as u32;
        assert_eq!(packet_blocks, 1, "6-span wet-ridge fixture must occupy one 8x8 block ({pitch:?})");
        let (plain_visits, tail_visits) = WetLayer::ribbon_causal_visits(&ridge_specs, packet_blocks);
        assert_eq!((plain_visits, tail_visits), (48, 0), "6 spans x 8 walks x 1 block must charge 48 plain visits ({pitch:?})");

        crate::submission::wash_observer::start();
        h.run_with_uploads(|enc, u| {
            rib.inject_stroke(enc, u, 0, &ridge_dabs, true, false).unwrap();
        });
        let ridge_chunks = crate::submission::wash_observer::finish();
        assert_eq!(ridge_chunks.len(), 1);
        let gather_g = ((bx1 - bx0 + 1) as u32).div_ceil(8) * ((by1 - by0 + 1) as u32).div_ceil(8);
        let pre_g = ridge_specs.iter().filter_map(|s| s.body).map(|[x0, _, x1, _]| (x1 - x0 + 1) as u32).max().unwrap_or(1).div_ceil(8)
            * ridge_specs.iter().filter_map(|s| s.body).map(|[_, y0, _, y1]| (y1 - y0 + 1) as u32).max().unwrap_or(1).div_ceil(8)
            * 6;
        assert_eq!(ridge_chunks[0][1], u64::from(gather_g + pre_g + 48 + gather_g + gather_g));
        h.run_with_uploads(|enc, u| {
            for dab in &ridge_dabs {
                ord.inject_stroke(enc, u, 0, std::slice::from_ref(dab), true, false).unwrap();
            }
        });
        assert_all_eight_outputs_match(&h, &rib, &ord, &tiles, 0, &format!("wet ridge 48-visit {pitch:?}"));

        let mut s_brush = layer_core::default_brush(DefaultBrushPreset::WatercolorDetail);
        s_brush.diameter = 20.0;
        s_brush.transport.as_mut().unwrap().water_load = 0.85;
        let s_style = DabStyle::for_brush(&s_brush, StrokeTool::Brush);
        let mut s_first = crate::tests::test_dab([100.0, 100.0], [0.8, 0.15, 0.05, 1.0], 0.9);
        s_first.radii = [10.0, 10.0];
        s_first.contact = [0.9, 0.0, 1.0, 0.0];
        s_first.previous_contact = [1.0 / 120.0, 0.9, 0.0, 0.0];
        let (mut s_rec, s_init, s_tip) = super::wet::StrokeRecord::open(&s_first, &s_style, pitch);
        let mut shear_dabs = Vec::new();
        for step in 0..6 {
            let mut d = s_first;
            d.center.x = 100.0 + step as f32 * 8.0;
            d.motion = [8.0, 0.0];
            if let Some((mut gd, _)) = s_rec.advance(&d, &s_style) {
                gd.speed = 1.6;
                gd.exposure = 0.7;
                gd.release_exposure = 0.7;
                shear_dabs.push(gd);
            }
        }
        let mut s_rib = h.layer_at_pitch(pitch, &tiles, extent);
        let mut s_ord = h.layer_at_pitch(pitch, &tiles, extent);
        for l in [&s_rib, &s_ord] {
            h.set_tile(l, [0, 0], |[gx, _]| {
                Cell { state: [1.35, 0.45, 0.08 + (gx as f32 * 0.01), 0.12], pops: [0.16; 4], deposit: [0.02, 0.04, 0.06, 1.85], word: u32::MAX }
            });
        }
        h.run_with_uploads(|enc, u| {
            s_rib.open_brush(enc, u, 0, &s_init, s_tip).unwrap();
            s_ord.open_brush(enc, u, 0, &s_init, s_tip).unwrap();
        });
        let s_flags: Vec<(bool, bool)> = shear_dabs.iter().map(|_| (true, true)).collect();
        let s_specs = s_rib.build_ribbon_specs(&shear_dabs, &s_flags, s_rib.brush_shear_k[0], 18.0 / pitch.scale_f32(), pitch);
        let (s_packed, s_bbox) = WetLayer::pack_ribbon_packet(&s_specs, side);
        assert_eq!(s_packed, 6, "active-shear tail fixture must pack 6 spans ({pitch:?})");
        let [sbx0, sby0, sbx1, sby1] = s_bbox.unwrap();
        let s_blocks = (((sbx1 >> 3) - (sbx0 >> 3) + 1) * ((sby1 >> 3) - (sby0 >> 3) + 1)) as u32;
        let (s_plain, s_tail) = WetLayer::ribbon_causal_visits(&s_specs, s_blocks);
        assert_eq!(s_plain, 6 * 8 * s_blocks);
        assert!(s_tail >= 6 * (12 * s_blocks + 1), "tail must charge >= 12 walks/span + scales ({s_tail} vs blocks={s_blocks})");
        let s_gather = ((sbx1 - sbx0 + 1) as u32).div_ceil(8) * ((sby1 - sby0 + 1) as u32).div_ceil(8);
        let visit_limit = s_tail + 2 * s_gather;
        let clock: crate::submission::WashClock = std::sync::Arc::new(|| 0);

        crate::submission::wash_observer::start();
        h.run_with_uploads(|enc, u| {
            enc.limit_wash([CommandEncoder::WASH_GROUPS, visit_limit], clock.clone());
            s_rib.inject_stroke(enc, u, 0, &shear_dabs, true, true).unwrap();
        });
        let shear_chunks = crate::submission::wash_observer::finish();
        assert_eq!(shear_chunks.len(), 2, "tight visit limit must rotate between plain and shear tail ({pitch:?}): {shear_chunks:?}");
        assert!(shear_chunks[0][1] <= u64::from(visit_limit) && shear_chunks[0][1] >= u64::from(s_plain));
        assert_eq!(shear_chunks[1][1], u64::from(s_tail + 2 * s_gather));
        assert_eq!(read_ribbon_resume_span(&h, &s_rib), 6);
        h.run_with_uploads(|enc, u| {
            for dab in &shear_dabs {
                s_ord.inject_stroke(enc, u, 0, std::slice::from_ref(dab), true, true).unwrap();
            }
        });
        assert_all_eight_outputs_match(&h, &s_rib, &s_ord, &tiles, 0, &format!("active shear tail rotation {pitch:?}"));
    }
}

#[test]
fn ribbon_thirsty_suction_cell_outside_geom_rect_in_body_block() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    use layer_render::DabStyle;

    let h = Harness::new(false);
    let extent = [256, 256];
    let tiles = [[0, 0]];
    for pitch in [CellPitch::Fine, CellPitch::Coarse] {
        let px = pitch.cell_pixels() as f32;
        let side = pitch.slot_cells() as i32;
        let mut brush = layer_core::default_brush(DefaultBrushPreset::WatercolorDetail);
        brush.diameter = 24.0;
        brush.transport.as_mut().unwrap().water_load = 0.12;
        let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
        let mut first = crate::tests::test_dab([10.0 * px, 11.0 * px], [0.2, 0.3, 0.7, 1.0], 0.9);
        first.radii = [12.0, 12.0];
        first.contact = [0.9, 0.0, 1.0, 0.0];
        first.previous_contact = [1.0 / 120.0, 0.9, 0.0, 0.0];
        let (mut rec, init, tip) = super::wet::StrokeRecord::open(&first, &style, pitch);
        let mut dabs = Vec::new();
        for _ in 0..4 {
            let mut d = first;
            d.motion = [0.0, 0.0];
            if let Some((mut gd, _)) = rec.advance(&d, &style) {
                gd.centre = [10.0, 11.0];
                gd.sweep = [0.0, 0.0];
                gd.contact_reach_cells = 3.77;
                gd.reach_cells = 6.99;
                dabs.push(gd);
            }
        }
        assert_eq!(dabs.len(), 4);

        let mut rib = h.layer_at_pitch(pitch, &tiles, extent);
        let mut ord = h.layer_at_pitch(pitch, &tiles, extent);
        for l in [&rib, &ord] {
            h.set_tile(l, [0, 0], |[gx, gy]| {
                if gx < 24 && gy < 24 {
                    Cell { state: [1.35, 0.25, 0.18, 0.09], pops: [0.16; 4], deposit: [0.03, 0.02, 0.01, 1.35], word: u32::MAX }
                } else {
                    Cell { state: [0.0; 4], pops: [0.0; 4], deposit: [0.0; 4], word: 0 }
                }
            });
        }
        h.run_with_uploads(|enc, u| {
            rib.open_brush(enc, u, 0, &init, tip).unwrap();
            ord.open_brush(enc, u, 0, &init, tip).unwrap();
        });
        let flags: Vec<(bool, bool)> = dabs.iter().map(|_| (false, false)).collect();
        let specs = rib.build_ribbon_specs(&dabs, &flags, rib.brush_shear_k[0], 0.0, pitch);
        let [bx0, _by0, bx1, _by1] = specs[0].body.unwrap();
        assert!(bx0 <= 10 && bx1 == 14, "cell (15,11) must lie outside body rect [{bx0}..={bx1}] in block (1,1)");
        assert_eq!(WetLayer::pack_ribbon_packet(&specs, side).0, 4);
        h.run_with_uploads(|enc, u| {
            rib.inject_stroke(enc, u, 0, &dabs, false, false).unwrap();
            for dab in &dabs {
                ord.inject_stroke(enc, u, 0, std::slice::from_ref(dab), false, false).unwrap();
            }
        });
        assert_all_eight_outputs_match(&h, &rib, &ord, &tiles, 0, &format!("suction outside body rect {pitch:?}"));
    }
}

fn write_coarse_u_tile(h: &Harness, layer: &WetLayer, ctile: [u32; 2], value: [f32; 4]) {
    let slot = layer.coarse.tile_slot(ctile).unwrap();
    let [x, y] = [slot % coarse::COARSE_SLOTS * coarse::COARSE_TILE, slot / coarse::COARSE_SLOTS * coarse::COARSE_TILE];
    let texel: [u8; 16] = std::array::from_fn(|i| value[i / 4].to_le_bytes()[i % 4]);
    let data: Vec<u8> = std::iter::repeat_n(texel, (coarse::COARSE_TILE * coarse::COARSE_TILE) as usize)
        .flatten()
        .collect();
    let dest = wgpu::TexelCopyTextureInfo {
        texture: layer.coarse.u_texture(),
        mip_level: 0,
        origin: wgpu::Origin3d { x, y, z: 0 },
        aspect: wgpu::TextureAspect::All,
    };
    let layout = wgpu::TexelCopyBufferLayout {
        offset: 0,
        bytes_per_row: Some(coarse::COARSE_TILE * 16),
        rows_per_image: Some(coarse::COARSE_TILE),
    };
    let extent = wgpu::Extent3d { width: coarse::COARSE_TILE, height: coarse::COARSE_TILE, depth_or_array_layers: 1 };
    h.r.queue.write_texture(dest, &data, layout, extent);
}

#[test]
fn coarse_force_cull_bit_exact_with_far_overlapping_and_overflow_forces() {
    let h = Harness::new(true);
    let extent = [2048, 1024];
    let tiles: Vec<[u32; 2]> = (0..4).flat_map(|ty| (0..8).map(move |tx| [tx, ty])).collect();
    for pitch in [CellPitch::Fine, CellPitch::Coarse] {
        let s = pitch.scale() as f32;
        let touching = vec![
            CoarseForce { center: [24.0 / s, 28.0 / s], radius: 6.0 / s, segment: [4.0 / s, -3.0 / s], drag: 0.35, goal: [2.4 / s, -0.8 / s] },
            CoarseForce { center: [30.0 / s, 26.0 / s], radius: 5.0 / s, segment: [-2.0 / s, 5.0 / s], drag: 0.45, goal: [-1.1 / s, 1.9 / s] },
            CoarseForce { center: [26.0 / s, 32.0 / s], radius: 8.0 / s, segment: [0.0, 0.0], drag: 0.25, goal: [0.9 / s, 1.3 / s] },
            CoarseForce { center: [22.0 / s, 24.0 / s], radius: 4.5 / s, segment: [3.0 / s, 3.0 / s], drag: 0.50, goal: [1.8 / s, -1.5 / s] },
        ];
        let far_off_canvas = CoarseForce {
            center: [9000.0 / s, 9000.0 / s],
            radius: 4.0 / s,
            segment: [2.0 / s, -1.0 / s],
            drag: 0.6,
            goal: [3.0 / s, 2.0 / s],
        };
        let zero_drag = CoarseForce {
            center: [24.0 / s, 28.0 / s],
            radius: 12.0 / s,
            segment: [0.0, 0.0],
            drag: 0.0,
            goal: [9.0 / s, -9.0 / s],
        };
        let far_on_canvas = CoarseForce {
            center: [480.0 / s, 220.0 / s],
            radius: 5.0 / s,
            segment: [3.0 / s, -2.0 / s],
            drag: 0.4,
            goal: [-2.0 / s, 1.4 / s],
        };

        let make_layer = || {
            let layer = h.layer_at_pitch(pitch, &tiles, extent);
            for &t in &tiles {
                h.set_tile(&layer, t, |[x, y]| prewet(1.2 + 0.01 * x as f32, 0.1 + 0.005 * y as f32));
            }
            layer
        };

        let mut base = make_layer();
        base.push_coarse_forces(&touching);
        run_coarse_only(&h, &mut base);

        let mut interleaved = Vec::new();
        for (idx, &f) in touching.iter().enumerate() {
            interleaved.push(far_off_canvas);
            interleaved.push(zero_drag);
            interleaved.push(f);
            if idx == 1 {
                for _ in 0..320 {
                    interleaved.push(far_off_canvas);
                }
            }
        }
        let mut culled = make_layer();
        culled.push_coarse_forces(&interleaved);
        run_coarse_only(&h, &mut culled);

        let dc = coarse::doc_coarse(extent);
        for cy in 0..dc[1].div_ceil(coarse::COARSE_TILE) {
            for cx in 0..dc[0].div_ceil(coarse::COARSE_TILE) {
                let Some(_) = base.coarse.tile_slot([cx, cy]) else { continue };
                let got = read_coarse_rgba(&h, culled.coarse.u_texture(), &culled, [cx, cy]);
                let exp = read_coarse_rgba(&h, base.coarse.u_texture(), &base, [cx, cy]);
                for (i, (g, e)) in got.iter().zip(&exp).enumerate() {
                    assert_eq!(g.map(f32::to_bits), e.map(f32::to_bits), "{pitch:?} tile [{cx},{cy}] cell {i} u mismatch");
                }
            }
        }

        let mut with_distant_tile = Vec::new();
        for _ in 0..8000 {
            with_distant_tile.push(far_on_canvas);
        }
        with_distant_tile.extend_from_slice(&touching);
        let mut overflow = make_layer();
        h.run_with_uploads(|enc, u| overflow.prepare(enc, u).unwrap());
        let slices = overflow.coarse.plan_force_slices(&with_distant_tile, dc);
        assert_eq!(slices.len(), 1);
        assert!(slices[0].batches.len() > 1, "{pitch:?}: 8000 touching forces must spill into coarse_apply_forces");
        overflow.push_coarse_forces(&with_distant_tile);
        run_coarse_only(&h, &mut overflow);

        let got_near = read_coarse_rgba(&h, overflow.coarse.u_texture(), &overflow, [0, 0]);
        let exp_near = read_coarse_rgba(&h, base.coarse.u_texture(), &base, [0, 0]);
        for (i, (g, e)) in got_near.iter().zip(&exp_near).enumerate() {
            assert_eq!(g.map(f32::to_bits), e.map(f32::to_bits), "{pitch:?} overflow tile [0,0] cell {i} u mismatch");
        }
        let far_ctile = [dc[0].saturating_sub(1) / coarse::COARSE_TILE, dc[1].saturating_sub(1) / coarse::COARSE_TILE];
        let got_far = read_coarse_rgba(&h, overflow.coarse.u_texture(), &overflow, far_ctile);
        assert!(got_far.iter().any(|v| v[0].abs() + v[1].abs() > 0.05), "{pitch:?}: far tile must still receive its forces");
    }
}

#[test]
fn coarse_force_cull_matches_ordered_on_signed_zero_negative_drag_and_non_finite_goals() {
    let h = Harness::new(true);
    let extent = [1024, 512];
    let tiles = [[0, 0], [3, 1]];
    let dc = coarse::doc_coarse(extent);
    let run_pair = |pitch: CellPitch, start_u: [f32; 4], forces: &[CoarseForce]| -> (Vec<[f32; 4]>, Vec<[f32; 4]>) {
        let mut culled = h.layer_at_pitch(pitch, &tiles, extent);
        let mut ordered = h.layer_at_pitch(pitch, &tiles, extent);
        for layer in [&mut culled, &mut ordered] {
            for &t in &tiles {
                h.set_tile(layer, t, |_| prewet(1.2, 0.1));
            }
            h.run_with_uploads(|enc, u| layer.prepare(enc, u).unwrap());
            write_coarse_u_tile(&h, layer, [0, 0], start_u);
        }
        let culled_slices = culled.coarse.plan_force_slices(forces, dc);
        let ordered_slices = ordered.coarse.plan_ordered_force_slices(forces);
        h.run_with_uploads(|enc, u| {
            culled
                .coarse
                .dispatch_force_slices(&culled.device, &culled.pipelines.coarse, enc, u, extent, &culled_slices)
                .unwrap();
            ordered
                .coarse
                .dispatch_force_slices(&ordered.device, &ordered.pipelines.coarse, enc, u, extent, &ordered_slices)
                .unwrap();
        });
        (
            read_coarse_rgba(&h, culled.coarse.u_texture(), &culled, [0, 0]),
            read_coarse_rgba(&h, ordered.coarse.u_texture(), &ordered, [0, 0]),
        )
    };
    let assert_bits_eq = |got: &[[f32; 4]], exp: &[[f32; 4]], label: &str| {
        for (i, (g, e)) in got.iter().zip(exp).enumerate() {
            assert_eq!(g.map(f32::to_bits), e.map(f32::to_bits), "{label} cell {i} mismatch");
        }
    };

    let mut astra_clamp = vec![
        CoarseForce { center: [2.0, 2.0], radius: 100.0, segment: [0.0, 0.0], drag: 0.75, goal: [0.0, 0.0] };
        62
    ];
    astra_clamp.push(CoarseForce {
        center: [2.0, 2.0],
        radius: 100.0,
        segment: [0.0, 0.0],
        drag: 0.5,
        goal: [0.0, 512.0],
    });
    let (c_clamp, o_clamp) = run_pair(CellPitch::Fine, [-1.0, 0.0, 0.0, 0.0], &astra_clamp);
    assert_bits_eq(&c_clamp, &o_clamp, "astra clamp signed-zero fixture");
    assert_eq!(c_clamp[0][0].to_bits(), 0x8000_0000, "clamp must preserve -0.0 in x");
    assert_eq!(c_clamp[0][1].to_bits(), 0x4280_0000, "clamp must reach 64.0 in y");

    let mut astra_clamp_with_far = astra_clamp.clone();
    astra_clamp_with_far.push(CoarseForce {
        center: [5000.0, 5000.0],
        radius: 4.0,
        segment: [0.0, 0.0],
        drag: 0.5,
        goal: [1.0, 1.0],
    });
    let (c_clamp_far, o_clamp_far) = run_pair(CellPitch::Fine, [-1.0, 0.0, 0.0, 0.0], &astra_clamp_with_far);
    assert_bits_eq(&c_clamp_far, &o_clamp_far, "astra clamp fixture plus far nonnegative force");
    assert_eq!(c_clamp_far[0][0].to_bits(), 0x8000_0000);
    assert_eq!(c_clamp_far[0][1].to_bits(), 0x4280_0000);

    for pitch in [CellPitch::Fine, CellPitch::Coarse] {
        let far_neg_zero = CoarseForce {
            center: [5000.0, 5000.0],
            radius: 4.0,
            segment: [0.0, 0.0],
            drag: -0.0,
            goal: [1.0, -1.0],
        };
        let (c_nz, o_nz) = run_pair(pitch, [-0.0, -0.0, 0.0, 0.0], &[far_neg_zero]);
        assert_bits_eq(&c_nz, &o_nz, &format!("{pitch:?} astra far -0.0 drag"));
        assert_eq!(c_nz[0][0].to_bits(), 0x8000_0000);
        assert_eq!(c_nz[0][1].to_bits(), 0x8000_0000);

        let near_neg_zero = CoarseForce { center: [2.0, 2.0], radius: 100.0, ..far_neg_zero };
        let (c_near_nz, o_near_nz) = run_pair(pitch, [-0.0, -0.0, 0.0, 0.0], &[near_neg_zero]);
        assert_bits_eq(&c_near_nz, &o_near_nz, &format!("{pitch:?} covering -0.0 drag"));
        assert_eq!(c_near_nz[0][0].to_bits(), 0x8000_0000);
        assert_eq!(c_near_nz[0][1].to_bits(), 0x8000_0000);

        let far_pos = CoarseForce { drag: 0.5, goal: [1.0, -1.0], ..far_neg_zero };
        let (c_fp, o_fp) = run_pair(pitch, [-0.0, -0.0, 0.0, 0.0], &[far_pos]);
        assert_bits_eq(&c_fp, &o_fp, &format!("{pitch:?} far positive goal no-op"));
        assert_eq!(c_fp[0][0].to_bits(), 0x8000_0000);
        assert_eq!(c_fp[0][1].to_bits(), 0x8000_0000);

        let far_inf = CoarseForce { drag: 0.5, goal: [f32::INFINITY, -1.0], ..far_neg_zero };
        let (c_inf, o_inf) = run_pair(pitch, [-0.0, -0.0, 0.0, 0.0], &[far_inf]);
        assert_bits_eq(&c_inf, &o_inf, &format!("{pitch:?} far non-finite goal no-op"));
        assert_eq!(c_inf[0][0].to_bits(), 0x8000_0000);
        assert_eq!(c_inf[0][1].to_bits(), 0x8000_0000);

        let neg_drag = CoarseForce {
            center: [4.0, 4.0],
            radius: 10.0,
            segment: [0.0, 0.0],
            drag: -0.25,
            goal: [1.0, 0.0],
        };
        let (c_nd, o_nd) = run_pair(pitch, [-0.0, -0.0, 0.0, 0.0], &[neg_drag]);
        assert_bits_eq(&c_nd, &o_nd, &format!("{pitch:?} negative drag"));
        assert!(c_nd[0][0] < 0.0, "{pitch:?} negative drag must still apply where covering");
    }
}

#[test]
fn coarse_force_batch_planner_culls_far_tiles_and_marks_chunk_clamps() {
    let h = Harness::new(true);
    let extent = [2048, 1024];
    let tiles: Vec<[u32; 2]> = (0..4).flat_map(|ty| (0..8).map(move |tx| [tx, ty])).collect();
    let mut layer = h.layer_at_pitch(CellPitch::Coarse, &tiles, extent);
    h.run_with_uploads(|enc, u| layer.prepare(enc, u).unwrap());
    let dc = coarse::doc_coarse(extent);

    let near = CoarseForce { center: [4.0, 4.0], radius: 2.0, segment: [0.0, 0.0], drag: 0.5, goal: [1.0, 0.0] };
    let far = CoarseForce { center: [9000.0, 9000.0], radius: 2.0, segment: [0.0, 0.0], drag: 0.5, goal: [1.0, 0.0] };
    let mut seq = vec![near];
    seq.extend(std::iter::repeat_n(far, 260));
    seq.push(near);
    let slices = layer.coarse.plan_force_slices(&seq, dc);
    assert_eq!(slices.len(), 1);
    let batches = &slices[0].batches;
    assert_eq!(batches.len(), 1);
    let group_count = layer.coarse.tile_count() * 4;
    let non_empty: Vec<usize> = (0..group_count).filter(|&g| batches[0].words[g * 2 + 1] > 0).collect();
    assert_eq!(non_empty, vec![0], "only group 0 of tile [0,0] should receive the two near forces");
    let h0 = batches[0].words[0];
    let start = (h0 & 0xffff) as usize;
    let lead = h0 >> 16;
    let count = batches[0].words[1] as usize;
    assert_eq!(lead, 0);
    assert_eq!(count, 2);
    assert_eq!(batches[0].words[start] >> 16, 1, "first near force precedes 1 chunk boundary");
    assert_eq!(batches[0].words[start + 1] >> 16, 1, "second near force closes final chunk");
    assert_eq!(batches[0].words[2] >> 16, 2, "untouched groups run both chunk clamps");

    let mut lead_gap_seq = vec![far; 512];
    lead_gap_seq.push(near);
    lead_gap_seq.extend(std::iter::repeat_n(far, 512));
    lead_gap_seq.push(near);
    lead_gap_seq.extend(std::iter::repeat_n(far, 512));
    let gap_slices = layer.coarse.plan_force_slices(&lead_gap_seq, dc);
    let gap_batches = &gap_slices[0].batches;
    assert_eq!(gap_batches.len(), 1);
    let gh0 = gap_batches[0].words[0];
    let gstart = (gh0 & 0xffff) as usize;
    assert_eq!(gh0 >> 16, 2, "leading empty chunks 0..1 require 2 clamps before first force in chunk 2");
    assert_eq!(gap_batches[0].words[gstart] >> 16, 2, "interior gap from chunk 2 to chunk 4 requires 2 clamps");
    assert_eq!(gap_batches[0].words[gstart + 1] >> 16, 3, "trailing chunks 4..6 require 3 clamps");
    assert_eq!(gap_batches[0].words[2] >> 16, 7, "untouched groups require all 7 chunk clamps");

    let far_nan_goal = layer.coarse.plan_force_slices(&[CoarseForce { goal: [f32::NAN, 0.0], ..far }], dc);
    assert_eq!(far_nan_goal[0].batches.len(), 1);
    assert_eq!(far_nan_goal[0].batches[0].force_count, 0, "far force with NaN goal is culled");

    let nan_geom = layer.coarse.plan_force_slices(&[CoarseForce { center: [f32::NAN, 0.0], ..far }], dc);
    assert_eq!(nan_geom[0].batches.len(), 1);
    assert!((0..group_count).all(|g| nan_geom[0].batches[0].words[g * 2 + 1] == 1), "non-finite geometry must visit every group");
}

#[test]
fn coarse_force_slice_planner_handles_8192_tiles_and_mismatched_slice_parity() {
    let h = Harness::new(true);
    let extent = [40960, 20480];
    let dc = coarse::doc_coarse(extent);
    let coarse_w = dc[0].div_ceil(coarse::COARSE_TILE);
    let coarse_h = dc[1].div_ceil(coarse::COARSE_TILE);
    assert_eq!(coarse_w * coarse_h, 8192);

    let fine_tiles = [[0, 0], [extent[0] / PAGE_SIZE - 1, extent[1] / PAGE_SIZE - 1]];
    let mut layer = h.layer_at_pitch(CellPitch::Coarse, &fine_tiles, extent);
    for &ft in &fine_tiles {
        h.set_tile(&layer, ft, |_| prewet(1.4, 0.12));
    }
    h.run(|enc| {
        for cy in 0..coarse_h {
            for cx in 0..coarse_w {
                layer.coarse.allocate_coarse_tile(&layer.device, enc, &layer.zeros, [cx, cy]).unwrap();
            }
        }
    });
    h.run_with_uploads(|enc, u| layer.prepare(enc, u).unwrap());
    assert_eq!(layer.coarse.tile_count(), 8192);

    let near_s0 = CoarseForce { center: [4.0, 4.0], radius: 2.0, segment: [0.0, 0.0], drag: 0.5, goal: [1.5, -0.7] };
    let one_hit_slices = layer.coarse.plan_force_slices(&[near_s0], dc);
    assert_eq!(one_hit_slices.len(), 4);
    let mut total_hits = 0u32;
    for slice in &one_hit_slices {
        let groups = (slice.tile_end - slice.tile_start) * 4;
        for batch in &slice.batches {
            assert!(batch.words.len() <= 65536, "packed slice batch exceeded 65536 words: {}", batch.words.len());
            if batch.flags != 0 {
                for g in 0..groups {
                    let start = (batch.words[g * 2] & 0xffff) as usize;
                    let count = batch.words[g * 2 + 1] as usize;
                    assert!(start + count <= batch.words.len());
                    for k in start..start + count {
                        let f_off = (batch.words[k] & 0xffff) as usize;
                        assert!(f_off + 8 <= batch.words.len());
                    }
                    total_hits += count as u32;
                }
            }
        }
    }
    assert_eq!(one_hit_slices[0].batches[0].words.len(), 2048 * 8 + 1 + 8);
    assert_eq!(total_hits, 1);

    let broadcast = CoarseForce { center: [f32::NAN, 0.0], ..near_s0 };
    let all_hit_slices = layer.coarse.plan_force_slices(&[broadcast], dc);
    assert_eq!(all_hit_slices.len(), 4);
    for slice in &all_hit_slices {
        assert_eq!(slice.batches.len(), 1);
        assert!(slice.batches[0].words.len() <= 2048 * 8 + 2048 * 4 + 8);
        assert!(slice.batches[0].words.len() <= 65536);
    }

    let far_ctile = [coarse_w - 1, coarse_h - 1];
    let scale = CellPitch::Coarse.scale_f32();
    let ratio = 5.0 / scale;
    let offset = 0.5 * (ratio - 1.0);
    let far_cx = (dc[0] - 4) as f32 * ratio + offset;
    let far_cy = (dc[1] - 4) as f32 * ratio + offset;
    let near_s3 = CoarseForce { center: [far_cx, far_cy], radius: 8.0 / scale, segment: [0.0, 0.0], drag: 0.45, goal: [-1.2, 0.9] };
    let mut uneven = vec![near_s0; 6000];
    uneven.push(near_s3);
    let uneven_slices = layer.coarse.plan_force_slices(&uneven, dc);
    assert_eq!(uneven_slices.len(), 4);
    assert!(
        uneven_slices[0].batches.len() > 1 && uneven_slices[0].batches.len().is_multiple_of(2),
        "slice 0 must take even batches: {}",
        uneven_slices[0].batches.len()
    );
    assert_eq!(uneven_slices[3].batches.len(), 1, "slice 3 must take 1 batch to trigger parity alignment");

    let mut reference = h.layer_at_pitch(CellPitch::Coarse, &fine_tiles, extent);
    for &ft in &fine_tiles {
        h.set_tile(&reference, ft, |_| prewet(1.4, 0.12));
    }
    h.run_with_uploads(|enc, u| reference.prepare(enc, u).unwrap());
    assert!(reference.coarse.tile_count() < 2048);

    for step in 0..2 {
        let seq = if step == 0 { &uneven[..] } else { &[near_s0, near_s3][..] };
        layer.push_coarse_forces(seq);
        reference.push_coarse_forces(seq);
        run_coarse_only(&h, &mut layer);
        run_coarse_only(&h, &mut reference);
        for ctile in [[0, 0], far_ctile] {
            let got = read_coarse_rgba(&h, layer.coarse.u_texture(), &layer, ctile);
            let exp = read_coarse_rgba(&h, reference.coarse.u_texture(), &reference, ctile);
            assert!(got.iter().any(|v| v[0].abs() + v[1].abs() > 1e-3), "step {step} tile {ctile:?} must have nonzero velocity");
            for (i, (g, e)) in got.iter().zip(&exp).enumerate() {
                assert_eq!(g.map(f32::to_bits), e.map(f32::to_bits), "step {step} tile {ctile:?} cell {i} mismatch across slices");
            }
        }
    }
}

#[test]
fn coarse_force_cull_matches_unculled_across_multi_chunk_speed_limit_and_leading_motion() {
    let h = Harness::new(true);
    let extent = [1024, 512];
    let tiles: Vec<[u32; 2]> = (0..2).flat_map(|ty| (0..4).map(move |tx| [tx, ty])).collect();
    let dc = coarse::doc_coarse(extent);
    let read_flag_any_u = |layer: &WetLayer| -> u32 {
        let buf = h.r.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: 16,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = h.r.device.create_command_encoder(&Default::default());
        enc.copy_buffer_to_buffer(layer.coarse.stats_buffer(), 0, &buf, 0, 16);
        h.r.queue.submit([enc.finish()]);
        buf.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
        crate::test_support::complete_device(&h.r.device);
        let bytes = buf.slice(..).get_mapped_range().unwrap();
        u32::from_le_bytes(bytes[0..4].try_into().unwrap())
    };
    let write_angled_limit_u = |layer: &WetLayer, ctile: [u32; 2], max_u: f32| {
        let slot = layer.coarse.tile_slot(ctile).unwrap();
        let [x, y] = [slot % coarse::COARSE_SLOTS * coarse::COARSE_TILE, slot / coarse::COARSE_SLOTS * coarse::COARSE_TILE];
        let mut data = Vec::with_capacity(256 * 16);
        for i in 0..256u32 {
            let ang = (i as f32 + 0.37) * 0.0241;
            let vx = ang.cos() * (max_u * 1.5);
            let vy = ang.sin() * (max_u * 1.5);
            let m = (vx * vx + vy * vy).sqrt();
            for f in [vx * (max_u / m), vy * (max_u / m), 0.0, 0.0] {
                data.extend_from_slice(&f.to_le_bytes());
            }
        }
        h.r.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: layer.coarse.u_texture(),
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            &data,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(coarse::COARSE_TILE * 16), rows_per_image: Some(coarse::COARSE_TILE) },
            wgpu::Extent3d { width: coarse::COARSE_TILE, height: coarse::COARSE_TILE, depth_or_array_layers: 1 },
        );
    };

    for pitch in [CellPitch::Coarse, CellPitch::Fine] {
        let s = pitch.scale() as f32;
        let max_u = 64.0 / s;
        let far_cull = CoarseForce { center: [9000.0 / s, 9000.0 / s], radius: 2.0 / s, segment: [0.0, 0.0], drag: 0.5, goal: [1.0, 1.0] };
        let make_layer = || {
            let mut layer = h.layer_at_pitch(pitch, &tiles, extent);
            for &t in &tiles {
                h.set_tile(&layer, t, |_| prewet(1.5, 0.1));
            }
            h.run_with_uploads(|enc, u| layer.prepare(enc, u).unwrap());
            layer
        };
        let assert_matches_ordered = |seq: &[CoarseForce], seed_limit: bool, seed_const: Option<[f32; 4]>, label: &str| {
            let mut lc = make_layer();
            let mut lo = make_layer();
            for cy in 0..dc[1].div_ceil(coarse::COARSE_TILE) {
                for cx in 0..dc[0].div_ceil(coarse::COARSE_TILE) {
                    if lc.coarse.tile_slot([cx, cy]).is_none() { continue; }
                    if seed_limit {
                        write_angled_limit_u(&lc, [cx, cy], max_u);
                        write_angled_limit_u(&lo, [cx, cy], max_u);
                    } else if let Some(v) = seed_const {
                        write_coarse_u_tile(&h, &lc, [cx, cy], v);
                        write_coarse_u_tile(&h, &lo, [cx, cy], v);
                    }
                }
            }
            let culled_slices = lc.coarse.plan_force_slices(seq, dc);
            let ordered_slices = lo.coarse.plan_ordered_force_slices(seq);
            h.run_with_uploads(|enc, u| {
                lc.coarse.dispatch_force_slices(&lc.device, &lc.pipelines.coarse, enc, u, extent, &culled_slices).unwrap();
                lo.coarse.dispatch_force_slices(&lo.device, &lo.pipelines.coarse, enc, u, extent, &ordered_slices).unwrap();
            });
            assert_eq!(read_flag_any_u(&lc), read_flag_any_u(&lo), "{pitch:?} {label}: FLAG_ANY_U mismatch");
            for cy in 0..dc[1].div_ceil(coarse::COARSE_TILE) {
                for cx in 0..dc[0].div_ceil(coarse::COARSE_TILE) {
                    if lc.coarse.tile_slot([cx, cy]).is_none() { continue; }
                    let got = read_coarse_rgba(&h, lc.coarse.u_texture(), &lc, [cx, cy]);
                    let exp = read_coarse_rgba(&h, lo.coarse.u_texture(), &lo, [cx, cy]);
                    for (i, (g, e)) in got.iter().zip(&exp).enumerate() {
                        assert_eq!(g.map(f32::to_bits), e.map(f32::to_bits), "{pitch:?} {label} tile [{cx},{cy}] cell {i} mismatch");
                    }
                }
            }
        };

        let mut interior = vec![
            CoarseForce { center: [8.0 / s, 8.0 / s], radius: 30.0 / s, segment: [0.0, 0.0], drag: 0.95, goal: [max_u * 2.1, max_u * 1.7] },
            CoarseForce { center: [24.0 / s, 12.0 / s], radius: 30.0 / s, segment: [4.0 / s, -2.0 / s], drag: 0.9, goal: [-max_u * 1.9, max_u * 2.3] },
        ];
        interior.resize(768, far_cull);
        interior.push(CoarseForce { center: [12.0 / s, 12.0 / s], radius: 24.0 / s, segment: [0.0, 0.0], drag: 0.3, goal: [10.0 / s, -8.0 / s] });
        assert_matches_ordered(&interior, true, None, "interior empty chunks at limit");

        let mut leading = vec![far_cull; 512];
        leading.push(CoarseForce { center: [10.0 / s, 10.0 / s], radius: 24.0 / s, segment: [0.0, 0.0], drag: 0.25, goal: [10.0 / s, -7.0 / s] });
        leading.resize(1024, far_cull);
        assert_matches_ordered(&leading, true, None, "leading and trailing empty chunks at limit");

        let mut leading_stop = vec![far_cull; 512];
        leading_stop.push(CoarseForce { center: [128.0 / s, 64.0 / s], radius: 400.0 / s, segment: [0.0, 0.0], drag: 1.0, goal: [0.0, 0.0] });
        assert_matches_ordered(&leading_stop, false, Some([0.5, 0.0, 0.0, 0.0]), "leading motion check before zeroing force");

        let mut r5_12_chunks = Vec::with_capacity(3072);
        for i in 0..3072usize {
            let chunk = i / 256;
            if chunk % 3 == 1 {
                r5_12_chunks.push(far_cull);
            } else {
                let ang = (i as f32) * 0.137;
                let cx = ((i % 7) as f32 * 36.0 + 12.0) / s;
                let cy = (((i / 7) % 4) as f32 * 28.0 + 10.0) / s;
                r5_12_chunks.push(CoarseForce {
                    center: [cx, cy],
                    radius: 8.0 / s,
                    segment: [ang.cos() * 2.0 / s, ang.sin() * 2.0 / s],
                    drag: 0.85,
                    goal: [ang.cos() * max_u * 2.2, ang.sin() * max_u * 2.2],
                });
            }
        }
        assert_matches_ordered(&r5_12_chunks, true, None, "r5 12-chunk multi-tile at speed limit");

        let mut batch_boundary = Vec::with_capacity(8500);
        for i in 0..7680usize {
            let ang = (i as f32) * 0.091;
            batch_boundary.push(CoarseForce {
                center: [170.0 / s, 40.0 / s],
                radius: 6.0 / s,
                segment: [0.0, 0.0],
                drag: 0.8,
                goal: [ang.cos() * max_u * 2.0, ang.sin() * max_u * 2.0],
            });
        }
        batch_boundary.resize(8192, far_cull);
        batch_boundary.push(CoarseForce {
            center: [10.0 / s, 10.0 / s],
            radius: 24.0 / s,
            segment: [0.0, 0.0],
            drag: 0.35,
            goal: [max_u * 1.4, -max_u * 1.1],
        });
        let probe_layer = make_layer();
        assert!(
            probe_layer.coarse.plan_force_slices(&batch_boundary, dc)[0].batches.len() > 1,
            "{pitch:?}: batch-boundary speed-limit fixture must span >1 batch",
        );
        assert_matches_ordered(&batch_boundary, true, None, "batch-boundary overflow at speed limit");
    }
}

#[test]
fn drying_time_calibration_matches_slider_seconds_and_default_is_bit_exact() {
    use layer_core::{DefaultBrushPreset, StrokeTool, WatercolorDrying};

    let h = Harness::new(true);
    let extent = [512, 512];
    let tiles = [[0, 0], [1, 0], [0, 1], [1, 1]];

    let build_stroke = |pitch: CellPitch| {
        let mut brush = layer_core::default_brush(DefaultBrushPreset::WatercolorWash);
        brush.diameter = 64.0;
        if let Some(transport) = brush.transport.as_mut() {
            transport.water_load = 1.0;
        }
        let style = layer_render::DabStyle::for_brush(&brush, StrokeTool::Brush);
        let dt = 1.0f32 / 120.0;
        let step_px = 300.0 * dt;
        let length_px = 160.0f32;
        let steps = (length_px / step_px).round() as usize;
        let x0 = 256.0 - 0.5 * length_px;
        let mut first = crate::tests::test_dab([x0, 256.0], [0.1, 0.2, 0.7, 1.0], brush.flow);
        first.radii = [32.0; 2];
        first.contact = [1.0, 0.0, 1.0, 0.0];
        first.previous_contact = [0.0, 1.0, 0.0, 0.0];
        let (mut record, init, tip) = wet::StrokeRecord::open(&first, &style, pitch);
        let mut dabs = Vec::new();
        let mut coarse = Vec::new();
        for step in 0..=steps {
            let mut dab = first;
            if step > 0 {
                dab.center.x = x0 + step as f32 * step_px;
                dab.motion = [step_px, 0.0];
                dab.previous_contact = [dt, 1.0, 0.0, 0.0];
            }
            if let Some((gpu, force)) = record.advance(&dab, &style) {
                dabs.push(gpu);
                if let Some(force) = force { coarse.push(force); }
            }
        }
        (init, tip, dabs, coarse)
    };

    let paint_layer = |pitch: CellPitch, init: &BrushRecordInit, tip: [f32; 2], dabs: &[Dab], coarse: &[CoarseForce]| {
        let mut layer = h.layer_at_pitch(pitch, &tiles, extent);
        h.run_with_uploads(|encoder, uploads| {
            layer.open_brush(encoder, uploads, 0, init, tip).unwrap();
            layer.inject_stroke(encoder, uploads, 0, dabs, true, true).unwrap();
            layer.settle_brushes(encoder, 1).unwrap();
        });
        if !coarse.is_empty() { layer.push_coarse_forces(coarse); }
        layer
    };

    let step_production = |layer: &mut WetLayer, serials: std::ops::Range<u64>| {
        h.run_with_uploads(|encoder, uploads| {
            for serial in serials {
                layer.step(encoder, uploads, tick(serial)).unwrap();
            }
        });
    };

    let (fine_init, fine_tip, fine_dabs, fine_coarse) = build_stroke(CellPitch::Fine);
    let mut untouched = paint_layer(CellPitch::Fine, &fine_init, fine_tip, &fine_dabs, &fine_coarse);
    let mut configured = paint_layer(CellPitch::Fine, &fine_init, fine_tip, &fine_dabs, &fine_coarse);
    assert!(!configured.step_params_dirty());
    configured.set_evaporation(WatercolorDrying::default().evaporation());
    assert!(!configured.step_params_dirty());
    step_production(&mut untouched, 0..60);
    step_production(&mut configured, 0..60);
    for &tile in &tiles {
        for field in 0..4 {
            assert_eq!(h.tile_field(&untouched, field, tile), h.tile_field(&configured, field, tile));
        }
    }

    configured.set_evaporation(WatercolorDrying::timed(45.0).evaporation());
    assert!(configured.step_params_dirty());
    step_production(&mut configured, 60..61);
    assert!(!configured.step_params_dirty());
    configured.set_evaporation(WatercolorDrying::timed(45.0).evaporation());
    assert!(!configured.step_params_dirty());

    let max_water = |layer: &WetLayer| -> f32 {
        tiles.iter().flat_map(|&tile| h.tile_rgba(layer, 0, tile)).map(|cell| cell[0]).fold(0.0f32, f32::max)
    };
    let measure_drying_seconds = |pitch: CellPitch, seconds: f32, init: &BrushRecordInit, tip: [f32; 2], dabs: &[Dab], coarse: &[CoarseForce]| -> f64 {
        let mut layer = paint_layer(pitch, init, tip, dabs, coarse);
        let evaporation = WatercolorDrying::timed(seconds).evaporation();
        layer.set_evaporation(evaporation);
        let mut ticks = 0u64;
        let mut water = max_water(&layer);
        while water >= 0.03 && ticks < 25_000 {
            let stride = if water > 0.15 {
                ((water - 0.10) / (0.075 * evaporation * (1.0 / 60.0)) * 0.35).clamp(1.0, 120.0) as u64
            } else if water > 0.05 { 2 } else { 1 };
            step_production(&mut layer, ticks..(ticks + stride));
            ticks += stride;
            water = max_water(&layer);
        }
        assert!(water < 0.03, "{pitch:?} T={seconds}s did not dry within {ticks} ticks: water={water}");
        ticks as f64 / 60.0
    };

    let t_fast = measure_drying_seconds(CellPitch::Fine, WatercolorDrying::MIN_SECONDS, &fine_init, fine_tip, &fine_dabs, &fine_coarse);
    let t_default_fine = measure_drying_seconds(CellPitch::Fine, WatercolorDrying::DEFAULT_SECONDS, &fine_init, fine_tip, &fine_dabs, &fine_coarse);
    let t_slow = measure_drying_seconds(CellPitch::Fine, WatercolorDrying::MAX_SECONDS, &fine_init, fine_tip, &fine_dabs, &fine_coarse);

    let (coarse_init, coarse_tip, coarse_dabs, coarse_forces) = build_stroke(CellPitch::Coarse);
    let t_default_coarse = measure_drying_seconds(CellPitch::Coarse, WatercolorDrying::DEFAULT_SECONDS, &coarse_init, coarse_tip, &coarse_dabs, &coarse_forces);

    assert!(t_fast < t_default_fine && t_default_fine < t_slow, "drying times must increase monotonically: {t_fast:.2}s, {t_default_fine:.2}s, {t_slow:.2}s");
    for (label, target, actual) in [
        ("fine 3s", f64::from(WatercolorDrying::MIN_SECONDS), t_fast),
        ("fine 20s", f64::from(WatercolorDrying::DEFAULT_SECONDS), t_default_fine),
        ("coarse 20s", f64::from(WatercolorDrying::DEFAULT_SECONDS), t_default_coarse),
        ("fine 300s", f64::from(WatercolorDrying::MAX_SECONDS), t_slow),
    ] {
        let ratio = actual / target;
        assert!((0.85..=1.15).contains(&ratio), "{label}: expected within 15% of {target}s, measured {actual:.2}s (ratio {ratio:.3})");
    }
}

#[test]
fn compact_carry_adapter_selection() {
    let pick = |name: &str, backend: wgpu::Backend| {
        let mut info = wgpu::AdapterInfo::new(wgpu::DeviceType::IntegratedGpu, backend);
        info.name = name.into();
        carry_variant_for_adapter(&info)
    };
    for name in ["Apple A10X GPU", "Apple A10 GPU", "Apple A10", "apple a10x gpu"] {
        assert_eq!(pick(name, wgpu::Backend::Metal), CarryVariant::Compact);
    }
    for (name, backend) in [
        ("Apple A10X GPU", wgpu::Backend::Vulkan),
        ("Apple A10 GPU", wgpu::Backend::Vulkan),
        ("Apple A11 GPU", wgpu::Backend::Metal),
        ("Apple A12 GPU", wgpu::Backend::Metal),
        ("Apple A12X GPU", wgpu::Backend::Metal),
        ("Apple A17 Pro", wgpu::Backend::Metal),
        ("Apple M1", wgpu::Backend::Metal),
        ("Apple M4 Max", wgpu::Backend::Metal),
        ("Apple A100 GPU", wgpu::Backend::Metal),
        ("Mali-G52 MC2", wgpu::Backend::Vulkan),
        ("NVIDIA GeForce RTX 4090", wgpu::Backend::Vulkan),
    ] {
        assert_eq!(pick(name, backend), CarryVariant::Standard, "{name} on {backend:?}");
    }
}

fn assert_carry_pipelines_bit_exact(
    h: &Harness,
    pitch: CellPitch,
    reference: Arc<Pipelines>,
    candidate: Arc<Pipelines>,
    label: &str,
) {
    let bake_tiles = |layer: &mut WetLayer, tiles: &[[u32; 2]]| -> Vec<Vec<[f32; 4]>> {
        let rect = crate::PixelRect::full([PAGE_SIZE; 2]);
        tiles.iter().map(|&tile| {
            let out = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
            h.run_with_uploads(|encoder, uploads| {
                layer.prepare_bake(encoder, uploads, &[tile], |_| rect).unwrap();
                layer.bake_region(encoder, tile, None, &out.create_view(&Default::default()), false, rect).unwrap();
            });
            float_pixels(&h.r, &out)
        }).collect()
    };

    let scale = pitch.scale();
    let s = pitch.scale_f32();
    let slot = pitch.slot_cells();

    let seam_extent = [768, 512];
    let seam_tiles = [[0, 0], [1, 0], [0, 1], [2, 0]];
    let seam_forces = [
        CoarseForce::from_velocity([slot as f32 - 3.0, 20.0 / s], 14.0 / s, [3.2 / s, 1.1 / s], 1.0),
        CoarseForce::from_velocity([4.0 / s, 6.0 / s], 12.0 / s, [-2.8 / s, -2.1 / s], 1.0),
        CoarseForce::from_velocity([slot as f32 * 2.0 + 3.0, 18.0 / s], 14.0 / s, [-3.5 / s, 1.7 / s], 1.0),
        CoarseForce::from_velocity([24.0 / s, slot as f32 - 2.0], 16.0 / s, [2.4 / s, 2.9 / s], 1.0),
    ];
    let run_seam = |pipelines: Arc<Pipelines>| {
        let mut layer = h.layer_with(pipelines, &seam_tiles, seam_extent);
        for &tile in &seam_tiles {
            h.set_tile(&layer, tile, |[x, y]| {
                let w = if ((x + y) % 7) == 0 { 0.45 } else { 1.65 + 0.25 * ((x * 3 + y * 5) % 4) as f32 };
                let r = (((x * 11 + y * 3) % 17) as f32) / 16.0;
                let g = (((x * 5 + y * 13) % 19) as f32) / 18.0;
                let b = (((x * 7 + y * 7) % 13) as f32) / 12.0;
                Cell { state: [w, r, g, b], pops: [w / 6.0; 4], deposit: [0.0, 0.0, 0.0, w], word: u32::MAX }
            });
        }
        let before = h.tile_field(&layer, 0, [0, 0]);
        layer.push_coarse_forces(&seam_forces);
        h.steps(&mut layer, 0..8, TRANSPORT);
        assert_ne!(h.tile_field(&layer, 0, [0, 0]), before, "{pitch:?}: {label} seam carry must move state");
        let fields: Vec<Vec<Vec<u8>>> = seam_tiles.iter().map(|&t| (0..4).map(|f| h.tile_field(&layer, f, t)).collect()).collect();
        let baked = bake_tiles(&mut layer, &seam_tiles);
        (fields, baked)
    };
    let (ref_fields, ref_baked) = run_seam(reference.clone());
    let (cand_fields, cand_baked) = run_seam(candidate.clone());
    assert_eq!(ref_fields, cand_fields, "{pitch:?}: {label} seam/absent-tile fields diverged");
    assert_eq!(ref_baked, cand_baked, "{pitch:?}: {label} seam/absent-tile baked output diverged");

    let sel_extent = [512, 512];
    let sel_tiles = [[0, 0], [1, 0], [0, 1], [1, 1]];
    let selection = make_selection_buffer(h, sel_extent, |gx, gy| {
        let cx = gx / scale;
        let cy = gy / scale;
        let wall = cx == slot - 1 && cy < slot + 12;
        let hole = cx >= 12 / scale && cx <= 18 / scale && cy >= 14 / scale && cy <= 20 / scale;
        let checker_corner = (cx == 28 / scale && cy == 28 / scale) || (cx == 29 / scale && cy == 29 / scale);
        let slit = cy == slot && (cx < slot - 6 || cx > slot + 6);
        !(wall || hole || checker_corner || slit)
    });
    let sel_forces = [
        CoarseForce::from_velocity([slot as f32 - 3.0, 24.0 / s], 18.0 / s, [3.6 / s, 1.4 / s], 1.0),
        CoarseForce::from_velocity([16.0 / s, 18.0 / s], 14.0 / s, [2.7 / s, -2.5 / s], 1.0),
        CoarseForce::from_velocity([28.0 / s, 28.0 / s], 12.0 / s, [-3.1 / s, 2.2 / s], 1.0),
        CoarseForce::from_velocity([slot as f32, slot as f32], 16.0 / s, [1.8 / s, 3.4 / s], 1.0),
    ];
    let run_selected = |pipelines: Arc<Pipelines>| {
        let mut layer = h.layer_with(pipelines, &sel_tiles, sel_extent);
        layer.select(Some(&selection));
        for &tile in &sel_tiles {
            h.set_tile(&layer, tile, |[x, y]| {
                let left = x < slot - 1;
                let w = 1.75;
                let r = if left { 0.85 } else { 0.0 };
                let g = if left { 0.0 } else { 0.75 };
                let b = (((x + y) % 9) as f32) / 8.0;
                Cell { state: [w, r, g, b], pops: [w / 6.0; 4], deposit: [0.0, 0.0, 0.0, w], word: u32::MAX }
            });
        }
        let before = h.tile_field(&layer, 0, [0, 0]);
        layer.push_coarse_forces(&sel_forces);
        h.steps(&mut layer, 0..8, TRANSPORT);
        assert_ne!(h.tile_field(&layer, 0, [0, 0]), before, "{pitch:?}: {label} selected carry must move state");
        let fields: Vec<Vec<Vec<u8>>> = sel_tiles.iter().map(|&t| (0..4).map(|f| h.tile_field(&layer, f, t)).collect()).collect();
        let baked = bake_tiles(&mut layer, &sel_tiles);
        (fields, baked)
    };
    let (ref_sel_fields, ref_sel_baked) = run_selected(reference);
    let (cand_sel_fields, cand_sel_baked) = run_selected(candidate);
    assert_eq!(ref_sel_fields, cand_sel_fields, "{pitch:?}: {label} selected fields diverged");
    assert_eq!(ref_sel_baked, cand_sel_baked, "{pitch:?}: {label} selected baked output diverged");
}

#[test]
fn compact_carry_is_bit_exact_across_seams_absent_tiles_and_selection() {
    let h = Harness::new(true);
    let compile_variant = |pitch: CellPitch, carry: CarryVariant| {
        let p = Arc::new(Pipelines::with_carry(&h.r.device, &h.r.queue, pitch, carry));
        crate::compile::execute(|| for kernel in p.kernels() { let _ = kernel.compile(); });
        p
    };
    for pitch in [CellPitch::Fine, CellPitch::Coarse] {
        let standard = compile_variant(pitch, CarryVariant::Standard);
        let compact = compile_variant(pitch, CarryVariant::Compact);
        assert_carry_pipelines_bit_exact(&h, pitch, standard, compact, "compact carry");
    }
}

#[test]
fn compacted_carry_helpers_match_uncompacted_form_bit_for_bit() {
    let h = Harness::new(true);
    let coarse = include_str!("coarse.wgsl");
    let uncompacted_quad = r#"fn quad_mask(i0: vec2<i32>, i1: vec2<i32>, anchor: vec2<i32>) -> u32 {
    if cparams.selected == 0u && ray_box_resident(i0, i1) { return 15u; }
    let g00 = i0;
    let g10 = vec2<i32>(i1.x, i0.y);
    let g01 = vec2<i32>(i0.x, i1.y);
    let g11 = i1;
    var mask = 0u;
    if all(g00 == anchor) { mask |= 1u; }
    if all(g10 == anchor) { mask |= 2u; }
    if all(g01 == anchor) { mask |= 4u; }
    if all(g11 == anchor) { mask |= 8u; }
    let e_top = i0.x != i1.x && face_open(g00, 0u);
    let e_bot = i0.x != i1.x && face_open(g01, 0u);
    let e_lft = i0.y != i1.y && face_open(g00, 1u);
    let e_rgt = i0.y != i1.y && face_open(g10, 1u);
    for (var iter = 0; iter < 2; iter += 1) {
        var next = mask;
        if e_top && (mask & 3u) != 0u { next |= 3u; }
        if e_bot && (mask & 12u) != 0u { next |= 12u; }
        if e_lft && (mask & 5u) != 0u { next |= 5u; }
        if e_rgt && (mask & 10u) != 0u { next |= 10u; }
        mask = next;
    }
    return mask;
}

fn box_is_open(i0: vec2<i32>) -> vec2<u32> {
    if any(i0 < vec2<i32>(0)) || any(i0 + vec2<i32>(1) >= cparams.doc_cells) {
        return vec2<u32>(0u, 0u);
    }
    let ft = i0 / SLOT;
    if any(ft >= cparams.fine_grid) { return vec2<u32>(0u, 0u); }
    let entry = fine_grid[ft.y * cparams.fine_grid.x + ft.x];
    if entry == 0u { return vec2<u32>(0u, 0u); }
    let loc = i0 - ft * SLOT;
    if loc.x == SLOT - 1 && !fine_tile_resident(ft + vec2<i32>(1, 0)) { return vec2<u32>(0u, 0u); }
    if loc.y == SLOT - 1 && !fine_tile_resident(ft + vec2<i32>(0, 1)) { return vec2<u32>(0u, 0u); }
    if loc.x == SLOT - 1 && loc.y == SLOT - 1 && !fine_tile_resident(ft + vec2<i32>(1, 1)) { return vec2<u32>(0u, 0u); }
    if cparams.selected != 0u {
        if !face_open(i0, 0u) || !face_open(i0, 1u) || !face_open(i0 + vec2<i32>(0, 1), 0u) || !face_open(i0 + vec2<i32>(1, 0), 1u) {
            return vec2<u32>(0u, 0u);
        }
        if !fine_admitted(i0) || !fine_admitted(i0 + vec2<i32>(1, 0)) || !fine_admitted(i0 + vec2<i32>(0, 1)) || !fine_admitted(i0 + vec2<i32>(1, 1)) {
            return vec2<u32>(0u, 0u);
        }
    }
    return vec2<u32>(1u, entry - 1u);
}"#;
    let quad_start = coarse.find("fn quad_mask(").expect("coarse.wgsl must define quad_mask");
    let quad_end = coarse[quad_start..].find("\nfn fine_film(").expect("coarse.wgsl must define fine_film after box_is_open") + quad_start;
    let mut uncompacted = format!("{}{uncompacted_quad}{}", &coarse[..quad_start], &coarse[quad_end..]);
    for tex in ["f16_a_in", "f16_state_in", "f16_b_in"] {
        let looped = format!(
r#"    var sum = vec4<f32>(0.0);
    var wt = 0.0;
    for (var k = 0u; k < 4u; k += 1u) {{
        if (mask & (1u << k)) != 0u {{
            let sx = (k & 1u) != 0u;
            let sy = (k & 2u) != 0u;
            let l = lookup_carry(select(c0, c1, vec2<bool>(sx, sy)));
            if l.inside {{
                let w = select(1.0 - f.x, f.x, sx) * select(1.0 - f.y, f.y, sy);
                sum += textureLoad({tex}, l.at, 0) * w;
                wt += w;
            }}
        }}
    }}
    if wt > 1e-6 {{ return sum / wt; }}
    let la = lookup_carry(anchor);
    if !la.inside {{ return vec4<f32>(0.0); }}
    return textureLoad({tex}, la.at, 0);"#
        );
        let unrolled = format!(
r#"    let w00 = (1.0 - f.x) * (1.0 - f.y);
    let w10 = f.x * (1.0 - f.y);
    let w01 = (1.0 - f.x) * f.y;
    let w11 = f.x * f.y;
    var sum = vec4<f32>(0.0);
    var wt = 0.0;
    if (mask & 1u) != 0u {{ let l = lookup_carry(c0); if l.inside {{ sum += textureLoad({tex}, l.at, 0) * w00; wt += w00; }} }}
    if (mask & 2u) != 0u {{ let l = lookup_carry(vec2<i32>(c1.x, c0.y)); if l.inside {{ sum += textureLoad({tex}, l.at, 0) * w10; wt += w10; }} }}
    if (mask & 4u) != 0u {{ let l = lookup_carry(vec2<i32>(c0.x, c1.y)); if l.inside {{ sum += textureLoad({tex}, l.at, 0) * w01; wt += w01; }} }}
    if (mask & 8u) != 0u {{ let l = lookup_carry(c1); if l.inside {{ sum += textureLoad({tex}, l.at, 0) * w11; wt += w11; }} }}
    if wt > 1e-6 {{ return sum / wt; }}
    let la = lookup_carry(anchor);
    return select(vec4<f32>(0.0), textureLoad({tex}, la.at, 0), la.inside);"#
        );
        let next = uncompacted.replacen(&looped, &unrolled, 1);
        assert_ne!(next, uncompacted, "uncompacted bilerp replacement missed {tex}");
        uncompacted = next;
    }

    for pitch in [CellPitch::Fine, CellPitch::Coarse] {
        let current = Arc::new(Pipelines::with_carry(&h.r.device, &h.r.queue, pitch, CarryVariant::Standard));
        let reference = Arc::new(Pipelines::with_coarse(&h.r.device, &h.r.queue, &uncompacted, pitch));
        for p in [&current, &reference] {
            crate::compile::execute(|| for kernel in p.kernels() { let _ = kernel.compile(); });
        }
        assert_carry_pipelines_bit_exact(&h, pitch, reference, current, "compacted carry helpers");
    }
}

#[test]
fn dried_neutral_grey_wash_bakes_achromatic_at_both_pitches() {
    use layer_core::color::{RgbColor, RgbSpace};
    use layer_core::paper::{DEFAULT_PAPER, PaperBinding, PaperSurface, built_in_paper, paper_ppi, reference};
    use layer_core::{DefaultBrushPreset, StrokeTool};

    let extent = [512, 256];
    let tiles = [[0, 0], [1, 0]];
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let binding = PaperBinding {
        surface: Arc::new(PaperSurface {
            texture: built_in_paper(DEFAULT_PAPER).unwrap().texture.clone().unwrap(),
            mapping: reference(extent, paper_ppi(None)).mapping,
        }),
        target_offset: [0, 0],
    };
    r.prepare_paper_binding(&binding, crate::startup::BRUSH).unwrap();
    let tile_spec = crate::paper::PaperTile::new(&binding.surface).unwrap();
    let paper_view = crate::paper::PaperTile::id_for(&binding).and_then(|id| r.papers.view(&id)).unwrap().clone();
    let grain = tile_spec.grain(&binding);
    let grey_linear = RgbColor::new(RgbSpace::Srgb, [46.0 / 255.0, 46.0 / 255.0, 46.0 / 255.0, 1.0])
        .unwrap()
        .linear_in(RgbSpace::Srgb)
        .unwrap();

    let dummy_paper = page_texture(&r, wgpu::TextureFormat::R8Unorm);
    let h = Harness { r, paper: dummy_paper };

    for pitch in [CellPitch::Fine, CellPitch::Coarse] {
        let p = pipelines_for(&h.r.device, &h.r.queue, pitch).clone();
        crate::compile::execute(|| for kernel in p.kernels() { let _ = kernel.compile(); });
        let mut layer = WetLayer::new(&h.r.device, p, paper_view.clone(), grain, extent).unwrap();
        h.add(&mut layer, &tiles);

        let mut brush = layer_core::default_brush(DefaultBrushPreset::WatercolorWash);
        brush.diameter = 64.0;
        if let Some(transport) = brush.transport.as_mut() {
            transport.water_load = 1.0;
        }
        let style = layer_render::DabStyle::for_brush(&brush, StrokeTool::Brush);
        let dt = 1.0f32 / 120.0;
        let step_px = 300.0 * dt;
        let length_px = 160.0f32;
        let steps = (length_px / step_px).round() as usize;
        let x0 = 256.0 - 0.5 * length_px;
        let mut first = crate::tests::test_dab([x0, 128.0], grey_linear, brush.flow);
        first.radii = [32.0; 2];
        first.contact = [1.0, 0.0, 1.0, 0.0];
        first.previous_contact = [0.0, 1.0, 0.0, 0.0];
        let (mut record, init, tip) = wet::StrokeRecord::open(&first, &style, pitch);
        let mut dabs = Vec::new();
        let mut coarse = Vec::new();
        for step in 0..=steps {
            let mut dab = first;
            if step > 0 {
                dab.center.x = x0 + step as f32 * step_px;
                dab.motion = [step_px, 0.0];
                dab.previous_contact = [dt, 1.0, 0.0, 0.0];
            }
            if let Some((gpu, force)) = record.advance(&dab, &style) {
                dabs.push(gpu);
                if let Some(force) = force { coarse.push(force); }
            }
        }
        h.run_with_uploads(|encoder, uploads| {
            layer.open_brush(encoder, uploads, 0, &init, tip).unwrap();
            layer.inject_stroke(encoder, uploads, 0, &dabs, true, true).unwrap();
            layer.settle_brushes(encoder, 1).unwrap();
        });
        if !coarse.is_empty() { layer.push_coarse_forces(&coarse); }

        let mut serial = 0u64;
        loop {
            let max_w = tiles.iter().flat_map(|&t| h.tile_rgba(&layer, 0, t)).map(|c| c[0]).fold(0.0f32, f32::max);
            if max_w < 0.03 { break; }
            assert!(serial < 4_000, "{pitch:?}: wash did not dry within {serial} ticks (max_w={max_w})");
            let stride = if max_w > 0.15 { 60 } else { 10 };
            h.run_with_uploads(|encoder, uploads| {
                for s in serial..(serial + stride) {
                    layer.step(encoder, uploads, tick(s)).unwrap();
                }
            });
            serial += stride;
        }

        let check_baked = |label: &str, pages: &[Vec<[f32; 4]>]| {
            let mut worst = 0.0f32;
            let mut worst_px = [0.0f32; 3];
            let mut painted = 0usize;
            let mut min_luma = 1.0f32;
            let mut interior_luma = Vec::new();
            for page in pages {
                for &p in page {
                    let rgb = [p[0] + (1.0 - p[3]), p[1] + (1.0 - p[3]), p[2] + (1.0 - p[3])];
                    let spread = (rgb[0] - rgb[1]).abs().max((rgb[1] - rgb[2]).abs());
                    if spread > worst {
                        worst = spread;
                        worst_px = rgb;
                    }
                    if p[3] > 0.01 {
                        painted += 1;
                        let luma = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2];
                        min_luma = min_luma.min(luma);
                        if p[3] > 0.4 {
                            interior_luma.push(luma);
                        }
                    }
                }
            }
            let mean = interior_luma.iter().copied().sum::<f32>() / interior_luma.len().max(1) as f32;
            let std = (interior_luma.iter().map(|&v| (v - mean).powi(2)).sum::<f32>() / interior_luma.len().max(1) as f32).sqrt();
            assert!(painted > 2_000 && min_luma < 0.65 && std > 0.01,
                "{label}: expected textured dark neutral wash, got painted={painted}, min_luma={min_luma:.4}, std={std:.4}");
            assert!(worst <= 1e-5, "{label}: dried neutral grey wash must bake achromatic, got max(|r-g|,|g-b|)={worst:.6} at {worst_px:?}");
        };

        let bake_clean = |layer: &mut WetLayer, tile: [u32; 2]| {
            let out = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
            h.run_with_uploads(|encoder, uploads| {
                layer.bake(encoder, uploads, tile, None, &out.create_view(&Default::default()), false).unwrap();
            });
            float_pixels(&h.r, &out)
        };
        let baked: Vec<_> = tiles.iter().map(|&tile| bake_clean(&mut layer, tile)).collect();
        check_baked(&format!("{pitch:?} default bake"), &baked);

        if pitch == CellPitch::Coarse {
            let full = crate::PixelRect::full([PAGE_SIZE; 2]);
            let direct: Vec<_> = tiles.iter().map(|&tile| {
                let out = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
                h.run_with_uploads(|encoder, uploads| {
                    layer.prepare_bake(encoder, uploads, &[tile], |_| full).unwrap();
                    layer.bake_region_direct(encoder, tile, None, &out.create_view(&Default::default()), false, full).unwrap();
                });
                float_pixels(&h.r, &out)
            }).collect();
            check_baked("Coarse direct bake", &direct);
        }
    }
}

#[test]
fn required_set_excludes_ribbon_and_interleaves_longest_first() {
    let h = Harness::new(false);
    for pitch in [CellPitch::Fine, CellPitch::Coarse] {
        let p = Pipelines::for_pitch(&h.r.device, &h.r.queue, pitch);
        let req_ids: BTreeSet<usize> = p.required_kernels().iter().map(Deferred::identity).collect();
        let def_ids: BTreeSet<usize> = p.deferred_kernels().iter().map(Deferred::identity).collect();
        assert_eq!(req_ids.len(), p.required_kernels().len(), "required_kernels must have no duplicates");
        assert_eq!(def_ids.len(), p.deferred_kernels().len(), "deferred_kernels must have no duplicates");
        assert!(req_ids.is_disjoint(&def_ids), "required and deferred sets must be disjoint");
        for &entry in &RIBBON_ENTRIES {
            let id = p.pipelines[entry as usize].identity();
            assert!(!req_ids.contains(&id), "required set must exclude ribbon entry {}", ENTRIES[entry as usize].0);
            assert!(def_ids.contains(&id), "deferred set must include ribbon entry {}", ENTRIES[entry as usize].0);
        }
        for entry in [Entry::BeadSamples, Entry::BeadSolve, Entry::BeadWeights, Entry::BeadBisect, Entry::BeadApply, Entry::BeadDebit] {
            let id = p.pipelines[entry as usize].identity();
            assert!(req_ids.contains(&id), "required set must include bead entry {}", ENTRIES[entry as usize].0);
            assert!(!def_ids.contains(&id));
        }
        assert_eq!(p.required_kernels()[0].identity(), p.coarse.pipeline(coarse::CoarseEntry::CarryMcHw).identity());
        assert_eq!(p.required_kernels()[1].identity(), p.pipelines[Entry::Inject as usize].identity());
        assert_eq!(p.required_kernels()[2].identity(), p.coarse.pipeline(coarse::CoarseEntry::CarryFwdHw).identity());
        for (idx, &entry) in RIBBON_ENTRIES.iter().enumerate() {
            assert_eq!(p.deferred_kernels()[idx].identity(), p.pipelines[entry as usize].identity());
        }
        for &entry in &COARSE_ONLY_ENTRIES {
            let id = p.pipelines[entry as usize].identity();
            assert_eq!(
                req_ids.contains(&id),
                pitch == CellPitch::Coarse,
                "{pitch:?}: coarse-only bake entry {}",
                ENTRIES[entry as usize].0,
            );
            assert!(!def_ids.contains(&id));
        }
        let expected_dead = if pitch == CellPitch::Fine { COARSE_ONLY_ENTRIES.len() } else { 0 };
        assert_eq!(req_ids.len() + def_ids.len() + expected_dead, ENTRIES.len() + p.coarse.kernels().len());
    }
}

#[test]
fn midpoint_uniform_bit_matches_compile_time_specialization() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    use layer_render::DabStyle;

    let h = Harness::new(false);
    let sim = include_str!("sim.wgsl");
    let specialized_sim = |cell_midpoint: bool| -> String {
        let lit = if cell_midpoint { "true" } else { "false" };
        let replaced = sim
            .replace("let midpoint = (dab_meta.z & MIDPOINT_FLAG) != 0u;", &format!("let midpoint = {lit};"))
            .replace("if (dab_meta.z & MIDPOINT_FLAG) == 0u { sample_pixels = textureLoad(words_in, at0, 0).x; }", &format!("if !{lit} {{ sample_pixels = textureLoad(words_in, at0, 0).x; }}"));
        assert_ne!(replaced, sim);
        replaced
    };
    let extent = [256, 256];
    let tiles = [[0, 0]];
    let brush = layer_core::default_brush(DefaultBrushPreset::WatercolorWash);
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    for pitch in [CellPitch::Fine, CellPitch::Coarse] {
        let current_p = Arc::new(Pipelines::for_pitch(&h.r.device, &h.r.queue, pitch));
        let mid_true_p = Arc::new(Pipelines::with_sim(&h.r.device, &h.r.queue, &specialized_sim(true), pitch));
        let mid_false_p = Arc::new(Pipelines::with_sim(&h.r.device, &h.r.queue, &specialized_sim(false), pitch));
        for p in [&current_p, &mid_true_p, &mid_false_p] {
            crate::compile::execute(|| for kernel in p.kernels() { let _ = kernel.compile(); });
        }
        for (expect_mid, radius_px, sweep_cells) in [(true, 36.0f32, [0.5f32, 0.25]), (false, 8.0f32, [4.0f32, 1.0])] {
            let mut first = crate::tests::test_dab([128.0, 128.0], [0.2, 0.35, 0.8, 1.0], 0.9);
            first.radii = [radius_px, radius_px];
            first.contact = [0.9, 0.0, 1.0, 0.0];
            first.previous_contact = [1.0 / 120.0, 0.9, 0.0, 0.0];
            let (mut rec, init, tip) = super::wet::StrokeRecord::open(&first, &style, pitch);
            let (mut dab, _) = rec.advance(&first, &style).unwrap();
            dab.sweep = sweep_cells;
            dab.exposure = 0.4;
            dab.release_exposure = 0.4;
            assert_eq!(dab.uses_cell_midpoint(), expect_mid, "{pitch:?} radius={radius_px}");

            let mut cur = h.layer_with(current_p.clone(), &tiles, extent);
            let mut ref_l = h.layer_with(if expect_mid { mid_true_p.clone() } else { mid_false_p.clone() }, &tiles, extent);
            h.run_with_uploads(|enc, u| {
                cur.open_brush(enc, u, 0, &init, tip).unwrap();
                ref_l.open_brush(enc, u, 0, &init, tip).unwrap();
                cur.inject_stroke(enc, u, 0, std::slice::from_ref(&dab), true, true).unwrap();
                ref_l.inject_stroke(enc, u, 0, std::slice::from_ref(&dab), true, true).unwrap();
            });
            assert_all_eight_outputs_match(&h, &cur, &ref_l, &tiles, 0, &format!("midpoint={expect_mid} {pitch:?}"));
        }
    }
}

#[test]
fn small_stroke_before_ribbon_is_ready_matches_ordered() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    use layer_render::DabStyle;

    let h = Harness::new(false);
    let pitch = CellPitch::Fine;
    let unready_p = Arc::new(Pipelines::for_pitch(&h.r.device, &h.r.queue, pitch));
    crate::compile::execute(|| for kernel in unready_p.required_kernels() { let _ = kernel.compile(); });
    assert!(!unready_p.ribbon_ready(), "ribbon must stay unready after required-only compilation");

    let ready_p = Arc::new(Pipelines::for_pitch(&h.r.device, &h.r.queue, pitch));
    crate::compile::execute(|| for kernel in ready_p.kernels() { let _ = kernel.compile(); });
    assert!(ready_p.ribbon_ready());

    let extent = [256, 256];
    let tiles = [[0, 0]];
    let mut unready = h.layer_with(unready_p.clone(), &tiles, extent);
    let mut ready = h.layer_with(ready_p, &tiles, extent);

    let mut brush = layer_core::default_brush(DefaultBrushPreset::WatercolorDetail);
    brush.diameter = 20.0;
    brush.transport.as_mut().unwrap().water_load = 0.6;
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let mut first = crate::tests::test_dab([80.0, 128.0], [0.2, 0.4, 0.85, 1.0], 0.9);
    first.radii = [10.0, 10.0];
    first.contact = [0.9, 0.0, 1.0, 0.0];
    first.previous_contact = [1.0 / 120.0, 0.9, 0.0, 0.0];
    let (mut rec, init, tip) = super::wet::StrokeRecord::open(&first, &style, pitch);
    let mut dabs = Vec::new();
    for step in 0..8 {
        let mut d = first;
        d.center.x = 80.0 + step as f32 * 8.0;
        d.center.y = 128.0 + (step % 2) as f32 * 3.0;
        d.motion = [8.0, 0.0];
        if let Some((mut gd, _)) = rec.advance(&d, &style) {
            gd.speed = 0.6;
            gd.exposure = 0.25;
            gd.release_exposure = 0.25;
            dabs.push(gd);
        }
    }
    assert!(dabs.len() >= RIBBON_MIN_SPANS);

    h.run_with_uploads(|enc, u| {
        unready.open_brush(enc, u, 0, &init, tip).unwrap();
        ready.open_brush(enc, u, 0, &init, tip).unwrap();
        unready.inject_stroke(enc, u, 0, &dabs, true, true).unwrap();
        ready.inject_stroke(enc, u, 0, &dabs, true, true).unwrap();
    });
    assert!(!unready_p.ribbon_ready(), "small stroke fallback must not compile ribbon synchronously");
    assert_all_eight_outputs_match(&h, &unready, &ready, &tiles, 0, "small stroke before ribbon ready");
}

#[test]
fn branchless_unpack_and_settle_match_branching_form_bit_for_bit() {
    let h = Harness::new(true);
    let sim = include_str!("sim.wgsl");

    let shader = format!(
        "{}\n{}\n{}\n{}\n{}\n{}",
        CellPitch::Fine.shader_header(),
        include_str!("../paper_sample.wgsl"),
        include_str!("../selection_clip.wgsl"),
        include_str!("../symmetry.wgsl"),
        sim,
        r#"
fn old_pack_uf16_up(v: f32) -> u32 {
    if v <= 0.0 { return 0u; }
    let b = bitcast<u32>(v);
    let e = b >> 23u;
    if e < 97u { return 0x0400u; }
    let q = ((e - 96u) << 10u) | ((b >> 13u) & 0x3FFu);
    return min(q + select(0u, 1u, (b & 0x1FFFu) != 0u), 0xFFFFu);
}
fn old_unpack_uf16(u: u32) -> f32 {
    if u == 0u { return 0.0; }
    return bitcast<f32>((((u >> 10u) + 96u) << 23u) | ((u & 0x3FFu) << 13u));
}
fn old_pack_uf11_up(v: f32) -> u32 {
    if v <= 0.0 { return 0u; }
    let b = bitcast<u32>(v);
    let e = b >> 23u;
    if e < 108u { return 64u; }
    let q = ((e - 107u) << 6u) | ((b >> 17u) & 63u);
    return min(q + select(0u, 1u, (b & 0x1FFFFu) != 0u), 0x7FFu);
}
fn old_unpack_uf11(u: u32) -> f32 {
    if u == 0u { return 0.0; }
    return bitcast<f32>((((u >> 6u) + 107u) << 23u) | ((u & 63u) << 17u));
}
@group(0) @binding(98) var<storage, read> f32_cases: array<u32>;
@group(0) @binding(99) var<storage, read_write> mismatches: array<atomic<u32>, 4>;
@compute @workgroup_size(64)
fn check_unpack(@builtin(global_invocation_id) id: vec3<u32>) {
    let u = id.x;
    if u < 65536u {
        if bitcast<u32>(unpack_uf16(u)) != bitcast<u32>(old_unpack_uf16(u)) {
            atomicAdd(&mismatches[0], 1u);
        }
    }
    if u < 2048u {
        if bitcast<u32>(unpack_uf11(u)) != bitcast<u32>(old_unpack_uf11(u)) {
            atomicAdd(&mismatches[1], 1u);
        }
    }
    if u < arrayLength(&f32_cases) {
        let v = bitcast<f32>(f32_cases[u]);
        if pack_uf16_up(v) != old_pack_uf16_up(v) {
            atomicAdd(&mismatches[2], 1u);
        }
        if pack_uf11_up(v) != old_pack_uf11_up(v) {
            atomicAdd(&mismatches[3], 1u);
        }
    }
}"#,
    );
    let f32_cases: Vec<u32> = vec![
        0x0000_0000, 0x8000_0000, 0xBF80_0000, 0x8000_0001,
        0x0000_0001, 0x0000_00FF, 0x0040_0000, 0x007F_FFFF,
        0x0080_0000, (96u32 << 23), (96u32 << 23) | 0x007F_FFFF,
        (97u32 << 23), (97u32 << 23) | 1, (97u32 << 23) | 0x1FFF, (97u32 << 23) | 0x2000,
        (107u32 << 23) | 0x007F_FFFF, (108u32 << 23), (108u32 << 23) | 1,
        (108u32 << 23) | 0x1FFFF, (108u32 << 23) | 0x20000,
        0.0001f32.to_bits(), 0.5f32.to_bits(), 1.0f32.to_bits(), 2.5f32.to_bits(),
        (159u32 << 23) | 0x007F_FFFF, (160u32 << 23), 1e20f32.to_bits(),
        f32::INFINITY.to_bits(), f32::NEG_INFINITY.to_bits(), f32::NAN.to_bits(),
    ];
    let module = h.r.device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None, source: wgpu::ShaderSource::Wgsl(shader.into()),
    });
    let pipeline = h.r.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None, layout: None, module: &module, entry_point: Some("check_unpack"),
        compilation_options: Default::default(), cache: None,
    });
    let cases_buf = h.r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None, usage: wgpu::BufferUsages::STORAGE,
        contents: &f32_cases.iter().flat_map(|w| w.to_le_bytes()).collect::<Vec<_>>(),
    });
    let out_buf = h.r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        contents: &[0u8; 16],
    });
    let read_buf = h.r.device.create_buffer(&wgpu::BufferDescriptor {
        label: None, size: 16, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false,
    });
    let bind = h.r.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None, layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry { binding: 98, resource: cases_buf.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 99, resource: out_buf.as_entire_binding() },
        ],
    });
    let mut encoder = h.r.device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bind, &[]);
        pass.dispatch_workgroups(65536 / 64, 1, 1);
    }
    encoder.copy_buffer_to_buffer(&out_buf, 0, &read_buf, 0, 16);
    h.r.queue.submit([encoder.finish()]);
    let raw = h.mapped(&read_buf);
    let counts: [u32; 4] = std::array::from_fn(|i| u32::from_le_bytes(raw[i * 4..i * 4 + 4].try_into().unwrap()));
    assert_eq!(counts, [0, 0, 0, 0], "branchless pack/unpack mismatches [uf16, uf11, p16u, p11u]: {counts:?}");

    let old_pack = r#"fn pack_uf16_up(v: f32) -> u32 {
    if v <= 0.0 { return 0u; }
    let b = bitcast<u32>(v);
    let e = b >> 23u;
    if e < 97u { return 0x0400u; }
    let q = ((e - 96u) << 10u) | ((b >> 13u) & 0x3FFu);
    return min(q + select(0u, 1u, (b & 0x1FFFu) != 0u), 0xFFFFu);
}
fn unpack_uf16(u: u32) -> f32 {
    if u == 0u { return 0.0; }
    return bitcast<f32>((((u >> 10u) + 96u) << 23u) | ((u & 0x3FFu) << 13u));
}
fn pack_uf16x2(a: f32, b: f32) -> u32 { return pack_uf16(a) | (pack_uf16(b) << 16u); }
fn unpack_uf16x2(u: u32) -> vec2<f32> { return vec2<f32>(unpack_uf16(u & 0xFFFFu), unpack_uf16(u >> 16u)); }

fn pack_uf11_up(v: f32) -> u32 {
    if v <= 0.0 { return 0u; }
    let b = bitcast<u32>(v);
    let e = b >> 23u;
    if e < 108u { return 64u; }
    let q = ((e - 107u) << 6u) | ((b >> 17u) & 63u);
    return min(q + select(0u, 1u, (b & 0x1FFFFu) != 0u), 0x7FFu);
}
fn unpack_uf11(u: u32) -> f32 {
    if u == 0u { return 0.0; }
    return bitcast<f32>((((u >> 6u) + 107u) << 23u) | ((u & 63u) << 17u));
}"#;
    let old_faces = r#"    let og = (word >> LINK_OPEN_SHIFT) & (word >> LINK_GATE_SHIFT) & 15u;
    var in_e = vec3<f32>(0.0);
    if (og & 1u) != 0u && (local.x < SLOT - 1 || (slots[index].axis.x != MISSING && !tile_is_dry_culled_ro(slots[index].axis.x))) {
        let fa_e = textureLoad(flux_a_in, at + vec2<i32>(1, 0), 0);
        in_e = vec3<f32>(unpack_uf16(fa_e.y >> 16u), unpack_uf16x2(fa_e.z));
    }
    var in_s = vec3<f32>(0.0);
    if (og & 2u) != 0u && (local.y < SLOT - 1 || (slots[index].axis.y != MISSING && !tile_is_dry_culled_ro(slots[index].axis.y))) {
        let fb_s = textureLoad(flux_b_in, at + vec2<i32>(0, 1), 0);
        in_s = vec3<f32>(unpack_uf16(fb_s.y >> 16u), unpack_uf16x2(fb_s.z));
    }
    var in_w = vec3<f32>(0.0);
    if (og & 4u) != 0u && (local.x > 0 || (slots[index].axis.z != MISSING && !tile_is_dry_culled_ro(slots[index].axis.z))) {
        let fa_w = textureLoad(flux_a_in, at + vec2<i32>(-1, 0), 0);
        in_w = vec3<f32>(unpack_uf16x2(fa_w.x), unpack_uf16(fa_w.y & 0xFFFFu));
    }
    var in_n = vec3<f32>(0.0);
    if (og & 8u) != 0u && (local.y > 0 || (slots[index].axis.w != MISSING && !tile_is_dry_culled_ro(slots[index].axis.w))) {
        let fb_n = textureLoad(flux_b_in, at + vec2<i32>(0, -1), 0);
        in_n = vec3<f32>(unpack_uf16x2(fb_n.x), unpack_uf16(fb_n.y & 0xFFFFu));
    }
    let w2 = bitcast<f32>(fb_me.w);
    let pigment = max((c0.yzw - (out_e + out_w + out_s + out_n)) + (in_w + in_e + in_n + in_s), vec3<f32>(0.0));"#;
    let pack_start = sim.find("fn pack_uf16_up(").expect("sim.wgsl must define pack_uf16_up");
    let pack_end = sim[pack_start..].find("\n\nfn pin_from_link(").expect("sim.wgsl must define pin_from_link") + pack_start;
    let faces_start = sim.find("    let remain = c0.yzw - (out_e + out_w + out_s + out_n);").expect("sim.wgsl must define settle remain");
    let faces_end = sim[faces_start..].find("\n    let film2 = max(w2 - cap, 0.0);").expect("sim.wgsl must define settle film2") + faces_start;
    let old_sim = format!("{}{old_pack}{}{old_faces}{}", &sim[..pack_start], &sim[pack_end..faces_start], &sim[faces_end..]);
    assert_ne!(old_sim, sim);

    let extent = [768, 512];
    let tiles = [[0, 0], [1, 0], [0, 1], [1, 1], [2, 0]];
    for pitch in [CellPitch::Fine, CellPitch::Coarse] {
        let current_p = Arc::new(Pipelines::for_pitch(&h.r.device, &h.r.queue, pitch));
        let old_p = Arc::new(Pipelines::with_sim(&h.r.device, &h.r.queue, &old_sim, pitch));
        for p in [&current_p, &old_p] {
            crate::compile::execute(|| for kernel in p.kernels() { let _ = kernel.compile(); });
        }
        let scale = pitch.scale();
        let slot = pitch.slot_cells();
        let selection = make_selection_buffer(&h, extent, |gx, gy| {
            let cx = gx / scale;
            let cy = gy / scale;
            !(cx == slot - 1 && cy < slot / 2)
        });
        let run_settle = |pipelines: Arc<Pipelines>| {
            let mut layer = h.layer_with(pipelines, &tiles, extent);
            layer.select(Some(&selection));
            for &tile in &tiles {
                h.set_tile(&layer, tile, |[x, y]| {
                    if tile == [2, 0] {
                        return Cell { state: [0.0; 4], pops: [0.0; 4], deposit: [0.0; 4], word: u32::MAX };
                    }
                    let w = if ((x + y) % 5) == 0 { 0.0 } else if ((x * 3 + y) % 7) == 0 { 0.04 } else { 1.4 };
                    let r = if w > 0.0 { (((x * 7 + y * 5) % 13) as f32) / 12.0 } else { 0.0 };
                    let g = if w > 0.0 { (((x * 3 + y * 11) % 11) as f32) / 10.0 } else { 0.0 };
                    let b = if w > 0.0 { (((x + y * 2) % 9) as f32) / 8.0 } else { 0.0 };
                    Cell { state: [w, r, g, b], pops: [w / 6.0; 4], deposit: [0.1 * r, 0.1 * g, 0.1 * b, w], word: u32::MAX }
                });
            }
            let before = h.tile_field(&layer, 0, [0, 0]);
            h.steps(&mut layer, 0..12, Look { drying: 1.0, rewet_lift: 0.4, pin: 0.7 });
            assert_ne!(h.tile_field(&layer, 0, [0, 0]), before, "{pitch:?}: settle must advance state");
            tiles.iter().map(|&t| (0..4).map(|f| h.tile_field(&layer, f, t)).collect::<Vec<_>>()).collect::<Vec<_>>()
        };
        let cur_fields = run_settle(current_p);
        let old_fields = run_settle(old_p);
        assert_eq!(cur_fields, old_fields, "{pitch:?}: branchless settle diverged from branching settle");
    }
}

#[test]
fn wet_brush_contact_relifts_deposited_pigment_without_dark_seams_for_clear_water_and_glaze() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    use layer_render::DabStyle;

    let h = Harness::new(true);
    let extent = [256, 256];
    let blue = 1.4f32;
    let seed = |[x, y]: [u32; 2]| {
        if !(12..52).contains(&x) || !(16..48).contains(&y) {
            return Cell { state: [0.0; 4], pops: [0.0; 4], deposit: [0.0; 4], word: 0 };
        }
        if (28..36).contains(&y) {
            Cell { state: [0.02, 0.0, 0.0, 0.0], pops: [0.0; 4], deposit: [blue, 0.4, 0.05, 1.4], word: u32::MAX }
        } else {
            Cell { state: [0.08, blue, 0.4, 0.05], pops: [0.08 / 6.0; 4], deposit: [0.0, 0.0, 0.0, 1.4], word: u32::MAX }
        }
    };

    for (preset, color) in [
        (DefaultBrushPreset::ClearWater, [1.0, 1.0, 1.0, 0.0]),
        (DefaultBrushPreset::WatercolorGlaze, [0.95, 0.25, 0.10, 1.0]),
    ] {
        let mut brush = layer_core::default_brush(preset);
        brush.color_rgba_linear = color;
        let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
        let mut d0 = crate::tests::test_dab([128.0, 80.0], color, 0.54);
        d0.radii = [32.0, 32.0];
        d0.contact = [0.9, 0.0, 0.0, 0.0];
        d0.previous_contact = [1.0 / 240.0, 0.9, 0.0, 0.0];
        let (mut rec, init, tip) = super::wet::StrokeRecord::open(&d0, &style, CellPitch::Fine);
        let mut dabs = Vec::new();
        for i in 0..48 {
            let mut d = d0;
            d.center.y = 80.0 + i as f32 * 2.0;
            d.motion = [0.0, 2.0];
            if let Some((gd, _)) = rec.advance(&d, &style) {
                dabs.push(gd);
            }
        }
        let run = |chunk_size: usize| {
            let mut layer = h.layer_in(&[[0, 0]], extent);
            h.set_tile(&layer, [0, 0], seed);
            h.run_with_uploads(|encoder, uploads| {
                layer.open_brush(encoder, uploads, 0, &init, tip).unwrap();
                for chunk in dabs.chunks(chunk_size) {
                    layer.inject_stroke(encoder, uploads, 0, chunk, true, true).unwrap();
                }
                layer.settle_brushes(encoder, 1).unwrap();
            });
            (h.tile_rgba(&layer, 0, [0, 0]), h.tile_rgba(&layer, 2, [0, 0]))
        };
        let (st_rib, dp_rib) = run(16);
        let (st_ord, dp_ord) = run(1);
        assert_eq!(st_rib, st_ord, "{preset:?}: ribbon state must match ordered");
        assert_eq!(dp_rib, dp_ord, "{preset:?}: ribbon deposit must match ordered");
        let col_tot = |y: usize| st_rib[y * 64 + 32][1] + dp_rib[y * 64 + 32][0];
        let dry_peak = (28..36).map(col_tot).fold(0.0f32, f32::max);
        let wet_mean = ((22..28).chain(36..42)).map(col_tot).sum::<f32>() / 12.0;
        if preset == DefaultBrushPreset::ClearWater {
            assert!(
                dry_peak < blue - 0.15,
                "{preset:?}: dry-locked band failed to lift (dry_peak={dry_peak:.3}, wet_mean={wet_mean:.3})"
            );
        }
        assert!(
            dry_peak < blue && (dry_peak - wet_mean).abs() < 0.20,
            "{preset:?}: dark seam across SETTLE boundary (dry_peak={dry_peak:.3}, wet_mean={wet_mean:.3})"
        );
    }
}

#[test]
fn ordered_indirect_charges_save_workgroups_on_sparse_strokes_and_match() {
    use crate::submission::wash_observer;
    use layer_core::{DefaultBrushPreset, StrokeTool};
    use layer_render::DabStyle;
    let h = Harness::new(true);
    let extent = [1024, 1024];
    let tiles: Vec<[u32; 2]> = (0..4).flat_map(|y| (0..4).map(move |x| [x, y])).collect();
    let brush = layer_core::default_brush(DefaultBrushPreset::InkWash);
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let mut first = crate::tests::test_dab([254.0, 254.0], [0.1, 0.2, 0.6, 1.0], 0.54);
    first.radii = [48.0, 48.0];
    first.contact = [0.75, 0.0, 0.0, 0.0];
    first.previous_contact = [1.0 / 240.0, 0.75, 0.0, 0.0];
    let (mut rec, init, tip) = super::wet::StrokeRecord::open(&first, &style, CellPitch::Fine);
    let mut dabs = Vec::new();
    for i in 0..4 {
        let mut d = first;
        d.center = layer_core::Point { x: 254.0 + i as f32 * 4.0, y: 254.0 + i as f32 * 3.0 };
        d.motion = if i == 0 { [0.0, 0.0] } else { [4.0, 3.0] };
        if let Some((gd, _)) = rec.advance(&d, &style) {
            dabs.push(gd);
        }
    }
    let moving = dabs[1];
    let mut layer = h.layer_in(&tiles, extent);
    h.run_with_uploads(|enc, uploads| {
        layer.open_brush(enc, uploads, 0, &init, tip).unwrap();
    });
    let margin = 18.0;
    let support = layer.touched(std::slice::from_ref(&moving), margin);
    let count = support.len() as u32;
    assert!(count >= 4, "seam dab must touch at least 4 tiles, got {count}");
    let old_indirect_groups = u64::from(11 * INJECT_GROUPS_PER_TILE as u32 * count);
    wash_observer::start();
    h.run_with_uploads(|enc, uploads| {
        layer.inject_stroke(enc, uploads, 0, &[moving], true, true).unwrap();
    });
    let work = wash_observer::finish();
    let charged_groups: u64 = work.iter().map(|c| c[0]).sum();
    let charged_visits: u64 = work.iter().map(|c| c[1]).sum();
    let charged_dispatches: u64 = work.iter().map(|c| c[3]).sum();
    assert_eq!(charged_dispatches, 18, "ordered moving dab must still emit 18 dispatches");
    assert!(
        charged_groups < old_indirect_groups,
        "sparse 96 px seam dab must strictly save indirect workgroup charges: charged={charged_groups} vs old_indirect={old_indirect_groups}"
    );
    let bounds = layer.indirect_bounds(&moving, &support, true).expect("finite dab bounds");
    let expected_groups = u64::from(
        5 + 2 * bounds.chunks[0].contact
            + 4 * bounds.chunks[0].suction
            + 2 * bounds.total_ridge
            + 3 * bounds.total_contact
            + count
            + 1,
    );
    assert_eq!(charged_groups, expected_groups, "charged groups must match direct + bounded indirect + full ShearSumTiles");
    let expected_visits = expected_groups - 1 + CONTACT_TILES as u64 - 1 + layer.tiles.len().div_ceil(64) as u64;
    assert_eq!(charged_visits, expected_visits, "direct SelectDabGroups and ShearScales visit rules must stay unchanged");

    let mut fallback = h.layer_in(&tiles, extent);
    h.run_with_uploads(|enc, uploads| {
        fallback.open_brush(enc, uploads, 0, &init, tip).unwrap();
        fallback.prepare(enc, uploads).unwrap();
        fallback.write_dab_packet(enc, uploads, &[moving], &support).unwrap();
        fallback.write_inject_list(enc, uploads, &support).unwrap();
        let ridge_cap = 0.15 * (moving.exposure / 4.0).clamp(0.0, 1.0);
        let flags = 3u32 | 4u32 | 8u32 | (count << 4) | (u32::from(moving.uses_cell_midpoint()) << 31);
        let (base_off, _) = fallback.reserve_contact_meta(enc, 2);
        uploads.write_mapped(enc.prologue(), &fallback.contact_meta, base_off, 2 * CONTACT_META_STRIDE, |mapped| {
            WetLayer::write_select_slot(mapped, 0, [0, ridge_cap.to_bits(), flags, 0], &moving);
            WetLayer::write_meta_slot(mapped, 1, [0, count, 0, 0]);
        }).unwrap();
        let m_off = base_off as u32;
        let s_off = (base_off + CONTACT_META_STRIDE) as u32;
        enc.wash_dabs = 1;
        fallback.run_dab_contact(enc, DabContact {
            run_ridge: true,
            run_shear: true,
            meta_offset: m_off,
            mid_offset: None,
            last_offset: None,
            bounds: None,
        });
        fallback.displace_ridge_with(enc, m_off, None, None).unwrap();
        fallback.displace_hair_single(enc, count, s_off, None);
    });
    assert_all_eight_outputs_match(&h, &layer, &fallback, &tiles, 0, "3A bounded vs full-tile fallback");
}

#[test]
fn ordered_indirect_bounds_cover_every_gpu_launched_dimension() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    use layer_render::DabStyle;
    let h = Harness::new(true);
    let read_u32s = |buf: &wgpu::Buffer, offset: u64, words: usize| -> Vec<u32> {
        let bytes = (words * 4) as u64;
        let rb = h.r.device.create_buffer(&wgpu::BufferDescriptor {
            label: None, size: bytes, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false,
        });
        h.run(|enc| enc.copy_buffer_to_buffer(buf, offset, &rb, 0, bytes));
        h.mapped(&rb).as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b)).collect()
    };
    let check_case = |label: &str, pitch: CellPitch, extent: [u32; 2], tiles: &[[u32; 2]], diameter: f32,
                      centre_px: [f32; 2], motion_px: [f32; 2], water_load: f32, prewet_all: bool, ridge_film: bool| {
        let mut brush = layer_core::default_brush(DefaultBrushPreset::InkWash);
        brush.diameter = diameter;
        if let Some(t) = &mut brush.transport {
            t.water_load = water_load;
        }
        let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
        let mut first = crate::tests::test_dab(centre_px, [0.1, 0.2, 0.6, 1.0], 0.54);
        first.radii = [diameter * 0.5, diameter * 0.5];
        first.contact = [0.85, 0.0, 0.0, 0.0];
        first.previous_contact = [1.0 / 240.0, 0.85, 0.0, 0.0];
        let (mut rec, init, tip) = super::wet::StrokeRecord::open(&first, &style, pitch);
        let _ = rec.advance(&first, &style);
        let mut second = first;
        second.center = layer_core::Point { x: centre_px[0] + motion_px[0], y: centre_px[1] + motion_px[1] };
        second.motion = motion_px;
        let (dab, _) = rec.advance(&second, &style).expect("moving dab");
        let mut layer = h.layer_at_pitch(pitch, tiles, extent);
        let side = pitch.slot_cells();
        if prewet_all {
            let cell = if ridge_film {
                Cell { state: [0.85, 0.3, 0.2, 0.1], pops: [0.85 / 6.0; 4], deposit: [0.1, 0.05, 0.05, 1.6], word: u32::MAX }
            } else {
                Cell { state: [1.5, 0.3, 0.2, 0.1], pops: [1.5 / 6.0; 4], deposit: [0.0, 0.0, 0.0, 1.5], word: u32::MAX }
            };
            for &t in tiles {
                h.set_tile(&layer, t, |_| cell);
            }
            h.run_with_uploads(|enc, uploads| {
                layer.step_lattice(enc, uploads, Tick { grow: false }).unwrap();
            });
        }
        h.run_with_uploads(|enc, uploads| {
            layer.open_brush(enc, uploads, 0, &init, tip).unwrap();
            layer.inject_stroke(enc, uploads, 0, &[dab], true, true).unwrap();
        });
        let margin = 18.0 / pitch.scale_f32();
        let support = layer.touched(std::slice::from_ref(&dab), margin);
        let bounds = layer.indirect_bounds(&dab, &support, true).expect("bounds");
        let chunks = layer.inject_list.counts.len();
        assert_eq!(bounds.chunks.len(), chunks, "{label}: chunk count");
        let mut total_contact_gpu = 0u32;
        let mut total_body_gpu = 0u32;
        let mut total_demand_gpu = 0u32;
        let mut total_fields_gpu = 0u32;
        for chunk in 0..chunks {
            let b = bounds.chunks[chunk];
            assert!(b.contact >= 1 && b.suction >= 1 && b.ridge >= 1, "{label} chunk {chunk}: positive minimum");
            let read_dim = |list: u64| read_u32s(&layer.contact_groups[chunk], list * CONTACT_LIST_STRIDE + DISPATCH_BYTES as u64, 3)[2];
            let c_gpu = read_dim(LIST_CONTACT);
            let b_gpu = read_dim(LIST_BODY);
            let d_gpu = read_dim(LIST_DEMAND);
            let f_gpu = read_dim(LIST_FIELDS);
            assert!(f_gpu <= b.contact, "{label} chunk {chunk}: fields {f_gpu} > bound {}", b.contact);
            assert!(b_gpu <= b.contact, "{label} chunk {chunk}: body {b_gpu} > bound {}", b.contact);
            assert!(d_gpu <= b.suction, "{label} chunk {chunk}: demand {d_gpu} > bound {}", b.suction);
            assert!(c_gpu <= b.suction, "{label} chunk {chunk}: contact {c_gpu} > bound {}", b.suction);
            total_contact_gpu += c_gpu;
            total_body_gpu += b_gpu;
            total_demand_gpu += d_gpu;
            total_fields_gpu += f_gpu;
        }
        let total_touched: u32 = layer.inject_list.counts.iter().sum();
        let shear_dim = read_u32s(&layer.disp_state, DISP_SHEAR_LIST * CONTACT_LIST_STRIDE + DISPATCH_BYTES as u64, 3)[2];
        let ridge_dim = read_u32s(&layer.disp_state, DISP_RIDGE_LIST * CONTACT_LIST_STRIDE + DISPATCH_BYTES as u64, 3)[2];
        let sum_dim = read_u32s(&layer.disp_state, DISP_SHEAR_SUM_OFFSET, 3)[2];
        let scales_dim = read_u32s(&layer.disp_state, DISP_SHEAR_SCALES_OFFSET, 3)[2];
        assert!(scales_dim <= 1, "{label}: scales_dim {scales_dim} > 1");
        if chunks == 1 {
            assert!(sum_dim <= total_touched, "{label}: sum_dim {sum_dim} > total_touched {total_touched}");
        }
        if layer.span_wide_disp(total_touched) {
            assert!(shear_dim <= bounds.total_contact, "{label}: span-wide shear {shear_dim} > {}", bounds.total_contact);
            assert!(ridge_dim <= bounds.total_ridge, "{label}: span-wide ridge {ridge_dim} > {}", bounds.total_ridge);
        } else {
            let mask_words = read_u32s(&layer.disp_state, DISP_LISTS_BYTES, layer.atlas.capacity() as usize * 6);
            for (chunk, chunk_slots) in support.chunks(CONTACT_TILES).enumerate() {
                let mut ch_shear = 0u32;
                let mut ch_ridge = 0u32;
                for &slot in chunk_slots {
                    let base = slot as usize * 6;
                    ch_shear += mask_words[base].count_ones() + mask_words[base + 1].count_ones();
                    ch_ridge += mask_words[base + 4].count_ones() + mask_words[base + 5].count_ones();
                }
                assert!(ch_shear <= bounds.chunks[chunk].contact, "{label} chunk {chunk}: shear {ch_shear} > {}", bounds.chunks[chunk].contact);
                assert!(ch_ridge <= bounds.chunks[chunk].ridge, "{label} chunk {chunk}: ridge {ch_ridge} > {}", bounds.chunks[chunk].ridge);
            }
        }
        let max_full = (side / 8) * (side / 8) * total_touched;
        (total_contact_gpu, total_body_gpu, total_demand_gpu, total_fields_gpu, ridge_dim, shear_dim, bounds, max_full)
    };

    let t2x2: Vec<[u32; 2]> = (0..2).flat_map(|y| (0..2).map(move |x| [x, y])).collect();
    let t4x4: Vec<[u32; 2]> = (0..4).flat_map(|y| (0..4).map(move |x| [x, y])).collect();
    let t9x9: Vec<[u32; 2]> = (0..9).flat_map(|y| (0..9).map(move |x| [x, y])).collect();

    for pitch in [CellPitch::Fine, CellPitch::Coarse] {
        let (_, _, _, _, ridge_dim, shear_dim, b_seam, max_full) = check_case(
            "seam-ridge-shear", pitch, [1024, 1024], &t4x4, 96.0, [255.0, 255.0], [10.0, 6.0], 0.85, true, true,
        );
        assert!(ridge_dim > 0 && shear_dim > 0, "{pitch:?}: seam case must exercise active ridge ({ridge_dim}) and shear ({shear_dim})");
        assert!(b_seam.chunks[0].contact < max_full, "{pitch:?}: sparse seam must save over full tiles");

        let (c_wet, b_wet, d_wet, _, _, _, _, _) = check_case(
            "wet-suction-halo", pitch, [1024, 1024], &t4x4, 96.0, [512.0, 512.0], [6.0, 4.0], 0.35, true, false,
        );
        assert!(c_wet > b_wet && d_wet > b_wet, "{pitch:?}: low-load wet halo must activate suction ({c_wet}/{d_wet} > {b_wet})");

        let _ = check_case(
            "sparse-dry-halo", pitch, [1024, 1024], &t4x4, 96.0, [512.0, 512.0], [6.0, 4.0], 0.35, false, false,
        );

        let _ = check_case(
            "clipped-edge", pitch, [300, 300], &t2x2, 96.0, [292.0, 290.0], [5.0, 5.0], 0.35, true, true,
        );

        let (_, _, _, _, _, _, b_many, _) = check_case(
            "over-64-tiles", pitch, [2304, 2304], &t9x9, 800.0, [1152.0, 1152.0], [16.0, 12.0], 0.35, true, true,
        );
        assert!(b_many.chunks.len() >= 2, "{pitch:?}: >64 tiles must span multiple chunks (got {})", b_many.chunks.len());
    }

    let mut layer = h.layer_in(&t2x2, [512, 512]);
    let brush = layer_core::default_brush(DefaultBrushPreset::InkWash);
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let mut d0 = crate::tests::test_dab([128.0, 128.0], [0.1, 0.2, 0.6, 1.0], 0.54);
    d0.radii = [48.0, 48.0];
    d0.contact = [0.8, 0.0, 0.0, 0.0];
    let (mut rec, init, tip) = super::wet::StrokeRecord::open(&d0, &style, CellPitch::Fine);
    let (mut dab, _) = rec.advance(&d0, &style).unwrap();
    h.run_with_uploads(|enc, uploads| {
        layer.open_brush(enc, uploads, 0, &init, tip).unwrap();
        let slots: Vec<u32> = t2x2.iter().filter_map(|t| layer.slot(*t)).collect();
        layer.write_inject_list(enc, uploads, &slots).unwrap();
    });
    let slots: Vec<u32> = t2x2.iter().filter_map(|t| layer.slot(*t)).collect();
    let mut nan_dab = dab;
    nan_dab.centre[0] = f32::NAN;
    assert!(layer.indirect_bounds(&nan_dab, &slots, true).is_none(), "non-finite dab must fall back to None");
    let mut edge_layer = h.layer_in(&[[127, 127]], [32768, 32768]);
    let edge_slot = edge_layer.slot([127, 127]).unwrap();
    h.run_with_uploads(|enc, uploads| {
        edge_layer.write_inject_list(enc, uploads, &[edge_slot]).unwrap();
    });
    let mut edge_dab = dab;
    edge_dab.centre = [-60_261.91, -64_635.902];
    edge_dab.sweep = [0.0, 0.0];
    edge_dab.exchange_rate = 1.0;
    edge_dab.contact_reach_cells = 47_590.0;
    edge_dab.reach_cells = 99_937.78;
    let edge_bounds = edge_layer.indirect_bounds(&edge_dab, &[edge_slot], false);
    assert!(
        edge_bounds.as_ref().is_none_or(|b| b.chunks[0].suction == 64),
        "far-range WGSL rounding counterexample must fall back or cover all 64 blocks, got {edge_bounds:?}"
    );
    let mut far_dab = dab;
    far_dab.centre[0] = 32_768.0;
    assert!(layer.indirect_bounds(&far_dab, &slots, false).is_some(), "32768 cells stays within range");
    far_dab.centre[0] = 32_769.0;
    assert!(layer.indirect_bounds(&far_dab, &slots, false).is_none(), "out-of-range coordinates must fall back to None");
    let with_ridge = layer.indirect_bounds(&dab, &slots, true).expect("ridge bounds");
    let without_ridge = layer.indirect_bounds(&dab, &slots, false).expect("non-ridge bounds");
    assert_eq!(with_ridge.chunks[0].contact, without_ridge.chunks[0].contact);
    assert_eq!(with_ridge.chunks[0].suction, without_ridge.chunks[0].suction);
    dab.exchange_rate = 0.0;
    let zero_b = layer.indirect_bounds(&dab, &slots, true).expect("zero exchange bounds");
    assert_eq!((zero_b.chunks[0].contact, zero_b.chunks[0].suction, zero_b.chunks[0].ridge, zero_b.total_contact, zero_b.total_ridge), (1, 1, 1, 1, 1));
}

#[test]
fn live_wash_strength_zero_water_and_pigment_load_across_wet_paint() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    use layer_render::{DabLive, DabStyle};

    let h = Harness::new(true);
    let tiles = [[0, 0], [1, 0]];
    let mut layer = h.layer_in(&tiles, [512, 256]);
    let mut brush = layer_core::default_brush(DefaultBrushPreset::WatercolorWash);
    brush.diameter = 48.0;
    brush.wet_mix.amount_of_paint = 0.5;
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);

    let make = |x: f32, color: [f32; 4], strength: f32| {
        let mut d = crate::tests::test_dab([x, 128.0], color, brush.flow);
        d.radii = [24.0, 24.0];
        d.contact = [1.0, 0.0, 0.0, 0.0];
        d.previous_contact = [1.0 / 240.0, 1.0, 0.0, 0.0];
        d.live = DabLive { strength, ..Default::default() };
        d
    };
    let d_zero = make(64.0, [0.95, 0.04, 0.04, 1.0], 0.0);
    let d_half = make(192.0, [0.04, 0.04, 0.95, 1.0], 0.5);
    let d_full = make(384.0, [0.04, 0.04, 0.95, 1.0], 1.0);
    let (mut rec, init, tip) = super::wet::StrokeRecord::open(&d_zero, &style, CellPitch::Fine);
    let g_zero = rec.advance(&d_zero, &style).unwrap().0;
    let g_half = rec.advance(&d_half, &style).unwrap().0;
    let g_full = rec.advance(&d_full, &style).unwrap().0;
    assert_eq!(g_zero.absorbance, [0.0; 3], "zero live strength must deposit zero pigment");
    assert!(g_zero.exchange_rate > 0.0, "zero live strength must keep positive water exchange");
    assert!((g_full.absorbance[0] - 2.0 * g_half.absorbance[0]).abs() < 1e-4, "live strength 1.0 must double load of 0.5");

    h.run_with_uploads(|encoder, uploads| {
        layer.open_brush(encoder, uploads, 0, &init, tip).unwrap();
        layer.inject_stroke(encoder, uploads, 0, &[g_zero], false, false).unwrap();
        layer.inject_stroke(encoder, uploads, 0, &[g_half], false, false).unwrap();
        layer.inject_stroke(encoder, uploads, 0, &[g_full], false, false).unwrap();
    });
    let st0 = h.tile_rgba(&layer, 0, [0, 0]);
    let st1 = h.tile_rgba(&layer, 0, [1, 0]);
    let zero_cell = st0[32 * 64 + 16];
    let half_cell = st0[32 * 64 + 48];
    let full_cell = st1[32 * 64 + 32];
    assert!(zero_cell[0] > 0.05, "zero live strength must still exchange water onto paper: {zero_cell:?}");
    assert!(zero_cell[1] < 1e-5 && zero_cell[2] < 1e-5 && zero_cell[3] < 1e-5, "zero live strength must deposit no pigment: {zero_cell:?}");
    assert!(full_cell[1] > half_cell[1] * 1.5, "live strength 1.0 must deposit more blue pigment than 0.5: half={half_cell:?} full={full_cell:?}");

    let mut wet_layer = h.layer_in(&tiles, [512, 256]);
    let d_wet_red = make(192.0, [0.95, 0.04, 0.04, 1.0], 0.8);
    let d_over_blue = make(192.0, [0.04, 0.04, 0.95, 1.0], 0.8);
    let (mut wrec, winit, wtip) = super::wet::StrokeRecord::open(&d_wet_red, &style, CellPitch::Fine);
    let g_red = wrec.advance(&d_wet_red, &style).unwrap().0;
    let g_over_blue = wrec.advance(&d_over_blue, &style).unwrap().0;
    h.run_with_uploads(|encoder, uploads| {
        wet_layer.open_brush(encoder, uploads, 0, &winit, wtip).unwrap();
        wet_layer.inject_stroke(encoder, uploads, 0, &[g_red], false, false).unwrap();
    });
    let red_before = h.tile_rgba(&wet_layer, 0, [0, 0])[32 * 64 + 48];
    assert!(red_before[3] > 3.0 * red_before[1], "wet red base must have high B absorbance: {red_before:?}");
    h.run_with_uploads(|encoder, uploads| {
        wet_layer.inject_stroke(encoder, uploads, 0, &[g_over_blue], false, false).unwrap();
    });
    let mixed = h.tile_rgba(&wet_layer, 0, [0, 0])[32 * 64 + 48];
    assert!(mixed[1] > red_before[1] * 4.0 && mixed[3] > 0.05, "blue over wet red must add R absorbance while keeping wet red: before={red_before:?} after={mixed:?}");
}

#[test]
fn live_wash_secondary_color_two_stretches_settle_and_undo() {
    use layer_core::{
        BrushCurve, BrushCombine, BrushMapping, BrushSensor, BrushTarget, DefaultBrushPreset,
        Document, SecondColorSource, StrokeInk,
    };
    use layer_engine::{CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ViewTransform, input_queue};
    use layer_render::CanvasRenderer;

    let extent = [512, 256];
    let green = [0.1, 0.85, 0.15, 1.0];
    let red = [0.95, 0.04, 0.04, 1.0];
    let blue = [0.04, 0.04, 0.95, 1.0];

    let mut brush = layer_core::default_brush(DefaultBrushPreset::WatercolorWash);
    brush.diameter = 48.0;
    brush.spacing = 0.25;
    brush.stabilization.strength = 0.0;
    brush.taper.mode = layer_core::TaperMode::Off;
    brush.wet_mix.amount_of_paint = 0.65;
    brush.color_rgba_linear = green;
    brush.color_dynamics.secondary_color_source = SecondColorSource::ColorPanel;
    brush.color_dynamics.secondary_color_rgba_linear = red;
    brush.mappings = Arc::from([BrushMapping {
        sensor: BrushSensor::Pressure,
        target: BrushTarget::SecondaryColor,
        combine: BrushCombine::Add,
        input_min: 0.0,
        input_max: 1.0,
        output_scale: 0.0,
        output_bias: 1.0,
        curve: BrushCurve::LINEAR,
        rule: None,
    }]);
    let down = StrokeInk::from_brush(&brush);

    let make_engine = || {
        let doc = Document::new(
            layer_core::PortableId::random(),
            extent[0],
            extent[1],
            layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() },
        );
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        r.set_working_layer(doc.working.occurrence);
        let mut init = crate::test_support::packet(doc.scene(), extent);
        init.composite_all = true;
        crate::test_support::submit_settled(&mut r, init);
        let style = layer_render::DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
        let damage = layer_core::Rect { min: layer_core::Point { x: 1.0, y: 1.0 }, max: layer_core::Point { x: 12.0, y: 12.0 } };
        let probe_batches = [crate::test_support::dab_batch(doc.drawing_target().unwrap(), style, damage)];
        let probe = layer_render::FramePacket { dab_batches: &probe_batches, ..crate::test_support::packet(doc.scene(), extent) };
        let ready_deadline = std::time::Instant::now() + crate::READBACK_TIMEOUT;
        while !r.raster_dependencies_ready(probe, None) {
            r.poll_startup().unwrap();
            assert!(std::time::Instant::now() < ready_deadline, "watercolor pipelines did not become ready");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let (input, consumer) = input_queue(64);
        let mut eng = CanvasEngine::new(r, doc, consumer, crate::test_support::view(extent), ViewTransform::IDENTITY).unwrap();
        eng.set_instant_feedback(InstantFeedbackConfig { enabled: false, ..Default::default() }).unwrap();
        eng.set_brush(brush.clone()).unwrap();
        (input, eng)
    };

    let (mut live_in, mut live_eng) = make_engine();
    let (mut ctrl_in, mut ctrl_eng) = make_engine();
    let mut clock = 1_000_000_000_u64;
    let step_both = |a: &mut CanvasEngine<WgpuRasterizer>, b: &mut CanvasEngine<WgpuRasterizer>, clk: &mut u64| {
        *clk += 8_333_333;
        a.render_frame_at(*clk).unwrap();
        a.backend_mut().wait_idle().unwrap();
        b.render_frame_at(*clk).unwrap();
        b.backend_mut().wait_idle().unwrap();
    };
    step_both(&mut live_eng, &mut ctrl_eng, &mut clock);
    let before = crate::scene::scale::tests::display_pixels(live_eng.backend());
    assert_eq!(before, crate::scene::scale::tests::display_pixels(ctrl_eng.backend()));

    let pts = [
        (PenPhase::Down, [64.0, 80.0], None),
        (PenPhase::Move, [144.0, 80.0], None),
        (PenPhase::Move, [256.0, 80.0], None),
        (PenPhase::Move, [320.0, 176.0], Some(StrokeInk { secondary: blue, ..down })),
        (PenPhase::Move, [400.0, 176.0], None),
        (PenPhase::Up, [432.0, 176.0], None),
    ];
    for (idx, &(phase, pos, live_change)) in pts.iter().enumerate() {
        clock += 8_333_333;
        let ev = PenEvent {
            timestamp_ns: clock,
            pressure: 1.0,
            ..crate::test_support::pen(idx as u64 + 1, phase, pos, SampleFlags::PRIMARY)
        };
        if phase == PenPhase::Down {
            live_eng.capture_queued_contact(ev);
            ctrl_eng.capture_queued_contact(ev);
        }
        live_in.push(ev).unwrap();
        ctrl_in.push(ev).unwrap();
        if let Some(ink) = live_change {
            live_eng.queue_ink_change(ev, ink);
        }
        live_eng.render_frame_at(clock).unwrap();
        live_eng.backend_mut().wait_idle().unwrap();
        ctrl_eng.render_frame_at(clock).unwrap();
        ctrl_eng.backend_mut().wait_idle().unwrap();
    }

    let sample_patch = |px: &[[f32; 4]], cx: usize, cy: usize| -> [f32; 3] {
        let mut sum = [0.0_f64; 3];
        let mut n = 0.0_f64;
        for dy in -6_isize..=6 {
            for dx in -6_isize..=6 {
                let x = (cx as isize + dx) as usize;
                let y = (cy as isize + dy) as usize;
                let p = px[y * extent[0] as usize + x];
                for c in 0..3 { sum[c] += f64::from(p[c]); }
                n += 1.0;
            }
        }
        [0, 1, 2].map(|c| (sum[c] / n) as f32)
    };
    let check_patches = |label: &str, live_px: &[[f32; 4]], ctrl_px: &[[f32; 4]]| {
        let live_start = sample_patch(live_px, 104, 80);
        let ctrl_start = sample_patch(ctrl_px, 104, 80);
        let live_end = sample_patch(live_px, 384, 176);
        let ctrl_end = sample_patch(ctrl_px, 384, 176);
        let start_diff = (0..3).map(|c| (live_start[c] - ctrl_start[c]).abs()).fold(0.0_f32, f32::max);
        assert!(start_diff < 5e-3, "{label}: start stretch must match unchanged control: live={live_start:?} ctrl={ctrl_start:?}");
        assert!(live_start[0] > live_start[2] + 0.15, "{label}: start stretch must stay red: {live_start:?}");
        assert!(live_end[2] > live_end[0] + 0.15, "{label}: new stretch must turn blue: {live_end:?}");
        assert!(ctrl_end[0] > ctrl_end[2] + 0.15, "{label}: control second stretch stays red: {ctrl_end:?}");
    };

    assert!(live_eng.is_wet() && ctrl_eng.is_wet());
    check_patches("wet-initial", &crate::scene::scale::tests::display_pixels(live_eng.backend()), &crate::scene::scale::tests::display_pixels(ctrl_eng.backend()));

    let mut checked_mid = false;
    let deadline = std::time::Instant::now() + crate::READBACK_TIMEOUT;
    for tick_idx in 1.. {
        if !live_eng.is_wet() && !live_eng.wet_refresh_pending() && !ctrl_eng.is_wet() && !ctrl_eng.wet_refresh_pending() {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "wet secondary stroke did not settle");
        step_both(&mut live_eng, &mut ctrl_eng, &mut clock);
        if tick_idx == 20 {
            check_patches("wet-mid", &crate::scene::scale::tests::display_pixels(live_eng.backend()), &crate::scene::scale::tests::display_pixels(ctrl_eng.backend()));
            checked_mid = true;
        }
    }
    assert!(checked_mid);
    check_patches("settled", &crate::scene::scale::tests::display_pixels(live_eng.backend()), &crate::scene::scale::tests::display_pixels(ctrl_eng.backend()));

    assert!(live_eng.undo().unwrap() && ctrl_eng.undo().unwrap());
    let deadline = std::time::Instant::now() + crate::READBACK_TIMEOUT;
    while live_eng.has_pending_document_edits() || ctrl_eng.has_pending_document_edits()
        || live_eng.backend().next_frame() == layer_render::FrameDemand::Work
        || ctrl_eng.backend().next_frame() == layer_render::FrameDemand::Work
    {
        assert!(std::time::Instant::now() < deadline, "undo did not settle");
        step_both(&mut live_eng, &mut ctrl_eng, &mut clock);
    }
    step_both(&mut live_eng, &mut ctrl_eng, &mut clock);
    let max_diff = |a: &[[f32; 4]], b: &[[f32; 4]]| a.iter().zip(b).flat_map(|(x, y)| (0..4).map(move |c| (x[c] - y[c]).abs())).fold(0.0_f32, f32::max);
    assert!(max_diff(&crate::scene::scale::tests::display_pixels(live_eng.backend()), &before) < 1e-4, "live Undo must restore clean paper");
    assert!(max_diff(&crate::scene::scale::tests::display_pixels(ctrl_eng.backend()), &before) < 1e-4, "control Undo must restore clean paper");
}

#[test]
fn live_wash_size_compact_tip_word_edge_scale_and_packet_cuts() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    use layer_render::{DabLive, DabStyle};

    let h = Harness::new(true);
    let make = |x: f32, r_px: f32, size_scale: f32, motion: [f32; 2], flow: f32| {
        let mut d = crate::tests::test_dab([x, 128.0], [0.04, 0.04, 0.95, 1.0], flow);
        d.radii = [r_px, r_px];
        d.motion = motion;
        d.contact = [0.6, 0.0, 0.0, 0.0];
        d.previous_contact = [1.0 / 240.0, 0.6, 0.0, 0.0];
        d.live = DabLive { size_scale, ..Default::default() };
        d
    };

    for pitch in [CellPitch::Fine, CellPitch::Coarse] {
        let cell_px = pitch.cell_pixels() as f32;
        let mut brush = layer_core::default_brush(DefaultBrushPreset::WatercolorWash);
        brush.diameter = 16.0;
        if let Some(c) = &mut brush.contact {
            c.edge_relative = 0.12;
        }
        let mut fixed = brush.clone();
        if let Some(c) = &mut fixed.contact {
            c.edge_relative = 0.0;
            c.edge_scale = 5.0;
        }
        let style_rel = DabStyle::for_brush(&brush, StrokeTool::Brush);
        let style_fix = DabStyle::for_brush(&fixed, StrokeTool::Brush);
        let d0 = make(64.0, 8.0, 1.0, [0.0, 0.0], brush.flow);
        let (_, init_rel, _) = super::wet::StrokeRecord::open(&d0, &style_rel, pitch);
        let (_, init_fix, _) = super::wet::StrokeRecord::open(&d0, &style_fix, pitch);
        assert_eq!(init_rel.bytes(), init_fix.bytes(), "{pitch:?}: 12% at 16px matches fixed 5px opening brush bytes");

        let mut wide_down = brush.clone();
        wide_down.diameter = 128.0;
        let wide_style = DabStyle::for_brush(&wide_down, StrokeTool::Brush);
        let (_, init_wide, _) = super::wet::StrokeRecord::open(&make(64.0, 64.0, 1.0, [0.0, 0.0], brush.flow), &wide_style, pitch);
        assert!((init_wide.char_p[3] - 15.36 / CELL_PIXELS as f32).abs() < 1e-4, "{pitch:?}: fresh 128px resolves 15.36px blots, got {}", init_wide.char_p[3] * CELL_PIXELS as f32);

        let mut narrow = layer_core::default_brush(DefaultBrushPreset::WatercolorWash);
        narrow.diameter = 2.0 * cell_px * 2.0;
        let nstyle = DabStyle::for_brush(&narrow, StrokeTool::Brush);
        let (mut rec, _, _) = super::wet::StrokeRecord::open(&make(64.0, 1.5 * cell_px, 1.0, [0.0, 0.0], narrow.flow), &nstyle, pitch);
        let g_open = rec.advance(&make(64.0, 1.5 * cell_px, 1.0, [0.0, 0.0], narrow.flow), &nstyle).unwrap().0;
        let g_same_clamp = rec.advance(&make(66.0, 1.5 * cell_px, 1.25, [2.0, 0.0], narrow.flow), &nstyle).unwrap().0;
        let g_mid = rec.advance(&make(68.0, 1.5 * cell_px, 1.75, [2.0, 0.0], narrow.flow), &nstyle).unwrap().0;
        let g_wide = rec.advance(&make(70.0, 1.5 * cell_px, 2.5, [2.0, 0.0], narrow.flow), &nstyle).unwrap().0;
        let g_ret = rec.advance(&make(72.0, 1.5 * cell_px, 1.0, [2.0, 0.0], narrow.flow), &nstyle).unwrap().0;
        assert!(g_open.native_contact && (g_open.r_cells - 2.0).abs() < 1e-4 && (g_open.words()[22] - 3.0).abs() < 1e-4);
        assert!(g_same_clamp.native_contact && (g_same_clamp.r_cells - 2.5).abs() < 1e-4 && (g_same_clamp.words()[22] - 3.0).abs() < 1e-4);
        assert!(g_mid.native_contact && (g_mid.r_cells - 3.5).abs() < 1e-4 && (g_mid.words()[22] - 3.5).abs() < 1e-4);
        assert!(!g_wide.native_contact && (g_wide.r_cells - 5.0).abs() < 1e-4 && (g_wide.words()[22] - 4.0).abs() < 1e-4);
        assert!(g_ret.native_contact && (g_ret.r_cells - 2.0).abs() < 1e-4 && (g_ret.words()[22] - 3.0).abs() < 1e-4);

        let step_px = 0.12 * cell_px;
        let (mut span_rec, _, _) = super::wet::StrokeRecord::open(&make(64.0, 1.5 * cell_px, 1.0, [0.0, 0.0], narrow.flow), &nstyle, pitch);
        let s0 = span_rec.advance(&make(64.0, 1.5 * cell_px, 1.0, [0.0, 0.0], narrow.flow), &nstyle).unwrap().0;
        let s1 = span_rec.advance(&make(64.0 + step_px, 1.5 * cell_px, 1.25, [step_px, 0.0], narrow.flow), &nstyle).unwrap().0;
        let s2 = span_rec.advance(&make(64.0 + 2.0 * step_px, 1.5 * cell_px, 1.25, [step_px, 0.0], narrow.flow), &nstyle).unwrap().0;
        let s3 = span_rec.advance(&make(64.0 + 3.0 * step_px, 1.5 * cell_px, 1.0, [step_px, 0.0], narrow.flow), &nstyle).unwrap().0;
        let mut admitted = Vec::new();
        span_rec.admit(s0, &mut admitted);
        assert_eq!(admitted.len(), 1);
        span_rec.admit(s1, &mut admitted);
        span_rec.admit(s2, &mut admitted);
        assert_eq!(admitted.len(), 1, "{pitch:?}: equal r_cells joins spans");
        span_rec.admit(s3, &mut admitted);
        assert_eq!(admitted.len(), 2, "{pitch:?}: unequal r_cells splits spans");
        span_rec.release(&mut admitted);
        assert_eq!(admitted.len(), 3);

        if pitch == CellPitch::Fine {
            let tiles = [[0, 0], [1, 0]];
            for shear in [0.0_f32, 1.0] {
                let mut sb = narrow.clone();
                if let Some(c) = &mut sb.contact { c.hair_drag = shear; }
                let sstyle = DabStyle::for_brush(&sb, StrokeTool::Brush);
                let (mut srec, sinit, stip) = super::wet::StrokeRecord::open(&make(64.0, 1.5 * cell_px, 1.0, [0.0, 0.0], sb.flow), &sstyle, pitch);
                let seq = [
                    srec.advance(&make(64.0, 1.5 * cell_px, 1.0, [0.0, 0.0], sb.flow), &sstyle).unwrap().0,
                    srec.advance(&make(66.0, 1.5 * cell_px, 1.25, [2.0, 0.0], sb.flow), &sstyle).unwrap().0,
                    srec.advance(&make(68.0, 1.5 * cell_px, 1.75, [2.0, 0.0], sb.flow), &sstyle).unwrap().0,
                    srec.advance(&make(70.0, 1.5 * cell_px, 2.5, [2.0, 0.0], sb.flow), &sstyle).unwrap().0,
                    srec.advance(&make(72.0, 1.5 * cell_px, 1.0, [2.0, 0.0], sb.flow), &sstyle).unwrap().0,
                ];
                let mut scalar_single = h.layer_in(&tiles, [512, 256]);
                let mut ribbon_single = h.layer_in(&tiles, [512, 256]);
                let mut ribbon_split = h.layer_in(&tiles, [512, 256]);
                h.run_with_uploads(|e, u| {
                    scalar_single.open_brush(e, u, 0, &sinit, stip).unwrap();
                    scalar_single.inject_stroke(e, u, 0, &seq, false, false).unwrap();
                });
                h.run_with_uploads(|e, u| {
                    ribbon_single.open_brush(e, u, 0, &sinit, stip).unwrap();
                    ribbon_single.inject_stroke(e, u, 0, &seq, true, true).unwrap();
                });
                h.run_with_uploads(|e, u| {
                    ribbon_split.open_brush(e, u, 0, &sinit, stip).unwrap();
                    ribbon_split.inject_stroke(e, u, 0, &seq[..2], true, true).unwrap();
                    ribbon_split.inject_stroke(e, u, 0, &seq[2..], true, true).unwrap();
                });
                let ss = h.tile_rgba(&scalar_single, 0, [0, 0]);
                let rs = h.tile_rgba(&ribbon_single, 0, [0, 0]);
                let rp = h.tile_rgba(&ribbon_split, 0, [0, 0]);
                assert_eq!(rs, rp, "shear={shear}: ribbon across packet cut matches single packet");
                let max_diff = ss.iter().zip(&rs).flat_map(|(a, b)| (0..4).map(move |k| (a[k] - b[k]).abs())).fold(0.0_f32, f32::max);
                assert!(max_diff < 1e-4, "shear={shear}: scalar and ribbon must match on mixed compact_radius, max_diff={max_diff}");
            }
        }
    }

    let make_tip = |x: f32, r_px: [f32; 2], rot: [f32; 2], hardness: f32, motion: [f32; 2], flow: f32, wash_tip: u8| {
        let mut d = crate::tests::test_dab([x, 128.0], [0.04, 0.04, 0.95, 1.0], flow);
        d.radii = r_px;
        d.rotation = rot;
        d.hardness = hardness;
        d.motion = motion;
        d.contact = [0.7, 0.0, 0.0, 0.0];
        d.previous_contact = [1.0 / 240.0, 0.7, 0.0, 0.0];
        d.live = DabLive { wash_tip, ..Default::default() };
        d
    };
    let span_breaks = |b: &layer_core::BrushSnapshot, pitch: CellPitch, d0: layer_render::Dab, d1: layer_render::Dab, d2: layer_render::Dab| {
        let style = DabStyle::for_brush(b, StrokeTool::Brush);
        let (mut rec, _, _) = super::wet::StrokeRecord::open(&d0, &style, pitch);
        let g0 = rec.advance(&d0, &style).unwrap().0;
        let g1 = rec.advance(&d1, &style).unwrap().0;
        let g2 = rec.advance(&d2, &style).unwrap().0;
        let mut out = Vec::new();
        rec.admit(g0, &mut out);
        rec.admit(g1, &mut out);
        rec.admit(g2, &mut out);
        rec.release(&mut out);
        out.len()
    };
    for pitch in [CellPitch::Fine, CellPitch::Coarse] {
        let step = 0.1 * pitch.cell_pixels() as f32;
        let r_b = layer_core::default_brush(DefaultBrushPreset::WatercolorWash);
        let f_b = layer_core::default_brush(DefaultBrushPreset::FlatWash);
        let flat_same = span_breaks(&f_b, pitch,
            make_tip(64.0, [24.0, 24.0], [1.0, 0.0], 0.8, [0.0, 0.0], f_b.flow, 0),
            make_tip(64.0 + step, [24.0, 24.0], [1.0, 0.0], 0.8, [step, 0.0], f_b.flow, 0),
            make_tip(64.0 + 2.0 * step, [24.0, 24.0], [1.0, 0.0], 0.8, [step, 0.0], f_b.flow, 0),
        );
        assert_eq!(flat_same, 2, "{pitch:?}: unchanged wash joins consecutive steps");
        let small_ang = 0.05_f32;
        let flat_rot = span_breaks(&f_b, pitch,
            make_tip(64.0, [24.0, 24.0], [1.0, 0.0], 0.8, [0.0, 0.0], f_b.flow, 0),
            make_tip(64.0 + step, [24.0, 24.0], [small_ang.cos(), small_ang.sin()], 0.8, [step, 0.0], f_b.flow, layer_core::StrokeInkTip::ANGLE),
            make_tip(64.0 + 2.0 * step, [24.0, 24.0], [(2.0 * small_ang).cos(), (2.0 * small_ang).sin()], 0.8, [step, 0.0], f_b.flow, layer_core::StrokeInkTip::ANGLE),
        );
        assert_eq!(flat_rot, 3, "{pitch:?}: small live chisel angle change breaks span");
        let round_asp = span_breaks(&r_b, pitch,
            make_tip(64.0, [24.0, 24.0], [1.0, 0.0], 0.8, [0.0, 0.0], r_b.flow, 0),
            make_tip(64.0 + step, [24.0, 22.0], [1.0, 0.0], 0.8, [step, 0.0], r_b.flow, layer_core::StrokeInkTip::ASPECT),
            make_tip(64.0 + 2.0 * step, [24.0, 20.0], [1.0, 0.0], 0.8, [step, 0.0], r_b.flow, layer_core::StrokeInkTip::ASPECT),
        );
        assert_eq!(round_asp, 3, "{pitch:?}: small live roundness change breaks span");
        let round_edge = span_breaks(&r_b, pitch,
            make_tip(64.0, [24.0, 24.0], [1.0, 0.0], 0.8, [0.0, 0.0], r_b.flow, 0),
            make_tip(64.0 + step, [24.0, 24.0], [1.0, 0.0], 0.4, [step, 0.0], r_b.flow, layer_core::StrokeInkTip::HARDNESS),
            make_tip(64.0 + 2.0 * step, [24.0, 24.0], [1.0, 0.0], 0.8, [step, 0.0], r_b.flow, 0),
        );
        assert_eq!(round_edge, 3, "{pitch:?}: live edge softness and return break span");
    }

    let tiles = [[0, 0], [1, 0]];
    for (pitch, native, symmetry, shear, ridge) in [
        (CellPitch::Fine, false, false, 1.0_f32, 1.0_f32),
        (CellPitch::Fine, true, true, 0.0_f32, 1.0_f32),
        (CellPitch::Coarse, false, false, 1.0_f32, 0.0_f32),
    ] {
        let mut b = layer_core::default_brush(DefaultBrushPreset::FlatWash);
        b.diameter = if native { 10.0 } else { 40.0 };
        b.hardness = 0.9;
        b.shape.follow_direction = 0.0;
        if let Some(c) = &mut b.contact {
            c.hair_drag = shear;
            c.ridge = ridge;
        }
        let mut style = DabStyle::for_brush(&b, StrokeTool::Brush);
        if symmetry {
            style.symmetry = Some(layer_render::DabSymmetry {
                guide: layer_core::Symmetry {
                    center: layer_core::Point { x: 256.0, y: 128.0 },
                    axis: layer_core::Point { x: 0.0, y: 1.0 },
                    mode: layer_core::SymmetryMode::Mirror,
                    sections: 2,
                },
                placed: false,
            });
        }
        let rad = b.diameter * 0.5;
        let a1 = 0.6_f32;
        let a2 = 1.2_f32;
        let raw = [
            make_tip(120.0, [rad, rad], [1.0, 0.0], 0.9, [0.0, 0.0], b.flow, 0),
            make_tip(124.0, [rad, rad], [a1.cos(), a1.sin()], 0.2, [4.0, 0.0], b.flow, layer_core::StrokeInkTip::ANGLE | layer_core::StrokeInkTip::HARDNESS),
            make_tip(128.0, [rad, rad], [a2.cos(), a2.sin()], 0.05, [4.0, 0.0], b.flow, layer_core::StrokeInkTip::ANGLE | layer_core::StrokeInkTip::HARDNESS),
            make_tip(132.0, [rad, rad], [1.0, 0.0], 0.9, [4.0, 0.0], b.flow, 0),
        ];
        let (mut rec, init, tip) = super::wet::StrokeRecord::open(&raw[0], &style, pitch);
        let seq: Vec<_> = raw.iter().map(|d| rec.advance(d, &style).unwrap().0).collect();
        if native { assert!(seq.iter().all(|d| d.native_contact)); }
        let mut scalar = h.layer_at_pitch(pitch, &tiles, [512, 256]);
        let mut ribbon = h.layer_at_pitch(pitch, &tiles, [512, 256]);
        let mut ribbon_cut = h.layer_at_pitch(pitch, &tiles, [512, 256]);
        h.run_with_uploads(|e, u| {
            scalar.open_brush(e, u, 0, &init, tip).unwrap();
            scalar.inject_stroke(e, u, 0, &seq, false, false).unwrap();
        });
        h.run_with_uploads(|e, u| {
            ribbon.open_brush(e, u, 0, &init, tip).unwrap();
            ribbon.inject_stroke(e, u, 0, &seq, true, true).unwrap();
        });
        h.run_with_uploads(|e, u| {
            ribbon_cut.open_brush(e, u, 0, &init, tip).unwrap();
            ribbon_cut.inject_stroke(e, u, 0, &seq[..2], true, true).unwrap();
            ribbon_cut.inject_stroke(e, u, 0, &seq[2..], true, true).unwrap();
        });
        for &tile in &tiles {
            let ss = h.tile_rgba(&scalar, 0, tile);
            let rs = h.tile_rgba(&ribbon, 0, tile);
            let rc = h.tile_rgba(&ribbon_cut, 0, tile);
            assert_eq!(rs, rc, "pitch={pitch:?} native={native} sym={symmetry}: packet cut matches single packet");
            let max_diff = ss.iter().zip(&rs).flat_map(|(a, b)| (0..4).map(move |k| (a[k] - b[k]).abs())).fold(0.0_f32, f32::max);
            assert!(max_diff < 1e-4, "pitch={pitch:?} native={native} sym={symmetry}: scalar vs ribbon diff={max_diff}");
        }
    }

    let mut soft_b = layer_core::default_brush(DefaultBrushPreset::WatercolorWash);
    soft_b.diameter = 48.0;
    soft_b.hardness = 0.0;
    let soft_style = DabStyle::for_brush(&soft_b, StrokeTool::Brush);
    let mut hard_b = soft_b.clone();
    hard_b.hardness = 1.0;
    let hard_style = DabStyle::for_brush(&hard_b, StrokeTool::Brush);
    let soft_d = make_tip(128.0, [24.0, 24.0], [1.0, 0.0], 0.0, [0.0, 0.0], soft_b.flow, 0);
    let live_soft_d = make_tip(128.0, [24.0, 24.0], [1.0, 0.0], 0.0, [0.0, 0.0], hard_b.flow, layer_core::StrokeInkTip::HARDNESS);
    let (mut fix_rec, fix_init, fix_tip) = super::wet::StrokeRecord::open(&soft_d, &soft_style, CellPitch::Fine);
    let fix_g = fix_rec.advance(&soft_d, &soft_style).unwrap().0;
    let (mut live_rec, live_init, live_tip) = super::wet::StrokeRecord::open(&live_soft_d, &hard_style, CellPitch::Fine);
    let live_g = live_rec.advance(&live_soft_d, &hard_style).unwrap().0;
    let mut l_fix = h.layer_in(&[[0, 0]], [256, 256]);
    let mut l_live = h.layer_in(&[[0, 0]], [256, 256]);
    h.run_with_uploads(|e, u| {
        l_fix.open_brush(e, u, 0, &fix_init, fix_tip).unwrap();
        l_fix.inject_stroke(e, u, 0, &[fix_g], true, true).unwrap();
        l_live.open_brush(e, u, 0, &live_init, live_tip).unwrap();
        l_live.inject_stroke(e, u, 0, &[live_g], true, true).unwrap();
    });
    assert_eq!(h.tile_rgba(&l_fix, 0, [0, 0]), h.tile_rgba(&l_live, 0, [0, 0]), "live soft edge matches fixed soft edge identically");

    {
        use layer_core::{Document, StrokeInk};
        use layer_engine::{CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ViewTransform, input_queue};
        use layer_render::CanvasRenderer;
        let extent = [256, 256];
        let red = [0.95, 0.08, 0.08, 1.0];
        let mut paint_b = layer_core::default_brush(DefaultBrushPreset::WatercolorWash);
        paint_b.diameter = 48.0;
        paint_b.color_rgba_linear = red;
        paint_b.stabilization.strength = 0.0;
        let mut cw = layer_core::default_brush(DefaultBrushPreset::ClearWater);
        cw.diameter = 48.0;
        cw.hardness = 1.0;
        cw.aspect = 1.0;
        cw.stabilization.strength = 0.0;
        let cw_down = StrokeInk::from_brush(&cw);
        let run_clear = |change: Option<layer_core::StrokeInkTip>| -> Vec<[f32; 4]> {
            let doc = Document::new(
                layer_core::PortableId::random(),
                extent[0],
                extent[1],
                layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() },
            );
            let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
            r.set_working_layer(doc.working.occurrence);
            let mut init = crate::test_support::packet(doc.scene(), extent);
            init.composite_all = true;
            crate::test_support::submit_settled(&mut r, init);
            let style = DabStyle::for_brush(&paint_b, StrokeTool::Brush);
            let damage = layer_core::Rect { min: layer_core::Point { x: 1.0, y: 1.0 }, max: layer_core::Point { x: 12.0, y: 12.0 } };
            let probe_batches = [crate::test_support::dab_batch(doc.drawing_target().unwrap(), style, damage)];
            let probe = layer_render::FramePacket { dab_batches: &probe_batches, ..crate::test_support::packet(doc.scene(), extent) };
            let deadline = std::time::Instant::now() + crate::READBACK_TIMEOUT;
            while !r.raster_dependencies_ready(probe, None) {
                r.poll_startup().unwrap();
                assert!(std::time::Instant::now() < deadline);
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            let (mut inp, consumer) = input_queue(64);
            let mut eng = CanvasEngine::new(r, doc, consumer, crate::test_support::view(extent), ViewTransform::IDENTITY).unwrap();
            eng.set_instant_feedback(InstantFeedbackConfig { enabled: false, ..Default::default() }).unwrap();
            eng.set_brush(paint_b.clone()).unwrap();
            let settle_wet = |eng: &mut CanvasEngine<WgpuRasterizer>, clk: &mut u64| {
                let deadline = std::time::Instant::now() + crate::READBACK_TIMEOUT;
                while eng.is_wet() || eng.wet_refresh_pending() || eng.has_pending_document_edits()
                    || eng.backend().next_frame() == layer_render::FrameDemand::Work
                {
                    assert!(std::time::Instant::now() < deadline, "wet stroke did not settle");
                    *clk += 16_000_000;
                    eng.render_frame_at(*clk).unwrap();
                    eng.backend_mut().wait_idle().unwrap();
                }
            };
            let mut clk = 1_000_000_000_u64;
            eng.render_frame_at(clk).unwrap();
            eng.backend_mut().wait_idle().unwrap();
            let clean_paper = crate::scene::scale::tests::display_pixels(eng.backend());
            for (seq, ph, pos) in [(1, PenPhase::Down, [60.0, 128.0]), (2, PenPhase::Move, [180.0, 128.0]), (3, PenPhase::Up, [196.0, 128.0])] {
                clk += 8_333_333;
                let ev = PenEvent { timestamp_ns: clk, pressure: 0.9, ..crate::test_support::pen(seq, ph, pos, SampleFlags::PRIMARY) };
                if ph == PenPhase::Down { eng.capture_queued_contact(ev); }
                inp.push(ev).unwrap();
                eng.render_frame_at(clk).unwrap();
                eng.backend_mut().wait_idle().unwrap();
            }
            assert!(eng.is_wet());

            eng.set_brush(cw.clone()).unwrap();
            for (seq, ph, pos, tip) in [
                (10, PenPhase::Down, [128.0, 70.0], None),
                (11, PenPhase::Move, [128.0, 128.0], change),
                (12, PenPhase::Up, [128.0, 186.0], None),
            ] {
                clk += 8_333_333;
                let ev = PenEvent { timestamp_ns: clk, pressure: 0.9, ..crate::test_support::pen(seq, ph, pos, SampleFlags::PRIMARY) };
                if ph == PenPhase::Down { eng.capture_queued_contact(ev); }
                inp.push(ev).unwrap();
                if let Some(t) = tip { eng.queue_ink_change(ev, StrokeInk { tip: t, ..cw_down }); }
                eng.render_frame_at(clk).unwrap();
                eng.backend_mut().wait_idle().unwrap();
            }
            settle_wet(&mut eng, &mut clk);
            let after_cw = crate::scene::scale::tests::display_pixels(eng.backend());

            assert!(eng.undo().unwrap());
            settle_wet(&mut eng, &mut clk);
            assert!(eng.undo().unwrap());
            settle_wet(&mut eng, &mut clk);
            clk += 16_000_000;
            eng.render_frame_at(clk).unwrap();
            eng.backend_mut().wait_idle().unwrap();
            let after_undo = crate::scene::scale::tests::display_pixels(eng.backend());
            let undo_diff = after_undo.iter().zip(&clean_paper).flat_map(|(a, b)| (0..4).map(move |c| (a[c] - b[c]).abs())).fold(0.0_f32, f32::max);
            assert!(undo_diff < 1e-4, "Undo after ClearWater tip settlement restores clean paper: {undo_diff}");
            after_cw
        };
        let plain_cw = run_clear(None);
        let live_cw = run_clear(Some(layer_core::StrokeInkTip { mask: layer_core::StrokeInkTip::ASPECT | layer_core::StrokeInkTip::HARDNESS, aspect: 4.0, hardness: 0.0, ..Default::default() }));
        let cw_diff = plain_cw.iter().zip(&live_cw).flat_map(|(a, b)| (0..4).map(move |c| (a[c] - b[c]).abs())).fold(0.0_f32, f32::max);
        assert!(cw_diff > 1e-3, "live ClearWater roundness and soft edge changes water redistribution over existing paint: {cw_diff}");
    }
}

#[test]
fn live_wash_size_splits_spans_above_compact_clamp_and_joins_fixed_size_pressure() {
    use layer_core::{DefaultBrushPreset, StrokeTool};
    use layer_render::{DabLive, DabStyle};

    for pitch in [CellPitch::Fine, CellPitch::Coarse] {
        for (start_d, next_d) in [(64.0_f32, 128.0_f32), (128.0_f32, 64.0_f32)] {
            let mut brush = layer_core::default_brush(DefaultBrushPreset::WatercolorWash);
            brush.diameter = start_d;
            let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
            let make = |x: f32, d: f32, p: f32, dx: f32| {
                let mut dab = crate::tests::test_dab([x, 128.0], [0.04, 0.04, 0.95, 1.0], brush.flow);
                dab.radii = [d * 0.5, d * 0.5];
                dab.motion = [dx, 0.0];
                dab.contact = [p, 0.0, 0.0, 0.0];
                dab.previous_contact = [0.008, p, 0.0, 0.0];
                dab.live = DabLive { size_scale: d / start_d, ..Default::default() };
                dab
            };
            let (mut rec, _, _) = super::wet::StrokeRecord::open(&make(64.0, start_d, 1.0, 0.0), &style, pitch);
            let d0 = rec.advance(&make(64.0, start_d, 1.0, 0.0), &style).unwrap().0;
            let d1 = rec.advance(&make(65.0, start_d, 1.0, 1.0), &style).unwrap().0;
            let d2 = rec.advance(&make(66.0, next_d, 1.0, 1.0), &style).unwrap().0;
            let mut out = Vec::new();
            rec.admit(d0, &mut out);
            assert_eq!(out.len(), 1);
            rec.admit(d1, &mut out);
            rec.admit(d2, &mut out);
            rec.release(&mut out);
            assert_eq!(out.len(), 3, "{pitch:?} {start_d}->{next_d}: unequal sizes above 4-cell clamp must stay separate spans");
            let cell_px = pitch.cell_pixels() as f32;
            let half = layer_core::WatercolorTip::Round.half_width(1.0);
            assert!((out[1].rb - (start_d * 0.5 / cell_px) * half).abs() < 1e-3, "{pitch:?} {start_d}->{next_d}: first span width {}", out[1].rb);
            assert!((out[2].rb - (next_d * 0.5 / cell_px) * half).abs() < 1e-3, "{pitch:?} {start_d}->{next_d}: second span width {}", out[2].rb);
            assert!((out[1].words()[22] - 4.0).abs() < 1e-4 && (out[2].words()[22] - 4.0).abs() < 1e-4);

            let (mut fixed_rec, _, _) = super::wet::StrokeRecord::open(&make(64.0, start_d, 0.5, 0.0), &style, pitch);
            let f0 = fixed_rec.advance(&make(64.0, start_d, 0.5, 0.0), &style).unwrap().0;
            let f1 = fixed_rec.advance(&make(65.0, start_d, 0.55, 1.0), &style).unwrap().0;
            let f2 = fixed_rec.advance(&make(66.0, start_d, 0.85, 1.0), &style).unwrap().0;
            let mut joined = Vec::new();
            fixed_rec.admit(f0, &mut joined);
            fixed_rec.admit(f1, &mut joined);
            fixed_rec.admit(f2, &mut joined);
            fixed_rec.release(&mut joined);
            assert_eq!(joined.len(), 2, "{pitch:?} fixed {start_d} under changing pressure must still join one span");
        }
    }
}

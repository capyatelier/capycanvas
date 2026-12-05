use super::*;
use crate::test_support::{float_pixels, page_texture, upload_page};
use crate::PAGE_SIZE;
use crate::WgpuRasterizer;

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

const TRANSPORT: Look = Look { drying: 0., rewet_lift: 0., pin: 0.7 };
const FLOOD: Look = Look { pin: 0., ..TRANSPORT };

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
    fn inject(&self, layer: &mut WetLayer, dabs: &[Dab]) {
        self.run_with_uploads(|encoder, uploads| layer.inject(encoder, uploads, dabs).unwrap());
    }
    fn layer_in(&self, tiles: &[[u32; 2]], extent: [u32; 2]) -> WetLayer { self.layer_with(pipelines(&self.r).clone(), tiles, extent) }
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
        layer.step(encoder, &mut uploads, tick, look).unwrap();
        uploads.finish(encoder);
    }
    fn tile_field(&self, layer: &WetLayer, field: usize, tile: [u32; 2]) -> Vec<u8> {
        self.read_region(slot_copy(layer.fields()[field], layer.slot(tile).unwrap()), SLOT_EXTENT)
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
        self.read_region(source, size).as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b)).collect()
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
    fn activity(&self, layer: &WetLayer, slot: u32) -> [u32; 4] {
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
        layer.atlas.fields.iter().flat_map(Fields::planes).map(|plane| {
            let source = slot_copy(&plane.texture, slot);
            let origin = wgpu::Origin3d { x: source.origin.x - 1, y: source.origin.y - 1, z: 0 };
            self.read_region(wgpu::TexelCopyTextureInfo { origin, ..source }, wgpu::Extent3d { width: PITCH, height: PITCH, depth_or_array_layers: 1 })
        }).collect()
    }
    fn set_tile(&self, layer: &WetLayer, tile: [u32; 2], cell: impl Fn([u32; 2]) -> Cell) {
        let slot = layer.slot(tile).unwrap();
        let mut fields: [Vec<u8>; 4] = Default::default();
        for y in 0..SLOT_CELLS {
            for x in 0..SLOT_CELLS {
                let c = cell([tile[0] * SLOT_CELLS + x, tile[1] * SLOT_CELLS + y]);
                for (field, values) in [c.state, c.pops, c.deposit].iter().enumerate() {
                    fields[field].extend(values.iter().flat_map(|v| v.to_le_bytes()));
                }
                fields[3].extend(c.word.to_le_bytes());
            }
        }
        for (texture, bytes) in layer.fields().into_iter().zip(&fields) {
            let row = SLOT_CELLS * texture.format().block_copy_size(None).unwrap();
            self.r.queue.write_texture(slot_copy(texture, slot), bytes,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(SLOT_CELLS) }, SLOT_EXTENT);
        }
        let dirty: Vec<u8> = std::iter::repeat_n(1u32.to_le_bytes(), layer.atlas.capacity() as usize).flatten().collect();
        self.r.queue.write_buffer(&layer.reach_dirty, 0, &dirty);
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

fn tick(serial: u64) -> Tick {
    Tick { grow: serial.is_multiple_of(4) }
}

fn wash(center: [f32; 2], radius: f32) -> Dab {
    Dab { center, radii: [radius; 2], rotation: [1., 0.], hardness: 1., water: 1.55, absorbance: [0.9, 0.5, 0.2], pickup: 1., flow: 0.6 }
}

fn stroke(from: [f32; 2], to: [f32; 2], radius: f32) -> Vec<Dab> {
    (0..=24).map(|i| {
        let t = i as f32 / 24.;
        wash([from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t], radius)
    }).collect()
}

#[test]
fn a_pass_lifts_its_pull_whatever_the_brush_spacing() {
    let wash = layer_core::default_brush(layer_core::DefaultBrushPreset::WatercolorWash);
    let dab = crate::tests::test_dab([64.; 2], [0.5; 4], 1.);
    for pull in [0., 0.22, 0.6, 1.] {
        for spacing in [0.02, 0.07, 0.25, 1., 1.5] {
            let brush = layer_core::BrushSnapshot { spacing, wet_mix: layer_core::BrushWetMix { pull, ..wash.wet_mix }, ..wash.clone() };
            let style = layer_render::DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
            let lifted = 1. - (1. - Dab::of(&dab, &style).pickup).powf(1. / spacing.min(1.));
            assert!((lifted - pull).abs() < 1e-5, "Pull {pull} at spacing {spacing} lifts {lifted} in one pass");
        }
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
    assert_ne!(h.activity(&shuffled, painted), [0; 4]);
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
    assert_eq!(h.activity(&shuffled, painted), [0; 4]);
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
    h.inject(&mut layer, &[Dab { center: [256., 256.], radii: [90.; 2], rotation: [1., 0.], hardness: 1., water: 1.6, absorbance: [0.8, 0.8, 0.8], pickup: 1., flow: 0.6 }]);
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
    assert!(worst <= 1e-6, "asymmetry {worst}");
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
    for water in [0.6f32, 0.45] {
        let before = centre(&layer, 30);
        h.inject(&mut layer, &[Dab { center: [130., 130.], radii: [90.; 2], rotation: [1., 0.], hardness: 1., water, absorbance: [0.5; 3], pickup: 1., flow: 1. }]);
        let (state, pops) = centre(&layer, 30);
        assert!((state[0] - water).abs() < 1e-6, "{state:?}");
        for (p, q) in pops.iter().zip(before.1) { assert!((p - q * water / before.0[0]).abs() < 1e-6, "{pops:?} from {before:?}"); }
        let (dry_state, dry_pops) = centre(&layer, 50);
        assert!((dry_state[0] - water).abs() < 1e-6 && dry_pops.iter().all(|p| (p - dry_state[0] / 6.).abs() < 1e-6), "{dry_state:?} {dry_pops:?}");
    }
}

#[test]
fn a_dab_without_flow_or_covered_pixels_leaves_no_water_pigment_or_extent() {
    let h = Harness::new(true);
    let mut layer = h.layer(&[[0, 0]]);
    h.inject(&mut layer, &[
        Dab { center: [100., 100.], radii: [0.3; 2], rotation: [1., 0.], hardness: 1., water: 0.6, absorbance: [3.; 3], pickup: 1., flow: 1. },
        Dab { center: [100., 100.], radii: [60.; 2], rotation: [1., 0.], hardness: 1., water: 0.6, absorbance: [3.; 3], pickup: 1., flow: 0. },
    ]);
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
fn adapters_with_at_most_512_invocations_per_workgroup_step_in_8_by_8_groups() {
    assert_eq!([384, 512, 513, 1024].map(step_group), [[8, 8], [8, 8], [16, 16], [16, 16]]);
}

#[test]
fn a_renderer_chooses_its_watercolor_step_group_from_its_adapter() {
    let r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    assert_eq!(pipelines(&r).step, step_group(r.adapter().limits().max_compute_invocations_per_workgroup));
}

#[test]
fn an_8_by_8_step_writes_every_field_and_activity_word_a_16_by_16_step_writes() {
    let h = Harness::new(false);
    let tiles = [[0, 0], [1, 0], [2, 0], [0, 1], [2, 1], [1, 2]];
    let layers = [[8, 8], [16, 16]].map(|step| {
        let shaped = Arc::new(Pipelines::new(&h.r.device, step));
        pollster::block_on(h.r.device.compilation().unwrap().prepare_all(shaped.kernels())).unwrap();
        let mut layer = h.layer_with(shaped, &tiles, [1 << 16; 2]);
        for &tile in &tiles { h.set_tile(&layer, tile, |[x, y]| { let c = painted(x as i32, y as i32); Cell { pops: [c.state[0] / 6.; 4], ..c } }); }
        h.steps(&mut layer, 0..6, Look::default());
        layer
    });
    for &tile in &tiles {
        for (plane, (narrow, wide)) in h.padded(&layers[0], tile).iter().zip(&h.padded(&layers[1], tile)).enumerate() {
            assert!(narrow == wide, "tile {tile:?} plane {plane}");
        }
        assert_eq!(h.activity(&layers[0], layers[0].slot(tile).unwrap()), h.activity(&layers[1], layers[1].slot(tile).unwrap()), "tile {tile:?}");
    }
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
        let [_, _, change, flags] = h.activity(&layer, layer.slot(tile).unwrap());
        assert!((f32::from_bits(change) - largest).abs() < 1e-6, "tile {tile:?}: {} vs {largest}", f32::from_bits(change));
        assert_eq!(flags, borders, "tile {tile:?}");
    }
}

#[test]
fn an_epsilon_change_moves_the_bake_by_at_most_half_an_8_bit_step() {
    let h = Harness::new(false);
    let tiles = [[0, 0], [1, 0], [0, 1], [1, 1]];
    let baked = |perturb: &dyn Fn(&mut Cell)| {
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
    let before = baked(&|_| {});
    let eps = super::wet::EPSILON;
    let cases: [(&str, &dyn Fn(&mut Cell)); 4] = [
        ("suspended", &|cell| for v in &mut cell.state[1..] { *v += eps / 1.8; }),
        ("deposit", &|cell| for v in &mut cell.deposit[..3] { *v += eps / 1.8; }),
        ("extent", &|cell| cell.deposit[3] += eps / 18.),
        ("water", &|cell| cell.state[0] += eps / 4.),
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
                let due = timeline.due_paced(now_ns + 4_000_000, strain, super::timeline::MAX_STEPS_PER_FRAME);
                for _ in 0..due {
                    let tick = timeline.tick();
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
        (fields, h.totals(&layer, &tiles), timeline.paper(), timeline.tick().grow)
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
        assert_eq!(timeline.tick(), Tick { grow });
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
    assert_eq!((timeline.tick(), timeline.paper()), (Tick { grow: true }, 4 * 6));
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
    let grown: Vec<u64> = (0..60).filter(|_| { let grow = timeline.tick().grow; timeline.advance(); grow }).collect();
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
            let gran_rgb = [0.3f32, 1.6, 1.0];
            t = std::array::from_fn(|i| {
                let g = 0.5 * gran_rgb[i];
                let gran = (1. + g * (0.5 - pixel_h)) / (1. + g * (0.5 - p_up)).max(1e-3);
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
    h.run_with_uploads(|encoder, uploads| layer.bake(encoder, uploads, tile, Some(&base.create_view(&Default::default())), &out.create_view(&Default::default()), Finish::default()).unwrap());
    float_pixels(&h.r, &out)
}

fn bake_bits(h: &Harness, layer: &mut WetLayer, tile: [u32; 2], base: Option<&wgpu::TextureView>, out: (&wgpu::Texture, &wgpu::TextureView), finish: Finish)
    -> Vec<[u32; 4]> {
    let seed: Vec<u8> = std::iter::repeat_n([0.25f32, 0.5, 0.75, 1.], (PAGE_SIZE * PAGE_SIZE) as usize).flatten().flat_map(f32::to_le_bytes).collect();
    upload_page(&h.r, out.0, &seed);
    h.run_with_uploads(|encoder, uploads| layer.bake(encoder, uploads, tile, base, out.1, finish).unwrap());
    float_pixels(&h.r, out.0).into_iter().map(|pixel| pixel.map(f32::to_bits)).collect()
}

#[test]
fn an_empty_base_bakes_the_pixels_a_zero_base_bakes_in_every_finish() {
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
    let luma = [0.2126, 0.7152, 0.0722];
    for finish in [
        Finish { mode: 0., threshold: 0.5, alpha_locked: false, luma }, Finish { mode: 1., threshold: 0.5, alpha_locked: false, luma },
        Finish { mode: 2., threshold: 0.4, alpha_locked: false, luma }, Finish { mode: 0., threshold: 0.5, alpha_locked: true, luma },
    ] {
        for tile in tiles {
            let over = bake_bits(&h, &mut layer, tile, Some(&populated), (&out, &view), finish);
            let empty = bake_bits(&h, &mut layer, tile, None, (&out, &view), finish);
            assert!(over != empty, "tile {tile:?} in finish {finish:?} shows its populated base");
            assert!(empty == bake_bits(&h, &mut layer, tile, Some(&zero), (&out, &view), finish), "tile {tile:?} in finish {finish:?}");
            for [x, y] in [[9, 2], [1, 5], [10, 17], [17, 6]] {
                assert_eq!(empty[y * PAGE_SIZE as usize + x], [0; 4], "unpainted pixel ({x}, {y}) of tile {tile:?} in finish {finish:?} is +0");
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
        for serial in 0..2 { layer.step(encoder, uploads, tick(serial), Look::default()).unwrap(); }
        for (tile, out) in tiles.iter().zip(&pages[1..]) { layer.bake(encoder, uploads, *tile, Some(&pages[0]), out, Finish::default()).unwrap(); }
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
            for c in 0..4 { assert!((got[c] - expected[c]).abs() < 2e-4, "extent {extent:?} pixel {x}: {got:?} vs {expected:?}"); }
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
        assert!(if open { (received - share).abs() < 1e-6 } else { received == 0. }, "gate open {open}: received {received}, share {share}");
        let total: f32 = cells.iter().map(|c| c[1]).sum();
        assert!((total - 0.5).abs() < 1e-6, "{total}");
    }
}

#[test]
fn repeated_injection_never_lets_moving_water_exceed_the_water() {
    let h = Harness::with_paper([64, 64], |_, _| 255);
    let mut layer = h.layer(&[[0, 0]]);
    h.set_tile(&layer, [0, 0], |_| Cell { state: [0.125, 0., 0., 0.], pops: [0.0395813, 0.02082825, 0.00208282, 0.02082825], deposit: [0.; 4], word: u32::MAX });
    let dab = Dab { center: [128., 128.], radii: [400.; 2], rotation: [1., 0.], hardness: 1., water: 0.125 + 15. / 16. * 2f32.powi(-13), absorbance: [0.; 3], pickup: 1., flow: 1. };
    h.run_with_uploads(|encoder, uploads| for _ in 0..700 { layer.inject(encoder, uploads, &[dab]).unwrap(); });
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
    let dab = Dab { center: [200., 128.], radii: [90.; 2], rotation: [1., 0.], hardness: 1., water: 0.6, absorbance: [0.5; 3], pickup: 1., flow: 1. };
    let mut whole = h.layer_in(&tiles, [258, 256]);
    h.inject(&mut whole, &[dab]);
    assert_eq!(h.words(&whole, [0, 0])[32 * 64 + 40], u32::MAX, "an unselected core inside the document fills every level");
    assert_eq!(h.tile_rgba(&whole, 0, [0, 0])[32 * 64 + 40][0], dab.water, "an unselected core inside the document takes the dab's water");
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
        h.inject(layer, &[Dab { water: 2.8, flow: 1., ..wash([200., 128.], 46.) }]);
        h.steps(layer, 1..3, FLOOD);
    }
    assert_eq!(quiet(&h, &mut skipping), slots[1..].iter().copied().collect(), "the sample sees water only in the painted tile");
    h.run(|encoder| full.sample(encoder));
    for layer in [&mut skipping, &mut full] { h.steps(layer, 3..5, FLOOD); }
    assert_eq!(skipping.growing.listed(), slots, "the first growth tick that proves tiles dry still grows them");
    assert_eq!(mirrored(&skipping), slots[2..].iter().copied().collect(), "the first growth tick proves the three far tiles dry");
    same(&skipping, &full, 4);
    let before = h.words(&full, [3, 0]);
    for layer in [&mut skipping, &mut full] { h.inject(layer, &[Dab { water: 2.8, flow: 1., ..wash([4.5 * 256., 128.], 115.) }]); }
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
        h.inject(layer, &[Dab { water: 1.8, flow: 1., ..wash([128., 128.], 60.) }]);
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
        h.inject(layer, &[Dab { water: 1.8, flow: 1., ..wash([128., 128.], 60.) }]);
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
    let quiet: BTreeSet<u32> = layer.residents().into_iter().map(|(slot, ..)| slot).filter(|&slot| words[slot as usize * 16..][..4] == [0; 4]).collect();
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
        h.inject(layer, &[Dab { water: 1.8, flow: 1., ..wash([128., 128.], 60.) }]);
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
            layer.step(encoder, uploads, tick(8), PARCHING).unwrap();
            if skips { assert_eq!(layer.growing.listed(), [drying], "tick 8 grows only the tile that dried since tick 4"); }
            layer.inject(encoder, uploads, &[wash([2.5 * 256., 128.], 30.)]).unwrap();
            for serial in 9..13 { layer.step(encoder, uploads, tick(serial), PARCHING).unwrap(); }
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
        h.inject(layer, &[Dab { water: 1.8, flow: 1., ..wash([128., 128.], 60.) }]);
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
        h.inject(layer, &[Dab { water: 1.8, flow: 1., ..wash([2.5 * 256., 128.], 60.) }]);
        h.steps(layer, 1..3, FLOOD);
    }
    assert_eq!(quiet(&h, &mut skipping), [dry].into(), "the sample sees water only in the painted tile");
    h.run(|encoder| full.sample(encoder));
    for layer in [&mut skipping, &mut full] { h.steps(layer, 3..9, FLOOD); }
    assert_eq!(skipping.growing.listed(), [wet], "tick 8 leaves out the tile tick 4 proved dry");
    let saved = skipping.clone();
    let mut abandoned = CommandEncoder::new(&h.r.device, &Default::default());
    let mut uploads = crate::Uploads::new(&h.r.device, 4096);
    skipping.inject(&mut abandoned, &mut uploads, &[wash([128., 128.], 30.)]).unwrap();
    for serial in 9..13 { skipping.step(&mut abandoned, &mut uploads, tick(serial), FLOOD).unwrap(); }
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
        h.inject(layer, &[Dab { water: 1.8, flow: 1., ..wash([128., 128.], 60.) }]);
        h.steps(layer, 1..5, FLOOD);
        h.steps(layer, 5..7, PARCHING);
        h.run(|encoder| layer.sample(encoder));
        h.steps(layer, 7..8, PARCHING);
    }
    let taken = skipping.steps();
    let readback = h.run(|encoder| skipping.sample(encoder).0);
    h.run(|encoder| full.sample(encoder));
    for layer in [&mut skipping, &mut full] { h.inject(layer, &[Dab { water: 1.8, flow: 1., ..wash([128., 128.], 60.) }]); }
    assert_eq!(h.mapped(&readback)[slot as usize * 16..][..4], [0; 4], "the wash has dried by the sample");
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

#[test]
fn still_dry_step_bypass_matches_full_transport_across_dry_rim_and_settling_cells() {
    let h = Harness::new(false);
    let tiles = [[0, 0], [1, 0], [0, 1], [1, 1]];
    let sim = include_str!("sim.wgsl");
    assert_eq!(sim.matches("bypass = true;").count(), 1, "sim.wgsl must contain one still-dry bypass");
    let full_sim = sim.replacen("bypass = true;", "bypass = false;", 1);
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
    for shape in [[8, 8], [16, 16]] {
        let fast_p = Arc::new(Pipelines::new(&h.r.device, shape));
        let full_p = Arc::new(Pipelines::with_sim(&h.r.device, shape, &full_sim));
        pollster::block_on(h.r.device.compilation().unwrap().prepare_all(fast_p.kernels())).unwrap();
        pollster::block_on(h.r.device.compilation().unwrap().prepare_all(full_p.kernels())).unwrap();
        let mut fast = h.layer_with(fast_p, &tiles, [1 << 16; 2]);
        let mut full = h.layer_with(full_p, &tiles, [1 << 16; 2]);
        for layer in [&mut fast, &mut full] {
            for &tile in &tiles { h.set_tile(layer, tile, fixture); }
        }
        for range in [0..1, 1..24] {
            for layer in [&mut fast, &mut full] { h.steps(layer, range.clone(), look); }
            for &tile in &tiles {
                assert!(h.padded(&fast, tile) == h.padded(&full, tile), "shape {shape:?} tile {tile:?} after {range:?}");
                assert_eq!(h.activity(&fast, fast.slot(tile).unwrap()), h.activity(&full, full.slot(tile).unwrap()),
                    "shape {shape:?} tile {tile:?} activity after {range:?}");
            }
            if range == (0..1) {
                let tile01 = h.tile_rgba(&fast, 0, [0, 1]);
                for [rx, ry] in receivers {
                    let received = tile01[((ry - 64) * 64 + rx) as usize];
                    assert!(received[0] > 0., "shape {shape:?} dry receiver ({rx},{ry}) must receive incoming axis population: {received:?}");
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
    let fast_p = Arc::new(Pipelines::new(&h.r.device, [8, 8]));
    let ref_p = Arc::new(Pipelines::with_sim(&h.r.device, [8, 8], &masked_sim));
    pollster::block_on(h.r.device.compilation().unwrap().prepare_all(fast_p.kernels())).unwrap();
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
        let mut fast = h.layer_with(fast_p.clone(), &tiles, extent);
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
fn thin_keep_preserves_single_cell_line_and_gran_rgb_weights() {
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
    flat.run_with_uploads(|encoder, uploads| line.bake(encoder, uploads, [0, 0], None, &out.create_view(&Default::default()), Finish::default()).unwrap());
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
    h.run_with_uploads(|encoder, uploads| layer.bake(encoder, uploads, [0, 0], None, &out.create_view(&Default::default()), Finish::default()).unwrap());
    let pixels = float_pixels(&h.r, &out);
    let high_px = pixels[128 * PAGE_SIZE as usize + 128];
    let low_px = pixels[128 * PAGE_SIZE as usize + 130];
    assert!(high_px[3] > 0.5 && low_px[3] > 0.5, "3-cell stripe covers both peaks and valleys: {high_px:?} {low_px:?}");
    let t = |p: [f32; 4], c: usize| p[c] + (1. - p[3]);
    let delta: [f32; 3] = std::array::from_fn(|c| (t(high_px, c) - t(low_px, c)).abs());
    assert!(delta[1] > delta[2] && delta[2] > delta[0] && delta[0] > 0.01, "gran_rgb=(0.3,1.6,1.0) modulates G > B > R: {delta:?}");
}

#[test]
fn dispatch_list_packs_4097_sentinels_and_last_chunk_runs_only_the_final_id() {
    let h = Harness::new(true);
    let tiles = [[0, 0], [1, 0]];
    let mut layer = h.layer(&tiles);
    h.run_with_uploads(|encoder, uploads| layer.prepare(encoder, uploads).unwrap());
    let [slot_a, slot_b] = tiles.map(|t| layer.slot(t).unwrap());
    let mut list = DispatchList::new(&h.r.device, "Watercolor sentinel test", DISPATCH_SLOTS + 1);
    assert_eq!(list.buffers.len(), 2);
    assert_eq!(list.bytes(), 2 * DISPATCH_BYTES as u64);

    let poison = vec![slot_b; DISPATCH_SLOTS];
    let mut sentinels: Vec<u32> = (0..DISPATCH_SLOTS as u32).map(|i| 0xBEEF_0000 + i).collect();
    sentinels.push(slot_a);
    let dab = Dab { center: [256., 128.], radii: [240.; 2], rotation: [1., 0.], hardness: 1., water: 1.5, absorbance: [0.8, 0.4, 0.2], pickup: 1., flow: 1. };
    let dab_bytes: Vec<u8> = dab.words().into_iter().flat_map(f32::to_le_bytes).collect();
    let dabs_buf = h.r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: &dab_bytes, usage: wgpu::BufferUsages::STORAGE });
    let params = layer.params(Params::default());

    h.run_with_uploads(|encoder, uploads| {
        uploads.write_mapped(&mut **encoder, &list.buffers[1], 0, DISPATCH_BYTES as u64,
            |mapped| crate::vector::fill_words(mapped, 0, poison.iter().copied())).unwrap();
        list.write(&mut **encoder, uploads, &sentinels).unwrap();
        assert_eq!(list.counts, [DISPATCH_SLOTS as u32, 1]);
        let (last_buf, last_count) = list.chunks().last().unwrap();
        assert_eq!(last_count, 1);
        let (current, spare) = (&layer.atlas.fields[layer.parity], &layer.atlas.fields[1 - layer.parity]);
        let (words, spare_words) = (&layer.atlas.fields[layer.word_parity].words, &layer.atlas.fields[1 - layer.word_parity].words);
        layer.dispatch(encoder, Entry::Inject, &[
            layer.slots.as_entire_binding(), last_buf.as_entire_binding(), params.as_entire_binding(),
            spare.state.resource(), spare.pops.resource(), current.deposit.resource(), spare_words.resource(),
            layer.atlas.link.resource(), layer.atlas.paper.resource(),
            current.state.resource(), current.pops.resource(), words.resource(), dabs_buf.as_entire_binding(),
            layer.reach_dirty.as_entire_binding(),
        ], [SLOT_CELLS / 16, SLOT_CELLS / 16, last_count]);
    });
    assert!(h.tile_rgba(&layer, 0, [0, 0]).iter().any(|c| c[0] > 1.0), "final 4097th slot received the dab");
    assert!(h.tile_rgba(&layer, 0, [1, 0]).iter().all(|c| c[0] == 0.), "poisoned tail entry after count=1 was never read");

    h.run_with_uploads(|encoder, uploads| {
        list.write(&mut **encoder, uploads, &[slot_b]).unwrap();
        assert_eq!(list.counts, [1]);
        let (first_buf, first_count) = list.chunks().next().unwrap();
        let (current, spare) = (&layer.atlas.fields[layer.parity], &layer.atlas.fields[1 - layer.parity]);
        let (words, spare_words) = (&layer.atlas.fields[layer.word_parity].words, &layer.atlas.fields[1 - layer.word_parity].words);
        layer.dispatch(encoder, Entry::Inject, &[
            layer.slots.as_entire_binding(), first_buf.as_entire_binding(), params.as_entire_binding(),
            spare.state.resource(), spare.pops.resource(), current.deposit.resource(), spare_words.resource(),
            layer.atlas.link.resource(), layer.atlas.paper.resource(),
            current.state.resource(), current.pops.resource(), words.resource(), dabs_buf.as_entire_binding(),
            layer.reach_dirty.as_entire_binding(),
        ], [SLOT_CELLS / 16, SLOT_CELLS / 16, first_count]);
    });
    assert!(h.tile_rgba(&layer, 0, [1, 0]).iter().any(|c| c[0] > 1.0), "shrunk prefix dispatch writes only slot_b without reading stale sentinels");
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
    let [_, _, change, borders] = h.activity(&layer, layer.slot([0, 0]).unwrap());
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
    let [_, _, sat_change, sat_borders] = h.activity(&saturated, saturated.slot([0, 0]).unwrap());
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
        h.run_with_uploads(|encoder, uploads| layer.bake(encoder, uploads, tile, None, &out.create_view(&Default::default()), Finish::default()).unwrap());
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
    h.run_with_uploads(|encoder, uploads| layer.bake(encoder, uploads, [0, 0], None, &out.create_view(&Default::default()), Finish::default()).unwrap());
    let pixels = float_pixels(&h.r, &out);
    let codes = h.link_codes(&layer, [0, 0]);
    let paper = h.paper_pixels(&layer, [0, 0]);
    let p0 = 1. - (codes[32 * 64 + 31] & 255) as f32 / 255.;
    let p1 = 1. - (codes[32 * 64 + 32] & 255) as f32 / 255.;
    let p_px = f32::from(paper[(32 * 256 + 31 * 4) * 4 + 3]) / 255.;
    let p_up = 0.625 * p0 + 0.375 * p1;
    let g = 0.5 * 1.6f32;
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
    let dab = Dab { center: [132., 130.], radii: [40.; 2], rotation: [1., 0.], hardness: 1., water: 1.6, absorbance: [0.5; 3], pickup: 1., flow: 1. };
    h.inject(&mut layer, &[dab]);
    let cells = h.tile_rgba(&layer, 0, [0, 0]);
    let one_px = cells[32 * 64 + 32][0];
    let full_cell = cells[32 * 64 + 33][0];
    assert!((one_px - 1.6 / 16.).abs() < 1e-5, "one selected pixel delivers 1/16 dose: {one_px}");
    assert!((full_cell - 1.6).abs() < 1e-5, "adjacent fully selected cell delivers full dose: {full_cell}");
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
        layer.inject(encoder, uploads, &dabs).unwrap();
        for serial in 0..2 { layer.step(encoder, uploads, tick(serial), Look::default()).unwrap(); }
        layer.prepare_reach(encoder, uploads, &tiles).unwrap();
        for (tile, out) in tiles.iter().zip(&pages[1..]) {
            layer.bake_prepared(encoder, *tile, Some(&pages[0]), out, Finish::default()).unwrap();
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
        h.run_with_uploads(|encoder, uploads| layer.bake(encoder, uploads, [0, 0], None, &out.create_view(&Default::default()), Finish::default()).unwrap());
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
    h.run_with_uploads(|encoder, uploads| layer.inject(encoder, uploads, &dabs).unwrap());
    assert!(layer.reach_needs_water);
    let injected_out = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
    h.run_with_uploads(|encoder, uploads| layer.bake(encoder, uploads, [0, 0], None, &injected_out.create_view(&Default::default()), Finish::default()).unwrap());
    let injected_px = float_pixels(&h.r, &injected_out);
    assert!(injected_px.iter().any(|p| p[3] > 0.1), "pre-step bake reads water extent from state_in");

    h.steps(&mut layer, 0..1, Look::default());
    assert!(!layer.reach_needs_water);
    let fast_out = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
    h.run_with_uploads(|encoder, uploads| layer.bake(encoder, uploads, [0, 0], None, &fast_out.create_view(&Default::default()), Finish::default()).unwrap());

    let mut full = layer.clone();
    full.reach_needs_water = true;
    full.reach_reset = true;
    full.topology_changed = true;
    let full_out = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
    h.run_with_uploads(|encoder, uploads| full.bake(encoder, uploads, [0, 0], None, &full_out.create_view(&Default::default()), Finish::default()).unwrap());
    assert_eq!(float_pixels(&h.r, &fast_out), float_pixels(&h.r, &full_out), "post-step dep.w reach fast path must match full water+deposit read bit for bit");
}

#[test]
fn two_injects_in_one_encoder_reuse_inject_list_in_submission_order() {
    let h = Harness::new(true);
    let mut layer = h.layer(&[[0, 0], [1, 0]]);
    h.run_with_uploads(|encoder, uploads| layer.prepare(encoder, uploads).unwrap());
    let dab_a = [Dab { center: [128., 128.], radii: [24.; 2], rotation: [1., 0.], hardness: 1., water: 1.4, absorbance: [0.9, 0.1, 0.0], pickup: 1., flow: 0.8 }];
    let dab_b = [Dab { center: [384., 128.], radii: [24.; 2], rotation: [1., 0.], hardness: 1., water: 1.4, absorbance: [0.0, 0.2, 0.9], pickup: 1., flow: 0.8 }];
    let bytes_before = layer.bytes();
    h.run_with_uploads(|encoder, uploads| {
        layer.inject(encoder, uploads, &dab_a).unwrap();
        layer.inject(encoder, uploads, &dab_b).unwrap();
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
    let run = |step: [u32; 2]| {
        let shaped = Arc::new(Pipelines::new(&h.r.device, step));
        pollster::block_on(h.r.device.compilation().unwrap().prepare_all(shaped.kernels())).unwrap();
        let mut layer = h.layer_with(shaped, &[[0, 0]], [20, 32]);
        h.set_tile(&layer, [0, 0], |[x, y]| {
            if x < 5 && y < 8 {
                Cell { state: [1.0, 0., 0., 0.], pops: [0.; 4], deposit: [0., 0., 0., 1.0], word: u32::MAX }
            } else {
                Cell { state: [0.; 4], pops: [0.; 4], deposit: [0.; 4], word: 0 }
            }
        });
        h.steps(&mut layer, 0..1, Look { drying: 1., rewet_lift: 0., pin: 0.7 });
        h.tile_rgba(&layer, 0, [0, 0])[3 * 64 + 4][0]
    };
    let w8 = run([8, 8]);
    let w16 = run([16, 16]);
    assert!((w8 - 0.99875).abs() < 1e-6, "partial 8x8 workgroup edge cell (4,3) must retain 0.99875 water, got {w8}");
    assert_eq!(w8.to_bits(), w16.to_bits(), "8x8 ({w8}) and 16x16 ({w16}) must agree at partial document edge");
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
    assert!(retained >= 0.1 && (retained - 0.1).abs() < 0.005, "packed donor allowance must retain within 0.005 of A9 0.1 without under-retaining, got {retained}");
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
    let [wettest, _, change, borders] = h.activity(&layer, layer.slot([0, 0]).unwrap());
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
        layer.bake_prepared(encoder, [0, 0], None, &view, Finish::default()).unwrap();
    });
    let slot0 = layer.slot([0, 0]).unwrap();
    let slot1 = layer.slot([1, 0]).unwrap();
    let read_dirty = |layer: &WetLayer, slot: u32| -> u32 {
        let buf = h.r.device.create_buffer(&wgpu::BufferDescriptor {
            label: None, size: 4, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false,
        });
        h.run(|encoder| encoder.copy_buffer_to_buffer(&layer.reach_dirty, u64::from(slot) * 4, &buf, 0, 4));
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

    let border_dab = [Dab { center: [262., 128.], radii: [8.; 2], rotation: [1., 0.], hardness: 1., water: 1.5, absorbance: [0.5; 3], pickup: 1., flow: 1. }];
    h.inject(&mut layer, &border_dab);
    assert_eq!(read_dirty(&layer, slot1), 1, "inject dirties its own tile reach");
    assert_eq!(read_dirty(&layer, slot0), 1, "inject within 5 cells of west seam dirties neighbour tile reach");

    h.run_with_uploads(|encoder, uploads| {
        layer.prepare_reach(encoder, uploads, &[[0, 0]]).unwrap();
        layer.bake_prepared(encoder, [0, 0], None, &view, Finish::default()).unwrap();
    });
    let baked_cached = float_pixels(&h.r, &out);
    let mut forced = layer.clone();
    forced.reach_reset = true;
    forced.topology_changed = true;
    let forced_out = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
    h.run_with_uploads(|encoder, uploads| forced.bake(encoder, uploads, [0, 0], None, &forced_out.create_view(&Default::default()), Finish::default()).unwrap());
    assert_eq!(baked_cached, float_pixels(&h.r, &forced_out), "border-invalidated reach matches forced recomputation bit for bit");
}

#[test]
fn circular_footprints_exclude_untouched_corner_tiles() {
    let h = Harness::new(true);
    let tiles: Vec<[u32; 2]> = (0..5).flat_map(|y| (0..5).map(move |x| [x, y])).collect();
    let layer = h.layer(&tiles);
    let dab = Dab { center: [727., 727.], radii: [256.; 2], rotation: [1., 0.], hardness: 1., water: 1.5, absorbance: [0.5; 3], pickup: 1., flow: 1. };
    let touched = layer.touched(&[dab]);
    assert!(touched.len() <= 12, "512 px circular touched set excludes untouched corners: {}", touched.len());
    assert!(!touched.contains(&layer.slot([4, 4]).unwrap()), "far corner tile [4, 4] is outside dab circle");
    assert!(!touched.contains(&layer.slot([4, 1]).unwrap()), "far corner tile [4, 1] is outside dab circle");
    assert!(!touched.contains(&layer.slot([1, 4]).unwrap()), "far corner tile [1, 4] is outside dab circle");
    let render_dab = layer_render::Dab {
        radii: [256.; 2],
        ..crate::tests::test_dab([727., 727.], [0.2, 0.3, 0.8, 1.], 1.)
    };
    let baked: BTreeSet<[u32; 2]> = super::wet::bake_footprint(&[render_dab], [5, 5]).collect();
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
        h.run_with_uploads(|encoder, uploads| layer.bake(encoder, uploads, tile, None, &out_view, Finish::default()).unwrap());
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
        let [_, _, change_a_bits, borders_a] = h.activity(&layer, layer.slot([0, 0]).unwrap());
        let [_, _, change_b_bits, borders_b] = h.activity(&layer, layer.slot([1, 0]).unwrap());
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
        wet.create(target, layer, super::wet::Context { paper: None, selection: None, alpha_locked: false }, false, charge);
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
        h.run_with_uploads(|encoder, uploads| layer.bake(encoder, uploads, [0, 0], None, &out_view, Finish::default()).unwrap());
        float_pixels(&h.r, &out)
    };
    let before = bake_transparent(&mut layer);
    h.steps(&mut layer, 1..2, Look { drying: 0., rewet_lift: 0., pin: 0.7 });
    let [_, _, change_bits, _] = h.activity(&layer, layer.slot([0, 0]).unwrap());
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

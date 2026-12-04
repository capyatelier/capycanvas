use super::*;
use crate::test_support::{float_pixels, page_texture, upload_page};
use crate::PAGE_SIZE;
use crate::WgpuRasterizer;

fn texel(x: f32, y: f32) -> u8 {
    let v = 0.5 + 0.22 * (x * 0.37 + y * 0.11).sin() * (y * 0.29 - x * 0.07).cos() + 0.12 * ((x * 1.7).sin() * (y * 1.3).cos());
    (v.clamp(0., 1.) * 255.).round() as u8
}

struct Harness { r: WgpuRasterizer, paper: wgpu::Texture }

struct Cell { state: [f32; 4], pops: [f32; 4], deposit: [f32; 4], word: u32 }

fn prewet(water: f32, dye: f32) -> Cell {
    Cell { state: [water, dye, dye, dye], pops: [water / 6.; 4], deposit: [0.; 4], word: u32::MAX }
}

const TRANSPORT: Look = Look { spread: 1., drying: 0., deposit: 0., wet_edge: 0., rim_seconds: 1. / 120., rewet_lift: 0., pin: 0.05, wick: 0.02 };
const FLOOD: Look = Look { spread: 4., pin: 0., ..TRANSPORT };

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
    fn steps(&self, layer: &mut WetLayer, serials: std::ops::Range<u64>, rate: Rate, look: Look) {
        self.run(|encoder| for serial in serials { self.step(encoder, layer, tick(serial, rate), look); });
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

fn tick(serial: u64, rate: Rate) -> Tick {
    Tick { rate, grow: serial.is_multiple_of(u64::from(rate.per_second() / 15)) }
}

fn wash(center: [f32; 2], radius: f32) -> Dab {
    Dab { center, radii: [radius; 2], rotation: [1., 0.], hardness: 1., water: 0.55, absorbance: [0.9, 0.5, 0.2], pickup: 1., flow: 0.6 }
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
    h.run(|encoder| shuffled.inject(encoder, &[wash([7. * 256. + 250., 7. * 256. + 128.], 60.)]));
    h.steps(&mut shuffled, 0..4, Rate::Sixty, Look::default());
    assert_ne!(h.activity(&shuffled, painted), [0; 4]);
    for tile in [[7, 7], [9, 9], [8, 8]] { shuffled.release(tile); }
    assert_ne!(ordered.slot([0, 0]), shuffled.slot([0, 0]));
    let dabs = stroke([40., 250.], [700., 270.], 70.);
    for layer in [&mut ordered, &mut shuffled] {
        h.run(|encoder| layer.inject(encoder, &dabs[..12]));
        h.steps(layer, 0..31, Rate::Sixty, Look::default());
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
        h.run(|encoder| layer.inject(encoder, &dabs[12..]));
        h.steps(layer, 31..60, Rate::Sixty, Look::default());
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
        for &tile in &tiles { h.set_tile(&layer, tile, |[x, _]| prewet(0.5, if (from..from + 8).contains(&x) { 0.5 } else { 0. })); }
        h.steps(&mut layer, 0..60, Rate::Sixty, TRANSPORT);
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
    h.run(|encoder| layer.inject(encoder, &[Dab { center: [256., 256.], radii: [90.; 2], rotation: [1., 0.], hardness: 1., water: 0.6, absorbance: [0.8, 0.8, 0.8], pickup: 1., flow: 0.6 }]));
    h.steps(&mut layer, 0..45, Rate::Sixty, Look::default());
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
    h.run(|encoder| layer.inject(encoder, &stroke([60., 60.], [450., 420.], 60.)));
    h.assert_mobile_water_fits(&layer, &tiles);
    let before = h.totals(&layer, &tiles);
    h.steps(&mut layer, 0..600, Rate::Sixty, Look { drying: 0., rewet_lift: 0., ..Look::default() });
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
    h.set_tile(&layer, [1, 0], |[x, _]| if x == 64 { prewet(0.6, 0.3) } else { prewet(0., 0.) });
    h.steps(&mut layer, 0..60, Rate::Sixty, TRANSPORT);
    let cells = h.tile_rgba(&layer, 0, [1, 0]);
    assert!(cells.iter().enumerate().all(|(i, c)| i % 64 == 0 || c[0] == 0.), "water left the document");
    let total: f32 = tiles.iter().flat_map(|&t| h.tile_rgba(&layer, 0, t)).map(|c| c[0]).sum();
    assert!((total - 0.6 * 64.).abs() < 60. * 2f32.powi(-24) * 0.6 * 64., "{total}");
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
        h.run(|encoder| layer.inject(encoder, &[Dab { center: [130., 130.], radii: [90.; 2], rotation: [1., 0.], hardness: 1., water, absorbance: [0.5; 3], pickup: 1., flow: 1. }]));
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
    h.run(|encoder| layer.inject(encoder, &[
        Dab { center: [100., 100.], radii: [0.3; 2], rotation: [1., 0.], hardness: 1., water: 0.6, absorbance: [3.; 3], pickup: 1., flow: 1. },
        Dab { center: [100., 100.], radii: [60.; 2], rotation: [1., 0.], hardness: 1., water: 0.6, absorbance: [3.; 3], pickup: 1., flow: 0. },
    ]));
    assert!(h.tile_field(&layer, 0, [0, 0]).iter().all(|&b| b == 0));
    assert!(h.words(&layer, [0, 0]).iter().all(|&w| w == 0));
}

#[test]
fn the_extent_grows_into_wet_cells_only_on_growth_ticks() {
    let h = Harness::new(true);
    let mut layer = h.layer(&[[0, 0]]);
    h.set_tile(&layer, [0, 0], |[x, _]| Cell { word: 0, ..prewet(if x < 32 { 0.75 } else { 0. }, 0.) });
    h.run(|encoder| h.step(encoder, &mut layer, Tick { rate: Rate::Sixty, grow: false }, TRANSPORT));
    assert!(h.words(&layer, [0, 0]).iter().all(|&w| w == 0));
    assert!(f32::from_bits(h.activity(&layer, 0)[2]) < 1., "a step that grows nothing reports only its own change");
    h.run(|encoder| h.step(encoder, &mut layer, Tick { rate: Rate::Sixty, grow: true }, TRANSPORT));
    assert_eq!(f32::from_bits(h.activity(&layer, 0)[2]), 1., "growth reports its tile as changed");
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
        h.steps(&mut layer, 0..6, Rate::Sixty, Look::default());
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
    for &tile in &tiles { h.set_tile(&layer, tile, |cell| if cell == [63, 63] { prewet(0.6, 0.2) } else { prewet(0.5, 0.) }); }
    let fields = |layer: &WetLayer, tile| h.tile_rgba(layer, 0, tile).into_iter().zip(h.tile_rgba(layer, 2, tile)).collect::<Vec<_>>();
    let before: Vec<_> = tiles.iter().map(|&tile| fields(&layer, tile)).collect();
    h.steps(&mut layer, 0..1, Rate::Sixty, TRANSPORT);
    for ((&tile, before), borders) in tiles.iter().zip(before).zip([1 | 2 | 16, 4 | 2 | 32, 1 | 8 | 128, 0]) {
        let largest = fields(&layer, tile).into_iter().zip(before).map(|((state, deposit), (was, deposited))| {
            (0..4).map(|c| (state[c] - was[c]).abs() * if c == 0 { 0.35 / 0.3 } else { 1. }).chain((0..4).map(|c| (deposit[c] - deposited[c]).abs())).fold(0f32, f32::max)
        }).fold(0f32, f32::max);
        let [_, _, change, flags] = h.activity(&layer, layer.slot(tile).unwrap());
        assert_eq!((f32::from_bits(change), flags), (largest, borders), "tile {tile:?}");
    }
}

#[test]
fn an_epsilon_change_moves_the_bake_by_at_most_half_an_8_bit_step() {
    let h = Harness::new(false);
    let tiles = [[0, 0], [1, 0], [0, 1], [1, 1]];
    let baked = |change: f32| {
        let mut layer = h.layer(&tiles);
        for &tile in &tiles {
            h.set_tile(&layer, tile, |[x, y]| {
                let mut cell = painted(x as i32, y as i32);
                cell.state[0] += change * 0.3 / 0.35;
                for v in cell.state[1..].iter_mut().chain(&mut cell.deposit[..3]) { *v += change; }
                cell
            });
        }
        tiles.map(|tile| bake_page(&h, &mut layer, tile))
    };
    let (before, after) = (baked(0.), baked(super::wet::EPSILON));
    let moved = before.iter().flatten().zip(after.iter().flatten()).flat_map(|(a, b)| (0..4).map(move |c| (a[c] - b[c]).abs())).fold(0f32, f32::max);
    assert!(moved * 255. <= 0.5, "an epsilon change moved the bake by {} 8-bit steps", moved * 255.);
}

fn front(h: &Harness, layer: &WetLayer, tiles: &[[u32; 2]]) -> f32 {
    let mut columns = vec![0f32; tiles.len() * 64];
    for (i, &tile) in tiles.iter().enumerate() {
        for (j, v) in h.tile_rgba(layer, 0, tile).into_iter().enumerate() { columns[i * 64 + j % 64] += v[1] / v[0].max(1e-5) / 64.; }
    }
    (columns.iter().rposition(|&c| c > 0.1).unwrap_or(0) as f32 + 0.5) * 4. - 160.
}

#[test]
fn every_rate_moves_the_dye_front_as_the_calibrated_prototype_does() {
    let h = Harness::new(false);
    let tiles = [[0, 0], [1, 0], [2, 0]];
    let oracle = [(Rate::Sixty, [6., 6., 10., 18.]), (Rate::Thirty, [6., 6., 10., 18.]), (Rate::FortyFive, [6., 6., 10., 18.]),
        (Rate::Ninety, [6., 6., 10., 18.]), (Rate::OneTwenty, [6., 6., 10., 14.])];
    for (rate, expected) in oracle {
        let mut layer = h.layer(&tiles);
        for &tile in &tiles { h.set_tile(&layer, tile, |[x, _]| if x < 40 { prewet(0.75, 0.75) } else { prewet(0.45, 0.) }); }
        let mut done = 0;
        let seen: Vec<f32> = [0.25f32, 0.5, 1., 2.].iter().map(|seconds| {
            let target = (seconds * rate.per_second() as f32).round() as u64;
            h.steps(&mut layer, done..target, rate, TRANSPORT);
            done = target;
            front(&h, &layer, &tiles)
        }).collect();
        for (a, b) in seen.iter().zip(expected) { assert!((a - b).abs() <= 4., "{rate:?}: {seen:?} vs {expected:?}"); }
    }
}

#[test]
fn the_timeline_runs_due_steps_and_drops_what_it_cannot_catch_up() {
    let ms = 1_000_000u64;
    let mut timeline = Timeline::default();
    timeline.switch_rate(Rate::OneTwenty);
    assert_eq!(timeline.rate(), Rate::OneTwenty);
    assert_eq!(timeline.due(5_000 * ms), 0);
    timeline.start(1_000 * ms);
    timeline.start(1_003 * ms);
    assert_eq!(timeline.seal(), Some(1_000 * ms));
    assert_eq!(timeline.due(1_008 * ms), 0);
    assert_eq!(timeline.next_due(), Some(1_000 * ms + 8_333_334));
    assert_eq!({ timeline }.due(1_000 * ms + 8_333_333), 0);
    assert_eq!(timeline.due(1_017 * ms), 2);
    for grow in [true, false] {
        assert_eq!(timeline.tick(), Tick { rate: Rate::OneTwenty, grow });
        timeline.advance();
    }
    assert_eq!(timeline.seal(), Some(1_016_666_667));
    assert_eq!(timeline.due(1_017 * ms), 0);
    assert_eq!(timeline.due(2_000 * ms), 2);
    assert_eq!(timeline.seal(), Some(1_983_333_334));
    timeline.advance();
    timeline.advance();
    assert_eq!(timeline.due(2_000 * ms), 0);
    assert_eq!(timeline.paper(), 4 * 3, "four steps at 120 Hz");
    timeline.stop();
    timeline.switch_rate(Rate::Ninety);
    timeline.start(3_000 * ms);
    assert_eq!((timeline.tick(), timeline.paper()), (Tick { rate: Rate::Ninety, grow: false }, 4 * 3));
    assert_eq!(timeline.due(3_012 * ms), 1);
}

#[test]
fn each_step_is_due_at_the_instant_the_timeline_names() {
    for rate in [Rate::Thirty, Rate::FortyFive, Rate::Sixty, Rate::Ninety, Rate::OneTwenty] {
        let mut timeline = Timeline::default();
        timeline.switch_rate(rate);
        timeline.start(7);
        for _ in 0..rate.per_second() {
            let due = timeline.next_due().unwrap();
            assert_eq!({ timeline }.due(due - 1), 0, "{rate:?}");
            assert_eq!(timeline.due(due), 1, "{rate:?}");
            timeline.advance();
        }
        assert_eq!(timeline.seal(), Some(1_000_000_007));
    }
}

#[test]
fn switching_rate_keeps_paper_time_and_the_growth_schedule() {
    let mut timeline = Timeline::default();
    timeline.start(0);
    assert_eq!(timeline.due(34_000_000), 2);
    for _ in 0..2 { timeline.advance(); }
    let unchanged = timeline;
    timeline.switch_rate(Rate::Sixty);
    assert_eq!(timeline, unchanged);
    timeline.switch_rate(Rate::Thirty);
    assert_eq!(timeline.seal(), Some(33_333_334));
    assert_eq!(timeline.paper(), unchanged.paper());
    let ticks: Vec<Tick> = (0..3).map(|_| { let tick = timeline.tick(); timeline.advance(); tick }).collect();
    assert_eq!(ticks.iter().map(|t| (t.rate, t.grow)).collect::<Vec<_>>(), [(Rate::Thirty, false), (Rate::Thirty, true), (Rate::Thirty, false)]);
    assert_eq!(timeline.next_due(), Some(33_333_334 + 133_333_334));
}

#[test]
fn growth_comes_every_fifteenth_of_a_second_of_paper_time_at_every_rate() {
    for rate in [Rate::Sixty, Rate::Ninety, Rate::OneTwenty] {
        let mut timeline = Timeline::default();
        timeline.switch_rate(rate);
        let grown: Vec<u64> = (0..u64::from(rate.per_second())).filter(|_| { let grow = timeline.tick().grow; timeline.advance(); grow }).collect();
        let interval = u64::from(rate.per_second() / 15);
        assert_eq!(grown, (0..15).map(|i| i * interval).collect::<Vec<_>>(), "{rate:?}");
    }
}

struct Scene<'a> { cells: &'a dyn Fn(i32, i32) -> Cell, codes: &'a dyn Fn(i32, i32) -> u32, paper: &'a dyn Fn(i32, i32) -> f32, size: [i32; 2] }

fn paint_oracle(scene: &Scene, pixel: [i32; 2], base: [f32; 4]) -> [f32; 4] {
    let position = [(pixel[0] as f32 + 0.5) / 4. - 0.5, (pixel[1] as f32 + 0.5) / 4. - 0.5];
    let o = position.map(f32::floor);
    let f = [position[0] - o[0], position[1] - o[1]];
    let (mut state, mut deposit, mut norm, mut heights) = ([0f32; 4], [0f32; 3], 0f32, 0f32);
    for (dx, dy, weight) in [(0, 0, (1. - f[0]) * (1. - f[1])), (1, 0, f[0] * (1. - f[1])), (0, 1, (1. - f[0]) * f[1]), (1, 1, f[0] * f[1])] {
        let (x, y) = (o[0] as i32 + dx, o[1] as i32 + dy);
        if !(0..scene.size[0]).contains(&x) || !(0..scene.size[1]).contains(&y) { continue; }
        let c = (scene.cells)(x, y);
        for i in 0..4 { state[i] += weight * c.state[i]; }
        for i in 0..3 { deposit[i] += weight * c.deposit[i]; }
        let cover = weight * (c.word.count_ones() + (c.word & 0xAAAA_AAAA).count_ones()) as f32 / 48.;
        norm += cover;
        heights += cover * (1. - ((scene.codes)(x, y) & 255) as f32 / 255.);
    }
    let gran_cell = 1. + 0.7 * (0.5 - heights / norm.max(1e-6));
    let gran_pixel = 1. + 0.7 * (0.5 - (scene.paper)(pixel[0], pixel[1]));
    let own = (scene.cells)(pixel[0] / 4, pixel[1] / 4).word;
    let mask = ((own >> (2 * ((pixel[1] % 4) * 4 + pixel[0] % 4))) & 3) as f32 / 3.;
    let gain = (mask / norm.max(0.05)).clamp(0., 16.);
    let t: [f32; 3] = std::array::from_fn(|i| (-(deposit[i] * gain * gran_pixel / gran_cell.max(1e-3)
        + state[i + 1] * gain * (1. + 0.35 * (state[0] / 0.3).clamp(0., 1.)))).exp());
    let minimum = t[0].min(t[1]).min(t[2]);
    let clear = 1. - base[3];
    [base[0] * t[0] + clear * (t[0] - minimum), base[1] * t[1] + clear * (t[1] - minimum), base[2] * t[2] + clear * (t[2] - minimum), base[3] + clear * (1. - minimum)]
}

fn painted(x: i32, y: i32) -> Cell {
    Cell {
        state: [0.05 + 0.04 * ((x * 7 + y * 3) % 11) as f32, 0.02 * (x % 5) as f32, 0.03 * (y % 4) as f32, 0.01 * ((x + y) % 7) as f32],
        pops: [0.; 4],
        deposit: [0.05 * ((x * 3 + y) % 9) as f32, 0.02 * ((y * 5) % 7) as f32, 0.04 * (x % 3) as f32, 0.],
        word: [u32::MAX, 0x5555_5555, 0, 0xAAAA_0F0F][((x + 2 * y) % 4) as usize],
    }
}

fn base_of(x: u32, y: u32) -> [f32; 4] { let a = ((x * 13 + y * 7) % 17) as f32 / 16.; [0.3 * a, 0.5 * a, 0.2 * a, a] }

fn bake_page(h: &Harness, layer: &mut WetLayer, tile: [u32; 2]) -> Vec<[f32; 4]> {
    let base = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
    upload_page(&h.r, &base, &(0..PAGE_SIZE * PAGE_SIZE).flat_map(|i| base_of(i % PAGE_SIZE, i / PAGE_SIZE)).flat_map(f32::to_le_bytes).collect::<Vec<u8>>());
    let out = page_texture(&h.r, wgpu::TextureFormat::Rgba32Float);
    h.run(|encoder| layer.bake(encoder, tile, Some(&base.create_view(&Default::default())), &out.create_view(&Default::default()), Finish::default()));
    float_pixels(&h.r, &out)
}

fn bake_bits(h: &Harness, layer: &mut WetLayer, tile: [u32; 2], base: Option<&wgpu::TextureView>, out: (&wgpu::Texture, &wgpu::TextureView), finish: Finish)
    -> Vec<[u32; 4]> {
    let seed: Vec<u8> = std::iter::repeat_n([0.25f32, 0.5, 0.75, 1.], (PAGE_SIZE * PAGE_SIZE) as usize).flatten().flat_map(f32::to_le_bytes).collect();
    upload_page(&h.r, out.0, &seed);
    h.run(|encoder| layer.bake(encoder, tile, base, out.1, finish));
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
    h.run(|encoder| layer.prepare(encoder));
    let pages: Vec<_> = (0..5).map(|_| page_texture(&h.r, wgpu::TextureFormat::Rgba32Float).create_view(&Default::default())).collect();
    let passes = h.run(|encoder| {
        for serial in 0..2 { h.step(encoder, &mut layer, tick(serial, Rate::Sixty), Look::default()); }
        for (tile, out) in tiles.iter().zip(&pages[1..]) { layer.bake(encoder, *tile, Some(&pages[0]), out, Finish::default()); }
        encoder.pass_count()
    });
    assert_eq!(passes, 1, "two steps, a growth and four bakes");
}

#[test]
fn the_bake_lays_the_paint_function_over_the_layer_across_seams_on_varying_paper() {
    let h = Harness::new(false);
    let tiles = [[0, 0], [1, 0], [0, 1], [1, 1]];
    let mut layer = h.layer(&tiles);
    for &tile in &tiles { h.set_tile(&layer, tile, |[x, y]| painted(x as i32, y as i32)); }
    let pages: Vec<Vec<[f32; 4]>> = tiles.iter().map(|&tile| bake_page(&h, &mut layer, tile)).collect();
    let codes: Vec<Vec<u32>> = tiles.iter().map(|&tile| h.link_codes(&layer, tile)).collect();
    for (codes, tile) in codes.iter().zip(tiles) {
        for (i, code) in codes.iter().enumerate() {
            let (x, y) = (tile[0] * 64 + i as u32 % 64, tile[1] * 64 + i as u32 / 64);
            let sum: u32 = (0..16).map(|p| u32::from(texel(((x * 4 + p % 4) % 64) as f32, ((y * 4 + p / 4) % 64) as f32))).sum();
            let exact = 255. - sum as f32 / 16.;
            let accepted = if exact.fract() == 0.5 { [exact.floor(), exact.ceil()] } else { [exact.round(); 2] };
            assert!(accepted.contains(&((code & 255) as f32)), "cell {x},{y}: code {} for {exact}", code & 255);
        }
    }
    let scene = Scene {
        cells: &painted,
        codes: &|x, y| codes[(y / 64 * 2 + x / 64) as usize][((y % 64) * 64 + x % 64) as usize],
        paper: &|x, y| f32::from(texel((x % 64) as f32, (y % 64) as f32)) / 255.,
        size: [128, 128],
    };
    for (page, tile) in pages.iter().zip(tiles) {
        for y in [0u32, 1, 3, 101, 254, 255] {
            for x in [0u32, 1, 2, 5, 130, 254, 255] {
                let expected = paint_oracle(&scene, [(tile[0] * 256 + x) as i32, (tile[1] * 256 + y) as i32], base_of(x, y));
                let got = page[(y * PAGE_SIZE + x) as usize];
                for c in 0..4 { assert!((got[c] - expected[c]).abs() < 2e-4, "tile {tile:?} pixel {x},{y}: {got:?} vs {expected:?}"); }
            }
        }
    }
}

#[test]
fn an_empty_or_excluded_neighbour_does_not_change_the_baked_paint() {
    let h = Harness::with_paper([512, 256], |x, _| if x < 256 { 255 } else { 0 });
    let edge = |[x, _]: [u32; 2]| if x == 63 { Cell { deposit: [1.; 4], ..prewet(0.2, 0.1) } } else { Cell { word: 0, ..prewet(0., 0.) } };
    let mut alone = h.layer(&[[0, 0]]);
    h.set_tile(&alone, [0, 0], edge);
    let before = bake_page(&h, &mut alone, [0, 0]);
    h.add(&mut alone, &[[1, 0]]);
    assert_eq!(bake_page(&h, &mut alone, [0, 0]), before);

    let white = Harness::with_paper([64, 64], |_, _| 255);
    let column = |x: i32, _: i32| if x == 64 { Cell { deposit: [1.; 4], ..prewet(0.2, 0.1) } } else { Cell { word: 0, ..prewet(0., 0.) } };
    let scene = Scene { cells: &column, codes: &|_, _| 0, paper: &|_, _| 1., size: [128, 64] };
    for extent in [[260, 256], [1 << 16, 256]] {
        let mut layer = white.layer_in(&[[0, 0], [1, 0]], extent);
        white.set_tile(&layer, [1, 0], |[x, y]| column(x as i32, y as i32));
        let page = bake_page(&white, &mut layer, [1, 0]);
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
    let half_wet = |[x, _]: [u32; 2]| Cell { word: 0, ..prewet(if x < 32 { 0.6 } else { 0. }, 0.3) };
    let mut alone = h.layer(&[[0, 0]]);
    let mut released = h.layer(&[[0, 0], [1, 0]]);
    h.set_tile(&alone, [0, 0], half_wet);
    h.set_tile(&released, [0, 0], half_wet);
    h.set_tile(&released, [1, 0], |_| prewet(0.75, 0.3));
    bake_page(&h, &mut released, [0, 0]);
    released.release([1, 0]);
    for layer in [&mut alone, &mut released] { h.steps(layer, 0..8, Rate::Sixty, TRANSPORT); }
    for field in 0..4 { assert_eq!(h.tile_field(&alone, field, [0, 0]), h.tile_field(&released, field, [0, 0]), "field {field}"); }
}

#[test]
fn a_closed_gate_keeps_pigment_and_an_open_one_takes_its_share() {
    for (sum_word, open) in [(0x6AAu32, false), (0xAAA, true)] {
        let h = Harness::new(true);
        let mut layer = h.layer(&[[0, 0]]);
        h.set_tile(&layer, [0, 0], |[x, y]| match (x, y) {
            (32, 32) => prewet(0.5, 0.5),
            (33, 32) => Cell { word: sum_word, ..prewet(0.5, 0.) },
            _ => prewet(0.5, 0.),
        });
        h.steps(&mut layer, 0..1, Rate::Sixty, TRANSPORT);
        let cells = h.tile_rgba(&layer, 0, [0, 0]);
        let kappa = 0.75 * (1. + 0.3 * ((127 >> 2) as f32 / 63. - 0.5));
        let share = (1. - kappa) * 0.5 / 6.;
        let received = cells[32 * 64 + 33][1];
        assert!(if open { (received - share).abs() < 1e-7 } else { received == 0. }, "gate open {open}: received {received}, share {share}");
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
    h.run(|encoder| for _ in 0..700 { layer.inject(encoder, &[dab]); });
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
    h.steps(&mut layer, 0..600, Rate::Sixty, Look { drying: 0., wet_edge: 0., rewet_lift: 0., ..Look::default() });
    let after = h.totals(&layer, &tiles);
    for c in 0..4 { assert!(((after[c] - before[c]) / before[c]).abs() < 600. * 2f64.powi(-24), "channel {c}: {before:?} -> {after:?}"); }
}

#[test]
fn a_full_core_dab_raises_only_the_documented_selected_levels() {
    let h = Harness::new(true);
    let tiles = [[0, 0], [1, 0]];
    let dab = Dab { center: [200., 128.], radii: [90.; 2], rotation: [1., 0.], hardness: 1., water: 0.6, absorbance: [0.5; 3], pickup: 1., flow: 1. };
    let mut whole = h.layer_in(&tiles, [258, 256]);
    h.run(|encoder| whole.inject(encoder, &[dab]));
    assert_eq!(h.words(&whole, [0, 0])[32 * 64 + 40], u32::MAX, "an unselected core inside the document fills every level");
    assert_eq!(h.tile_rgba(&whole, 0, [0, 0])[32 * 64 + 40][0], dab.water, "an unselected core inside the document takes the dab's water");
    assert_eq!(h.words(&whole, [1, 0])[32 * 64], 0x0F0F_0F0F, "the core across the document edge fills only its documented half");
    let header = [0u32, 0, 260, 256, 0, 2, 0, 0];
    let bytes: Vec<u8> = header.into_iter().chain(std::iter::repeat_n(0x8080_8080, 65 * 256)).flat_map(u32::to_le_bytes).collect();
    let selection = h.r.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents: &bytes, usage: wgpu::BufferUsages::STORAGE });
    let mut selected = h.layer_in(&tiles, [258, 256]);
    selected.select(Some(&selection));
    h.run(|encoder| selected.inject(encoder, &[dab]));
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
        h.run(|encoder| layer.inject(encoder, &[wash([200., 128.], 30.)]));
        h.steps(layer, 1..3, Rate::Sixty, FLOOD);
    }
    assert_eq!(quiet(&h, &mut skipping), slots[1..].iter().copied().collect(), "the sample sees water only in the painted tile");
    h.run(|encoder| full.sample(encoder));
    for layer in [&mut skipping, &mut full] { h.steps(layer, 3..5, Rate::Sixty, FLOOD); }
    assert_eq!(skipping.growing.listed(), slots, "the first growth tick that proves tiles dry still grows them");
    assert_eq!(mirrored(&skipping), slots[2..].iter().copied().collect(), "the first growth tick proves the three far tiles dry");
    same(&skipping, &full, 4);
    let before = h.words(&full, [3, 0]);
    for layer in [&mut skipping, &mut full] { h.run(|encoder| layer.inject(encoder, &[Dab { water: 1., flow: 1., ..wash([4.5 * 256., 128.], 110.) }])); }
    for serial in 5..41 {
        for layer in [&mut skipping, &mut full] { h.steps(layer, serial..serial + 1, Rate::Sixty, FLOOD); }
        if !tick(serial, Rate::Sixty).grow { continue; }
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
        h.run(|encoder| layer.inject(encoder, &[Dab { water: 1., flow: 1., ..wash([128., 128.], 60.) }]));
    }
    let painted = h.words(&full, [0, 0]);
    for layer in [&mut skipping, &mut full] {
        h.steps(layer, 1..5, Rate::Sixty, FLOOD);
        h.steps(layer, 5..7, Rate::Sixty, PARCHING);
        h.run(|encoder| layer.sample(encoder));
        h.steps(layer, 7..8, Rate::Sixty, PARCHING);
    }
    assert!(h.words(&full, [0, 0]) != painted, "the wash grows before it dries");
    assert_eq!(quiet(&h, &mut skipping), [slot].into(), "the wash has dried by the sample");
    h.run(|encoder| full.sample(encoder));
    for serial in 8..13 {
        for layer in [&mut skipping, &mut full] { h.steps(layer, serial..serial + 1, Rate::Sixty, PARCHING); }
        if !tick(serial, Rate::Sixty).grow { continue; }
        assert!(h.padded(&skipping, [0, 0]) == h.padded(&full, [0, 0]), "tick {serial}");
        assert_eq!(skipping.growing.listed(), if serial == 8 { vec![slot] } else { vec![] }, "the dry tile grows at tick 8 and is left out at tick {serial}");
        assert_eq!(mirrored(&skipping), [slot].into(), "the dry tile is proved dry at tick {serial}");
    }
    for layer in [&mut skipping, &mut full] { h.run(|encoder| layer.inject(encoder, &[wash([128., 128.], 30.)])); }
    let before = crate::test_support::PassCounts::snapshot();
    for layer in [&mut skipping, &mut full] { h.steps(layer, 13..17, Rate::Sixty, PARCHING); }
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
        h.run(|encoder| layer.inject(encoder, &[Dab { water: 1., flow: 1., ..wash([128., 128.], 60.) }]));
        h.steps(layer, 1..5, Rate::Sixty, FLOOD);
        h.steps(layer, 5..7, Rate::Sixty, PARCHING);
        h.run(|encoder| layer.sample(encoder));
        h.steps(layer, 7..8, Rate::Sixty, PARCHING);
    }
    assert_eq!(quiet(&h, &mut skipping), [dried, inked].into(), "both tiles are dry by the sample");
    h.run(|encoder| full.sample(encoder));
    let same = |skipping: &WetLayer, full: &WetLayer, serial: u64| for tile in tiles {
        assert!(h.padded(skipping, tile) == h.padded(full, tile), "tile {tile:?} after tick {serial}");
    };
    for layer in [&mut skipping, &mut full] {
        h.run(|encoder| layer.inject(encoder, &[wash([2.5 * 256., 128.], 30.)]));
        h.steps(layer, 8..13, Rate::Sixty, PARCHING);
    }
    same(&skipping, &full, 12);
    assert_eq!(skipping.growing.listed(), [inked], "tick 12 leaves out the tile tick 8 grew in the same submission");
    for layer in [&mut skipping, &mut full] { h.steps(layer, 13..17, Rate::Sixty, PARCHING); }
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
        h.run(|encoder| layer.inject(encoder, &[Dab { water: 1., flow: 1., ..wash([128., 128.], 60.) }]));
        h.steps(layer, 1..3, Rate::Sixty, FLOOD);
    }
    assert_eq!(quiet(&h, &mut skipping), [dry].into(), "the first sample sees water only in the painted tile");
    h.run(|encoder| full.sample(encoder));
    for layer in [&mut skipping, &mut full] { h.steps(layer, 3..5, Rate::Sixty, FLOOD); }
    assert_eq!((skipping.growing.listed().to_vec(), mirrored(&skipping)), (vec![drying, dry], [dry].into()), "tick 4 proves only the unpainted tile dry");
    for layer in [&mut skipping, &mut full] {
        h.steps(layer, 5..7, Rate::Sixty, PARCHING);
        h.run(|encoder| layer.sample(encoder));
        h.steps(layer, 7..8, Rate::Sixty, PARCHING);
    }
    assert_eq!(quiet(&h, &mut skipping), [drying, dry].into(), "the wash has dried by the second sample");
    h.run(|encoder| full.sample(encoder));
    for (layer, skips) in [(&mut skipping, true), (&mut full, false)] {
        h.run(|encoder| {
            h.step(encoder, layer, tick(8, Rate::Sixty), PARCHING);
            if skips { assert_eq!(layer.growing.listed(), [drying], "tick 8 grows only the tile that dried since tick 4"); }
            layer.inject(encoder, &[wash([2.5 * 256., 128.], 30.)]);
            for serial in 9..13 { h.step(encoder, layer, tick(serial, Rate::Sixty), PARCHING); }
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
        h.run(|encoder| layer.inject(encoder, &[Dab { water: 1., flow: 1., ..wash([128., 128.], 60.) }]));
        h.steps(layer, 1..5, Rate::Sixty, FLOOD);
        h.steps(layer, 5..7, Rate::Sixty, PARCHING);
        h.run(|encoder| layer.sample(encoder));
        h.steps(layer, 7..8, Rate::Sixty, PARCHING);
    }
    assert_eq!(quiet(&h, &mut skipping), [dried, inked].into(), "both tiles are dry by the sample");
    h.run(|encoder| full.sample(encoder));
    for layer in [&mut skipping, &mut full] {
        h.steps(layer, 8..9, Rate::Sixty, PARCHING);
        h.run(|encoder| layer.inject(encoder, &[wash([2.5 * 256., 128.], 30.)]));
    }
    assert_eq!(skipping.growing.listed(), [dried, inked], "tick 8 grows both tiles it first proves dry");
    let phase = skipping.phase();
    let mut abandoned = CommandEncoder::new(&h.r.device, &Default::default());
    for serial in 9..13 { h.step(&mut abandoned, &mut skipping, tick(serial, Rate::Sixty), PARCHING); }
    assert_eq!(skipping.growing.listed(), [inked], "the abandoned tick 12 grows only the tile the dab wet");
    drop(abandoned);
    skipping.set_phase(phase);
    for layer in [&mut skipping, &mut full] { h.steps(layer, 9..13, Rate::Sixty, PARCHING); }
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
        h.run(|encoder| layer.inject(encoder, &[Dab { water: 1., flow: 1., ..wash([2.5 * 256., 128.], 60.) }]));
        h.steps(layer, 1..3, Rate::Sixty, FLOOD);
    }
    assert_eq!(quiet(&h, &mut skipping), [dry].into(), "the sample sees water only in the painted tile");
    h.run(|encoder| full.sample(encoder));
    for layer in [&mut skipping, &mut full] { h.steps(layer, 3..9, Rate::Sixty, FLOOD); }
    assert_eq!(skipping.growing.listed(), [wet], "tick 8 leaves out the tile tick 4 proved dry");
    let saved = skipping.clone();
    let mut abandoned = CommandEncoder::new(&h.r.device, &Default::default());
    skipping.inject(&mut abandoned, &[wash([128., 128.], 30.)]);
    for serial in 9..13 { h.step(&mut abandoned, &mut skipping, tick(serial, Rate::Sixty), FLOOD); }
    assert_eq!(skipping.growing.listed(), [dry, wet], "the abandoned tick 12 also grows the tile its dab wet");
    drop(abandoned);
    skipping = saved;
    for layer in [&mut skipping, &mut full] { h.steps(layer, 9..13, Rate::Sixty, FLOOD); }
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
        h.run(|encoder| layer.inject(encoder, &[Dab { water: 1., flow: 1., ..wash([128., 128.], 60.) }]));
        h.steps(layer, 1..5, Rate::Sixty, FLOOD);
        h.steps(layer, 5..7, Rate::Sixty, PARCHING);
        h.run(|encoder| layer.sample(encoder));
        h.steps(layer, 7..8, Rate::Sixty, PARCHING);
    }
    let taken = skipping.steps();
    let readback = h.run(|encoder| skipping.sample(encoder).0);
    h.run(|encoder| full.sample(encoder));
    for layer in [&mut skipping, &mut full] { h.run(|encoder| layer.inject(encoder, &[Dab { water: 1., flow: 1., ..wash([128., 128.], 60.) }])); }
    assert_eq!(h.mapped(&readback)[slot as usize * 16..][..4], [0; 4], "the wash has dried by the sample");
    readback.unmap();
    skipping.observe(taken);
    skipping.quiet(slot);
    for serial in 8..13 {
        for layer in [&mut skipping, &mut full] { h.steps(layer, serial..serial + 1, Rate::Sixty, FLOOD); }
        if !tick(serial, Rate::Sixty).grow { continue; }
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
    let look = Look { rim_seconds: 0.25, ..Look::default() };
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
            [9, 80] => Cell { state: [0.5, 0.4, 0.1, 0.], pops: [0.12, 0., 0., 0.], deposit: [0.; 4], word: u32::MAX },
            [20, 79] => Cell { state: [0.5, 0.1, 0.4, 0.], pops: [0., 0.12, 0., 0.], deposit: [0.; 4], word: u32::MAX },
            [31, 80] => Cell { state: [0.5, 0., 0.1, 0.4], pops: [0., 0., 0.12, 0.], deposit: [0.; 4], word: u32::MAX },
            [40, 81] => Cell { state: [0.5, 0.3, 0.3, 0.1], pops: [0., 0., 0., 0.12], deposit: [0.; 4], word: u32::MAX },
            [10, 80] | [20, 80] | [30, 80] | [40, 80] => Cell { word: u32::MAX, ..empty },
            _ if x < 16 && y < 16 => empty,
            _ if (20..36).contains(&x) && y < 16 => Cell { deposit: [0.4, 0.25, 0.1, 0.], word: u32::MAX, ..empty },
            _ if (48..64).contains(&x) && y < 16 => Cell { deposit: [0.3, 0.15, 0.05, 0.8], word: u32::MAX, ..empty },
            _ if (70..86).contains(&x) && y < 16 => Cell { state: [0., 0.35, 0.2, 0.1], deposit: [0.1, 0.05, 0.02, 0.], word: u32::MAX, ..empty },
            _ if (56..72).contains(&x) && (56..72).contains(&y) => prewet(0.55, 0.4),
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
            for layer in [&mut fast, &mut full] { h.steps(layer, range.clone(), Rate::Sixty, look); }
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
        let rim_cell = h.tile_rgba(&fast, 2, [0, 0])[10 * 64 + 50];
        assert!(rim_cell[3] < 0.75 && rim_cell[3] > 0., "rim memory decays on dry cells: {rim_cell:?}");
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
        Cell { word, ..prewet(if wet { 0.75 } else { 0. }, if wet { 0.3 } else { 0. }) }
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
            for layer in [&mut fast, &mut reference] { h.steps(layer, serial..serial + 1, Rate::Sixty, FLOOD); }
            if tick(serial, Rate::Sixty).grow {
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

use super::flood::{CHUNK_NANOSECONDS, Chunks, Record};
use crate::{PipelineDevice, analysis_compute::buffer, bindings, compile, deferred::Deferred};
use std::{collections::HashMap, sync::Arc};
use wgpu::util::DeviceExt;

pub(super) const TILE: u32 = 16;
const TILE_PIXELS: u64 = 256;
const TAP_NANOSECONDS: f64 = 3.;
const PASS_NANOSECONDS: f64 = 200_000.;
const QUARTER: (u32, u32, u32) = (4, 1, 45);
const HALF: (u32, u32, u32) = (2, 2, 40);
const FULL: (u32, u32, u32) = (1, 2, 45);
const LAST_PASSES: u32 = 30;
const FAR_STEPS: [u32; 4] = [2, 5, 11, 23];
const COLORS_WEIGHT: f32 = 0.20;
const SHARPEN_WEIGHT: f32 = 0.60;
const OPEN_REACH: u32 = 2;
const DIRECT_SHRINK: u32 = 8;
const SMALL: u32 = 48;
const GROUP: u32 = 8;

const PAGE_ENTRIES: [&str; 4] = ["locate", "gather", "mark", "cover"];
const SOLVE_ENTRIES: [&str; 16] = [
    "shrink", "link", "carry", "try_pairs", "guide_sampled", "guide_kept", "guide_solid", "average", "begin", "move_along", "advance", "aim",
    "measure_first", "measure_length", "measure_turn", "keep",
];
const COLOR_ENTRIES: [&str; 5] = ["squeeze", "fill_start", "fill_sweep", "pair_start", "pair_sweep"];

#[derive(Clone, Copy, PartialEq)]
enum Slot {
    Uniform,
    Read,
    Write,
    Page,
    Painted,
}
struct Module {
    device: PipelineDevice,
    layout: bindings::Layout,
    entries: HashMap<&'static str, Deferred<wgpu::ComputePipeline>>,
    unused: Vec<wgpu::Buffer>,
    page: wgpu::TextureView,
}
impl Module {
    fn new(device: &PipelineDevice, label: &'static str, slots: &[(u32, Slot)], source: String, entries: impl IntoIterator<Item = &'static str>) -> Arc<Self> {
        let compute = wgpu::ShaderStages::COMPUTE;
        let layout = bindings::layout(device, label, &slots.iter().map(|&(binding, slot)| match slot {
            Slot::Uniform => bindings::buffer(binding, compute, wgpu::BufferBindingType::Uniform, false, None),
            Slot::Read | Slot::Write => bindings::buffer(binding, compute, wgpu::BufferBindingType::Storage { read_only: slot == Slot::Read }, false, None),
            Slot::Page => bindings::texture(binding, compute, false),
            Slot::Painted => bindings::storage_texture(binding, compute, wgpu::TextureFormat::Rgba32Float, wgpu::StorageTextureAccess::WriteOnly),
        }).collect::<Vec<_>>());
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(label),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let shader = Deferred::wgsl(device, label, source);
        Arc::new(Self {
            device: device.clone(),
            entries: entries.into_iter().map(|entry| (entry, Deferred::compute(device, entry, &pipeline_layout, &shader, entry))).collect(),
            unused: slots.iter().map(|_| buffer(device, 64, label)).collect(),
            page: page_texture(device, [1, 1], wgpu::TextureUsages::TEXTURE_BINDING).create_view(&Default::default()),
            layout,
        })
    }
    fn pass(self: &Arc<Self>, entry: &'static str, words: &[u32], bound: Vec<Option<Bound>>, groups: [u32; 2]) -> Pass {
        Pass { module: self.clone(), entry, words: words.into(), bound, groups }
    }
}
#[derive(Clone)]
enum Bound {
    Buffer(wgpu::Buffer),
    View(wgpu::TextureView),
}
pub(super) fn page_texture(device: &wgpu::Device, [width, height]: [u32; 2], usage: wgpu::TextureUsages) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("refine edge page"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba32Float,
        usage,
        view_formats: &[],
    })
}

pub(super) struct Pass {
    module: Arc<Module>,
    entry: &'static str,
    words: Vec<u32>,
    bound: Vec<Option<Bound>>,
    groups: [u32; 2],
}
impl Pass {
    pub(super) fn encode(&self, encoder: &mut crate::submission::CommandEncoder) {
        let Module { device, layout, entries, unused, .. } = &*self.module;
        let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(self.entry),
            contents: self.words.iter().flat_map(|word| word.to_ne_bytes()).collect::<Vec<_>>().as_slice(),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let bound = self.bound.iter().zip(unused).map(|(bound, unused)| match bound {
            Some(Bound::Buffer(buffer)) => buffer.as_entire_binding(),
            Some(Bound::View(view)) => wgpu::BindingResource::TextureView(view),
            None => unused.as_entire_binding(),
        });
        let group = bindings::group(device, self.entry, layout, std::iter::once(uniform.as_entire_binding()).chain(bound));
        let pass = encoder.compute_pass();
        pass.set_pipeline(&entries[self.entry]);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(self.groups[0], self.groups[1], 1);
    }
}

pub(in super::super) struct Pipelines {
    pages: Arc<Module>,
    paint: Arc<Module>,
    solve: Arc<Module>,
    colors: Arc<Module>,
}
impl Pipelines {
    pub(super) fn new(device: &PipelineDevice) -> Self {
        use Slot::*;
        let grid = include_str!("grid.wgsl");
        let solid = include_str!("solid.wgsl");
        let working = crate::working_color::shader(device);
        let pages = [&working, grid, solid, crate::selection_clip::addressing_wgsl(), include_str!("pages.wgsl")].join("\n");
        Self {
            pages: Module::new(device, "refine edge pages", &[(0, Uniform), (1, Write), (2, Read), (3, Read), (4, Write), (5, Page)], pages.clone(), PAGE_ENTRIES),
            paint: Module::new(device, "refine edge colors", &[(0, Uniform), (3, Read), (4, Read), (5, Painted)], pages, ["paint"]),
            solve: Module::new(device, "refine edge solve",
                &[(0, Uniform), (1, Write), (2, Write), (3, Read), (4, Write)],
                [grid, solid, include_str!("solve.wgsl")].join("\n"), SOLVE_ENTRIES),
            colors: Module::new(device, "refine edge solid colors", &[(0, Uniform), (1, Read), (2, Write), (3, Write), (4, Write)],
                include_str!("colors.wgsl").into(), COLOR_ENTRIES),
        }
    }
    pub(super) fn needs(&self) -> compile::Needs {
        compile::Needs { compute: [&self.pages, &self.paint, &self.solve, &self.colors].iter().flat_map(|module| module.entries.values().cloned()).collect(), ..Default::default() }
    }
}

#[derive(Clone, Copy, Default)]
struct Params {
    size: [u32; 2],
    wide: u32,
    list: u32,
    first: [u32; 2],
    open_tiles: u32,
    dense: bool,
    source_size: [u32; 2],
    source_wide: u32,
    source_dense: bool,
    crop: [u32; 4],
    page: [u32; 4],
    steps: [u32; 4],
    step_count: u32,
    reach: u32,
    vector: u32,
    weight: f32,
    solid_start: u32,
    start: u32,
    source_start: u32,
}
impl Params {
    fn words(&self) -> [u32; 32] {
        let ([w, h], [x, y], [sw, sh]) = (self.size, self.first, self.source_size);
        let mut words = [0; 32];
        words[..12].copy_from_slice(&[w, h, self.wide, self.list, x, y, self.open_tiles, u32::from(self.dense), sw, sh, self.source_wide, u32::from(self.source_dense)]);
        for (words, values) in words[12..].as_chunks_mut::<4>().0.iter_mut().zip([
            self.crop, self.page, self.steps, [self.step_count, self.reach, self.vector, self.weight.to_bits()], [self.solid_start, self.start, self.source_start, 0],
        ]) {
            *words = values;
        }
        words
    }
}

pub(super) struct TileSet {
    wide: u32,
    list: u32,
    open: u32,
    stored: u32,
    words: Vec<u32>,
}
impl TileSet {
    pub(super) fn new(size: [u32; 2], crop: [u32; 2], open: &[[u32; 4]], margin: u32) -> Self {
        let [wide, high] = size.map(|side| side.div_ceil(TILE));
        let mut near = vec![0u8; (wide * high) as usize];
        for bounds in open {
            for (reach, level) in [(OPEN_REACH, 2), (margin, 1)] {
                if reach == 0 { continue; }
                let span = |axis: usize| {
                    let at = |v: u32| u64::from(v) * u64::from(size[axis]);
                    let low = (at(bounds[axis]) / u64::from(crop[axis])) as u32;
                    let high = at(bounds[axis + 2]).div_ceil(u64::from(crop[axis])) as u32;
                    low.saturating_sub(reach) / TILE..(high + reach).min(size[axis]).div_ceil(TILE)
                };
                for y in span(1) {
                    for x in span(0) {
                        let tile = &mut near[(y * wide + x) as usize];
                        *tile = (*tile).max(level);
                    }
                }
            }
        }
        let listed: Vec<u32> = [2, 1].into_iter().flat_map(|level| near.iter().enumerate().filter(move |(_, near)| **near == level).map(|(at, _)| at as u32)).collect();
        let mut words = vec![0; near.len()];
        for (tile, &at) in listed.iter().enumerate() { words[at as usize] = tile as u32 + 1; }
        let list = words.len() as u32;
        words.extend(listed.iter().map(|at| (at % wide) | ((at / wide) << 16)));
        words.resize(words.len().next_multiple_of(4), 0);
        Self { wide, list, open: near.iter().filter(|near| **near == 2).count() as u32, stored: listed.len() as u32, words }
    }
    pub(super) fn solver_bytes(&self) -> u64 { u64::from(self.open) * (TILE_PIXELS * (48 + 32) + 4) + 16 }
    pub(super) fn largest_buffer(&self) -> u64 { self.picture_bytes().max(u64::from(self.open) * TILE_PIXELS * 48) }
    pub(super) fn picture_bytes(&self) -> u64 { u64::from(self.stored) * TILE_PIXELS * 16 + self.words.len() as u64 * 4 }
}

pub(super) struct Grid {
    size: [u32; 2],
    dense: bool,
    pixels: wgpu::Buffer,
    set: TileSet,
    tiles: wgpu::Buffer,
}
impl Grid {
    pub(super) fn new(device: &PipelineDevice, size: [u32; 2], set: TileSet, dense: bool) -> Self {
        let bytes = if dense { area(size) * 16 + set.words.len() as u64 * 4 } else { set.picture_bytes() };
        let tiles = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("refine edge tiles"),
            contents: set.words.iter().flat_map(|word| word.to_ne_bytes()).collect::<Vec<_>>().as_slice(),
            usage: wgpu::BufferUsages::COPY_SRC,
        });
        Self { size, dense, pixels: buffer(device, bytes, "refine edge picture"), set, tiles }
    }
    pub(super) fn list_tiles(&self, encoder: &mut crate::submission::CommandEncoder) {
        encoder.copy_buffer_to_buffer(&self.tiles, 0, &self.pixels, 0, self.tiles.size());
    }
    fn start(&self) -> u32 { self.set.words.len() as u32 / 4 }
    fn source(&self, params: Params) -> Params {
        Params { source_size: self.size, source_wide: self.set.wide, source_dense: self.dense, source_start: self.start(), ..params }
    }
    fn params(&self) -> Params {
        Params { start: self.start(), size: self.size, wide: self.set.wide, list: self.set.list, open_tiles: self.set.open, dense: self.dense, ..Default::default() }
    }
}
struct Solver {
    links: wgpu::Buffer,
    work: wgpu::Buffer,
    params: Params,
}
impl Solver {
    fn bound<'a>(&'a self, source: Option<&'a wgpu::Buffer>) -> [Option<&'a wgpu::Buffer>; 3] { [Some(&self.links), source, Some(&self.work)] }
}
pub(super) struct Solid {
    colors: wgpu::Buffer,
    start: u32,
    size: [u32; 2],
}

fn sizes([width, height]: [u32; 2]) -> Vec<[u32; 2]> {
    let levels = (f64::from(width.max(height)).log2().ceil() as u32).max(1);
    let side = |length: u32, level: u32| (f64::from(length).powf(f64::from(level) / f64::from(levels)).round_ties_even() as u32).max(1);
    (0..=levels).map(|level| [side(width, level), side(height, level)]).collect()
}
fn squeezed(size: [u32; 2], picture: [u32; 2]) -> bool { size != picture && (0..2).any(|axis| picture[axis] > size[axis] * DIRECT_SHRINK) }
fn area([width, height]: [u32; 2]) -> u64 { u64::from(width) * u64::from(height) }
struct ColorBytes {
    pyramid: u64,
    cells_start: u64,
    cells: u64,
}
impl ColorBytes {
    fn new(picture: [u32; 2]) -> Self {
        let sizes = sizes(picture);
        let cells_start = sizes.iter().filter(|&&size| squeezed(size, picture)).map(|size| area([size[0], picture[1]])).max().unwrap_or(0) * 3;
        Self {
            cells_start,
            pyramid: sizes.iter().map(|&size| area(size)).sum::<u64>() * 16,
            cells: cells_start * 16 + sizes.iter().filter(|&&size| size != picture).map(|&size| area(size)).max().unwrap_or(1) * 32,
        }
    }
}
fn shrunk_size(size: [u32; 2], scale: u32) -> [u32; 2] {
    size.map(|side| ((f64::from(side) / f64::from(scale)).round_ties_even() as u32).max(8))
}
/// Bytes a working picture keeps for the levels after it, and bytes only its solve holds.
pub(super) fn working_bytes(size: [u32; 2], crop: [u32; 2], open: &[[u32; 4]]) -> [u64; 2] {
    let colors = ColorBytes::new(size);
    let levels = [QUARTER, HALF, FULL].into_iter().map(|(scale, ..)| {
        let shrunk = shrunk_size(size, scale);
        TileSet::new(shrunk, crop, open, 0).solver_bytes() + if scale > 1 { area(shrunk) * 16 } else { 0 }
    });
    [area(size) * 16 + colors.pyramid, area(size) * 8 + colors.cells + colors.pyramid + levels.sum::<u64>()]
}

type Masks = [wgpu::Buffer; 2];
fn whole<'a>(buffers: impl IntoIterator<Item = Option<&'a wgpu::Buffer>>) -> Vec<Option<Bound>> {
    buffers.into_iter().map(|buffer| buffer.cloned().map(Bound::Buffer)).collect()
}

pub(super) struct Steps<'a> {
    pub(super) device: &'a PipelineDevice,
    pub(super) pipelines: &'a Pipelines,
    pub(super) chunks: &'a mut Chunks,
}
impl Steps<'_> {
    fn push(&mut self, pass: Pass, taps: f64) {
        self.chunks.op(|piece| {
            piece.record(move |encoder| pass.encode(encoder));
            PASS_NANOSECONDS + taps * TAP_NANOSECONDS
        });
    }
    fn sliced(&mut self, count: u32, taps: f64, pass: impl Fn(&Self, u32, u32) -> Pass) {
        let most = (((CHUNK_NANOSECONDS - PASS_NANOSECONDS) / (taps * TAP_NANOSECONDS)) as u32).clamp(1, u32::from(u16::MAX));
        for first in (0..count).step_by(most as usize) {
            let taken = most.min(count - first);
            let pass = pass(self, first, taken);
            self.push(pass, taps * f64::from(taken));
        }
    }

    fn push_tiles(&mut self, grid: &Grid) {
        let (tiles, pixels) = (grid.tiles.clone(), grid.pixels.clone());
        self.chunks.op(|piece| {
            piece.record(move |encoder| encoder.copy_buffer_to_buffer(&tiles, 0, &pixels, 0, tiles.size()));
            0.
        });
    }

    fn page_pass(&self, entry: &'static str, params: Params, grid: Option<&Grid>, masks: &Masks, [output, page]: [Option<Bound>; 2], groups: [u32; 2]) -> Pass {
        let pages = &self.pipelines.pages;
        let mut bound = whole([grid.map(|grid| &grid.pixels), Some(&masks[0]), Some(&masks[1])]);
        bound.extend([output, page.or_else(|| Some(Bound::View(pages.page.clone())))]);
        pages.pass(entry, &params.words(), bound, groups)
    }
    pub(super) fn located(&mut self, masks: &Masks, area: [u32; 4]) -> wgpu::Buffer {
        let size = [area[2], area[3]].map(|side| side.div_ceil(TILE));
        let output = buffer(self.device, u64::from(size[0]) * u64::from(size[1]) * 4, "refine edge open tiles");
        let groups = size.map(|side| side.div_ceil(GROUP));
        self.sliced(groups[1], f64::from(groups[0]) * 64. * 256. * 2., |steps, first, count| {
            let params = Params { size, first: [0, first], crop: area, ..Default::default() };
            steps.page_pass("locate", params, None, masks, [Some(Bound::Buffer(output.clone())), None], [groups[0], count])
        });
        output
    }
    pub(super) fn gathered(&self, grid: &Grid, masks: &Masks, crop: [u32; 4], page: [u32; 4], view: &wgpu::TextureView) -> Pass {
        let low: [u32; 2] = std::array::from_fn(|axis| (u64::from(page[axis]) * u64::from(grid.size[axis]) / u64::from(crop[axis + 2])) as u32);
        let high: [u32; 2] = std::array::from_fn(|axis| (u64::from(page[axis] + page[axis + 2]) * u64::from(grid.size[axis])).div_ceil(u64::from(crop[axis + 2])) as u32);
        let params = Params { first: low, crop, page, ..grid.params() };
        self.page_pass("gather", params, Some(grid), masks, [None, Some(Bound::View(view.clone()))], [0, 1].map(|axis| (high[axis] - low[axis]).div_ceil(GROUP)))
    }
    pub(super) fn marked(&mut self, grid: &Grid, masks: &Masks, crop: [u32; 4]) {
        let taps = 256. * 7. * f64::from(crop[2].div_ceil(grid.size[0])).powi(2);
        self.stored(grid, taps, |steps, first, groups| steps.page_pass("mark", Params { first, crop, ..grid.params() }, Some(grid), masks, [None, None], groups));
    }
    pub(super) fn covered(&mut self, grid: Option<&Grid>, masks: &Masks, crop: [u32; 4], extent: [u32; 2], output: &wgpu::Buffer) {
        let groups = [extent[0].div_ceil(4 * GROUP), extent[1].div_ceil(GROUP)];
        self.sliced(groups[1], f64::from(groups[0]) * 256. * 4., |steps, first, count| {
            let params = Params { first: [0, first], crop, page: [extent[0], extent[1], 0, 0], ..grid.map(Grid::params).unwrap_or_default() };
            steps.page_pass("cover", params, grid, masks, [Some(Bound::Buffer(output.clone())), None], [groups[0], count])
        });
    }
    pub(super) fn painted(&self, solid: &Solid, masks: &Masks, crop: [u32; 4], page: [u32; 2], view: &wgpu::TextureView) -> Pass {
        let params = Params { crop, page: [page[0], page[1], 0, 0], source_size: solid.size, solid_start: solid.start, ..Default::default() };
        let mut bound = whole([Some(&masks[1]), Some(&solid.colors)]);
        bound.push(Some(Bound::View(view.clone())));
        self.pipelines.paint.pass("paint", &params.words(), bound, [crate::PAGE_SIZE.div_ceil(GROUP); 2])
    }

    fn stored(&mut self, grid: &Grid, taps: f64, pass: impl Fn(&Self, [u32; 2], [u32; 2]) -> Pass) {
        if grid.dense {
            let [wide, high] = grid.size.map(|side| side.div_ceil(TILE));
            self.sliced(high, taps * f64::from(wide), |steps, first, count| pass(steps, [0, first], [wide, count]));
        } else {
            self.sliced(grid.set.stored, taps, |steps, first, count| pass(steps, [first, 0], [count, 1]));
        }
    }
    fn solve_pass(&self, entry: &'static str, params: Params, grid: &Grid, bound: [Option<&wgpu::Buffer>; 3], groups: [u32; 2]) -> Pass {
        let bound = whole([Some(&grid.pixels)].into_iter().chain(bound));
        self.pipelines.solve.pass(entry, &params.words(), bound, groups)
    }
    fn open(&mut self, entry: &'static str, params: Params, grid: &Grid, bound: [Option<&wgpu::Buffer>; 3], taps: f64) {
        self.sliced(grid.set.open, taps, |steps, first, count| {
            steps.solve_pass(entry, Params { first: [first, 0], ..params }, grid, bound, [count, 1])
        });
    }

    fn shrunk(&mut self, from: &Grid, scale: u32, open: &[[u32; 4]], crop: [u32; 2]) -> Grid {
        let size = shrunk_size(from.size, scale);
        let grid = Grid::new(self.device, size, TileSet::new(size, crop, open, 0), true);
        let params = from.source(grid.params());
        self.push_tiles(&grid);
        self.stored(&grid, 256. * 3. * f64::from(scale * scale), |steps, first, groups| {
            steps.solve_pass("shrink", Params { first, ..params }, &grid, [None, Some(&from.pixels), None], groups)
        });
        grid
    }
    fn linked(&mut self, grid: &Grid, scale: u32, reach: u32) -> Solver {
        let mut far: Vec<u32> = FAR_STEPS.map(|step| ((f64::from(step) / f64::from(scale)).round_ties_even() as u32).max(1)).into();
        far.dedup();
        let mut steps = [0; 4];
        steps[..far.len()].copy_from_slice(&far);
        let params = Params { steps, step_count: far.len() as u32, reach, ..grid.params() };
        let solver = Solver {
            links: buffer(self.device, (u64::from(grid.set.open) * TILE_PIXELS * 48).max(16), "refine edge links"),
            work: buffer(self.device, u64::from(grid.set.open) * (TILE_PIXELS * 32 + 4) + 16, "refine edge solve"),
            params,
        };
        self.open("link", params, grid, [Some(&solver.links), None, None], 256. * 65.);
        solver
    }
    fn paired(&mut self, grid: &Grid) -> wgpu::Buffer {
        let guide = buffer(self.device, area(grid.size) * 8, "refine edge guide");
        self.sliced(grid.set.open, 256. * 1500., |steps, first, count| {
            let params = Params { first: [first, 0], ..grid.params() };
            steps.solve_pass("try_pairs", params, grid, [None, None, Some(&guide)], [count, 1])
        });
        guide
    }
    fn carried(&mut self, grid: &Grid, solver: &Solver, from: Option<&Grid>) {
        let params = from.map_or(solver.params, |from| from.source(solver.params));
        self.open("carry", params, grid, solver.bound(from.map(|from| &from.pixels)), 256. * 10.);
    }
    fn guided(&mut self, grid: &Grid, solver: &Solver, from: &Grid, guide: &wgpu::Buffer) {
        let links = Some(&solver.links);
        if from.size == grid.size {
            self.open("guide_kept", solver.params, grid, [links, None, Some(guide)], 256. * 10.);
        } else {
            let taps = 256. * 3. * f64::from(from.size[0].div_ceil(grid.size[0])).powi(2);
            self.open("guide_sampled", from.source(solver.params), grid, [links, Some(&from.pixels), Some(guide)], taps);
        }
    }
    fn colored(&mut self, grid: &Grid, solver: &Solver, solid: &Solid) {
        let weight = if grid.dense { COLORS_WEIGHT } else { SHARPEN_WEIGHT };
        let params = Params { source_size: solid.size, solid_start: solid.start, weight, ..solver.params };
        self.open("guide_solid", params, grid, solver.bound(Some(&solid.colors)), 256. * 10.);
    }
    fn solved(&mut self, grid: &Grid, solver: &Solver, passes: u32) {
        let near = f64::from((2 * solver.params.reach + 1).pow(2));
        let far = f64::from(solver.params.step_count * 8);
        let average = 256. * (near + 8.);
        let applied = 256. * (near + 2.25 * far);
        self.open("average", solver.params, grid, solver.bound(None), average);
        self.open("begin", solver.params, grid, solver.bound(None), applied);
        self.measured("measure_first", grid, solver);
        let params = Params { vector: 2, ..solver.params };
        for _ in 0..passes {
            self.open("average", params, grid, solver.bound(None), average);
            self.open("move_along", params, grid, solver.bound(None), applied);
            self.measured("measure_length", grid, solver);
            self.open("advance", params, grid, solver.bound(None), 256. * 25.);
            self.measured("measure_turn", grid, solver);
            self.open("aim", params, grid, solver.bound(None), 256. * 10.);
        }
        self.open("keep", params, grid, solver.bound(None), 256. * 10.);
    }
    fn measured(&mut self, entry: &'static str, grid: &Grid, solver: &Solver) {
        let pass = self.solve_pass(entry, solver.params, grid, solver.bound(None), [1, 1]);
        self.push(pass, f64::from(grid.set.open));
    }

    fn solid(&mut self, grid: &Grid) -> Solid {
        let picture = grid.size;
        let sizes = sizes(picture);
        let bytes = ColorBytes::new(picture);
        let [guesses, colors] = ["refine edge guesses", "refine edge solid colors"].map(|label| buffer(self.device, bytes.pyramid, label));
        let cells = buffer(self.device, bytes.cells, "refine edge cells");
        let starts: Vec<u32> = sizes.iter().scan(0, |start, &size| Some(std::mem::replace(start, *start + area(size) as u32))).collect();
        let full = *starts.last().unwrap();
        let bound = whole([&grid.pixels, &cells, &guesses, &colors].map(Some));
        for filling in [true, false] {
            for (at, &size) in sizes.iter().enumerate() {
                let squeezed = squeezed(size, picture);
                let before = at.checked_sub(1).map_or(([0; 2], 0), |at| (sizes[at], starts[at]));
                let mut run = |entry, turn: u32, rows: [u32; 2], taps: f64| {
                    let groups = rows.map(|side| side.div_ceil(GROUP));
                    self.sliced(groups[1], f64::from(groups[0]) * 64. * taps, |steps, first, count| {
                        let words = [size[0], size[1], picture[0], picture[1], before.0[0], before.0[1], starts[at], before.1, full, turn, u32::from(squeezed), u32::from(filling), first, bytes.cells_start as u32, grid.start(), 0];
                        steps.pipelines.colors.pass(entry, &words, bound.clone(), [groups[0], count])
                    });
                };
                let shrink = [0, 1].map(|axis| f64::from(picture[axis]) / f64::from(size[axis]));
                if squeezed { run("squeeze", 0, [size[0], picture[1]], 7. * shrink[0]); }
                let averaged = 3. * if squeezed { shrink[1] } else { shrink[0] * shrink[1] };
                let small = size[0].max(size[1]) <= SMALL;
                let (start, sweep, sweeps) = if filling { ("fill_start", "fill_sweep", if small { 16 } else { 10 }) } else { ("pair_start", "pair_sweep", if small { 12 } else { 10 }) };
                run(start, 0, size, averaged + 12.);
                for turn in (0..sweeps).flat_map(|_| 0..2) { run(sweep, turn, size, if filling { 5. } else { 7. }); }
            }
        }
        Solid { colors, start: full, size: picture }
    }
    fn solved_level(&mut self, grid: &Grid, (scale, reach, passes): (u32, u32, u32), before: Option<&Grid>, working: &Grid, guide: &wgpu::Buffer) -> Solver {
        let solver = self.linked(grid, scale, reach);
        self.carried(grid, &solver, before);
        self.guided(grid, &solver, working, guide);
        self.solved(grid, &solver, passes);
        solver
    }
    pub(super) fn solved_quarter(&mut self, working: &Grid, open: &[[u32; 4]], crop: [u32; 2]) -> (wgpu::Buffer, Grid) {
        let guide = self.paired(working);
        let quarter = self.shrunk(working, QUARTER.0, open, crop);
        self.solved_level(&quarter, QUARTER, None, working, &guide);
        (guide, quarter)
    }
    pub(super) fn solved_working(&mut self, working: &Grid, (guide, quarter): (wgpu::Buffer, Grid), open: &[[u32; 4]], crop: [u32; 2]) -> Solid {
        let half = self.shrunk(working, HALF.0, open, crop);
        self.solved_level(&half, HALF, Some(&quarter), working, &guide);
        let solver = self.solved_level(working, FULL, Some(&half), working, &guide);
        let solid = self.solid(working);
        self.colored(working, &solver, &solid);
        self.solved(working, &solver, LAST_PASSES);
        solid
    }
    pub(super) fn sharpened(&mut self, grid: &Grid, from: &Grid, solid: &Solid) {
        let solver = self.linked(grid, 1, 2);
        self.carried(grid, &solver, Some(from));
        self.colored(grid, &solver, solid);
        self.solved(grid, &solver, LAST_PASSES);
    }
}

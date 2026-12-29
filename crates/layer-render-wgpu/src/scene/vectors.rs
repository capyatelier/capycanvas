use super::*;
use crate::vector::{Batch, Layer, Pool, tiles::{self, Frame, LevelGeometry, TILE}};
use layer_core::authored::{
    Affine64, PortableId, VectorHandle,
    text::StepList,
    vector::{
        DrawPlan, FillRule, ItemId, Paint, PaintEntry, PathGeometry, PathItem, PlanOp, Record, Slot,
        Style, VectorObject,
    },
};
use std::collections::{BTreeSet, HashMap, HashSet};

const CELL: f64 = 256.;
const CHUNK_TILES: i32 = 64;
const POOL_BYTES: u64 = 128 << 20;
const DERIVED_BYTES: usize = 256 << 20;
const MOTION_PIXELS: u64 = 4 << 20;
const DERIVE_TIME: std::time::Duration = std::time::Duration::from_millis(6);
const OUTLINE_TIME: std::time::Duration = std::time::Duration::from_millis(4);
type Colors = Arc<[[f32; 4]]>;
type DrawnPath = (Arc<LevelGeometry>, u32, Colors);
type DrawnUnit = (ItemId, DrawnPath);
type PreviewGeometry = ((usize, i32, [u64; 2], [u64; 6], [i32; 4]), Vec<DrawnPath>);
type ReplacementKey = (ItemId, i32);
struct Replacement { geometry: Arc<LevelGeometry>, base: Option<u32>, colors: Vec<[f32; 4]>, used: u64, path: PathItem, offset: [u64; 2], transform: [u64; 6], clip: [i32; 4] }
impl Replacement {
    fn derives(&self, path: &PathItem, offset: [u64; 2], transform: [u64; 6], clip: [i32; 4]) -> bool {
        Arc::ptr_eq(&self.path.geometry, &path.geometry) && self.path.fill_rule == path.fill_rule && self.offset == offset && self.transform == transform && self.clip == clip
            && (Arc::ptr_eq(&self.path.style, &path.style) || same_outline(&self.path.style, &path.style))
    }
}

#[derive(Clone)]
enum PlanItemKey {
    Path {
        geometry: Arc<PathGeometry>,
        style: Arc<Style>,
        rule: FillRule,
        clip: Option<Arc<(PathGeometry, FillRule)>>,
        hidden: bool,
        suffix: Box<[layer_core::authored::vector::PlanStep]>,
    },
    Text {
        result_id: Option<PortableId>,
        media: Option<Box<[Option<PortableId>]>>,
        placement: [u64; 6],
        hidden: bool,
        suffix: Box<[layer_core::authored::vector::PlanStep]>,
        steps: Option<Arc<StepList>>,
    },
    Group {
        placement: [u64; 6],
        clip: Option<Arc<(PathGeometry, FillRule)>>,
        opacity: u64,
        steps: Option<Arc<StepList>>,
        hidden: bool,
        suffix: Box<[layer_core::authored::vector::PlanStep]>,
        children: Box<[(ItemId, PlanItemKey)]>,
    },
}

fn same_opt_arc<T: PartialEq>(a: &Option<Arc<T>>, b: &Option<Arc<T>>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(x), Some(y)) => Arc::ptr_eq(x, y) || x == y,
        _ => false,
    }
}

impl PartialEq for PlanItemKey {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (
                Self::Path { geometry: g1, style: s1, rule: r1, clip: c1, hidden: h1, suffix: f1 },
                Self::Path { geometry: g2, style: s2, rule: r2, clip: c2, hidden: h2, suffix: f2 },
            ) => {
                Arc::ptr_eq(g1, g2)
                    && Arc::ptr_eq(s1, s2)
                    && r1 == r2
                    && same_opt_arc(c1, c2)
                    && h1 == h2
                    && f1 == f2
            }
            (
                Self::Text { result_id: r1, media: m1, placement: p1, hidden: h1, suffix: f1, steps: st1 },
                Self::Text { result_id: r2, media: m2, placement: p2, hidden: h2, suffix: f2, steps: st2 },
            ) => {
                r1 == r2 && m1 == m2 && p1 == p2 && h1 == h2 && f1 == f2 && same_opt_arc(st1, st2)
            }
            (
                Self::Group { placement: p1, clip: c1, opacity: o1, steps: st1, hidden: h1, suffix: f1, children: k1 },
                Self::Group { placement: p2, clip: c2, opacity: o2, steps: st2, hidden: h2, suffix: f2, children: k2 },
            ) => {
                p1 == p2
                    && same_opt_arc(c1, c2)
                    && o1 == o2
                    && same_opt_arc(st1, st2)
                    && h1 == h2
                    && f1 == f2
                    && k1 == k2
            }
            _ => false,
        }
    }
}

#[derive(Clone)]
enum ItemSource {
    Path(PathItem),
    Plan {
        id: ItemId,
        plan: Arc<DrawPlan>,
        op_range: std::ops::Range<u32>,
        hidden: bool,
        key: PlanItemKey,
    },
}

#[derive(Clone)]
enum BakeKey {
    Path {
        id: ItemId,
        geometry: Arc<layer_core::authored::vector::PathGeometry>,
        style: Arc<Style>,
        rule: FillRule,
        clip: Option<Arc<(PathGeometry, FillRule)>>,
        hidden: bool,
    },
    Plan(ItemId, PlanItemKey),
}

impl ItemSource {
    fn id(&self) -> ItemId {
        match self {
            Self::Path(path) => path.id,
            Self::Plan { id, .. } => *id,
        }
    }
    fn hidden(&self) -> bool {
        match self {
            Self::Path(path) => path.hidden,
            Self::Plan { hidden, .. } => *hidden,
        }
    }
    fn derive(&self, frame: &Frame, outline_deadline: Option<web_time::Instant>) -> LevelGeometry {
        match self {
            Self::Path(path) => tiles::derive(path, frame),
            Self::Plan { plan, op_range, .. } => tiles::derive_plan_range_budgeted(plan, op_range.clone(), frame, outline_deadline),
        }
    }
    fn derive_step(&self, frame: &Frame, outline_deadline: web_time::Instant) -> Option<LevelGeometry> {
        match self {
            Self::Path(path) => Some(tiles::derive(path, frame)),
            Self::Plan { plan, op_range, .. } => tiles::derive_plan_range_step(plan, op_range.clone(), frame, outline_deadline),
        }
    }
    fn derive_into(&self, frame: &Frame, out: &mut LevelGeometry, scratch: &mut tiles::Scratch) {
        match self {
            Self::Path(path) => tiles::derive_into(path, frame, out, scratch),
            Self::Plan { plan, op_range, .. } => *out = tiles::derive_plan_range(plan, op_range.clone(), frame),
        }
    }
    fn colors(&self, palette: (layer_core::color::RgbSpace, layer_core::BlendSpace)) -> Colors {
        match self {
            Self::Path(path) => colors(path, palette).collect(),
            Self::Plan { plan, op_range, .. } => plan_colors(plan, op_range.clone(), palette).into(),
        }
    }
    fn bake_key(&self) -> BakeKey {
        match self {
            Self::Path(path) => BakeKey::Path {
                id: path.id,
                geometry: path.geometry.clone(),
                style: path.style.clone(),
                rule: path.fill_rule,
                clip: path.clip.clone(),
                hidden: path.hidden,
            },
            Self::Plan { id, key, .. } => BakeKey::Plan(*id, key.clone()),
        }
    }
    fn matches_bake(&self, key: &BakeKey) -> bool {
        match (self, key) {
            (
                Self::Path(path),
                BakeKey::Path { id, geometry, style, rule, clip, hidden },
            ) => {
                path.id == *id
                    && Arc::ptr_eq(&path.geometry, geometry)
                    && (Arc::ptr_eq(&path.style, style) || same_outline(&path.style, style))
                    && path.fill_rule == *rule
                    && same_opt_arc(&path.clip, clip)
                    && path.hidden == *hidden
            }
            (Self::Plan { id, key: a, .. }, BakeKey::Plan(bid, b)) => id == bid && a == b,
            _ => false,
        }
    }
}

struct Derived { level: i32, offset: [i64; 2], chunk: Option<[i32; 2]>, geometry: Arc<LevelGeometry>, base: Option<u32>, used: u64 }
struct Item {
    generation: u64,
    source: ItemSource,
    chunk: usize,
    index: u32,
    plan_order: Option<u64>,
    bounds: [f64; 4],
    cells: [i32; 4],
    colors: Colors,
    derived: Vec<Derived>,
    seen: u64,
}
impl Item {
    fn derived(&self, level: i32, offset: [i64; 2], chunk: Option<[i32; 2]>) -> Option<usize> {
        self.derived.iter().position(|d| d.level == level && d.offset == offset && d.chunk == chunk)
    }
    #[expect(clippy::too_many_arguments, reason = "Derivation cache lookup passes coordinate key, frame, deadline and memory/path counters")]
    fn derived_at(
        &mut self,
        level: i32,
        offset: [i64; 2],
        chunk: Option<[i32; 2]>,
        frame: &Frame,
        outline_deadline: Option<web_time::Instant>,
        bytes: &mut usize,
        paths: &mut u64,
    ) -> usize {
        if let Some(at) = self.derived(level, offset, chunk) {
            return at;
        }
        let geometry = Arc::new(self.source.derive(frame, outline_deadline));
        *bytes += geometry.bytes();
        *paths += 1;
        self.derived.push(Derived { level, offset, chunk, geometry, base: None, used: 0 });
        self.derived.len() - 1
    }
}

struct Between { units: Arc<MotionUnits>, placed: ([u64; 2], i32, [i32; 4], [u32; 2]), slots: Vec<u32>, used: u64, drawn: Arc<[(u64, DrawnPath)]> }
#[derive(Default)]
struct LayerCache {
    root: VectorObject,
    items: Vec<Option<Item>>,
    ids: HashMap<ItemId, u32>,
    between: Option<Between>,
    free: Vec<u32>,
    next_generation: u64,
    grid: HashMap<[i32; 2], Vec<u32>>,
    chunks: HashMap<usize, u32>,
    palette: Option<(layer_core::color::RgbSpace, layer_core::BlendSpace)>,
    pending: Change,
    change: Change,
    derived_bytes: usize,
    derived_paths: u64,
}
#[derive(Default)]
struct Change { damage: Vec<[f64; 4]>, touched: Vec<u32>, removed: Vec<Item>, full: bool, from: VectorObject, to: VectorObject }
impl Change {
    fn damage(&self) -> Option<&[[f64; 4]]> { (!self.full && !self.damage.is_empty()).then_some(&self.damage) }
}

fn chunk_key(chunk: &layer_core::authored::Resource<layer_core::authored::vector::VectorChunk>) -> usize { Arc::as_ptr(chunk.storage()) as usize }
fn cells(bounds: [f64; 4]) -> [i32; 4] {
    [(bounds[0] / CELL).floor() as i32, (bounds[1] / CELL).floor() as i32, (bounds[2] / CELL).floor() as i32 + 1, (bounds[3] / CELL).floor() as i32 + 1]
}
fn same(a: &PathItem, b: &PathItem) -> bool {
    Arc::ptr_eq(&a.geometry, &b.geometry) && Arc::ptr_eq(&a.style, &b.style) && a.fill_rule == b.fill_rule && a.hidden == b.hidden
}
fn paint_color(paint: &Paint, palette: (layer_core::color::RgbSpace, layer_core::BlendSpace)) -> [f32; 4] {
    paint
        .rgb()
        .and_then(|c| c.linear_in(palette.0).ok())
        .map_or([0.; 4], |[r, g, b, a]| palette.1.composite(palette.0, [r * a, g * a, b * a, a]))
}
fn colors(path: &PathItem, palette: (layer_core::color::RgbSpace, layer_core::BlendSpace)) -> impl Iterator<Item = [f32; 4]> + '_ {
    path.style.entries.iter().map(move |entry| match entry {
        PaintEntry::Fill(f) => paint_color(&f.paint, palette),
        PaintEntry::Stroke(s) => paint_color(&s.paint, palette),
        PaintEntry::Opaque(_) => [0.; 4],
    })
}
fn plan_colors(plan: &DrawPlan, op_range: std::ops::Range<u32>, palette: (layer_core::color::RgbSpace, layer_core::BlendSpace)) -> Vec<[f32; 4]> {
    plan.ops[op_range.start as usize..op_range.end as usize]
        .iter()
        .filter_map(|op| match op {
            PlanOp::Paint { paint, .. } => Some(paint_color(paint, palette)),
            _ => None,
        })
        .collect()
}
fn plan_item_key(object: &VectorObject, plan: &DrawPlan, entry: &layer_core::authored::vector::ItemEntry) -> Option<PlanItemKey> {
    let first_suffix = plan.ops[entry.op_range.start as usize..entry.op_range.end as usize]
        .iter()
        .find_map(|op| match op {
            PlanOp::Paint { suffix, .. } | PlanOp::Image { suffix, .. } => Some(*suffix),
            _ => None,
        })
        .flatten();
    let suffix: Box<[_]> = plan.suffix_steps(first_suffix).into();
    match object.record(entry.position)? {
        Record::Path(p) => Some(PlanItemKey::Path {
            geometry: p.geometry.clone(),
            style: p.style.clone(),
            rule: p.fill_rule,
            clip: p.clip.clone(),
            hidden: entry.hidden,
            suffix,
        }),
        Record::Text(t) => {
            let result_id = match object.slots().get(t.result_slot) {
                Some(Slot::TextResult(r)) => Some(r.id()),
                _ => None,
            };
            let media = (!t.media.is_empty()).then(|| {
                t.media
                    .iter()
                    .map(|&slot| match object.slots().get(slot) {
                        Some(Slot::Image(image)) => Some(image.id()),
                        _ => None,
                    })
                    .collect::<Box<[_]>>()
            });
            Some(PlanItemKey::Text {
                result_id,
                media,
                placement: t.placement.0.map(f64::to_bits),
                hidden: entry.hidden,
                suffix,
                steps: t.steps.clone(),
            })
        }
        Record::Group(g) => {
            let kids = &plan.children[entry.children.start as usize..entry.children.end as usize];
            let children: Box<[(ItemId, PlanItemKey)]> = kids
                .iter()
                .filter_map(|&kid| {
                    let child = plan.item(kid)?;
                    Some((kid, plan_item_key(object, plan, child)?))
                })
                .collect();
            Some(PlanItemKey::Group {
                placement: g.placement.0.map(f64::to_bits),
                clip: g.clip.clone(),
                opacity: g.opacity.to_bits(),
                steps: g.steps.clone(),
                hidden: entry.hidden,
                suffix,
                children,
            })
        }
        _ => None,
    }
}
fn same_paint_kind(a: &Paint, b: &Paint) -> bool {
    match (a, b) {
        (Paint::Color { .. }, Paint::Color { .. }) | (Paint::Opaque(_), Paint::Opaque(_)) => true,
        (Paint::Gradient { gradient: a, .. }, Paint::Gradient { gradient: b, .. }) => Arc::ptr_eq(a, b) || a == b,
        _ => false,
    }
}
fn same_outline(a: &layer_core::authored::vector::Style, b: &layer_core::authored::vector::Style) -> bool {
    a.entries.len() == b.entries.len() && a.entries.iter().zip(&b.entries).all(|pair| match pair {
        (PaintEntry::Fill(a), PaintEntry::Fill(b)) => same_paint_kind(&a.paint, &b.paint),
        (PaintEntry::Opaque(_), PaintEntry::Opaque(_)) => true,
        (PaintEntry::Stroke(a), PaintEntry::Stroke(b)) => {
            same_paint_kind(&a.paint, &b.paint)
                && a.width == b.width
                && a.cap == b.cap
                && a.join == b.join
                && a.miter_limit == b.miter_limit
                && a.profile == b.profile
        }
        _ => false,
    })
}

impl LayerCache {
    fn insert_source(
        &mut self,
        source: ItemSource,
        chunk: usize,
        index: u32,
        plan_order: Option<u64>,
        bounds: [f64; 4],
        palette: (layer_core::color::RgbSpace, layer_core::BlendSpace),
    ) -> [f64; 4] {
        let id = source.id();
        let cols = source.colors(palette);
        self.next_generation = self.next_generation.wrapping_add(1);
        let generation = self.next_generation;
        let item = Item {
            generation,
            source,
            chunk,
            index,
            plan_order,
            cells: cells(bounds),
            bounds,
            colors: cols,
            derived: Vec::new(),
            seen: 0,
        };
        let slot = self.free.pop().unwrap_or_else(|| {
            self.items.push(None);
            self.items.len() as u32 - 1
        });
        let [x0, y0, x1, y1] = item.cells;
        for y in y0..y1 {
            for x in x0..x1 {
                self.grid.entry([x, y]).or_default().push(slot);
            }
        }
        self.ids.insert(id, slot);
        self.items[slot as usize] = Some(item);
        bounds
    }
    fn insert(&mut self, path: PathItem, chunk: usize, index: u32, transform: Affine64, palette: (layer_core::color::RgbSpace, layer_core::BlendSpace)) -> [f64; 4] {
        let bounds = transform.map_bounds(path.bounds());
        self.insert_source(ItemSource::Path(path), chunk, index, None, bounds, palette)
    }
    fn remove(&mut self, slot: u32, pool: &mut Pool) -> Item {
        let item = self.items[slot as usize].take().unwrap();
        let [x0, y0, x1, y1] = item.cells;
        for y in y0..y1 { for x in x0..x1 {
            if let Some(list) = self.grid.get_mut(&[x, y]) {
                if let Some(i) = list.iter().position(|s| *s == slot) { list.swap_remove(i); }
                if list.is_empty() { self.grid.remove(&[x, y]); }
            }
        }}
        for derived in &item.derived {
            if let Some(base) = derived.base { pool.retire(base, &derived.geometry); }
            self.derived_bytes = self.derived_bytes.saturating_sub(derived.geometry.bytes());
        }
        self.ids.remove(&item.source.id());
        self.free.push(slot);
        item
    }
    fn update_from_plan(&mut self, object: &VectorObject, palette: (layer_core::color::RgbSpace, layer_core::BlendSpace), pool: &mut Pool, first: bool) {
        let transform = object.transform();
        let same_transform = self.root.transform() == transform;
        let same_palette = self.palette == Some(palette);
        self.palette = Some(palette);
        self.chunks = object.chunks().iter().enumerate().map(|(i, c)| (chunk_key(c), i as u32)).collect();
        let plan = object.draw_plan();
        let mut damage = Vec::new();
        let mut added = Vec::new();
        let mut common = Vec::new();
        let mut seen = HashSet::new();
        if !same_transform {
            for item in self.items.drain(..).flatten() {
                for derived in &item.derived {
                    if let Some(base) = derived.base { pool.retire(base, &derived.geometry); }
                }
            }
            self.ids.clear();
            self.free.clear();
            self.grid.clear();
            self.derived_bytes = 0;
        }
        let mut walk_stack: Vec<ItemId> = plan.roots.iter().rev().copied().collect();
        while let Some(id) = walk_stack.pop() {
            let Some(entry) = plan.item(id) else { continue };
            if entry.hidden || entry.op_range.is_empty() {
                continue;
            }
            if let Some(Record::Group(g)) = object.record(entry.position)
                && g.clip.is_none()
                && g.opacity == 1.0
                && g.steps.is_none()
            {
                let kids = &plan.children[entry.children.start as usize..entry.children.end as usize];
                for &kid in kids.iter().rev() {
                    walk_stack.push(kid);
                }
                continue;
            }
            let Some(local_bounds) = entry.bounds else { continue };
            let Some(key) = plan_item_key(object, &plan, entry) else { continue };
            seen.insert(entry.id);
            let bounds = transform.map_bounds(local_bounds);
            let order = u64::MAX - u64::from(entry.op_range.start);
            let source = ItemSource::Plan {
                id: entry.id,
                plan: plan.clone(),
                op_range: entry.op_range.clone(),
                hidden: entry.hidden,
                key: key.clone(),
            };
            if same_transform && let Some(slot) = self.ids.get(&entry.id).copied() {
                let matches = matches!(&self.items[slot as usize].as_ref().unwrap().source, ItemSource::Plan { key: old, .. } if *old == key);
                if matches {
                    let item = self.items[slot as usize].as_mut().unwrap();
                    let old_order = item.plan_order.unwrap_or(0);
                    item.source = source;
                    item.plan_order = Some(order);
                    if !same_palette {
                        item.colors = item.source.colors(palette);
                        damage.push(item.bounds);
                    }
                    common.push((order, old_order, slot));
                    continue;
                }
                let removed = self.remove(slot, pool);
                damage.push(removed.bounds);
                self.pending.removed.push(removed);
            }
            damage.push(self.insert_source(source, 0, entry.op_range.start, Some(order), bounds, palette));
            added.push(entry.id);
        }
        common.sort_unstable_by_key(|(new_order, _, _)| *new_order);
        let mut old_ranks: Vec<u64> = common.iter().map(|(_, old_order, _)| *old_order).collect();
        if !old_ranks.is_sorted() {
            old_ranks.sort_unstable();
            for ((_, old_order, slot), expected) in common.iter().zip(old_ranks) {
                if *old_order != expected {
                    damage.push(self.items[*slot as usize].as_ref().unwrap().bounds);
                    self.pending.touched.push(*slot);
                }
            }
        }
        let stale_ids: Vec<ItemId> = self.ids.keys().copied().filter(|id| !seen.contains(id)).collect();
        for id in stale_ids {
            if let Some(slot) = self.ids.get(&id).copied() {
                let removed = self.remove(slot, pool);
                damage.push(removed.bounds);
                self.pending.removed.push(removed);
            }
        }
        let slots: Vec<u32> = added.iter().filter_map(|id| self.ids.get(id).copied()).collect();
        let pending = &mut self.pending;
        pending.full |= first || !same_transform;
        pending.touched.extend(slots);
        pending.damage.extend(damage);
        self.root = object.clone();
    }
    fn update(&mut self, object: &VectorObject, palette: (layer_core::color::RgbSpace, layer_core::BlendSpace), pool: &mut Pool) {
        if self.root.same_root(object) && self.palette == Some(palette) { return; }
        self.between = None;
        let first = self.root.chunks().is_empty() && self.items.iter().all(Option::is_none);
        if object.has_tree_or_text() || self.root.has_tree_or_text() {
            self.update_from_plan(object, palette, pool, first);
            return;
        }
        let transform = object.transform();
        if self.root.transform() != transform {
            for item in self.items.drain(..).flatten() {
                for derived in &item.derived { if let Some(base) = derived.base { pool.retire(base, &derived.geometry); } }
            }
            self.ids.clear();
            self.free.clear();
            self.grid.clear();
            self.derived_bytes = 0;
            self.palette = Some(palette);
            self.chunks = object.chunks().iter().enumerate().map(|(i, c)| (chunk_key(c), i as u32)).collect();
            for chunk in object.chunks() {
                let key = chunk_key(chunk);
                for (index, record) in chunk.records().iter().enumerate() {
                    if let Record::Path(path) = record { self.insert(path.clone(), key, index as u32, transform, palette); }
                }
            }
            self.pending.full = true;
            self.pending.touched.clear();
            self.pending.removed.clear();
            self.pending.damage.clear();
            self.root = object.clone();
            return;
        }
        let mut added = Vec::new();
        let mut damage = Vec::new();
        if self.palette != Some(palette) {
            self.palette = Some(palette);
            for item in self.items.iter_mut().flatten() { item.colors = item.source.colors(palette); damage.push(item.bounds); }
        }
        let previous_root = std::mem::take(&mut self.root);
        let old: HashSet<usize> = previous_root.chunks().iter().map(chunk_key).collect();
        let new: HashSet<usize> = object.chunks().iter().map(chunk_key).collect();
        let mut previous: HashMap<ItemId, (&PathItem, usize)> = HashMap::new();
        let mut rank = 0usize;
        for chunk in previous_root.chunks().iter().filter(|c| !new.contains(&chunk_key(c))) {
            for record in chunk.records() { if let Record::Path(path) = record { previous.insert(path.id, (path, rank)); rank += 1; } }
        }
        self.chunks = object.chunks().iter().enumerate().map(|(i, c)| (chunk_key(c), i as u32)).collect();
        let mut common = Vec::new();
        let mut seen = HashSet::new();
        for (chunk, records) in object.chunks().iter().filter(|c| !old.contains(&chunk_key(c))).map(|c| (chunk_key(c), c.records())) {
            for (index, record) in records.iter().enumerate() {
                let Record::Path(path) = record else { continue };
                seen.insert(path.id);
                match (previous.get(&path.id), self.ids.get(&path.id).copied()) {
                    (Some((before, rank)), Some(slot)) if same(before, path) => {
                        let item = self.items[slot as usize].as_mut().unwrap();
                        item.chunk = chunk; item.index = index as u32; item.source = ItemSource::Path(path.clone());
                        common.push((*rank, slot));
                    }
                    (_, Some(slot)) => {
                        let removed = self.remove(slot, pool);
                        damage.push(removed.bounds);
                        self.pending.removed.push(removed);
                        damage.push(self.insert(path.clone(), chunk, index as u32, transform, palette));
                        added.push(path.id);
                    }
                    (_, None) => { damage.push(self.insert(path.clone(), chunk, index as u32, transform, palette)); added.push(path.id); }
                }
            }
        }
        for id in previous.keys().filter(|id| !seen.contains(*id)) {
            if let Some(slot) = self.ids.get(id).copied() {
                let removed = self.remove(slot, pool);
                damage.push(removed.bounds);
                self.pending.removed.push(removed);
            }
        }
        let mut ranks: Vec<usize> = common.iter().map(|(rank, _)| *rank).collect();
        if !ranks.is_sorted() {
            ranks.sort_unstable();
            for ((rank, slot), expected) in common.iter().zip(ranks) {
                if *rank != expected { damage.push(self.items[*slot as usize].as_ref().unwrap().bounds); self.pending.touched.push(*slot); }
            }
        }
        let slots: Vec<u32> = added.iter().filter_map(|id| self.ids.get(id).copied()).collect();
        let pending = &mut self.pending;
        pending.full |= first;
        pending.touched.extend(slots);
        pending.damage.extend(damage);
        self.root = object.clone();
    }
    fn placed_in_pool(&self, slots: &[u32], frame: u64) -> bool {
        slots.iter().flat_map(|slot| &self.items[*slot as usize]).flat_map(|item| &item.derived).all(|derived| derived.used < frame || derived.base.is_some())
    }
    fn hold_between(&mut self, since: u64) {
        match &self.between {
            Some(between) if between.used >= since => for slot in &between.slots {
                for derived in self.items[*slot as usize].iter_mut().flat_map(|item| &mut item.derived) { derived.used = derived.used.max(between.used); }
            },
            _ => self.between = None,
        }
    }
    fn order(&self, item: &Item) -> u64 {
        item.plan_order.unwrap_or_else(|| u64::from(self.chunks.get(&item.chunk).copied().unwrap_or(0)) << 32 | u64::from(item.index))
    }
    fn excluded_units(&self, items: &VectorItems) -> Option<BTreeSet<ItemId>> {
        let moving = items.moving()?;
        self.root.has_tree_or_text().then(|| plan_motion(&self.root, &moving.0).units)
    }
    fn top_order(&self, items: &VectorItems) -> Option<u64> {
        let moving = match items { VectorItems::Below(moving) | VectorItems::Above(moving) => moving, _ => return None };
        let units = self.excluded_units(items);
        let ids: &BTreeSet<ItemId> = units.as_ref().unwrap_or(&moving.0);
        ids.iter().filter_map(|id| self.ids.get(id)).filter_map(|&slot| {
            let item = self.items[slot as usize].as_ref().unwrap();
            (!item.source.hidden()).then(|| self.order(item))
        }).min()
    }
}

pub(super) fn coalesce(rects: Vec<PixelRect>) -> Vec<PixelRect> {
    if rects.len() <= 32 { return rects; }
    let mut pages = std::collections::BTreeSet::new();
    for rect in rects.iter().filter(|r| !r.is_empty()) { pages.extend(page_coordinates(*rect).map(|[x, y]| [y, x])); }
    let mut spans: Vec<PixelRect> = Vec::new();
    for [y, x] in pages {
        let page = page_rect([x, y]);
        match spans.last_mut() {
            Some(last) if last.min_y() == page.min_y() && last.max_x() == page.min_x() => *last = last.union(page),
            _ => spans.push(page),
        }
    }
    spans
}
pub(crate) fn preview_bounds(scene: SceneView<'_>, preview: &layer_render::VectorPreview) -> DocRect {
    paths_bounds(scene, preview.owner, &preview.paths)
}
fn half_widths(path: &PathItem) -> Option<(f64, &layer_core::authored::vector::Subpath, Option<&layer_core::authored::vector::WidthProfile>)> {
    let stroke = path.style.strokes().next()?;
    Some((stroke.width * 0.5, path.geometry.subpaths().first()?, stroke.profile.as_deref()))
}
pub(crate) fn preview_damage(scene: SceneView<'_>, old: Option<&layer_render::VectorPreview>, new: Option<&layer_render::VectorPreview>) -> Vec<DocRect> {
    let whole = |p: &layer_render::VectorPreview| preview_bounds(scene, p);
    let (Some(old), Some(new)) = (old, new) else { return old.into_iter().chain(new).map(whole).collect() };
    if old.owner != new.owner || old.paths.len() != new.paths.len() { return vec![whole(old), whole(new)]; }
    let (owner, offset) = (new.owner, scene.occurrence_offset64(new.owner));
    let transform = scene.vector_layer(owner).map_or_else(Affine64::default, VectorObject::transform);
    old.paths.iter().zip(new.paths.iter()).flat_map(|(old, new)| path_damage(offset, transform, old, new)
        .unwrap_or_else(|| [old, new].map(|path| paths_bounds(scene, owner, std::slice::from_ref(path))).into())).collect()
}
fn path_damage(offset: [f64; 2], transform: Affine64, old: &PathItem, new: &PathItem) -> Option<Vec<DocRect>> {
    let changed_style = old.style.entries.len() != new.style.entries.len()
        || old.style.entries.iter().zip(new.style.entries.iter()).any(|(a, b)| match (a, b) {
            (PaintEntry::Stroke(a), PaintEntry::Stroke(b)) => a.paint != b.paint || a.cap != b.cap || a.join != b.join,
            (a, b) => a != b,
        });
    let (Some((old_half, old_line, old_profile)), Some((new_half, new_line, new_profile)), false) = (half_widths(old), half_widths(new), changed_style) else { return None };
    let width = |half: f64, profile: Option<&layer_core::authored::vector::WidthProfile>, i: usize| profile.map_or([half; 2], |p| p.at(i as u32, 0.).map(|f| f * half));
    let shared = old_line.len().min(new_line.len());
    let first = (0..shared).find(|&i| old_line.anchor(i) != new_line.anchor(i) || width(old_half, old_profile, i) != width(new_half, new_profile, i)).unwrap_or(shared).saturating_sub(1);
    let mut bounds: Option<[f64; 4]> = None;
    for (line, half, profile) in [(old_line, old_half, old_profile), (new_line, new_half, new_profile)] {
        for i in first..line.len() {
            let p = line.anchor(i).point();
            let r = width(half, profile, i).into_iter().fold(0., f64::max) + 2.;
            let rect = transform.map_bounds([p[0] - r, p[1] - r, p[0] + r, p[1] + r]);
            bounds = Some(layer_core::authored::vector::union(bounds, rect));
        }
    }
    Some(bounds.map(|[x0, y0, x1, y1]| DocRect { min: [(x0 + offset[0]).floor() as i64 - 1, (y0 + offset[1]).floor() as i64 - 1], max: [(x1 + offset[0]).ceil() as i64 + 1, (y1 + offset[1]).ceil() as i64 + 1] }).into_iter().collect())
}
fn level_tiles(level: i32, extent: [u32; 2]) -> [i32; 2] {
    extent.map(|v| (display_mips::doc_to_texel_ceil(v, level) as i32).div_euclid(TILE) + 1)
}
fn level_frame(offset: [f64; 2], transform: Affine64, level: i32, extent: [u32; 2]) -> Frame {
    let tiles = level_tiles(level, extent);
    Frame { scale: display_mips::texels_per_doc(level), origin: offset, transform, clip: [0, 0, tiles[0], tiles[1]] }
}
fn window_tile_bounds(origin: [i64; 2], level: i32, size: [u32; 2], extent: [u32; 2]) -> [i32; 4] {
    let level_origin = origin.map(|v| display_mips::doc_to_texel_i64(v, level));
    let side = i64::from(TILE);
    let doc = level_tiles(level, extent);
    let x0 = (level_origin[0].div_euclid(side) as i32).max(0);
    let y0 = (level_origin[1].div_euclid(side) as i32).max(0);
    let x1 = ((level_origin[0] + i64::from(size[0]) + side - 1).div_euclid(side) as i32).min(doc[0]);
    let y1 = ((level_origin[1] + i64::from(size[1]) + side - 1).div_euclid(side) as i32).min(doc[1]);
    [x0, y0, x1, y1]
}
fn window_clip(origin: [i64; 2], level: i32, size: [u32; 2], extent: [u32; 2]) -> [i32; 4] {
    let doc = level_tiles(level, extent);
    if level >= 0 { return [0, 0, doc[0], doc[1]]; }
    let w = window_tile_bounds(origin, level, size, extent);
    if w[0] >= w[2] || w[1] >= w[3] { return [0, 0, 0, 0]; }
    [
        (w[0].div_euclid(CHUNK_TILES) * CHUNK_TILES).max(0),
        (w[1].div_euclid(CHUNK_TILES) * CHUNK_TILES).max(0),
        (((w[2] - 1).div_euclid(CHUNK_TILES) + 1) * CHUNK_TILES).min(doc[0]),
        (((w[3] - 1).div_euclid(CHUNK_TILES) + 1) * CHUNK_TILES).min(doc[1]),
    ]
}
fn item_tile_bounds(bounds: [f64; 4], offset: [f64; 2], scale: f64, doc: [i32; 2]) -> [i32; 4] {
    let lo_x = (((bounds[0] + offset[0]) * scale - 2.) / f64::from(TILE)).floor() as i32;
    let lo_y = (((bounds[1] + offset[1]) * scale - 2.) / f64::from(TILE)).floor() as i32;
    let hi_x = (((bounds[2] + offset[0]) * scale + 2.) / f64::from(TILE)).floor() as i32 + 1;
    let hi_y = (((bounds[3] + offset[1]) * scale + 2.) / f64::from(TILE)).floor() as i32 + 1;
    [lo_x.max(0), lo_y.max(0), hi_x.min(doc[0]), hi_y.min(doc[1])]
}
fn for_item_chunks(bounds: [f64; 4], offset: [f64; 2], level: i32, scale: f64, window_tiles: [i32; 4], doc: [i32; 2], mut visit: impl FnMut(Option<[i32; 2]>, [i32; 4]) -> bool) -> bool {
    if level >= 0 {
        return visit(None, [0, 0, doc[0], doc[1]]);
    }
    let tb = item_tile_bounds(bounds, offset, scale, doc);
    if tb[0] >= tb[2] || tb[1] >= tb[3] { return true; }
    if tb[2] - tb[0] <= CHUNK_TILES && tb[3] - tb[1] <= CHUNK_TILES {
        return visit(None, tb);
    }
    let [ix0, iy0, ix1, iy1] = [tb[0].max(window_tiles[0]), tb[1].max(window_tiles[1]), tb[2].min(window_tiles[2]), tb[3].min(window_tiles[3])];
    if ix0 >= ix1 || iy0 >= iy1 { return true; }
    let [cx0, cy0] = [ix0.div_euclid(CHUNK_TILES), iy0.div_euclid(CHUNK_TILES)];
    let [cx1, cy1] = [(ix1 - 1).div_euclid(CHUNK_TILES), (iy1 - 1).div_euclid(CHUNK_TILES)];
    for cy in cy0..=cy1 {
        for cx in cx0..=cx1 {
            let clip = [
                (cx * CHUNK_TILES).max(0),
                (cy * CHUNK_TILES).max(0),
                ((cx + 1) * CHUNK_TILES).min(doc[0]),
                ((cy + 1) * CHUNK_TILES).min(doc[1]),
            ];
            if !visit(Some([cx, cy]), clip) { return false; }
        }
    }
    true
}
fn collect_plan_units(object: &VectorObject) -> Vec<(ItemId, PlanItemKey, [f64; 4], u64)> {
    let plan = object.draw_plan();
    let transform = object.transform();
    let mut out = Vec::new();
    let mut stack: Vec<ItemId> = plan.roots.iter().rev().copied().collect();
    while let Some(id) = stack.pop() {
        let Some(entry) = plan.item(id) else { continue };
        if entry.hidden || entry.op_range.is_empty() {
            continue;
        }
        if let Some(Record::Group(g)) = object.record(entry.position)
            && g.clip.is_none()
            && g.opacity == 1.0
            && g.steps.is_none()
        {
            let kids = &plan.children[entry.children.start as usize..entry.children.end as usize];
            for &kid in kids.iter().rev() {
                stack.push(kid);
            }
            continue;
        }
        let Some(local_bounds) = entry.bounds else { continue };
        let Some(key) = plan_item_key(object, &plan, entry) else { continue };
        let order = u64::MAX - u64::from(entry.op_range.start);
        out.push((entry.id, key, transform.map_bounds(local_bounds), order));
    }
    out.sort_unstable_by_key(|(_, _, _, order)| *order);
    out
}

pub(super) fn edit_damage(before: &VectorObject, after: &VectorObject) -> Vec<[f64; 4]> {
    if before.same_root(after) { return Vec::new(); }
    if before.transform() != after.transform() {
        return [before.bounds(), after.bounds()].into_iter().flatten().collect();
    }
    if before.has_tree_or_text() || after.has_tree_or_text() {
        let old_units = collect_plan_units(before);
        let new_units = collect_plan_units(after);
        let previous: HashMap<ItemId, (usize, PlanItemKey, [f64; 4])> = old_units
            .into_iter()
            .enumerate()
            .map(|(rank, (id, key, bounds, _))| (id, (rank, key, bounds)))
            .collect();
        let mut damage = Vec::new();
        let mut common = Vec::new();
        let mut seen = HashSet::new();
        for (id, key, bounds, _) in new_units {
            seen.insert(id);
            match previous.get(&id) {
                Some((rank, old_key, _)) if *old_key == key => common.push((*rank, bounds)),
                Some((_, _, old_bounds)) => {
                    damage.push(*old_bounds);
                    damage.push(bounds);
                }
                None => damage.push(bounds),
            }
        }
        for (id, (_, _, old_bounds)) in &previous {
            if !seen.contains(id) {
                damage.push(*old_bounds);
            }
        }
        if !common.is_sorted_by_key(|(rank, _)| *rank) {
            let mut sorted_ranks: Vec<usize> = common.iter().map(|(rank, _)| *rank).collect();
            sorted_ranks.sort_unstable();
            for ((rank, bounds), expected) in common.into_iter().zip(sorted_ranks) {
                if rank != expected {
                    damage.push(bounds);
                }
            }
        }
        return damage;
    }
    let transform = after.transform();
    let map = |bounds: [f64; 4]| transform.map_bounds(bounds);
    let old: HashSet<usize> = before.chunks().iter().map(chunk_key).collect();
    let new: HashSet<usize> = after.chunks().iter().map(chunk_key).collect();
    let mut previous: HashMap<ItemId, (&PathItem, usize)> = HashMap::new();
    for (rank, path) in before.chunks().iter().filter(|c| !new.contains(&chunk_key(c))).flat_map(|c| c.records()).filter_map(Record::path).enumerate() { previous.insert(path.id, (path, rank)); }
    let mut damage = Vec::new();
    let mut ranks = Vec::new();
    let mut seen = HashSet::new();
    for path in after.chunks().iter().filter(|c| !old.contains(&chunk_key(c))).flat_map(|c| c.records()).filter_map(Record::path) {
        seen.insert(path.id);
        match previous.get(&path.id) {
            Some((before, rank)) if same(before, path) => ranks.push((*rank, map(path.bounds()))),
            Some((before, _)) => { damage.push(map(before.bounds())); damage.push(map(path.bounds())); }
            None => damage.push(map(path.bounds())),
        }
    }
    damage.extend(previous.iter().filter(|(id, _)| !seen.contains(*id)).map(|(_, (path, _))| map(path.bounds())));
    if !ranks.is_sorted_by_key(|(rank, _)| *rank) { damage.extend(ranks.into_iter().map(|(_, bounds)| bounds)); }
    damage
}

type RebuiltMotionKey = (VectorHandle, i32, [u64; 2], [i32; 4]);

#[derive(Clone, Debug)]
pub(crate) struct MotionImageKey {
    pub(crate) owner: OccurrenceHandle,
    pub(crate) items: Moving,
    pub(crate) layer: VectorObject,
    pub(crate) level: i32,
    pub(crate) offset: [i64; 2],
    pub(crate) edit: Option<MotionEdit>,
    pub(crate) rebuilt: Option<[u64; 6]>,
}
impl PartialEq for MotionImageKey {
    fn eq(&self, other: &Self) -> bool { self.level == other.level && self.same_content(other) }
}
impl MotionImageKey {
    pub(crate) fn matches_content(&self, owner: OccurrenceHandle, items: &Arc<BTreeSet<ItemId>>, layer: &VectorObject, offset: [i64; 2], edit: Option<&MotionEdit>, rebuilt: Option<[u64; 6]>) -> bool {
        self.owner == owner && Arc::ptr_eq(&self.items.0, items) && self.layer.same_root(layer)
            && self.offset == offset && self.edit.as_ref() == edit && self.rebuilt == rebuilt
    }
    fn same_content(&self, other: &Self) -> bool {
        self.matches_content(other.owner, &other.items.0, &other.layer, other.offset, other.edit.as_ref(), other.rebuilt)
    }
}

#[derive(Default)]
pub(super) struct Vectors {
    layers: HashMap<VectorHandle, LayerCache>,
    pool: Option<Pool>,
    frame: u64,
    stamp: u64,
    preview: Option<PreviewGeometry>,
    rebuilt_motion: Option<(RebuiltMotionKey, VectorObject, Vec<DrawnUnit>)>,
    replacements: HashMap<ReplacementKey, Replacement>,
    pub(super) motion: Option<MotionImage>,
    spare_motion: Option<super::Image>,
    motion_charge: Option<crate::residency::Charge>,
    tier: Arc<crate::residency::Tier>,
    motion_revision: u64,
    batches: crate::vector::Arena,
    evicted: u64,
    trimmed: usize,
    levels: HashMap<(VectorHandle, i32), u64>,
    deadline: Option<web_time::Instant>,
    outline_deadline: Option<web_time::Instant>,
    last_incomplete: bool,
    deferred: bool,
    waiting: Vec<Waiting>,
    outlines: OutlineQueue,
    wake: Option<crate::residency::Wake>,
    baking: Vec<Baking>,
    baked: HashMap<VectorHandle, u64>,
    source_array: Option<(wgpu::Texture, wgpu::TextureView, Vec<wgpu::TextureView>, u32)>,
    source_array_charge: Option<crate::residency::Charge>,
    derived_paths: u64,
}
#[derive(Clone, Copy, PartialEq)]
struct Waiting { owner: OccurrenceHandle, origin: [i64; 2], level: i32, size: [u32; 2], extent: [u32; 2] }
type OutlineSlotKey = (VectorHandle, u32, i32, [i64; 2], Option<[i32; 2]>);
type OutlineKey = (VectorHandle, u32, u64, i32, [i64; 2], Option<[i32; 2]>);
struct OutlineJob {
    key: OutlineKey,
    source: ItemSource,
    frame: Frame,
}
struct OutlineState {
    pending: Vec<OutlineJob>,
    active: Option<OutlineKey>,
    running: bool,
}
struct OutlineQueue {
    state: Arc<std::sync::Mutex<OutlineState>>,
    tx: std::sync::mpsc::Sender<(OutlineKey, LevelGeometry)>,
    rx: std::sync::mpsc::Receiver<(OutlineKey, LevelGeometry)>,
}
impl Default for OutlineQueue {
    fn default() -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        Self {
            state: Arc::new(std::sync::Mutex::new(OutlineState {
                pending: Vec::new(),
                active: None,
                running: false,
            })),
            tx,
            rx,
        }
    }
}
impl OutlineQueue {
    fn slot_key(key: OutlineKey) -> OutlineSlotKey {
        (key.0, key.1, key.3, key.4, key.5)
    }
    fn enqueue_pending(&self, job: OutlineJob) {
        let slot = Self::slot_key(job.key);
        let mut st = self.state.lock().unwrap();
        if st.active == Some(job.key) || st.pending.iter().any(|p| p.key == job.key) {
            return;
        }
        st.pending.retain(|p| Self::slot_key(p.key) != slot);
        st.pending.push(job);
    }
    fn pop_inline(&self) -> Option<OutlineJob> {
        let mut st = self.state.lock().unwrap();
        if st.running {
            return None;
        }
        st.pending.pop()
    }
    fn requeue_inline(&self, job: OutlineJob) {
        let slot = Self::slot_key(job.key);
        let mut st = self.state.lock().unwrap();
        if st.pending.iter().any(|p| Self::slot_key(p.key) == slot) {
            return;
        }
        st.pending.insert(0, job);
    }
    fn enqueue(&self, job: OutlineJob, wake: Option<crate::residency::Wake>) {
        if cfg!(target_arch = "wasm32") {
            self.enqueue_pending(job);
            return;
        }
        let slot = Self::slot_key(job.key);
        let start_worker = {
            let mut st = self.state.lock().unwrap();
            if st.active == Some(job.key) || st.pending.iter().any(|p| p.key == job.key) {
                return;
            }
            st.pending.retain(|p| Self::slot_key(p.key) != slot);
            st.pending.push(job);
            if st.running {
                false
            } else {
                st.running = true;
                true
            }
        };
        if !start_worker {
            return;
        }
        let state = self.state.clone();
        let tx = self.tx.clone();
        std::thread::Builder::new()
            .name("capy-vector-outline".into())
            .spawn(move || {
                loop {
                    let next = {
                        let mut st = state.lock().unwrap();
                        if let Some(job) = st.pending.pop() {
                            st.active = Some(job.key);
                            Some(job)
                        } else {
                            st.active = None;
                            st.running = false;
                            None
                        }
                    };
                    let Some(job) = next else {
                        return;
                    };
                    let geometry = job.source.derive(&job.frame, None);
                    let _ = tx.send((job.key, geometry));
                    if let Some(wake) = &wake {
                        wake();
                    }
                }
            })
            .expect("vector outline worker");
    }
    fn is_running(&self) -> bool {
        self.state.lock().unwrap().running
    }
    fn has_work(&self) -> bool {
        let st = self.state.lock().unwrap();
        st.running || !st.pending.is_empty()
    }
}
type Baked = Vec<(u32, u64, BakeKey, LevelGeometry)>;
struct Baking { key: (VectorHandle, [i64; 2], [u32; 2], [u64; 6]), results: std::sync::mpsc::Receiver<Baked> }
fn derive_lanes() -> usize {
    if cfg!(target_arch = "wasm32") { return 1; }
    std::thread::available_parallelism().map_or(1, |count| count.get().saturating_sub(2).clamp(1, 4))
}
fn derive_together(paths: &[(&PathItem, Affine64)], frame: &Frame, geometry: &mut [LevelGeometry]) {
    let lane = paths.len().div_ceil(derive_lanes()).max(256);
    let derive = |paths: &[(&PathItem, Affine64)], geometry: &mut [LevelGeometry]| {
        let mut scratch = tiles::Scratch::default();
        for ((path, placement), geometry) in paths.iter().zip(geometry) { tiles::derive_into(path, &Frame { transform: *placement, ..*frame }, geometry, &mut scratch); }
    };
    if paths.len() <= lane { return derive(paths, geometry); }
    std::thread::scope(|scope| for (paths, geometry) in paths.chunks(lane).zip(geometry.chunks_mut(lane)) { scope.spawn(move || derive(paths, geometry)); });
}
fn derive_off_thread(items: Vec<(u32, u64, ItemSource)>, frame: Frame, wake: Option<crate::residency::Wake>) -> std::sync::mpsc::Receiver<Baked> {
    let (send, results) = std::sync::mpsc::channel();
    let lanes = derive_lanes();
    std::thread::Builder::new().name("capy-vector-bake".into()).spawn(move || { std::thread::scope(|scope| {
        for lane in items.chunks(items.len().div_ceil(lanes).max(1)) {
            let send = send.clone();
            scope.spawn(move || {
                let mut scratch = tiles::Scratch::default();
                for chunk in lane.chunks(256) {
                    let baked = chunk.iter().map(|(slot, generation, source)| {
                        let mut geometry = LevelGeometry::default();
                        source.derive_into(&frame, &mut geometry, &mut scratch);
                        (*slot, *generation, source.bake_key(), geometry)
                    }).collect();
                    if send.send(baked).is_err() { return; }
                }
            });
        }
    }); drop(send); if let Some(wake) = wake { wake(); } }).expect("vector bake worker");
    results
}
/// The paths a motion moves, compared by identity.
#[derive(Clone, Debug)]
pub(crate) struct Moving(pub Arc<BTreeSet<ItemId>>);
impl PartialEq for Moving { fn eq(&self, other: &Self) -> bool { Arc::ptr_eq(&self.0, &other.0) } }
impl Eq for Moving {}
impl PartialOrd for Moving { fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> { Some(self.cmp(other)) } }
impl Ord for Moving { fn cmp(&self, other: &Self) -> std::cmp::Ordering { Arc::as_ptr(&self.0).cmp(&Arc::as_ptr(&other.0)) } }
impl std::hash::Hash for Moving { fn hash<H: std::hash::Hasher>(&self, state: &mut H) { Arc::as_ptr(&self.0).hash(state) } }
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum VectorItems {
    All,
    Without(Moving),
    Below(Moving),
    Above(Moving),
}
impl VectorItems {
    pub(crate) fn moving(&self) -> Option<&Moving> {
        match self { Self::All => None, Self::Without(moving) | Self::Below(moving) | Self::Above(moving) => Some(moving) }
    }
    pub(crate) fn tag(&self) -> Option<u8> {
        match self { Self::Below(_) => Some(1), Self::Above(_) => Some(2), _ => None }
    }
    pub(crate) fn top_position(&self, object: &VectorObject) -> Option<layer_core::authored::vector::Position> {
        match self { Self::Below(moving) | Self::Above(moving) => top_position(object, &moving.0), _ => None }
    }
    pub(crate) fn draws<O: Ord>(&self, id: ItemId, order: O, top: Option<O>) -> bool {
        self.draws_with(None, id, order, top)
    }
    pub(crate) fn draws_with<O: Ord>(&self, excluded: Option<&BTreeSet<ItemId>>, id: ItemId, order: O, top: Option<O>) -> bool {
        match self {
            Self::All => true,
            Self::Without(moving) => !excluded.unwrap_or(&moving.0).contains(&id),
            Self::Below(moving) => !excluded.unwrap_or(&moving.0).contains(&id) && top.is_none_or(|top| order >= top),
            Self::Above(_) => top.is_some_and(|top| order < top),
        }
    }
}
#[derive(Clone, Debug)]
pub(crate) struct MotionPlan {
    pub units: BTreeSet<ItemId>,
    pub between: BTreeSet<ItemId>,
    pub nested: bool,
}
impl MotionPlan {
    fn needs_rebuild(&self) -> bool { self.nested || !self.between.is_empty() }
}
fn top_level_plan_units(object: &VectorObject) -> Vec<(ItemId, layer_core::authored::vector::Position, u64)> {
    let plan = object.draw_plan();
    let mut out = Vec::new();
    let mut stack: Vec<ItemId> = plan.roots.iter().rev().copied().collect();
    while let Some(id) = stack.pop() {
        let Some(entry) = plan.item(id) else { continue };
        if entry.hidden || entry.op_range.is_empty() { continue; }
        if let Some(Record::Group(g)) = object.record(entry.position)
            && g.clip.is_none() && g.opacity == 1.0 && g.steps.is_none()
        {
            let kids = &plan.children[entry.children.start as usize..entry.children.end as usize];
            for &kid in kids.iter().rev() { stack.push(kid); }
            continue;
        }
        out.push((entry.id, entry.position, u64::MAX - u64::from(entry.op_range.start)));
    }
    out.sort_unstable_by_key(|(_, _, order)| *order);
    out
}
pub(crate) fn plan_motion(object: &VectorObject, items: &BTreeSet<ItemId>) -> MotionPlan {
    if items.is_empty() || !object.has_tree_or_text() {
        return MotionPlan { units: items.clone(), between: BTreeSet::new(), nested: false };
    }
    let plan = object.draw_plan();
    let units_ordered = top_level_plan_units(object);
    if units_ordered.is_empty() {
        return MotionPlan { units: BTreeSet::new(), between: BTreeSet::new(), nested: false };
    }
    let mut descendant_to_unit: HashMap<ItemId, (usize, bool)> = HashMap::new();
    for (unit_idx, &(uid, _, _)) in units_ordered.iter().enumerate() {
        descendant_to_unit.insert(uid, (unit_idx, false));
        let mut stack = vec![uid];
        while let Some(cur) = stack.pop() {
            if let Some(entry) = plan.item(cur) {
                for &kid in &plan.children[entry.children.start as usize..entry.children.end as usize] {
                    descendant_to_unit.insert(kid, (unit_idx, true));
                    stack.push(kid);
                }
            }
        }
    }
    let mut selected_indices = BTreeSet::new();
    let mut nested = false;
    for id in object.topmost_items(items) {
        if let Some(&(idx, is_descendant)) = descendant_to_unit.get(&id) {
            selected_indices.insert(idx);
            nested |= is_descendant;
        } else if let Some(entry) = plan.item(id) {
            let mut stack: Vec<ItemId> = plan.children[entry.children.start as usize..entry.children.end as usize].to_vec();
            while let Some(cur) = stack.pop() {
                if let Some(&(idx, is_descendant)) = descendant_to_unit.get(&cur) {
                    selected_indices.insert(idx);
                    nested |= is_descendant;
                } else if let Some(ce) = plan.item(cur) {
                    stack.extend_from_slice(&plan.children[ce.children.start as usize..ce.children.end as usize]);
                }
            }
        }
    }
    let mut plan = MotionPlan { units: selected_indices.iter().map(|&i| units_ordered[i].0).collect(), between: BTreeSet::new(), nested };
    if let (Some(&lo), Some(&hi)) = (selected_indices.first(), selected_indices.last()) {
        plan.between = (lo..=hi).filter(|i| !selected_indices.contains(i)).map(|i| units_ordered[i].0).collect();
        plan.units.extend(&plan.between);
    }
    plan
}
pub(crate) fn motion_needs_rebuild(scene: SceneView<'_>, owner: OccurrenceHandle, items: &BTreeSet<ItemId>, edit: Option<&MotionEdit>) -> bool {
    if matches!(edit, Some(MotionEdit::Layer(_))) { return true; }
    let Some(object) = scene.vector_layer(owner).filter(|object| object.has_tree_or_text()) else { return false };
    let plan = plan_motion(object, items);
    plan.needs_rebuild() || edit.is_some_and(|edit| {
        let drawn: BTreeSet<ItemId> = edit.paths().iter().filter(|path| path.clip.is_none()).map(|path| path.id).collect();
        !plan.units.is_subset(&drawn)
    })
}
struct MotionUnits { between: Vec<ItemId>, changing: BTreeSet<ItemId>, nested: bool, resting: DocRect }
#[derive(Clone)]
pub(crate) struct RebuiltMotion { layer: Option<VectorObject>, shift: [f64; 2], units: Arc<MotionUnits> }
impl RebuiltMotion {
    pub(crate) fn at_rest(scene: SceneView<'_>, motion: &layer_render::VectorMotion) -> Option<Self> {
        let MotionPlan { mut units, between, nested } = plan_motion(scene.vector_layer(motion.owner)?, &motion.items);
        units.retain(|id| !between.contains(id));
        let resting = motion_bounds(scene, motion.owner, &motion.items);
        Some(Self { layer: None, shift: [0.; 2], units: Arc::new(MotionUnits { between: between.into_iter().collect(), changing: units, nested, resting }) })
    }
    pub(crate) fn following(self, scene: SceneView<'_>, motion: &layer_render::VectorMotion, edit: Option<&MotionEdit>) -> Option<Self> {
        let object = scene.vector_layer(motion.owner)?;
        let [a, b, c, d, x, y] = motion.transform.0;
        let mut shift = [0.; 2];
        let layer = match edit {
            Some(MotionEdit::Layer(layer)) => Some(Ok(layer.clone())),
            Some(MotionEdit::Paths(paths)) if !self.units.nested && paths.iter().all(|path| path.clip.is_none()) => None,
            Some(MotionEdit::Paths(paths)) => Some(object.replace_paths(paths)),
            None if !self.units.nested && [a, b, c, d] == [1., 0., 0., 1.] => {
                shift = [x, y];
                Some(Ok(object.clone()))
            }
            None => {
                let offset = scene.occurrence_offset64(motion.owner);
                let delta = object.inverse_transform()
                    .compose(Affine64([1., 0., 0., 1., -offset[0], -offset[1]]))
                    .compose(motion.transform)
                    .compose(Affine64([1., 0., 0., 1., offset[0], offset[1]]))
                    .compose(object.transform());
                Some(object.transform_items(&motion.items, delta, false))
            }
        };
        Some(Self { layer: layer.map(|layer| layer.unwrap_or_else(|_| object.clone())), shift, ..self })
    }
    fn shifted(&self, offset: [f64; 2]) -> [f64; 2] { [offset[0] + self.shift[0], offset[1] + self.shift[1]] }
    pub(crate) fn bounds(&self, scene: SceneView<'_>, owner: OccurrenceHandle, edit: Option<&MotionEdit>) -> DocRect {
        self.units.resting.union(match &self.layer {
            Some(layer) => layer.items_bounds(&self.units.changing).map_or(DocRect::default(), |bounds| offset_bounds(self.shifted(scene.occurrence_offset64(owner)), bounds)),
            None => replaced_bounds(scene, owner, edited_paths(edit)),
        })
    }
}
fn record_visible(record: &Record) -> bool {
    match record {
        Record::Path(p) => !p.hidden,
        Record::Text(t) => !t.hidden,
        Record::Group(g) => !g.hidden,
        _ => false,
    }
}
pub(crate) fn top_position(object: &VectorObject, moving: &BTreeSet<ItemId>) -> Option<layer_core::authored::vector::Position> {
    if moving.is_empty() { return None; }
    if object.has_tree_or_text() {
        let plan = plan_motion(object, moving);
        return top_level_plan_units(object).into_iter().find(|(id, _, _)| plan.units.contains(id)).map(|(_, pos, _)| pos);
    }
    if moving.len().saturating_mul(object.chunks().len()) <= object.record_count() {
        moving.iter().filter_map(|&id| {
            let pos = object.find(id)?;
            record_visible(object.record(pos)?).then_some(pos)
        }).min()
    } else {
        object.chunks().iter().enumerate().find_map(|(chunk, records)| {
            records.records().iter().enumerate()
                .find(|(_, record)| record_visible(record) && record.id().is_some_and(|id| moving.contains(&id)))
                .map(|(index, _)| layer_core::authored::vector::Position { chunk: chunk as u32, index: index as u32 })
        })
    }
}
pub(crate) fn has_above(object: &VectorObject, moving: &BTreeSet<ItemId>) -> bool {
    if object.has_tree_or_text() {
        let plan = plan_motion(object, moving);
        if plan.units.is_empty() { return false; }
        let units = top_level_plan_units(object);
        return units.iter().position(|(id, _, _)| plan.units.contains(id)).is_some_and(|idx| idx > 0);
    }
    let Some(top) = top_position(object, moving) else { return false };
    object.chunks().iter().enumerate().take(top.chunk as usize + 1).any(|(chunk, records)| {
        let end = if chunk == top.chunk as usize { top.index as usize } else { records.records().len() };
        records.records()[..end].iter().any(record_visible)
    })
}
#[derive(Clone, Debug)]
pub(crate) enum MotionEdit { Paths(Arc<[PathItem]>), Layer(VectorObject) }
impl MotionEdit {
    pub(crate) fn paths(&self) -> &[PathItem] { if let Self::Paths(paths) = self { paths } else { &[] } }
}
impl PartialEq for MotionEdit {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Paths(a), Self::Paths(b)) => Arc::ptr_eq(a, b),
            (Self::Layer(a), Self::Layer(b)) => a.same_root(b),
            _ => false,
        }
    }
}
pub(crate) fn edited_paths(edit: Option<&MotionEdit>) -> &[PathItem] { edit.map_or(&[], MotionEdit::paths) }
pub(super) struct MotionImage { pub key: MotionImageKey, pub window: DocRect, pub image: super::Image, pub revision: u64 }
#[derive(Clone)]
pub(crate) enum VectorSourcePage {
    Tile(crate::source_access::RawTile),
    Mip {
        texture: wgpu::Texture,
        view: wgpu::TextureView,
        origin: [u32; 2],
        size: [u32; 2],
    },
}

#[derive(Clone)]
pub(super) struct VectorJob {
    pub batch: Batch,
    pub output: wgpu::TextureView,
    pub resolved: Vec<crate::vector::ResolvedImage>,
    pub pages: HashMap<(u64, [u32; 2]), VectorSourcePage>,
}
impl VectorJob {
    pub(crate) fn needs_resample(&self) -> bool {
        self.pages.values().any(|page| matches!(page, VectorSourcePage::Mip { texture, .. } if texture.format() != wgpu::TextureFormat::Rgba32Float))
    }
}

fn vector_source_key(kind: u8, ptr: usize, level: u32, origin: [u32; 2]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    kind.hash(&mut h);
    ptr.hash(&mut h);
    level.hash(&mut h);
    origin.hash(&mut h);
    h.finish()
}

fn vector_uses_moving_mip(
    r: &WgpuRasterizer,
    image: &layer_core::authored::Image,
    inverse: [f64; 6],
    sampling: layer_core::authored::text::ImageSampling,
) -> Option<u32> {
    if r.snapshot_worker {
        return None;
    }
    let level = crate::vector::image_mip_level(inverse, sampling)?;
    if r.moving_projection.as_ref().is_some_and(|p| p.requests_image(image.id(), image.storage())) {
        Some(level)
    } else {
        None
    }
}

fn mip_resolved_image(
    ptr: usize,
    base_inverse: Affine64,
    sampling: layer_core::authored::text::ImageSampling,
    mip: &crate::object_image_mips::MovingSource,
) -> (crate::vector::ResolvedImage, u64) {
    let scale = f64::from(1u32 << mip.level);
    let mut inverse = base_inverse.0.map(|value| value / scale);
    inverse[4] -= f64::from(mip.origin[0]) / scale;
    inverse[5] -= f64::from(mip.origin[1]) / scale;
    let source_key = vector_source_key(1, ptr, mip.level, mip.origin);
    (
        crate::vector::ResolvedImage {
            source_key,
            inverse: Affine64(inverse),
            extent: mip.extent,
            sampling,
        },
        source_key,
    )
}

fn insert_mip_pages(
    pages: &mut HashMap<(u64, [u32; 2]), VectorSourcePage>,
    source_key: u64,
    resolved: &crate::vector::ResolvedImage,
    origin: [i64; 2],
    size: [u32; 2],
    mip: &crate::object_image_mips::MovingSource,
) {
    let bounds = crate::vector::image_source_bounds(resolved.inverse, origin, size, resolved.sampling, resolved.extent);
    if bounds.is_empty() {
        return;
    }
    let texture = mip.view.texture().clone();
    for coord in crate::page_coordinates(bounds) {
        pages.entry((source_key, coord)).or_insert_with(|| {
            let ox = coord[0] * PAGE_SIZE;
            let oy = coord[1] * PAGE_SIZE;
            VectorSourcePage::Mip {
                texture: texture.clone(),
                view: mip.view.clone(),
                origin: [ox, oy],
                size: [
                    resolved.extent[0].saturating_sub(ox).min(PAGE_SIZE),
                    resolved.extent[1].saturating_sub(oy).min(PAGE_SIZE),
                ],
            }
        });
    }
}

struct ResolvedBatchImages {
    resolved: Vec<crate::vector::ResolvedImage>,
    pages: HashMap<(u64, [u32; 2]), VectorSourcePage>,
    tiled: Vec<(u64, Arc<layer_core::color::source::SourceImage>, [u32; 2])>,
    mips_missing: bool,
}

fn resolve_batch_images(r: &WgpuRasterizer, scene: SceneView<'_>, batch: &Batch) -> ResolvedBatchImages {
    let format = crate::MovingProjection::format_for(r.moving_projection.as_ref(), scene, r.display_precision(scene));
    let space = r.device.working_space();
    let mut resolved = Vec::with_capacity(batch.images.len());
    let mut pages = HashMap::new();
    let mut tiled = Vec::new();
    let mut tiled_seen = HashSet::new();
    let mut mips_missing = false;
    for img in &batch.images {
        let src = img.image.storage();
        let ptr = Arc::as_ptr(src) as usize;
        let bounds = crate::vector::image_source_bounds(img.inverse, batch.origin, batch.size, img.sampling, img.image.extent);
        if let Some(requested) = vector_uses_moving_mip(r, &img.image, img.inverse.0, img.sampling) {
            if bounds.is_empty() {
                resolved.push(crate::vector::ResolvedImage {
                    source_key: vector_source_key(0, ptr, 0, [0, 0]),
                    inverse: img.inverse,
                    extent: img.image.extent,
                    sampling: img.sampling,
                });
                continue;
            }
            if let Some(mip) = r
                .moving_images
                .lookup(img.image.id(), src, requested, bounds, format, space)
                .filter(|mip| mip.level <= requested || !r.moving_images.pending())
            {
                let (entry, source_key) = mip_resolved_image(ptr, img.inverse, img.sampling, &mip);
                insert_mip_pages(&mut pages, source_key, &entry, batch.origin, batch.size, &mip);
                resolved.push(entry);
            } else {
                mips_missing = true;
            }
        } else {
            let source_key = vector_source_key(0, ptr, 0, [0, 0]);
            for coord in crate::page_coordinates(bounds) {
                if tiled_seen.insert((source_key, coord)) {
                    tiled.push((source_key, src.clone(), coord));
                }
            }
            resolved.push(crate::vector::ResolvedImage {
                source_key,
                inverse: img.inverse,
                extent: img.image.extent,
                sampling: img.sampling,
            });
        }
    }
    ResolvedBatchImages { resolved, pages, tiled, mips_missing }
}

impl Scene {
    pub(crate) fn begin_vector_frame(&mut self) { self.vectors.begin_frame(); }
    pub(super) fn vectors_deferred(&self) -> bool { self.vectors.deferred }
    pub(super) fn vector_palette(r: &WgpuRasterizer, packet: FramePacket<'_>) -> (layer_core::color::RgbSpace, layer_core::BlendSpace) {
        (r.device.working_space(), packet.blend_space)
    }
    pub(super) fn declare_vector_images(
        r: &WgpuRasterizer,
        scene: SceneView<'_>,
        owner: OccurrenceHandle,
        origin: [i64; 2],
        level: i32,
        size: [u32; 2],
        accepted: &mut sources::AcceptedInputs,
    ) -> Result<(), GpuRasterError> {
        let Some(object) = scene.vector_layer(owner) else {
            return Ok(());
        };
        if !object.has_tree_or_text() {
            return Ok(());
        }
        let plan = object.draw_plan();
        if plan.bindings.is_empty() {
            return Ok(());
        }
        let scale = display_mips::texels_per_doc(level);
        let offset = scene.occurrence_offset64(owner);
        let level_origin = origin.map(|v| display_mips::doc_to_texel_i64(v, level));
        let base_m = Affine64([scale, 0.0, 0.0, scale, offset[0] * scale, offset[1] * scale]).compose(object.transform());
        let mut seen = HashSet::new();
        for op in plan.ops.iter() {
            let PlanOp::Image { binding, placement, .. } = op else {
                continue;
            };
            let Some(b) = plan.bindings.get(binding.0 as usize) else {
                continue;
            };
            let Some(inv) = base_m.compose(*placement).inverse() else {
                continue;
            };
            if vector_uses_moving_mip(r, &b.image, inv.0, b.sampling).is_some() {
                continue;
            }
            let bounds = crate::vector::image_source_bounds(inv, level_origin, size, b.sampling, b.image.extent);
            if bounds.is_empty() {
                continue;
            }
            let src = b.image.storage();
            let ptr = Arc::as_ptr(src) as usize;
            for coord in crate::page_coordinates(bounds) {
                if seen.insert((ptr, coord)) {
                    let _ = accepted.image(r, src, coord)?;
                }
            }
        }
        Ok(())
    }
    pub(super) fn push_vector_job(
        &mut self,
        r: &WgpuRasterizer,
        scene: SceneView<'_>,
        batch: Batch,
        output: wgpu::TextureView,
        accepted: &mut sources::AcceptedInputs,
    ) -> Result<(), GpuRasterError> {
        if batch.tile_count() == 0 {
            return Ok(());
        }
        if batch.images.is_empty() {
            self.jobs.push(Job::Vector(Box::new(VectorJob {
                batch,
                output,
                resolved: Vec::new(),
                pages: HashMap::new(),
            })));
            return Ok(());
        }
        let mut batch_images = resolve_batch_images(r, scene, &batch);
        if batch_images.mips_missing {
            return Err(GpuRasterError::NotReady);
        }
        for (source_key, source, coord) in batch_images.tiled {
            let mut read = accepted.image(r, &source, coord)?;
            for pending in std::mem::take(&mut read.pending) {
                self.enqueue_source_decode(pending);
            }
            batch_images.pages.insert((source_key, coord), VectorSourcePage::Tile(read.sampled().take(&mut self.complete)));
        }
        self.jobs.push(Job::Vector(Box::new(VectorJob {
            batch,
            output,
            resolved: batch_images.resolved,
            pages: batch_images.pages,
        })));
        Ok(())
    }
    #[allow(clippy::type_complexity)]
    fn resolve_direct_vector_sources(
        &mut self,
        r: &mut WgpuRasterizer,
        packet: FramePacket<'_>,
        encoder: &mut crate::submission::CommandEncoder,
        batch: &Batch,
        class: Class,
        step_mips: bool,
    ) -> Result<(Vec<crate::vector::ResolvedImage>, HashMap<(u64, [u32; 2]), VectorSourcePage>, Option<sources::AcceptedInputs>), GpuRasterError> {
        if batch.images.is_empty() {
            return Ok((Vec::new(), HashMap::new(), None));
        }
        if step_mips && !r.snapshot_worker {
            r.prepare_moving_projection(packet)?;
        }
        let mut batch_images = resolve_batch_images(r, packet.scene, batch);
        if batch_images.mips_missing {
            if step_mips && !r.snapshot_worker {
                let mut work = super::WorkBudget::idle();
                let _ = r.prepare_moving_images(packet, encoder, &mut work)?;
                batch_images = resolve_batch_images(r, packet.scene, batch);
            }
            if batch_images.mips_missing {
                return Err(GpuRasterError::NotReady);
            }
        }
        if batch_images.tiled.is_empty() {
            return Ok((batch_images.resolved, batch_images.pages, None));
        }
        let mut requested = sources::Inputs::default();
        for (_, source, coord) in &batch_images.tiled {
            requested.image(source, *coord, r.document_color().space);
        }
        let inputs = requested.accept_query(r, Some(self), class, crate::frame_demand::Allowance::Fresh)?;
        if !inputs.prepare(r)? {
            return Err(GpuRasterError::NotReady);
        }
        r.source_tiles.get_mut().flush_retired(encoder);
        for (source_key, source, coord) in batch_images.tiled {
            let read = sources::accepted_image(&inputs, &source, coord)?;
            if !read.encode(r, encoder, class)? {
                return Err(GpuRasterError::NotReady);
            }
            batch_images.pages.insert((source_key, coord), VectorSourcePage::Tile(read.sampled().uncertified()));
        }
        Ok((batch_images.resolved, batch_images.pages, Some(inputs)))
    }
    pub(super) fn vector_tile(
        &mut self,
        r: &WgpuRasterizer,
        packet: FramePacket<'_>,
        owner: OccurrenceHandle,
        coordinate: [u32; 2],
        accepted: &mut sources::AcceptedInputs,
    ) -> Result<usize, GpuRasterError> {
        let origin = coordinate.map(|v| i64::from(v * PAGE_SIZE));
        if accepted.declaring() {
            Self::declare_vector_images(r, packet.scene, owner, origin, 0, [PAGE_SIZE; 2], accepted)?;
            return self.alloc(r, wgpu::Color::TRANSPARENT);
        }
        let preview = r.vector_preview.as_ref().filter(|p| self.object_display && p.owner == owner).map(|p| p.paths.clone());
        let batch = self.vectors.batch_with(packet.scene, owner, &VectorItems::All, origin, 0, [PAGE_SIZE; 2], packet.document_extent, Self::vector_palette(r, packet), preview.as_ref(), false);
        let output = self.alloc(r, wgpu::Color::TRANSPARENT)?;
        self.push_vector_job(r, packet.scene, batch, self.pool[output].view.clone(), accepted)?;
        Ok(output)
    }
    pub(super) fn vector_thumbnail(&mut self, r: &mut WgpuRasterizer, packet: FramePacket<'_>, owner: OccurrenceHandle, grid: display_mips::Plan,
        encoder: &mut crate::submission::CommandEncoder) -> Result<Option<(wgpu::Texture, wgpu::TextureView)>, GpuRasterError> {
        let batch = self.vectors.batch_with(packet.scene, owner, &VectorItems::All, [0, 0], grid.level, grid.size, packet.document_extent, (r.device.working_space(), layer_core::BlendSpace::Linear), None, false);
        if batch.tile_count() == 0 {
            let target = create_color_target(&r.device, [PAGE_SIZE; 2], "vector layer thumbnail");
            r.encode_clear(encoder, &target.1, "vector layer thumbnail");
            return Ok(Some(target));
        }
        let (resolved, pages, inputs) = match self.resolve_direct_vector_sources(r, packet, encoder, &batch, Class::Navigator, true) {
            Ok(ready) => ready,
            Err(error) if error.is_preparation_pending() => return Ok(None),
            Err(error) => return Err(error),
        };
        let target = create_color_target(&r.device, [PAGE_SIZE; 2], "vector layer thumbnail");
        r.encode_clear(encoder, &target.1, "vector layer thumbnail");
        match self.vectors.encode(r, encoder, &VectorJob { batch, output: target.1.clone(), resolved, pages }) {
            Ok(()) => {
                if let Some(inputs) = inputs {
                    inputs.track(encoder);
                }
                Ok(Some(target))
            }
            Err(error) if error.is_preparation_pending() => Ok(None),
            Err(error) => Err(error),
        }
    }
    pub(super) fn vector_damage(&mut self, r: &WgpuRasterizer, packet: FramePacket<'_>) {
        self.vectors.deferred = false;
        self.vectors.wake = r.preparation_wake.clone();
        self.vectors.retain(packet.scene);
        let palette = Self::vector_palette(r, packet);
        self.vectors.advance(packet.scene, palette);
        for &owner in packet.scene.order() { self.vectors.damage(packet.scene, owner, palette); }
        self.vectors.trim();
        crate::performance_trace::counter(c"Capy vector paths derived", self.vectors.derived_paths());
    }
    pub(crate) fn presented_motion(&self, motion: &layer_render::VectorMotion, layer: &VectorObject, offset: [i64; 2], edit: Option<&MotionEdit>, rebuild: bool) -> Option<(&wgpu::TextureView, DocRect, i32, [u32; 2], u64)> {
        let rebuilt = rebuild.then(|| motion.transform.0.map(f64::to_bits));
        let image = self.vectors.motion.as_ref().filter(|m| m.key.matches_content(motion.owner, &motion.items, layer, offset, edit, rebuilt))?;
        Some((&image.image.view, image.window, image.image.plan.level, [image.image.texture.width(), image.image.texture.height()], image.revision))
    }
    pub(super) fn prepare_presented_motion(&mut self, r: &mut WgpuRasterizer, packet: FramePacket<'_>, encoder: &mut crate::submission::CommandEncoder) -> Result<(), GpuRasterError> {
        let presented = r.vector_motion_drawn.as_ref().filter(|_| r.vector_motion_split.is_some()).map(|(motion, bounds)| (motion.owner, Moving(motion.items.clone()), *bounds, Some(motion.transform)))
            .or_else(|| r.vector_prepared.as_ref().map(|((_, (owner, items), bounds), ..)| (*owner, items.clone(), *bounds, None)));
        let edit = r.vector_motion_edit_drawn.clone();
        if edited_paths(edit.as_ref()).is_empty() { self.vectors.release_replacements(); }
        let Some((owner, items, bounds, active_transform)) = presented else {
            if r.vector_motion_drawn.is_none() { self.vectors.release_motion(); }
            return Ok(());
        };
        let Some(layer) = packet.scene.vector_layer(owner).cloned() else { return Ok(()); };
        let offset = packet.scene.occurrence_offset64(owner).map(|v| v as i64);
        let needs_rebuild = if active_transform.is_some() { r.vector_motion_rebuilt.is_some() } else { motion_needs_rebuild(packet.scene, owner, &items.0, None) };
        let rebuilt = needs_rebuild.then(|| active_transform.unwrap_or_default().0.map(f64::to_bits));
        let extent = packet.document_extent;
        let area = bounds.in_frame(extent);
        let display = r.scale_display.as_ref().map_or(0, |cache| cache.plan.level);
        let level = (display..display_mips::MAX_LEVEL as i32).find(|&level| {
            let texels = if level >= 0 { area.area() >> (2 * level) } else { area.area().checked_shl(2 * (-level) as u32).unwrap_or(u64::MAX) };
            texels <= MOTION_PIXELS
        }).unwrap_or(display_mips::MAX_LEVEL as i32);
        let key = MotionImageKey { owner, items, layer, level, offset, edit: edit.clone(), rebuilt };
        if self.vectors.motion.as_ref().is_some_and(|m| m.key == key) || area.is_empty() { return Ok(()); }
        if active_transform.is_none() && r.artwork_frame.as_ref().is_some_and(|frame| {
            let prev = frame.scene.view();
            !prev.vector_layer(owner).is_some_and(|old| old.same_root(&key.layer))
                || prev.occurrence_offset64(owner).map(|v| v as i64) != offset
        }) {
            self.vectors.deferred = true;
            return Ok(());
        }
        let palette = Self::vector_palette(r, packet);
        let plan = display_mips::Plan::window(extent, level, DocRect::from(area).aligned(display_mips::doc_align(level)).in_frame(extent));
        let shown = self.vectors.motion.as_ref().is_some_and(|m| m.key.same_content(&key));
        if !needs_rebuild && shown && !self.vectors.motion_ready(packet.scene, owner, &key.items.0, plan.doc_bounds.min, level, plan.size, extent, palette) {
            self.vectors.deferred = true;
            return Ok(());
        }
        let image = self.vectors.motion_image(r, plan);
        let batch = match (&r.vector_motion_rebuilt, &edit) {
            (Some(rebuilt), edit) => self.vectors.rebuilt_motion_batch(rebuilt, edited_paths(edit.as_ref()), packet.scene, owner, plan.doc_bounds.min, level, plan.size, extent, palette),
            (None, Some(edit)) => self.vectors.replacement_batch(edit.paths(), packet.scene, owner, plan.doc_bounds.min, level, plan.size, extent, palette),
            (None, None) => self.vectors.motion_batch(packet.scene, owner, &key.items.0, plan.doc_bounds.min, level, plan.size, extent, palette),
        };
        r.encode_clear(encoder, &image.view, "vector motion");
        if batch.tile_count() > 0 {
            let (resolved, pages, inputs) = match self.resolve_direct_vector_sources(r, packet, encoder, &batch, Class::Visible, false) {
                Ok(ready) => ready,
                Err(error) if error.is_preparation_pending() => {
                    self.vectors.deferred = true;
                    return Ok(());
                }
                Err(error) => return Err(error),
            };
            match self.vectors.encode(r, encoder, &VectorJob { batch, output: image.view.clone(), resolved, pages }) {
                Ok(()) => {}
                Err(error) if error.is_preparation_pending() => {
                    self.vectors.deferred = true;
                    return Ok(());
                }
                Err(error) => return Err(error),
            }
            if let Some(inputs) = inputs {
                inputs.track(encoder);
            }
        }
        self.vectors.replace_motion(MotionImage { key, window: plan.doc_bounds, image, revision: 0 });
        Ok(())
    }
}

impl Vectors {
    /// Whether every path baking `owner` within `extent` draws has its
    /// full-resolution geometry. The rest is derived off the canvas thread, or
    /// within the frame's derivation time where there are no threads.
    pub fn bake_ready(&mut self, scene: SceneView<'_>, owner: OccurrenceHandle, extent: [u32; 2], palette: (layer_core::color::RgbSpace, layer_core::BlendSpace), wake: Option<&crate::residency::Wake>) -> bool {
        let (Some(handle), Some(object)) = (scene.vector_handle(owner), scene.vector_layer(owner)) else { return true };
        let offset = scene.occurrence_offset64(owner);
        let integer = offset.map(|v| v as i64);
        let transform = object.transform();
        let key = (handle, integer, extent, transform.0.map(f64::to_bits));
        let frame_number = self.frame;
        self.baked.insert(handle, frame_number);
        let pool = self.pool.get_or_insert_with(|| Pool::charged(POOL_BYTES, &self.tier));
        let layer = self.layers.entry(handle).or_default();
        layer.update(object, palette, pool);
        let mut running = false;
        if let Some(at) = self.baking.iter().position(|baking| baking.key == key) {
            loop {
                match self.baking[at].results.try_recv() {
                    Ok(baked) => for (slot, generation, bake_key, derived) in baked {
                        let Some(item) = layer.items.get_mut(slot as usize).and_then(Option::as_mut)
                            .filter(|item| item.generation == generation && item.source.matches_bake(&bake_key)) else { continue };
                        let geometry = Arc::new(derived);
                        if let Some(existing) = item.derived(0, integer, None) {
                            if !item.derived[existing].geometry.incomplete_outline {
                                continue;
                            }
                            if let Some(base) = item.derived[existing].base.take() {
                                pool.retire(base, &item.derived[existing].geometry);
                            }
                            layer.derived_bytes = layer.derived_bytes.saturating_sub(item.derived[existing].geometry.bytes());
                            layer.derived_bytes += geometry.bytes();
                            item.derived[existing].geometry = geometry;
                            item.derived[existing].used = frame_number;
                        } else {
                            layer.derived_bytes += geometry.bytes();
                            item.derived.push(Derived { level: 0, offset: integer, chunk: None, geometry, base: None, used: frame_number });
                        }
                    },
                    Err(std::sync::mpsc::TryRecvError::Empty) => { running = true; break; }
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => { self.baking.swap_remove(at); break; }
                }
            }
        }
        let mut missing = Vec::new();
        for (slot, item) in layer.items.iter_mut().enumerate().filter_map(|(slot, item)| Some((slot as u32, item.as_mut()?))) {
            match item.derived(0, integer, None) {
                Some(at) if !item.derived[at].geometry.incomplete_outline => item.derived[at].used = frame_number,
                _ => missing.push((slot, item.generation, item.source.clone())),
            }
        }
        if missing.is_empty() || running { return missing.is_empty(); }
        let frame = level_frame(offset, transform, 0, extent);
        if cfg!(target_arch = "wasm32") {
            let deadline = web_time::Instant::now() + DERIVE_TIME;
            let LayerCache { items, derived_bytes, derived_paths, .. } = layer;
            let derived = missing.into_iter().all(|(slot, _, _)| {
                if web_time::Instant::now() >= deadline {
                    return false;
                }
                let item = items[slot as usize].as_mut().unwrap();
                let at = item.derived_at(0, integer, None, &frame, None, derived_bytes, derived_paths);
                if item.derived[at].geometry.incomplete_outline {
                    if let Some(base) = item.derived[at].base.take() {
                        pool.retire(base, &item.derived[at].geometry);
                    }
                    let exact = Arc::new(item.source.derive(&frame, None));
                    *derived_bytes = derived_bytes.saturating_sub(item.derived[at].geometry.bytes());
                    *derived_bytes += exact.bytes();
                    item.derived[at].geometry = exact;
                }
                item.derived[at].used = frame_number;
                true
            });
            self.deferred |= !derived;
            return derived;
        }
        self.baking.push(Baking { key, results: derive_off_thread(missing, frame, wake.cloned()) });
        false
    }
    /// Paths the canvas thread derived or waited for.
    pub fn derived_paths(&self) -> u64 { self.derived_paths + self.layers.values().map(|layer| layer.derived_paths).sum::<u64>() }
    pub(super) fn motion_image(&mut self, r: &WgpuRasterizer, plan: display_mips::Plan) -> super::Image {
        let size = plan.size.map(|n| n.div_ceil(256) * 256);
        let fits = |image: &super::Image| image.texture.width() >= plan.size[0] && image.texture.height() >= plan.size[1]
            && u64::from(image.texture.width()) * u64::from(image.texture.height()) <= 4 * u64::from(size[0]) * u64::from(size[1]);
        if self.spare_motion.as_ref().is_none_or(|image|!fits(image)) {
            self.spare_motion = Some(super::Image::new(r, display_mips::Plan { size, ..plan }, "vector motion"));
            self.account_motion();
        }
        let image = self.spare_motion.as_ref().unwrap().clone();
        super::Image { plan, ..image }
    }
    pub(super) fn replace_motion(&mut self, motion: MotionImage) {
        if self.spare_motion.as_ref().is_some_and(|image|image.texture==motion.image.texture) { self.spare_motion = None; }
        self.motion_revision += 1;
        let texture = motion.image.texture.clone();
        if let Some(old) = self.motion.replace(MotionImage { revision: self.motion_revision, ..motion })
            && old.image.texture != texture { self.spare_motion = Some(old.image); }
        self.account_motion();
    }
    fn release_motion(&mut self) {
        if let Some(old) = self.motion.take() { self.spare_motion = Some(old.image); }
        if let (Some(pool), Some((.., drawn))) = (self.pool.as_mut(), self.rebuilt_motion.take()) {
            for (_, (geometry, base, _)) in drawn { pool.retire(base, &geometry); }
        }
        for layer in self.layers.values_mut() { layer.between = None; }
        self.account_motion();
    }
    fn account_motion(&mut self) {
        self.motion_charge = Some(self.tier.charge(self.motion.as_ref().map_or(0, |motion| motion.image.bytes()) + self.spare_motion.as_ref().map_or(0, super::Image::bytes)));
    }
    pub(super) fn charged(tier: &Arc<crate::residency::Tier>) -> Self {
        Self { tier: tier.clone(), batches: crate::vector::Arena::charged(tier), ..Default::default() }
    }
    #[expect(clippy::too_many_arguments, reason = "Motion readiness names its layer, items, window, level, extent and color domain")]
    pub fn motion_ready(&mut self, scene: SceneView<'_>, owner: OccurrenceHandle, items: &BTreeSet<ItemId>, origin: [i64; 2], level: i32, size: [u32; 2], extent: [u32; 2], palette: (layer_core::color::RgbSpace, layer_core::BlendSpace)) -> bool {
        let (Some(handle), Some(object)) = (scene.vector_handle(owner), scene.vector_layer(owner)) else { return true };
        let pool = self.pool.get_or_insert_with(|| Pool::charged(POOL_BYTES, &self.tier));
        let layer = self.layers.entry(handle).or_default();
        layer.update(object, palette, pool);
        let units = plan_motion(object, items).units;
        let slots = units.iter().filter_map(|id| layer.ids.get(id).copied()).collect();
        let window_tiles = window_tile_bounds(origin, level, size, extent);
        self.derive_within_deadline(handle, slots, scene.occurrence_offset64(owner), level, window_tiles, extent)
    }
    fn derive_within_deadline(&mut self, handle: VectorHandle, slots: Vec<u32>, offset: [f64; 2], level: i32, window_tiles: [i32; 4], extent: [u32; 2]) -> bool {
        let (scale, doc, integer, frame_number) = (display_mips::texels_per_doc(level), level_tiles(level, extent), offset.map(|v| v as i64), self.frame);
        self.levels.insert((handle, level), frame_number);
        let outline_limit = *self.outline_deadline.get_or_insert_with(|| web_time::Instant::now() + OUTLINE_TIME);
        let mut to_refine = Vec::new();
        let Some(layer) = self.layers.get_mut(&handle) else { return true };
        let transform = layer.root.transform();
        let mut all_done = true;
        for slot in slots {
            let item = layer.items[slot as usize].as_mut().unwrap();
            let bounds = item.bounds;
            let completed = for_item_chunks(bounds, offset, level, scale, window_tiles, doc, |chunk, clip| {
                if item.derived(level, integer, chunk).is_some() { return true; }
                let now = web_time::Instant::now();
                if self.deadline.is_some_and(|deadline| now > deadline) { self.deferred = true; return false; }
                self.deadline.get_or_insert(now + DERIVE_TIME);
                let frame = Frame { scale, origin: offset, transform, clip };
                let at = item.derived_at(level, integer, chunk, &frame, Some(outline_limit), &mut layer.derived_bytes, &mut layer.derived_paths);
                item.derived[at].used = frame_number;
                if item.derived[at].geometry.incomplete_outline {
                    to_refine.push(OutlineJob {
                        key: (handle, slot, item.generation, level, integer, chunk),
                        source: item.source.clone(),
                        frame,
                    });
                }
                true
            });
            if !completed {
                all_done = false;
                break;
            }
        }
        for job in to_refine {
            self.outlines.enqueue(job, self.wake.clone());
            self.deferred = true;
        }
        all_done
    }
    pub fn begin_frame(&mut self) {
        self.frame += 1;
        self.deadline = None;
        self.outline_deadline = None;
        self.last_incomplete = false;
        self.batches.restart();
        if let Some(pool) = &mut self.pool { pool.restart(); }
    }
    pub(super) fn last_incomplete(&self) -> bool { self.last_incomplete }
    pub fn retain(&mut self, scene: SceneView<'_>) {
        let frame = self.frame;
        self.baked.retain(|_, used| *used + 2 >= frame);
        let live: HashSet<VectorHandle> = scene.order().iter().filter_map(|h| scene.vector_handle(*h)).chain(self.baked.keys().copied()).collect();
        let pool = self.pool.get_or_insert_with(|| Pool::charged(POOL_BYTES, &self.tier));
        let dropped = &mut self.derived_paths;
        self.layers.retain(|handle, layer| {
            let keep = live.contains(handle);
            if !keep {
                *dropped += layer.derived_paths;
                for item in layer.items.iter().flatten() { for d in &item.derived { if let Some(b) = d.base { pool.retire(b, &d.geometry); } } }
            }
            keep
        });
    }
    fn job_is_live(&self, key: OutlineKey) -> bool {
        let (handle, slot, generation, level, integer, chunk) = key;
        let Some(layer) = self.layers.get(&handle) else { return false };
        let Some(item) = layer.items.get(slot as usize).and_then(Option::as_ref) else { return false };
        if item.generation != generation {
            return false;
        }
        item.derived(level, integer, chunk)
            .is_none_or(|at| item.derived[at].geometry.incomplete_outline)
    }
    fn install_outline(&mut self, key: OutlineKey, geometry: LevelGeometry) {
        let (handle, slot, generation, level, integer, chunk) = key;
        let Some(layer) = self.layers.get_mut(&handle) else { return };
        let Some(item) = layer.items.get_mut(slot as usize).and_then(Option::as_mut) else { return };
        if item.generation != generation {
            return;
        }
        let geometry = Arc::new(geometry);
        if let Some(at) = item.derived(level, integer, chunk) {
            if let (Some(pool), Some(base)) = (self.pool.as_mut(), item.derived[at].base.take()) {
                pool.retire(base, &item.derived[at].geometry);
            }
            layer.derived_bytes = layer.derived_bytes.saturating_sub(item.derived[at].geometry.bytes());
            layer.derived_bytes += geometry.bytes();
            item.derived[at].geometry = geometry;
            item.derived[at].used = self.frame;
        } else {
            layer.derived_bytes += geometry.bytes();
            item.derived.push(Derived { level, offset: integer, chunk, geometry, base: None, used: self.frame });
        }
        layer.pending.damage.push(item.bounds);
        layer.pending.touched.push(slot);
    }
    fn step_inline_outlines(&mut self, deadline: web_time::Instant) {
        while let Some(job) = self.outlines.pop_inline() {
            if !self.job_is_live(job.key) {
                continue;
            }
            if web_time::Instant::now() >= deadline {
                self.outlines.requeue_inline(job);
                break;
            }
            match job.source.derive_step(&job.frame, deadline) {
                Some(geometry) => self.install_outline(job.key, geometry),
                None => {
                    self.outlines.requeue_inline(job);
                    break;
                }
            }
        }
    }
    fn poll_outlines(&mut self) {
        while let Ok((key, geometry)) = self.outlines.rx.try_recv() {
            self.install_outline(key, geometry);
        }
        if !self.outlines.is_running() && self.outlines.has_work() {
            let limit = *self.outline_deadline.get_or_insert_with(|| web_time::Instant::now() + OUTLINE_TIME);
            self.step_inline_outlines(limit);
        }
        if self.outlines.has_work() {
            self.deferred = true;
        }
    }
    fn advance(&mut self, scene: SceneView<'_>, palette: (layer_core::color::RgbSpace, layer_core::BlendSpace)) {
        self.poll_outlines();
        for waiting in std::mem::take(&mut self.waiting) {
            if self.deadline.is_some_and(|deadline| web_time::Instant::now() > deadline) {
                self.deferred = true;
                self.waiting.push(waiting);
                continue;
            }
            let Some((handle, slots, offset)) = self.window_slots(scene, waiting, palette, &VectorItems::All) else { continue };
            let window_tiles = window_tile_bounds(waiting.origin, waiting.level, waiting.size, waiting.extent);
            if self.entries(handle, slots, offset, waiting.level, window_tiles, waiting.extent, true, true).1 {
                self.deferred = true;
                self.waiting.push(waiting);
            }
        }
    }
    fn window_slots(&mut self, scene: SceneView<'_>, at: Waiting, palette: (layer_core::color::RgbSpace, layer_core::BlendSpace), items: &VectorItems) -> Option<(VectorHandle, Vec<u32>, [f64; 2])> {
        let handle = scene.vector_handle(at.owner)?;
        let object = scene.vector(handle)?;
        let offset = scene.occurrence_offset64(at.owner);
        self.stamp += 1;
        let stamp = self.stamp;
        let side = f64::from(display_mips::doc_per_texel(at.level));
        let pad = if at.level >= 0 { 16. } else { (16. * side).max(1.) };
        let pool = self.pool.get_or_insert_with(|| Pool::charged(POOL_BYTES, &self.tier));
        let layer = self.layers.entry(handle).or_default();
        layer.update(object, palette, pool);
        let top = layer.top_order(items);
        let excluded = layer.excluded_units(items);
        let x0 = (at.origin[0] - offset[0].floor() as i64) as f64;
        let y0 = (at.origin[1] - offset[1].floor() as i64) as f64;
        let window = [x0, y0, x0 + f64::from(at.size[0]) * side, y0 + f64::from(at.size[1]) * side];
        let [cx0, cy0, cx1, cy1] = cells([window[0] - pad, window[1] - pad, window[2] + pad, window[3] + pad]);
        let mut slots = Vec::new();
        for y in cy0..cy1 { for x in cx0..cx1 {
            for slot in layer.grid.get(&[x, y]).into_iter().flatten() {
                let order = layer.order(layer.items[*slot as usize].as_ref().unwrap());
                let item = layer.items[*slot as usize].as_mut().unwrap();
                if item.seen == stamp { continue; }
                item.seen = stamp;
                let b = item.bounds;
                if !items.draws_with(excluded.as_ref(), item.source.id(), order, top) || b[2] < window[0] - pad || b[0] > window[2] + pad || b[3] < window[1] - pad || b[1] > window[3] + pad { continue; }
                slots.push(*slot);
            }
        }}
        Some((handle, slots, offset))
    }
    #[expect(clippy::too_many_arguments, reason = "A window names its layer, items, placement, level, extent and color domain")]
    pub fn window_ready(&mut self, scene: SceneView<'_>, owner: OccurrenceHandle, items: &VectorItems, origin: [i64; 2], level: i32, size: [u32; 2], extent: [u32; 2], palette: (layer_core::color::RgbSpace, layer_core::BlendSpace)) -> bool {
        let Some((handle, slots, offset)) = self.window_slots(scene, Waiting { owner, origin, level, size, extent }, palette, items) else { return true };
        let window_tiles = window_tile_bounds(origin, level, size, extent);
        self.derive_within_deadline(handle, slots, offset, level, window_tiles, extent)
    }
    pub fn damage(&mut self, scene: SceneView<'_>, owner: OccurrenceHandle, palette: (layer_core::color::RgbSpace, layer_core::BlendSpace)) {
        let Some(handle) = scene.vector_handle(owner) else { return };
        let Some(object) = scene.vector(handle) else { return };
        let pool = self.pool.get_or_insert_with(|| Pool::charged(POOL_BYTES, &self.tier));
        let layer = self.layers.entry(handle).or_default();
        layer.update(object, palette, pool);
        if layer.change.to.same_root(&layer.root) && layer.pending.damage.is_empty() && !layer.pending.full { return; }
        let from = std::mem::take(&mut layer.change.to);
        layer.change = Change { from, to: layer.root.clone(), ..std::mem::take(&mut layer.pending) };
    }
    pub fn changes_from(&self, scene: SceneView<'_>, owner: OccurrenceHandle, previous: &VectorObject) -> bool {
        let (Some(handle), Some(object)) = (scene.vector_handle(owner), scene.vector_layer(owner)) else { return false };
        self.layers.get(&handle).is_some_and(|layer| layer.change.from.same_root(previous) && layer.change.to.same_root(object))
    }
    pub fn bounds(scene: SceneView<'_>, owner: OccurrenceHandle) -> DocRect {
        let Some(object) = scene.vector_layer(owner) else { return DocRect::default() };
        let offset = scene.occurrence_offset64(owner);
        object.bounds().map_or(DocRect::default(), |[x0, y0, x1, y1]| DocRect {
            min: [(x0 + offset[0]).floor() as i64 - 16, (y0 + offset[1]).floor() as i64 - 16],
            max: [(x1 + offset[0]).ceil() as i64 + 16, (y1 + offset[1]).ceil() as i64 + 16],
        })
    }
    #[expect(clippy::too_many_arguments, reason = "A window names its layer, drawn items, placement, level, extent and color domain")]
    pub fn batch(&mut self, scene: SceneView<'_>, owner: OccurrenceHandle, items: &VectorItems, origin: [i64; 2], level: i32, size: [u32; 2], extent: [u32; 2], palette: (layer_core::color::RgbSpace, layer_core::BlendSpace)) -> Batch {
        self.batch_with(scene, owner, items, origin, level, size, extent, palette, None, true)
    }
    #[expect(clippy::too_many_arguments, reason = "A window names its layer, drawn items, placement, level, extent and color domain")]
    pub fn repaint_batch(&mut self, scene: SceneView<'_>, owner: OccurrenceHandle, items: &VectorItems, from_all: bool, origin: [i64; 2], level: i32, size: [u32; 2], extent: [u32; 2], palette: (layer_core::color::RgbSpace, layer_core::BlendSpace)) -> Option<Batch> {
        let handle = scene.vector_handle(owner)?;
        let object = scene.vector(handle)?;
        let pool = self.pool.get_or_insert_with(|| Pool::charged(POOL_BYTES, &self.tier));
        let layer = self.layers.get_mut(&handle)?;
        layer.update(object, palette, pool);
        if !from_all { layer.change.damage()?; }
        let top = layer.top_order(items);
        let excluded = layer.excluded_units(items);
        let offset = scene.occurrence_offset64(owner);
        let side = f64::from(display_mips::doc_per_texel(level));
        let scale = display_mips::texels_per_doc(level);
        let pad = if level >= 0 { 16. } else { (16. * side).max(1.) };
        let tile = i64::from(TILE);
        let level_origin = origin.map(|v| display_mips::doc_to_texel_i64(v, level));
        let t0 = level_origin.map(|v| v.div_euclid(tile) as i32);
        let t1 = [0, 1].map(|i| (level_origin[i] + i64::from(size[i]) + tile - 1).div_euclid(tile) as i32);
        let doc = level_tiles(level, extent);
        let window_tiles = [t0[0].max(0), t0[1].max(0), t1[0].min(doc[0]), t1[1].min(doc[1])];
        let columns = (t1[0] - t0[0]).max(0) as usize;
        let rows = (t1[1] - t0[1]).max(0) as usize;
        let mut mask = vec![false; columns * rows];
        let integer_offset = offset.map(|v| v as i64);
        let window = [0, 1].map(|i| (origin[i] as f64 - offset[i], origin[i] as f64 - offset[i] + f64::from(size[i]) * side));
        let [cx0, cy0, cx1, cy1] = cells([window[0].0 - pad, window[1].0 - pad, window[0].1 + pad, window[1].1 + pad]);
        let inside = |b: [f64; 4]| b[2] >= window[0].0 - pad && b[0] <= window[0].1 + pad && b[3] >= window[1].0 - pad && b[1] <= window[1].1 + pad;
        let leaving_slots = if from_all {
            self.stamp += 1;
            let stamp = self.stamp;
            let layer = self.layers.get_mut(&handle)?;
            let mut leaving = Vec::new();
            for y in cy0..cy1 { for x in cx0..cx1 {
                for slot in layer.grid.get(&[x, y]).into_iter().flatten() {
                    let order = layer.order(layer.items[*slot as usize].as_ref().unwrap());
                    let item = layer.items[*slot as usize].as_mut().unwrap();
                    if item.seen == stamp { continue; }
                    item.seen = stamp;
                    if !item.source.hidden() && !items.draws_with(excluded.as_ref(), item.source.id(), order, top) && inside(item.bounds) { leaving.push(*slot); }
                }
            }}
            leaving
        } else {
            Vec::new()
        };
        let outline_limit = *self.outline_deadline.get_or_insert_with(|| web_time::Instant::now() + OUTLINE_TIME);
        let layer = self.layers.get_mut(&handle)?;
        let transform = layer.root.transform();
        let LayerCache { items: layer_items, change, derived_bytes, derived_paths, .. } = layer;
        let mut to_refine = Vec::new();
        let mut mark = |slot: Option<u32>, item: &mut Item| if inside(item.bounds) {
            for_item_chunks(item.bounds, offset, level, scale, window_tiles, doc, |chunk, clip| {
                let frame = Frame { scale, origin: offset, transform, clip };
                let at = item.derived_at(level, integer_offset, chunk, &frame, Some(outline_limit), derived_bytes, derived_paths);
                if let Some(slot) = slot && item.derived[at].geometry.incomplete_outline {
                    to_refine.push(OutlineJob {
                        key: (handle, slot, item.generation, level, integer_offset, chunk),
                        source: item.source.clone(),
                        frame,
                    });
                }
                for t in item.derived[at].geometry.tile_range(t0[1]..t1[1], t0[0]..t1[0]) { mask[(t.tile[1] - t0[1]) as usize * columns + (t.tile[0] - t0[0]) as usize] = true; }
                true
            });
        };
        if from_all {
            for slot in leaving_slots { if let Some(item) = layer_items[slot as usize].as_mut() { mark(Some(slot), item); } }
        } else {
            for item in change.removed.iter_mut() { mark(None, item); }
            for &slot in &change.touched { if let Some(item) = layer_items[slot as usize].as_mut() { mark(Some(slot), item); } }
        }
        for job in to_refine {
            self.outlines.enqueue(job, self.wake.clone());
            self.deferred = true;
        }
        if mask.iter().filter(|m| **m).count() * 2 > mask.len() { return None; }
        let mut covered = vec![0u32; (columns + 1) * (rows + 1)];
        for y in 0..rows { for x in 0..columns {
            covered[(y + 1) * (columns + 1) + x + 1] = u32::from(mask[y * columns + x]) + covered[y * (columns + 1) + x + 1] + covered[(y + 1) * (columns + 1) + x] - covered[y * (columns + 1) + x];
        }}
        let masked = |bounds: [f64; 4]| {
            let tile_of = |v: f64, i: usize| (((v + offset[i]) * scale).floor() as i64).div_euclid(tile) as i32;
            let bounds = [bounds[0] - side, bounds[1] - side, bounds[2] + side, bounds[3] + side];
            let [x0, y0] = [tile_of(bounds[0], 0).max(t0[0]) - t0[0], tile_of(bounds[1], 1).max(t0[1]) - t0[1]].map(|v| v.max(0) as usize);
            let [x1, y1] = [((tile_of(bounds[2], 0) + 1).min(t1[0]) - t0[0]).max(0) as usize, ((tile_of(bounds[3], 1) + 1).min(t1[1]) - t0[1]).max(0) as usize];
            x0 < x1 && y0 < y1 && covered[y1 * (columns + 1) + x1] + covered[y0 * (columns + 1) + x0] > covered[y0 * (columns + 1) + x1] + covered[y1 * (columns + 1) + x0]
        };
        self.stamp += 1;
        let stamp = self.stamp;
        let layer = self.layers.get_mut(&handle)?;
        let mut slots = Vec::new();
        for y in cy0..cy1 { for x in cx0..cx1 {
            for slot in layer.grid.get(&[x, y]).into_iter().flatten() {
                let order = layer.order(layer.items[*slot as usize].as_ref().unwrap());
                let item = layer.items[*slot as usize].as_mut().unwrap();
                if item.seen == stamp { continue; }
                item.seen = stamp;
                if items.draws_with(excluded.as_ref(), item.source.id(), order, top) && masked(item.bounds) { slots.push(*slot); }
            }
        }}
        let (entries, _) = self.entries(handle, slots, offset, level, window_tiles, extent, false, true);
        let layers: Vec<Layer> = entries.iter().map(|(_, (geometry, base, colors))| Layer { geometry, base: *base, colors }).collect();
        let mut batch = Batch::default();
        batch.set_palette(palette);
        batch.build_within(&layers, level_origin, size, Some(&mask));
        Some(batch)
    }
    #[expect(clippy::too_many_arguments, reason = "A window names its layer, items, placement, level, extent and color domain")]
    pub fn motion_batch(&mut self, scene: SceneView<'_>, owner: OccurrenceHandle, items: &BTreeSet<ItemId>, origin: [i64; 2], level: i32, size: [u32; 2], extent: [u32; 2], palette: (layer_core::color::RgbSpace, layer_core::BlendSpace)) -> Batch {
        let mut batch = Batch::default();
        batch.set_palette(palette);
        let (Some(handle), Some(object)) = (scene.vector_handle(owner), scene.vector_layer(owner)) else { return batch };
        let pool = self.pool.get_or_insert_with(|| Pool::charged(POOL_BYTES, &self.tier));
        let layer = self.layers.entry(handle).or_default();
        layer.update(object, palette, pool);
        let units = plan_motion(object, items).units;
        let slots = units.iter().filter_map(|id| layer.ids.get(id).copied()).collect();
        let window_tiles = window_tile_bounds(origin, level, size, extent);
        let (entries, _) = self.entries(handle, slots, scene.occurrence_offset64(owner), level, window_tiles, extent, false, true);
        let layers: Vec<Layer> = entries.iter().map(|(_, (geometry, base, colors))| Layer { geometry, base: *base, colors }).collect();
        batch.build(&layers, origin.map(|v| display_mips::doc_to_texel_i64(v, level)), size);
        batch
    }
    #[expect(clippy::too_many_arguments, reason = "A rebuilt motion batch names what moves, its paths, layer, level, window, extent and color domain")]
    pub fn rebuilt_motion_batch(&mut self, rebuilt: &RebuiltMotion, paths: &[PathItem], scene: SceneView<'_>, owner: OccurrenceHandle, origin: [i64; 2], level: i32, size: [u32; 2], extent: [u32; 2], palette: (layer_core::color::RgbSpace, layer_core::BlendSpace)) -> Batch {
        let mut batch = Batch::default();
        batch.set_palette(palette);
        let (Some(handle), Some(object)) = (scene.vector_handle(owner), scene.vector_layer(owner)) else { return batch };
        let offset = scene.occurrence_offset64(owner);
        let clip = window_clip(origin, level, size, extent);
        let changed: BTreeSet<ItemId> = match &rebuilt.layer {
            Some(layer) => {
                self.derive_rebuilt(layer, &rebuilt.units.changing, handle, rebuilt.shifted(offset), level, clip, palette);
                rebuilt.units.changing.clone()
            }
            None => {
                self.replace(paths, object, offset, level, clip, palette);
                paths.iter().map(|path| path.id).collect()
            }
        };
        let pool = self.pool.get_or_insert_with(|| Pool::charged(POOL_BYTES, &self.tier));
        let layer = self.layers.entry(handle).or_default();
        layer.update(object, palette, pool);
        let unedited = rebuilt.units.changing.difference(&changed).filter_map(|id| layer.ids.get(id).copied()).collect();
        let window_tiles = window_tile_bounds(origin, level, size, extent);
        let between = self.entries_between(&rebuilt.units, handle, offset, level, window_tiles, extent);
        let incomplete = self.last_incomplete;
        let (unedited, _) = self.entries(handle, unedited, offset, level, window_tiles, extent, false, true);
        self.last_incomplete |= incomplete;
        let layer = &self.layers[&handle];
        let order = |id: &ItemId| Some(layer.order(layer.items[*layer.ids.get(id)? as usize].as_ref()?));
        let mut layers: Vec<(u64, Layer)> = between.iter().chain(&unedited).map(|(order, (geometry, base, colors))| (*order, Layer { geometry, base: *base, colors })).collect();
        if rebuilt.layer.is_some() {
            let drawn = self.rebuilt_motion.iter().flat_map(|(.., drawn)| drawn);
            self.last_incomplete |= drawn.clone().any(|(_, (geometry, _, _))| geometry.incomplete_outline);
            layers.extend(drawn.filter_map(|(id, (geometry, base, colors))| Some((order(id)?, Layer { geometry, base: *base, colors }))));
        } else {
            layers.extend(changed.iter().filter_map(|id| {
                let entry = self.replacements.get(&(*id, level))?;
                Some((order(id)?, Layer { geometry: &entry.geometry, base: entry.base?, colors: &entry.colors }))
            }));
        }
        layers.sort_by_key(|(order, _)| std::cmp::Reverse(*order));
        let layers: Vec<Layer> = layers.into_iter().map(|(_, layer)| layer).collect();
        batch.build(&layers, origin.map(|v| display_mips::doc_to_texel_i64(v, level)), size);
        batch
    }
    fn entries_between(&mut self, units: &Arc<MotionUnits>, handle: VectorHandle, offset: [f64; 2], level: i32, window_tiles: [i32; 4], extent: [u32; 2]) -> Arc<[(u64, DrawnPath)]> {
        let placed = (offset.map(f64::to_bits), level, window_tiles, extent);
        let Some(layer) = self.layers.get_mut(&handle) else { return Arc::default() };
        if let Some(between) = layer.between.as_mut().filter(|between| Arc::ptr_eq(&between.units, units) && between.placed == placed) {
            between.used = self.frame;
            self.levels.insert((handle, level), self.frame);
            self.last_incomplete = false;
            return between.drawn.clone();
        }
        let slots: Vec<u32> = units.between.iter().filter_map(|id| layer.ids.get(id).copied()).collect();
        layer.between = None;
        let drawn: Arc<[(u64, DrawnPath)]> = self.entries(handle, slots.clone(), offset, level, window_tiles, extent, false, true).0.into();
        if !self.last_incomplete && let Some(layer) = self.layers.get_mut(&handle) && layer.placed_in_pool(&slots, self.frame) {
            layer.between = Some(Between { units: units.clone(), placed, slots, used: self.frame, drawn: drawn.clone() });
        }
        drawn
    }
    #[expect(clippy::too_many_arguments, reason = "Deriving a rebuilt layer names its units, placement, level, clip and color domain")]
    fn derive_rebuilt(&mut self, layer: &VectorObject, units: &BTreeSet<ItemId>, handle: VectorHandle, offset: [f64; 2], level: i32, clip: [i32; 4], palette: (layer_core::color::RgbSpace, layer_core::BlendSpace)) {
        let key = (handle, level, offset.map(f64::to_bits), clip);
        if self.rebuilt_motion.as_ref().is_some_and(|(shown, root, _)| *shown == key && root.same_root(layer)) { return; }
        let pool = self.pool.get_or_insert_with(|| Pool::charged(POOL_BYTES, &self.tier));
        for (_, (geometry, base, _)) in self.rebuilt_motion.take().into_iter().flat_map(|(.., drawn)| drawn) {
            pool.retire(base, &geometry);
        }
        let plan = layer.draw_plan();
        let frame = Frame { scale: display_mips::texels_per_doc(level), origin: offset, transform: layer.transform(), clip };
        let outline_limit = *self.outline_deadline.get_or_insert_with(|| web_time::Instant::now() + OUTLINE_TIME);
        let drawn = units.iter().filter_map(|id| {
            let entry = plan.item(*id)?;
            let geometry = Arc::new(tiles::derive_plan_range_budgeted(&plan, entry.op_range.clone(), &frame, Some(outline_limit)));
            let base = pool.allocate(&geometry)?;
            Some((*id, (geometry, base, plan_colors(&plan, entry.op_range.clone(), palette).into())))
        }).collect();
        self.rebuilt_motion = Some((key, layer.clone(), drawn));
    }
    #[expect(clippy::too_many_arguments, reason = "Entry lookup names the layer, slots, placement, level, window tiles, extent and budgets")]
    fn entries(&mut self, handle: VectorHandle, slots: Vec<u32>, offset: [f64; 2], level: i32, window_tiles: [i32; 4], extent: [u32; 2], budgeted: bool, outline_budgeted: bool) -> (Vec<(u64, DrawnPath)>, bool) {
        let scale = display_mips::texels_per_doc(level);
        let doc = level_tiles(level, extent);
        let integer_offset = offset.map(|v| v as i64);
        let frame_number = self.frame;
        self.levels.insert((handle, level), frame_number);
        let outline_limit = outline_budgeted.then(|| *self.outline_deadline.get_or_insert_with(|| web_time::Instant::now() + OUTLINE_TIME));
        let pool = self.pool.get_or_insert_with(|| Pool::charged(POOL_BYTES, &self.tier));
        let Some(layer) = self.layers.get_mut(&handle) else { return (Vec::new(), false) };
        let transform = layer.root.transform();
        let mut skipped = false;
        let mut to_refine = Vec::new();
        let mut keyed: Vec<(u64, u32)> = slots.into_iter().map(|s| (layer.order(layer.items[s as usize].as_ref().unwrap()), s)).collect();
        keyed.sort_unstable_by_key(|(order, _)| std::cmp::Reverse(*order));
        let mut entries = Vec::with_capacity(keyed.len());
        for (order, slot) in keyed {
            let bounds = layer.items[slot as usize].as_ref().unwrap().bounds;
            for_item_chunks(bounds, offset, level, scale, window_tiles, doc, |chunk, clip| {
                let item = layer.items[slot as usize].as_mut().unwrap();
                if budgeted && item.derived(level, integer_offset, chunk).is_none() {
                    let now = web_time::Instant::now();
                    if self.deadline.is_some_and(|deadline| now > deadline) { skipped = true; return true; }
                    self.deadline.get_or_insert(now + DERIVE_TIME);
                }
                let frame = Frame { scale, origin: offset, transform, clip };
                let at = item.derived_at(level, integer_offset, chunk, &frame, outline_limit, &mut layer.derived_bytes, &mut layer.derived_paths);
                if item.derived[at].geometry.incomplete_outline && outline_limit.is_none() {
                    if let Some(base) = item.derived[at].base.take() {
                        pool.retire(base, &item.derived[at].geometry);
                    }
                    let exact = Arc::new(item.source.derive(&frame, None));
                    layer.derived_bytes = layer.derived_bytes.saturating_sub(item.derived[at].geometry.bytes());
                    layer.derived_bytes += exact.bytes();
                    item.derived[at].geometry = exact;
                }
                let derived = &mut item.derived[at];
                derived.used = frame_number;
                if derived.geometry.incomplete_outline {
                    to_refine.push(OutlineJob {
                        key: (handle, slot, item.generation, level, integer_offset, chunk),
                        source: item.source.clone(),
                        frame,
                    });
                }
                if derived.base.is_none() { derived.base = pool.allocate(&derived.geometry); }
                if derived.base.is_none() && self.evicted < frame_number {
                    self.evicted = frame_number;
                    let geometry = derived.geometry.clone();
                    layer.hold_between(frame_number);
                    for other in layer.items.iter_mut().flatten() {
                        for d in other.derived.iter_mut().filter(|d| d.used < frame_number) { if let Some(b) = d.base.take() { pool.release(b, &d.geometry); } }
                    }
                    let item = layer.items[slot as usize].as_mut().unwrap();
                    item.derived[at].base = pool.allocate(&geometry);
                }
                let item = layer.items[slot as usize].as_ref().unwrap();
                let derived = &item.derived[at];
                let Some(base) = derived.base else { return true };
                entries.push((order, (derived.geometry.clone(), base, item.colors.clone())));
                true
            });
        }
        self.last_incomplete = !to_refine.is_empty();
        for job in to_refine {
            self.outlines.enqueue(job, self.wake.clone());
            self.deferred = true;
        }
        (entries, skipped)
    }
    #[expect(clippy::too_many_arguments, reason = "A window names its layer, drawn items, placement, level, extent, color domain and provisional path")]
    fn batch_with(&mut self, scene: SceneView<'_>, owner: OccurrenceHandle, items: &VectorItems, origin: [i64; 2], level: i32, size: [u32; 2], extent: [u32; 2], palette: (layer_core::color::RgbSpace, layer_core::BlendSpace), preview: Option<&Arc<[PathItem]>>, display: bool) -> Batch {
        let mut batch = Batch::default();
        batch.set_palette(palette);
        let at = Waiting { owner, origin, level, size, extent };
        let Some((handle, slots, offset)) = self.window_slots(scene, at, palette, items) else { return batch };
        let level_origin = origin.map(|v| display_mips::doc_to_texel_i64(v, level));
        let window_tiles = window_tile_bounds(origin, level, size, extent);
        let (mut entries, skipped) = self.entries(handle, slots, offset, level, window_tiles, extent, display, display);
        if skipped && !self.waiting.contains(&at) {
            self.deferred = true;
            self.waiting.push(at);
        }
        if let Some(paths) = preview {
            let transform = scene.vector_layer(owner).map_or_else(Affine64::default, VectorObject::transform);
            entries.extend(self.preview_paths(paths, offset, transform, level, window_clip(origin, level, size, extent), palette).iter().map(|drawn| (0, drawn.clone())));
        }
        let layers: Vec<Layer> = entries.iter().map(|(_, (geometry, base, colors))| Layer { geometry, base: *base, colors }).collect();
        batch.build(&layers, level_origin, size);
        batch
    }
    #[expect(clippy::too_many_arguments, reason = "A preview window names its path, placement, level, extent and color domain")]
    pub fn preview_batch(&mut self, paths: &Arc<[PathItem]>, offset: [f64; 2], transform: Affine64, origin: [i64; 2], level: i32, size: [u32; 2], extent: [u32; 2], palette: (layer_core::color::RgbSpace, layer_core::BlendSpace)) -> Batch {
        let drawn = self.preview_paths(paths, offset, transform, level, window_clip(origin, level, size, extent), palette);
        let layers: Vec<Layer> = drawn.iter().map(|(geometry, base, colors)| Layer { geometry, base: *base, colors }).collect();
        let mut batch = Batch::default();
        batch.build(&layers, origin.map(|v| display_mips::doc_to_texel_i64(v, level)), size);
        batch
    }
    fn preview_paths(&mut self, paths: &Arc<[PathItem]>, offset: [f64; 2], transform: Affine64, level: i32, clip: [i32; 4], palette: (layer_core::color::RgbSpace, layer_core::BlendSpace)) -> &[DrawnPath] {
        let key = (Arc::as_ptr(paths).cast::<PathItem>() as usize, level, offset.map(f64::to_bits), transform.0.map(f64::to_bits), clip);
        if self.preview.as_ref().is_none_or(|(shown, _)| *shown != key) {
            let pool = self.pool.get_or_insert_with(|| Pool::charged(POOL_BYTES, &self.tier));
            for (geometry, base, _) in self.preview.take().into_iter().flat_map(|(_, drawn)| drawn) { pool.retire(base, &geometry); }
            let frame = Frame { scale: display_mips::texels_per_doc(level), origin: offset, transform, clip };
            let drawn = paths.iter().rev().filter_map(|path| {
                let geometry = Arc::new(tiles::derive(path, &frame));
                let base = pool.allocate(&geometry)?;
                Some((geometry, base, colors(path, palette).collect()))
            }).collect();
            self.preview = Some((key, drawn));
        }
        self.preview.as_ref().map_or(&[], |(_, drawn)| drawn)
    }
    #[expect(clippy::too_many_arguments, reason = "A replacement batch names its paths, layer, level, window, extent and color domain")]
    pub fn replacement_batch(&mut self, paths: &[PathItem], scene: SceneView<'_>, owner: OccurrenceHandle, origin: [i64; 2], level: i32, size: [u32; 2], extent: [u32; 2], palette: (layer_core::color::RgbSpace, layer_core::BlendSpace)) -> Batch {
        let Some(object) = scene.vector_layer(owner) else { return Batch::default() };
        let offset = scene.occurrence_offset64(owner);
        self.replace(paths, object, offset, level, window_clip(origin, level, size, extent), palette);
        let layers: Vec<Layer> = paths.iter().rev().filter_map(|path| self.replacements.get(&(path.id, level)))
            .filter_map(|entry| Some(Layer { geometry: &entry.geometry, base: entry.base?, colors: &entry.colors })).collect();
        let mut batch = Batch::default();
        batch.build(&layers, origin.map(|v| display_mips::doc_to_texel_i64(v, level)), size);
        batch
    }
    fn replace(&mut self, paths: &[PathItem], object: &VectorObject, offset: [f64; 2], level: i32, clip: [i32; 4], palette: (layer_core::color::RgbSpace, layer_core::BlendSpace)) {
        let frame = Frame { scale: display_mips::texels_per_doc(level), origin: offset, transform: object.transform(), clip };
        let (frame_number, offset) = (self.frame, offset.map(f64::to_bits));
        let pool = self.pool.get_or_insert_with(|| Pool::charged(POOL_BYTES, &self.tier));
        let mut missing = Vec::new();
        for (path, placement) in paths.iter().zip(object.path_placements(paths)).rev().filter(|(path, _)| !path.hidden) {
            match self.replacements.get_mut(&(path.id, level)) {
                Some(entry) if entry.derives(path, offset, placement.0.map(f64::to_bits), clip) => {
                    if !Arc::ptr_eq(&entry.path.style, &path.style) {
                        entry.colors.clear();
                        entry.colors.extend(colors(path, palette));
                        entry.path = path.clone();
                    }
                    entry.used = frame_number;
                }
                entry => {
                    let buffer = entry.and_then(|entry| {
                        if let Some(base) = entry.base.take() { pool.retire(base, &entry.geometry); }
                        Arc::get_mut(&mut entry.geometry).map(std::mem::take)
                    });
                    missing.push(((path, placement), buffer.unwrap_or_default()));
                }
            }
        }
        let (derived, mut geometry): (Vec<(&PathItem, Affine64)>, Vec<LevelGeometry>) = missing.into_iter().unzip();
        derive_together(&derived, &frame, &mut geometry);
        self.derived_paths += derived.len() as u64;
        for ((path, placement), geometry) in derived.into_iter().zip(geometry) {
            let transform_bits = placement.0.map(f64::to_bits);
            let entry = self.replacements.entry((path.id, level)).or_insert_with(|| Replacement {
                geometry: Arc::default(), base: None, colors: Vec::new(), used: 0, path: path.clone(), offset, transform: transform_bits, clip });
            match Arc::get_mut(&mut entry.geometry) { Some(owned) => *owned = geometry, None => entry.geometry = Arc::new(geometry) }
            entry.base = pool.allocate(&entry.geometry);
            entry.colors.clear();
            entry.colors.extend(colors(path, palette));
            entry.path = path.clone();
            entry.offset = offset;
            entry.transform = transform_bits;
            entry.clip = clip;
            entry.used = frame_number;
        }
        self.replacements.retain(|_, entry| {
            if entry.used == frame_number { return true; }
            if let Some(base) = entry.base { pool.retire(base, &entry.geometry); }
            false
        });
    }
    fn release_replacements(&mut self) {
        let Some(pool) = self.pool.as_mut() else { return };
        for (_, entry) in self.replacements.drain() { if let Some(base) = entry.base { pool.retire(base, &entry.geometry); } }
    }
    #[cfg(test)]
    pub(crate) fn source_array_bytes(&self) -> u64 {
        self.source_array_charge.as_ref().map_or(0, crate::residency::Charge::bytes)
    }
    pub fn encode(&mut self, r: &mut WgpuRasterizer, encoder: &mut crate::submission::CommandEncoder, job: &VectorJob) -> Result<(), GpuRasterError> {
        if job.batch.tile_count() > 0 {
            let mut needed_pipelines = vec![r.scene_pipelines.vector.pipeline_for(job.batch.is_rich())];
            if job.needs_resample() {
                needed_pipelines.push(r.scene_pipelines.vector.resample_pipeline());
            }
            if !r.compilation.require(needed_pipelines, startup::DOCUMENT) {
                return Err(GpuRasterError::NotReady);
            }
        }
        r.metrics.vector_tiles += job.batch.tile_count() as u64;
        let pool = self.pool.get_or_insert_with(|| Pool::charged(POOL_BYTES, &self.tier));
        let buffer = pool.flush(&r.device, encoder, &mut r.uploads)?;
        if job.pages.is_empty() {
            return r.scene_pipelines.vector.encode(&r.device, encoder, &mut r.uploads, &mut self.batches, &job.batch, &buffer, &job.output);
        }
        let max_layers = r
            .device
            .limits()
            .max_texture_array_layers
            .clamp(1, crate::vector::MAX_SOURCE_ARRAY_LAYERS);
        let needed = (job.pages.len() as u32).clamp(1, max_layers);
        if self.source_array.as_ref().is_none_or(|(_, _, _, cap)| *cap < needed) {
            let cap = needed.next_power_of_two().min(max_layers);
            let tex = r.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("vector image sources"),
                size: wgpu::Extent3d { width: PAGE_SIZE, height: PAGE_SIZE, depth_or_array_layers: cap },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba32Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::STORAGE_BINDING,
                view_formats: &[],
            });
            let view = tex.create_view(&wgpu::TextureViewDescriptor {
                dimension: Some(wgpu::TextureViewDimension::D2Array),
                ..Default::default()
            });
            let slice_views = (0..cap)
                .map(|layer| {
                    tex.create_view(&wgpu::TextureViewDescriptor {
                        dimension: Some(wgpu::TextureViewDimension::D2),
                        base_array_layer: layer,
                        array_layer_count: Some(1),
                        ..Default::default()
                    })
                })
                .collect();
            let bytes = u64::from(PAGE_SIZE) * u64::from(PAGE_SIZE) * 16 * u64::from(cap);
            self.source_array_charge = Some(self.tier.charge(bytes));
            self.source_array = Some((tex, view, slice_views, cap));
        }
        let (tex, view, slice_views, cap) = self.source_array.as_ref().unwrap();
        let cap = *cap;
        let device = &r.device;
        let kernel = &r.scene_pipelines.vector;
        kernel.encode_with_resolved(
            device,
            encoder,
            &mut r.uploads,
            &mut self.batches,
            &job.batch,
            &buffer,
            &job.output,
            &job.resolved,
            view,
            cap,
            |encoder, chunk_pages| {
                for (idx, page_key) in chunk_pages.iter().enumerate() {
                    let Some(page) = job.pages.get(page_key) else {
                        continue;
                    };
                    let slice = idx as u32;
                    let dst = wgpu::TexelCopyTextureInfo {
                        texture: tex,
                        mip_level: 0,
                        origin: wgpu::Origin3d { x: 0, y: 0, z: slice },
                        aspect: wgpu::TextureAspect::All,
                    };
                    match page {
                        VectorSourcePage::Tile(raw) => {
                            encoder.copy_texture_to_texture(raw.texture.as_image_copy(), dst, raw.texture.size());
                        }
                        VectorSourcePage::Mip { texture, view: mip_view, origin, size } => {
                            if size[0] == 0 || size[1] == 0 {
                                continue;
                            }
                            if texture.format() == wgpu::TextureFormat::Rgba32Float {
                                let src = wgpu::TexelCopyTextureInfo {
                                    origin: wgpu::Origin3d { x: origin[0], y: origin[1], z: 0 },
                                    ..texture.as_image_copy()
                                };
                                encoder.copy_texture_to_texture(
                                    src,
                                    dst,
                                    wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
                                );
                            } else {
                                kernel.resample(
                                    device,
                                    encoder,
                                    crate::vector::Placed { view: mip_view, origin: [0, 0], side: 1.0 },
                                    crate::vector::Placed { view: &slice_views[idx], origin: [0, 0], side: 1.0 },
                                    crate::PixelRect::full(*size),
                                    Affine64([1.0, 0.0, 0.0, 1.0, f64::from(origin[0]), f64::from(origin[1])]),
                                );
                            }
                        }
                    }
                }
                Ok(())
            },
        )
    }
    pub fn trim(&mut self) {
        let total: usize = self.layers.values().map(|layer| layer.derived_bytes).sum();
        self.trimmed = self.trimmed.min(total);
        let frame = self.frame;
        let stale = self.levels.values().any(|used| used + 2 < frame);
        if total <= DERIVED_BYTES || (!stale && total < self.trimmed + DERIVED_BYTES / 8) { return; }
        let pool = self.pool.get_or_insert_with(|| Pool::charged(POOL_BYTES, &self.tier));
        for layer in self.layers.values_mut() {
            layer.hold_between(frame.saturating_sub(2));
            let mut freed = 0usize;
            for item in layer.items.iter_mut().flatten() {
                item.derived.retain(|d| {
                    let keep = d.used + 2 >= frame;
                    if !keep { freed += d.geometry.bytes(); if let Some(b) = d.base { pool.release(b, &d.geometry); } }
                    keep
                });
            }
            layer.derived_bytes = layer.derived_bytes.saturating_sub(freed);
        }
        self.trimmed = self.layers.values().map(|layer| layer.derived_bytes).sum();
        self.levels.retain(|_, used| *used + 2 >= frame);
    }
}

#[cfg(test)]
#[path = "vector_tests.rs"]
mod tests;

pub(crate) fn moved_bounds(transform: Affine64, bounds: DocRect) -> DocRect {
    let corners = [[bounds.min[0], bounds.min[1]], [bounds.max[0], bounds.min[1]], [bounds.min[0], bounds.max[1]], [bounds.max[0], bounds.max[1]]]
        .map(|p| transform.map(p.map(|v| v as f64)));
    DocRect {
        min: [0, 1].map(|i| corners.iter().map(|c| c[i]).fold(f64::INFINITY, f64::min).floor() as i64),
        max: [0, 1].map(|i| corners.iter().map(|c| c[i]).fold(f64::NEG_INFINITY, f64::max).ceil() as i64),
    }
}
pub(crate) fn level_transform(motion: &layer_render::VectorMotion, level: i32) -> Affine64 {
    let [a, b, c, d, x, y] = motion.transform.0;
    let side = f64::from(display_mips::doc_per_texel(level));
    if [a, b, c, d] == [1., 0., 0., 1.] { Affine64([a, b, c, d, (x / side).round() * side, (y / side).round() * side]) } else { motion.transform }
}
pub(crate) type MotionSplit = Arc<(layer_core::authored::SceneScope, layer_core::authored::SceneScope)>;
pub(crate) type ActiveSplit = Arc<[layer_core::authored::SceneScope; 3]>;
fn plain(scene: SceneView<'_>, h: OccurrenceHandle) -> bool {
    scene.occurrence(h).is_some_and(|o| o.blend == layer_core::LayerBlend::Normal && !o.attachment.is_clip() && !o.mask.as_ref().is_some_and(|m| m.enabled)
        && o.opacity == 1.) && scene.attached_effects(h).is_empty()
}
pub(crate) fn motion_split(scene: SceneView<'_>, owner: OccurrenceHandle) -> Option<MotionSplit> {
    if !plain(scene, owner) { return None; }
    let (_, above, below) = split_above(scene, owner)?;
    Some(Arc::new((layer_core::authored::SceneScope::Members(above.into()), layer_core::authored::SceneScope::Members(below.into()))))
}
pub(crate) fn active_split(scene: SceneView<'_>, owner: OccurrenceHandle) -> Option<ActiveSplit> {
    use layer_core::authored::OccurrenceContent::{Objects, Paint, Vector};
    if scene.occurrence(owner).is_none_or(|o| o.blend != layer_core::LayerBlend::Normal || o.attachment.is_clip() || !matches!(o.content, Paint(_) | Objects(_) | Vector(_)))
        || !scene.attached_effects(owner).is_empty() { return None; }
    let (ancestors, above, mut below) = split_above(scene, owner)?;
    below.retain(|h| *h != owner);
    let active = ancestors.into_iter().chain([owner]).collect();
    Some(Arc::new([above.into(), active, below.into()].map(layer_core::authored::SceneScope::Members)))
}
fn split_above(scene: SceneView<'_>, owner: OccurrenceHandle) -> Option<(Vec<OccurrenceHandle>, Vec<OccurrenceHandle>, Vec<OccurrenceHandle>)> {
    let ancestors: Vec<_> = std::iter::successors(scene.parent(owner), |h| scene.parent(*h)).collect();
    if !ancestors.iter().all(|h| plain(scene, *h)) { return None; }
    let position = scene.position(owner)?;
    let (mut above, mut below) = (Vec::new(), Vec::new());
    for (at, &h) in scene.order().iter().enumerate() {
        if ancestors.contains(&h) { above.push(h); below.push(h); continue; }
        if at >= position { below.push(h); continue; }
        let drawn = scene.visible(h) && scene.occurrence(h).is_some_and(|o| o.is_artwork());
        let reads_below = scene.effect(h).is_some_and(|e| e.program.kind == layer_core::EffectKind::Adjustment)
            || scene.occurrence(h).is_some_and(|o| o.blend != layer_core::LayerBlend::Normal)
            || scene.clipping_base(h).and_then(|base| scene.position(base)).is_some_and(|base| base >= position);
        if drawn && reads_below { return None; }
        above.push(h);
    }
    Some((ancestors, above, below))
}
pub(crate) type Prepared = (MotionSplit, (OccurrenceHandle, Moving), DocRect);
fn offset_bounds(offset: [f64; 2], [x0, y0, x1, y1]: [f64; 4]) -> DocRect {
    DocRect {
        min: [(x0 + offset[0]).floor() as i64 - 16, (y0 + offset[1]).floor() as i64 - 16],
        max: [(x1 + offset[0]).ceil() as i64 + 16, (y1 + offset[1]).ceil() as i64 + 16],
    }
}
fn placed_bounds<'a>(offset: [f64; 2], paths: impl Iterator<Item = (&'a PathItem, Affine64)>) -> DocRect {
    paths.filter(|(path, _)| !path.hidden).map(|(path, placement)| placement.map_bounds(path.bounds())).fold(DocRect::default(), |bounds, path| bounds.union(offset_bounds(offset, path)))
}
pub(crate) fn paths_bounds(scene: SceneView<'_>, owner: OccurrenceHandle, paths: &[PathItem]) -> DocRect {
    let transform = scene.vector_layer(owner).map_or_else(Affine64::default, VectorObject::transform);
    placed_bounds(scene.occurrence_offset64(owner), paths.iter().map(|path| (path, transform)))
}
pub(crate) fn replaced_bounds(scene: SceneView<'_>, owner: OccurrenceHandle, paths: &[PathItem]) -> DocRect {
    let Some(object) = scene.vector_layer(owner) else { return DocRect::default() };
    placed_bounds(scene.occurrence_offset64(owner), paths.iter().zip(object.path_placements(paths)))
}
pub(crate) fn motion_bounds(scene: SceneView<'_>, owner: OccurrenceHandle, items: &BTreeSet<ItemId>) -> DocRect {
    let Some(object) = scene.vector_layer(owner) else { return DocRect::default() };
    object.items_bounds(&plan_motion(object, items).units).map_or(DocRect::default(), |bounds| offset_bounds(scene.occurrence_offset64(owner), bounds))
}
/// What dragging `selection` needs prepared: its layer split around it, the
/// selected paths and their bounds, with `previous` reused while the layer and
/// selection stay the same.
pub(crate) fn prepared(scene: SceneView<'_>, selection: &layer_core::authored::VectorItemSelection, previous: Option<&(Prepared, VectorObject, [f64; 2])>) -> Option<(Prepared, VectorObject, [f64; 2])> {
    let object = scene.vector_layer(selection.layer)?;
    let offset = scene.occurrence_offset64(selection.layer);
    let split = motion_split(scene, selection.layer)?;
    let bounds = previous.filter(|((_, (owner, items), _), root, at)| *owner == selection.layer && Arc::ptr_eq(&items.0, &selection.items) && root.same_root(object) && *at == offset)
        .map_or_else(|| motion_bounds(scene, selection.layer, &selection.items), |((_, _, bounds), ..)| *bounds);
    Some(((split, (selection.layer, Moving(selection.items.clone())), bounds), object.clone(), offset))
}
impl WgpuRasterizer {
    /// Whether the vector layers of the drawing's pending bakes have the
    /// geometry their full-resolution tiles draw.
    pub(crate) fn bake_vectors_ready(&mut self, packet: FramePacket<'_>) -> bool {
        let (working, wake) = (self.device.working_space(), self.preparation_wake.clone());
        let Some(scene) = self.scene.as_mut() else { return true };
        let mut ready = true;
        for target in crate::source_access::placed_targets(packet.scene) {
            for operation in packet.scene.operations(target).into_iter().flatten() {
                let (layer_core::RasterOperationKind::Bake { scene: snapshot, scope, offset }
                    | layer_core::RasterOperationKind::FrequencyDetail { scene: snapshot, scope, offset, .. }) = &operation.kind else { continue };
                let view = snapshot.view().with_scope(scope).with_offset(*offset);
                let extent = packet.scene.target_extent(target);
                for &owner in view.order().iter().filter(|owner| view.vector_layer(**owner).is_some() && view.visible(**owner)) {
                    ready &= scene.vectors.bake_ready(view, owner, extent, (working, view.composition().blend), wake.as_ref());
                }
            }
        }
        ready
    }
}

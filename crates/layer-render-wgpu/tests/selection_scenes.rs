mod support;

use layer_core::{Affine, Document, Point, Selection, SelectionShape};
use layer_engine::{PenEvent, PenPhase};
use layer_render::{CanvasRenderer, FrameDemand};
use layer_render_wgpu::{GpuRasterError, WgpuRasterizer};
use layer_ui::{CommandId, MessageId, Platform, StrokeLifecycle, UiAction, UiSession};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, atomic::AtomicBool, mpsc};
use std::time::{Duration, Instant};

const SPILL_LIMIT: f64 = 0.08;
const PART_SHARE: f64 = 0.5;
const LARGEST_HOLE: f64 = 0.01;
const WHOLE_FROM: f64 = 0.9;
const SCENE_ORDER: [&str; 3] = ["still-life", "suspension-bridge", "architectonic"];

#[derive(Deserialize)]
struct SceneFile {
    outlines: BTreeMap<String, Vec<[i32; 2]>>,
    objects: BTreeMap<String, ObjectSpec>,
}

#[derive(Deserialize)]
struct ObjectSpec {
    core: String,
    own: String,
    #[serde(default)]
    free: Vec<String>,
    #[serde(default)]
    over: Vec<String>,
    #[serde(default)]
    parts: Vec<String>,
    #[serde(default)]
    avoid: Option<Vec<String>>,
    need: f64,
    #[serde(default)]
    thin: bool,
    #[serde(default)]
    dark: bool,
}

#[derive(Deserialize)]
struct SavedGesture {
    kind: String,
    radius: f32,
    points: Vec<[f32; 2]>,
    wand_passed: bool,
}

#[derive(Clone)]
struct BitMask {
    w: usize,
    h: usize,
    stride: usize,
    words: Vec<u64>,
}

impl BitMask {
    fn new(w: usize, h: usize) -> Self {
        let stride = w.div_ceil(64);
        Self { w, h, stride, words: vec![0; h * stride] }
    }

    fn full(w: usize, h: usize) -> Self {
        let mut mask = Self::new(w, h);
        mask.invert();
        mask
    }

    fn tail_mask(&self) -> u64 {
        let rem = self.w % 64;
        if rem == 0 { u64::MAX } else { (1u64 << rem) - 1 }
    }

    fn set(&mut self, x: usize, y: usize) {
        self.words[y * self.stride + (x >> 6)] |= 1u64 << (x & 63);
    }

    fn set_span(&mut self, y: usize, x0: usize, x1: usize) {
        let (w0, w1) = (x0 >> 6, x1 >> 6);
        let row = y * self.stride;
        let lo = u64::MAX << (x0 & 63);
        let hi = u64::MAX >> (63 - (x1 & 63));
        if w0 == w1 {
            self.words[row + w0] |= lo & hi;
        } else {
            self.words[row + w0] |= lo;
            for word in &mut self.words[row + w0 + 1..row + w1] {
                *word = u64::MAX;
            }
            self.words[row + w1] |= hi;
        }
    }

    fn count(&self) -> u64 {
        self.words.iter().map(|w| u64::from(w.count_ones())).sum()
    }

    fn and_count(&self, other: &Self) -> u64 {
        self.words.iter().zip(&other.words).map(|(a, b)| u64::from((a & b).count_ones())).sum()
    }

    fn or_assign(&mut self, other: &Self) {
        for (a, b) in self.words.iter_mut().zip(&other.words) { *a |= *b; }
    }

    fn and_assign(&mut self, other: &Self) {
        for (a, b) in self.words.iter_mut().zip(&other.words) { *a &= *b; }
    }

    fn and_not_assign(&mut self, other: &Self) {
        for (a, b) in self.words.iter_mut().zip(&other.words) { *a &= !*b; }
    }

    fn invert(&mut self) {
        let tail = self.tail_mask();
        for row in self.words.chunks_exact_mut(self.stride) {
            for word in row.iter_mut() { *word = !*word; }
            row[self.stride - 1] &= tail;
        }
    }

    fn dilate(&self, r: usize) -> Self {
        if r == 0 { return self.clone(); }
        let tail = self.tail_mask();
        let active: Vec<bool> = self.words.chunks_exact(self.stride).map(|row| row.iter().any(|&w| w != 0)).collect();
        let mut h_dil: Vec<Vec<u64>> = Vec::with_capacity(r + 1);
        h_dil.push(self.words.clone());
        for _ in 1..=r {
            let prev = h_dil.last().unwrap();
            let mut next = vec![0u64; prev.len()];
            for (y, (p_row, n_row)) in prev.chunks_exact(self.stride).zip(next.chunks_exact_mut(self.stride)).enumerate() {
                if !active[y] { continue; }
                for i in 0..self.stride {
                    let v = p_row[i];
                    let left = (v << 1) | if i > 0 { p_row[i - 1] >> 63 } else { 0 };
                    let right = (v >> 1) | if i + 1 < self.stride { p_row[i + 1] << 63 } else { 0 };
                    n_row[i] = v | left | right;
                }
                n_row[self.stride - 1] &= tail;
            }
            h_dil.push(next);
        }
        let hw: Vec<usize> = (0..=r).map(|dy| ((r * r - dy * dy) as f64).sqrt().round_ties_even() as usize).collect();
        let mut out = Self::new(self.w, self.h);
        for sy in 0..self.h {
            if !active[sy] { continue; }
            let y_lo = sy.saturating_sub(r);
            let y_hi = (sy + r).min(self.h - 1);
            for y in y_lo..=y_hi {
                let dx = hw[y.abs_diff(sy)];
                let src = &h_dil[dx][sy * self.stride..(sy + 1) * self.stride];
                let dst = &mut out.words[y * self.stride..(y + 1) * self.stride];
                for (d, s) in dst.iter_mut().zip(src) { *d |= *s; }
            }
        }
        out
    }

    fn erode(&self, r: usize) -> Self {
        if r == 0 { return self.clone(); }
        let mut inv = self.clone();
        inv.invert();
        let mut out = inv.dilate(r);
        out.invert();
        out
    }
}

fn draw_line(mask: &mut BitMask, a: [i32; 2], b: [i32; 2]) {
    let (mut x0, mut y0, x1, y1) = (a[0], a[1], b[0], b[1]);
    let (dx, dy) = ((x1 - x0).abs(), -(y1 - y0).abs());
    let (sx, sy) = (if x0 < x1 { 1 } else { -1 }, if y0 < y1 { 1 } else { -1 });
    let mut err = dx + dy;
    loop {
        if x0 >= 0 && y0 >= 0 && (x0 as usize) < mask.w && (y0 as usize) < mask.h {
            mask.set(x0 as usize, y0 as usize);
        }
        if x0 == x1 && y0 == y1 { break; }
        let e2 = 2 * err;
        if e2 >= dy { err += dy; x0 += sx; }
        if e2 <= dx { err += dx; y0 += sy; }
    }
}

fn fill_poly(w: usize, h: usize, points: &[[i32; 2]]) -> BitMask {
    let mut mask = BitMask::new(w, h);
    let n = points.len();
    if n == 0 { return mask; }
    let (mut y_min, mut y_max) = (i32::MAX, i32::MIN);
    for &[_, y] in points {
        y_min = y_min.min(y);
        y_max = y_max.max(y);
    }
    let y0 = y_min.max(0) as usize;
    let y1 = (y_max as usize).min(h.saturating_sub(1));
    let mut xs = Vec::new();
    for y in y0..=y1 {
        let yi = y as i32;
        xs.clear();
        for i in 0..n {
            let ([ax, ay], [bx, by]) = (points[i], points[(i + 1) % n]);
            if (ay <= yi && yi < by) || (by <= yi && yi < ay) {
                let x = ax as f64 + (yi - ay) as f64 * (bx - ax) as f64 / (by - ay) as f64;
                xs.push(x.round_ties_even() as i32);
            }
        }
        xs.sort_unstable();
        for &[a, b] in xs.as_chunks::<2>().0 {
            let lo = a.max(0) as usize;
            let hi = b.min(w as i32 - 1);
            if hi >= 0 && lo <= hi as usize {
                mask.set_span(y, lo, hi as usize);
            }
        }
    }
    for i in 0..n {
        draw_line(&mut mask, points[i], points[(i + 1) % n]);
    }
    mask
}

struct SceneZones<'a> {
    w: usize,
    h: usize,
    rgba: &'a [u8],
    scene: &'a SceneFile,
    cache: HashMap<(String, i32), BitMask>,
    dark: Option<BitMask>,
}

impl<'a> SceneZones<'a> {
    fn new(extent: [u32; 2], rgba: &'a [u8], scene: &'a SceneFile) -> Self {
        Self { w: extent[0] as usize, h: extent[1] as usize, rgba, scene, cache: HashMap::new(), dark: None }
    }

    fn layer(&mut self, name: &str, grow: i32) -> BitMask {
        let key = (name.to_owned(), grow);
        if let Some(hit) = self.cache.get(&key) {
            return hit.clone();
        }
        let base = if grow == 0 {
            fill_poly(self.w, self.h, &self.scene.outlines[name])
        } else {
            self.layer(name, 0)
        };
        let mask = match grow.cmp(&0) {
            std::cmp::Ordering::Greater => base.dilate(grow as usize),
            std::cmp::Ordering::Less => base.erode((-grow) as usize),
            std::cmp::Ordering::Equal => base,
        };
        self.cache.insert(key, mask.clone());
        mask
    }

    fn dark_mask(&mut self) -> &BitMask {
        let (w, h, rgba) = (self.w, self.h, self.rgba);
        self.dark.get_or_insert_with(|| {
            let mut mask = BitMask::new(w, h);
            for y in 0..h {
                let row_off = y * w * 4;
                for x in 0..w {
                    let p = row_off + x * 4;
                    if rgba[p].max(rgba[p + 1]).max(rgba[p + 2]) < 120 {
                        mask.set(x, y);
                    }
                }
            }
            mask
        })
    }

    fn zones(&mut self, item: &ObjectSpec) -> Zones {
        let slack = if item.thin || item.need <= 0.75 { 2 } else { 8 };
        let mut core = self.layer(&item.core, -slack);
        if core.count() < 60 {
            core = self.layer(&item.core, 0);
        }
        if item.dark {
            core = self.layer(&item.core, 4);
            core.and_assign(self.dark_mask());
        }
        for name in &item.over {
            let over = self.layer(name, 6);
            core.and_not_assign(&over);
        }
        let mut avoid = if let Some(names) = &item.avoid {
            let mut acc = BitMask::new(self.w, self.h);
            for name in names {
                let m = self.layer(name, -8);
                acc.or_assign(&m);
            }
            acc
        } else {
            let near = if item.thin { 4 } else { 16 };
            let mut acc = BitMask::new(self.w, self.h);
            for name in [&item.core, &item.own].into_iter().chain(&item.free) {
                let m = self.layer(name, near);
                acc.or_assign(&m);
            }
            acc.invert();
            acc
        };
        avoid.and_not_assign(&core);
        for name in &item.parts {
            let near = self.layer(name, 16);
            avoid.and_not_assign(&near);
        }
        let mut whole = self.layer(&item.core, -2);
        for name in &item.over {
            let over = self.layer(name, 6);
            whole.and_not_assign(&over);
        }
        let hole = (whole.count() as f64 * LARGEST_HOLE / std::f64::consts::PI).sqrt().round_ties_even().max(3.0) as usize;
        Zones {
            need: item.need,
            hole: (item.need >= WHOLE_FROM && !item.dark).then_some(hole),
            parts: item.parts.iter().map(|name| (name.clone(), self.layer(name, 0))).collect(),
            core,
            avoid,
            whole,
        }
    }
}

struct Zones {
    core: BitMask,
    avoid: BitMask,
    whole: BitMask,
    parts: Vec<(String, BitMask)>,
    hole: Option<usize>,
    need: f64,
}

impl Zones {
    fn judge(&self, sel: &BitMask) -> Judged {
        let size = self.core.count().max(1) as f64;
        let mut missing: Vec<String> = self
            .parts
            .iter()
            .filter(|(_, part)| (sel.and_count(part) as f64) < PART_SHARE * part.count() as f64)
            .map(|(name, _)| name.clone())
            .collect();
        if let Some(radius) = self.hole {
            let mut left_out = self.whole.clone();
            left_out.and_not_assign(sel);
            if left_out.erode(radius).count() > 0 {
                missing.push("a piece".to_owned());
            }
        }
        let (covered, spilled) = (sel.and_count(&self.core) as f64 / size, sel.and_count(&self.avoid) as f64 / size);
        Judged { covered, spilled, found: covered >= self.need && spilled <= SPILL_LIMIT, missing }
    }

    fn everything(&self) -> BitMask {
        let mut all = self.whole.clone();
        all.or_assign(&self.core);
        for (_, part) in &self.parts {
            all.or_assign(part);
        }
        all
    }
}

#[derive(Clone)]
struct Judged {
    covered: f64,
    spilled: f64,
    found: bool,
    missing: Vec<String>,
}

fn selection_mask(sel: Option<&Selection>, w: u32, h: u32) -> BitMask {
    let mut mask = BitMask::new(w as usize, h as usize);
    let Some(sel) = sel else { return mask; };
    if let SelectionShape::Pixels(pixels) = &sel.shape
        && sel.affine == Affine::IDENTITY
        && !sel.inverted
    {
        let [x0, y0, x1, y1] = pixels.bounds();
        let (x1, y1) = (x1.min(w), y1.min(h));
        let ppw = pixels.pixels_per_word();
        let bits = 32 / ppw;
        let threshold = if bits == 8 { 128u32 } else { 3u32 };
        let col0 = (x0 / ppw) as usize;
        let col1 = x1.div_ceil(ppw) as usize;
        let mut row = vec![0u32; col1.saturating_sub(col0)];
        for y in y0..y1 {
            pixels.copy_row_words(y, col0, &mut row);
            for (i, &word) in row.iter().enumerate() {
                if word == 0 { continue; }
                let base_x = (col0 + i) as u32 * ppw;
                for lane in 0..ppw {
                    let x = base_x + lane;
                    if x >= x0 && x < x1 && ((word >> (lane * bits)) & ((1 << bits) - 1)) >= threshold {
                        mask.set(x as usize, y as usize);
                    }
                }
            }
        }
        return mask;
    }
    for y in 0..h {
        for x in 0..w {
            if sel.coverage_at(Point { x: x as f32 + 0.5, y: y as f32 + 0.5 }) > 0.5 {
                mask.set(x as usize, y as usize);
            }
        }
    }
    mask
}

struct GestureResult {
    place: usize,
    kind: String,
    judged: Judged,
    wand_passed: bool,
}

impl GestureResult {
    fn passed(&self) -> bool {
        self.judged.found && self.judged.missing.is_empty()
    }
}

struct ObjectRow {
    scene: String,
    object: String,
    gestures: Vec<GestureResult>,
}

type Misses = BTreeSet<(String, String, usize)>;

fn strokes_that(fail: impl Fn(&Judged) -> bool, rows: &[ObjectRow]) -> Misses {
    rows.iter()
        .flat_map(|row| row.gestures.iter().filter(|g| fail(&g.judged)).map(|g| (row.scene.clone(), row.object.clone(), g.place)))
        .collect()
}

fn print_report(rows: &[ObjectRow], full_seven: bool) {
    let all: Vec<&GestureResult> = rows.iter().flat_map(|r| &r.gestures).collect();
    let share = |right: fn(&GestureResult) -> bool| all.iter().filter(|g| right(g)).count() as f64 / all.len().max(1) as f64 * 100.0;
    println!(
        "== selection_scenes ({}): {} objects, {} gestures | first gesture right {:.1}% | wand {:.1}%",
        if full_seven { "all" } else { "default" },
        rows.len(),
        all.len(),
        share(|g| g.passed()),
        share(|g| g.wand_passed),
    );
    let mut kinds: Vec<&str> = Vec::new();
    for row in rows {
        for g in &row.gestures {
            if !kinds.contains(&g.kind.as_str()) { kinds.push(&g.kind); }
        }
    }
    for kind in kinds {
        let matching: Vec<&GestureResult> = rows.iter().flat_map(|r| &r.gestures).filter(|g| g.kind == kind).collect();
        let ok = matching.iter().filter(|g| g.passed()).count();
        let wk = matching.iter().filter(|g| g.wand_passed).count();
        println!(
            "   {kind:14} right {:4.0}%  wand {:4.0}%",
            ok as f64 / matching.len().max(1) as f64 * 100.0,
            wk as f64 / matching.len().max(1) as f64 * 100.0,
        );
    }
    for row in rows {
        let passed = row.gestures.iter().filter(|g| g.passed()).count();
        let wand = row.gestures.iter().filter(|g| g.wand_passed).count();
        let n = row.gestures.len();
        let cov: String = row.gestures.iter().map(|g| format!("{:.2}", g.judged.covered)).collect::<Vec<_>>().join(" ");
        let spl: String = row.gestures.iter().map(|g| format!("{:.2}", g.judged.spilled.min(9.99))).collect::<Vec<_>>().join(" ");
        let scene_col: String = row.scene.chars().take(10).collect();
        println!("   {scene_col:10} {:22} {passed}/{n} wand {wand}/{n} | covered {cov} | spilled {spl}", row.object);
        for g in row.gestures.iter().filter(|g| !g.judged.missing.is_empty()) {
            println!("      stroke {} leaves out {}", g.place, g.judged.missing.join(", "));
        }
    }
}

fn scenes_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tools/selection-model/scenes")
}

type SceneMap = BTreeMap<String, SceneFile>;
type GestureMap = BTreeMap<String, BTreeMap<String, Vec<SavedGesture>>>;

fn load_scenes_and_gestures() -> (SceneMap, GestureMap) {
    let dir = scenes_dir();
    let scenes: SceneMap = serde_json::from_str(&std::fs::read_to_string(dir.join("scenes.json")).unwrap()).unwrap();
    let gestures: GestureMap = serde_json::from_str(&std::fs::read_to_string(dir.join("gestures.json")).unwrap()).unwrap();
    (scenes, gestures)
}

fn known(list: &str, scenes: &SceneMap) -> Misses {
    let listed: BTreeMap<String, BTreeMap<String, Vec<usize>>> =
        serde_json::from_str(&std::fs::read_to_string(scenes_dir().join(list)).unwrap()).unwrap();
    let mut known = Misses::new();
    for (scene, objects) in listed {
        for (object, places) in objects {
            assert!(scenes[&scene].objects.contains_key(&object), "unknown object {scene}/{object}");
            known.extend(places.into_iter().map(|place| (scene.clone(), object.clone(), place)));
        }
    }
    known
}

fn open_starter(scene_name: &str) -> (Document, [u32; 2], Vec<u8>) {
    let target = match scene_name {
        "suspension-bridge" => MessageId::GALLERY_STARTER_SUSPENSION_BRIDGE,
        "architectonic" => MessageId::GALLERY_STARTER_ARCHITECTONIC,
        "still-life" => MessageId::GALLERY_STARTER_STILL_LIFE,
        other => panic!("unknown starter scene {other}"),
    };
    let drawing = layer_ui::gallery::STARTER_DRAWINGS.iter().find(|d| d.name == target).unwrap();
    let outcome = layer_ui::read_import(
        std::io::Cursor::new(drawing.webp),
        layer_ui::ImportIntent::Open,
        layer_ui::PhotoOpenPolicy::default(),
        format!("{scene_name}.webp").into(),
        layer_core::ProjectLimits::for_import(),
        layer_ui::photo_decode_limits(),
        &AtomicBool::new(false),
    )
    .unwrap();
    let layer_ui::ImportOutcome::Editable(imported) = outcome else {
        panic!("starter drawing {scene_name} did not open as a drawing");
    };
    let (extent, rgba) = layer_color::photo::decode_rgba8_webp(drawing.webp).unwrap();
    assert_eq!(imported.project.composition().size, extent);
    (imported.project, extent, rgba)
}

fn selected_gesture_indices(full_seven: bool) -> &'static [usize] {
    if full_seven { &[0, 1, 2, 3, 4, 5, 6] } else { &[0, 6] }
}

struct PrecomputedObject {
    scene: String,
    object: String,
    zones: Zones,
}

fn eval_synthetic(
    objects: &[PrecomputedObject],
    gestures: &GestureMap,
    full_seven: bool,
    make_sel: impl Fn(&Zones) -> BitMask,
) -> Vec<ObjectRow> {
    let indices = selected_gesture_indices(full_seven);
    let mut rows = Vec::with_capacity(objects.len());
    for obj in objects {
        let judged = obj.zones.judge(&make_sel(&obj.zones));
        let gs = &gestures[&obj.scene][&obj.object];
        let results = indices.iter().map(|&idx| GestureResult {
            place: idx,
            kind: gs[idx].kind.clone(),
            judged: judged.clone(),
            wand_passed: gs[idx].wand_passed,
        }).collect();
        rows.push(ObjectRow { scene: obj.scene.clone(), object: obj.object.clone(), gestures: results });
    }
    rows
}

fn pump_frame(session: &mut UiSession<WgpuRasterizer>, woke: &mpsc::Receiver<()>, tick: &mut u64) {
    *tick += 1;
    let ns = *tick * 16_000_000;
    let _ = session.frame(ns, ns).unwrap();
    if session.renderer_mut().look_runnable() {
        session.renderer_mut().step_look_work().unwrap();
    }
    if session.frame_demand() == FrameDemand::Wait && !session.renderer_mut().look_runnable() {
        let _ = woke.recv_timeout(Duration::from_millis(4));
    }
}

fn wait_until_idle(session: &mut UiSession<WgpuRasterizer>, woke: &mpsc::Receiver<()>, tick: &mut u64, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        pump_frame(session, woke, tick);
        if session.stroke_lifecycle() == StrokeLifecycle::Idle && !session.renderer_mut().look_runnable() {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
    }
}

fn pen_event(session: &UiSession<WgpuRasterizer>, seq: u64, phase: PenPhase, doc_pos: [f32; 2]) -> PenEvent {
    let m = session.state().camera.document_to_surface();
    let sp = Point {
        x: m[0] * doc_pos[0] + m[2] * doc_pos[1] + m[4],
        y: m[1] * doc_pos[0] + m[3] * doc_pos[1] + m[5],
    };
    PenEvent {
        sequence: seq,
        view_revision: session.state().camera.revision,
        pressure: 1.0,
        phase,
        ..support::pen_sample(0, 1, seq * 16_000_000, sp)
    }
}

#[test]
fn judge_passes_perfect_selection_and_fails_empty_and_full_page() {
    let (scenes, gestures) = load_scenes_and_gestures();
    let total_objects: usize = SCENE_ORDER.iter().map(|s| scenes[*s].objects.len()).sum();
    let total_gestures: usize = SCENE_ORDER.iter().flat_map(|s| gestures[*s].values()).map(Vec::len).sum();
    assert_eq!(total_objects, 74);
    assert_eq!(total_gestures, 74 * 7);

    let mut objects = Vec::with_capacity(total_objects);
    for scene_name in SCENE_ORDER {
        let (_, extent, rgba) = open_starter(scene_name);
        let scene = &scenes[scene_name];
        let mut zones = SceneZones::new(extent, &rgba, scene);
        for (label, item) in &scene.objects {
            objects.push(PrecomputedObject { scene: scene_name.to_owned(), object: label.clone(), zones: zones.zones(item) });
        }
    }

    let wrong = |rows: &[ObjectRow]| strokes_that(|judged| !judged.found, rows).len();
    let incomplete = |rows: &[ObjectRow]| strokes_that(|judged| !judged.missing.is_empty(), rows).len();
    for full_seven in [false, true] {
        let strokes = selected_gesture_indices(full_seven).len();
        let perfect = eval_synthetic(&objects, &gestures, full_seven, Zones::everything);
        assert_eq!((wrong(&perfect), incomplete(&perfect)), (0, 0), "every object can pass (full={full_seven})");
        let empty = eval_synthetic(&objects, &gestures, full_seven, |zones| BitMask::new(zones.core.w, zones.core.h));
        assert_eq!(wrong(&empty), 74 * strokes, "nothing selected misses everywhere (full={full_seven})");
        let page = eval_synthetic(&objects, &gestures, full_seven, |zones| BitMask::full(zones.core.w, zones.core.h));
        assert_eq!(wrong(&page), 74 * strokes, "the whole page misses everywhere (full={full_seven})");
        let cut = eval_synthetic(&objects, &gestures, full_seven, |zones| {
            let mut sel = zones.everything();
            if let Some((_, part)) = zones.parts.first() { sel.and_not_assign(part); }
            sel
        });
        let with_parts = objects.iter().filter(|object| !object.zones.parts.is_empty()).count();
        assert_eq!((wrong(&cut), incomplete(&cut)), (0, with_parts * strokes), "a part left out is noticed (full={full_seven})");
    }
}

#[test]
fn paint_selection_on_starter_paintings() {
    let (scenes, gestures) = load_scenes_and_gestures();
    let full_seven = std::env::var("SELECTION_SCENES").is_ok_and(|v| v == "all");
    let indices = selected_gesture_indices(full_seven);
    let weights: Arc<[u8]> = std::fs::read(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/models/selection.bin"),
    )
    .unwrap()
    .into();

    let mut rows = Vec::new();
    for scene_name in SCENE_ORDER {
        let (document, extent, rgba) = open_starter(scene_name);
        let mut renderer = match WgpuRasterizer::new_native_headless(document.composition().color) {
            Ok(renderer) => renderer,
            Err(GpuRasterError::AdapterUnavailable | GpuRasterError::HardwareAdapterRequired) => {
                eprintln!("skipping selection_scenes: no hardware GPU available");
                return;
            }
            Err(err) => panic!("headless renderer failed for {scene_name}: {err:?}"),
        };
        let (wake_tx, wake_rx) = mpsc::channel();
        renderer.set_preparation_wake(Arc::new(move || { let _ = wake_tx.send(()); }));
        renderer.load_object_weights(weights.clone()).unwrap();

        let mut session = UiSession::new(renderer, document, [1280, 960], Platform::Gtk).unwrap();
        let _ = session.dispatch(UiAction::Invoke { command: CommandId::SelectionBrush }).unwrap();
        let _ = session.dispatch(UiAction::Invoke { command: CommandId::SelectionSnap }).unwrap();
        assert!(session.command(CommandId::SelectionSnap).selected, "Snap to edges must be active");

        let mut tick = 1u64;
        let init_deadline = Instant::now() + Duration::from_secs(60);
        loop {
            pump_frame(&mut session, &wake_rx, &mut tick);
            if session.engine().backend().settled() && session.stroke_lifecycle() == StrokeLifecycle::Idle {
                break;
            }
            assert!(Instant::now() < init_deadline, "{scene_name}: initial frame never settled");
        }

        let scene = &scenes[scene_name];
        let mut zones = SceneZones::new(extent, &rgba, scene);
        let mut seq = 1u64;

        for (label, item) in &scene.objects {
            let zones = zones.zones(item);
            let gs = &gestures[scene_name][label];
            let mut results = Vec::with_capacity(indices.len());
            for &idx in indices {
                let g = &gs[idx];
                let _ = session
                    .dispatch(UiAction::SetToolSetting {
                        id: "selection_brush_size".into(),
                        value: (2.0 * g.radius).clamp(0.5, 10_000.0),
                    })
                    .unwrap();

                let first = [g.points[0][0] + 0.5, g.points[0][1] + 0.5];
                seq += 1;
                session.pen(pen_event(&session, seq, PenPhase::Down, first));
                for (step, &[x, y]) in g.points.iter().skip(1).enumerate() {
                    seq += 1;
                    session.pen(pen_event(&session, seq, PenPhase::Move, [x + 0.5, y + 0.5]));
                    if step % 8 == 7 {
                        pump_frame(&mut session, &wake_rx, &mut tick);
                    }
                }
                let last_pt = *g.points.last().unwrap();
                seq += 1;
                session.pen(pen_event(&session, seq, PenPhase::Up, [last_pt[0] + 0.5, last_pt[1] + 0.5]));
                wait_until_idle(&mut session, &wake_rx, &mut tick, &format!("{scene_name}/{label} {}", g.kind));

                let sel = selection_mask(session.engine().document().working.selection.as_ref(), extent[0], extent[1]);
                results.push(GestureResult { place: idx, kind: g.kind.clone(), judged: zones.judge(&sel), wand_passed: g.wand_passed });

                if session.engine().document().working.selection.is_some() {
                    let _ = session.dispatch(UiAction::Invoke { command: CommandId::Deselect }).unwrap();
                    wait_until_idle(&mut session, &wake_rx, &mut tick, "deselect");
                }
            }
            rows.push(ObjectRow { scene: scene_name.to_owned(), object: label.clone(), gestures: results });
        }
    }

    print_report(&rows, full_seven);
    let mut new = Vec::new();
    let mut allowed = Misses::new();
    for (list, missed) in [
        ("known-misses.json", strokes_that(|judged| !judged.found, &rows)),
        ("known-missing-parts.json", strokes_that(|judged| judged.found && !judged.missing.is_empty(), &rows)),
    ] {
        let known = known(list, &scenes);
        let now_right: Vec<_> = known.iter().filter(|miss| indices.contains(&miss.2) && !missed.contains(*miss)).collect();
        println!("   {list}: {} strokes, now right: {now_right:?}", known.len());
        allowed.extend(known);
        new.extend(missed.difference(&allowed).map(|miss| format!("{miss:?} is not in {list}")));
    }
    assert!(new.is_empty(), "{}", new.join("\n"));
}

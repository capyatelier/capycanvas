pub mod font_reference;

use crate::headless::{HeadlessApp, HeadlessAppConfig};
use ctk_headless::{MouseButton, PopupSlot, PresentationMode};
use layer_core::DefaultBrushPreset;
use layer_ui::{
    BubbleAction, BubbleGrab, ContactPhase, CustomizationAction, Panel, ScreenInfo, Theme,
    ToolVariant, UiAction,
};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const CONFIGS: [(&str, [u32; 2], f64, bool); 4] = [
    ("desktop-light", [1600, 1000], 1.0, false),
    ("desktop-dark", [1600, 1000], 1.0, true),
    ("phone-light", [390, 844], 2.0, false),
    ("phone-dark", [390, 844], 2.0, true),
];
pub const SCENES: [&str; 5] = ["default", "panels", "collapsed", "drawers", "bubbles"];
const HIT_STEP: f32 = 8.0;
const LIVE_READOUTS: [&str; 1] = ["panel: Stats"];
const RAW_ID: &str = "  #";
const LISTED: usize = 60;
const RENAMED: &str = "renamed";
const DESKTOP_SHARDS: usize = 4;
const QUIET: Duration = Duration::from_millis(250);
const UNQUIET_FRAMES: usize = 300;
const UNSAFE_TO_PRESS: [&str; 4] = ["WindowControl", "HeaderDragRegion", "CloseConfirm", "WorkspaceClose"];

pub struct HitMap {
    pub cols: usize,
    pub rows: usize,
    pub cells: Vec<Option<String>>,
}

impl HitMap {
    fn query(app: &HeadlessApp, size: [u32; 2]) -> Self {
        let cols = (size[0] as f32 / HIT_STEP).ceil() as usize;
        let rows = (size[1] as f32 / HIT_STEP).ceil() as usize;
        let points = (0..rows * cols).map(|i| Self::point(cols, i)).collect();
        let cells = app.app().query_hits(points).into_iter().map(|cell| cell.map(|s| without_internal_ids(&s))).collect();
        Self { cols, rows, cells }
    }

    fn point(cols: usize, index: usize) -> [f32; 2] {
        [((index % cols) as f32 + 0.5) * HIT_STEP, ((index / cols) as f32 + 0.5) * HIT_STEP]
    }

    fn targets(&self) -> BTreeMap<String, [f32; 2]> {
        let mut cells: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (index, cell) in self.cells.iter().enumerate() {
            if let Some(target) = cell {
                cells.entry(target.clone()).or_default().push(index);
            }
        }
        cells.into_iter().map(|(target, list)| (target, Self::point(self.cols, list[list.len() / 2]))).collect()
    }

    fn neutral(&self) -> [f32; 2] {
        let center = [self.cols as f32 * HIT_STEP * 0.5, self.rows as f32 * HIT_STEP * 0.5];
        let distance = |p: [f32; 2]| (p[0] - center[0]).powi(2) + (p[1] - center[1]).powi(2);
        (0..self.cells.len())
            .filter(|&i| self.cells[i].is_none())
            .map(|i| Self::point(self.cols, i))
            .min_by(|a, b| distance(*a).total_cmp(&distance(*b)))
            .unwrap_or(center)
    }

    fn encode(&self) -> String {
        let mut legend: Vec<&str> = vec!["-"];
        let mut ids: HashMap<&str, usize> = HashMap::from([("-", 0)]);
        let mut out = String::new();
        for row in self.cells.chunks(self.cols) {
            let mut runs: Vec<(usize, usize)> = Vec::new();
            for cell in row {
                let key = cell.as_deref().unwrap_or("-");
                let id = *ids.entry(key).or_insert_with(|| {
                    legend.push(key);
                    legend.len() - 1
                });
                match runs.last_mut() {
                    Some((last, count)) if *last == id => *count += 1,
                    _ => runs.push((id, 1)),
                }
            }
            let line: Vec<String> = runs.iter().map(|(id, count)| format!("{id}*{count}")).collect();
            out.push_str(&line.join(" "));
            out.push('\n');
        }
        let mut text = format!("step {HIT_STEP} cols {} rows {}\n", self.cols, self.rows);
        for (id, key) in legend.iter().enumerate() {
            let _ = writeln!(text, "{id} {key}");
        }
        text + "grid\n" + &out
    }

    pub fn decode(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        let header: Vec<&str> = lines.next()?.split(' ').collect();
        let (cols, rows) = (header.get(3)?.parse().ok()?, header.get(5)?.parse().ok()?);
        let mut legend = Vec::new();
        for line in lines.by_ref() {
            if line == "grid" {
                break;
            }
            let (_, key) = line.split_once(' ')?;
            legend.push((key != "-").then(|| key.to_owned()));
        }
        let mut cells = Vec::with_capacity(cols * rows);
        for line in lines {
            for run in line.split(' ') {
                let (id, count) = run.split_once('*')?;
                let target = legend.get(id.parse::<usize>().ok()?)?.clone();
                cells.extend(std::iter::repeat_n(target, count.parse().ok()?));
            }
        }
        Some(Self { cols, rows, cells })
    }
}

fn without_internal_ids(target: &str) -> String {
    let mut out = String::with_capacity(target.len());
    let mut rest = target;
    while let Some(at) = ["TransformId(", "ScrollId("].iter().filter_map(|p| rest.find(p).map(|i| i + p.len())).min() {
        out.push_str(&rest[..at]);
        rest = rest[at..].trim_start_matches(|c: char| c.is_ascii_digit());
    }
    out + rest
}

fn dump_a11y(app: &HeadlessApp) -> String {
    let Some(tree) = app.accessibility().latest_tree() else { return String::new() };
    let nodes: HashMap<_, _> = tree.nodes.into_iter().collect();
    let mut out = String::new();
    let mut stack = vec![(tree.tree.map_or(accesskit::NodeId(0), |t| t.root), 0usize)];
    while let Some((id, depth)) = stack.pop() {
        let Some(node) = nodes.get(&id) else { continue };
        let mut shown = node.clone();
        shown.clear_children();
        let focus = if id == tree.focus { "* " } else { "" };
        let _ = writeln!(out, "{}{focus}{shown:?}{RAW_ID}{}", "  ".repeat(depth), id.0);
        stack.extend(node.children().iter().rev().map(|&child| (child, depth + 1)));
    }
    out
}

fn write_png(path: &Path, extent: [u32; 2], bgra: &[u8]) -> Result<(), String> {
    let rgba: Vec<u8> = bgra.as_chunks::<4>().0.iter().flat_map(|p| [p[2], p[1], p[0], p[3]]).collect();
    let file = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), extent[0], extent[1]);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
    writer.write_image_data(&rgba).map_err(|e| e.to_string())
}

pub fn read_png(path: &Path) -> Option<([u32; 2], Vec<u8>)> {
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).ok()?));
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    buf.truncate(info.buffer_size());
    Some(([info.width, info.height], buf))
}

struct Session {
    app: HeadlessApp,
    size: [u32; 2],
    idle_a11y: String,
    idle_hits: HitMap,
    idle_pixels: Vec<u8>,
}

fn activity(app: &HeadlessApp) -> [u64; 5] {
    let mut pixels = std::collections::hash_map::DefaultHasher::new();
    std::hash::Hash::hash(&app.readback_main_bgra8(), &mut pixels);
    [
        std::hash::Hasher::finish(&pixels),
        app.presentation().popup_presents(),
        app.accessibility().update_count() as u64,
        u64::from(app.app().menu_popup_mapped()),
        u64::from(app.app().tooltip_popup_mapped()),
    ]
}

fn settle(app: &HeadlessApp) {
    let mut last = activity(app);
    let mut since = Instant::now();
    for _ in 0..UNQUIET_FRAMES {
        app.sync_shell();
        app.tick_vblank();
        app.app().sync_ui();
        let busy = app.app().query_owner().is_ok_and(|q| q.workspace_busy || q.pending_document_edits);
        let now = activity(app);
        if busy || now != last {
            last = now;
            since = Instant::now();
        } else if since.elapsed() >= QUIET {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    eprintln!("owner busy or pixels, popups or accessibility still changing after {UNQUIET_FRAMES} frames");
}

fn wait_ready(app: &HeadlessApp) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline {
        app.tick_vblank();
        let query = app.app().query_owner()?;
        if let Some(error) = query.host_error {
            return Err(error);
        }
        if query.startup_complete && query.paint_ready && query.frames_rendered > 0 && query.workspace_ready
            && !query.workspace_busy && app.app().ui_presents() > 0
        {
            settle(app);
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Err("headless app not ready".into())
}

fn customize(action: CustomizationAction) -> UiAction {
    UiAction::Customize { action }
}

fn scene_actions(app: &HeadlessApp, scene: &str, size: [u32; 2]) -> Result<Vec<UiAction>, String> {
    let snapshot = app.app().shared.model.snapshot.load_full().as_ref().clone().ok_or("no snapshot")?;
    let layout = &snapshot.layout.workspace.layout;
    let groups: BTreeSet<u32> = Panel::ALL.iter().filter_map(|&p| layout.panel_group(p)).collect();
    let viewport = [size[0] as f32, size[1] as f32];
    Ok(match scene {
        "default" => Vec::new(),
        "panels" => Panel::ALL.iter().map(|&panel| customize(CustomizationAction::SetPanelVisible { panel, visible: true })).collect(),
        "collapsed" => groups.iter().map(|&group| customize(CustomizationAction::SetColumnCollapsed { group, collapsed: true })).collect(),
        "drawers" => groups.iter().filter_map(|&g| layout.column_for_group(g)).collect::<BTreeSet<_>>().into_iter()
            .map(|column| customize(CustomizationAction::SetColumnDrawers { column, drawers: true }))
            .chain(layout.panel_group(Panel::Layers).map(|group| customize(CustomizationAction::ToggleColumnDrawer { group, panel: Panel::Layers })))
            .collect(),
        "bubbles" => [DefaultBrushPreset::Pencil, DefaultBrushPreset::Marker].iter().enumerate().flat_map(|(i, &preset)| {
            let grab = BubbleGrab::Variant { variant: ToolVariant::BrushPreset { id: preset as u32 } };
            let at = [viewport[0] * (0.4 + 0.2 * i as f32), viewport[1] * 0.5];
            [ContactPhase::Down, ContactPhase::Move, ContactPhase::Up].map(|phase| UiAction::Bubble {
                action: BubbleAction::Drag { grab, phase, position: at, viewport },
            })
        }).collect(),
        other => return Err(format!("unknown scene {other}")),
    })
}

impl Session {
    fn launch(config: &str, scene: &str, workspaces: &Path) -> Result<Self, String> {
        let _ = std::fs::remove_dir_all(workspaces);
        std::fs::create_dir_all(workspaces).map_err(|e| e.to_string())?;
        let &(_, size, scale, dark) = CONFIGS.iter().find(|c| c.0 == config).ok_or("unknown config")?;
        let mut launch = HeadlessAppConfig::default()
            .with_initial_size(size)
            .with_scale(scale)
            .with_presentation_mode(PresentationMode::Manual)
            .with_workspaces_dir(workspaces.to_path_buf());
        launch.screen = Some(ScreenInfo { extent: size, ppi: Some(96) });
        let app = HeadlessApp::launch(launch)?;
        wait_ready(&app)?;
        let theme = if dark { Theme::Dark } else { Theme::Light };
        app.app().dispatch(UiAction::SetTheme { theme: Some(theme) })?;
        settle(&app);
        for action in scene_actions(&app, scene, size)? {
            let _ = app.app().dispatch(action);
            settle(&app);
        }
        let idle_hits = HitMap::query(&app, size);
        let mut session = Self { idle_a11y: dump_a11y(&app), idle_hits, idle_pixels: Vec::new(), size, app };
        session.idle_pixels = session.pixels(&session.idle_hits).map(|(_, px)| px).unwrap_or_default();
        Ok(session)
    }

    fn pixels(&self, hits: &HitMap) -> Option<([u32; 2], Vec<u8>)> {
        let (extent, mut bgra) = self.app.readback_main_bgra8()?;
        let scale = extent[0] as f32 / self.size[0] as f32;
        for target in hits.cells.iter().flatten().collect::<BTreeSet<_>>() {
            if !target.contains("GroupBody") || !LIVE_READOUTS.iter().any(|live| target.contains(live)) {
                continue;
            }
            let rect: Vec<f32> = target.rsplit_once('[').map_or("", |(_, r)| r.trim_end_matches(']'))
                .split(", ").filter_map(|v| v.parse().ok()).collect();
            let [x, y, w, h] = rect[..] else { continue };
            let clamp = |v: f32, max: u32| ((v * scale).round().max(0.0) as u32).min(max);
            for row in clamp(y, extent[1])..clamp(y + h, extent[1]) {
                let start = (row * extent[0] + clamp(x, extent[0])) as usize * 4;
                let end = (row * extent[0] + clamp(x + w, extent[0])) as usize * 4;
                bgra[start..end].fill(0);
            }
        }
        Some((extent, bgra))
    }

    fn capture(&self, dir: &Path, state: &str) -> Result<(), String> {
        let hits = HitMap::query(&self.app, self.size);
        let (extent, bgra) = self.pixels(&hits).ok_or("no main frame")?;
        write_png(&dir.join(format!("{state}.png")), extent, &bgra)?;
        for (slot, mapped, tag) in [
            (PopupSlot::Menu, self.app.app().menu_popup_mapped(), "menu"),
            (PopupSlot::Tooltip, self.app.app().tooltip_popup_mapped(), "tooltip"),
        ] {
            if let Some(frame) = mapped.then(|| self.app.presentation().last_popup_frame(slot)).flatten() {
                write_png(&dir.join(format!("{state}.{tag}.png")), frame.extent, &frame.readback_bgra8())?;
            }
        }
        std::fs::write(dir.join(format!("{state}.a11y.txt")), dump_a11y(&self.app)).map_err(|e| e.to_string())?;
        std::fs::write(dir.join(format!("{state}.hits.txt")), hits.encode()).map_err(|e| e.to_string())
    }

    fn is_idle(&self) -> bool {
        let hits = HitMap::query(&self.app, self.size);
        dump_a11y(&self.app) == self.idle_a11y
            && hits.cells == self.idle_hits.cells
            && self.pixels(&hits).is_some_and(|(_, px)| px == self.idle_pixels)
    }
}

type IdleState = (String, Vec<Option<String>>, Vec<u8>);

fn relaunch(config: &str, scene: &str, workspaces: &Path, reference: &IdleState) -> Result<Session, String> {
    for _ in 0..3 {
        let session = Session::launch(config, scene, workspaces)?;
        if session.idle_a11y == reference.0 && session.idle_hits.cells == reference.1 && session.idle_pixels == reference.2 {
            return Ok(session);
        }
        session.app.close();
    }
    eprintln!("{config}/{scene}: relaunched idle state differs from the first launch");
    Session::launch(config, scene, workspaces)
}

pub fn capture_one(root: &Path, config: &str, scene: &str, shard: usize, shards: usize) -> Result<usize, String> {
    let dir = root.join(config).join(scene);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let workspaces = root.with_extension(format!("workspaces-{config}-{scene}-{shard}"));
    let mut session = Session::launch(config, scene, &workspaces)?;
    if shard == 0 {
        session.capture(&dir, "idle")?;
    }
    let reference = (session.idle_a11y.clone(), session.idle_hits.cells.clone(), session.idle_pixels.clone());
    let (mut count, mut relaunches) = (usize::from(shard == 0), 0);
    let pressed_elsewhere: BTreeSet<String> = match scene {
        "default" => BTreeSet::new(),
        _ => std::fs::read_to_string(root.join(config).join("default/idle.hits.txt")).ok()
            .and_then(|text| HitMap::decode(&text)).map(|map| map.targets().into_keys().collect()).unwrap_or_default(),
    };
    let targets = session.idle_hits.targets();
    let neutral = session.idle_hits.neutral();
    for (target, point) in targets.iter().skip(shard).step_by(shards.max(1)) {
        let name = format!("x{}-y{}", point[0] as u32, point[1] as u32);
        session.app.pointer_move(*point);
        settle(&session.app);
        session.capture(&dir, &format!("hover-{name}"))?;
        count += 1;
        if pressed_elsewhere.contains(target) || UNSAFE_TO_PRESS.iter().any(|u| target.contains(u)) {
            session.app.pointer_move(neutral);
            settle(&session.app);
            continue;
        }
        session.app.pointer_press(MouseButton::Primary, *point);
        settle(&session.app);
        session.capture(&dir, &format!("press-{name}"))?;
        session.app.pointer_release(MouseButton::Primary, *point);
        settle(&session.app);
        session.capture(&dir, &format!("click-{name}"))?;
        count += 2;
        session.app.press_escape();
        session.app.pointer_move(neutral);
        settle(&session.app);
        if !session.is_idle() {
            session.app.close();
            session = relaunch(config, scene, &workspaces, &reference)?;
            relaunches += 1;
        }
    }
    session.app.close();
    let _ = std::fs::remove_dir_all(&workspaces);
    eprintln!("{config}/{scene} {shard}/{shards}: {count} states, {relaunches} relaunches");
    Ok(count)
}

pub fn capture_all(root: &Path, exe: &Path, jobs: usize) -> Result<usize, String> {
    let (mut total, mut failures) = (0, Vec::new());
    for scenes in [&SCENES[..1], &SCENES[1..]] {
        let mut pending: Vec<(&str, &str, usize, usize)> = CONFIGS.iter().flat_map(|c| {
            let shards = if c.1[0] > c.1[1] { DESKTOP_SHARDS } else { 1 };
            scenes.iter().flat_map(move |s| (0..shards).map(move |i| (c.0, *s, i, shards)))
        }).collect();
        pending.sort_by_key(|&(config, scene, ..)| (config.starts_with("desktop"), scene == "panels"));
        let mut running: Vec<(String, std::process::Child)> = Vec::new();
        while !pending.is_empty() || !running.is_empty() {
            while running.len() < jobs && let Some((config, scene, shard, shards)) = pending.pop() {
                let child = std::process::Command::new(exe)
                    .args(["capture-one", &root.to_string_lossy(), config, scene, &format!("{shard}/{shards}")])
                    .stdout(std::process::Stdio::piped())
                    .spawn()
                    .map_err(|e| e.to_string())?;
                running.push((format!("{config}/{scene} {shard}/{shards}"), child));
            }
            let (label, child) = running.remove(0);
            let output = child.wait_with_output().map_err(|e| e.to_string())?;
            let stdout = String::from_utf8_lossy(&output.stdout);
            match stdout.lines().last().and_then(|l| l.trim().parse::<usize>().ok()) {
                Some(count) if output.status.success() => total += count,
                _ => failures.push(format!("{label} failed: {stdout}")),
            }
        }
    }
    if failures.is_empty() { Ok(total) } else { Err(failures.join("\n")) }
}

fn files(root: &Path) -> BTreeSet<PathBuf> {
    let mut out = BTreeSet::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if let Ok(rel) = path.strip_prefix(root) {
                out.insert(rel.to_path_buf());
            }
        }
    }
    out
}

fn diff_png(a: &Path, b: &Path) -> Option<String> {
    let (Some((ea, pa)), Some((eb, pb))) = (read_png(a), read_png(b)) else { return Some("unreadable".into()) };
    if ea != eb {
        return Some(format!("size {ea:?} -> {eb:?}"));
    }
    let (mut count, mut max_delta, mut bbox) = (0usize, 0u8, [u32::MAX, u32::MAX, 0, 0]);
    for (i, (x, y)) in pa.as_chunks::<4>().0.iter().zip(pb.as_chunks::<4>().0).enumerate() {
        if x != y {
            let (px, py) = (i as u32 % ea[0], i as u32 / ea[0]);
            count += 1;
            max_delta = max_delta.max(x.iter().zip(y).map(|(p, q)| p.abs_diff(*q)).max().unwrap_or(0));
            bbox = [bbox[0].min(px), bbox[1].min(py), bbox[2].max(px), bbox[3].max(py)];
        }
    }
    (count > 0).then(|| format!("{count} px differ, max delta {max_delta}, bbox x{}..{} y{}..{}", bbox[0], bbox[2], bbox[1], bbox[3]))
}

struct A11yDiff {
    unexpected: Option<String>,
    accepted: bool,
    raw_ids: usize,
}

fn rule_matches(pattern: &str, text: &str) -> bool {
    pattern.split(" && ").all(|part| text.contains(part))
}

fn diff_a11y(name: &str, a: &str, b: &str, accepted: &[(String, String)]) -> A11yDiff {
    let split = |text: &str| -> Vec<(String, String)> {
        text.lines().map(|l| l.rsplit_once(RAW_ID).map_or((l.into(), String::new()), |(c, i)| (c.into(), i.into()))).collect()
    };
    let (la, lb) = (split(a), split(b));
    let ids = |lines: &[(String, String)]| lines.iter().rev().map(|(c, i)| (c.trim_start().to_owned(), i.clone())).collect::<HashMap<_, _>>();
    let (ia, ib) = (ids(&la), ids(&lb));
    let raw_ids = ia.iter().filter(|(c, i)| ib.get(*c).is_some_and(|j| j != *i)).count();
    fn count(lines: &[(String, String)]) -> BTreeMap<&str, i64> {
        lines.iter().fold(BTreeMap::new(), |mut m, (c, _)| {
            *m.entry(c.trim_start()).or_default() += 1;
            m
        })
    }
    let (ca, cb) = (count(&la), count(&lb));
    let changed = |x: &BTreeMap<&str, i64>, y: &BTreeMap<&str, i64>| -> Vec<String> {
        x.iter().filter(|(l, n)| y.get(*l).copied().unwrap_or(0) < **n).map(|(l, _)| l.to_string()).collect()
    };
    let is_accepted = |line: &String| accepted.iter().any(|(_, pattern)| rule_matches(pattern, &format!("{name} {line}")));
    let (removed, added) = (changed(&ca, &cb), changed(&cb, &ca));
    let total = removed.len() + added.len();
    let (removed, added): (Vec<_>, Vec<_>) = (removed.into_iter().filter(|l| !is_accepted(l)).collect(), added.into_iter().filter(|l| !is_accepted(l)).collect());
    let kept = |lines: &[(String, String)]| lines.iter().map(|(c, _)| c).filter(|c| !is_accepted(c)).cloned().collect::<Vec<_>>();
    let reordered = total == 0 && kept(&la) != kept(&lb);
    let total = total + usize::from(la.iter().map(|(c, _)| c).ne(lb.iter().map(|(c, _)| c)));
    let unexpected = (!removed.is_empty() || !added.is_empty() || reordered).then(|| {
        let mut out = format!("{} removed, {} added", removed.len(), added.len());
        if reordered {
            out.push_str(", order or nesting changed");
        }
        for (sign, lines) in [("-", &removed), ("+", &added)] {
            for line in lines.iter().take(3) {
                let _ = write!(out, "\n      {sign} {}", line.chars().take(240).collect::<String>());
            }
        }
        out
    });
    A11yDiff { accepted: unexpected.is_none() && total > 0, unexpected, raw_ids }
}

fn diff_hits(a: &str, b: &str) -> Option<String> {
    let (Some(ma), Some(mb)) = (HitMap::decode(a), HitMap::decode(b)) else { return Some("unreadable".into()) };
    if ma.cols != mb.cols || ma.rows != mb.rows {
        return Some(format!("grid {}x{} -> {}x{}", ma.cols, ma.rows, mb.cols, mb.rows));
    }
    let mut pairs: BTreeMap<(String, String), usize> = BTreeMap::new();
    let mut bbox = [usize::MAX, usize::MAX, 0, 0];
    for (i, (x, y)) in ma.cells.iter().zip(&mb.cells).enumerate() {
        if x != y {
            let key = (x.clone().unwrap_or("-".into()), y.clone().unwrap_or("-".into()));
            *pairs.entry(key).or_default() += 1;
            let (c, r) = (i % ma.cols, i / ma.cols);
            bbox = [bbox[0].min(c), bbox[1].min(r), bbox[2].max(c), bbox[3].max(r)];
        }
    }
    let total: usize = pairs.values().sum();
    if total == 0 {
        return (a != b).then(|| "same cells, different target rects or legend".into());
    }
    let rect = |target: &str| target.rsplit_once('[').map(|(_, r)| r.to_owned());
    let (mut forward, mut backward) = (HashMap::new(), HashMap::new());
    let one_to_one = ma.cells.iter().zip(&mb.cells).all(|(x, y)| *forward.entry(x).or_insert(y) == y && *backward.entry(y).or_insert(x) == x)
        && pairs.keys().all(|(x, y)| x != "-" && y != "-" && rect(x) == rect(y));
    if one_to_one {
        return Some(RENAMED.into());
    }
    let step = HIT_STEP as usize;
    let mut out = format!("{total} cells differ, bbox x{}..{} y{}..{}", bbox[0] * step, (bbox[2] + 1) * step, bbox[1] * step, (bbox[3] + 1) * step);
    let mut sorted: Vec<_> = pairs.into_iter().collect();
    sorted.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    for ((from, to), n) in sorted.iter().take(3) {
        let _ = write!(out, "\n      {n}x {} -> {}", from.chars().take(160).collect::<String>(), to.chars().take(160).collect::<String>());
    }
    Some(out)
}

pub fn read_accepted(path: Option<&Path>) -> Vec<(String, String)> {
    let text = path.and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    text.lines().filter_map(|l| l.split_once(" | ")).map(|(label, pattern)| (label.trim().into(), pattern.trim().into())).collect()
}

fn state_target(base: &Path, rel: &Path, idle: &mut HashMap<PathBuf, Option<HitMap>>) -> String {
    let stem = rel.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default();
    let point = stem.split_once("-x").and_then(|(_, r)| r.split_once("-y")).and_then(|(x, r)| {
        Some((x.parse::<f32>().ok()?, r.split(|c: char| !c.is_ascii_digit()).next()?.parse::<f32>().ok()?))
    });
    let (Some(dir), Some((x, y))) = (rel.parent(), point) else { return String::new() };
    let map = idle.entry(dir.to_path_buf()).or_insert_with(|| {
        std::fs::read_to_string(base.join(dir).join("idle.hits.txt")).ok().and_then(|t| HitMap::decode(&t))
    });
    map.as_ref()
        .and_then(|m| m.cells.get((y / HIT_STEP) as usize * m.cols + (x / HIT_STEP) as usize)?.clone())
        .map_or(String::new(), |target| format!("target {target}"))
}

pub fn diff(base: &Path, new: &Path, accepted: &[(String, String)]) -> (String, usize) {
    let (fa, fb) = (files(base), files(new));
    let mut unexpected: Vec<String> = fa.difference(&fb).map(|f| format!("missing {}", f.display()))
        .chain(fb.difference(&fa).map(|f| format!("extra   {}", f.display()))).collect();
    let mut kinds = BTreeMap::<&str, usize>::new();
    let (mut accepted_files, mut raw_id_files, mut renamed_hits, mut identical) = (0, 0, 0, 0);
    let mut idle = HashMap::new();
    for rel in fa.intersection(&fb) {
        let (a, b) = (base.join(rel), new.join(rel));
        let name = rel.to_string_lossy();
        let context = format!("{name} {}", state_target(base, rel, &mut idle));
        let kind = ["a11y.txt", "hits.txt", "png"].into_iter().find(|k| name.ends_with(k)).unwrap_or("other");
        let text = |p: &Path| std::fs::read_to_string(p).unwrap_or_default();
        let (result, accepted_lines) = match kind {
            "png" => (diff_png(&a, &b), false),
            "hits.txt" => (diff_hits(&text(&a), &text(&b)), false),
            _ => {
                let d = diff_a11y(&context, &text(&a), &text(&b), accepted);
                raw_id_files += usize::from(d.raw_ids > 0);
                (d.unexpected, d.accepted)
            }
        };
        match result {
            Some(detail) if detail == RENAMED => renamed_hits += 1,
            Some(detail) if accepted.iter().any(|(_, p)| rule_matches(p, &format!("{context} {detail}"))) => accepted_files += 1,
            Some(detail) => {
                *kinds.entry(kind).or_default() += 1;
                unexpected.push(format!("differ  {name}: {detail}"));
            }
            None if accepted_lines => accepted_files += 1,
            None => identical += 1,
        }
    }
    let mut report = format!(
        "{} files: {identical} identical, {} unexpected ({} missing or extra, differing {kinds:?}), {accepted_files} accepted; informational: raw accessibility node ids changed in {raw_id_files} files, hit targets renamed with identical cells and rects in {renamed_hits} files\n",
        fa.union(&fb).count(), unexpected.len(), fa.symmetric_difference(&fb).count(),
    );
    for (label, pattern) in accepted {
        let _ = writeln!(report, "accepted when a change contains {pattern:?}: {label}");
    }
    let full = new.with_extension("diff.txt");
    let _ = std::fs::write(&full, report.clone() + &unexpected.join("\n") + "\n");
    for line in unexpected.iter().take(LISTED) {
        let _ = writeln!(report, "{line}");
    }
    if unexpected.len() > LISTED {
        let _ = writeln!(report, "... {} more in {}", unexpected.len() - LISTED, full.display());
    }
    (report, unexpected.len())
}

use ctk_headless::{HeadlessEvent, InputPhase, KeyEvent, KeyModifiers, MouseButton, PenPhase, PenTool};
use ctk_runtime::services::{DataKinds, DragSession, DropPhase, FileChoice, FileHandle};
use layer_core::{Document, DocumentNames, PortableId};
use layer_ui::{ControlSurface, Settings, UiAction};
use layer_ui_driver::headless::{HeadlessApp, HeadlessAppConfig, HeadlessCanvasHandle};
use png_frames::{Channels, Picture, PngFrames};
use serde::Deserialize;
use serde_json::{Value, json};
use std::fs;
use std::io::BufRead;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const USAGE: &str = "usage: capy-film WIDTH HEIGHT SCALE [REFRESH_HZ] [--hdr] [--live] [--storage FOLDER] < requests.jsonl";
const PATIENCE: Duration = Duration::from_secs(120);
const OPENING: Duration = Duration::from_secs(30);

#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Settings { settings: Box<Settings> },
    Canvas { width: u32, height: u32 },
    Open { files: Vec<PathBuf> },
    Choose { files: Vec<PathBuf> },
    Act { action: UiAction },
    Press { action: UiAction },
    Settle,
    State,
    Tree,
    Shot { file: PathBuf, crop: Option<[u32; 4]> },
    Play(Play),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Play {
    cues: Vec<Cue>,
    until_s: f64,
    frames: Option<PathBuf>,
    fps: u32,
    crop: Option<[u32; 4]>,
    #[serde(default)]
    first: usize,
    #[serde(default)]
    hold: bool,
}

#[derive(Deserialize)]
struct Cue {
    at: f64,
    #[serde(flatten)]
    input: Input,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Input {
    Act(UiAction),
    Press(UiAction),
    Pen { phase: Phase, at: [f32; 2], pressure: f32, tilt: [f32; 2] },
    PenLeave {},
    Touch { phase: Phase, at: [f32; 2], slot: i32 },
    Mouse { at: [f32; 2], down: Option<bool> },
    MouseLeave {},
    Files { phase: Phase, at: [f32; 2], files: Vec<PathBuf> },
    Key { keysym: u32, text: String, modifiers: Vec<String> },
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Phase { Hover, Down, Move, Up }

struct Film { app: HeadlessApp, pictures: PngFrames, live: bool }

fn main() {
    let args: Vec<f64> = std::env::args().skip(1).filter_map(|word| word.parse().ok()).collect();
    let (size, scale, hz) = match *args.as_slice() {
        [width, height, scale] => ([width as u32, height as u32], scale, 60.),
        [width, height, scale, hz] => ([width as u32, height as u32], scale, hz),
        _ => { eprintln!("{USAGE}"); std::process::exit(2); }
    };
    let mut config = HeadlessAppConfig::default().with_initial_size(size).with_scale(scale).with_refresh_hz(hz);
    let [hdr, live] = ["--hdr", "--live"].map(|option| std::env::args().any(|word| word == option));
    config = if live { config.with_live_clock() } else { config.with_stepped_loops() };
    config.hdr = hdr;
    let storage = std::env::args_os().skip_while(|word| word != "--storage").nth(1);
    if let Some(folder) = &storage { config = config.with_storage_roots(layer_ui_owner::StorageRoots::within(folder.as_ref())); }
    let started = |app: &HeadlessApp| if storage.is_some() { app.open_new_drawing_from_gallery(PATIENCE) } else { app.wait_ready(PATIENCE) };
    let film = match HeadlessApp::launch(config).and_then(|app| started(&app).map(|_| app)) {
        Ok(app) => Film { app, pictures: PngFrames::default(), live },
        Err(error) => { eprintln!("{error}"); std::process::exit(1); }
    };
    println!("{}", json!({"ready": true}));
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() { continue; }
        let reply = serde_json::from_str(&line).map_err(|error| error.to_string()).and_then(|request| film.answer(request));
        println!("{}", reply.unwrap_or_else(|error| json!({"error": error})));
    }
    film.app.close();
}

impl Film {
    fn answer(&self, request: Request) -> Result<Value, String> {
        match request {
            Request::Settings { settings } => self.act(UiAction::RestoreSettings { settings })?,
            Request::Canvas { width, height } => {
                let names = DocumentNames { paint: "Layer 1".into(), paper: "Paper".into() };
                self.app.app().open_project(Document::new(PortableId::random(), width, height, names))?;
                self.app.wait_compiled(PATIENCE)?;
            }
            Request::Open { files } => self.open(files)?,
            Request::Choose { files } => self.app.services().answer(FileChoice::Selected(files.into_iter().map(FileHandle::local).collect())),
            Request::Act { action } => { self.act(action)?; self.app.wait_compiled(PATIENCE)?; }
            Request::Press { action } => { self.press(action)?; self.app.wait_compiled(PATIENCE)?; }
            Request::Settle => { self.app.wait_compiled(PATIENCE)?; }
            Request::State => return self.state(),
            Request::Tree => return Ok(self.tree()),
            Request::Shot { file, crop } => {
                self.app.wait_compiled(PATIENCE)?;
                save(self.app.canvas(), &self.pictures, file, crop)?;
                self.pictures.finish()?;
            }
            Request::Play(play) => return if self.live { self.play_live(play) } else { self.play(play) },
        }
        Ok(json!({"ok": true}))
    }

    fn epoch(&self) -> Result<u64, String> {
        self.app.wait_compiled(PATIENCE)?;
        let snapshot = self.app.app().shared.model.snapshot.load_full();
        Ok(snapshot.as_ref().as_ref().ok_or("the app shows nothing yet")?.document.document_file.epoch)
    }

    fn open(&self, files: Vec<PathBuf>) -> Result<(), String> {
        let (before, asked) = (self.epoch()?, Instant::now());
        self.app.app().open_files(files.into_iter().map(FileHandle::local).collect());
        while self.epoch()? == before {
            if asked.elapsed() > OPENING { return Err("the file did not open".into()); }
            std::thread::sleep(Duration::from_millis(5));
        }
        Ok(())
    }

    fn act(&self, action: UiAction) -> Result<(), String> { self.app.app().dispatch(action) }

    fn press(&self, action: UiAction) -> Result<(), String> {
        let snapshot = self.app.app().shared.model.snapshot.load_full();
        let controls = &snapshot.as_ref().as_ref().ok_or("the app shows nothing yet")?.controls;
        let offered = ControlSurface::ALL.into_iter().find_map(|surface| controls.wrap_action(surface, action.clone()));
        self.act(offered.ok_or_else(|| format!("no control on screen offers {action:?}"))?)
    }

    fn state(&self) -> Result<Value, String> {
        let query = self.app.wait_compiled(PATIENCE)?;
        let snapshot = self.app.app().shared.model.snapshot.load_full();
        let shown = snapshot.as_ref().as_ref().ok_or("the app shows nothing yet")?;
        Ok(json!({
            "camera": query.camera_json,
            "canvas": query.active_canvas,
            "work_area": query.work_area_logical,
            "brush": {"preset": query.active_brush_preset, "diameter": query.active_brush_diameter, "tool": query.brush_tool},
            "layers": shown.document.layers,
            "layer_tools": shown.document.layer_tools,
            "properties": shown.document.layer_properties,
            "tool_settings": shown.brush.tool_settings,
            "new_drawing": shown.document.new_drawing,
            "layout": shown.layout.workspace.layout,
        }))
    }

    fn tree(&self) -> Value {
        let Some(tree) = self.app.accessibility().latest_tree() else { return json!([]) };
        tree.nodes.iter().filter_map(|(id, node)| {
            let bounds = node.bounds()?;
            Some(json!({"id": id.0, "role": format!("{:?}", node.role()), "label": node.label(), "value": node.value(),
                "rect": [bounds.x0, bounds.y0, bounds.width(), bounds.height()]}))
        }).collect()
    }

    fn play(&self, Play { mut cues, until_s, frames, fps, crop, first, hold }: Play) -> Result<Value, String> {
        let clock = self.app.clock();
        let (period, started) = (clock.period_ns(), Instant::now());
        let every = (1e9 / period as f64 / f64::from(fps)).round().max(1.) as u64;
        if let Some(directory) = &frames { fs::create_dir_all(directory).map_err(|error| error.to_string())?; }
        cues.sort_by(|a, b| a.at.total_cmp(&b.at));
        self.app.wait_compiled(PATIENCE)?;
        let (start, last) = (clock.now_ns(), (until_s * 1e9 / period as f64).round() as u64);
        let (mut cues, mut count) = (cues.into_iter().peekable(), 0);
        for frame in 0..last.max(1) {
            let at = frame * period;
            while let Some(cue) = cues.next_if(|cue| cue.at * 1e9 <= at as f64) {
                if !hold { self.reach(start + (cue.at * 1e9) as u64); }
                self.input(cue.input)?;
            }
            if hold { self.app.wait_compiled(PATIENCE)?; } else { self.reach(start + at); }
            if let Some(directory) = frames.as_ref().filter(|_| frame.is_multiple_of(every)) {
                save(self.app.canvas(), &self.pictures, directory.join(format!("{:05}.png", first + count)), crop)?;
                count += 1;
            }
        }
        for cue in cues { self.input(cue.input)?; }
        self.app.wait_compiled(PATIENCE)?;
        self.pictures.finish()?;
        Ok(json!({"frames": count, "seconds": started.elapsed().as_secs_f64()}))
    }

    fn reach(&self, time_ns: u64) {
        self.app.advance_ns(time_ns.saturating_sub(self.app.clock().now_ns()));
        self.app.sync_shell();
        while self.app.controller().settle().is_some_and(|deadline| deadline <= time_ns) { self.app.controller().wake_wakers(); }
    }

    fn input(&self, input: Input) -> Result<(), String> {
        let event = match input {
            Input::Act(action) => return self.act(action),
            Input::Press(action) => return self.press(action),
            Input::Pen { phase, at, pressure, tilt } => HeadlessEvent::Pen {
                phase: match phase { Phase::Hover => PenPhase::Hover, Phase::Down => PenPhase::Down, Phase::Move => PenPhase::Move, Phase::Up => PenPhase::Up },
                position_logical: at, pressure, tilt_radians: tilt, twist_radians: 0., distance: 0., tool: PenTool::Pen,
            },
            Input::PenLeave {} => HeadlessEvent::PenLeave,
            Input::Touch { phase, at, slot } => HeadlessEvent::Touch {
                slot, position_logical: at,
                phase: match phase { Phase::Down => InputPhase::Down, Phase::Up => InputPhase::Up, Phase::Move | Phase::Hover => InputPhase::Move },
            },
            Input::Mouse { at, down } => {
                self.app.pointer_move(at);
                let Some(pressed) = down else { return Ok(()) };
                HeadlessEvent::PointerButton { button: MouseButton::Primary, pressed }
            }
            Input::MouseLeave {} => HeadlessEvent::PointerLeave,
            Input::Files { phase, at, files } => {
                let phase = match phase { Phase::Down => DropPhase::Enter, Phase::Hover | Phase::Move => DropPhase::Move, Phase::Up => DropPhase::Drop };
                let files = files.into_iter().map(FileHandle::local).collect();
                HeadlessEvent::Drop(DragSession::new(DataKinds::FILES).input(phase, at, Some(files), self.app.clock().now_ns()))
            }
            Input::Key { keysym, text, modifiers } => {
                let held = |name: &str| modifiers.iter().any(|modifier| modifier == name);
                HeadlessEvent::Key { key: KeyEvent { keysym, utf8: text, modifiers: KeyModifiers { ctrl: held("ctrl"), shift: held("shift"), alt: held("alt"), logo: held("logo") } } }
            }
        };
        self.app.inject(event);
        Ok(())
    }

    fn play_live(&self, Play { mut cues, until_s, frames, fps, crop, first, hold }: Play) -> Result<Value, String> {
        if hold { return Err("a live film can't hold a frame".into()); }
        if let Some(directory) = &frames { fs::create_dir_all(directory).map_err(|error| error.to_string())?; }
        cues.sort_by(|a, b| a.at.total_cmp(&b.at));
        self.app.wait_compiled(PATIENCE)?;
        let started = Instant::now();
        let reach = |seconds: f64| {
            std::thread::sleep(Duration::from_secs_f64(seconds).saturating_sub(started.elapsed()));
            started.elapsed().as_secs_f64() - seconds
        };
        let canvas = self.app.canvas().clone();
        let record = || {
            let (pictures, mut late, mut presents) = (PngFrames::default(), 0_f64, Vec::new());
            for frame in 0..(until_s * f64::from(fps)).round() as usize {
                late = late.max(reach(frame as f64 / f64::from(fps)));
                presents.push(canvas.presents());
                if let Some(directory) = &frames { save(&canvas, &pictures, directory.join(format!("{:05}.png", first + frame)), crop)?; }
            }
            pictures.finish()?;
            Ok::<_, String>((late, presents))
        };
        let (late, presents) = std::thread::scope(|scope| {
            let recorder = scope.spawn(record);
            for cue in cues {
                reach(cue.at);
                self.input(cue.input)?;
            }
            recorder.join().map_err(|_| "the recorder stopped")?
        })?;
        let seconds = started.elapsed().as_secs_f64();
        self.app.wait_compiled(PATIENCE)?;
        Ok(json!({"frames": presents.len(), "seconds": seconds, "late_s": late, "presents": presents}))
    }
}

fn save(canvas: &HeadlessCanvasHandle, pictures: &PngFrames, file: PathBuf, crop: Option<[u32; 4]>) -> Result<(), String> {
    let frame = canvas.last_frame().ok_or("the canvas has no frame yet")?;
    let ([width, height], hdr) = (frame.extent, frame.format() == wgpu::TextureFormat::Rgba16Float);
    let (pixels, channels) = if hdr { (frame.readback(), Channels::RgbaHalf) } else { (frame.readback_bgra8(), Channels::Bgra) };
    let file = if hdr { file.with_extension("npy") } else { file };
    pictures.push(file, Picture { stride: pixels.len() / height.max(1) as usize, pixels, channels, crop: crop.unwrap_or([0, 0, width, height]) })
}

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdout, Command, Stdio};

struct Film { child: Child, replies: BufReader<ChildStdout> }

impl Film {
    fn launch() -> Self { Self::launch_with(&[]) }

    fn launch_with(options: &[&str]) -> Self { Self::launch_sized(["480", "360"], options) }

    fn launch_sized(size: [&str; 2], options: &[&str]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_capy-film")).args(size).arg("1").args(options)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let replies = BufReader::new(child.stdout.take().unwrap());
        let mut film = Self { child, replies };
        assert_eq!(film.reply(), json!({"ready": true}));
        film
    }

    fn reply(&mut self) -> Value {
        let mut line = String::new();
        self.replies.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }

    fn ask(&mut self, request: Value) -> Value {
        writeln!(self.child.stdin.as_mut().unwrap(), "{request}").unwrap();
        self.reply()
    }

    fn half_second_stroke(&mut self, directory: &Path) -> Value {
        assert_eq!(self.ask(json!({"do": "canvas", "width": 400, "height": 300})), json!({"ok": true}));
        let work_area = self.ask(json!({"do": "state"}))["work_area"].clone();
        let [left, top, width, height] = [0, 1, 2, 3].map(|side| work_area[side].as_f64().unwrap());
        let at = |share: f64| [left + width * (0.3 + 0.4 * share), top + height * 0.5];
        let cues: Vec<_> = (0..=30).map(|step| {
            let phase = match step { 0 => "down", 30 => "up", _ => "move" };
            json!({"at": f64::from(step) / 60.0, "pen": {"phase": phase, "at": at(f64::from(step) / 30.0), "pressure": 0.8, "tilt": [0.0, 0.0]}})
        }).collect();
        self.ask(json!({"do": "play", "cues": cues, "until_s": 1.0, "fps": 30, "frames": directory}))
    }

    fn close_brushes(&mut self) {
        let controls = self.ask(json!({"do": "tree"}));
        let close = controls.as_array().unwrap().iter().filter(|control| control["label"] == "Close")
            .map(|control| [0, 1, 2, 3].map(|side| control["rect"][side].as_f64().unwrap()))
            .max_by(|a, b| a[1].total_cmp(&b[1])).unwrap();
        let at = [close[0] + close[2] / 2.0, close[1] + close[3] / 2.0];
        let cues: Vec<_> = [(0.0, "down"), (0.1, "up")].map(|(time, phase)| json!({"at": time, "touch": {"phase": phase, "at": at, "slot": 0}})).into();
        self.ask(json!({"do": "play", "cues": cues, "until_s": 1.0, "fps": 30}));
    }

    fn brightest(&mut self, label: &str, shot: &Path) -> f32 {
        let controls = self.ask(json!({"do": "tree"}));
        let rect = &controls.as_array().unwrap().iter().find(|control| control["label"] == label).unwrap()["rect"];
        let crop = [0, 1, 2, 3].map(|side| rect[side].as_f64().unwrap().round() as u32);
        assert_eq!(self.ask(json!({"do": "shot", "file": shot, "crop": crop})), json!({"ok": true}));
        let written = std::fs::read(shot).unwrap();
        std::fs::remove_file(shot).unwrap();
        written[128..].as_chunks::<6>().0.iter().flat_map(|texel| {
            let [red, green, blue] = [0, 2, 4].map(|byte| u16::from_le_bytes([texel[byte], texel[byte + 1]]));
            layer_core::color::hdr::decode_pixel([red, green, blue, 0x3c00]).unwrap().into_iter().take(3)
        }).fold(0., f32::max)
    }

    fn close(mut self) {
        drop(self.child.stdin.take());
        assert!(self.child.wait().unwrap().success());
    }
}

fn picture(path: &Path) -> Vec<u8> {
    let mut reader = png::Decoder::new(std::fs::File::open(path).unwrap()).read_info().unwrap();
    let mut pixels = vec![0; reader.output_buffer_size()];
    reader.next_frame(&mut pixels).unwrap();
    pixels
}

#[test]
fn a_filmed_pen_stroke_paints_the_canvas_frame_by_frame() {
    let directory = std::env::temp_dir().join(format!("capy-film-{}", std::process::id()));
    let mut film = Film::launch();
    let filmed = film.half_second_stroke(&directory);
    assert_eq!(filmed["frames"], 30, "{filmed}");
    let refused = film.ask(json!({"do": "act", "action": {"type": "set_zoom"}}));
    assert!(refused["error"].is_string(), "{refused}");
    film.close();
    let frames = [0, 10, 29].map(|frame| picture(&directory.join(format!("{frame:05}.png"))));
    let changed = |a: usize, b: usize| frames[a].iter().zip(&frames[b]).filter(|(x, y)| x.abs_diff(**y) > 24).count();
    std::fs::remove_dir_all(&directory).unwrap();
    assert!(changed(0, 1) > 200 && changed(0, 2) > changed(0, 1) * 3 / 2, "{} then {}", changed(0, 1), changed(0, 2));
}

#[test]
fn a_live_film_takes_as_long_as_it_shows_and_counts_what_the_canvas_presented() {
    let directory = std::env::temp_dir().join(format!("capy-film-live-{}", std::process::id()));
    let mut film = Film::launch_with(&["--live"]);
    let filmed = film.half_second_stroke(&directory);
    film.close();
    let frames = [0, 29].map(|frame| picture(&directory.join(format!("{frame:05}.png"))));
    std::fs::remove_dir_all(&directory).unwrap();
    let presents: Vec<_> = filmed["presents"].as_array().unwrap().iter().map(|count| count.as_u64().unwrap()).collect();
    assert_eq!(presents.len(), 30, "{filmed}");
    assert!((0.96..3.0).contains(&filmed["seconds"].as_f64().unwrap()), "{filmed}");
    assert!(presents[14] > presents[0] + 5, "{filmed}");
    assert!(frames[0].iter().zip(&frames[1]).filter(|(x, y)| x.abs_diff(**y) > 24).count() > 200);
}

#[test]
fn an_opened_file_is_the_active_drawing_before_the_next_request_runs() {
    let file = std::env::temp_dir().join(format!("capy-film-open-{}.png", std::process::id()));
    let [width, height] = [1200_u32, 900];
    let mut encoder = png::Encoder::new(std::fs::File::create(&file).unwrap(), width, height);
    encoder.set_color(png::ColorType::Rgb);
    let pixels: Vec<u8> = (0..width * height * 3).map(|byte| (byte.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
    encoder.write_header().unwrap().write_image_data(&pixels).unwrap();
    let mut film = Film::launch();
    for _ in 0..6 {
        assert_eq!(film.ask(json!({"do": "open", "files": [file]})), json!({"ok": true}));
        assert_eq!(film.ask(json!({"do": "act", "action": {"type": "select_brush", "id": 5}})), json!({"ok": true}));
        assert_eq!(film.ask(json!({"do": "act", "action": {"type": "effect", "action": {"op": "insert", "effect": "kaleidoscope"}}})), json!({"ok": true}));
        film.ask(json!({"do": "play", "cues": [], "until_s": 0.3, "fps": 30}));
        let state = film.ask(json!({"do": "state"}));
        assert_eq!(state["canvas"], json!([width, height]));
        assert_eq!(state["brush"]["preset"], 5);
        assert_eq!(state["layers"].as_array().unwrap().len(), 2, "{}", state["layers"]);
    }
    film.close();
    std::fs::remove_file(&file).unwrap();
}

#[test]
fn a_brush_file_dropped_on_the_canvas_paints_with_its_own_tip() {
    let folder = std::env::temp_dir().join(format!("capy-film-brushes-{}", std::process::id()));
    let pack = concat!(env!("CARGO_MANIFEST_DIR"), "/../layer-host/tests/compat/1.2.0-beta/version-2.capybrushes");
    let mut film = Film::launch_with(&["--storage", folder.join("storage").to_str().unwrap()]);
    let imported = 0x0100_0000;
    let asked = std::time::Instant::now();
    let until = |film: &mut Film, done: &mut dyn FnMut(&mut Film) -> bool| while !done(film) {
        assert!(asked.elapsed().as_secs() < 30, "the imported brush never painted: {}", film.ask(json!({"do": "tree"})));
        film.ask(json!({"do": "play", "cues": [], "until_s": 0.1, "fps": 30}));
    };
    let carried = [(0.0, "down"), (0.1, "move"), (0.2, "up")].map(|(time, phase)| json!({"at": time, "files": {"phase": phase, "at": [600.0, 400.0], "files": [pack]}}));
    film.ask(json!({"do": "play", "cues": carried, "until_s": 0.3, "fps": 30}));
    until(&mut film, &mut |film| {
        film.ask(json!({"do": "act", "action": {"type": "select_brush", "id": imported}}));
        film.ask(json!({"do": "state"}))["brush"]["preset"] == imported
    });
    film.close_brushes();
    film.ask(json!({"do": "act", "action": {"type": "set_brush_size", "value": 60.0}}));
    until(&mut film, &mut |film| {
        film.half_second_stroke(&folder.join("frames"));
        let [blank, painted] = [0, 29].map(|frame| picture(&folder.join(format!("frames/{frame:05}.png"))));
        blank.chunks(4).zip(painted.chunks(4)).filter(|(before, after)| before != after).count() > 1000
    });
    film.close();
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_moving_filter_is_filmed_while_it_animates() {
    let directory = std::env::temp_dir().join(format!("capy-film-moving-{}", std::process::id()));
    let mut film = Film::launch();
    assert_eq!(film.ask(json!({"do": "canvas", "width": 400, "height": 300})), json!({"ok": true}));
    assert_eq!(film.ask(json!({"do": "act", "action": {"type": "effect", "action": {"op": "insert", "effect": "vhs"}}})), json!({"ok": true}));
    let filmed = film.ask(json!({"do": "play", "cues": [], "until_s": 0.5, "fps": 30, "frames": directory}));
    assert_eq!(filmed["frames"], 15, "{filmed}");
    film.close();
    let frames = [2, 12].map(|frame| picture(&directory.join(format!("{frame:05}.png"))));
    std::fs::remove_dir_all(&directory).unwrap();
    assert!(frames[0] != frames[1], "the tape noise stood still");
}

fn hdr_drawing(drawing: &Path) {
    let file = std::fs::File::create(drawing).unwrap();
    layer_color::photo::write_hdr_png_rows(file, [400, 300], layer_core::color::RgbSpace::Srgb, &Default::default(), false,
        |_, row| { row.fill([4., 1., 0.25, 1.]); Ok(()) }).unwrap();
}

#[test]
fn the_color_wheel_shines_brighter_than_white_except_in_the_sdr_preview() {
    let stem = std::env::temp_dir().join(format!("capy-film-wheel-{}", std::process::id()));
    let (drawing, shot) = (stem.with_extension("source.png"), stem.with_extension("npy"));
    hdr_drawing(&drawing);
    let mut film = Film::launch_sized(["1280", "1000"], &["--hdr"]);
    assert_eq!(film.ask(json!({"do": "open", "files": [drawing]})), json!({"ok": true}));
    for action in [
        json!({"type": "customize", "action": {"type": "set_panel_visible", "panel": "color", "visible": true}}),
        json!({"type": "color", "action": {"op": "hdr_intensity", "stops": 2.0}}),
    ] {
        assert_eq!(film.ask(json!({"do": "act", "action": action})), json!({"ok": true}));
    }
    for (view, expected) in [("HDR", true), ("the SDR preview", false), ("HDR again", true)] {
        let asked = std::time::Instant::now();
        while (film.brightest("Color wheel", &shot) > 1.5) != expected {
            assert!(asked.elapsed().as_secs() < 30, "the wheel's brightest light is {} in {view}", film.brightest("Color wheel", &shot));
            film.ask(json!({"do": "play", "cues": [], "until_s": 0.2, "fps": 30}));
        }
        if !expected { assert!(film.brightest("Color wheel", &shot) <= 1.001); }
        assert_eq!(film.ask(json!({"do": "act", "action": {"type": "invoke", "command": "preview_sdr"}})), json!({"ok": true}));
    }
    film.close();
    std::fs::remove_file(&drawing).unwrap();
}

#[test]
fn an_hdr_film_keeps_light_brighter_than_white() {
    let stem = std::env::temp_dir().join(format!("capy-film-hdr-{}", std::process::id()));
    let (drawing, shot) = (stem.with_extension("source.png"), stem.with_extension("npy"));
    hdr_drawing(&drawing);
    let mut film = Film::launch_with(&["--hdr"]);
    assert_eq!(film.ask(json!({"do": "open", "files": [drawing]})), json!({"ok": true}));
    assert_eq!(film.ask(json!({"do": "shot", "file": shot, "crop": [240, 180, 1, 1]})), json!({"ok": true}));
    film.close();
    let written = std::fs::read(&shot).unwrap();
    for file in [&drawing, &shot] { std::fs::remove_file(file).unwrap(); }
    let half = |channel: usize| u16::from_le_bytes([written[128 + channel * 2], written[129 + channel * 2]]);
    let shown = layer_core::color::hdr::decode_pixel([half(0), half(1), half(2), 0x3c00]).unwrap();
    for (code, light) in shown.into_iter().zip([4_f32, 1., 0.25]) {
        assert!((code - (1.055 * light.powf(1. / 2.4) - 0.055)).abs() < 0.02, "{shown:?}");
    }
}

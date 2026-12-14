use super::*;
use blend_study::write_rgba;
use layer_core::{BrushSnapshot, EffectValue, TextureSource};
use layer_render_wgpu::{SdrSurfaceColor, ViewportPresenter};
use serde::Deserialize;
use serde_json::{Map, Value};

const START: Duration = Duration::from_secs(1);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scene {
    canvas: Sheet,
    #[serde(default = "sixty")]
    frames_per_second: u32,
    capture_fps: Option<u32>,
    #[serde(default)]
    until_s: f64,
    #[serde(default)]
    snapshots_s: Vec<f64>,
    strokes: Vec<SceneStroke>,
}

fn sixty() -> u32 { 60 }

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sheet {
    width_px: u32,
    height_px: u32,
    paper_seed: Option<u32>,
    paper: Option<String>,
    paper_color_srgb: Option<[f32; 3]>,
    paper_relief: Option<f32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SceneStroke {
    start_s: f64,
    brush: SceneBrush,
    color_linear: [f32; 3],
    samples: Vec<[f64; 6]>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SceneBrush {
    preset: String,
    diameter_px: f32,
    #[serde(default)]
    overrides: Map<String, Value>,
}

struct Contact {
    at: Duration,
    stroke: usize,
    sample: [f64; 6],
    phase: PenPhase,
}

pub fn run(path: &Path, directory: &Path) -> Result<(), Box<dyn Error>> {
    let scene: Scene = serde_json::from_str(&fs::read_to_string(path)?)?;
    let name = path.file_stem().and_then(|stem| stem.to_str()).ok_or("the scene file needs a name")?;
    let brushes = scene.strokes.iter().enumerate().map(|(index, stroke)| brush(index, stroke)).collect::<Result<Vec<_>, _>>()?;
    let contacts = contacts(&scene.strokes)?;
    let fps = scene.frames_per_second;
    let period = Duration::from_secs(1).checked_div(fps).filter(|period| !period.is_zero()).ok_or("frames_per_second must be 1 to 1e9")?;
    let every = scene.capture_fps.map(|capture| match capture {
        0 => Err("capture_fps must be above 0".to_string()),
        capture if fps.is_multiple_of(capture) => Ok(fps / capture),
        capture => Err(format!("capture_fps {capture} must divide frames_per_second {fps}")),
    }).transpose()?;
    let mut snapshots = scene.snapshots_s.iter().map(|&seconds| Ok((seconds, Duration::try_from_secs_f64(seconds)?)))
        .collect::<Result<Vec<_>, Box<dyn Error>>>()?;
    snapshots.sort_by_key(|&(_, at)| at);
    let end = [Duration::try_from_secs_f64(scene.until_s)?, contacts.last().map_or(Duration::ZERO, |contact| contact.at)]
        .into_iter().chain(snapshots.last().map(|&(_, at)| at)).max().unwrap_or_default();

    let extent = [scene.canvas.width_px, scene.canvas.height_px];
    let mut prepared = Ok(());
    let mut canvas = Canvas::prepared(extent, [1.0; 4], |document| prepared = paper(document, &scene.canvas))?;
    prepared?;
    canvas.engine.set_display_period(Some(period.as_nanos() as u64));
    canvas.engine.set_tool(StrokeTool::Brush);
    canvas.settled_rgba()?;
    let mut presenter = ViewportPresenter::for_surface(canvas.engine.backend(), wgpu::TextureFormat::Rgba8Unorm, SdrSurfaceColor::Srgb)
        .map_err(|error| error.to_string())?;
    shown(&mut canvas, &mut presenter)?;
    let frames = directory.join("frames");
    fs::create_dir_all(if every.is_some() { &frames } else { directory })?;

    let clock = Instant::now();
    let (mut next, mut written, mut pending) = (0, 0, snapshots.into_iter().peekable());
    for frame in 0.. {
        let at = period * frame;
        while let Some(contact) = contacts.get(next).filter(|contact| contact.at <= at) {
            if contact.phase == PenPhase::Down && canvas.engine.has_pending_input() {
                canvas.clock_ns = Some((START + contacts[next - 1].at).as_nanos() as u64);
                canvas.drain_submitted()?;
            }
            touch(&mut canvas, contact, &brushes[contact.stroke], (START + contact.at).as_nanos() as u64)?;
            next += 1;
        }
        canvas.clock_ns = Some((START + at).as_nanos() as u64);
        canvas.draw()?;
        canvas.drain_submitted()?;
        if every.is_some_and(|every| frame.is_multiple_of(every)) {
            write_rgba(&frames.join(format!("{written:05}.png")), extent[0], extent[1], &presented(&mut canvas, &mut presenter, extent)?)?;
            written += 1;
        }
        while let Some((seconds, _)) = pending.next_if(|&(_, due)| due <= at) {
            let file = directory.join(format!("{name}_t{seconds}.png"));
            write_rgba(&file, extent[0], extent[1], &paint(&mut canvas)?)?;
            println!("{}\tat {:.3} s", file.display(), at.as_secs_f64());
        }
        if at >= end { break; }
    }
    println!("{name}\t{:.1} s\t{written} frames\t{:.2} s of painting", clock.elapsed().as_secs_f64(), end.as_secs_f64());
    Ok(())
}

fn paper(document: &mut Document, sheet: &Sheet) -> Result<(), String> {
    if let Some(id) = &sheet.paper {
        let paper = layer_core::paper::built_in_paper(id).ok_or_else(|| format!("unknown built-in paper {id:?}"))?;
        document.set_paper_texture(paper.texture.clone());
    }
    if let Some([r, g, b]) = sheet.paper_color_srgb {
        let tint = layer_core::color::RgbColor::new(RgbSpace::Srgb, [r, g, b, 1.0]).map_err(|error| format!("paper_color_srgb: {error:?}"))?;
        document.set_paper_color(tint);
    }
    if let Some(relief) = sheet.paper_relief { document.set_paper_relief(relief); }
    let Some(seed) = sheet.paper_seed else { return Ok(()) };
    let mut texture = document.paper(None).texture;
    let TextureSource::Program(instance) = &mut texture else { return Err("paper_seed needs a generated paper".into()) };
    let index = instance.program.parameters.iter().position(|parameter| parameter.key.as_ref() == "seed").ok_or("this paper has no seed")?;
    instance.values[index] = EffectValue::Number(seed as f32);
    document.set_paper_texture(Some(texture));
    Ok(())
}

fn brush(index: usize, stroke: &SceneStroke) -> Result<BrushSnapshot, String> {
    let preset = Preset::ALL.into_iter().find(|preset| format!("{preset:?}") == stroke.brush.preset)
        .ok_or_else(|| format!("stroke {index}: unknown brush preset {:?}", stroke.brush.preset))?;
    let [r, g, b] = stroke.color_linear;
    let mut brush = BrushSnapshot { diameter: stroke.brush.diameter_px, color_rgba_linear: [r, g, b, 1.0], ..default_brush(preset) };
    brush.stabilization = BrushStabilization { strength: 0.0, pressure_smoothing: 0.0, ..brush.stabilization };
    let mut tree = serde_json::to_value(&brush).map_err(|error| error.to_string())?;
    for (key, value) in &stroke.brush.overrides {
        let pointer = setting(&tree, key).map_err(|problem| format!("stroke {index}: {key:?}: {problem}"))?;
        *tree.pointer_mut(&pointer).unwrap() = value.clone();
    }
    let brush: BrushSnapshot = serde_json::from_value(tree).map_err(|error| format!("stroke {index}: {error}"))?;
    brush.validate().map_err(|error| format!("stroke {index}: {error:?}"))?;
    Ok(brush)
}

fn setting(tree: &Value, key: &str) -> Result<String, String> {
    if key.contains('.') {
        let pointer = format!("/{}", key.replace('.', "/"));
        return tree.pointer(&pointer).map(|_| pointer).ok_or_else(|| "this preset has no such setting".into());
    }
    let mut level = vec![(String::new(), tree)];
    while !level.is_empty() {
        let found: Vec<_> = level.iter().filter(|(_, node)| node.get(key).is_some()).map(|(path, _)| format!("{path}/{key}")).collect();
        match found.as_slice() {
            [pointer] => return Ok(pointer.clone()),
            [] => {}
            _ => return Err(format!("it names {}; write the full path", found.join(", "))),
        }
        level = level.into_iter().flat_map(|(path, node)| node.as_object().into_iter().flatten()
            .map(move |(field, child)| (format!("{path}/{field}"), child))).collect();
    }
    Err("this preset has no such setting".into())
}

fn contacts(strokes: &[SceneStroke]) -> Result<Vec<Contact>, String> {
    let mut contacts: Vec<Contact> = Vec::new();
    for (index, stroke) in strokes.iter().enumerate() {
        let count = stroke.samples.len();
        if count < 2 { return Err(format!("stroke {index} needs at least two samples")); }
        for (position, &sample) in stroke.samples.iter().enumerate() {
            let at = Duration::try_from_secs_f64(stroke.start_s + sample[0])
                .map_err(|_| format!("stroke {index} sample {position} has no valid time"))?;
            if contacts.last().is_some_and(|last| at < last.at) {
                return Err(format!("stroke {index} sample {position} comes before the sample ahead of it; one pen plays the strokes in order"));
            }
            contacts.push(Contact { at, stroke: index, sample, phase: phase(position, count) });
        }
    }
    Ok(contacts)
}

fn touch(canvas: &mut Canvas, contact: &Contact, brush: &BrushSnapshot, timestamp_ns: u64) -> Result<(), String> {
    if contact.phase == PenPhase::Down {
        canvas.engine.set_brush(brush.clone()).map_err(|error| format!("{error:?}"))?;
    }
    let [_, x, y, pressure, altitude, azimuth] = contact.sample;
    let event = canvas.next_event(Sample { x: x as f32, y: y as f32, pressure: pressure as f32 }, contact.phase);
    canvas.submit(&[PenEvent { timestamp_ns, tilt_radians: tilt(altitude, azimuth), ..event }])
}

fn tilt(altitude_deg: f64, azimuth_deg: f64) -> [f32; 2] {
    let (altitude, azimuth) = (altitude_deg.to_radians(), azimuth_deg.to_radians());
    [azimuth.cos(), azimuth.sin()].map(|axis| (altitude.cos() * axis).atan2(altitude.sin()) as f32)
}

fn shown(canvas: &mut Canvas, presenter: &mut ViewportPresenter) -> Result<(), String> {
    let deadline = Instant::now() + Duration::from_secs(30);
    canvas.clock_ns = Some(START.as_nanos() as u64);
    while pollster::block_on(presenter.capture_document_async(canvas.engine.backend_mut(), 1)).map_err(|error| error.to_string())?.is_none() {
        if Instant::now() > deadline { return Err("the canvas never showed".into()); }
        canvas.draw()?;
        canvas.wait_idle()?;
    }
    Ok(())
}

fn presented(canvas: &mut Canvas, presenter: &mut ViewportPresenter, [width, height]: [u32; 2]) -> Result<Vec<u8>, String> {
    canvas.wait_idle()?;
    let view = ViewState { width_px: width, height_px: height, document_to_surface: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] };
    let image = pollster::block_on(presenter.readback_rgba8(canvas.engine.backend(), view, [0.0, 0.0, 0.0, 1.0])).map_err(|error| error.to_string())?;
    Ok(image.bytes.chunks(image.stride as usize).flat_map(|row| &row[..width as usize * 4]).copied().collect())
}

fn paint(canvas: &mut Canvas) -> Result<Vec<u8>, String> {
    canvas.wait_idle()?;
    canvas.engine.backend_mut().readback_srgb_rgba8().map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgba(path: &Path) -> Vec<u8> {
        let mut reader = png::Decoder::new(File::open(path).unwrap()).read_info().unwrap();
        let mut pixels = vec![0; reader.output_buffer_size()];
        reader.next_frame(&mut pixels).unwrap();
        pixels
    }

    fn replayed(name: &str, scene: Value, files: &[&str]) -> Vec<Vec<u8>> {
        let directory = std::env::temp_dir().join(format!("capy-replay-{name}-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let path = directory.join(format!("{name}.json"));
        fs::write(&path, scene.to_string()).unwrap();
        run(&path, &directory).unwrap();
        let images = files.iter().map(|file| rgba(&directory.join(file))).collect();
        fs::remove_dir_all(&directory).unwrap();
        images
    }

    fn stroke(start_s: f64, y: f64, color: [f32; 3], seconds: f64) -> Value {
        let count = (seconds * 240.0) as i32;
        let samples: Vec<_> = (0..=count).map(|i| { let t = f64::from(i) / 240.0; [t, 64.0 + 128.0 * t / seconds, y, 0.8, 60.0, 0.0] }).collect();
        serde_json::json!({"start_s": start_s, "brush": {"preset": "WatercolorWash", "diameter_px": 48.0}, "color_linear": color, "samples": samples})
    }

    fn rgb(pixels: &[u8], [x, y]: [usize; 2]) -> [i32; 3] {
        let at = (y * 256 + x) * 4;
        [0, 1, 2].map(|channel| i32::from(pixels[at + channel]))
    }

    #[test]
    fn a_replay_shows_the_paper_from_its_first_frame_and_snapshots_each_stroke() {
        let scene = serde_json::json!({"canvas": {"width_px": 256, "height_px": 256}, "capture_fps": 30, "snapshots_s": [0.3],
            "strokes": [stroke(0.0, 128.0, [0.05, 0.08, 0.25], 0.2)]});
        let [first, snapshot] = replayed("stroke", scene, &["frames/00000.png", "stroke_t0.3.png"]).try_into().unwrap();
        assert!(rgb(&first, [8, 8]).iter().sum::<i32>() > 600, "the first frame shows the paper, not a blank screen: {:?}", rgb(&first, [8, 8]));
        assert!(rgb(&snapshot, [8, 8]).iter().sum::<i32>() - rgb(&snapshot, [128, 128]).iter().sum::<i32>() > 90, "the snapshot holds the stroke painted before it");
    }

    #[test]
    fn strokes_within_one_frame_keep_their_own_brushes() {
        let scene = serde_json::json!({"canvas": {"width_px": 256, "height_px": 256}, "snapshots_s": [0.3],
            "strokes": [stroke(0.101, 64.0, [0.6, 0.02, 0.02], 0.0084), stroke(0.1105, 192.0, [0.02, 0.02, 0.6], 0.0084)]});
        let [snapshot] = replayed("pair", scene, &["pair_t0.3.png"]).try_into().unwrap();
        let [red, blue] = [rgb(&snapshot, [96, 64]), rgb(&snapshot, [96, 192])];
        assert!(red[0] > red[2] + 20 && blue[2] > blue[0] + 20, "the first stroke stays red and the second blue: {red:?} {blue:?}");
    }
}

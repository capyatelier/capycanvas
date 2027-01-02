use super::*;
use blend_study::write_rgba;
use layer_core::{BrushSnapshot, EffectValue, TextureSource, WorkingState};
use layer_engine::recording::{self, Policy, Record};
use layer_render_wgpu::{SdrSurfaceColor, ViewportPresenter};
use png_frames::{Channels, Picture, PngFrames};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, VecDeque};

const START: Duration = Duration::from_secs(1);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Scene {
    canvas: Option<Sheet>,
    recording: Option<PathBuf>,
    lead_s: Option<f64>,
    #[serde(default = "sixty")]
    frames_per_second: u32,
    capture_fps: Option<u32>,
    #[serde(default)]
    capture_from_s: f64,
    #[serde(default)]
    until_s: f64,
    #[serde(default)]
    snapshots_s: Vec<f64>,
    #[serde(default)]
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

struct Cue {
    at: Duration,
    input: Input,
}

enum Input {
    Sample { stroke: usize, sample: [f64; 6], phase: PenPhase },
    Recorded { event: PenEvent, transform: ViewTransform, contact: usize, begins: bool, ink: Option<layer_core::StrokeInk>, timed: Option<(std::sync::Arc<[layer_core::TimedInkChange]>, u32)> },
}

impl Cue {
    fn begins(&self) -> bool {
        match self.input {
            Input::Sample { phase, .. } => phase == PenPhase::Down,
            Input::Recorded { begins, .. } => begins,
        }
    }
}

struct Played {
    policy: Policy,
    settings: recording::Contact,
    start: Duration,
    end: Duration,
    bounds: [f32; 4],
}

struct Recorded {
    document: Document,
    transform: ViewTransform,
    cues: Vec<Cue>,
    contacts: Vec<Played>,
}

pub fn run(path: &Path, directory: &Path) -> Result<(), Box<dyn Error>> {
    let scene: Scene = serde_json::from_str(&fs::read_to_string(path)?)?;
    let name = path.file_stem().and_then(|stem| stem.to_str()).ok_or("the scene file needs a name")?;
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

    let (mut canvas, brushes, cues, contacts) = match (&scene.recording, &scene.canvas) {
        (Some(file), None) if scene.strokes.is_empty() => {
            let lead = Duration::try_from_secs_f64(scene.lead_s.unwrap_or_default())?;
            let Recorded { mut document, transform, cues, contacts } = recorded(&path.parent().unwrap_or(Path::new("")).join(file), lead)?;
            let first = &contacts[0];
            document.working = first.settings.working(&document.artwork, document.working.clone())
                .map_err(|layer| format!("the starting picture has no layer {layer}"))?;
            let [width_px, height_px] = document.composition().size;
            let view = ViewState { width_px, height_px, document_to_surface: first.policy.transform };
            (Canvas::opened(document, view, transform)?, Vec::new(), cues, contacts)
        }
        (None, Some(sheet)) if scene.lead_s.is_none() => {
            let brushes = scene.strokes.iter().enumerate().map(|(index, stroke)| brush(index, stroke)).collect::<Result<Vec<_>, _>>()?;
            let cues = cues(&scene.strokes)?;
            let mut prepared = Ok(());
            let mut canvas = Canvas::prepared([sheet.width_px, sheet.height_px], [1.0; 4], |document| prepared = paper(document, sheet))?;
            prepared?;
            canvas.engine.set_tool(StrokeTool::Brush);
            (canvas, brushes, cues, Vec::new())
        }
        _ => return Err("a scene paints either a canvas and its strokes or a recording, which may set lead_s".into()),
    };
    let end = [Duration::try_from_secs_f64(scene.until_s)?, cues.last().map_or(Duration::ZERO, |cue| cue.at)]
        .into_iter().chain(snapshots.last().map(|&(_, at)| at)).max().unwrap_or_default();

    let (extent, rolls) = (canvas.engine.document().composition().size, Duration::try_from_secs_f64(scene.capture_from_s)?);
    canvas.engine.set_display_period(Some(period.as_nanos() as u64));
    canvas.settled_rgba()?;
    let mut presenter = ViewportPresenter::for_surface(canvas.engine.backend(), wgpu::TextureFormat::Rgba8Unorm, SdrSurfaceColor::Srgb)
        .map_err(|error| error.to_string())?;
    shown(&mut canvas, &mut presenter)?;
    let frames = directory.join("frames");
    fs::create_dir_all(if every.is_some() { &frames } else { directory })?;

    let (clock, pictures) = (Instant::now(), PngFrames::default());
    let (mut next, mut written, mut pending) = (0, 0, snapshots.into_iter().peekable());
    for frame in 0.. {
        let at = period * frame;
        while let Some(cue) = cues.get(next).filter(|cue| cue.at <= at) {
            if cue.begins() && canvas.engine.has_pending_input() {
                canvas.clock_ns = Some((START + cues[next - 1].at).as_nanos() as u64);
                canvas.drain_submitted()?;
            }
            match cue.input {
                Input::Sample { stroke, sample, phase } => touch(&mut canvas, sample, phase, &brushes[stroke], (START + cue.at).as_nanos() as u64)?,
                Input::Recorded { event, transform, contact, begins, ink, ref timed } => replay(&mut canvas, &contacts[contact], event, transform, begins, ink, timed.as_ref())?,
            }
            next += 1;
        }
        canvas.clock_ns = Some((START + at).as_nanos() as u64);
        canvas.draw()?;
        canvas.drain_submitted()?;
        if every.is_some_and(|every| frame.is_multiple_of(every)) && (frame == 0 || at >= rolls) {
            pictures.push(frames.join(format!("{written:05}.png")), presented(&mut canvas, &mut presenter, extent)?)?;
            written += 1;
        }
        while let Some((seconds, _)) = pending.next_if(|&(_, due)| due <= at) {
            let file = directory.join(format!("{name}_t{seconds}.png"));
            write_rgba(&file, extent[0], extent[1], &paint(&mut canvas)?)?;
            println!("{}\tat {:.3} s", file.display(), at.as_secs_f64());
        }
        if at >= end { break; }
    }
    pictures.finish()?;
    if scene.recording.is_some() {
        fs::write(directory.join("recording.json"), serde_json::to_string_pretty(&summary(extent, &contacts))?)?;
    }
    println!("{name}\t{:.1} s\t{written} frames\t{:.2} s of painting", clock.elapsed().as_secs_f64(), end.as_secs_f64());
    Ok(())
}

fn recorded(path: &Path, lead: Duration) -> Result<Recorded, Box<dyn Error>> {
    let records = recording::read(File::open(path).map_err(|error| format!("{}: {error}", path.display()))?)?;
    let (mut package, mut begins, mut raw, mut inks, mut contact_timed) = (
        Vec::new(), VecDeque::new(), Vec::new(),
        HashMap::<(u64, u32), (Option<layer_core::StrokeInk>, u32)>::new(),
        HashMap::<u64, Vec<layer_core::TimedInkChange>>::new(),
    );
    let mut records = records.into_iter().peekable();
    while let Some(record) = records.next() {
        match record {
            Record::Picture(chunk) => package.extend_from_slice(&chunk),
            Record::Begin { id, timestamp_ns, policy } => {
                let Some(Record::Contact(settings)) = records.next_if(|record| matches!(record, Record::Contact(_))) else {
                    return Err("the recording has no contact settings; record it again with this version of the app".into());
                };
                begins.push_back((id, timestamp_ns, policy, serde_json::from_str::<recording::Contact>(&settings)?));
            }
            Record::Raw { delivery_ns, event, transform, .. } => raw.push((delivery_ns, event, transform)),
            Record::Ink { contact, ordinal, ink } => { inks.entry((contact, ordinal)).or_default().0 = Some(ink); }
            Record::InkTip { contact, ordinal, ink, tip } => { inks.entry((contact, ordinal)).or_default().0 = Some(layer_core::StrokeInk { tip, ..ink }); }
            Record::InkTips { contact, ordinal, ink, tip, linked } => { inks.entry((contact, ordinal)).or_default().0 = Some(layer_core::StrokeInk { tip, linked, ..ink }); }
            Record::TimedInk { contact, ordinal, silence_micros, entry } => {
                if let Some(entry) = entry { contact_timed.entry(contact).or_default().push(entry); }
                if silence_micros > 0 { let s = &mut inks.entry((contact, ordinal)).or_default().1; *s = (*s).max(silence_micros); }
            }
            Record::TimedInkTip { contact, ordinal, silence_micros, mut entry, tip } => {
                entry.ink.tip = tip;
                contact_timed.entry(contact).or_default().push(entry);
                if silence_micros > 0 { let s = &mut inks.entry((contact, ordinal)).or_default().1; *s = (*s).max(silence_micros); }
            }
            _ => {}
        }
    }
    let document = picture(package)?;
    let (mut contacts, mut ordinals): (Vec<Played>, Vec<(u64, u32)>) = (Vec::new(), Vec::new());
    let (mut open, mut fed, mut included) = (HashMap::new(), Vec::new(), HashMap::new());
    for (delivery_ns, event, transform) in raw {
        let real = !event.flags.contains(SampleFlags::PREDICTED);
        let mut begins_here = false;
        let contact = if event.flags.contains(SampleFlags::CORRECTION) {
            included.get(&(event.device_id, event.sequence)).copied()
        } else if event.phase == PenPhase::Down && real {
            open.remove(&event.device_id);
            let Some(found) = begins.iter().position(|&(_, timestamp_ns, ..)| timestamp_ns == event.timestamp_ns) else { continue };
            let (begin_id, _, policy, settings) = begins.drain(..=found).next_back().unwrap();
            if let Err(layer) = settings.working(&document.artwork, WorkingState::default()) {
                eprintln!("skipping stroke {}: the starting picture has no layer {layer}", settings.stroke);
                continue;
            }
            if settings.selection {
                eprintln!("stroke {} was painted inside a selection, which the recording doesn't keep; it replays unclipped", settings.stroke);
            }
            contacts.push(Played { policy, settings, start: Duration::ZERO, end: Duration::ZERO, bounds: [f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY] });
            ordinals.push((begin_id, 0));
            open.insert(event.device_id, contacts.len() - 1);
            begins_here = true;
            Some(contacts.len() - 1)
        } else if event.phase == PenPhase::Hover {
            None
        } else {
            let contact = open.get(&event.device_id).copied();
            if real && matches!(event.phase, PenPhase::Up | PenPhase::Cancel) { open.remove(&event.device_id); }
            contact
        };
        let Some(contact) = contact else { continue };
        let (ink, timed) = if real && !event.flags.contains(SampleFlags::CORRECTION) && event.is_finite() {
            if begins_here {
                let entries = contact_timed.remove(&ordinals[contact].0);
                let silence = inks.remove(&ordinals[contact]).map_or(0, |(_, s)| s);
                (None, (entries.is_some() || silence > 0).then(|| (entries.map(std::sync::Arc::from).unwrap_or_default(), silence)))
            } else if matches!(event.phase, PenPhase::Move | PenPhase::Up) {
                ordinals[contact].1 += 1;
                inks.remove(&ordinals[contact]).map_or((None, None), |(ink, s)| (ink, (s > 0).then(|| (std::sync::Arc::default(), s))))
            } else { (None, None) }
        } else { (None, None) };
        if !event.flags.contains(SampleFlags::CORRECTION) { included.insert((event.device_id, event.sequence), contact); }
        fed.push((delivery_ns, event, transform, contact, begins_here, ink, timed));
    }
    let &(first, _, transform, ..) = fed.first().ok_or("the recording has no strokes to replay")?;
    let offset = fed.iter().filter(|(_, event, ..)| !event.flags.contains(SampleFlags::PREDICTED))
        .map(|&(delivery_ns, event, ..)| i128::from(delivery_ns) - i128::from(event.timestamp_ns)).min().unwrap_or_default();
    let origin = (START + lead).as_nanos() as i128 - i128::from(first) + offset;
    let cues = fed.into_iter().map(|(delivery_ns, mut event, transform, contact, begins, ink, timed)| {
        let at = lead + Duration::from_nanos(delivery_ns.saturating_sub(first));
        let played = &mut contacts[contact];
        if begins { played.start = at; }
        played.end = at;
        if !event.flags.contains(SampleFlags::PREDICTED) {
            let point = transform.map(event.surface_position);
            let [left, top, right, bottom] = &mut played.bounds;
            (*left, *top, *right, *bottom) = (left.min(point.x), top.min(point.y), right.max(point.x), bottom.max(point.y));
        }
        event.timestamp_ns = (origin + i128::from(event.timestamp_ns)).max(0) as u64;
        Cue { at, input: Input::Recorded { event, transform, contact, begins, ink, timed } }
    }).collect();
    Ok(Recorded { document, transform, cues, contacts })
}

fn picture(package: Vec<u8>) -> Result<Document, String> {
    use layer_core::package::{ImmutableBacking, codec::{OpenOutcome, open}};
    if package.is_empty() { return Err("the recording has no starting picture".into()); }
    let backing = ImmutableBacking::new(std::sync::Arc::new(std::sync::Arc::<[u8]>::from(package)))?;
    match open(backing, Default::default(), &std::sync::atomic::AtomicBool::new(false))? {
        OpenOutcome::Candidate { artwork, memory, .. } => Ok(Document::from_artwork(artwork).map_err(|error| error.to_string())?.with_memory(memory)),
        OpenOutcome::Preserved { reason, .. } | OpenOutcome::RecoveredView { reason, .. } | OpenOutcome::Failure { reason, .. } =>
            Err(format!("the starting picture doesn't open: {reason}")),
    }
}

fn replay(canvas: &mut Canvas, played: &Played, event: PenEvent, transform: ViewTransform, begins: bool, ink: Option<layer_core::StrokeInk>, timed: Option<&(std::sync::Arc<[layer_core::TimedInkChange]>, u32)>) -> Result<(), String> {
    if begins { prepare(canvas, &played.settings)?; }
    let [width_px, height_px] = canvas.engine.document().composition().size;
    canvas.engine.set_view(ViewState { width_px, height_px, document_to_surface: played.policy.transform }, transform);
    canvas.submit(&[event])?;
    canvas.engine.capture_queued_contact(event);
    if let Some(ink) = ink { canvas.engine.queue_ink_change(event, ink); }
    if let Some((entries, silence)) = timed {
        canvas.engine.queue_timed_ink_replay(event, std::sync::Arc::clone(entries), *silence);
    }
    Ok(())
}

fn prepare(canvas: &mut Canvas, contact: &recording::Contact) -> Result<(), String> {
    let document = canvas.engine.document();
    let working = contact.working(&document.artwork, document.working.clone()).map_err(|layer| format!("the drawing lost layer {layer}"))?;
    if working != document.working {
        canvas.settle()?;
        canvas.engine.apply_edit(Edit::Working(working)).map_err(|error| error.to_string())?;
    }
    let next = canvas.engine.document().next_stroke_id().0;
    if next > contact.stroke {
        eprintln!("stroke {} replays as stroke {next}, so its brush randomness differs", contact.stroke);
    }
    for _ in next..contact.stroke { canvas.engine.allocate_stroke_id(); }
    let engine = &mut canvas.engine;
    engine.set_tool(contact.tool);
    let mut brush = contact.brush.clone();
    if let (Some((f, mf)), Some(s)) = (contact.second_flow, brush.second_brush.as_mut()) {
        (s.brush.flow, s.main_flow) = (f, mf);
    }
    engine.set_brush(brush).map_err(|error| format!("stroke {}: {error:?}", contact.stroke))?;
    engine.set_pressure_curve(contact.pressure.clone());
    engine.set_tilt_curve(contact.tilt.clone());
    engine.set_instant_feedback(contact.feedback).map_err(|error| format!("stroke {}: {error:?}", contact.stroke))?;
    engine.set_ruler_snapping(contact.ruler_snapping);
    engine.set_retouch(contact.retouch);
    if engine.clone_source() != contact.clone_source { engine.set_clone_source(contact.clone_source); }
    if let Some(color) = contact.paint_color { engine.set_paint_color(color); }
    Ok(())
}

fn summary(extent: [u32; 2], contacts: &[Played]) -> Value {
    let english = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    json!({
        "canvas": {"width_px": extent[0], "height_px": extent[1]},
        "contacts": contacts.iter().map(|played| {
            let radius = played.settings.brush.reference_diameter() / 2.;
            let [left, top, right, bottom] = played.bounds;
            let clip = |value: f32, limit: u32| value.clamp(0., limit as f32);
            json!({
                "start_s": played.start.as_secs_f64(),
                "end_s": played.end.as_secs_f64(),
                "tool": played.settings.tool,
                "brush": played.settings.preset.and_then(|preset| layer_ui::brush_label_localized(preset, &english)),
                "bounds_px": [clip(left - radius, extent[0]), clip(top - radius, extent[1]), clip(right + radius, extent[0]), clip(bottom + radius, extent[1])],
            })
        }).collect::<Vec<_>>(),
    })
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

fn cues(strokes: &[SceneStroke]) -> Result<Vec<Cue>, String> {
    let mut cues: Vec<Cue> = Vec::new();
    for (index, stroke) in strokes.iter().enumerate() {
        let count = stroke.samples.len();
        if count < 2 { return Err(format!("stroke {index} needs at least two samples")); }
        for (position, &sample) in stroke.samples.iter().enumerate() {
            let at = Duration::try_from_secs_f64(stroke.start_s + sample[0])
                .map_err(|_| format!("stroke {index} sample {position} has no valid time"))?;
            if cues.last().is_some_and(|last| at < last.at) {
                return Err(format!("stroke {index} sample {position} comes before the sample ahead of it; one pen plays the strokes in order"));
            }
            cues.push(Cue { at, input: Input::Sample { stroke: index, sample, phase: phase(position, count) } });
        }
    }
    Ok(cues)
}

fn touch(canvas: &mut Canvas, sample: [f64; 6], phase: PenPhase, brush: &BrushSnapshot, timestamp_ns: u64) -> Result<(), String> {
    if phase == PenPhase::Down {
        canvas.engine.set_brush(brush.clone()).map_err(|error| format!("{error:?}"))?;
    }
    let [_, x, y, pressure, altitude, azimuth] = sample;
    let event = canvas.next_event(Sample { x: x as f32, y: y as f32, pressure: pressure as f32 }, phase);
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

fn presented(canvas: &mut Canvas, presenter: &mut ViewportPresenter, [width, height]: [u32; 2]) -> Result<Picture, String> {
    canvas.wait_idle()?;
    let view = ViewState { width_px: width, height_px: height, document_to_surface: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] };
    let image = pollster::block_on(presenter.readback_rgba8(canvas.engine.backend(), view, [0.0, 0.0, 0.0, 1.0])).map_err(|error| error.to_string())?;
    Ok(Picture { pixels: image.bytes, stride: image.stride as usize, channels: Channels::Rgba, crop: [0, 0, width, height] })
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
    fn a_later_capture_start_keeps_the_first_frame_and_skips_to_its_time() {
        let scene = |from: Option<f64>| {
            let mut scene = json!({"canvas": {"width_px": 256, "height_px": 256, "paper_seed": 7}, "capture_fps": 10, "until_s": 1.0,
                "strokes": [stroke(0.0, 128.0, [0.1, 0.2, 0.5], 0.8)]});
            if let Some(seconds) = from { scene["capture_from_s"] = json!(seconds); }
            scene
        };
        let files: Vec<_> = (0..=10).map(|frame| format!("frames/{frame:05}.png")).collect();
        let every = replayed("capture-all", scene(None), &files.iter().map(String::as_str).collect::<Vec<_>>());
        let late = replayed("capture-late", scene(Some(0.55)), &["frames/00000.png", "frames/00001.png"]);
        let distance = |a: &[u8], b: &[u8]| a.iter().zip(b).map(|(a, b)| u64::from(a.abs_diff(*b))).sum::<u64>();
        let nearest = |picture: &[u8]| every.iter().enumerate().min_by_key(|(_, other)| distance(picture, other)).unwrap().0;
        assert_eq!([nearest(&late[0]), nearest(&late[1])], [0, 6]);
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
    fn a_recording_replays_from_its_starting_picture_to_the_drawing_the_app_saved() {
        use layer_ui_driver::headless::{FileChoice, HeadlessEvent, PenPhase as Phase, PenTool};
        use layer_core::OccurrenceContent;
        use layer_ui::{CommandId, UiAction};
        use layer_ui_owner::{FileHandle, OwnerMsg};
        let directory = std::env::temp_dir().join(format!("capy-replay-recording-{}", std::process::id()));
        fs::create_dir_all(&directory).unwrap();
        let (strokes, saved) = (directory.join("strokes.capystrokes"), directory.join("painted.capy"));
        let headless = layer_ui_driver::headless::HeadlessApp::launch(layer_ui_driver::headless::HeadlessAppConfig::default().with_initial_size([1200, 900])).unwrap();
        let timeout = Duration::from_secs(30);
        headless.wait_ready(timeout).unwrap();
        let app = headless.app();
        let area = headless.wait_idle(timeout).unwrap().work_area_logical;
        let stroke = |from: [f64; 2], to: [f64; 2]| {
            headless.wait_idle(timeout).unwrap();
            for step in 0..=24 {
                let t = f64::from(step) / 24.;
                let phase = match step { 0 => Phase::Down, 24 => Phase::Up, _ => Phase::Move };
                let position_logical = [0, 1].map(|axis| (area[axis] + area[axis + 2] * (from[axis] + (to[axis] - from[axis]) * t)) as f32);
                let pressure = 0.3 + 0.6 * (t * std::f64::consts::PI).sin() as f32;
                headless.inject(HeadlessEvent::Pen { phase, position_logical, pressure, tilt_radians: [0.3, -0.2], twist_radians: 0., distance: 0., tool: PenTool::Pen });
                headless.sync_shell();
                headless.advance_ms(8);
                std::thread::sleep(Duration::from_millis(8));
            }
            headless.wait_idle(timeout).unwrap();
        };
        app.dispatch(UiAction::SelectBrush { id: Preset::Marker as u32 }).unwrap();
        app.dispatch(UiAction::SetColor { rgba: [0.8, 0.1, 0.1, 1.] }).unwrap();
        stroke([0.2, 0.4], [0.8, 0.45]);
        app.dispatch(UiAction::Invoke { command: CommandId::AddLayer }).unwrap();
        app.dispatch(UiAction::SelectBrush { id: Preset::Spray as u32 }).unwrap();
        app.dispatch(UiAction::SetColor { rgba: [0.1, 0.2, 0.7, 1.] }).unwrap();
        headless.wait_idle(timeout).unwrap();
        headless.services().answer(FileChoice::Selected(vec![FileHandle::local(&strokes)]));
        app.owner.send(OwnerMsg::StrokeRecording);
        stroke([0.3, 0.2], [0.4, 0.7]);
        app.dispatch(UiAction::SelectBrush { id: Preset::SoftBlender as u32 }).unwrap();
        stroke([0.25, 0.42], [0.6, 0.5]);
        app.owner.send(OwnerMsg::StrokeRecording);
        assert!(headless.wait_until(timeout, || strokes.exists()), "the stroke recording is saved");
        headless.services().answer(FileChoice::Selected(vec![FileHandle::local(&saved)]));
        app.dispatch(UiAction::Invoke { command: CommandId::SaveDocumentAs }).unwrap();
        assert!(headless.wait_until(timeout, || saved.exists()), "the drawing is saved");
        headless.close();

        let records = recording::read(File::open(&strokes).unwrap()).unwrap();
        let Some(&Record::Footer { duration_ns, .. }) = records.last() else { panic!("the recording ends with its footer") };
        let lead = 0.25;
        let end = (lead + duration_ns as f64 / 1e9 + 0.5).ceil();
        let scene = directory.join("scene.json");
        fs::write(&scene, json!({"recording": "strokes.capystrokes", "lead_s": lead, "snapshots_s": [0.0, end]}).to_string()).unwrap();
        run(&scene, &directory).unwrap();
        let [before, replayed] = [0.0, end].map(|seconds| rgba(&directory.join(format!("scene_t{seconds}.png"))));
        let mut document = picture(fs::read(&saved).unwrap()).unwrap();
        document.working.occurrence = document.artwork.occurrences.iter()
            .find_map(|(layer, _, occurrence)| matches!(occurrence.content, OccurrenceContent::Paint(_)).then_some(layer));
        let [width_px, height_px] = document.composition().size;
        let view = ViewState { width_px, height_px, document_to_surface: [1., 0., 0., 1., 0., 0.] };
        let (_, painted) = Canvas::opened(document, view, ViewTransform::IDENTITY).unwrap().settled_rgba().unwrap();
        let differ = |a: &[u8], b: &[u8], by: u8| a.chunks(4).zip(b.chunks(4)).filter(|(a, b)| a.iter().zip(*b).any(|(a, b)| a.abs_diff(*b) > by)).count();
        let (strokes_painted, mismatched) = (differ(&before, &replayed, 8), differ(&replayed, &painted, 2));
        assert!(strokes_painted > 2_000, "the recorded strokes paint over the starting picture: {strokes_painted} pixels");
        assert!(mismatched * 200 < strokes_painted, "the replay ends on the drawing the app saved: {mismatched} of {strokes_painted} painted pixels differ");

        let summary: Value = serde_json::from_str(&fs::read_to_string(directory.join("recording.json")).unwrap()).unwrap();
        assert_eq!(summary["canvas"], json!({"width_px": width_px, "height_px": height_px}));
        let contacts = summary["contacts"].as_array().unwrap();
        assert_eq!(contacts.iter().map(|contact| (contact["tool"].as_str().unwrap(), contact["brush"].as_str().unwrap())).collect::<Vec<_>>(),
            [("Brush", "Spray"), ("Brush", "Soft Blender")]);
        let seconds = |contact: &Value, key: &str| contact[key].as_f64().unwrap();
        assert!(seconds(&contacts[0], "start_s") >= lead && seconds(&contacts[0], "end_s") < seconds(&contacts[1], "start_s"));
        for contact in contacts {
            let bounds: Vec<f64> = contact["bounds_px"].as_array().unwrap().iter().map(|value| value.as_f64().unwrap()).collect();
            assert!(bounds[0] < bounds[2] && bounds[1] < bounds[3] && bounds[2] <= f64::from(width_px) && bounds[3] <= f64::from(height_px), "{bounds:?}");
        }
        fs::remove_dir_all(&directory).unwrap();
    }

    #[test]
    fn strokes_within_one_frame_keep_their_own_brushes() {
        let scene = serde_json::json!({"canvas": {"width_px": 256, "height_px": 256}, "snapshots_s": [0.3],
            "strokes": [stroke(0.101, 64.0, [0.6, 0.02, 0.02], 0.0084), stroke(0.1105, 192.0, [0.02, 0.02, 0.6], 0.0084)]});
        let [snapshot] = replayed("pair", scene, &["pair_t0.3.png"]).try_into().unwrap();
        let [red, blue] = [rgb(&snapshot, [96, 64]), rgb(&snapshot, [96, 192])];
        assert!(red[0] > red[2] + 20 && blue[2] > blue[0] + 20, "the first stroke stays red and the second blue: {red:?} {blue:?}");
    }

    #[test]
    fn recorded_restores_paired_and_timed_linked_tips() {
        use layer_core::{StrokeInk, StrokeInkTip, TimedInkChange};
        use layer_engine::recording::{ContactTarget, Recorder, StopReason};

        let doc = Document::new(PortableId::random(), 64, 64, layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let capture = doc.artwork.capture(layer_core::authored::CaptureCheckpoint {
            owner: 1, document: doc.artwork.id, session_generation: 0, artwork_generation: 0, working_generation: 0, edit_checkpoint: 0,
        }).unwrap();
        let mut pkg = Vec::new();
        layer_core::package::codec::PreparedPackage::prepare(&capture, None, &cancel).unwrap().write(&mut pkg, &cancel).unwrap();

        let brush = default_brush(Preset::Airbrush);
        let down = StrokeInk::from_brush(&brush);
        let paired = StrokeInk { tip: StrokeInkTip::with_hardness(0.2), linked: StrokeInkTip::with_aspect(0.5).merge(StrokeInkTip::with_angle(1.2)), ..down };
        let child_timed = TimedInkChange {
            rest_sample: 0, point_count: 1, silence_micros: 120_000, ordinal: 0, elapsed_micros: 10_000,
            second: true, ink: StrokeInk { tip: StrokeInkTip::with_hardness(0.85), ..down },
        };
        let layer_id = doc.working.occurrence.and_then(|h| doc.artwork.occurrences.id(h));
        let contact = recording::Contact {
            stroke: 1, tool: StrokeTool::Brush, brush, second_flow: None, preset: None,
            pressure: Default::default(), tilt: Default::default(), feedback: Default::default(),
            ruler_snapping: None, retouch: None, clone_source: Default::default(), paint_color: None,
            layer: layer_id, target: doc.working.target.and_then(|t| ContactTarget::of(&doc.artwork, t)),
            selected_layers: layer_id.into_iter().collect(), selection: false,
        };
        let mut rec = Recorder::default();
        rec.start("test").unwrap();
        rec.picture(pkg);
        let policy = Policy { config: Default::default(), transform: [1., 0., 0., 1., 0., 0.] };
        let ev = |seq: u64, phase: PenPhase, x: f32, ts: u64| PenEvent {
            device_id: 1, sequence: seq, timestamp_ns: ts, view_revision: 0,
            surface_position: Point { x, y: 32.0 }, pressure: 0.8, tilt_radians: [0.; 2],
            twist_radians: 0., distance: 0., phase, tool: ToolKind::Pen, flags: SampleFlags::PRIMARY,
        };
        rec.raw(ev(1, PenPhase::Down, 10.0, 10_000_000), ViewTransform::IDENTITY, Default::default());
        rec.begin(10_000_000, policy, || serde_json::to_string(&contact).unwrap());
        rec.timed_ink(0, 120_000, Some(child_timed));
        rec.raw(ev(2, PenPhase::Move, 30.0, 20_000_000), ViewTransform::IDENTITY, Default::default());
        rec.ink(1, paired);
        rec.raw(ev(3, PenPhase::Up, 50.0, 30_000_000), ViewTransform::IDENTITY, Default::default());
        rec.ink(2, down);
        rec.end(false);
        rec.stop(StopReason::Manual);

        let dir = std::env::temp_dir().join(format!("capy-replay-7b1-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("linked.capystrokes");
        fs::write(&file, rec.bytes().unwrap()).unwrap();
        let parsed = recorded(&file, Duration::ZERO).unwrap();
        fs::remove_dir_all(&dir).unwrap();

        assert_eq!(parsed.cues.len(), 3);
        let Input::Recorded { timed: Some((t0, s0)), .. } = &parsed.cues[0].input else { panic!("opening cue keeps timed child tip") };
        assert_eq!((t0.as_ref(), *s0), (&[child_timed][..], 120_000));
        let Input::Recorded { ink: Some(i1), .. } = &parsed.cues[1].input else { panic!("move cue restores paired InkTips") };
        assert_eq!(*i1, paired);
        let Input::Recorded { ink: Some(i2), .. } = &parsed.cues[2].input else { panic!("up cue restores empty return") };
        assert_eq!(*i2, down);
    }
}

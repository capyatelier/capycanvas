//! Dense raster, concurrent-save and multiple-document qualification.
//! Run in release on a physical GPU. Synthetic images are reproducible workloads,
//! not claims of photographic color accuracy. Export/undo timings are cold paths.
use layer_core::*;
use layer_core::color::{ColorProfile, DocumentColor, SampleDepth, RgbSpace, source::*};
use layer_engine::{
    CanvasEngine, InputProducer, PenEvent, PenPhase, SampleFlags, ToolKind, ViewTransform,
    input_queue,
};
use layer_render::{CanvasRenderer, ViewState};
use layer_render_wgpu::WgpuRasterizer;
use std::{
    io::{BufReader, BufWriter, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
    sync::{Arc, atomic::AtomicBool},
};

type Engine = CanvasEngine<WgpuRasterizer>;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
#[path = "raster_workloads/photo.rs"]
mod photo;
#[path = "raster_workloads/calibration.rs"]
mod calibration;
struct Canvas {
    name: String,
    engine: Engine,
    input: InputProducer<PenEvent>,
    sequence: u64,
    source_frames: [Vec<(f64, f64, f64)>; 2],
}
fn ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.
}
fn thread_cpu_ms() -> f64 {
    #[cfg(target_os = "linux")]
    {
        let mut time = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // A valid writable timespec and the current thread's CPU clock.
        assert_eq!(
            unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) },
            0
        );
        time.tv_sec as f64 * 1000. + time.tv_nsec as f64 / 1_000_000.
    }
    #[cfg(not(target_os = "linux"))]
    {
        f64::NAN
    }
}
fn quantiles(values: &mut [f64]) -> [f64; 3] {
    values.sort_by(f64::total_cmp);
    [0.5, 0.95, 0.99].map(|q| values[((values.len() - 1) as f64 * q).ceil() as usize])
}
impl Canvas {
    fn new(extent: [u32; 2], name: &str, color: DocumentColor) -> Result<Self> {
        let start = Instant::now();
        let mut document = Document::new(PortableId::random(), extent[0], extent[1], layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
        document.artwork.compositions.get_mut(document.artwork.root).unwrap().color = color;
        let mut builder = SourceBuilder::new(
            extent,
            SourceInterpretation {
                channels: SourceChannels::Rgba,
                depth: color.depth,
                profile: ColorProfile::Builtin(color.space),
                profile_assumed: false,
            },
            512 * 1024 * 1024,
        )?;
        // Generate one row at a time, with real low-order U16 values. A full
        // temporary photograph would inflate the workload's source ownership.
        let mut random = 0x1357abcdu32;
        let mut row = Vec::with_capacity(extent[0] as usize * color.depth.bytes() * 4);
        for y in 0..extent[1] {
            row.clear();
            for x in 0..extent[0] {
                random ^= random << 13;
                random ^= random >> 17;
                random ^= random << 5;
                let noise = (random % 1024) as u16;
                for code in [
                    (u64::from(x) * 55000 / u64::from(extent[0])) as u16 + noise,
                    (u64::from(y) * 55000 / u64::from(extent[1])) as u16 + noise,
                    ((u64::from(x) + u64::from(y)) * 13 % 60000) as u16 + noise,
                    65535,
                ] {
                    match color.depth {
                SampleDepth::F16 | SampleDepth::F32 => unreachable!("SDR-only benchmark fixture"),
                        SampleDepth::U8 => row.push((code >> 8) as u8),
                        SampleDepth::U16 => row.extend_from_slice(&code.to_le_bytes()),
                    }
                }
            }
            builder.push_row(&row)?;
        }
        let SourceTarget::Paint(paint) = document.working.target.unwrap() else { unreachable!() };
        document.artwork.paint.get_mut(paint).unwrap().base = Some(layer_core::authored::PaintBase::new(Arc::new(builder.finish()?).into()));
        for _ in 0..31 {
            let source = document.artwork.paint.insert(PortableId::random(), PaintSource { color_mode: Default::default(),
                domain: extent, raster: Default::default(), base: None, operations: Default::default(),
            })?;
            let occurrence = document.artwork.occurrences.insert(PortableId::random(),
                Occurrence::new(OccurrenceContent::Paint(source), "empty"))?;
            let root = document.composition().result;
            document.artwork.stacks.get_mut(root).unwrap().entries.insert(1, occurrence);
        }
        let working = document.working.clone();
        let mut document = Document::from_artwork(document.artwork)?;
        document.working = working;
        let mut gpu = WgpuRasterizer::new_native_headless(color)?;
        gpu.set_telemetry_enabled(true);
        let (input, consumer) = input_queue(64);
        let scale = (1024. / extent[0] as f32).min(768. / extent[1] as f32);
        let mut engine = CanvasEngine::new(
            gpu,
            document,
            consumer,
            ViewState {
                width_px: 1024,
                height_px: 768,
                document_to_surface: [scale, 0., 0., scale, 0., 0.],
            },
            ViewTransform {
                revision: 0,
                surface_to_document: [1. / scale, 0., 0., 1. / scale, 0., 0.],
            },
        )?;
        engine.render_frame()?;
        engine.backend_mut().wait_idle()?;
        let submitted = ms(start);
        let mut canvas = Self {
            name: name.into(),
            engine,
            input,
            sequence: 0,
            source_frames: Default::default(),
        };
        canvas.settle()?;
        println!(
            "{name} {extent:?}: source generation + device + initial submission {submitted:.2} ms; initial host-backed {0:.2} ms",
            ms(start)
        );
        Ok(canvas)
    }
    fn settle(&mut self) -> Result<()> {
        let until = Instant::now() + Duration::from_secs(30);
        loop {
            self.engine.backend_mut().wait_idle()?;
            if self.engine.has_pending_document_edits() || self.engine.has_pending_input()
                || self.engine.backend().next_frame()==layer_render::FrameDemand::Work || !self.engine.backend().has_presentable_frame()
            {
                self.engine.render_frame()?;
            }
            if self.engine.backend().raster_ready()
                && self.engine.backend().next_frame()!=layer_render::FrameDemand::Work
                && self.engine.backend().has_presentable_frame()
                && !self.engine.has_pending_document_edits()
                && !self.engine.has_pending_input()
            {
                break;
            }
            if Instant::now() >= until {
                return Err("Raster backing deadline exceeded".into());
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        let scene = self.engine.document().scene();
        for target in scene.targets() {
            if let Some(raster) = scene.raster(target) {
                raster.wait_data()?.validate(scene.target_extent(target), target.is_coverage(), scene.composition().color)?;
            }
        }
        Ok(())
    }
    fn snapshot(&self) -> Result<ArtworkCapture> {
        Ok(self.engine.capture_artwork(0)?)
    }
    fn stroke(&mut self, ordinal: u64) -> Result<(Vec<f64>, Vec<f64>)> {
        self.stroke_observed(ordinal, |_, _, _, _, _| {})
    }
    fn stroke_observed(
        &mut self,
        ordinal: u64,
        mut observe: impl FnMut(&Self, Instant, f64, f64, bool),
    ) -> Result<(Vec<f64>, Vec<f64>)> {
        let mut brush = default_brush(DefaultBrushPreset::GPen);
        brush.diameter = 96.;
        brush.color_rgba_linear = [0.8, 0.04, 0.2, 0.5];
        self.engine.set_brush(brush)?;
        let mut cpu = Vec::new();
        let mut complete = Vec::new();
        for frame in 0..64 {
            let before = self.engine.backend().metrics();
            let start = Instant::now();
            for j in 0..8 {
                let sample = frame * 8 + j;
                self.sequence += 1;
                self.input
                    .push(PenEvent {
                        device_id: 1,
                        sequence: self.sequence,
                        timestamp_ns: self.sequence * 1_000_000,
                        view_revision: 0,
                        surface_position: Point {
                            x: 80. + sample as f32 / 511. * 850.,
                            y: 160. + ordinal as f32 * 65. + (sample as f32 * 0.025).sin() * 35.,
                        },
                        pressure: 0.6,
                        tilt_radians: [0.; 2],
                        twist_radians: 0.,
                        distance: 0.,
                        tool: ToolKind::Pen,
                        flags: SampleFlags::PRIMARY,
                        phase: if sample == 0 {
                            PenPhase::Down
                        } else if sample == 511 {
                            PenPhase::Up
                        } else {
                            PenPhase::Move
                        },
                    })
                    .map_err(|_| "Input queue overflow")?;
            }
            let mut frame_cpu = 0.;
            let mut frame_thread_cpu = 0.;
            let deadline = Instant::now() + Duration::from_secs(30);
            loop {
                let thread = thread_cpu_ms();
                let submitted = Instant::now();
                self.engine.render_frame()?;
                frame_cpu += ms(submitted);
                frame_thread_cpu += thread_cpu_ms() - thread;
                self.engine.backend_mut().wait_idle()?;
                if !self.engine.has_pending_input() {
                    break;
                }
                if Instant::now() >= deadline {
                    return Err("Drawing input did not drain".into());
                }
                std::thread::yield_now();
            }
            let completed = ms(start);
            let after = self.engine.backend().metrics();
            let misses = after.source_tile_misses - before.source_tile_misses;
            self.source_frames[usize::from(misses != 0)].push((
                frame_cpu,
                completed,
                frame_thread_cpu,
            ));
            if frame_cpu > 8.33 || completed > 8.33 {
                println!(
                    "outlier {:?} stroke={ordinal} frame={frame} CPU-wall={frame_cpu:.3} thread-CPU={frame_thread_cpu:.3} completed={completed:.3} ms misses={misses} capacity-waits={} capture-reserved={} bytes",
                    self.name,
                    after.source_upload_submissions - before.source_upload_submissions,
                    after.raster_backing_reserved_bytes
                );
            }
            cpu.push(frame_cpu);
            complete.push(completed);
            observe(self, start, frame_cpu, completed, misses != 0);
        }
        Ok((cpu, complete))
    }
    fn export(&mut self) -> Result<Vec<u8>> {
        Ok(self.engine.backend_mut().readback_srgb_rgba8()?)
    }
    fn undo_redo(&mut self) -> Result<()> {
        self.settle()?;
        let expected = crc32fast::hash(&self.export()?);
        for redo in [false, true] {
            let start = Instant::now();
            assert!(if redo {
                self.engine.redo()?
            } else {
                self.engine.undo()?
            });
            let previous = self.engine.metrics().frames;
            while self.engine.metrics().frames == previous {
                self.engine.render_frame()?;
                self.engine.backend_mut().wait_idle()?;
            }
            println!(
                "{} completed {:.2} ms",
                if redo { "redo" } else { "undo" },
                ms(start)
            );
        }
        let start = Instant::now();
        assert_eq!(crc32fast::hash(&self.export()?), expected);
        println!(
            "full export + checksum {:.2} ms; redo checksum {expected:08x}",
            ms(start)
        );
        Ok(())
    }
    fn memory(&self) -> Result<()> {
        for (kind, samples) in ["warm source", "cold source"]
            .into_iter()
            .zip(&self.source_frames)
        {
            if samples.is_empty() {
                continue;
            }
            let mut cpu: Vec<_> = samples.iter().map(|s| s.0).collect();
            let mut completed: Vec<_> = samples.iter().map(|s| s.1).collect();
            let mut thread: Vec<_> = samples.iter().map(|s| s.2).collect();
            println!(
                "{kind}: {} frames; CPU p50/p95/p99 {:?} ms; completed {:?} ms; CPU/completed over 8.33 ms {}/{}",
                samples.len(),
                quantiles(&mut cpu),
                quantiles(&mut completed),
                cpu.iter().filter(|v| **v > 8.33).count(),
                completed.iter().filter(|v| **v > 8.33).count()
            );
            println!(
                "{kind} thread CPU p50/p95/p99 {:?} ms",
                quantiles(&mut thread)
            );
        }
        let metrics = self.engine.backend().metrics();
        println!("CPU exact source sample cache {:?}", self.engine.backend().source_sample_cache_stats());
        println!(
            "source upload staging/scratch peak {:.2} MiB; bounded upload submissions {}",
            metrics.source_upload_peak_bytes as f64 / 1048576.,
            metrics.source_upload_submissions,
        );
        match self.engine.backend().device().generate_allocator_report() {
            Some(report) => println!(
                "GPU allocator live {:.2} MiB; reserved {:.2} MiB (includes staging; excludes driver-private allocations)",
                report.total_allocated_bytes as f64 / 1048576.,
                report.total_reserved_bytes as f64 / 1048576.,
            ),
            None => println!("GPU allocator report unavailable on this backend"),
        }
        let scene = self.engine.document().scene();
        let backed: usize = scene.targets().filter_map(|target| scene.raster(target))
            .map(|raster| raster.wait_data().unwrap().resident_bytes()).sum();
        println!(
            "renderer allocated/reserved {:.2} MiB; current compressed tiles {:.2} MiB; source {:.2} MiB",
            self.engine.backend().telemetry().resident_bytes as f64 / 1048576.,
            backed as f64 / 1048576.,
            self.engine.document().artwork.paint.iter()
                .filter_map(|(_, _, source)| source.base.as_ref())
                .map(|base| base.image.resident_bytes()).sum::<usize>() as f64
                / 1048576.
        );
        #[cfg(target_os = "linux")]
        for line in std::fs::read_to_string("/proc/self/status")?
            .lines()
            .filter(|l| l.starts_with("VmRSS:") || l.starts_with("VmHWM:"))
        {
            println!("{line}");
        }
        Ok(())
    }
}
fn save(
    project: ArtworkCapture,
    path: PathBuf,
) -> std::thread::JoinHandle<std::result::Result<(f64, u64), String>> {
    std::thread::spawn(move || {
        let start = Instant::now();
        let file = std::fs::File::create(&path).map_err(|e| e.to_string())?;
        let mut out = BufWriter::new(file);
        write_capture(&project, &mut out)?;
        out.flush().map_err(|e| e.to_string())?;
        out.get_ref().sync_all().map_err(|e| e.to_string())?;
        Ok((
            ms(start),
            std::fs::metadata(path).map_err(|e| e.to_string())?.len(),
        ))
    })
}
fn write_capture(capture: &ArtworkCapture, out: &mut impl Write) -> std::result::Result<(), String> {
    let cancel = AtomicBool::new(false);
    package::codec::PreparedPackage::prepare(capture, None, &cancel)?.write(out, &cancel)
}
fn open_package(path: &Path) -> Result<Document> {
    let cancel = AtomicBool::new(false);
    let limits = ProjectLimits::for_import();
    let backing = package::spool::BoundedSpool::new(
        package::spool::SpoolDestination::Temporary { directory: &std::env::temp_dir(), prefix: "package" },
        limits.metadata_bytes + limits.asset_bytes + limits.raster_bytes,
        package::spool::SPOOL_CHUNK_BYTES,
        package::storage_budget::StorageBudget::process(),
        package::storage_budget::storage_facts_for_path,
    )
    .map_err(|e| e.to_string())?
    .copy(&mut BufReader::new(std::fs::File::open(path)?), &cancel)
    .map_err(|e| e.to_string())?
    .into_backing()?;
    let package::codec::OpenOutcome::Candidate { artwork, .. } = package::codec::open(backing, limits, &cancel)?
        else { return Err("Package is not editable".into()); };
    Ok(Document::from_artwork(artwork)?)
}
fn compare_saved(path: &Path, snapshot: &ArtworkCapture) -> Result<()> {
    let start = Instant::now();
    let reopened = open_package(path)?;
    let before = Document::from_artwork((*snapshot.artwork).clone())?;
    assert_eq!(reopened.composition().color, before.composition().color);
    assert_eq!(reopened.scene().order().len(), before.scene().order().len());
    for (&a, &b) in before.scene().order().iter().zip(reopened.scene().order()) {
        let original = before.scene().paint_source(a).and_then(|p| p.base.as_ref());
        let saved = reopened.scene().paint_source(b).and_then(|p| p.base.as_ref());
        assert!(original == saved, "Original source samples/profile changed");
        if let (Some(original), Some(saved)) = (original, saved) {
            let original=original.image.storage();let saved=saved.image.storage();
            assert_eq!(original.interpretation, saved.interpretation);
            for (key, tile) in &original.tiles {
                assert_eq!(tile.content_digest()?, saved.tiles[key].content_digest()?);
            }
        }
        let effect = |doc: &Document, h| doc.scene().effect(h).map(|e| (e.program.clone(), e.values.to_vec()));
        assert_eq!(effect(&before, a), effect(&reopened, b));
        assert_eq!(before.scene().mask(a).is_some(), reopened.scene().mask(b).is_some());
        let raster = |doc: &Document, h| {
            let scene = doc.scene();
            scene.source_target(h).and_then(|t| scene.raster(t)).into_iter()
                .chain(scene.mask(h).map(|(_, m)| &m.raster)).cloned().collect::<Vec<_>>()
        };
        for (a, b) in raster(&before, a).iter().zip(raster(&reopened, b)) {
            let before = a.wait_data()?;
            let after = b.wait_data()?;
            assert_eq!(before.tiles.len(), after.tiles.len());
            for (key, tile) in &before.tiles {
                assert_eq!(tile.wait_backing()?.content_digest()?, after.tiles[key].wait_backing()?.content_digest()?);
            }
        }
    }
    println!("archive reopen + exact tile digest comparison {:.2} ms", ms(start));
    Ok(())
}
fn main() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let mut selected = "all";
    let mut photo = false;
    let mut capture_only = false;
    let mut bands_only = false;
    let mut navigation_only = false;
    let mut calibrate = false;
    let mut output = PathBuf::from("artifacts/color-m2/final-performance/dense");
    let mut color = DocumentColor { space: RgbSpace::ProPhoto, depth: SampleDepth::U16 };
    let mut arguments = args.iter();
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--photo" => photo = true,
            "--photo-capture" => { photo = true; capture_only = true; },
            "--photo-bands" => { photo = true; capture_only = true; bands_only = true; },
            "--photo-navigation" => navigation_only = true,
            "--calibrate" => calibrate = true,
            "--output-dir" => output = PathBuf::from(arguments.next().ok_or("--output-dir needs a path")?),
            "all" | "24mp" | "45mp" | "60mp" | "61mp" | "multiple" => selected = argument,
            "--space" => color.space = match arguments.next().map(String::as_str) {
                Some("srgb") => RgbSpace::Srgb,
                Some("p3") => RgbSpace::DisplayP3,
                Some("adobe-rgb") => RgbSpace::AdobeRgb,
                Some("prophoto") => RgbSpace::ProPhoto,
                _ => return Err("--space needs srgb, p3, adobe-rgb or prophoto".into()),
            },
            "--depth" => color.depth = match arguments.next().map(String::as_str) {
                Some("8") => SampleDepth::U8,
                Some("16") => SampleDepth::U16,
                _ => return Err("--depth needs 8 or 16".into()),
            },
            _ => return Err("raster_workloads [all|24mp|45mp|60mp|61mp|multiple] [--photo|--photo-capture|--photo-bands|--photo-navigation] [--output-dir PATH] [--space srgb|p3|adobe-rgb|prophoto] [--depth 8|16]".into()),
        }
    }
    if selected == "61mp" && (!photo || navigation_only) { return Err("61mp requires --photo, --photo-capture or --photo-bands".into()); }
    if bands_only && selected == "multiple" { return Err("--photo-bands measures one document at a time".into()); }
    println!("Source ownership: tiled copy-on-write; native {color:?}, Float32 working tiles");
    std::fs::create_dir_all(&output)?;
    if calibrate { return calibration::run(&output); }
    if navigation_only {
        return photo::navigation::run(selected, color, &output);
    }
    if photo {
        return photo::run(selected, color, &output, capture_only, bands_only);
    }
    for (name, extent) in [
        ("24mp", [6000, 4000]),
        ("45mp", [8192, 5504]),
        ("60mp", [8192, 7324]),
    ] {
        if selected != "all" && selected != name {
            continue;
        }
        let mut canvas = Canvas::new(extent, name, color)?;
        canvas.stroke(0)?;
        canvas.source_frames = Default::default();
        canvas.settle()?;
        let snapshot = canvas.snapshot()?;
        let path = output.join(format!("{name}.capy"));
        let worker = save(snapshot.clone(), path.clone());
        let (mut cpu, mut complete) = (Vec::new(), Vec::new());
        for ordinal in 1..5 {
            let (a, b) = canvas.stroke(ordinal)?;
            cpu.extend(a);
            complete.extend(b);
        }
        let (saved, size) = worker.join().unwrap()?;
        println!(
            "{name} 256 drawing frames concurrent with save: CPU p50/p95/p99 {:?} ms; completed {:?} ms; save {saved:.2} ms, {} MiB",
            quantiles(&mut cpu),
            quantiles(&mut complete),
            size as f64 / 1048576.
        );
        compare_saved(&path, &snapshot)?;
        println!(
            "unchanged second save {:?}",
            save(snapshot, path.clone()).join().unwrap()?
        );
        canvas.undo_redo()?;
        canvas.memory()?;
        std::fs::remove_file(path)?;
    }
    if selected == "all" || selected == "multiple" {
        let mut first = Canvas::new([6000, 4000], "multiple-a", color)?;
        let mut second = Canvas::new([8192, 5504], "multiple-b", color)?;
        let mut third = Canvas::new([8192, 7324], "multiple-c", color)?;
        let path = output.join("multiple.capy");
        let worker = save(first.snapshot()?, path.clone());
        let (mut cpu, mut completed) = (Vec::new(), Vec::new());
        for ordinal in 0..4 {
            for canvas in [&mut first, &mut second, &mut third] {
                let (a, b) = canvas.stroke(ordinal)?;
                cpu.extend(a);
                completed.extend(b);
            }
        }
        println!(
            "24 + 45 + 60 MP documents, 768 alternating drawing frames: CPU {:?} ms; completed {:?} ms; concurrent save {:?}",
            quantiles(&mut cpu),
            quantiles(&mut completed),
            worker.join().unwrap()?
        );
        first.settle()?;
        second.settle()?;
        third.settle()?;
        first.memory()?;
        second.memory()?;
        third.memory()?;
        std::fs::remove_file(path)?;
    }
    Ok(())
}

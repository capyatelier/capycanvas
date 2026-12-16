//! Offline swatches rendered by the real GPU presets. Both frontends ship the
//! same small PNGs; opening the brush selector does not run extra brush jobs.
use super::*;
use blend_study::{Painter, line, prepared, scrub, srgb};
use std::f32::consts::{PI, TAU};

pub fn generate(directory: &Path) -> Result<(), Box<dyn Error>> {
    fs::create_dir_all(directory)?;
    for theme in ["dark", "light"] {
        for choice in layer_ui::brush_catalog() {
            if let Ok(ids) = std::env::var("CAPY_BRUSH_PREVIEW_IDS")
                && !ids.split(',').any(|id| id.parse::<u32>().ok() == Some(choice.id))
            {
                continue;
            }
            if std::env::var_os("CAPY_CONTACT_PREVIEWS_ONLY").is_some()
                && !layer_core::CONTACT_BRUSH_PRESETS.iter().any(|p| *p as u32 == choice.id)
            {
                continue;
            }
            let preset = layer_ui::preset(choice.id)?;
            let subtractive = choice.group == layer_ui::ToolGroup::Watercolor;
            let tones = if subtractive { Tones::INK } else { Tones::of(theme) };
            let ([width, height], mut rgba) = match choice.group {
                _ if choice.group.tool() == layer_ui::Tool::Blend => staged(|canvas| blender(canvas, preset, &tones))?,
                layer_ui::ToolGroup::Liquify => staged(|canvas| liquify(canvas, preset, &tones))?,
                layer_ui::ToolGroup::Retouch => staged(|canvas| retouch(canvas, preset, &tones))?,
                _ if preset == Preset::Eraser => staged(|canvas| eraser(canvas, &tones))?,
                _ if matches!(preset, Preset::ClearWater | Preset::LiftingBrush) => staged(|canvas| clear_water(canvas, preset, &tones))?,
                _ => sample_stroke(preset, &tones)?,
            };
            if subtractive {
                for pixel in rgba.as_chunks_mut::<4>().0 {
                    let gray = ((u16::from(pixel[0]) + u16::from(pixel[1]) + u16::from(pixel[2])) / 3) as u8;
                    pixel[..3].fill(if theme == "dark" { 255 - gray } else { gray });
                }
            }
            fs::write(directory.join(format!("{}-{theme}.webp", choice.id)), layer_render_wgpu::bundled_preview_webp(width, height, &rgba)?)?;
            eprintln!("swatch: {} ({theme})", choice.label);
        }
    }
    Ok(())
}

struct Tones {
    strong: [f32; 4],
}

impl Tones {
    const INK: Self = Self { strong: [0.012, 0.012, 0.012, 1.0] };

    fn of(theme: &str) -> Self {
        Self { strong: if theme == "dark" { [0.9, 0.9, 0.9, 1.0] } else { [0.012, 0.012, 0.014, 1.0] } }
    }
}

fn sx(x: f32) -> f32 {
    x * layer_ui::SWATCH_FRAME[0] as f32 / 400.0
}

fn cy() -> f32 {
    layer_ui::SWATCH_FRAME[1] as f32 * 0.5
}

fn wave(phase: f32, offset: f32, amplitude: f32, from: f32, to: f32) -> Vec<(f32, f32)> {
    let (from, to) = (sx(from), sx(to));
    (0..=120).map(|i| {
        let t = i as f32 / 120.0;
        let x = from + t * (to - from);
        (x, cy() + offset + amplitude * ((x - sx(22.0)) / sx(356.0) * TAU + phase).sin())
    }).collect()
}

fn tapered(points: &[(f32, f32)]) -> Vec<(f32, f32, f32)> {
    let count = points.len().max(2) - 1;
    points.iter().enumerate().map(|(i, &(x, y))| {
        let t = i as f32 / count as f32;
        (x, y, 0.16 + 0.84 * (t * PI).sin().max(0.0).powf(0.65))
    }).collect()
}

fn even(points: &[(f32, f32)], pressure: f32) -> Vec<(f32, f32, f32)> {
    points.iter().map(|&(x, y)| (x, y, pressure)).collect()
}

fn trace(canvas: &mut Canvas, points: &[(f32, f32, f32)]) -> Result<(), String> {
    for (i, &(x, y, pressure)) in points.iter().enumerate() {
        let event = canvas.next_event(Sample { x, y, pressure }, phase(i, points.len()));
        canvas.submit(&[event])?;
        if i % 8 == 0 || i + 1 == points.len() {
            canvas.draw()?;
        }
    }
    canvas.drain_submitted()?;
    canvas.wait_idle()
}

fn paint(canvas: &mut Canvas, preset: Preset, color: [f32; 4], diameter: f32, points: &[(f32, f32, f32)]) -> Result<(), String> {
    canvas.set_brush(brush(preset, diameter, 1.0, color))?;
    trace(canvas, points)
}

fn centre(x: f32) -> f32 {
    cy() + 6.0 * ((x - sx(20.0)) / sx(360.0) * TAU).sin()
}

fn swell(x: f32) -> f32 {
    ((x - sx(14.0)) / sx(372.0) * PI).sin().clamp(0.0, 1.0).powf(0.35)
}

fn lens(canvas: &mut Canvas, preset: Preset, color: [f32; 4], diameter: f32, rise: f32, from: f32, to: f32) -> Result<(), String> {
    let (from, to) = (sx(from), sx(to));
    let points: Vec<_> = (0..=150).map(|i| {
        let x = from + (to - from) * i as f32 / 150.0;
        (x, centre(x) - rise * swell(x), swell(x).max(0.05))
    }).collect();
    paint(canvas, preset, color, diameter, &points)
}

struct Shades {
    light: [f32; 4],
    mid: [f32; 4],
    dark: [f32; 4],
}

impl Shades {
    fn of(tones: &Tones) -> Self {
        if tones.strong[0] > 0.5 {
            Self { light: srgb(0xececec), mid: srgb(0xa2a2a2), dark: srgb(0x5c5c5c) }
        } else {
            Self { light: srgb(0xdedede), mid: srgb(0x8c8c8c), dark: srgb(0x353535) }
        }
    }
}

fn tube(canvas: &mut Canvas, shades: &Shades, from: f32, to: f32) -> Result<(), String> {
    lens(canvas, Preset::GPen, shades.dark, 64.0, 0.0, from, to)?;
    lens(canvas, Preset::GPen, shades.mid, 46.0, 9.0, from, to)?;
    lens(canvas, Preset::GPen, shades.light, 16.0, 16.0, from, to)
}

fn tube_scrub(from: f32, to: f32, step: f32, reach: f32) -> Vec<(f32, f32, f32)> {
    let mut points: Vec<(f32, f32, f32)> = vec![];
    let (mut x, to, step) = (sx(from), sx(to), sx(step).max(2.0));
    let mut down = true;
    while x <= to {
        let y = centre(x) + if down { reach } else { -reach } * swell(x);
        let start = points.last().map_or((x, y), |&(x, y, _)| (x, y));
        points.extend(line(start, (x, y), 2.0).into_iter().map(|(x, y)| (x, y, 1.0)));
        down = !down;
        x += step;
    }
    points
}

fn blender(canvas: &mut Canvas, preset: Preset, tones: &Tones) -> Result<(), String> {
    let shades = Shades::of(tones);
    let mut path = tube_scrub(150.0, 380.0, 16.0, 18.0);
    match preset {
        Preset::BlendingStump | Preset::Tissue => {
            let charcoal = if tones.strong[0] > 0.5 { shades.light } else { shades.dark };
            for row in 0..5 {
                let rise = 22.0 - row as f32 * 11.0;
                lens(canvas, Preset::Charcoal, charcoal, 26.0, rise, 14.0, 386.0)?;
            }
        }
        Preset::BlendingKnife => {
            let blocks = if tones.strong[0] > 0.5 { [0x9a9a9a, 0xe4e4e4, 0x6a6a6a, 0xbdbdbd] } else { [0xb0b0b0, 0x353535, 0x7a7a7a, 0x505050] };
            for (k, color) in blocks.map(srgb).into_iter().enumerate() {
                let from = sx(14.0 + k as f32 * 93.0);
                let span = sx(93.0);
                let points: Vec<_> = (0..=40).map(|i| { let x = from + span * i as f32 / 40.0; (x, centre(x), swell(x).max(0.05)) }).collect();
                paint(canvas, Preset::GPen, color, 64.0, &points)?;
            }
            let mut points = vec![];
            for k in 0..4 {
                let x = sx(120.0 + k as f32 * 66.0);
                let x2 = sx(120.0 + k as f32 * 66.0 + 56.0);
                points.extend([(x, centre(x) - 24.0 + k as f32 * 3.0), (x2, centre(x2) + 24.0 - k as f32 * 3.0)]);
            }
            path = blend_study::pressured(blend_study::polyline(&points, 2.0), 0.9);
        }
        Preset::CombBlender => {
            for k in 0..11 {
                let rise = (k as f32 - 5.0) / 5.0 * 26.0;
                let color = [shades.dark, shades.mid, shades.dark, shades.light][k % 4];
                let strand: Vec<_> = (0..=150).map(|i| {
                    let x = sx(14.0 + 372.0 * i as f32 / 150.0);
                    (x, centre(x) + rise * swell(x) + 2.5 * ((x - sx(14.0)) / sx(46.0) + k as f32 * 0.9).sin(), swell(x).max(0.05))
                }).collect();
                paint(canvas, Preset::Chalk, color, 8.0, &strand)?;
            }
        }
        Preset::Sharpen => {
            lens(canvas, Preset::GPen, shades.light, 62.0, 0.0, 14.0, 386.0)?;
            for (x, color) in [(60.0, shades.dark), (125.0, shades.mid), (190.0, shades.dark), (255.0, shades.mid), (320.0, shades.dark)] {
                let x = sx(x);
                let y = centre(x);
                paint(canvas, Preset::GPen, color, 40.0, &[(x, y, 1.0), (x + 0.01, y, 1.0)])?;
            }
            let mut blur = default_brush(Preset::Blur);
            blur.diameter = 70.0;
            blur.stabilization = BrushStabilization { strength: 0.0, pressure_smoothing: 0.0, ..blur.stabilization };
            Painter { canvas, origin: [0.0; 2] }.blend(&blur, &even(&(0..=190).map(|i| { let x = sx(10.0 + i as f32 * 2.0); (x, centre(x)) }).collect::<Vec<_>>(), 1.0));
            path = tube_scrub(150.0, 380.0, 8.0, 18.0);
        }
        Preset::HueBlender => {
            let warm = if tones.strong[0] > 0.5 { [srgb(0xeee4da), srgb(0xb3a08e), srgb(0x6e5a4a)] } else { [srgb(0xe6dbd0), srgb(0x9e8a77), srgb(0x4a3a2e)] };
            let cool = if tones.strong[0] > 0.5 { [srgb(0xdde4ee), srgb(0x8e9db3), srgb(0x4a5a6e)] } else { [srgb(0xd0dbe6), srgb(0x778a9e), srgb(0x2e3a4a)] };
            tube(canvas, &Shades { light: warm[0], mid: warm[1], dark: warm[2] }, 14.0, 200.0)?;
            tube(canvas, &Shades { light: cool[0], mid: cool[1], dark: cool[2] }, 200.0, 386.0)?;
            path = tube_scrub(110.0, 290.0, 12.0, 26.0);
        }
        _ => tube(canvas, &shades, 14.0, 386.0)?,
    }
    Painter { canvas, origin: [0.0; 2] }.blend(&prepared(default_brush(preset), 42.0), &path);
    canvas.wait_idle()
}

fn eraser(canvas: &mut Canvas, tones: &Tones) -> Result<(), String> {
    lens(canvas, Preset::GPen, Shades::of(tones).mid, 64.0, 0.0, 14.0, 386.0)?;
    paint(canvas, Preset::Eraser, tones.strong, 22.0, &tapered(&wave(PI, 0.0, 20.0, 70.0, 340.0)))
}

fn clear_water(canvas: &mut Canvas, preset: Preset, tones: &Tones) -> Result<(), String> {
    lens(canvas, Preset::WatercolorWash, Shades::of(tones).mid, 64.0, 0.0, 14.0, 386.0)?;
    paint(canvas, preset, tones.strong, 42.0, &tapered(&wave(PI, 0.0, 20.0, 70.0, 340.0)))
}

fn hold(at: (f32, f32), turns: f32) -> Vec<(f32, f32, f32)> {
    (0..=90).map(|i| {
        let a = i as f32 / 90.0 * turns * TAU;
        (at.0 + 2.0 * a.cos(), at.1 + 2.0 * a.sin(), 1.0)
    }).collect()
}

fn halftone(canvas: &mut Canvas, tones: &Tones) -> Result<(), String> {
    let shades = Shades::of(tones);
    let columns = ((layer_ui::SWATCH_FRAME[0] as f32 - 24.0) / 8.2).floor().max(1.0) as i32;
    for column in 0..=columns {
        let x = 12.0 + column as f32 * 8.2;
        for row in -4..=4 {
            let offset = row as f32 * 7.6;
            if offset.abs() > 31.0 * swell(x) - 2.0 { continue; }
            let color = if (row + column) % 2 == 0 { shades.dark } else { shades.mid };
            let y = centre(x) + offset;
            paint(canvas, Preset::GPen, color, 6.4, &[(x, y, 1.0), (x + 0.01, y, 1.0)])?;
        }
    }
    Ok(())
}

fn liquify(canvas: &mut Canvas, preset: Preset, tones: &Tones) -> Result<(), String> {
    halftone(canvas, tones)?;
    let along = |from: f32, to: f32| {
        let (from, to) = (sx(from), sx(to));
        even(&(0..=100).map(|i| { let x = from + (to - from) * i as f32 / 100.0; (x, centre(x)) }).collect::<Vec<_>>(), 1.0)
    };
    let paths = match preset {
        Preset::LiquifyPush => vec![tube_scrub(150.0, 370.0, 30.0, 20.0)],
        Preset::LiquifyTwirlClockwise | Preset::LiquifyTwirl | Preset::LiquifyPinch | Preset::LiquifyExpand =>
            vec![hold((sx(200.0), centre(sx(200.0))), 6.0), hold((sx(310.0), centre(sx(310.0))), 6.0)],
        Preset::LiquifyReconstruct => vec![],
        Preset::LiquifyEdge => vec![along(150.0, 370.0), along(150.0, 370.0)],
        _ => vec![along(150.0, 370.0)],
    };
    canvas.set_brush(brush(preset, 44.0, 1.0, tones.strong))?;
    for path in paths { trace(canvas, &path)?; }
    Ok(())
}

fn mark(canvas: &mut Canvas, tones: &Tones, points: &[(f32, f32)]) -> Result<(), String> {
    let halo = if tones.strong[0] > 0.5 { srgb(0x262626) } else { srgb(0xf4f4f4) };
    paint(canvas, Preset::GPen, halo, 5.5, &even(points, 1.0))?;
    paint(canvas, Preset::GPen, tones.strong, 2.5, &even(points, 1.0))
}

fn ring(canvas: &mut Canvas, tones: &Tones, at: (f32, f32), radius: f32, cross: bool) -> Result<(), String> {
    mark(canvas, tones, &(0..=72).map(|i| { let a = i as f32 / 72.0 * TAU; (at.0 + radius * a.cos(), at.1 + radius * a.sin()) }).collect::<Vec<_>>())?;
    if cross {
        for (dx, dy) in [(1.0, 0.0), (0.0, 1.0)] {
            mark(canvas, tones, &line((at.0 - 7.0 * dx, at.1 - 7.0 * dy), (at.0 + 7.0 * dx, at.1 + 7.0 * dy), 1.0))?;
        }
    }
    Ok(())
}

fn arrow(canvas: &mut Canvas, tones: &Tones, from: (f32, f32), to: f32) -> Result<(), String> {
    let mut x = from.0;
    while x + 6.0 < to - 6.0 {
        mark(canvas, tones, &line((x, from.1), (x + 6.0, from.1), 1.0))?;
        x += 11.0;
    }
    mark(canvas, tones, &[(to - 7.0, from.1 - 5.0), (to, from.1), (to - 7.0, from.1 + 5.0)])
}

fn graded(canvas: &mut Canvas, tones: &Tones) -> Result<(), String> {
    let (light, dark) = if tones.strong[0] > 0.5 { (0xb8b8b8u32, 0x5e5e5eu32) } else { (0xe2e2e2u32, 0x8e8e8eu32) };
    let mix = |t: f32| {
        let channel = |shift: u32| (((light >> shift) & 255) as f32 * (1.0 - t) + ((dark >> shift) & 255) as f32 * t) as u32;
        srgb(channel(16) << 16 | channel(8) << 8 | channel(0))
    };
    for k in 0..48 {
        let from = sx(14.0 + k as f32 * 7.75);
        let span = sx(10.0);
        let points: Vec<_> = (0..=8).map(|i| { let x = from + span * i as f32 / 8.0; (x, centre(x), swell(x).max(0.05)) }).collect();
        paint(canvas, Preset::GPen, mix(k as f32 / 47.0), 64.0, &points)?;
    }
    canvas.wait_idle()
}

fn retouch(canvas: &mut Canvas, preset: Preset, tones: &Tones) -> Result<(), String> {
    let flaw = if tones.strong[0] > 0.5 { srgb(0x161616) } else { srgb(0x2a2a2a) };
    match preset {
        Preset::CloneStamp => {
            let leaf: Vec<_> = (0..=60).map(|i| {
                let t = i as f32 / 60.0;
                (sx(26.0 + 110.0 * t), 66.0 - 46.0 * (t * PI * 0.85).sin() + 8.0 * t, (t * PI).sin().max(0.08).powf(0.55))
            }).collect();
            let shades = Shades::of(tones);
            paint(canvas, Preset::GPen, shades.dark, 44.0, &leaf)?;
            paint(canvas, Preset::GPen, shades.light, 4.0, &leaf[10..52].iter().map(|&(x, y, _)| (x, y + 2.0, 1.0)).collect::<Vec<_>>())?;
            let shift = sx(226.0);
            let copy = scrub(sx(250.0), sx(316.0), 10.0, 70.0, 6.0);
            canvas.engine.set_retouch(Some(layer_core::RetouchSource::Editing));
            canvas.engine.set_clone_source(layer_core::CloneSource { point: Some(Point { x: copy[0].0 - shift, y: copy[0].1 }), offset: Some([-shift, 0.0]), aligned: true, flip: [false; 2] });
            canvas.set_brush(brush(preset, 30.0, 1.0, tones.strong))?;
            trace(canvas, &copy)?;
            canvas.engine.set_retouch(None);
            let dst_x = sx(324.0);
            let src_x = dst_x - shift;
            ring(canvas, tones, (src_x, cy()), 17.0, true)?;
            ring(canvas, tones, (dst_x, cy()), 17.0, false)?;
            arrow(canvas, tones, (src_x + 23.0, cy()), dst_x - 23.0)
        }
        Preset::HealingBrush => {
            graded(canvas, tones)?;
            let scratch: Vec<_> = (0..=40).map(|i| { let x = sx(262.0 + 76.0 * i as f32 / 40.0); (x, centre(x) + 6.0 * ((x - sx(262.0)) / sx(18.0)).sin(), 1.0) }).collect();
            paint(canvas, Preset::GPen, flaw, 6.0, &scratch)?;
            let shift = sx(150.0);
            canvas.engine.set_retouch(Some(layer_core::RetouchSource::Editing));
            canvas.engine.set_clone_source(layer_core::CloneSource { point: Some(Point { x: shift, y: cy() }), offset: Some([-shift, 0.0]), aligned: true, flip: [false; 2] });
            canvas.set_brush(brush(preset, 34.0, 1.0, tones.strong))?;
            trace(canvas, &even(&(0..=40).map(|i| { let x = sx(256.0 + 50.0 * i as f32 / 40.0); (x, centre(x)) }).collect::<Vec<_>>(), 1.0))?;
            canvas.engine.set_retouch(None);
            let (src_x, dst_x) = (sx(160.0), sx(310.0));
            ring(canvas, tones, (src_x, centre(src_x)), 16.0, true)?;
            ring(canvas, tones, (dst_x, centre(dst_x)), 16.0, false)?;
            arrow(canvas, tones, (src_x + 22.0, cy()), dst_x - 22.0)
        }
        _ => {
            graded(canvas, tones)?;
            let spots = [(sx(128.0), -4.0, 13.0), (sx(212.0), 6.0, 12.0), (sx(288.0), -8.0, 10.0), (sx(346.0), 7.0, 13.0)];
            for (x, dy, size) in spots {
                let y = centre(x) + dy;
                paint(canvas, Preset::GPen, flaw, size, &[(x, y, 1.0), (x + 0.01, y, 1.0)])?;
            }
            canvas.engine.set_retouch(Some(layer_core::RetouchSource::Editing));
            canvas.set_brush(brush(preset, 34.0, 1.0, tones.strong))?;
            let (x, dy, _) = spots[0];
            let y = centre(x) + dy;
            trace(canvas, &[(x - 1.0, y, 1.0), (x, y, 1.0), (x + 1.0, y, 1.0)])?;
            canvas.engine.set_retouch(None);
            let (x, dy, _) = spots[1];
            ring(canvas, tones, (x, centre(x) + dy), 13.0, false)
        }
    }
}

fn staged(scene: impl FnOnce(&mut Canvas) -> Result<(), String>) -> Result<([u32; 2], Vec<u8>), Box<dyn Error>> {
    let mut canvas = Canvas::configured(layer_ui::SWATCH_FRAME, [0.0; 4])?;
    scene(&mut canvas)?;
    canvas.settled_rgba()
}

fn sample_stroke(preset: Preset, tones: &Tones) -> Result<([u32; 2], Vec<u8>), Box<dyn Error>> {
    let preview = layer_ui::BrushPreview::for_diameter(default_brush(preset).diameter);
    let mut canvas = Canvas::configured(layer_ui::PREVIEW_CANVAS, [0.0; 4])?;
    canvas.set_brush(brush(preset, preview.size, 1.0, tones.strong))?;
    let events = layer_ui::swatch_events(&preview, layer_ui::swatch_lean(canvas.engine.brush()));
    let (sequence, start) = (canvas.sequence, canvas.real_timestamp_ns);
    for (i, mut event) in events.iter().copied().enumerate() {
        event.sequence += sequence + 1;
        event.timestamp_ns += start;
        event.tool = ToolKind::Pen;
        (canvas.sequence, canvas.real_timestamp_ns) = (event.sequence, event.timestamp_ns);
        canvas.submit(&[event])?;
        if i % 8 == 0 || i + 1 == events.len() {
            canvas.draw()?;
        }
    }
    canvas.wait_idle()?;
    let (extent, rgba) = canvas.settled_rgba()?;
    Ok((layer_ui::SWATCH_FRAME, shrink(extent, &rgba, layer_ui::SWATCH_FRAME)))
}

fn shrink([width, height]: [u32; 2], rgba: &[u8], [to_width, to_height]: [u32; 2]) -> Vec<u8> {
    let (sw, sh) = (width as usize, height as usize);
    let (dw, dh) = (to_width as usize, to_height as usize);
    let (scale_x, scale_y) = (width as f32 / to_width as f32, height as f32 / to_height as f32);
    let mut out = Vec::with_capacity(dw * dh * 4);
    for y in 0..dh {
        let (y0, y1) = (y as f32 * scale_y, (y + 1) as f32 * scale_y);
        let (sy0, sy1) = (y0.floor() as usize, (y1.ceil() as usize).min(sh));
        for x in 0..dw {
            let (x0, x1) = (x as f32 * scale_x, (x + 1) as f32 * scale_x);
            let (sx0, sx1) = (x0.floor() as usize, (x1.ceil() as usize).min(sw));
            let mut sum = [0.0f32; 4];
            let mut weight_sum = 0.0f32;
            for sy in sy0..sy1 {
                let wy = ((sy as f32 + 1.0).min(y1) - (sy as f32).max(y0)).max(0.0);
                for sx in sx0..sx1 {
                    let wx = ((sx as f32 + 1.0).min(x1) - (sx as f32).max(x0)).max(0.0);
                    let w = wx * wy;
                    let at = (sy * sw + sx) * 4;
                    let alpha = f32::from(rgba[at + 3]) / 255.0;
                    for channel in 0..3 {
                        sum[channel] += layer_core::color::srgb_decode(f32::from(rgba[at + channel]) / 255.0) * alpha * w;
                    }
                    sum[3] += alpha * w;
                    weight_sum += w;
                }
            }
            let alpha = if weight_sum > 0.0 { sum[3] / weight_sum } else { 0.0 };
            for channel in 0..3 {
                let linear = if sum[3] > 0.0 { sum[channel] / sum[3] } else { 0.0 };
                out.push((layer_core::color::srgb_encode(linear) * 255.0).round() as u8);
            }
            out.push((alpha * 255.0).round() as u8);
        }
    }
    out
}

use layer_color::photo::{DecodeLimits, read_photo_detailed_with_cancel};
use layer_core::{
    Editor,
    authored::OccurrenceContent,
    color::{SampleDepth, source::SourceChannels},
};
use layer_psd::{
    PsdImportLimits, ReportGroup, import_psd_flattened_image_from_reader, import_psd_reader,
};
use layer_render_wgpu::{WgpuRasterizer, snapshot::CaptureControl};
use layer_ui::ExportRecipe;
use std::{
    collections::BTreeMap,
    fs::File,
    io::Cursor,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::AtomicBool,
};

fn decode_png_rgba8(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let cancel = AtomicBool::new(false);
    let limits = DecodeLimits {
        source_bytes: 128 << 20,
        codec_bytes: 128 << 20,
        dimension: 16_384,
    };
    let source = read_photo_detailed_with_cancel(Cursor::new(bytes), limits, &cancel)?.source;
    let [w, h] = source.extent;
    let channels = source.interpretation.channels;
    let ch_count = channels.count();
    let depth = source.interpretation.depth;
    let mut rows = source.rows();
    let mut row_buf = vec![0u8; source.row_bytes()];
    let mut out = vec![0u8; (w as usize) * (h as usize) * 4];
    for y in 0..h {
        rows.read(y, &mut row_buf)?;
        let sample = |idx: usize| -> u8 {
            match depth {
                SampleDepth::U8 => row_buf[idx],
                SampleDepth::U16 => (u16::from_le_bytes([row_buf[2 * idx], row_buf[2 * idx + 1]]) >> 8) as u8,
                _ => 0,
            }
        };
        for x in 0..w as usize {
            let b = x * ch_count;
            let d = (y as usize * w as usize + x) * 4;
            let (r, g, bl, a) = match channels {
                SourceChannels::Rgb => (sample(b), sample(b + 1), sample(b + 2), 255),
                SourceChannels::Rgba => (sample(b), sample(b + 1), sample(b + 2), sample(b + 3)),
                SourceChannels::Gray => {
                    let v = sample(b);
                    (v, v, v, 255)
                }
                SourceChannels::GrayAlpha => {
                    let v = sample(b);
                    (v, v, v, sample(b + 1))
                }
                SourceChannels::Cmyk => (0, 0, 0, 255),
            };
            out[d] = r;
            out[d + 1] = g;
            out[d + 2] = bl;
            out[d + 3] = a;
        }
    }
    Ok((w, h, out))
}

fn check_alpha(label: &str, a: &[u8], b: &[u8], tolerance: u8, max_fraction: f64) -> Result<(), String> {
    if a.len() != b.len() {
        return Err(format!("{label}: buffer sizes differ ({} vs {})", a.len(), b.len()));
    }
    let pixels = a.len() / 4;
    let mut sum_abs = 0u64;
    let mut max_diff = 0u8;
    let mut over_tol = 0usize;
    for (pa, pb) in a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0.iter()) {
        let d = pa[3].abs_diff(pb[3]);
        sum_abs += u64::from(d);
        max_diff = max_diff.max(d);
        if d > tolerance {
            over_tol += 1;
        }
    }
    let fraction = over_tol as f64 / pixels.max(1) as f64;
    let mae = sum_abs as f64 / pixels.max(1) as f64;
    println!(
        "{label}_alpha: pixels={pixels} MAE={mae:.3} max_diff={max_diff} >{tolerance}:{over_tol} ({:.4}%)",
        fraction * 100.0,
    );
    if fraction > max_fraction {
        return Err(format!(
            "{label}: alpha fraction {fraction:.6} exceeds allowed {max_fraction:.6} (tolerance {tolerance})"
        ));
    }
    Ok(())
}

fn run_visual_compare(
    reference: &Path,
    candidate: &Path,
    out_dir: &Path,
    channel_tolerance: u8,
    allowed_fraction: f64,
) -> Result<(), String> {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/visual/compare.py");
    let status = Command::new("python3")
        .arg(&script)
        .arg(reference)
        .arg(candidate)
        .arg("--output")
        .arg(out_dir)
        .arg("--channel-tolerance")
        .arg(channel_tolerance.to_string())
        .arg("--allowed-different-fraction")
        .arg(format!("{allowed_fraction:.6}"))
        .status()
        .map_err(|e| format!("failed to run {}: {e}", script.display()))?;
    if !status.success() {
        return Err(format!(
            "visual RGB comparison failed (status={status}, tolerance={channel_tolerance}, allowed_fraction={allowed_fraction})"
        ));
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut positional = Vec::new();
    let mut channel_tolerance = 2u8;
    let mut allowed_fraction = 0.03f64;
    let mut alpha_tolerance = 2u8;
    let mut allowed_alpha_fraction = 0.01f64;
    let mut compare_out: Option<PathBuf> = None;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--channel-tolerance" => {
                channel_tolerance = args.next().ok_or("missing --channel-tolerance value")?.parse()?;
            }
            "--allowed-different-fraction" => {
                allowed_fraction = args.next().ok_or("missing --allowed-different-fraction value")?.parse()?;
            }
            "--alpha-tolerance" => {
                alpha_tolerance = args.next().ok_or("missing --alpha-tolerance value")?.parse()?;
            }
            "--allowed-alpha-fraction" => {
                allowed_alpha_fraction = args.next().ok_or("missing --allowed-alpha-fraction value")?.parse()?;
            }
            "--compare-out" => {
                compare_out = Some(PathBuf::from(args.next().ok_or("missing --compare-out value")?));
            }
            _ => positional.push(PathBuf::from(arg)),
        }
    }

    let clip_path = positional
        .first()
        .cloned()
        .ok_or("usage: clip_qualify <sample.clip> [reference.png] [out.png] [--channel-tolerance N] [--allowed-different-fraction F]")?;
    let ref_path = positional.get(1).cloned();
    let out_path = positional.get(2).cloned();

    let source_name = clip_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("sample.clip");
    let limits = PsdImportLimits::default();
    let cancel = AtomicBool::new(false);

    let file = File::open(&clip_path)?;
    let outcome = import_psd_reader(file, source_name, &limits, &cancel)?;
    let mut flat_file = File::open(&clip_path)?;
    let flattened = import_psd_flattened_image_from_reader(&mut flat_file, &limits, &cancel)?;

    let comp = outcome.document.composition();
    let mut paint_count = 0usize;
    let mut stack_count = 0usize;
    let mut effect_count = 0usize;
    let mut mask_count = 0usize;
    for (_, _, occ) in outcome.document.artwork.occurrences.iter() {
        match occ.content {
            OccurrenceContent::Paint(_) => paint_count += 1,
            OccurrenceContent::Stack(_) => stack_count += 1,
            OccurrenceContent::Effect(_) => effect_count += 1,
            _ => {}
        }
        if occ.mask.is_some() {
            mask_count += 1;
        }
    }
    println!(
        "imported {}: {}x{} resolution={:?} occurrences={} (paint={}, groups={}, effects={}, masks={})",
        source_name,
        comp.size[0],
        comp.size[1],
        comp.resolution,
        outcome.document.artwork.occurrences.len(),
        paint_count,
        stack_count,
        effect_count,
        mask_count,
    );
    println!(
        "flattened_preview={}x{} saved_composite={} report_not_imported={} report_converted={} labels={}",
        flattened.image.extent[0],
        flattened.image.extent[1],
        outcome.saved_composite.is_some(),
        outcome.report.items_in(ReportGroup::NotImported).count(),
        outcome.report.items_in(ReportGroup::Converted).count(),
        outcome.report.extras.labels,
    );

    let mut kind_counts: BTreeMap<String, usize> = BTreeMap::new();
    for item in &outcome.report.items {
        *kind_counts.entry(format!("{:?}", item.kind)).or_default() += 1;
    }
    for (kind, count) in &kind_counts {
        println!("  report {count}x {kind}");
    }

    let color = comp.color;
    let editor = Editor::new(outcome.document);
    let capture = editor
        .capture(1, Default::default())
        .map_err(|e| format!("capture failed: {e}"))?;
    let rasterizer = WgpuRasterizer::new_native_headless(color)
        .map_err(|e| format!("headless GPU failed: {e:?}"))?;
    let gpu = rasterizer.snapshot_gpu();
    let recipe = ExportRecipe::web_share();
    let (rendered_png, clipped) = layer_host::export::write_capture_to_bytes(
        &gpu,
        capture,
        &recipe,
        CaptureControl::default(),
    )
    .map_err(|e| format!("render export failed: {e:?}"))?;
    println!("rendered_png={} bytes clipped_channels={clipped}", rendered_png.len());

    let temp_dir = std::env::temp_dir().join(format!("capy-clip-qualify-{}", std::process::id()));
    let owned_temp = compare_out.is_none();
    let compare_dir = compare_out.unwrap_or_else(|| temp_dir.clone());
    std::fs::create_dir_all(&compare_dir)?;
    let candidate_path = out_path.unwrap_or_else(|| compare_dir.join("rendered.png"));
    std::fs::write(&candidate_path, &rendered_png)?;

    let mut compare_result: Result<(), String> = Ok(());
    if let Some(ref_png_path) = ref_path {
        let ref_bytes = std::fs::read(&ref_png_path)?;
        let (rw, rh, rendered_rgba) = decode_png_rgba8(&rendered_png)?;
        let (ew, eh, ref_rgba) = decode_png_rgba8(&ref_bytes)?;
        if (rw, rh) != (ew, eh) {
            compare_result = Err(format!("dimensions differ: {rw}x{rh} vs {ew}x{eh}"));
        } else {
            let rgb_res = run_visual_compare(
                &ref_png_path,
                &candidate_path,
                &compare_dir,
                channel_tolerance,
                allowed_fraction,
            );
            let alpha_res = check_alpha(
                "rendered_vs_reference",
                &rendered_rgba,
                &ref_rgba,
                alpha_tolerance,
                allowed_alpha_fraction,
            );
            compare_result = rgb_res.and(alpha_res);
        }
    }

    if owned_temp {
        let _ = std::fs::remove_dir_all(&temp_dir);
    }
    compare_result?;
    Ok(())
}

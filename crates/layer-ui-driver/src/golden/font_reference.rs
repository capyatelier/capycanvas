#[path = "../../../../tools/visual/parity_font.rs"]
mod spec;

use ctk_headless::OffscreenSurface;
use ctk_render::{CompositorDriver, SurfaceColorSpace, UiRenderer};
use ctk_runtime::platform::GpuBackendFactory;
use ctk_scene::{DrawCmd, EffectId, Radii, Rect, SceneTransaction, ShapeKind, Size, TextRun, TransformId};
use layer_ui_owner::capy_app::CapyGpuFactory;
use parley::{FontFamily, FontFamilyName, FontWeight, GenericFamily, LayoutContext, StyleProperty};
use parley::fontique::{Collection, CollectionOptions};
use std::{path::Path, sync::Arc};

pub use spec::capture_only as with_private_target;

pub fn capture(out: &Path, run_id: &str, theme: &str, scale: u32) {
    let factory = CapyGpuFactory(layer_linux_common::canvas::platform());
    let gpu = factory.create_headless(&factory.create_instance()).expect("native calibration GPU");
    let format = wgpu::TextureFormat::Bgra8Unorm;
    let mut renderer = UiRenderer::new(&gpu.device, &gpu.queue, format, SurfaceColorSpace::Srgb, None);
    let store = ctk::style::text_measure::shared_resident_fonts();
    store.wait_until_ready();
    let (mut fonts, _, _) = store.snapshot_font_context();
    let mut layout_context = LayoutContext::<()>::new();
    let spec = spec::Spec::load();
    let [w, h] = spec.size().map(|v| v as f32);
    let [cell_w, cell_h] = spec.cell.map(|v| v as f32);
    let mut scene = SceneTransaction::empty(Size::new(w, h), scale as f32);
    let list = Arc::make_mut(&mut scene.display_list);
    let (background, foreground) = spec::colours(theme);
    let solid = |value: u8| {
        let c = f32::from(value) / 255.0;
        [c, c, c, 1.0]
    };
    list.push(DrawCmd::QuadSdf {
        rect: Rect::new(0.0, 0.0, w, h), radii: Radii::uniform(0.0), shape: ShapeKind::Squircle,
        fill: solid(background), border_color: [0.0; 4], border_width: 0.0,
        transform: TransformId::ROOT, clip: None, effect: EffectId::ROOT,
    });
    let mut selected = Collection::new(CollectionOptions { shared: false, system_fonts: false });
    let mut instances = Vec::new();
    let mut samples: Vec<_> = spec.styles.iter().enumerate().map(|(row, &[units, weight])| {
        let size = units as f32 / spec::UNITS as f32;
        let families = [FontFamilyName::Generic(GenericFamily::SansSerif), FontFamilyName::Generic(GenericFamily::Emoji)];
        let mut shape = |text: &str| {
            let mut builder = layout_context.ranged_builder(&mut fonts, text, scale as f32, true);
            builder.push_default(StyleProperty::FontFamily(FontFamily::List(families[..].into())));
            builder.push_default(StyleProperty::FontSize(size));
            builder.push_default(StyleProperty::FontWeight(FontWeight::new(weight as f32)));
            let mut layout = builder.build(text);
            layout.break_all_lines(None);
            layout
        };
        let layout = shape("A");
        let line = layout.lines().next().unwrap();
        let first = line.runs().next().unwrap();
        let face = first.font();
        let registered = selected.register_fonts(face.data.clone(), None);
        let family = registered.first().and_then(|entry| selected.family_name(entry.0));
        let coords = first.normalized_coords();
        let fingerprint = spec::sha256(face.data.as_ref());
        instances.push((units, fingerprint.clone(), face.index, coords.to_vec()));
        let mut verified = String::new();
        for (index, glyph) in spec.glyphs.chars().enumerate() {
            let mut buffer = [0; 4];
            let text = glyph.encode_utf8(&mut buffer);
            let layout = shape(text);
            let line = layout.lines().next().unwrap();
            let mut runs = line.runs();
            if let Some(run) = runs.next() && runs.next().is_none() && run.font() == face &&
                run.normalized_coords() == coords && run.synthesis() == first.synthesis() {
                let mut glyphs = run.clusters().flat_map(|cluster| cluster.glyphs());
                if glyphs.next().is_some_and(|g| g.id != 0) && glyphs.all(|g| g.id != 0) {
                    verified.push(glyph);
                }
            }
            let [x, y] = spec.origin(row, index).map(|v| v as f32);
            list.push(DrawCmd::TextRun(TextRun::new(
                text.to_owned(), Rect::new(x, y - line.metrics().baseline / scale as f32, cell_w, cell_h),
                size, solid(foreground), TransformId::ROOT, None, EffectId::ROOT,
            ).with_weight(weight as f32)));
        }
        spec::FontFace {
            family: family.map(str::to_owned), sha256: Some(fingerprint), verified_chars: verified,
            resolved_style: family == Some(spec.family.as_str()) && face.index == 0 &&
                !face.data.as_ref().starts_with(b"ttcf") && !first.synthesis().embolden() && first.synthesis().skew().is_none(),
        }
    }).collect();
    for (index, sample) in samples.iter_mut().enumerate() {
        if instances.iter().enumerate().any(|(i, other)| i != index && other == &instances[index]) {
            sample.resolved_style = false;
        }
    }
    renderer.set_font_context(fonts);
    let mut driver = CompositorDriver::new(&gpu.device, &gpu.queue, renderer);
    let extent = spec.size().map(|side| side * scale);
    let mut target = OffscreenSurface::new(format, wgpu::TextureUsages::empty());
    let view = target.configure(&gpu.device, extent).create_view(&Default::default());
    driver.render(&gpu.device, &gpu.queue, &view, extent, 0, None, Some(&scene));
    let frame = target.snapshot(&gpu.device, &gpu.queue, Vec::new()).expect("CTK calibration frame");
    super::write_png(&out.join(spec::PNG), extent, &frame.readback_bgra8()).expect("write CTK calibration PNG");
    spec.receipt(out, run_id, ("gpu", "sans-serif"), theme, scale, samples);
}

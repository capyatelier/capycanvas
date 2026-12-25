use layer_core::SourceTarget;
use layer_render::{CanvasRenderer, FramePacket, HostImage, WetStatus, BrushStampRequest};
use layer_ui::brush_pack::{BrushArchiveManifest, ImportPackFilePlan};
use layer_ui::{UiAction, UiSession};
type Field = (&'static str,f64);

fn source(fields: &[Field]) -> Vec<Field> {
    let mut values = vec![
        ("minSize", 0.), ("maxSize", 0.25), ("paintSize", 1.), ("paintOpacity", 1.),
        ("plotSpacingVersion", 1.), ("plotSpacing", 0.1), ("dynamicsPressureSize", 0.),
        ("dynamicsPressureOpacity", 0.), ("plotSmoothing", 0.), ("shapeRoundness", 1.),
        ("shapeOrientation", 1.),
    ];
    values.retain(|(name, _)| !fields.iter().any(|f| f.0 == *name));
    values.extend_from_slice(fields);
    values
}

#[derive(Default)]
struct Trace {
    card: Option<BrushStampRequest>,
}

impl CanvasRenderer for Trace {
    type Error = std::convert::Infallible;
    fn wet_status(&mut self) -> WetStatus { WetStatus::default() }
    fn end_wash(&mut self, _: SourceTarget, _: layer_core::raster::RasterIdentity) {}
    fn set_display_rate(&mut self, _: u32) {}
    fn resize_surface(&mut self, _: u32, _: u32) -> Result<(), Self::Error> { Ok(()) }
    fn prepare_asset(&mut self, _: &layer_core::AssetId, _: HostImage<'_>) -> Result<(), Self::Error> { Ok(()) }
    fn release_asset(&mut self, _: &layer_core::AssetId) {}
    fn request_brush_stamp(&mut self, _: u64, request: &layer_render::BrushStampRequest) -> Result<bool, Self::Error> {
        self.card = Some(request.clone());
        Ok(true)
    }
    fn submit(&mut self, _:FramePacket<'_>) -> Result<(), Self::Error> { Ok(()) }
}

fn document() -> layer_core::Document {
    layer_core::Document::new(layer_core::authored::PortableId::random(), 512, 256,
        layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() })
}

fn imported(fields: &[Field], files: &[(&str, &[u8])]) -> BrushArchiveManifest {
    use super::{BrushJobBudget, build_procreate_archive, build_zip, read_brush_file};
    use std::{io::Cursor, sync::atomic::AtomicBool};
    let archive = build_procreate_archive(|b| {
        let mut args: Vec<_> = source(fields).into_iter().map(|(k,v)| (k, super::super::plist::Value::Real(v))).collect();
        args.push(("name", b.string("Preview")));
        args
    }, 100_000);
    let members: Vec<_> = [("Brush.archive",archive.as_slice())].into_iter().chain(files.iter().copied())
        .map(|(k,v)| (k,v,0,v.len() as u64)).collect();
    let raw = build_zip(&members);
    read_brush_file(&mut Cursor::new(&raw), "Card.brush", None,
        &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).unwrap().manifest
}

fn library(manifest: BrushArchiveManifest) -> (UiSession<Trace>, u32) {
    use layer_ui::{BrushLibraryOp, Localizer, Platform, ToolMemory, ToolSlotMemory, UiLanguage};
    let mut memory = ToolMemory::default();
    let mut slots = ToolSlotMemory::default();
    let localizer = Localizer::shared(UiLanguage::English);
    let files = vec![ImportPackFilePlan { manifest, source_name: "Card.brush".into(), notes: vec![] }];
    BrushLibraryOp::ImportPack { files, skipped: vec![] }.apply(&mut memory, &mut slots, &localizer).unwrap();
    let id = memory.own_brush_uids().next().unwrap().0;
    let mut session = UiSession::new(Trace::default(), document(), [512,256], Platform::Gtk).unwrap();
    session.apply_tools_reload(memory, slots).unwrap();
    (session, id)
}

fn card(session: &mut UiSession<Trace>, id: u32) -> BrushStampRequest {
    assert!(session.brush_swatch(id,None).unwrap().is_none());
    let request = session.renderer_mut().card.take().unwrap();
    assert!(session.brush_swatch(id,None).unwrap().is_none());
    assert!(session.renderer_mut().card.is_none(), "identical pending request resubmitted");
    request
}

fn swatch(fields: &[Field], files: &[(&str, &[u8])]) -> BrushStampRequest {
    let (mut session, id) = library(imported(fields, files));
    card(&mut session, id)
}

#[test]
fn the_size_shown_for_an_imported_brush_is_the_size_it_paints() {
    use super::procreate_strokes::{draw, path};
    let manifest = imported(&[("maxSize", 1.), ("minSize", 0.05), ("plotSpacing", 0.)], &[]);
    let mut earlier = manifest.clone();
    earlier.brushes[0].options.as_mut().unwrap().spacing_caps_size = true;
    let largest = layer_core::tip_unit_px(true);
    let mut cards = Vec::new();
    for (manifest, expected) in [(manifest, [4., 300., 1000., 2048.]), (earlier, [12.8 * layer_core::ANALYTIC_UNIT_SCALE, largest, largest, largest])] {
        let (mut session, id) = library(manifest);
        cards.push(card(&mut session, id).dabs);
        session.dispatch(UiAction::SelectBrush { id }).unwrap();
        for (asked, expected) in [4., 300., 1000., 2048.].into_iter().zip(expected) {
            session.dispatch(UiAction::SetBrushSize { value: asked }).unwrap();
            let shown = session.state().brush.diameter;
            assert!((shown - expected).abs() < 1e-3, "asked {asked}, shown {shown}, expected {expected}");
            assert_eq!(session.state().tool_settings.iter().find(|s| s.id == "size").unwrap().value, shown);
            let dabs = draw(session.engine().configured_brush(), &path(&[(0., 0), (40., 40_000)]));
            assert!(dabs.iter().all(|dab| (dab.radii[0] * 2. - shown).abs() < 1e-2), "asked {asked}, shown {shown}, painted {}", dabs[0].radii[0] * 2.);
        }
    }
    assert_eq!(cards[0], cards[1]);
}

#[test]
fn dense_imported_card_reaches_the_renderer() {
    use std::time::{Duration,Instant};
    let mut failures = Vec::new();
    for (i,(wet,mix,spacing)) in [
        (false,0.,0.05), (false,0.45,0.5), (true,0.45,0.5),
        (false,0.45,0.05), (true,0.45,0.05),
    ].into_iter().enumerate() {
        let mut gpu = layer_render_wgpu::WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let b = swatch(&[("maxSize",0.0625),("previewSize",0.3),("plotSpacing",spacing),
            ("shapeCount",0.2),("dynamicsMix",mix),("dynamicsWetAccumulation",0.6),
            ("previewWetMixEnabled",f64::from(wet))], &[]);
        let deadline = Instant::now()+Duration::from_secs(45);
        let answer = loop {
            match gpu.request_brush_stamp(500+i as u64,&b) {
                Ok(false) => { assert!(Instant::now()<deadline); std::thread::yield_now(); },
                other => break other,
            }
        };
        let active = b.style.stamp_wet_mix();
        eprintln!("case {i} wet={wet} mix={mix} active={active} dabs={} spacing={} pull={} dilution={} submit={answer:?}",
            b.dabs.len(),b.style.spacing,b.style.wet_mix.pull,b.style.wet_mix.dilution);
        if answer.is_err() { failures.push(i); }
    }
    assert!(failures.is_empty(),"rejected imported preview cases {failures:?}");
}

#[test]
fn preview_transport_off_is_dry_even_with_pull() {
    let b = swatch(&[("maxSize",0.0625),("previewSize",0.3),("plotSpacing",0.5),
        ("shapeCount",0.2),("dynamicsMix",0.45),("dynamicsWetAccumulation",0.6),
        ("previewWetMixEnabled",0.)], &[]);
    assert!(!b.style.stamp_wet_mix(),"active {:?}",b.style.wet_mix);
}

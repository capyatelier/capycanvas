pub(super) use layer_core::{
    BrushSnapshot, OrderedStrokeContext, Point, SourceTarget, Stroke, StrokeId,
    StrokePoint, StrokeTool, authored::PaintHandle, color::RgbSpace,
};
pub(super) use layer_engine::{DabGenerator, PenPhase, SampleFlags, ToolKind};
pub(super) use layer_render::{Dab, DabBatchKind};
use layer_engine::{CanvasEngine, InstantFeedbackConfig, PenEvent, ViewTransform, input_queue};
use layer_render::{CanvasRenderer, FramePacket, HostImage, ViewState, WetStatus};

pub(super) type Field = (&'static str, f64);
pub(super) type Curve<'a> = (&'static str, &'a [(f64, f64)]);

pub(super) fn source(fields: &[Field]) -> Vec<Field> {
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

pub(super) fn mask() -> Vec<u8> {
    layer_core::tip_masks::encode_tip_png(8, 8, &[255; 64]).unwrap()
}

pub(super) fn import(fields: &[Field], curves: &[Curve<'_>]) -> BrushSnapshot {
    let shape = mask();
    let pack = super::procreate_brush_with_curves(source(fields), curves, &[("Shape.png", &shape)]);
    let b = pack.to_snapshot().unwrap();
    assert!(b.is_stamp());
    b
}

pub(super) fn brush(fields: &[Field]) -> BrushSnapshot {
    import(fields, &[])
}

pub(super) fn point(x: f32, y: f32, p: f32, micros: u32) -> StrokePoint {
    StrokePoint {
        position: Point { x, y }, pressure: p, elapsed_micros: micros, tilt: [0.; 2], twist: 0.,
    }
}

pub(super) fn path(samples: &[(f32, u32)]) -> Vec<StrokePoint> {
    samples.iter().map(|&(x, t)| point(64.5 + x, 64.5, 1., t)).collect()
}

pub(super) fn stroke(
    b: &BrushSnapshot, ctx: OrderedStrokeContext, tool: StrokeTool, points: &[StrokePoint],
) -> Stroke {
    let mut s = Stroke::new(
        StrokeId(31), SourceTarget::Paint(PaintHandle::from_index(1)), tool, b.clone(), points.to_vec(),
    ).unwrap();
    s.pen_up = true;
    s.ordered_context = Some(ctx);
    s
}

pub(super) fn replay(s: &Stroke) -> Vec<Dab> {
    let mut d = Vec::new();
    DabGenerator::generate(s, RgbSpace::Srgb, &mut d);
    d
}

pub(super) fn draw(b: &BrushSnapshot, points: &[StrokePoint]) -> Vec<Dab> {
    replay(&stroke(b, OrderedStrokeContext::default(), StrokeTool::Brush, points))
}

pub(super) fn near(x: f32, y: f32) {
    assert!((x - y).abs() <= 0.000_2, "actual {x}, expected {y}");
}

pub(super) fn alpha(d: &Dab) -> f32 {
    d.color_rgba_linear[3] * d.flow
}

#[derive(Default)]
pub(super) struct Trace {
    pub real: Vec<Dab>,
    pub preview: Vec<Dab>,
    pub largest: usize,
    pub ends: usize,
    pub replacements: usize,
    pub frames: usize,
    pub stroke_id: Option<StrokeId>,
    pub card: Option<layer_render::BrushStampRequest>,
    pub cuts: Vec<(usize, usize, f32)>,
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
    fn submit(&mut self, p: FramePacket<'_>) -> Result<(), Self::Error> {
        if p.commit_rasters {
            for root in p.scene.artwork().paint.iter().map(|(_, _, item)| &item.raster)
                .chain(p.stamp_publication.into_iter().map(|(_, root)| root))
            {
                if root.try_data().is_none() {
                    use layer_core::raster::*;
                    let desc = RasterPlane::Color.descriptor(self.document_color());
                    let bytes = vec![1; desc.byte_len([TILE_SIZE; 2]).unwrap()];
                    let tile = RasterTile::backed(TileBlob::encode(desc, &bytes).unwrap());
                    let mut data = RasterData::default();
                    data.tiles.insert(TileKey { plane: RasterPlane::Color, coordinate: [0, 0] }, tile);
                    root.publish(Ok(data)).unwrap();
                }
            }
        }
        self.frames += 1;
        self.largest = self.largest.max(p.dabs.len());
        self.preview.clear();
        for b in p.dab_batches {
            let i = b.first_dab as usize;
            let dabs = &p.dabs[i..i + b.dab_count as usize];
            match b.kind {
                DabBatchKind::Persistent => {
                    self.stroke_id = Some(b.stroke_id);
                    if b.stroke_start && !self.real.is_empty() {
                        self.replacements += 1;
                        self.real.clear();
                    }
                    self.real.extend_from_slice(dabs);
                    self.ends += usize::from(b.stroke_end);
                }
                DabBatchKind::Preview => self.preview.extend_from_slice(dabs),
                DabBatchKind::RasterOperation(_) => {}
            }
        }
        let tip = self.preview.last().or(self.real.last()).map_or(0., |d| d.radii[0]);
        self.cuts.push((self.real.len(), self.preview.len(), tip));
        Ok(())
    }
}

pub(super) fn document() -> layer_core::Document {
    layer_core::Document::new(layer_core::authored::PortableId::random(), 512, 256,
        layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() })
}

pub(super) fn view() -> ViewState {
    ViewState { width_px: 512, height_px: 256, document_to_surface: [1., 0., 0., 1., 0., 0.] }
}

pub(super) fn event(i: usize, sample: StrokePoint, phase: PenPhase, pointer: ToolKind) -> PenEvent {
    PenEvent {
        device_id: 1, sequence: i as u64 + 1, timestamp_ns: 1_000_000_000 + u64::from(sample.elapsed_micros) * 1000,
        view_revision: 0, surface_position: sample.position, pressure: sample.pressure, tilt_radians: sample.tilt,
        twist_radians: sample.twist, distance: 0., phase, tool: pointer, flags: SampleFlags::PRIMARY,
    }
}

pub(super) fn stream(
    b: &BrushSnapshot, points: &[StrokePoint], cadence: usize, predict: bool, cancel: bool, pointer: ToolKind,
) -> (Trace, usize) {
    let (mut input, consumer) = input_queue(1024);
    let mut engine = CanvasEngine::new(
        Trace::default(), document(), consumer, view(), ViewTransform::IDENTITY,
    ).unwrap();
    engine.set_brush(b.clone()).unwrap();
    engine.set_instant_feedback(InstantFeedbackConfig {
        enabled: predict, use_platform_prediction: predict, ..Default::default()
    }).unwrap();
    let last = points.len() - 1;
    for (i, &s) in points.iter().enumerate() {
        let phase = if i == 0 { PenPhase::Down } else if i == last {
            if cancel { PenPhase::Cancel } else { PenPhase::Up }
        } else { PenPhase::Move };
        let real = event(2*i, s, phase, pointer);
        input.push(real).unwrap();
        if predict && i < last && i % 3 != 2 {
            let mut p = event(2*i+1, s, PenPhase::Move, pointer);
            p.surface_position.y += 65.;
            p.timestamp_ns += 2_000_000;
            p.flags = SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::PREDICTED.0);
            input.push(p).unwrap();
        }
        if (i+1).is_multiple_of(cadence) || i == last {
            engine.render_frame_at(real.timestamp_ns + 2_000_000).unwrap();
        }
    }
    for _ in 0..512 {
        if !engine.has_pending_input() && !engine.has_pending_document_edits() && !engine.has_active_stroke() { break; }
        engine.render_frame().unwrap();
    }
    assert!(!engine.has_active_stroke() && !engine.has_pending_input() && !engine.has_pending_document_edits());
    let undo = engine.undo_len();
    (std::mem::take(engine.backend_mut()), undo)
}

pub(super) fn reversal() -> Vec<StrokePoint> {
    (0..=96).map(|i| {
        let x = if i < 60 { 60. + 5. * i as f32 } else { 360. - 4. * (i-60) as f32 };
        let y = if i < 60 { 64. } else { 64. + 2. * (i-60) as f32 };
        point(x, y, 0.3 + 0.6 * ((i % 17) as f32 / 16.), i * 5000)
    }).collect()
}

pub(super) fn restored(b: &BrushSnapshot) -> BrushSnapshot {
    serde_json::from_slice(&serde_json::to_vec(b).unwrap()).unwrap()
}

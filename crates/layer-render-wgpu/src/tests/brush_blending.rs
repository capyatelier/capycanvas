//! How dabs lay over paint follows the document's Blending: soft edges and
//! opacity build up on encoded values in Perceptual documents, checked against
//! a CPU reference, and a brush blend mode equals the layer blend mode.
use super::*;
use layer_core::color::{DocumentColor, RgbSpace, SampleDepth};
use layer_core::{BlendSpace, BrushBlendMode, Document, LayerBlend, StrokeId, authored::{Artwork, SourceTarget}};

const EXTENT: [u32; 2] = [128, 128];
const WHITE: [f32; 4] = [1.; 4];

pub(super) struct Canvas {
    pub(super) r: WgpuRasterizer,
    document: Document,
    pub(super) base: SourceTarget,
    over: Option<SourceTarget>,
    space: BlendSpace,
    strokes: u64,
    extent: [u32;2],
}

impl Canvas {
    pub(super) fn new(color: DocumentColor, space: BlendSpace, blend: Option<LayerBlend>) -> Self {
        Self::at(color,space,blend,EXTENT)
    }

    pub(super) fn at(color:DocumentColor,space:BlendSpace,blend:Option<LayerBlend>,extent:[u32;2])->Self {
        let mut artwork = Artwork::new(extent).unwrap();
        let composition = artwork.compositions.get_mut(artwork.root).unwrap();
        composition.color = color;
        composition.blend = space;
        let over = blend.map(|blend| {
            let (owner, target) = crate::test_support::add_paint(&mut artwork, "Blend", extent);
            artwork.occurrences.get_mut(owner).unwrap().blend = blend;
            target
        });
        let (_, base) = crate::test_support::add_paint(&mut artwork, "Paint", extent);
        let document = Document::from_artwork(artwork).unwrap();
        let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
        crate::test_support::submit_ready(&mut r, FramePacket { reset_layers: true, blend_space: space, ..packet(document.scene(), extent) }).unwrap();
        Self { r, document, base, over, space, strokes: 0, extent }
    }

    pub(super) fn paint(&mut self, target: SourceTarget, mut style: DabStyle, dab: Dab) {
        style.blend_space = self.space;
        self.strokes += 1;
        let damage = Rect { min: Point { x: 0., y: 0. }, max: Point { x: self.extent[0] as f32, y: self.extent[1] as f32 } };
        let batch = DabBatch { stroke_id: StrokeId(self.strokes), ..crate::test_support::dab_batch(target, style, damage) };
        crate::test_support::submit_settled(&mut self.r, FramePacket { dabs: &[dab], dab_batches: &[batch], blend_space: self.space, ..packet(self.document.scene(), self.extent) });
    }

    pub(super) fn stroke(&mut self, id: u64, brush: &layer_core::BrushSnapshot, dabs: &[Dab], chunk: usize, erase: bool) {
        if dabs.is_empty() {return;}
        let style=DabStyle::for_brush(brush,if erase {layer_core::StrokeTool::Eraser} else {layer_core::StrokeTool::Brush});
        self.styled_stroke(id,style,dabs,chunk);
    }

    pub(super) fn styled_stroke(&mut self,id:u64,mut style:DabStyle,dabs:&[Dab],chunk:usize) {
        style.blend_space=self.space;
        for (i,contacts) in dabs.chunks(chunk).enumerate() {
            let damage=contacts.iter().fold(Rect::EMPTY,|r,d|r.union(d.bounds()));
            let batch=DabBatch {stroke_id:StrokeId(id),dab_count:contacts.len() as u32,
                stroke_start:i==0,stroke_end:(i+1)*chunk>=dabs.len(),
                ..crate::test_support::dab_batch(self.base,style.clone(),damage)};
            crate::test_support::submit_ready(&mut self.r, FramePacket {dabs:contacts,dab_batches:std::slice::from_ref(&batch),
                blend_space:self.space,..packet(self.document.scene(),self.extent)}).unwrap();
        }
    }

    fn reset(&mut self) {
        crate::test_support::submit_ready(&mut self.r, FramePacket { reset_layers: true, blend_space: self.space, ..packet(self.document.scene(), self.extent) }).unwrap();
    }

    fn set_over_blend(&mut self, blend: LayerBlend) {
        let owner = self.document.scene().source_owner(self.over.unwrap()).unwrap();
        let mut occurrence = self.document.artwork.occurrences.get(owner).unwrap().clone();
        occurrence.blend = blend;
        self.document.apply(layer_core::Edit::Occurrence(
            layer_core::RecordChange::replace(&self.document.artwork.occurrences, owner, Some(occurrence)).unwrap(),
        )).unwrap();
    }

    /// One frame of a stroke whose contacts arrive in batches of `chunk`, and
    /// its composite.
    fn frame(&mut self, mut style: DabStyle, dabs: &[Dab], chunk: usize, kind: DabBatchKind) -> Vec<[f64; 4]> {
        style.blend_space = self.space;
        self.strokes += 1;
        let batches: Vec<_> = dabs.chunks(chunk).enumerate().map(|(i, contacts)| DabBatch {
            stroke_id: StrokeId(self.strokes), kind, first_dab: (i * chunk) as u32, dab_count: contacts.len() as u32,
            stroke_start: i == 0, stroke_end: kind == DabBatchKind::Persistent && (i + 1) * chunk >= dabs.len(),
            ..crate::test_support::dab_batch(self.base, style.clone(), contacts.iter().fold(Rect::EMPTY, |r, d| r.union(d.bounds())))
        }).collect();
        crate::test_support::submit_published(&mut self.r, FramePacket { dabs, dab_batches: &batches, blend_space: self.space, ..packet(self.document.scene(), self.extent) });
        self.pixels()
    }

    pub(super) fn upload(&mut self, target: SourceTarget, coordinate: [u32; 2], bytes: &[u8]) {
        crate::test_support::upload_layer_page(&mut self.r, self.document.scene(), target, coordinate, bytes);
    }

    pub(super) fn fill(&mut self, target: SourceTarget, color: [f32; 4]) {
        let mut dab = test_dab([64., 64.], color, 1.);
        dab.radii = [200.; 2];
        self.paint(target, test_style(BrushExecution::Dry), dab);
    }

    /// The composite, as the document's blend space holds it.
    pub(super) fn composite(&mut self) -> Vec<[f64; 4]> {
        crate::test_support::submit_settled(&mut self.r, FramePacket { blend_space: self.space, ..packet(self.document.scene(), self.extent) });
        self.pixels()
    }

    fn pixels(&mut self) -> Vec<[f64;4]> {
        crate::test_support::blend_space_pixels(&mut self.r).into_iter().map(|pixel|pixel.map(f64::from)).collect()
    }
}

fn soft(center: [f32; 2], color: [f32; 4], radius: f32, hardness: f32) -> Dab {
    let mut dab = test_dab(center, color, 1.);
    dab.radii = [radius; 2];
    dab.hardness = hardness;
    dab
}

/// `analytic_coverage` of a round dab at the center of pixel `[x, y]`.
fn coverage(dab: &Dab, [x, y]: [usize; 2]) -> f64 {
    let radius = f64::from(dab.radii[0]);
    let local = [(x as f64 + 0.5 - f64::from(dab.center.x)) / radius, (y as f64 + 0.5 - f64::from(dab.center.y)) / radius];
    let squared = local[0] * local[0] + local[1] * local[1];
    if squared >= 1. {
        return 0.;
    }
    let edge = (1. - f64::from(dab.hardness)).max(1. / radius);
    let solid = (1. - edge).max(0.);
    if squared <= solid * solid { 1. } else { crate::test_support::round_fade(((1. - squared.sqrt()) / edge).clamp(0., 1.), edge * radius) }
}

#[test]
fn uniform_stroke_colors_and_coverage_do_not_depend_on_contact_batching() {
    for space in BlendSpace::ALL {
        for (mode, blend) in [(DabMode::Paint, BrushBlendMode::Normal), (DabMode::Paint, BrushBlendMode::Overlay), (DabMode::Erase, BrushBlendMode::Normal)] {
            for varying in [false, true] {
                let dabs: Vec<_> = [0.2, 1., 0.4, 1.].into_iter().enumerate().map(|(i, alpha)| {
                    soft([40. + i as f32 * 11., 48. + i as f32 * 6.],
                        [0.2 + if varying { i as f32 * 0.2 } else { 0. }, 0.3, 0.8, alpha], 52., 0.3)
                }).collect();
                let draw = |chunk: usize| {
                    let mut canvas = Canvas::new(DocumentColor { depth: SampleDepth::U16, ..Default::default() }, space, None);
                    canvas.fill(canvas.base, [0.3, 0.5, 0.1, 0.8]);
                    let mut style = test_style(BrushExecution::Dry);
                    style.blend_space = space;
                    style.mode = mode;
                    style.rendering.blend_mode = blend;
                    style.rendering.accumulation = BrushAccumulation::Uniform;
                    let damage = dabs.iter().fold(Rect::default(), |r, d| r.union(d.bounds()));
                    let mut batch = DabBatch { stroke_id: StrokeId(2), ..crate::test_support::dab_batch(canvas.base, style, damage) };
                    for (i, contacts) in dabs.chunks(chunk).enumerate() {
                        batch.dab_count = contacts.len() as u32;
                        batch.stroke_start = i == 0;
                        batch.stroke_end = (i + 1) * chunk >= dabs.len();
                        crate::test_support::submit_ready(&mut canvas.r, FramePacket { dabs: contacts, dab_batches: std::slice::from_ref(&batch),
                            blend_space: space, ..packet(canvas.document.scene(), EXTENT) }).unwrap();
                    }
                    canvas.composite()
                };
                for (pixel, (a, b)) in draw(1).into_iter().zip(draw(dabs.len())).enumerate() {
                    for channel in 0..4 {
                        assert!((a[channel] - b[channel]).abs() < 2e-4,
                            "{space:?} {mode:?} {blend:?} varying={varying} pixel={pixel} channel={channel}: {a:?} != {b:?}");
                    }
                }
            }
        }
    }
}

fn flat_dry_remaining(dab:&Dab,alpha:f64,mode:DabMode)->f64 {
    let mut delta=6.*f64::from(dab.flow)*f64::from(dab.color_rgba_linear[3]);
    if mode==DabMode::Paint {
        let held=-(1.-alpha).max(0.000001).ln();
        let room=(delta-held).max(0.);
        let first=delta.min(room);
        let phi=0.12+0.88*f64::from(dab.contact[0]).powi(3);
        delta=first+(delta-first)*phi;
    }
    (-delta).exp()
}

#[test]
fn dry_flow_batch_dose_matches_ordered_contacts_and_closed_form() {
    use layer_core::{BrushContact, BrushDryMedia, BrushDryPose, Selection, SelectionPixels};
    for underpaint in [[-0.12f32,0.18,1.5,0.6],[0.;4],[-0.15*0.6,0.7*0.6,1.9*0.6,0.6]] {
    let bytes: Vec<_> = (0..PAGE_SIZE*PAGE_SIZE).flat_map(|_| underpaint.into_iter().flat_map(f32::to_le_bytes)).collect();
    let selected = Arc::new(Selection::pixels(Arc::new(SelectionPixels::new(EXTENT,
        [0, 0, EXTENT[0], EXTENT[1]], vec![0x22222222; (EXTENT[0]*EXTENT[1]/8) as usize]).unwrap())));
    for space in BlendSpace::ALL {
        let mut canvas = Canvas::new(DocumentColor { depth: if space == BlendSpace::Linear { SampleDepth::F32 } else { SampleDepth::U8 }, ..Default::default() }, space, None);
        let r = &mut canvas.r;
        let base = r.create_page_surface(&r.raster_tiers.paint,"dose oracle underpaint");
        crate::test_support::upload_page(r, &base.texture, &bytes);
        let mut output = resident::Resident::unwritten(r.create_page_surface(&r.raster_tiers.paint,"dose oracle output"));
        for mode in [DabMode::Paint, DabMode::Erase] {
            for (varying, locked, selection) in [(false, false, false), (true, false, false),
                (false, true, false), (false, false, true)] {
                let mut style = test_style(BrushExecution::Dry);
                style.mode = mode; style.blend_space = space; style.alpha_locked = locked;
                style.selection = selection.then(|| selected.clone());
                style.rendering.accumulation = BrushAccumulation::Flow;
                style.contact = Some(BrushContact { pressure_gain: 1., dry: Some(BrushDryMedia {
                    poses: [BrushDryPose { radii: [1.; 2], relief: [0.; 3] }; 3],
                    softness: 0.05, loading: 0., corner: 0., relief_offset: 0.,
                }), ..Default::default() });
                let dabs: Vec<_> = [(0., 0.1), (0.15, 0.02), (0.65, 0.3), (1., 0.12)]
                    .into_iter().enumerate().map(|(i, (alpha, flow))| {
                        let mut dab = test_dab([64.5; 2], [-0.15 + if varying { i as f32*0.12 } else { 0. }, 0.7, 1.9, alpha], flow);
                        dab.radii = [200.; 2]; dab.contact = [0.7, 0., 0., 0.]; dab.previous_contact = dab.contact;
                        dab
                    }).collect();
                let batch = DabBatch { dab_count: dabs.len() as u32, kind: DabBatchKind::Preview,
                    ..crate::test_support::dab_batch(canvas.base, style, Rect::from_extent(EXTENT)) };
                let key = crate::test_support::submit_encoded(r, |r, encoder| {
                    r.prepare_uploads(FramePacket { dabs: &dabs, dab_batches: std::slice::from_ref(&batch),
                        ..packet(canvas.document.scene(), EXTENT) }, &mut [Vec::new()], encoder).unwrap();
                    r.prepare_target_selection(encoder, &batch.style, EXTENT).unwrap();
                    r.prepare_records(std::iter::once(material_sources::dry_record(PixelRect::full(EXTENT), 0..dabs.len() as u32, [0; 16])), encoder).unwrap();
                    r.ensure_texture_set(&batch.style).unwrap()
                });
                r.queue.write_buffer(&r.target_buffer, 0, target_bytes(&TargetGpu::new([0; 2], EXTENT, EXTENT)));
                let marker = mem::offset_of!(StyleGpu, material_a)+12;
                let mut record = r.style_upload[..mem::size_of::<StyleGpu>()].to_vec();
                let enabled = !locked && !selection && (mode == DabMode::Erase || !varying);
                assert_eq!(f32::from_ne_bytes(record[marker..marker+4].try_into().unwrap()), f32::from(enabled),
                    "{space:?}/{mode:?} varying={varying} locked={locked} selection={selection}: actual batch marker");
                let sources = create_material_bind_group(&r.device, &r.material_layout, &[&base.view; 9],
                    &r.dab_buffer, &r.empty_scalar_view, &r.empty_view,
                    wgpu::BindingResource::Buffer(r.material_records.binding()));
                let mut rendered = Vec::new();
                for reference in [false, true] {
                    if reference { record[marker..marker+4].copy_from_slice(&0f32.to_ne_bytes()); }
                    r.queue.write_buffer(&r.style_buffer, 0, &record);
                    let output_name = layer_core::raster::ContentName::fresh();
                    crate::test_support::submit_encoded(r, |r, encoder| {
                        let receipt = encoder.submission();
                        let write = output.overwrite(&receipt).unwrap();
                        let binding = crate::test_support::dry_output(r, &write);
                        write.value().copy_from(&base.texture,base.texture.size(),encoder);
                        { let mut pass = encoder.begin_compute_pass(&Default::default());
                            let pipeline = r.pipelines.dry_material.selected_kernel(&batch.style, MaterialOperation::Deposit, false, if enabled && !reference {8192} else {0});
                            pollster::block_on(r.compilation.prepare_all([&pipeline])).unwrap();
                            pass.set_pipeline(&pipeline);
                            pass.set_bind_group(0, &binding, &[0]);
                            pass.set_bind_group(1, r.paint_target_binding(&batch.style), &[0]);
                            pass.set_bind_group(2, &sources, &[0]);
                            pass.set_bind_group(3, &r.texture_sets.iter().find(|t|t.key==key).unwrap().bind_group, &[]);
                            pass.dispatch_workgroups(EXTENT[0].div_ceil(32), EXTENT[1].div_ceil(2), 1);
                        }
                        write.encoded(output_name).publish(&encoder.submission());
                    });
                    rendered.push(crate::test_support::float_pixels(r, &output.read(output_name, None).unwrap().value().texture));
                }
                assert!(crate::test_support::max_error(&rendered[0], &rendered[1]) < 1e-6,
                    "{space:?}/{mode:?} varying={varying} locked={locked} selection={selection}: aggregate vs ordered contacts");
                let mut expected = underpaint.map(f64::from);
                if mode == DabMode::Paint && space == BlendSpace::Perceptual {
                    for c in 0..3 { expected[c] = if expected[3]>0. {RgbSpace::Srgb.encode(expected[c]/expected[3])*expected[3]} else {0.}; }
                }
                for dab in &dabs {
                    let alpha = (1.-flat_dry_remaining(dab,expected[3],mode))*if selection {0.5} else {1.};
                    if mode == DabMode::Erase { if !locked { for value in &mut expected { *value *= 1.-alpha; } } }
                    else {
                        for c in 0..3 {
                            let color = if space == BlendSpace::Perceptual { RgbSpace::Srgb.encode(f64::from(dab.color_rgba_linear[c])) } else { f64::from(dab.color_rgba_linear[c]) };
                            expected[c] = expected[c]*(1.-alpha)+color*alpha*if locked {expected[3]} else {1.};
                        }
                        if !locked { expected[3] = alpha+expected[3]*(1.-alpha); }
                    }
                }
                if mode == DabMode::Paint && space == BlendSpace::Perceptual {
                    for c in 0..3 { expected[c] = if expected[3]>0. {RgbSpace::Srgb.decode(expected[c]/expected[3])*expected[3]} else {0.}; }
                }
                for y in 0..EXTENT[1] { for x in 0..EXTENT[0] {
                    let pixel = rendered[0][(y*PAGE_SIZE+x) as usize];
                    for c in 0..4 { assert!((f64::from(pixel[c])-expected[c]).abs() < 1e-6,
                        "{space:?}/{mode:?} varying={varying} locked={locked} selection={selection} channel={c}: GPU {pixel:?}, closed form {expected:?}"); }
                }}
            }
        }
    }
    }
}

#[test]
fn a_soft_black_edge_over_white_fades_on_the_documents_values() {
    for space in BlendSpace::ALL {
        let mut canvas = Canvas::new(DocumentColor { depth: SampleDepth::U16, ..Default::default() }, space, None);
        canvas.fill(canvas.base, WHITE);
        let dab = soft([61.3, 66.7], [0., 0., 0., 1.], 50., 0.1);
        canvas.paint(canvas.base, test_style(BrushExecution::Dry), dab);
        let composite = canvas.composite();
        let mut faded = 0;
        for y in 0..EXTENT[1] as usize {
            for x in 0..EXTENT[0] as usize {
                let alpha = coverage(&dab, [x, y]);
                let expected = 1. - alpha;
                let actual = composite[y * EXTENT[0] as usize + x];
                assert!((actual[1] - expected).abs() < 2e-4, "{space:?} at {x},{y}: {} != {expected}", actual[1]);
                faded += usize::from(alpha > 0.1 && alpha < 0.9);
            }
        }
        assert!(faded > 1000, "{space:?}: the profile crosses {faded} pixels of the soft edge");
    }
}

#[test]
fn black_at_half_opacity_over_white_paint_is_middle_gray_when_blending_perceptually() {
    for depth in [SampleDepth::U8, SampleDepth::U16] {
        for (space, expected) in [(BlendSpace::Perceptual, 128.), (BlendSpace::Linear, 188.)] {
            let color = DocumentColor { space: RgbSpace::Srgb, depth };
            let mut canvas = Canvas::new(color, space, None);
            canvas.fill(canvas.base, WHITE);
            canvas.paint(canvas.base, test_style(BrushExecution::Dry), soft([64., 64.], [0., 0., 0., 0.5], 40., 1.));
            canvas.composite();
            let image = canvas.r.readback_srgb_rgba8().unwrap();
            let center = (64 * EXTENT[0] as usize + 64) * 4;
            let code = f32::from(image[center]);
            assert!((code - expected).abs() <= 1., "{depth:?} {space:?}: {code}, not {expected}");
        }
    }
}

#[test]
fn a_brush_blend_mode_equals_the_layer_blend_mode_when_predicted_or_committed_and_erases_like_normal() {
    let extent = [384, 128];
    let base = |canvas: &mut Canvas, layer| {
        canvas.paint(layer, test_style(BrushExecution::Dry), soft([192., 64.], [0.3, 0.55, 0.2, 1.], 400., 1.));
        canvas.paint(layer, test_style(BrushExecution::Dry), soft([100., 60.], [0.9, 0.1, 0.6, 1.], 90., 0.));
        canvas.paint(layer, test_style(BrushExecution::Dry), soft([300., 90.], [0.05, 0.08, 0.5, 0.8], 70., 0.3));
    };
    let custom = layer_core::BrushContact { linear_edge: true, ..Default::default() };
    layer_core::BrushSnapshot { contact: Some(custom), ..Default::default() }.validate().unwrap();
    for space in BlendSpace::ALL {
        let color = DocumentColor { depth: SampleDepth::U16, ..Default::default() };
        let mut brush = Canvas::at(color, space, None, extent);
        for mode in [BrushBlendMode::Normal, BrushBlendMode::Overlay, BrushBlendMode::Multiply, BrushBlendMode::Screen, BrushBlendMode::Darken, BrushBlendMode::Lighten] {
            let mut layered = Canvas::at(color, space, Some(LayerBlend::from(mode)), extent);
            for (contact, accumulation) in [None, Some(custom)].into_iter()
                .flat_map(|contact| [BrushAccumulation::Flow, BrushAccumulation::Uniform].map(|accumulation| (contact, accumulation))) {
                let (second, pigment) = if contact.is_some() && accumulation == BrushAccumulation::Uniform { (262., [0.85, 0.7, 0.15, 0.9]) } else { (320., [0.2, 0.6, 0.9, 0.9]) };
                let mut stroke = [soft([226., 64.], [0.85, 0.7, 0.15, 0.75], 40., 0.2), soft([second, 70.], pigment, 30., 0.5)];
                if contact.is_some() {
                    for dab in &mut stroke {
                        dab.previous = [dab.radii[0], dab.radii[1], 1., 0.];
                        dab.contact = [0.8, 0., 0., 0.];
                        dab.previous_contact = dab.contact;
                    }
                }
                let mut style = test_style(BrushExecution::Dry);
                style.contact = contact;
                style.rendering.accumulation = accumulation;
                let normal = style.clone();
                style.rendering.blend_mode = mode;
                layered.reset();
                let target = layered.base;
                base(&mut layered, target);
                for dab in stroke { layered.paint(layered.over.unwrap(), normal.clone(), dab); }
                let expected = layered.composite();
                brush.reset();
                let target = brush.base;
                base(&mut brush, target);
                let before = brush.composite();
                let check_matches = |phase: &str, actual: Vec<[f64; 4]>| {
                    assert!(actual.iter().zip(&before).any(|(a, b)| (0..3).any(|c| (a[c] - b[c]).abs() > 0.01)),
                        "{space:?} {mode:?} {accumulation:?} contact={contact:?} {phase}: brush must change visible paint");
                    for (i, (a, b)) in actual.into_iter().zip(&expected).enumerate() {
                        for c in 0..4 {
                            assert!((a[c] - b[c]).abs() < 2e-4, "{space:?} {mode:?} {accumulation:?} contact={contact:?} {phase} pixel {i} channel {c}: brush {} != layer {}", a[c], b[c]);
                        }
                    }
                };
                let committed = brush.frame(style.clone(), &stroke, 1, DabBatchKind::Persistent);
                check_matches("two committed batches", committed);
                brush.reset();
                base(&mut brush, target);
                let one_predicted = brush.frame(style.clone(), &stroke, 2, DabBatchKind::Preview);
                check_matches("one predicted batch", one_predicted);
                assert_eq!(brush.composite(), before, "{space:?} {mode:?} {accumulation:?} contact={contact:?}: predictions leave committed paint unchanged");
                if contact.is_some() {
                    let two_predicted = brush.frame(style.clone(), &stroke, 1, DabBatchKind::Preview);
                    check_matches("two predicted batches", two_predicted);
                    assert_eq!(brush.composite(), before, "{space:?} {mode:?} {accumulation:?} contact={contact:?}: predictions leave committed paint unchanged");
                }
                let erased = [BrushBlendMode::Normal, mode].map(|blend| {
                    brush.reset();
                    let target = brush.base;
                    base(&mut brush, target);
                    let mut eraser = style.clone();
                    eraser.mode = DabMode::Erase;
                    eraser.rendering.blend_mode = blend;
                    brush.frame(eraser, &stroke, 1, DabBatchKind::Persistent)
                });
                assert!(erased[1].iter().zip(&before).any(|(a, b)| (a[3] - b[3]).abs() > 0.01), "{space:?} {mode:?} {accumulation:?} contact={contact:?}: erasing removes paint");
                for (i, (a, b)) in erased[1].iter().zip(&erased[0]).enumerate() {
                    for c in 0..4 {
                        assert!((a[c] - b[c]).abs() < 2e-4, "{space:?} {mode:?} {accumulation:?} contact={contact:?} pixel {i} channel {c}: erasing {} != erasing with Normal {}", a[c], b[c]);
                    }
                }
            }
        }
    }
}

#[test]
fn erasing_is_the_same_in_both_spaces() {
    let erased = |space| {
        let mut canvas = Canvas::new(DocumentColor::default(), space, None);
        canvas.fill(canvas.base, [0.7, 0.2, 0.4, 0.9]);
        let mut style = test_style(BrushExecution::Dry);
        style.mode = DabMode::Erase;
        canvas.paint(canvas.base, style, soft([64., 64.], WHITE, 45., 0.1));
        canvas.r.readback_srgb_rgba8().unwrap()
    };
    assert_eq!(erased(BlendSpace::Perceptual), erased(BlendSpace::Linear));
}

#[test]
fn contact_brushes_use_deposit_and_contactless_dry_routes_to_stamps() {
    let mut stamp_style = test_style(BrushExecution::Dry);
    stamp_style.rendering.wet_edge = 0.6;
    stamp_style.blend_space = BlendSpace::Perceptual;
    assert!(stamp_style.is_stamp());
    let mut contact_style = stamp_style;
    contact_style.contact = Some(Default::default());
    assert!(!contact_style.is_stamp());
    assert_eq!(BrushPassPlan::for_style(&contact_style).material, MaterialOperation::Deposit);
    contact_style.blend_space = BlendSpace::Linear;
    assert_eq!(BrushPassPlan::for_style(&contact_style).material, MaterialOperation::Deposit);
}

#[test]
fn cropped_dry_dispatch_preserves_every_untouched_hdr_pixel() {
    use layer_core::{BrushContact, BrushDryMedia, BrushDryPose};
    let source_color=[-0.15f32,0.7,1.9,0.6];
    let mut canvas=Canvas::new(DocumentColor {depth:SampleDepth::F32,..Default::default()},BlendSpace::Linear,None);
    let r=&mut canvas.r;
    let base=r.create_page_surface(&r.raster_tiers.paint,"cropped oracle source");
    let mut output=resident::Resident::unwritten(r.create_page_surface(&r.raster_tiers.paint,"cropped oracle destination"));
    for underpaint in [[-0.12f32,0.18,1.5,0.6],[0.;4]] {
    let bytes:Vec<_>=(0..PAGE_SIZE*PAGE_SIZE).flat_map(|_|underpaint.into_iter().flat_map(f32::to_le_bytes)).collect();
    crate::test_support::upload_page(r,&base.texture,&bytes);
    for dirty in [PixelRect::new(37,41,91,84),PixelRect::new(0,0,19,17),
        PixelRect::new(0,41,91,42),PixelRect::new(37,0,38,84),PixelRect::new(31,33,50,50)] {
    for mode in [DabMode::Paint,DabMode::Erase] {
        let mut style=test_style(BrushExecution::Dry);
        style.mode=mode;style.blend_space=BlendSpace::Linear;style.rendering.accumulation=BrushAccumulation::Flow;
        style.contact=Some(BrushContact {pressure_gain:1.,dry:Some(BrushDryMedia {
            poses:[BrushDryPose {radii:[1.;2],relief:[0.;3]};3],softness:0.05,loading:0.,corner:0.,relief_offset:0.,
        }),..Default::default()});
        let mut dab=test_dab([64.5;2],source_color,0.2);
        dab.radii=[200.;2];dab.contact=[0.7,0.,0.,0.];dab.previous_contact=dab.contact;
        for inplace in [false,true] {
            let mut batch=crate::test_support::dab_batch(canvas.base,style.clone(),dirty.to_rect());
            if !inplace {batch.kind=DabBatchKind::Preview;}
            crate::test_support::submit_encoded(r,|r,encoder| {
                r.prepare_uploads(FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&batch),
                    ..packet(canvas.document.scene(),EXTENT)},&mut [Vec::new()],encoder).unwrap();
                r.prepare_records(std::iter::once(material_sources::dry_record(dirty,0..1,[0;16])),encoder).unwrap();
                r.ensure_texture_set(&batch.style).unwrap();});
            r.queue.write_buffer(&r.target_buffer,0,target_bytes(&TargetGpu::new([0;2],EXTENT,EXTENT)));
            assert_eq!(r.in_place_dry_material(&batch),inplace,"reference hardware supports in-place storage");
            let stale:Vec<_>=(0..PAGE_SIZE*PAGE_SIZE).flat_map(|_|[9f32,-7.,3.,0.9].into_iter().flat_map(f32::to_le_bytes)).collect();
            let output_name=layer_core::raster::ContentName::fresh();
            crate::test_support::submit_encoded(r,|r,encoder| {
                let receipt=encoder.submission();let write=output.overwrite(&receipt).unwrap();
                crate::test_support::upload_written_page(&mut r.uploads,encoder,&write,if inplace {&bytes} else {&stale});
                let source=if underpaint==[0.;4] {&r.empty_view} else {&base.view};
                let sources=create_material_bind_group(&r.device,&r.material_layout,&[source;9],&r.dab_buffer,
                    &r.empty_scalar_view,&r.empty_view,wgpu::BindingResource::Buffer(r.material_records.binding()));
                let job=crate::dry_material::Job {output:crate::test_support::dry_output(r, &write),source:sources,display:None,
                    coordinate: [0; 2],
                    coverage: false,
                    record_offset: 0,
                    dabs: 0..batch.dab_count,
                    dirty,
                };
                let mut needs=crate::compile::Needs::default();
                needs.style(r,&batch.style,crate::dry_material::Reach::of_dabs(std::slice::from_ref(&dab)),false,batch.kind==DabBatchKind::Preview);
                pollster::block_on(needs.prepare(&r.compilation)).unwrap();
                r.encode_dry_material_jobs(encoder,0,&batch,&[job]);
                write.encoded(output_name).publish(&encoder.submission());
            });
            let actual=crate::test_support::float_pixels(r,&output.read(output_name,None).unwrap().value().texture);
            let remaining=flat_dry_remaining(&dab,f64::from(underpaint[3]),mode);
            for y in 0..PAGE_SIZE {for x in 0..PAGE_SIZE {
                let pixel=actual[(y*PAGE_SIZE+x) as usize];
                let inside=x>=dirty.min_x()&&x<dirty.max_x()&&y>=dirty.min_y()&&y<dirty.max_y();
                if !inside {assert_eq!(pixel.map(f32::to_bits),underpaint.map(f32::to_bits),
                    "{mode:?} inplace={inplace} underpaint={underpaint:?} dirty={dirty:?}: unchanged HDR pixel ({x},{y})");continue;}
                let expected=if mode==DabMode::Erase {underpaint.map(|v|f64::from(v)*remaining)} else {
                    std::array::from_fn(|c|f64::from(underpaint[c])*remaining+
                        (if c==3 {1.} else {f64::from(source_color[c])})*(1.-remaining))};
                for c in 0..4 {assert!((f64::from(pixel[c])-expected[c]).abs()<1e-6,
                    "{mode:?} inplace={inplace} underpaint={underpaint:?} dirty={dirty:?}: dirty HDR pixel ({x},{y}) channel{c}: {pixel:?} != {expected:?}");}
            }}
        }
    }}}
}

#[test]
fn cropped_display_restores_hdr_blocks_at_partial_document_edges() {
    use layer_core::{BrushContact,BrushDryMedia,BrushDryPose};
    let extent=[131,129];
    let underpaint=|x:u32,y:u32|[-0.12+x as f32*0.002,0.18+y as f32*0.003,1.5+(x+y) as f32*0.001,0.6];
    let bytes:Vec<_>=(0..PAGE_SIZE).flat_map(|y|(0..PAGE_SIZE).flat_map(move|x|
        underpaint(x,y).into_iter().flat_map(f32::to_le_bytes))).collect();
    let mut canvas=Canvas::at(DocumentColor {depth:SampleDepth::F32,..Default::default()},BlendSpace::Linear,None,extent);
    let r=&mut canvas.r;
    let base=r.create_page_surface(&r.raster_tiers.paint,"display HDR source");
    crate::test_support::upload_page(r,&base.texture,&bytes);
    let dirty=PixelRect::new(37,41,extent[0],extent[1]);
    let color=[-0.15f32,0.7,1.9,0.6];
    for block in [2u32,4] {for (mode,contribution) in [(DabMode::Paint,false),(DabMode::Erase,false),(DabMode::Paint,true)] {
        r.preview_level=block.trailing_zeros();r.preview_contribution=contribution;
        let mut style=test_style(BrushExecution::Dry);style.mode=mode;style.blend_space=BlendSpace::Linear;
        style.rendering.accumulation=BrushAccumulation::Flow;
        style.contact=Some(BrushContact {pressure_gain:1.,dry:Some(BrushDryMedia {
            poses:[BrushDryPose {radii:[1.;2],relief:[0.;3]};3],softness:0.05,loading:0.,corner:0.,relief_offset:0.,
        }),..Default::default()});
        let mut dab=test_dab([64.5;2],color,0.2);dab.radii=[200.;2];
        dab.contact=[0.7,0.,0.,0.];dab.previous_contact=dab.contact;
        let mut batch=crate::test_support::dab_batch(canvas.base,style,dirty.to_rect());batch.kind=DabBatchKind::Preview;
        crate::test_support::submit_encoded(r,|r,encoder| {
            r.prepare_uploads(FramePacket {dabs:std::slice::from_ref(&dab),dab_batches:std::slice::from_ref(&batch),
                ..packet(canvas.document.scene(),extent)},&mut [Vec::new()],encoder).unwrap();
            r.prepare_records(std::iter::once(material_sources::dry_record(dirty,0..1,[0;16])),encoder).unwrap();
            r.ensure_texture_set(&batch.style).unwrap();});
        r.queue.write_buffer(&r.target_buffer,0,target_bytes(&TargetGpu::new([0;2],extent,extent)));
        let size=[PAGE_SIZE/block;2];
        let mut output=resident::Resident::unwritten(create_page_surface(&r.device,size,r.device.working_format(),"stale display HDR output",&r.raster_tiers.paint));
        let output_name=layer_core::raster::ContentName::fresh();
        crate::test_support::submit_encoded(r,|r,encoder| {
            let receipt=encoder.submission();let write=output.initialize(&receipt).unwrap();
            let stale:Vec<_>=(0..size[0]*size[1]).flat_map(|_|[9f32,-7.,3.,0.9].into_iter().flat_map(f32::to_le_bytes)).collect();
            crate::test_support::upload_written_page(&mut r.uploads,encoder,&write,&stale);
            let sources=create_material_bind_group(&r.device,&r.material_layout,&[&base.view;9],&r.dab_buffer,
                &r.empty_scalar_view,&r.empty_view,wgpu::BindingResource::Buffer(r.material_records.binding()));
            let output_binding=crate::test_support::dry_output(r, &write);
            let display=crate::test_support::dry_display(r,&batch,[&base.view;9],&write);
            let mut needs=crate::compile::Needs::default();
            needs.style(r,&batch.style,crate::dry_material::Reach::of_dabs(std::slice::from_ref(&dab)),false,batch.kind==DabBatchKind::Preview);
            pollster::block_on(needs.prepare(&r.compilation)).unwrap();
            r.encode_dry_material_jobs(encoder,0,&batch,&[crate::dry_material::Job {output:output_binding,source:sources,display,coordinate:[0;2],
                    coverage: false,
                    record_offset: 0,
                    dabs: 0..batch.dab_count,
                    dirty,
                }],
            );
            write.encoded(output_name).publish(&encoder.submission());
        });
        let actual=crate::test_support::float_pixels(r,&output.read(output_name,None).unwrap().value().texture);
        for y in 0..size[1] {for x in 0..size[0] {
            let start=[x*block,y*block];
            let end=[(start[0]+block).min(extent[0]),(start[1]+block).min(extent[1])];
            let mut expected=[0f64;4];
            if !contribution && start[0]<end[0] && start[1]<end[1] {
                for py in start[1]..end[1] {for px in start[0]..end[0] {
                    let pixel=underpaint(px,py);for c in 0..4 {expected[c]+=f64::from(pixel[c]);}
                }}
                let count=f64::from((end[0]-start[0])*(end[1]-start[1]));for v in &mut expected {*v/=count;}
            }
            let center=[start[0]+end[0].saturating_sub(start[0])/2,start[1]+end[1].saturating_sub(start[1])/2];
            if center[0]>=dirty.min_x() && center[0]<dirty.max_x() && center[1]>=dirty.min_y() && center[1]<dirty.max_y() {
                let remaining=flat_dry_remaining(&dab,expected[3],mode);
                expected=if mode==DabMode::Erase {expected.map(|v|v*remaining)} else {
                    std::array::from_fn(|c|expected[c]*remaining+(if c==3 {1.} else {f64::from(color[c])})*(1.-remaining))};
            }
            let pixel=actual[(y*size[0]+x) as usize];
            for c in 0..4 {assert!((f64::from(pixel[c])-expected[c]).abs()<1e-6,
                "block{block} {mode:?} contribution={contribution} HDR({x},{y}) channel{c}: {pixel:?} != {expected:?}");}
        }}
    }}
}


#[test]
fn zero_exposure_preserves_existing_float_paint_exactly() {
    let mut canvas=Canvas::new(DocumentColor {depth:SampleDepth::F32,..Default::default()},BlendSpace::Linear,None);
    canvas.fill(canvas.base,[0.2,0.3,0.4,41./65536.]);
    let pixels=|c:&Canvas| {
        let layer=c.r.paint_layers.iter().find(|l|l.id==c.base).unwrap();
        let page=&layer.pages[0];
        let expected=c.r.raster_version_for(c.document.scene(),c.base,layer_core::raster::RasterPlane::Color,page.coordinate).unwrap();
        crate::layer_tests::page_bytes(&c.r,&page.active().read(expected,None).unwrap().value().texture)
    };
    let before=pixels(&canvas);
    let mut style=crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::Pencil);
    style.rendering.accumulation=BrushAccumulation::Flow;
    let mut dab=test_dab([64.,64.],[0.8,0.1,0.05,1.],1.);
    dab.radii=[20.;2];dab.previous=[20.,20.,1.,0.];dab.motion=[3.,0.];
    let profile=style.contact.unwrap().dry.unwrap().poses[0].relief;
    dab.contact=[0.7,profile[0],profile[1],profile[2]];dab.previous_contact=dab.contact;
    canvas.paint(canvas.base,style,dab);
    let after=pixels(&canvas);let offset=(83*256+83)*16;
    assert_eq!(before[offset..offset+16],after[offset..offset+16]);
}

#[test]
fn independent_full_page_dispatch_preserves_contact_hull_pixels() {
    use layer_core::DefaultBrushPreset as P;
    for (name,preset,center,radii,motion,angle,old_angle,large) in [
        ("tangent",P::Pencil,[255.49,256.49],[4.1,4.1],[180.,0.],0.37,0.37,false),
        ("thin-rotating",P::RoughGPen,[260.,258.],[41.,1.2],[180.,160.],1.1,-0.7,false),
        ("rough-offcanvas",P::BlottyInk,[1.,260.],[3.,49.],[-140.,180.],-0.8,0.6,false),
        ("fine-AA",P::Pencil,[257.,255.],[2.6,1.3],[119.,-85.],0.87,-0.42,false),
        ("rounded",P::PastelBlock,[256.7,257.1],[72.,23.],[150.,100.],0.73,-0.37,false),
        ("wide-turn",P::Charcoal,[253.,260.],[132.,28.],[210.,-140.],0.94,-0.9,false),
        ("large-coordinates",P::Pencil,[16128.49,256.49],[11.,3.],[180.,-90.],0.51,-0.66,true),
    ] {
        let angle:f32=angle;let old_angle:f32=old_angle;
        let extent=if large {[16384,512]} else {[512,512]};
        let mut canvas=Canvas::at(DocumentColor {depth:SampleDepth::F32,..Default::default()},BlendSpace::Linear,None,extent);
        let mut style=crate::layer_tests::preset_style(preset);
        style.rendering.accumulation=BrushAccumulation::Flow;
        if style.contact.unwrap().dry.is_none() {style.contact.as_mut().unwrap().edge_roughness=0.9;}
        let mut dab=test_dab(center,[-0.15,0.7,1.9,0.6],0.41);
        dab.radii=radii;dab.motion=motion;dab.rotation=[angle.cos(),angle.sin()];
        dab.previous=[radii[0]*0.82,radii[1]*1.17,old_angle.cos(),old_angle.sin()];
        dab.contact=[0.73,0.2,0.4,17.];dab.previous_contact=[0.41,0.7,0.1,17.];
        if let Some(d)=style.contact.unwrap().dry {let v=d.pose(0.2).relief;let old=d.pose(0.7).relief;
            dab.contact=[0.73,v[0],v[1],v[2]];dab.previous_contact=[0.41,old[0],old[1],old[2]];}
        canvas.paint(canvas.base,style.clone(),dab);
        let batch=DabBatch {kind:DabBatchKind::Preview,..crate::test_support::dab_batch(canvas.base,style.clone(),Rect {min:Point{x:0.,y:0.},max:Point{x:extent[0] as f32,y:512.}})};
        let r=&mut canvas.r;let base=r.create_page_surface(&r.raster_tiers.paint,"independent zero source");let mut output=resident::Resident::unwritten(r.create_page_surface(&r.raster_tiers.paint,"uncropped oracle"));
        crate::test_support::upload_page(r,&base.texture,&vec![0;256*256*16]);
        let coordinates:Vec<_>=if large {(62..64).flat_map(|x|(0..2).map(move|y|[x,y])).collect()}
            else {(0..2).flat_map(|x|(0..2).map(move|y|[x,y])).collect()};
        let versions=r.raster_versions(canvas.document.scene(),canvas.base).unwrap();
        let actual:Vec<_>=coordinates.iter().map(|coord|r.paint_layers.iter().find(|l|l.id==canvas.base)
            .and_then(|l|l.pages.at(*coord)).map(|p|crate::layer_tests::page_bytes(r,&p.active().read(versions.tile(layer_core::raster::RasterPlane::Color,*coord),None).unwrap().value().texture))
            .unwrap_or_else(||vec![0;256*256*16])).collect();
        let key=crate::test_support::submit_encoded(r,|r,encoder| {
            r.prepare_uploads(FramePacket {dabs:&[dab],dab_batches:std::slice::from_ref(&batch),..packet(canvas.document.scene(),extent)},&mut [Vec::new()],encoder).unwrap();
            r.prepare_records(std::iter::once(material_sources::dry_record(PixelRect::full([256;2]),0..1,[0;16])),encoder).unwrap();
            r.ensure_texture_set(&style).unwrap()});
        let marker=mem::offset_of!(StyleGpu,material_a)+12;
        let aggregate=f32::from_ne_bytes(r.style_upload[marker..marker+4].try_into().unwrap())>0.5&&style.contact.unwrap().dry.is_some();
        let fine=style.contact.unwrap().dry.is_some_and(|d|d.corner==0.)&&(0..2).any(|i|0.5*(dab.radii[i]+dab.previous[i])<8.);
        let mut painted=0usize;let mut maximum=0f32;
        for (i,coord) in coordinates.iter().enumerate() {
            r.queue.write_buffer(&r.target_buffer,0,target_bytes(&TargetGpu::new([coord[0]*256,coord[1]*256],extent,extent)));
            let sources=create_material_bind_group(&r.device,&r.material_layout,&[&base.view;9],&r.dab_buffer,&r.empty_scalar_view,&r.empty_view,wgpu::BindingResource::Buffer(r.material_records.binding()));
            let output_name=layer_core::raster::ContentName::fresh();
            crate::test_support::submit_encoded(r,|r,encoder| {
                let receipt=encoder.submission();let write=output.overwrite(&receipt).unwrap();
                let kernels=&r.pipelines.dry_material;let binding=crate::test_support::dry_output(r,&write);
                write.value().copy_from(&base.texture,base.texture.size(),encoder);
                {let mut pass=encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {label:Some("full independent page"),timestamp_writes:None});
                    let pipeline = kernels.selected_kernel(&style,MaterialOperation::Deposit,false,if aggregate {8192}else{0}|if fine{16384}else{0});
                    pollster::block_on(r.compilation.prepare_all([&pipeline])).unwrap();
                    pass.set_pipeline(&pipeline);
                    pass.set_bind_group(0,&binding,&[0]);pass.set_bind_group(1,r.paint_target_binding(&style),&[0]);pass.set_bind_group(2,&sources,&[0]);
                    pass.set_bind_group(3,&r.texture_sets.iter().find(|s|s.key==key).unwrap().bind_group,&[]);pass.dispatch_workgroups(8,128,1);}
                write.encoded(output_name).publish(&encoder.submission());
            });
            let reference=crate::test_support::float_pixels(r,&output.read(output_name,None).unwrap().value().texture);
            painted+=reference.iter().filter(|p|p[3]>0.).count();
            for (pixel,(a,b)) in actual[i].as_chunks::<16>().0.iter().zip(reference).enumerate() {let a:[f32;4]=std::array::from_fn(|c|f32::from_le_bytes(a[c*4..c*4+4].try_into().unwrap()));
                assert_eq!(a[3]==0.,b[3]==0.,"{name} tile{coord:?} pixel{pixel}: strict zero support");
                for c in 0..4 {maximum=maximum.max((a[c]-b[c]).abs());assert!((a[c]-b[c]).abs()<=1e-6,"{name} tile{coord:?} pixel{pixel} channel{c}: clipped{a:?} != uncropped{b:?}");}}
        }
        assert!(painted>16,"{name}: nonempty independent reference");println!("{name}: painted={painted} maximum_RGBA_error={maximum}");
    }
}

fn opacity_brushes() -> [(&'static str,layer_core::BrushSnapshot);3] {
    use layer_core::DefaultBrushPreset as P;
    let pencil=layer_core::default_brush(P::Pencil);
    let mut uniform=layer_core::default_brush(P::GPen);
    uniform.rendering.accumulation=BrushAccumulation::Uniform;
    let mut analytic=uniform.clone();analytic.contact=None;analytic.grain=None;
    analytic.rendering.accumulation=BrushAccumulation::Flow;analytic.hardness=1.;
    analytic.mappings=Arc::from([]);
    [("Pencil",pencil),("analytic",analytic),("Uniform G-Pen",uniform)].map(|(name,mut b)| {
        b.diameter=64.;b.opacity=0.4;b.flow=1.;b.color_rgba_linear=[0.7,0.2,0.4,1.];(name,b)
    })
}

fn opacity_contacts(brush:&layer_core::BrushSnapshot,retraces:usize)->Vec<Dab> {
    use layer_core::{Stroke,StrokePoint,StrokeTool,authored::PaintHandle};
    let points:Vec<StrokePoint>=(0..=retraces*2).map(|i|StrokePoint {
        position:Point {x:if i%2==0 {32.5} else {95.5},y:64.5},pressure:1.,
        tilt:[std::f32::consts::FRAC_PI_4,0.],twist:0.,elapsed_micros:i as u32*16_000,
    }).collect();
    let stroke=Stroke::new(StrokeId(7),SourceTarget::Paint(PaintHandle::from_index(1)),StrokeTool::Brush,brush.clone(),points).unwrap();
    let mut dabs=Vec::new();layer_engine::DabGenerator::generate(&stroke,RgbSpace::Srgb,&mut dabs);
    if brush.flow>0. && brush.opacity>0. {assert!(!dabs.is_empty());}dabs
}

#[test]
fn engine_generated_opacity_caps_retraces_and_restarts_for_new_strokes() {
    let center=(64*EXTENT[0]+64) as usize;
    for (name,brush) in opacity_brushes() {for space in BlendSpace::ALL {
        let mut canvas=Canvas::new(DocumentColor {depth:if space==BlendSpace::Linear {SampleDepth::F32} else {SampleDepth::U8},..Default::default()},space,None);
        let dabs=opacity_contacts(&brush,64);
        canvas.stroke(7,&brush,&dabs,dabs.len(),false);let once=canvas.composite();
        for (i,p) in once.iter().enumerate() {assert!(p[3]<=0.40005,"{name}/{space:?}: pixel{i} exceeded stroke ceiling: {p:?}");}
        assert!((once[center][3]-0.4).abs()<0.005,"{name}/{space:?}: repeated stroke reaches ceiling: {:?}",once[center]);
        canvas.stroke(8,&brush,&dabs,dabs.len(),false);let twice=canvas.composite();
        assert!((twice[center][3]-0.64).abs()<0.005,"{name}/{space:?}: separate strokes build beyond ceiling: {:?}",twice[center]);
        let mut canvas=Canvas::new(DocumentColor {depth:if space==BlendSpace::Linear {SampleDepth::F32} else {SampleDepth::U8},..Default::default()},space,None);
        canvas.fill(canvas.base,[0.1,0.6,0.3,0.6]);let before=canvas.composite();
        canvas.stroke(7,&brush,&dabs,dabs.len(),false);let painted=canvas.composite();
        assert!((painted[center][3]-0.76).abs()<0.005,"{name}/{space:?}: opacity is relative to existing paint: {:?}",painted[center]);
        if space==BlendSpace::Linear {for c in 0..3 {
            let expected=before[center][c]*0.6+f64::from(brush.color_rgba_linear[c])*0.4;
            assert!((painted[center][c]-expected).abs()<0.005,"{name}: underpaint channel{c}: {:?}, expected{expected}",painted[center]);
        }}
        assert_eq!(painted[0],before[0],"{name}/{space:?}: distant underpaint");
        let mut canvas=Canvas::new(DocumentColor {depth:if space==BlendSpace::Linear {SampleDepth::F32} else {SampleDepth::U8},..Default::default()},space,None);
        canvas.fill(canvas.base,[0.1,0.6,0.3,0.6]);let before=canvas.composite();
        canvas.stroke(7,&brush,&dabs,dabs.len(),true);let erased=canvas.composite();
        for (i,(a,b)) in before.iter().zip(&erased).enumerate() {assert!(b[3]+0.00005>=a[3]*0.6,"{name}/{space:?}: erase exceeded ceiling at{i}: {a:?}->{b:?}");}
        for c in 0..4 {assert!((erased[center][c]-before[center][c]*0.6).abs()<0.005,"{name}/{space:?}: erase channel{c}: {:?}",erased[center]);}
        canvas.stroke(8,&brush,&dabs,dabs.len(),true);let erased_twice=canvas.composite();
        assert!((erased_twice[center][3]-before[center][3]*0.36).abs()<0.005,"{name}/{space:?}: separate erases build: {:?}",erased_twice[center]);
    }}
}

#[test]
fn engine_generated_strength_changes_buildup_without_changing_opacity_ceiling() {
    let center=(64*EXTENT[0]+64) as usize;
    for (name,mut brush) in opacity_brushes() {
        brush.diameter=32.;
        let render=|b:&layer_core::BrushSnapshot,retraces| {
            let mut canvas=Canvas::new(DocumentColor {depth:SampleDepth::F32,..Default::default()},BlendSpace::Linear,None);
            let dabs=opacity_contacts(b,retraces);canvas.stroke(7,b,&dabs,dabs.len(),false);canvas.composite()
        };
        let mut weak=brush.clone();weak.flow=0.03;
        let first_weak=render(&weak,1);let first_strong=render(&brush,1);
        assert!(first_weak[center][3]+0.01<first_strong[center][3],"{name}: Strength changes buildup: {:?} vs {:?}",first_weak[center],first_strong[center]);
        let built=render(&weak,128);
        if brush.contact.is_some_and(|c|c.dry.is_some()) {
            let lost=first_strong.iter().zip(&first_weak).filter(|(a,b)|a[3]>0. && b[3]==0.).count();
            assert!(lost>0,"{name}: lower material pressure removes eligible contacts");
            assert!(first_strong.iter().zip(&built).any(|(a,b)|a[3]>0. && b[3]==0.),"{name}: repeated low Strength still leaves ineligible contacts empty");
            for (i,after) in built.iter().enumerate() {
                assert!(after[3]<=0.40005,"{name}: low Strength retrace exceeds Opacity at{i}");
            }
        } else {
            assert!((built[center][3]-0.4).abs()<0.005,"{name}: low Strength can reach the same ceiling: {:?}",built[center]);
        }
        let mut zero=brush.clone();zero.flow=0.;let empty=render(&zero,8);
        assert!(empty.iter().all(|p|*p==[0.;4]),"{name}: zero Strength paints nothing");
    }
    use layer_core::{Stroke,StrokePoint,StrokeTool,authored::PaintHandle};
    let mut pencil=layer_core::default_brush(layer_core::DefaultBrushPreset::Pencil);
    pencil.diameter=36.;pencil.opacity=1.;pencil.color_rgba_linear=[0.,0.,0.,1.];
    let sweep=|strength| {
        let mut brush=pencil.clone();brush.flow=strength;
        let points:Vec<StrokePoint>=[16.5,112.5].into_iter().enumerate().map(|(i,x)|StrokePoint {
            position:Point {x,y:64.5},pressure:1.,tilt:[std::f32::consts::FRAC_PI_4,0.],
            twist:0.,elapsed_micros:i as u32*16_000,
        }).collect();
        let stroke=Stroke::new(StrokeId(7),SourceTarget::Paint(PaintHandle::from_index(1)),StrokeTool::Brush,brush.clone(),points).unwrap();
        let mut dabs=Vec::new();layer_engine::DabGenerator::generate(&stroke,RgbSpace::Srgb,&mut dabs);
        let mut canvas=Canvas::new(DocumentColor {depth:SampleDepth::F32,..Default::default()},BlendSpace::Linear,None);
        canvas.stroke(7,&brush,&dabs,dabs.len(),false);
        (canvas.composite(),dabs)
    };
    let (empty,zero_contacts)=sweep(0.);
    assert!(zero_contacts.is_empty() && empty.iter().all(|p|*p==[0.;4]),"Pencil: zero Strength endpoint");
    let (middle,middle_contacts)=sweep(0.75);let (full,full_contacts)=sweep(1.);
    assert!(!full_contacts.is_empty() && full_contacts.iter().all(|d|d.flow==1.),"Pencil: full Strength keeps the original contact feed");
    assert_eq!(middle_contacts.len(),full_contacts.len());
    let mut reference_contacts=full_contacts.clone();
    for ((middle,full),reference) in middle_contacts.iter().zip(&full_contacts).zip(&mut reference_contacts) {
        assert_eq!(middle.flow,1.,"Pencil: Strength never scales pigment feed");
        assert_eq!(middle.radii,full.radii,"Pencil: Strength does not change physical pen geometry");
        assert_eq!(middle.previous,full.previous);assert_eq!(middle.rotation,full.rotation);
        reference.contact[0]*=0.75;reference.previous_contact[0]*=0.75;
    }
    let mut reference_brush=pencil.clone();reference_brush.flow=1.;
    let mut canvas=Canvas::new(DocumentColor {depth:SampleDepth::F32,..Default::default()},BlendSpace::Linear,None);
    canvas.stroke(7,&reference_brush,&reference_contacts,reference_contacts.len(),false);let reference=canvas.composite();
    for (i,(a,b)) in middle.iter().zip(&reference).enumerate() {for c in 0..4 {
        assert!((a[c]-b[c]).abs()<0.00002,"Pencil: Strength equals pressure-only reference pixel{i} channel{c}: {a:?} vs {b:?}");
    }}
    assert!(full[center][3]>0.95,"Pencil: full Strength retains its original endpoint: {:?}",full[center]);
    assert!(middle.iter().chain(&full).all(|p|p[..3]==[0.;3]),"Pencil: black pigment stays black in premultiplied pixels");
    pencil.flow=0.75;let mut canvas=Canvas::new(DocumentColor {depth:SampleDepth::F32,..Default::default()},BlendSpace::Linear,None);
    let dabs=opacity_contacts(&pencil,16);canvas.stroke(7,&pencil,&dabs,dabs.len(),false);let built=canvas.composite();
    assert!(built[center][3]>0.98,"Pencil: eligible contacts still build on retracing: {:?}",built[center]);
    println!("Pencil black sweep: Strength75 alpha={}, Strength100 alpha={}, retraced Strength75 alpha={}",middle[center][3],full[center][3],built[center][3]);
}

#[test]
fn engine_generated_uniform_contacts_lay_one_even_coat_however_the_sweep_is_divided() {
    use layer_core::{DefaultBrushPreset as P,Stroke,StrokePoint,StrokeTool,authored::PaintHandle};
    let glaze=layer_core::default_brush(P::TransparentGlaze);
    let mut opaque_glaze=glaze.clone();opaque_glaze.opacity=1.;
    let mut weak_pen=layer_core::default_brush(P::GPen);weak_pen.flow=0.3;
    let mut darkening=layer_core::default_brush(P::Monoline);darkening.rendering.blend_mode=BrushBlendMode::Multiply;
    let mut screened=darkening.clone();(screened.rendering.blend_mode,screened.opacity)=(BrushBlendMode::Screen,0.6);
    for (name,mut brush) in [("Multiply Monoline",darkening),("translucent Screen Monoline",screened),
        ("Transparent Glaze",glaze),("opaque Transparent Glaze",opaque_glaze),
        ("Monoline",layer_core::default_brush(P::Monoline)),
        ("Marker",layer_core::default_brush(P::Marker)),("weak G-Pen",weak_pen)] {
        brush.diameter=42.;brush.color_rgba_linear=[0.1,0.2,0.6,1.];brush.stabilization.strength=0.;
        let contacts=|inputs:u32| {
            let points:Vec<StrokePoint>=(0..=inputs).map(|i|StrokePoint {
                position:Point {x:8.5+111.*i as f32/inputs as f32,y:64.5},pressure:1.,tilt:[0.;2],
                twist:0.,elapsed_micros:i*8_000,
            }).collect();
            let stroke=Stroke::new(StrokeId(7),SourceTarget::Paint(PaintHandle::from_index(1)),StrokeTool::Brush,brush.clone(),points).unwrap();
            let mut dabs=Vec::new();layer_engine::DabGenerator::generate(&stroke,RgbSpace::Srgb,&mut dabs);dabs
        };
        let (swept,divided)=(contacts(1),contacts(40));
        if brush.contact.is_some() {
            assert!(swept.len()==2 && divided.len()>4,"{name}: {} and {} contacts",swept.len(),divided.len());
        } else {
            assert!(swept.len()>4 && divided.len()>4,"{name}: {} and {} stamps",swept.len(),divided.len());
        }
        for space in BlendSpace::ALL {
            let (depth,tolerance)=if space==BlendSpace::Linear {(SampleDepth::F32,2e-4)} else {(SampleDepth::U8,1.2/255.)};
            let draw=|dabs:&[Dab]| {
                let mut canvas=Canvas::new(DocumentColor {depth,..Default::default()},space,None);
                if brush.rendering.blend_mode!=BrushBlendMode::Normal {canvas.fill(canvas.base,[0.8,0.7,0.5,1.]);}
                canvas.stroke(7,&brush,dabs,dabs.len(),false);canvas.composite()
            };
            let (once,coat)=(draw(&swept),draw(&divided));
            let centre=coat[(64*EXTENT[0]+64) as usize];
            assert!(centre[3]>0.1,"{name}/{space:?}: the stroke paints: {centre:?}");
            for (i,(a,b)) in once.iter().zip(&coat).enumerate() {for c in 0..4 {
                assert!((a[c]-b[c]).abs()<tolerance,"{name}/{space:?}: pixel{i} channel{c} depends on contact spacing: {a:?} vs {b:?}");
            }}
            for y in 0..EXTENT[1] as usize {
                let row=&coat[y*EXTENT[0] as usize..][..EXTENT[0] as usize];
                if brush.contact.is_none() && row[64][3] < f64::from(brush.opacity) - 1e-3 {continue;}
                for x in 40..=88 {for c in 0..4 {
                    assert!((row[x][c]-row[64][c]).abs()<tolerance,"{name}/{space:?}: uneven coat at ({x},{y}) channel{c}: {:?} vs {:?}",row[x],row[64]);
                }}
            }
        }
    }
}

#[test]
fn engine_generated_opacity_ceiling_is_invariant_to_contact_batch_partition() {
    for (name,brush) in opacity_brushes() {for space in BlendSpace::ALL {
        let mut brush=brush.clone();brush.flow=0.07;let dabs=opacity_contacts(&brush,4);
        let draw=|chunk| {
            let mut canvas=Canvas::new(DocumentColor {depth:if space==BlendSpace::Linear {SampleDepth::F32} else {SampleDepth::U16},..Default::default()},space,None);
            canvas.fill(canvas.base,[0.1,0.6,0.3,0.6]);canvas.stroke(7,&brush,&dabs,chunk,false);canvas.composite()
        };
        let separate=draw(1);let together=draw(dabs.len());
        let tolerance=if space==BlendSpace::Linear {0.00005} else {0.0001};
        for (i,(a,b)) in separate.iter().zip(together).enumerate() {for c in 0..4 {
            assert!((a[c]-b[c]).abs()<tolerance,"{name}/{space:?}: batch partition pixel{i} channel{c}: {a:?} vs {b:?}");
        }}
    }}
}

#[test]
fn engine_generated_smudge_strength_zero_is_noop_and_opacity_bounds_retraces() {
    let mut brush=layer_core::default_brush(layer_core::DefaultBrushPreset::Smudge);
    brush.diameter=64.;brush.flow=1.;brush.wet_mix.attack=1.;brush.wet_mix.pull=1.;
    brush.wet_mix.blur=0.;brush.wet_mix.mix_space=layer_core::ColorMixSpace::LinearRgb;
    let draw=|strength:f32,opacity:f32,chunk:usize| {
        let mut canvas=Canvas::new(DocumentColor {depth:SampleDepth::F32,..Default::default()},BlendSpace::Linear,None);
        canvas.fill(canvas.base,[0.,0.,0.,1.]);
        canvas.paint(canvas.base,test_style(BrushExecution::Dry),soft([1066.,64.],[1.;4],1000.,1.));
        let before=canvas.composite();let mut brush=brush.clone();brush.flow=strength;brush.opacity=opacity;
        let dabs=opacity_contacts(&brush,8);canvas.stroke(7,&brush,&dabs,chunk.min(dabs.len()).max(1),false);
        (before,canvas.composite())
    };
    for (strength,opacity) in [(0.,1.),(0.,0.4),(1.,0.)] {for chunk in [1,usize::MAX] {
        let mut cursor=layer_engine::DabGenerator::default();let mut cursor_brush=brush.clone();
        cursor_brush.flow=strength;cursor_brush.opacity=opacity;
        let contacts=cursor.cursor_contacts(layer_core::StrokePoint {position:Point {x:64.5,y:64.5},
            pressure:1.,tilt:[0.;2],twist:0.,elapsed_micros:0},&cursor_brush);
        assert!(contacts.iter().any(|d|d.radii.iter().all(|r|*r>0.)),"zero brush keeps cursor geometry");
        let (before,after)=draw(strength,opacity,chunk);
        assert_eq!(before,after,"Smudge Strength={strength} Opacity={opacity} chunk={chunk}: noop");
    }}
    for chunk in [1,usize::MAX] {
        let (before,full)=draw(1.,1.,chunk);let (_,limited)=draw(1.,0.4,chunk);
        let mut largest_full=0f64;let mut largest_limited=0f64;
        for (i,((before,full),limited)) in before.iter().zip(&full).zip(&limited).enumerate() {
            assert!((limited[3]-before[3]).abs()<0.00002,"Smudge chunk={chunk}: opaque underpaint at{i}");
            for c in 0..3 {
                let full=(full[c]-before[c]).abs();let limited=(limited[c]-before[c]).abs();
                largest_full=largest_full.max(full);largest_limited=largest_limited.max(limited);
                assert!(limited<=0.40002,"Smudge chunk={chunk}: stroke budget pixel{i} channel{c}: {limited}");
            }
        }
        assert!(largest_full>0.5,"Smudge chunk={chunk}: the uncapped stroke visibly moves underpaint ({largest_full})");
        assert!(largest_limited>0.01 && largest_limited+0.1<largest_full,
            "Smudge chunk={chunk}: partial Opacity preserves a smaller real effect ({largest_limited} vs {largest_full})");
    }
}

#[test]
fn dither_prediction_forks_committed_exposure_and_preserves_prior_tiles() {
    for (preset,cell_size) in [(layer_core::DefaultBrushPreset::DitherBlender,1.),
        (layer_core::DefaultBrushPreset::DitherBlender,3.),(layer_core::DefaultBrushPreset::ScatterBlender,4.)] {
    let mut brush = layer_core::default_brush(preset);
    brush.stabilization.strength = 0.03;
    brush.blender.cell_size = cell_size;
    brush.diameter = 48.;
    brush.opacity = 0.4;
    brush.blender.reach = 0.5;
    brush.flow = 0.08;
    let mut dabs = opacity_contacts(&brush, 2);
    for (i, dab) in dabs.iter_mut().enumerate() {
        let scale = [1., 0.3, 1.4, 0.6][i % 4];
        dab.radii = [dab.radii[0] * scale, dab.radii[1] * scale * 0.5];
        let angle = i as f32 * 0.13;
        dab.rotation = [angle.cos(), angle.sin()];
        if i % 7 == 3 { dab.center.x = 300.; }
    }
    let split = dabs.len() / 2;
    let send = |canvas: &mut Canvas, contacts: &[Dab], kind, start, end| {
        let style = DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
        let damage = contacts.iter().fold(Rect::EMPTY, |r, d| r.union(d.bounds()));
        let batch = DabBatch { stroke_id: StrokeId(100), dab_count: contacts.len() as u32,
            kind, stroke_start: start, stroke_end: end, ..crate::test_support::dab_batch(canvas.base, style, damage) };
        crate::test_support::submit_ready(&mut canvas.r, FramePacket { dabs: contacts, dab_batches: &[batch], ..packet(canvas.document.scene(), canvas.extent) }).unwrap();
    };
    let mut preview = Canvas::at(DocumentColor { depth: SampleDepth::F32, ..Default::default() }, BlendSpace::Linear, None, [512, 128]);
    let mut reference = Canvas::at(DocumentColor { depth: SampleDepth::F32, ..Default::default() }, BlendSpace::Linear, None, [512, 128]);
    for canvas in [&mut preview, &mut reference] {
        canvas.fill(canvas.base, [0.1, 0.6, 0.3, 0.6]);
        canvas.paint(canvas.base, test_style(BrushExecution::Dry), soft([1066., 64.], [0.9, 0.1, 0.05, 1.], 1000., 1.));
    }
    let untouched = preview.composite();
    send(&mut preview, &dabs[..split], DabBatchKind::Preview, true, false);
    let predicted_initial = preview.pixels();
    assert_ne!(predicted_initial, untouched, "first-touch prediction transports actual pigment");
    assert_eq!(preview.composite(), untouched, "cancel first-touch prediction restores untouched paint");
    send(&mut reference, &dabs[..split], DabBatchKind::Persistent, true, false);
    assert_eq!(predicted_initial, reference.pixels(), "first-touch prediction equals the same committed segment");
    send(&mut preview, &dabs[..split], DabBatchKind::Persistent, true, false);
    let committed = preview.pixels();
    send(&mut preview, &dabs[split..], DabBatchKind::Preview, false, false);
    let predicted = preview.pixels();
    send(&mut reference, &dabs[split..], DabBatchKind::Persistent, false, true);
    let expected = reference.pixels();
    assert_ne!(predicted, committed, "prediction transports actual pigment");
    assert_eq!(predicted, expected, "prediction equals the same committed continuation");
    assert_eq!(preview.composite(), committed, "cancel prediction restores committed paint");
    send(&mut preview, &dabs[split..], DabBatchKind::Persistent, false, true);
    assert_eq!(preview.pixels(), expected, "prediction leaves committed exposure untouched");
    }
}

#[test]
fn engine_generated_partial_opacity_prediction_forks_and_preserves_committed_budget() {
    let (_,mut brush)=opacity_brushes()[0].clone();brush.flow=0.08;
    let dabs=opacity_contacts(&brush,2);let split=2;
    let send=|canvas:&mut Canvas,contacts:&[Dab],kind,start,end| {
        let mut style=DabStyle::for_brush(&brush,layer_core::StrokeTool::Brush);style.blend_space=canvas.space;
        let damage=contacts.iter().fold(Rect::EMPTY,|r,d|r.union(d.bounds()));
        let batch=DabBatch {stroke_id:StrokeId(7),dab_count:contacts.len() as u32,kind,stroke_start:start,stroke_end:end,
            ..crate::test_support::dab_batch(canvas.base,style,damage)};
        crate::test_support::submit_ready(&mut canvas.r, FramePacket {dabs:contacts,dab_batches:std::slice::from_ref(&batch),
            ..packet(canvas.document.scene(),canvas.extent)}).unwrap();
    };
    let mut preview=Canvas::new(DocumentColor {depth:SampleDepth::F32,..Default::default()},BlendSpace::Linear,None);
    let mut reference=Canvas::new(DocumentColor {depth:SampleDepth::F32,..Default::default()},BlendSpace::Linear,None);
    for canvas in [&mut preview,&mut reference] {send(canvas,&dabs[..split],DabBatchKind::Persistent,true,false);}
    let committed=preview.pixels();assert!(committed.iter().any(|p|p[3]>0. && p[3]<0.39));
    send(&mut preview,&dabs[split..],DabBatchKind::Preview,false,false);let predicted=preview.pixels();
    send(&mut reference,&dabs[split..],DabBatchKind::Persistent,false,true);let expected=reference.pixels();
    assert!(predicted.iter().zip(&committed).any(|(a,b)|a[3]>b[3]+0.0001),"prediction paints a real continuation");
    for (i,(a,b)) in predicted.iter().zip(&expected).enumerate() {for c in 0..4 {
        assert!((a[c]-b[c]).abs()<0.00002,"partial Opacity prediction pixel{i} channel{c}: {a:?} vs {b:?}");
    }}
    assert_eq!(preview.composite(),committed,"cancel prediction preserves committed pixels");
    send(&mut preview,&dabs[split..],DabBatchKind::Persistent,false,true);
    assert_eq!(preview.pixels(),expected,"prediction cannot consume the real stroke's budget");
}

#[test]
fn engine_generated_opacity_keeps_later_opaque_pigment_changes_inside_the_stroke() {
    use layer_core::{Stroke,StrokePoint,StrokeTool,authored::PaintHandle};
    let (_,mut brush)=opacity_brushes()[1].clone();brush.spacing=0.1;
    brush.color_rgba_linear=[1.,0.,0.,1.];brush.color_dynamics.stamp_hue_jitter=0.4;
    let stroke=Stroke::new(StrokeId(7),SourceTarget::Paint(PaintHandle::from_index(1)),StrokeTool::Brush,brush.clone(),
        [56.5,72.5].into_iter().enumerate().map(|(i,x)|StrokePoint {position:Point {x,y:64.5},
            pressure:1.,tilt:[0.;2],twist:0.,elapsed_micros:i as u32*16_000}).collect::<Vec<_>>()).unwrap();
    let mut generated=Vec::new();layer_engine::DabGenerator::generate(&stroke,RgbSpace::Srgb,&mut generated);
    let first=*generated.iter().find(|d|coverage(d,[64,64])==1.).unwrap();
    let last=*generated.iter().find(|d|coverage(d,[64,64])==1. && d.color_rgba_linear!=first.color_rgba_linear).unwrap();
    for dab in [first,last] {assert_eq!(dab.flow*dab.color_rgba_linear[3],1.);}
    let dabs=[first,last];let center=(64*EXTENT[0]+64) as usize;let mut rows=Vec::new();
    for space in BlendSpace::ALL {for chunk in [1,2] {for background in [None,Some([0.1,0.6,0.3,0.6]),Some(first.color_rgba_linear)] {for opacity in [1f32,0.4,0.01,0.001] {
        let mut canvas=Canvas::new(DocumentColor {depth:if space==BlendSpace::Linear {SampleDepth::F32} else {SampleDepth::U8},..Default::default()},space,None);
        if let Some(color)=background {canvas.fill(canvas.base,color);}
        let before=canvas.composite()[center];brush.opacity=opacity;
        let mut style=DabStyle::for_brush(&brush,StrokeTool::Brush);style.blend_space=space;
        assert!(style.is_stamp() && !style.stamp_wet_mix(),"{space:?}: a dry stamp stroke");
        canvas.styled_stroke(7,style.clone(),&dabs,chunk);let actual=canvas.composite()[center];
        let expected:[f64;4]=std::array::from_fn(|c|before[c]*(1.-f64::from(opacity))+
            if c==3 {f64::from(opacity)} else {
                let color=f64::from(last.color_rgba_linear[c]);
                (if space==BlendSpace::Perceptual {RgbSpace::Srgb.encode(color)} else {color})*f64::from(opacity)
            });
        eprintln!("pigment-opacity background={background:?} opacity={opacity} first={:?} later={:?} actual={actual:?} expected={expected:?}",
            first.color_rgba_linear,last.color_rgba_linear);
        rows.push((space,chunk,background,opacity,actual,expected));
        if chunk==1 && opacity==0.4 {
            let mut preview=Canvas::new(DocumentColor {depth:if space==BlendSpace::Linear {SampleDepth::F32} else {SampleDepth::U8},..Default::default()},space,None);
            if let Some(color)=background {preview.fill(preview.base,color);}
            let send=|canvas:&mut Canvas,batch_dabs:&[Dab],kind,start,end| {
                let damage=batch_dabs.iter().fold(Rect::EMPTY,|r,d|r.union(d.bounds()));
                let batch=DabBatch {stroke_id:StrokeId(7),dab_count:batch_dabs.len() as u32,kind,stroke_start:start,stroke_end:end,
                    ..crate::test_support::dab_batch(canvas.base,style.clone(),damage)};
                crate::test_support::submit_ready(&mut canvas.r, FramePacket {dabs:batch_dabs,dab_batches:std::slice::from_ref(&batch),
                    blend_space:space,..packet(canvas.document.scene(),canvas.extent)}).unwrap();
            };
            let mut off_center = last;
            off_center.center = Point { x: 8.5, y: 8.5 };
            off_center.radii = [4.0, 4.0];
            send(&mut preview,&[first, off_center],DabBatchKind::Persistent,true,false);let committed=preview.pixels();
            if background.is_none() {
                let laid:[f64;4]=std::array::from_fn(|c| if c==3 {0.4} else {
                    let color=f64::from(first.color_rgba_linear[c]);
                    (if space==BlendSpace::Perceptual {RgbSpace::Srgb.encode(color)} else {color})*0.4
                });
                for c in 0..4 {assert!((committed[center][c]-laid[c]).abs()<if space==BlendSpace::Linear {0.00001} else {0.004},
                    "{space:?}: the first pigment lays at the stroke's Opacity: {:?} vs {laid:?}",committed[center]);}
            }
            send(&mut preview,&[last],DabBatchKind::Preview,false,false);let predicted=preview.pixels();
            if background.is_none() {
                assert!(predicted[center][0]<committed[center][0]-0.3 && (predicted[center][3]-0.4).abs()<0.004,
                    "{space:?}: prediction repaints the first pigment at the same Opacity: {:?} after {:?}",predicted[center],committed[center]);
            }
            for c in 0..4 {assert!((predicted[center][c]-actual[c]).abs()<0.00002,"{space:?}: pigment prediction {:?} vs {actual:?}",predicted[center]);}
            assert_eq!(preview.composite(),committed,"{space:?}: cancel pigment prediction");
            send(&mut preview,&[last],DabBatchKind::Persistent,false,true);
            assert_eq!(preview.pixels()[center],actual,"{space:?}: prediction preserves stroke-start underpaint");
        }
    }}}}
    for (space,chunk,background,opacity,actual,expected) in rows {
        for c in 0..4 {assert!((actual[c]-expected[c]).abs()<if space==BlendSpace::Linear {0.00001} else {0.004},
            "{space:?} chunk={chunk}: later opaque pigment must repaint within the stroke without increasing its Opacity ceiling: background={background:?}, opacity={opacity}, channel{c}, actual={actual:?}, expected={expected:?}");}
    }

}

#[test]
fn partial_opacity_group_reference_covers_non_normal_blends_and_alpha_lock() {
    let (_,mut brush)=opacity_brushes()[1].clone();brush.flow=0.3;
    brush.color_dynamics.stamp_hue_jitter=0.4;let dabs=opacity_contacts(&brush,2);
    assert!(dabs.iter().any(|d|d.color_rgba_linear!=dabs[0].color_rgba_linear));
    for space in BlendSpace::ALL {for (mode,locked) in [(BrushBlendMode::Multiply,false),
        (BrushBlendMode::Overlay,false),(BrushBlendMode::Normal,true)] {for chunk in [1,dabs.len()] {
        let draw=|opacity| {
            let mut canvas=Canvas::new(DocumentColor {depth:if space==BlendSpace::Linear {SampleDepth::F32} else {SampleDepth::U16},..Default::default()},space,None);
            canvas.fill(canvas.base,[0.1,0.6,0.3,0.6]);let before=canvas.composite();
            let mut style=DabStyle::for_brush(&brush,layer_core::StrokeTool::Brush);
            style.opacity=opacity;style.alpha_locked=locked;style.rendering.blend_mode=mode;
            canvas.styled_stroke(7,style,&dabs,chunk);(before,canvas.composite())
        };
        let (before,full)=draw(1.);let (_,limited)=draw(0.4);
        assert!(full.iter().zip(&before).any(|(a,b)|(a[0]-b[0]).abs()>0.01),"{space:?}/{mode:?}: real pigment change");
        for (i,((b,g),f)) in before.iter().zip(&full).zip(&limited).enumerate() {for c in 0..4 {
            let expected=b[c]*0.6+g[c]*0.4;
            assert!((f[c]-expected).abs()<0.00002,"{space:?}/{mode:?} locked={locked} chunk={chunk} pixel{i} channel{c}: {f:?} expected={expected} full={g:?} before={b:?}");
            if locked && c==3 {assert!((f[c]-b[c]).abs()<0.00002,"alpha lock preserves partial underpaint");}
        }}
    }}}
}

#[test]
fn partial_opacity_clone_matches_full_stroke_group_over_colored_translucent_source() {
    let (_,mut brush)=opacity_brushes()[1].clone();brush.flow=0.3;let dabs=opacity_contacts(&brush,2);
    for accumulation in [BrushAccumulation::Flow,BrushAccumulation::Uniform] {
    for space in BlendSpace::ALL {for chunk in [1,dabs.len()] {
        let draw=|opacity,offset| {
            let mut canvas=Canvas::new(DocumentColor {depth:if space==BlendSpace::Linear {SampleDepth::F32} else {SampleDepth::U8},..Default::default()},space,None);
            canvas.fill(canvas.base,[0.1,0.6,0.3,0.3]);
            canvas.paint(canvas.base,test_style(BrushExecution::Dry),soft([20.,64.],[0.8,0.1,0.2,0.3],12.,1.));
            canvas.paint(canvas.base,test_style(BrushExecution::Dry),soft([44.,64.],[0.1,0.2,0.9,0.8],12.,1.));
            let before=canvas.composite();
            assert!((before[64*128+20][3]-before[64*128+44][3]).abs()>0.2,"Clone source has varying alpha");
            assert!((0..3).any(|c|(before[64*128+20][c]-before[64*128+44][c]).abs()>0.1),"Clone source has varying color");
            let mut style=DabStyle::for_brush(&brush,layer_core::StrokeTool::Brush);style.opacity=opacity;
            style.execution=BrushExecution::Clone;style.rendering.accumulation=accumulation;
            style.retouch=Some(layer_core::Retouch {source:layer_core::RetouchSource::Editing,offset,
                ..Default::default()});
            canvas.styled_stroke(7,style,&dabs,chunk);(before,canvas.composite())
        };
        let (before,full)=draw(1.,[-48.,0.]);let (_,limited)=draw(0.4,[-48.,0.]);
        assert!(full.iter().zip(&before).any(|(a,b)|(a[3]-b[3]).abs()>0.01),"{space:?}: Clone copies source alpha");
        for (i,((b,g),f)) in before.iter().zip(&full).zip(&limited).enumerate() {for c in 0..4 {
            let expected=b[c]*0.6+g[c]*0.4;
            assert!((f[c]-expected).abs()<0.00002,"{accumulation:?}/{space:?}: Clone group chunk={chunk} pixel{i} channel{c}: {f:?} expected={expected} full={g:?} before={b:?}");
        }}
        let (before,empty)=draw(0.4,[-256.,0.]);
        assert_eq!(before,empty,"{space:?}: transparent out-of-domain Clone source is a noop");
    }}}
}

#[test]
fn saturated_dry_retraces_preserve_exact_rgba_with_varying_pressure() {
    use layer_core::{Stroke,StrokePoint,StrokeTool,authored::PaintHandle};
    for preset in [layer_core::DefaultBrushPreset::Pencil,layer_core::DefaultBrushPreset::GPen] {
    let mut brush=layer_core::default_brush(preset);
    brush.diameter=64.;brush.flow=1.;brush.color_rgba_linear=[0.,1.,0.,1.];
    let points=(0..9).map(|i|StrokePoint {position:Point {x:if i%2==0 {32.5} else {95.5},y:64.5},
        pressure:[0.3,0.6,0.95][i%3],tilt:[std::f32::consts::FRAC_PI_4,0.],twist:0.,
        elapsed_micros:i as u32*16_000}).collect::<Vec<_>>();
    let stroke=Stroke::new(StrokeId(7),SourceTarget::Paint(PaintHandle::from_index(1)),StrokeTool::Brush,brush.clone(),points).unwrap();
    let mut dabs=Vec::new();layer_engine::DabGenerator::generate(&stroke,RgbSpace::Srgb,&mut dabs);
    assert!(dabs.iter().any(|d|d.contact[0]!=dabs[0].contact[0]),"{preset:?}: real contacts vary pressure");
    for space in BlendSpace::ALL {for chunk in [1,dabs.len()] {for opacity in [1.,0.4] {for erase in [false,true] {
        let mut canvas=Canvas::new(DocumentColor {depth:if space==BlendSpace::Linear {SampleDepth::F32} else {SampleDepth::U8},..Default::default()},space,None);
        if !erase {canvas.fill(canvas.base,brush.color_rgba_linear);}
        let before=canvas.composite();brush.opacity=opacity;
        let mut style=DabStyle::for_brush(&brush,if erase {StrokeTool::Eraser} else {StrokeTool::Brush});
        assert_eq!(style.execution,BrushExecution::Dry);style.wet_mix.dilution=1.;for dab in &mut dabs {dab.dilution=1.;}
        canvas.styled_stroke(7,style,&dabs,chunk);let after=canvas.composite();
        assert_eq!(after,before,"{preset:?}/{space:?}: saturated same-pigment/transparent erase Opacity={opacity} erase={erase} chunk={chunk}");
    }}}}
    }
}

#[test]
fn partial_analytic_display_averages_current_and_stroke_start_over_the_same_footprint() {
    let pigment=[0.8f32,0.1,0.4,0.7];
    for extent in [[131,129],[130,130]] {for space in BlendSpace::ALL {
        let mut canvas=Canvas::at(DocumentColor {depth:if space==BlendSpace::Linear {SampleDepth::F32} else {SampleDepth::U8},..Default::default()},space,None,extent);
        let r=&mut canvas.r;
        let convert=|mut p:[f64;4],encode:bool| {
            if space==BlendSpace::Perceptual && p[3]>0. {for c in 0..3 {
                p[c]=(if encode {RgbSpace::Srgb.encode(p[c]/p[3])} else {RgbSpace::Srgb.decode(p[c]/p[3])})*p[3];
            }}p
        };
        let background=r.create_page_surface(&r.raster_tiers.paint,"varying translucent stroke start");
        let current=r.create_page_surface(&r.raster_tiers.paint,"partially painted current pixels");
        for opacity in [0.4f32,0.01,0.001] {for mode in [DabMode::Paint,DabMode::Erase] {
            let mut b=Vec::new();let mut f=Vec::new();
            for y in 0..PAGE_SIZE {for x in 0..PAGE_SIZE {
                if x>=extent[0] || y>=extent[1] {b.push([0.;4]);f.push([0.;4]);continue;}
                let a=if (x+y)%2==0 {0.2} else {0.8};
                let original=[(0.1+0.3*f64::from(x%3))*a,(0.2+0.2*f64::from(y%3))*a,0.5*a,a];
                let bg=convert(original,true);let source=if mode==DabMode::Erase {[0.;4]} else {
                    [if space==BlendSpace::Perceptual {RgbSpace::Srgb.encode(0.8)} else {0.8},
                    if space==BlendSpace::Perceptual {RgbSpace::Srgb.encode(0.1)} else {0.1},
                    if space==BlendSpace::Perceptual {RgbSpace::Srgb.encode(0.4)} else {0.4},1.]};
                let painted=convert(std::array::from_fn(|c|bg[c]*(1.-f64::from(opacity)*0.3)+source[c]*f64::from(opacity)*0.3),false);
                b.push(original.map(|v|v as f32));f.push(painted.map(|v|v as f32));
            }}
            for (surface,pixels) in [(&background,&b),(&current,&f)] {
                let bytes:Vec<_>=pixels.iter().flat_map(|p|p.iter().flat_map(|v|v.to_le_bytes())).collect();
                crate::test_support::upload_page(r,&surface.texture,&bytes);
            }
            for block in [1u32,2,4] {
                r.preview_level=block.trailing_zeros();r.preview_contribution=true;
                let mut style=crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::GPen);
                style.opacity=opacity;style.mode=mode;style.blend_space=space;
                assert!(crate::dry_material::display_preview_eligible(&style));
                let mut dab=soft([64.5;2],pigment,200.,1.);dab.flow=0.25;
                let mut batch=crate::test_support::dab_batch(canvas.base,style,Rect::from_extent(extent));batch.kind=DabBatchKind::Preview;
                assert!(!r.compact_preview_contribution(&batch),"partial Opacity needs complete RGBA");
                crate::test_support::submit_encoded(r,|r,encoder| {
                    r.prepare_uploads(FramePacket {dabs:&[dab],dab_batches:std::slice::from_ref(&batch),..packet(canvas.document.scene(),extent)},&mut [Vec::new()],encoder).unwrap();
                    r.prepare_records(std::iter::once(material_sources::dry_record(PixelRect::full(extent),0..1,[0;16])),encoder).unwrap();
                    r.ensure_texture_set(&batch.style).unwrap();});
                r.queue.write_buffer(&r.target_buffer,0,target_bytes(&TargetGpu::new([0;2],extent,extent)));
                let size=[PAGE_SIZE/block;2];let mut output=resident::Resident::unwritten(create_page_surface(&r.device,size,r.device.working_format(),"partial display reference output",&r.raster_tiers.paint));
                let output_name=layer_core::raster::ContentName::fresh();
                crate::test_support::submit_encoded(r,|r,encoder| {
                    let receipt=encoder.submission();let write=output.initialize(&receipt).unwrap();
                    let sources=create_material_bind_group(&r.device,&r.material_layout,&[&current.view;9],&r.dab_buffer,&r.empty_scalar_view,&background.view,wgpu::BindingResource::Buffer(r.material_records.binding()));
                    let binding=crate::test_support::dry_output(r, &write);
                    let display=crate::test_support::dry_display(r,&batch,[&current.view;9],&write);
                    let mut needs=crate::compile::Needs::default();
                    needs.style(r,&batch.style,crate::dry_material::Reach::of_dabs(std::slice::from_ref(&dab)),false,batch.kind==DabBatchKind::Preview);
                    pollster::block_on(needs.prepare(&r.compilation)).unwrap();
                    r.encode_dry_material_jobs(encoder,0,&batch,&[crate::dry_material::Job {output:binding,source:sources,display,coordinate:[0;2],
                            coverage: false,
                            record_offset: 0,
                            dabs: 0..batch.dab_count,
                            dirty: PixelRect::full(extent),
                        }],
                    );
                    write.encoded(output_name).publish(&encoder.submission());
                });
                let actual=crate::test_support::float_pixels(r,&output.read(output_name,None).unwrap().value().texture);
                for y in 0..size[1] {for x in 0..size[0] {
                    let start=[x*block,y*block];let end=[(start[0]+block).min(extent[0]),(start[1]+block).min(extent[1])];
                    let mut original=[0.;4];let mut painted=[0.;4];
                    if start[0]<end[0] && start[1]<end[1] {
                        for py in start[1]..end[1] {for px in start[0]..end[0] {let i=(py*PAGE_SIZE+px) as usize;
                            let [start_paint,paint]=[b[i],f[i]].map(|pixel|convert(pixel.map(f64::from),true));
                            for c in 0..4 {original[c]+=start_paint[c];painted[c]+=paint[c];}
                        }}let n=f64::from((end[0]-start[0])*(end[1]-start[1]));for c in 0..4 {original[c]/=n;painted[c]/=n;}
                    }
                    let mut expected=convert(painted,false);
                    if start[0]<extent[0] && start[1]<extent[1] {
                        let (bg,old)=(original,painted);
                        let q=f64::from(dab.flow*dab.color_rgba_linear[3]);
                        expected=convert(std::array::from_fn(|c| {
                            let source=if mode==DabMode::Erase {0.} else if c==3 {1.} else if space==BlendSpace::Perceptual {RgbSpace::Srgb.encode(f64::from(pigment[c]))} else {f64::from(pigment[c])};
                            old[c]*(1.-q)+(bg[c]*(1.-f64::from(opacity))+source*f64::from(opacity))*q
                        }),false);
                    }
                    let a=actual[(y*size[0]+x) as usize];for c in 0..4 {assert!((f64::from(a[c])-expected[c]).abs()<0.000002,
                        "{extent:?} {space:?}/{mode:?} O={opacity} block={block} ({x},{y}) channel{c}: {a:?} expected={expected:?}");}
                }}
            }
        }}
    }}
}

fn assert_partial_scaled_prediction(
    preset: layer_core::DefaultBrushPreset,
    space: BlendSpace,
    opacity: f32,
    scale: f32,
    erase: bool,
    first: Dab,
    last: Dab,
) {
    let create = || Canvas::at(
        DocumentColor { depth: if space == BlendSpace::Linear { SampleDepth::F32 } else { SampleDepth::U8 }, ..Default::default() },
        space,
        None,
        [1024; 2],
    );
    let mut preview = create();
    let mut reference = create();
    let mut quiet = create();
    let side = (1024.0 * scale).round() as u32;
    let submit = |canvas: &mut Canvas, dabs: &[Dab], batches: &[DabBatch], publish: bool| {
        let mut frame = packet(canvas.document.scene(), canvas.extent);
        frame.composite_all = false;
        frame.view.document_to_surface = [scale, 0., 0., scale, 0., 0.];
        frame.view.width_px = side;
        frame.view.height_px = side;
        let frame = FramePacket { dabs, dab_batches: batches, blend_space: space, ..frame };
        if publish {
            crate::test_support::submit_published(&mut canvas.r, frame);
        } else {
            crate::test_support::submit_ready(&mut canvas.r, frame).unwrap();
        }
    };
    let send = |canvas: &mut Canvas, dabs: &[Dab], batches: &[DabBatch]| submit(canvas, dabs, batches, false);
    let level = crate::display_mips::view_level([scale, 0., 0., scale, 0., 0.], 3).unwrap();
    let reduced = |canvas: &Canvas| canvas.r.scale_display.as_ref().unwrap().shows_current_reduced_grid(level as i32, PixelRect::full(canvas.extent));
    for canvas in [&mut preview, &mut reference, &mut quiet] {
        canvas.paint(canvas.base, test_style(BrushExecution::Dry), soft([512.; 2], [0.1, 0.6, 0.3, 0.6], 2000., 1.));
        canvas.paint(canvas.base, test_style(BrushExecution::Dry), soft([480., 512.], [0.8, 0.1, 0.2, 0.4], 38., 1.));
        canvas.paint(canvas.base, test_style(BrushExecution::Dry), soft([544., 512.], [0.1, 0.2, 0.9, 0.8], 27., 1.));
    }
    let mut style = crate::layer_tests::preset_style(preset);
    style.opacity = opacity;
    style.blend_space = space;
    style.mode = if erase { DabMode::Erase } else { DabMode::Paint };
    let mut batch = DabBatch {
        stroke_id: StrokeId(7),
        dab_count: 1,
        stroke_start: true,
        stroke_end: false,
        ..crate::test_support::dab_batch(preview.base, style, first.bounds().union(last.bounds()))
    };
    for canvas in [&mut preview, &mut reference, &mut quiet] {
        send(canvas, &[first], std::slice::from_ref(&batch));
    }
    let committed = preview.r.readback_srgb_rgba8().unwrap();
    for canvas in [&mut preview, &mut quiet] {
        submit(canvas, &[], &[], true);
    }
    batch.stroke_start = false;
    let mut unseen = last;
    unseen.flow = 0.;
    send(&mut quiet, &[unseen], std::slice::from_ref(&batch));
    send(&mut quiet, &[], &[]);
    assert!(reduced(&quiet), "{preset:?} {space:?} O={opacity} scale={scale} erase={erase}");
    let display_before = crate::scene::scale::tests::display_pixels(&quiet.r);
    batch.kind = DabBatchKind::Preview;
    send(&mut preview, &[last], std::slice::from_ref(&batch));
    assert_eq!(preview.r.preview_level, level.min(2), "{preset:?} {space:?} O={opacity} scale={scale} erase={erase}");
    assert!(!preview.r.preview_contribution);
    assert!(preview.r.preview_pages_for(batch.target).iter().all(|p| p.active().size().width < PAGE_SIZE));
    assert_ne!(crate::scene::scale::tests::display_pixels(&preview.r), display_before);
    let exact_prediction = preview.r.readback_srgb_rgba8().unwrap();
    assert_eq!(preview.r.preview_level, 0);
    send(&mut preview, &[], &[]);
    assert_eq!(preview.r.readback_srgb_rgba8().unwrap(), committed);
    assert!(reduced(&preview));
    assert_eq!(crate::scene::scale::tests::display_pixels(&preview.r), display_before);
    batch.kind = DabBatchKind::Persistent;
    batch.stroke_end = true;
    for canvas in [&mut preview, &mut reference] {
        send(canvas, &[last], std::slice::from_ref(&batch));
    }
    let accepted = preview.r.readback_srgb_rgba8().unwrap();
    assert_eq!(accepted, exact_prediction);
    assert_eq!(accepted, reference.r.readback_srgb_rgba8().unwrap());
}

#[test]
fn partial_gpen_scaled_prediction_cancels_and_exact_queries_match_commit() {
    let mut first = soft([500., 512.], [0.7, 0.2, 0.4, 1.], 110., 1.);
    first.flow = 0.08;
    let mut last = first;
    last.center.x = 550.;
    last.flow = 0.3;
    last.contact[0] = 0.7;
    for space in BlendSpace::ALL {
        for opacity in [0.4, 0.001] {
            for erase in [false, true] {
                assert_partial_scaled_prediction(layer_core::DefaultBrushPreset::GPen, space, opacity, 0.125, erase, first, last);
            }
        }
    }
}

#[test]
fn partial_dry_relief_scaled_prediction_reduces_cancels_and_matches_commit() {
    use layer_core::DefaultBrushPreset::{PastelBlock, Pencil};

    for preset in [Pencil, PastelBlock] {
        let relief = crate::layer_tests::preset_style(preset).contact.unwrap().dry.unwrap().pose(0.85).relief;
        let make_dab = |center: [f32; 2], motion: [f32; 2]| {
            let mut d = crate::tests::test_dab(center, [0.7, 0.2, 0.4, 1.], 1.);
            d.radii = [48., 32.];
            d.previous = [48., 32., 1., 0.];
            d.motion = motion;
            d.flow = 0.76;
            d.contact = [0.7, relief[0], relief[1], relief[2]];
            d.previous_contact = d.contact;
            d
        };
        let (first, last) = (make_dab([500., 512.], [16., 4.]), make_dab([548., 524.], [48., 12.]));
        for space in BlendSpace::ALL {
            for (opacity, scale, erase) in [(0.64f32, 0.5f32, false), (0.64, 0.125, false), (0.4, 0.125, true)] {
                assert_partial_scaled_prediction(preset, space, opacity, scale, erase, first, last);
            }
        }
    }
}

#[test]
fn continuous_contact_scaled_prediction_reduces_cancels_and_matches_commit() {
    use layer_core::DefaultBrushPreset as P;
    let dab_at = |c: [f32; 2], m: [f32; 2], t: f32| {
        let mut d = soft(c, [0.7, 0.2, 0.4, 1.], 56., 1.);
        d.motion = m; d.previous = [56., 56., 1., 0.];
        d.contact = [0.75, 0., t, 7.]; d.previous_contact = [0.75, 0., (t - m[0].hypot(m[1])).max(0.), 7.]; d
    };
    let send = |c: &mut Canvas, s: f32, dabs: &[Dab], batches: &[DabBatch], publish: bool| {
        let mut f = FramePacket { composite_all: false, blend_space: BlendSpace::Perceptual, dabs, dab_batches: batches, ..packet(c.document.scene(), c.extent) };
        let side = (c.extent[0] as f32 * s).round() as u32;
        f.view = ViewState { width_px: side, height_px: side, document_to_surface: [s, 0., 0., s, 0., 0.] };
        if publish { crate::test_support::submit_published(&mut c.r, f); } else { crate::test_support::submit_ready(&mut c.r, f).unwrap(); }
    };
    let (first, last) = (dab_at([500., 512.], [20., 4.], 24.), dab_at([548., 516.], [24., 4.], 48.));
    for preset in [P::Monoline, P::BrushedInk] {
        let make = || { let mut c = Canvas::at(DocumentColor::default(), BlendSpace::Perceptual, None, [1024; 2]);
            c.paint(c.base, test_style(BrushExecution::Dry), soft([512.; 2], [0.1, 0.6, 0.3, 0.6], 2000., 1.)); c };
        let (mut preview, mut reference) = (make(), make());
        let mut style = crate::layer_tests::preset_style(preset); style.blend_space = BlendSpace::Perceptual;
        let mut batch = DabBatch { stroke_id: StrokeId(7), dab_count: 1, stroke_start: true, stroke_end: false,
            ..crate::test_support::dab_batch(preview.base, style, first.bounds().union(last.bounds())) };
        for c in [&mut preview, &mut reference] { send(c, 0.5, &[first], std::slice::from_ref(&batch), true); }
        let (committed, display_before) = (preview.r.readback_srgb_rgba8().unwrap(), crate::scene::scale::tests::display_pixels(&preview.r));
        batch.stroke_start = false; batch.kind = DabBatchKind::Preview;
        send(&mut preview, 0.5, &[last], std::slice::from_ref(&batch), false);
        assert!(preview.r.preview_level > 0 && preview.r.preview_pages_for(batch.target).iter().all(|p| p.active().size().width < PAGE_SIZE), "{preset:?}");
        assert_ne!(crate::scene::scale::tests::display_pixels(&preview.r), display_before, "{preset:?}");
        let exact = preview.r.readback_srgb_rgba8().unwrap();
        assert_eq!(preview.r.preview_level, 0, "{preset:?}");
        send(&mut preview, 0.5, &[], &[], false);
        assert_eq!((preview.r.readback_srgb_rgba8().unwrap(), crate::scene::scale::tests::display_pixels(&preview.r)), (committed, display_before), "{preset:?}");
        batch.kind = DabBatchKind::Persistent; batch.stroke_end = true;
        for c in [&mut preview, &mut reference] { send(c, 0.5, &[last], std::slice::from_ref(&batch), false); }
        let accepted = preview.r.readback_srgb_rgba8().unwrap();
        assert_eq!((&accepted, &accepted), (&exact, &reference.r.readback_srgb_rgba8().unwrap()), "{preset:?}");
    }
    let mut c = Canvas::at(DocumentColor::default(), BlendSpace::Perceptual, None, [1024; 2]);
    for (preset, scale) in [(P::Monoline, 0.75), (P::BrushedInk, 0.75)] {
        let mut style = crate::layer_tests::preset_style(preset); style.blend_space = BlendSpace::Perceptual;
        let b = DabBatch { kind: DabBatchKind::Preview, stroke_id: StrokeId(11), dab_count: 1, stroke_start: true, stroke_end: false,
            ..crate::test_support::dab_batch(c.base, style, first.bounds()) };
        send(&mut c, scale, &[first], std::slice::from_ref(&b), false);
        assert_eq!(c.r.preview_level, 0, "{preset:?} scale={scale}");
    }
}

#[test]
fn cropped_compute_color_matches_full_page_for_stored_start_brushes() {
    let (extent, dirty) = ([131u32, 129], PixelRect::new(37, 41, 131, 129));
    let underpaint = |x: u32, y: u32| [-0.12 + x as f32 * 0.002, 0.18 + y as f32 * 0.003, 1.5 + (x + y) as f32 * 0.001, 0.6];
    let base_bytes: Vec<_> = (0..PAGE_SIZE).flat_map(|y| (0..PAGE_SIZE).flat_map(move |x| underpaint(x, y).into_iter().flat_map(f32::to_le_bytes))).collect();
    let mut canvas = Canvas::at(DocumentColor { depth: SampleDepth::F32, ..Default::default() }, BlendSpace::Linear, None, extent);
    let r = &mut canvas.r;
    let base = r.create_page_surface(&r.raster_tiers.paint, "cropped compute source");
    crate::test_support::upload_page(r, &base.texture, &base_bytes);
    let mut dab = soft([112.5, 110.5], [-0.15, 0.7, 1.9, 0.6], 16., 0.35);
    dab.motion = [6., 2.]; dab.previous = [16., 16., 1., 0.]; dab.contact = [0.7, 0., 24., 5.]; dab.previous_contact = [0.7, 0., 18., 5.];
    let mut style = crate::layer_tests::preset_style(layer_core::DefaultBrushPreset::TransparentGlaze);
    style.blend_space = BlendSpace::Linear;
    for (kind, block) in [(DabBatchKind::Persistent, 1u32), (DabBatchKind::Preview, 1), (DabBatchKind::Preview, 2)] {
        r.preview_level = if kind == DabBatchKind::Preview { block.trailing_zeros() } else { 0 };
        r.preview_contribution = false;
        let batch = DabBatch { kind, ..crate::test_support::dab_batch(canvas.base, style.clone(), dirty.to_rect()) };
        let run = |r: &mut WgpuRasterizer, dispatch_dirty: PixelRect| {
            let (size, name) = ([PAGE_SIZE / block; 2], layer_core::raster::ContentName::fresh());
            let mut out = resident::Resident::unwritten(create_page_surface(&r.device, size, r.device.working_format(), "cropped output", &r.raster_tiers.paint));
            let stale: Vec<_> = (0..size[0] * size[1]).flat_map(|_| [9f32, -7., 3., 0.9].into_iter().flat_map(f32::to_le_bytes)).collect();
            let init = if kind == DabBatchKind::Persistent { &base_bytes[..] } else { &stale[..] };
            r.queue.write_buffer(&r.target_buffer, 0, target_bytes(&TargetGpu::new([0; 2], extent, extent)));
            crate::test_support::submit_encoded(r, |r, encoder| {
                r.prepare_uploads(FramePacket { dabs: std::slice::from_ref(&dab), dab_batches: std::slice::from_ref(&batch), ..packet(canvas.document.scene(), extent) }, &mut [Vec::new()], encoder).unwrap();
                r.prepare_records(std::iter::once(material_sources::dry_record(dispatch_dirty, 0..1, [0; 16])), encoder).unwrap();
                r.ensure_texture_set(&batch.style).unwrap();
                let receipt = encoder.submission();
                let write = out.initialize(&receipt).unwrap();
                crate::test_support::upload_written_page(&mut r.uploads, encoder, &write, init);
                let source = create_material_bind_group(&r.device, &r.material_layout, &[&base.view; 9], &r.dab_buffer, &r.empty_scalar_view, &base.view, wgpu::BindingResource::Buffer(r.material_records.binding()));
                let display = crate::test_support::dry_display(r, &batch, [&base.view; 9], &write);
                let mut needs = crate::compile::Needs::default();
                needs.style(r, &batch.style, crate::dry_material::Reach::of_dabs(std::slice::from_ref(&dab)), false, kind == DabBatchKind::Preview);
                pollster::block_on(needs.prepare(&r.compilation)).unwrap();
                r.encode_dry_material_jobs(encoder, 0, &batch, &[crate::dry_material::Job {
                    output: crate::test_support::dry_output(r, &write), source, display, coordinate: [0; 2], coverage: false, record_offset: 0, dabs: 0..1, dirty: dispatch_dirty,
                }]);
                write.encoded(name).publish(&encoder.submission());
            });
            crate::test_support::float_pixels(r, &out.read(name, None).unwrap().value().texture)
        };
        let (cropped, full) = (run(r, dirty), run(r, PixelRect::full(extent)));
        let bits = |px: &[[f32; 4]]| px.iter().map(|p| p.map(f32::to_bits)).collect::<Vec<_>>();
        assert_eq!(bits(&cropped), bits(&full), "{kind:?} block={block}");
        if block == 1 {
            assert_eq!(cropped[(10 * PAGE_SIZE + 10) as usize].map(f32::to_bits), underpaint(10, 10).map(f32::to_bits));
            assert_ne!(cropped[(110 * PAGE_SIZE + 112) as usize].map(f32::to_bits), underpaint(112, 110).map(f32::to_bits));
        }
    }
}

#[test]
fn the_strongest_texture_never_takes_more_than_all_of_the_ink() {
    let r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut inks = 0;
    for preset in layer_core::DefaultBrushPreset::ALL {
        let mut brush = layer_core::default_brush(preset);
        let strongest = brush.maximum_grain_depth();
        let (Some(contact), Some(grain)) = (brush.contact, brush.grain.as_mut()) else { continue };
        grain.depth = strongest;
        let style = layer_render::DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
        let paper = StyleGpu::for_brush([256; 2], &style, 0, 1, &r.device, (crate::paper::Grain::FLAT, 1.)).contact_a[1];
        assert!(paper <= if contact.dry.is_some() { 2. } else { 1. }, "{preset:?}: {paper}");
        inks += usize::from(contact.dry.is_none() && strongest > 1.);
    }
    assert!(inks > 0);
}

fn behind_or_shade_expected(mode: BrushBlendMode, dst: [f64; 4], src: [f64; 4], alpha_locked: bool) -> [f64; 4] {
    if src[3] == 0.0 { return dst; }
    match mode {
        BrushBlendMode::Behind if alpha_locked => dst,
        BrushBlendMode::Behind => std::array::from_fn(|c| dst[c] + src[c] * (1.0 - dst[3])),
        BrushBlendMode::Shade if dst[3] == 0.0 => [0.0; 4],
        BrushBlendMode::Shade => std::array::from_fn(|c| dst[c].min(src[c] + dst[c] * (1.0 - src[3]))),
        other => panic!("unexpected mode {other:?}"),
    }
}

fn make_contact_dab(mut dab: Dab, has_contact: bool) -> Dab {
    if has_contact {
        dab.previous = [dab.radii[0], dab.radii[1], 1., 0.];
        dab.contact = [0.8, 0., 0., 0.];
        dab.previous_contact = dab.contact;
    }
    dab
}

fn assert_pixels_near(actual: &[[f64; 4]], expected: &[[f64; 4]], tol: f64, label: &str) {
    for (i, (a, e)) in actual.iter().zip(expected).enumerate() {
        for c in 0..4 {
            assert!((a[c] - e[c]).abs() < tol, "{label} px {i} ch {c}: {a:?} != {e:?}");
        }
    }
}

#[test]
fn behind_and_shade_paint_ink_and_plain_stamps_across_states() {
    use layer_core::{DefaultBrushPreset, Selection, SelectionPixels, StrokeTool};

    let doc_color = DocumentColor { depth: SampleDepth::U16, ..Default::default() };
    let ink_base = DabStyle::for_brush(&layer_core::default_brush(DefaultBrushPreset::GPen), StrokeTool::Brush);
    let stamp_base = test_style(BrushExecution::Dry);
    assert!(!ink_base.is_stamp() && stamp_base.is_stamp() && !stamp_base.stamp_wet_mix());

    let paint_backdrop = |canvas: &mut Canvas| {
        canvas.reset();
        let target = canvas.base;
        canvas.paint(target, test_style(BrushExecution::Dry), soft([24., 64.], [0.15, 0.35, 0.85, 1.0], 18., 1.0));
        canvas.paint(target, test_style(BrushExecution::Dry), soft([64., 64.], [0.15, 0.35, 0.85, 0.5], 18., 1.0));
    };

    let row_words = EXTENT[0] as usize / 8;
    let mut sel_words = vec![0u32; row_words * EXTENT[1] as usize];
    sel_words[..row_words * 64].fill(0x4444_4444);
    let top_half_selection = Arc::new(Selection::pixels(Arc::new(
        SelectionPixels::new(EXTENT, [0, 0, EXTENT[0], EXTENT[1]], sel_words).unwrap(),
    )));

    let px = |x: u32, y: u32| (y * EXTENT[0] + x) as usize;
    let (opaque_px, half_px, empty_px) = (px(24, 64), px(64, 64), px(104, 64));
    let (sel_in, sel_out) = (px(64, 54), px(64, 74));

    for space in BlendSpace::ALL {
        let mut canvas = Canvas::new(doc_color, space, None);
        let mut mask_doc = crate::layer_tests::placement::paint_document(EXTENT, "Mask blend");
        let mut mask = crate::layer_tests::placement::reveal_all(EXTENT, [0; 2]);
        mask.source.default_coverage = 0.0;
        crate::layer_tests::placement::set_mask(&mut mask_doc, mask);
        let mask_target = SourceTarget::Coverage(crate::layer_tests::placement::mask_snapshot(&mask_doc).target);
        let mut mask_r = WgpuRasterizer::new_native_headless(doc_color).unwrap();

        for (engine, base_style) in [("ink", &ink_base), ("plain_stamp", &stamp_base)] {
            let has_contact = base_style.contact.is_some();
            let dabs = [24., 64., 104.].map(|x| make_contact_dab(soft([x, 64.], [0.85, 0.2, 0.02, 0.75], 26., 0.3), has_contact));
            for accumulation in [BrushAccumulation::Uniform, BrushAccumulation::Flow] {
                for opacity in [1.0f32, 0.5] {
                    let mut normal = base_style.clone();
                    normal.rendering.accumulation = accumulation;
                    normal.opacity = opacity;
                    normal.rendering.blend_mode = BrushBlendMode::Normal;
                    canvas.reset();
                    let src_stroke = canvas.frame(normal.clone(), &dabs, 1, DabBatchKind::Persistent);

                    for mode in [BrushBlendMode::Behind, BrushBlendMode::Shade] {
                        let tag = format!("{space:?} {engine} {accumulation:?} O={opacity} {mode:?}");
                        let mut style = normal.clone();
                        style.rendering.blend_mode = mode;

                        paint_backdrop(&mut canvas);
                        let before = canvas.composite();
                        let expected: Vec<_> = before.iter().zip(&src_stroke)
                            .map(|(&dst, &src)| behind_or_shade_expected(mode, dst, src, false)).collect();

                        let preview = canvas.frame(style.clone(), &dabs, dabs.len(), DabBatchKind::Preview);
                        assert_eq!(canvas.composite(), before, "{tag}: preview cancels");
                        assert_pixels_near(&preview, &expected, 3e-4, &format!("{tag} preview"));

                        for chunk in [1, dabs.len()] {
                            paint_backdrop(&mut canvas);
                            let committed = canvas.frame(style.clone(), &dabs, chunk, DabBatchKind::Persistent);
                            assert_pixels_near(&committed, &expected, 3e-4, &format!("{tag} chunk={chunk}"));
                            assert_pixels_near(&committed, &preview, 3e-4, &format!("{tag} chunk={chunk} preview!=commit"));
                        }

                        if mode == BrushBlendMode::Behind {
                            assert!((expected[opaque_px][0] - before[opaque_px][0]).abs() < 1e-6);
                            assert!(expected[half_px][0] > before[half_px][0] + 0.05, "{tag} half_px");
                            assert!(expected[empty_px][3] > 0.05, "{tag} empty_px");
                        } else {
                            assert!(expected[opaque_px][2] < before[opaque_px][2] - 0.05, "{tag} opaque_px");
                            assert!((expected[opaque_px][0] - before[opaque_px][0]).abs() < 1e-6);
                            assert!(expected[half_px][2] < before[half_px][2] - 0.01, "{tag} half_px");
                            assert!((expected[half_px][3] - before[half_px][3]).abs() < 1e-6);
                            assert_eq!(expected[empty_px], [0.0; 4]);
                        }

                        paint_backdrop(&mut canvas);
                        let mut locked = style.clone();
                        locked.alpha_locked = true;
                        let locked_px = canvas.frame(locked, &dabs, 1, DabBatchKind::Persistent);
                        let locked_expected: Vec<_> = before.iter().zip(&src_stroke)
                            .map(|(&dst, &src)| behind_or_shade_expected(mode, dst, src, true)).collect();
                        assert_pixels_near(&locked_px, &locked_expected, 3e-4, &format!("{tag} alpha_locked"));

                        if opacity == 1.0 && accumulation == BrushAccumulation::Uniform {
                            if mode == BrushBlendMode::Shade {
                                canvas.reset();
                                let on_empty = canvas.frame(style.clone(), &dabs, dabs.len(), DabBatchKind::Persistent);
                                assert_pixels_near(&on_empty, &vec![[0.0; 4]; on_empty.len()], 1e-6, &format!("{tag} unallocated"));
                            }

                            paint_backdrop(&mut canvas);
                            let mut selected = style.clone();
                            selected.selection = Some(top_half_selection.clone());
                            let sel_px = canvas.frame(selected, &dabs, 1, DabBatchKind::Persistent);
                            assert_pixels_near(&[sel_px[sel_out]], &[before[sel_out]], 3e-4, &format!("{tag} sel_out"));
                            assert_pixels_near(&[sel_px[sel_in]], &[expected[sel_in]], 3e-4, &format!("{tag} sel_in"));
                            assert!((0..4).any(|c| (sel_px[sel_in][c] - before[sel_in][c]).abs() > 0.05), "{tag} sel_in changed");

                            let erased = [BrushBlendMode::Normal, mode].map(|blend| {
                                paint_backdrop(&mut canvas);
                                let mut eraser = style.clone();
                                eraser.mode = DabMode::Erase;
                                eraser.rendering.blend_mode = blend;
                                canvas.frame(eraser, &dabs, 1, DabBatchKind::Persistent)
                            });
                            assert!(erased[1][opaque_px][3] < before[opaque_px][3] - 0.1, "{tag} erase removes paint");
                            assert_pixels_near(&erased[1], &erased[0], 3e-4, &format!("{tag} erase"));
                        }
                    }
                }
            }

            let damage = dabs.iter().fold(Rect::EMPTY, |acc, d| acc.union(d.bounds()));
            let mut mask_run = |blend: BrushBlendMode| {
                let mut style = base_style.clone();
                style.blend_space = space;
                style.rendering.blend_mode = blend;
                let batch = DabBatch {
                    stroke_id: StrokeId(1),
                    dab_count: dabs.len() as u32,
                    ..crate::test_support::dab_batch(mask_target, style, damage)
                };
                crate::test_support::submit_settled(&mut mask_r, FramePacket {
                    reset_layers: true,
                    dabs: &dabs,
                    dab_batches: &[batch],
                    blend_space: space,
                    ..packet(mask_doc.scene(), EXTENT)
                });
                crate::test_support::mask_page_bytes(&mask_r, mask_target, [0, 0])
                    .as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect::<Vec<_>>()
            };
            let normal_mask = mask_run(BrushBlendMode::Normal);
            assert!(normal_mask.iter().copied().fold(0.0f32, f32::max) > 0.5);
            for mode in [BrushBlendMode::Behind, BrushBlendMode::Shade] {
                for (i, (a, b)) in mask_run(mode).iter().zip(&normal_mask).enumerate() {
                    assert!((a - b).abs() < 1e-4, "{space:?} {engine} {mode:?} mask px {i}: {a} != {b}");
                }
            }
        }
    }
}

#[test]
fn all_twenty_eight_brush_blend_modes_match_layers_on_ink_and_plain_stamp() {
    use layer_core::{DefaultBrushPreset, StrokeTool};

    let modes: Vec<BrushBlendMode> = (0u8..28).map(|v| BrushBlendMode::from_u8(v).unwrap()).collect();
    assert_eq!(modes.len(), 28);
    assert!(BrushBlendMode::from_u8(28).is_none());

    let doc_color = DocumentColor { depth: SampleDepth::U16, ..Default::default() };
    let ink_base = DabStyle::for_brush(&layer_core::default_brush(DefaultBrushPreset::GPen), StrokeTool::Brush);
    let stamp_base = test_style(BrushExecution::Dry);
    assert!(!ink_base.is_stamp() && stamp_base.is_stamp() && !stamp_base.stamp_wet_mix());

    let paint_backdrop = |canvas: &mut Canvas| {
        canvas.reset();
        let target = canvas.base;
        canvas.paint(target, test_style(BrushExecution::Dry), soft([32., 32.], [0.15, 0.85, 0.35, 1.0], 26., 1.0));
        canvas.paint(target, test_style(BrushExecution::Dry), soft([92., 32.], [0.85, 0.20, 0.65, 0.6], 26., 1.0));
        canvas.paint(target, test_style(BrushExecution::Dry), soft([32., 92.], [0.25, 0.30, 0.80, 1.0], 26., 1.0));
    };

    for space in BlendSpace::ALL {
        let mut brush_canvas = Canvas::new(doc_color, space, None);
        let mut layered = Canvas::new(doc_color, space, Some(LayerBlend::Normal));
        for (engine, base_style) in [("ink", &ink_base), ("plain_stamp", &stamp_base)] {
            let dab = make_contact_dab(soft([64., 64.], [0.72, 0.41, 0.17, 0.8], 58., 0.3), base_style.contact.is_some());
            let mut normal = base_style.clone();
            normal.rendering.blend_mode = BrushBlendMode::Normal;

            brush_canvas.reset();
            let src_on_clear = brush_canvas.frame(normal.clone(), &[dab], 1, DabBatchKind::Persistent);

            paint_backdrop(&mut brush_canvas);
            let before = brush_canvas.composite();
            let normal_over = brush_canvas.frame(normal.clone(), &[dab], 1, DabBatchKind::Persistent);

            paint_backdrop(&mut layered);
            layered.paint(layered.over.unwrap(), normal.clone(), dab);

            for &mode in &modes {
                let expected = if let Some(layer_blend) = mode.layer_blend() {
                    layered.set_over_blend(layer_blend);
                    layered.composite()
                } else {
                    before.iter().zip(&src_on_clear)
                        .map(|(&dst, &src)| behind_or_shade_expected(mode, dst, src, false)).collect()
                };

                let mut style = normal.clone();
                style.rendering.blend_mode = mode;

                paint_backdrop(&mut brush_canvas);
                let committed = brush_canvas.frame(style.clone(), &[dab], 1, DabBatchKind::Persistent);
                paint_backdrop(&mut brush_canvas);
                let preview = brush_canvas.frame(style, &[dab], 1, DabBatchKind::Preview);

                if mode != BrushBlendMode::Normal {
                    let diff = committed.iter().zip(&normal_over)
                        .flat_map(|(a, b)| (0..4).map(move |c| (a[c] - b[c]).abs()))
                        .fold(0.0f64, f64::max);
                    assert!(diff > 0.01, "{space:?} {engine} {mode:?}: matched Normal (max diff {diff})");
                }
                assert_pixels_near(&committed, &expected, 3e-4, &format!("{space:?} {engine} {mode:?} committed"));
                assert_pixels_near(&preview, &expected, 3e-4, &format!("{space:?} {engine} {mode:?} preview"));
            }
        }
    }
}

#[test]
fn uniform_changing_strength_200px_960px_is_smooth_and_packet_cut_independent() {
    let extent = [1280u32, 512];
    for rising in [true, false] {
        let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
        brush.diameter = 200.0;
        brush.hardness = 1.0;
        brush.flow = if rising { 0.10 } else { 1.00 };
        brush.opacity = 1.0;
        brush.color_rgba_linear = [0.05, 0.12, 0.65, 1.0];
        brush.stabilization.strength = 0.0;
        brush.taper.mode = layer_core::TaperMode::Off;
        brush.mappings = std::sync::Arc::from([]);
        brush.rendering.accumulation = layer_core::BrushAccumulation::Uniform;

        let mut points = Vec::with_capacity(61);
        let mut changes = Vec::with_capacity(61);
        for i in 0..=60u32 {
            let t = i as f32 / 60.0;
            let flow = if rising { 0.10 + 0.90 * t } else { 1.00 - 0.90 * t };
            points.push(layer_core::StrokePoint {
                position: Point { x: 120.0 + i as f32 * 16.0, y: 256.0 },
                pressure: 1.0,
                tilt: [0.0; 2],
                twist: 0.0,
                elapsed_micros: i * 4_000,
            });
            changes.push((i, layer_core::StrokeInk { diameter: 200.0, flow, ..layer_core::StrokeInk::from_brush(&brush) }));
        }
        let stroke = layer_core::Stroke::new_with_ink(
            StrokeId(1),
            SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)),
            layer_core::StrokeTool::Brush,
            brush.clone(),
            points,
            Some(changes.into()),
        )
        .unwrap();
        let mut dabs = Vec::new();
        layer_engine::DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
        let moving = dabs.iter().filter(|d| d.motion != [0., 0.]).count();
        assert_eq!(moving, 120, "60 changes over 960 px (rising={rising}) must emit 120 moving pieces");
        assert_eq!(dabs.len(), 121);
        assert!(!dabs[0].is_uniform_change());
        assert!(dabs[1..].iter().all(|d| d.is_uniform_change()));

        let mut style = DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
        style.blend_space = BlendSpace::Perceptual;

        let render_ranges = |ranges: &[std::ops::Range<usize>]| -> Vec<[f64; 4]> {
            let mut canvas = Canvas::at(DocumentColor::default(), BlendSpace::Perceptual, None, extent);
            for (index, range) in ranges.iter().enumerate() {
                let slice = &dabs[range.clone()];
                let damage = slice.iter().fold(Rect::EMPTY, |r, d| r.union(d.bounds()));
                let batch = DabBatch {
                    stroke_id: StrokeId(1),
                    first_dab: 0,
                    dab_count: slice.len() as u32,
                    stroke_start: index == 0,
                    stroke_end: index + 1 == ranges.len(),
                    ..crate::test_support::dab_batch(canvas.base, style.clone(), damage)
                };
                crate::test_support::submit_ready(&mut canvas.r, FramePacket {
                    dabs: slice,
                    dab_batches: &[batch],
                    blend_space: BlendSpace::Perceptual,
                    ..packet(canvas.document.scene(), extent)
                }).unwrap();
            }
            canvas.composite()
        };

        let one_packet = render_ranges(std::slice::from_ref(&(0..dabs.len())));
        let four_dab_ranges: Vec<_> = (0..dabs.len()).step_by(4).map(|s| s..(s + 4).min(dabs.len())).collect();
        let four_dab = render_ranges(&four_dab_ranges);
        let transition_cut = render_ranges(&[0..1, 1..dabs.len()]);
        assert_eq!(one_packet.len(), four_dab.len());
        let bits = |p: &[f64; 4]| p.map(|v| (v as f32).to_bits());
        for (i, ((a, b), c)) in one_packet.iter().zip(&four_dab).zip(&transition_cut).enumerate() {
            assert_eq!(bits(a), bits(b), "rising={rising} one-packet vs four-dab pixel {i} differed: {a:?} vs {b:?}");
            assert_eq!(bits(a), bits(c), "rising={rising} one-packet vs transition-cut pixel {i} differed: {a:?} vs {c:?}");
        }

        let code = |x: usize| -> i32 { (one_packet[256 * extent[0] as usize + x][3] * 255.0).round() as i32 };
        let mut max_step = 0i32;
        for x in 221..1179 {
            max_step = max_step.max((code(x) - code(x - 1)).abs());
        }
        assert!(max_step <= 2, "rising={rising} centerline ramp must stay within 2 codes per step, got {max_step}");
        if rising {
            assert!(code(224) < 35 && code(1176) >= 253, "rising ramp 0.1->1.0: {} -> {}", code(224), code(1176));
        } else {
            assert!(code(224) >= 253 && code(1176) < 35, "falling ramp 1.0->0.1: {} -> {}", code(224), code(1176));
        }
    }
}

#[test]
fn uniform_changing_color_20px_200px_arc_and_encoded_are_smooth_and_packet_cut_independent() {
    let extent = [1280, 512];
    let space = RgbSpace::Srgb;
    let h_red = layer_color::okhsv::from_rgb_in(space, [1.0, 0.0, 0.0], 0.0)[0];
    let h_blue = layer_color::okhsv::from_rgb_in(space, [0.0, 0.0, 1.0], 0.0)[0];
    let short_delta = (h_blue - h_red + 180.0).rem_euclid(360.0) - 180.0;

    let arc_color = |t: f32| {
        let h = (h_red + short_delta * t).rem_euclid(360.0);
        let lin = layer_color::okhsv::Hue::new_in(space, h).linear_rgb(1.0, 1.0);
        [lin[0] as f32, lin[1] as f32, lin[2] as f32, 1.0]
    };
    let encoded_color = |t: f32| {
        [space.decode(f64::from(1.0 - t)) as f32, 0.0, space.decode(f64::from(t)) as f32, 1.0]
    };

    for (name, expected_moving, max_allowed_step, sampler) in [
        ("okhsv_arc", 286usize, 3i32, &arc_color as &dyn Fn(f32) -> [f32; 4]),
        ("encoded_rgb", 180usize, 2i32, &encoded_color as &dyn Fn(f32) -> [f32; 4]),
    ] {
        for reverse in [false, true] {
            for diameter in [20.0_f32, 200.0] {
                let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::GPen);
                brush.diameter = diameter;
                brush.flow = 1.0;
                brush.opacity = 1.0;
                brush.color_rgba_linear = sampler(if reverse { 1.0 } else { 0.0 });
                brush.stabilization.strength = 0.0;
                brush.taper.mode = layer_core::TaperMode::Off;
                brush.mappings = std::sync::Arc::from([]);
                brush.rendering.accumulation = layer_core::BrushAccumulation::Uniform;

                let mut points = Vec::with_capacity(61);
                let mut changes = Vec::with_capacity(61);
                for i in 0..=60u32 {
                    let frac = i as f32 / 60.0;
                    let t = if reverse { 1.0 - frac } else { frac };
                    points.push(layer_core::StrokePoint {
                        position: Point { x: 160.0 + i as f32 * 16.0, y: 256.0 },
                        pressure: 1.0,
                        tilt: [0.0; 2],
                        twist: 0.0,
                        elapsed_micros: i * 4_000,
                    });
                    changes.push((i, layer_core::StrokeInk {
                        color: sampler(t),
                        ..layer_core::StrokeInk::from_brush(&brush)
                    }));
                }
                let stroke = layer_core::Stroke::new_with_ink(
                    StrokeId(1),
                    SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)),
                    layer_core::StrokeTool::Brush,
                    brush.clone(),
                    points,
                    Some(changes.into()),
                )
                .unwrap();
                let mut dabs = Vec::new();
                layer_engine::DabGenerator::generate(&stroke, space, &mut dabs);
                let moving = dabs.iter().filter(|d| d.motion != [0.0, 0.0]).count();
                assert_eq!(moving, expected_moving, "{name} reverse={reverse} d={diameter} moving pieces");
                assert!(!dabs[0].is_uniform_change());
                assert!(dabs[1..].iter().all(|d| d.is_uniform_change()));

                let mut style = DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
                style.blend_space = BlendSpace::Perceptual;

                let render_ranges = |ranges: &[std::ops::Range<usize>]| -> Vec<[f64; 4]> {
                    let mut canvas = Canvas::at(DocumentColor::default(), BlendSpace::Perceptual, None, extent);
                    for (index, range) in ranges.iter().enumerate() {
                        let slice = &dabs[range.clone()];
                        let damage = slice.iter().fold(Rect::EMPTY, |r, d| r.union(d.bounds()));
                        let batch = DabBatch {
                            stroke_id: StrokeId(1),
                            first_dab: 0,
                            dab_count: slice.len() as u32,
                            stroke_start: index == 0,
                            stroke_end: index + 1 == ranges.len(),
                            ..crate::test_support::dab_batch(canvas.base, style.clone(), damage)
                        };
                        crate::test_support::submit_ready(&mut canvas.r, FramePacket {
                            dabs: slice,
                            dab_batches: &[batch],
                            blend_space: BlendSpace::Perceptual,
                            ..packet(canvas.document.scene(), extent)
                        }).unwrap();
                    }
                    canvas.composite()
                };

                let one_packet = render_ranges(std::slice::from_ref(&(0..dabs.len())));
                let four_dab_ranges: Vec<_> = (0..dabs.len()).step_by(4).map(|s| s..(s + 4).min(dabs.len())).collect();
                let four_dab = render_ranges(&four_dab_ranges);
                let transition_cut = render_ranges(&[0..1, 1..dabs.len()]);
                let bits = |p: &[f64; 4]| p.map(|v| (v as f32).to_bits());
                for (i, ((a, b), c)) in one_packet.iter().zip(&four_dab).zip(&transition_cut).enumerate() {
                    assert_eq!(bits(a), bits(b), "{name} rev={reverse} d={diameter} one-packet vs four-dab pixel {i}: {a:?} vs {b:?}");
                    assert_eq!(bits(a), bits(c), "{name} rev={reverse} d={diameter} one-packet vs transition-cut pixel {i}: {a:?} vs {c:?}");
                }

                let enc_code = |x: usize, ch: usize| -> i32 {
                    let p = one_packet[256 * extent[0] as usize + x];
                    (p[ch].clamp(0.0, 1.0) * 255.0).round() as i32
                };
                let mut max_step = 0i32;
                for x in 161..1120 {
                    for ch in 0..3 {
                        max_step = max_step.max((enc_code(x, ch) - enc_code(x - 1, ch)).abs());
                    }
                }
                assert!(
                    max_step <= max_allowed_step,
                    "{name} rev={reverse} d={diameter} centerline step {max_step} exceeded {max_allowed_step}",
                );
            }
        }
    }
}

#[test]
fn pencil_first_color_change_within_batch_prepares_and_renders_mixed_paint() {
    let extent = [256, 128];
    let color = DocumentColor::default();
    let reference = WgpuRasterizer::new_native_headless(color).unwrap();
    let mut r = crate::test_support::staged_renderer(&reference, color);
    let doc = Document::new(
        layer_core::PortableId::random(),
        extent[0],
        extent[1],
        layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() },
    );
    let mut brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Pencil);
    brush.diameter = 18.0;
    brush.flow = 0.8;
    brush.color_rgba_linear = [0.9, 0.05, 0.05, 1.0];
    brush.stabilization.strength = 0.0;
    brush.taper.mode = layer_core::TaperMode::Off;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    r.shader_idle(true, false);
    r.prepare_startup(&doc, &brush, false).unwrap();
    crate::test_support::wait_startup(&mut r, deadline, |p| p.brush_ready, format_args!("Pencil startup"));

    let points: Vec<_> = (0..6u32)
        .map(|i| layer_core::StrokePoint {
            position: Point { x: 32.0 + i as f32 * 32.0, y: 64.0 },
            pressure: 0.9,
            tilt: [0.0; 2],
            twist: 0.0,
            elapsed_micros: i * 4_000,
        })
        .collect();
    let blue = [0.05, 0.1, 0.9, 1.0];
    let changes: std::sync::Arc<[(u32, layer_core::StrokeInk)]> = std::sync::Arc::from([
        (2, layer_core::StrokeInk::from_brush(&brush)),
        (3, layer_core::StrokeInk { color: blue, ..layer_core::StrokeInk::from_brush(&brush) }),
    ]);
    let stroke = layer_core::Stroke::new_with_ink(
        StrokeId(1),
        doc.working.target.unwrap(),
        layer_core::StrokeTool::Brush,
        brush.clone(),
        points,
        Some(changes),
    )
    .unwrap();
    let mut dabs = Vec::new();
    layer_engine::DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
    let mut style = DabStyle::for_brush(&brush, layer_core::StrokeTool::Brush);
    style.blend_space = doc.composition().blend;
    let damage = dabs.iter().fold(Rect::EMPTY, |r, d| r.union(d.bounds()));
    let batch = DabBatch {
        stroke_id: StrokeId(1),
        first_dab: 0,
        dab_count: dabs.len() as u32,
        stroke_start: true,
        stroke_end: true,
        ..crate::test_support::dab_batch(doc.working.target.unwrap(), style, damage)
    };
    let frame = FramePacket {
        dabs: &dabs,
        dab_batches: std::slice::from_ref(&batch),
        blend_space: doc.composition().blend,
        ..packet(doc.scene(), extent)
    };
    crate::test_support::submit_ready(&mut r, frame).unwrap();
    let rgba = r.readback_srgb_rgba8().unwrap();
    let px = |x: usize| {
        let i = (64 * extent[0] as usize + x) * 4;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    };
    let left = px(48);
    let right = px(176);
    assert!(left[0] > left[2] + 40 && left[3] > 20, "left half must be red: {left:?}");
    assert!(right[2] > right[0] + 40 && right[3] > 20, "right half must be blue: {right:?}");
    drop(r);
    drop(reference);
    crate::finish_shader_compiler_shutdown();
}
